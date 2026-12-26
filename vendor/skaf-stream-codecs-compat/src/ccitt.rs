//! PDF fax options and packed scanlines around the established T.4 and T.6 codecs.
use crate::{CodecError, pay};

pub const MAX_G4_COLUMNS: u32 = 32_767;
pub const MAX_CCITT_COLUMNS: u32 = 1 << 20;
const FILTER: &str = "CCITTFaxDecode";

pub fn encode_g4(pixels: &[u8], columns: u32, rows: u32) -> Result<Vec<u8>, CodecError> {
    use fax::{Color, VecWriter, encoder::Encoder};

    if !(1..=MAX_G4_COLUMNS).contains(&columns) {
        return Err(CodecError::Unsupported(format!(
            "CCITT Group 4 encoding of rows {columns} samples wide"
        )));
    }
    if rows == 0 {
        return Err(CodecError::Unsupported(
            "CCITT Group 4 encoding of an image without rows".into(),
        ));
    }
    let width = columns as u16;
    let stride = usize::from(width).div_ceil(8);
    let input = stride
        .checked_mul(rows as usize)
        .and_then(|size| pixels.get(..size))
        .ok_or_else(|| CodecError::Corrupt {
            filter: FILTER,
            detail: format!(
                "{} bytes for {rows} rows of {columns} samples",
                pixels.len()
            ),
        })?;

    let mut fax = Encoder::new(VecWriter::new());
    for bytes in input.chunks_exact(stride) {
        let colors = bytes
            .iter()
            .flat_map(|byte| {
                (0..8).rev().map(move |bit| {
                    if byte >> bit & 1 == 0 {
                        Color::Black
                    } else {
                        Color::White
                    }
                })
            })
            .take(usize::from(width));
        fax.encode_line(colors, width)
            .unwrap_or_else(|impossible| match impossible {});
    }
    let writer = fax
        .finish()
        .unwrap_or_else(|impossible| match impossible {});
    Ok(writer.finish())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CcittParams {
    pub k: i64,
    pub columns: i64,
    pub rows: i64,
    pub end_of_line: bool,
    pub encoded_byte_align: bool,
    pub end_of_block: bool,
    pub black_is_1: bool,
}

impl Default for CcittParams {
    fn default() -> Self {
        Self {
            k: 0,
            columns: 1728,
            rows: 0,
            end_of_line: false,
            encoded_byte_align: false,
            end_of_block: true,
            black_is_1: false,
        }
    }
}

impl CcittParams {
    fn rows_for(&self, max_rows: u32) -> u32 {
        u32::try_from(self.rows)
            .ok()
            .filter(|&n| n > 0)
            .unwrap_or(max_rows)
            .min(max_rows)
    }

    fn settings(&self, width: u32, rows: u32, byte_aligned: bool) -> hayro_ccitt::DecodeSettings {
        use hayro_ccitt::EncodingMode;
        let encoding = match self.k.cmp(&0) {
            std::cmp::Ordering::Less => EncodingMode::Group4,
            std::cmp::Ordering::Equal => EncodingMode::Group3_1D,
            std::cmp::Ordering::Greater => EncodingMode::Group3_2D {
                k: u32::try_from(self.k).unwrap_or(u32::MAX),
            },
        };
        hayro_ccitt::DecodeSettings {
            columns: width,
            rows,
            encoding,
            end_of_block: self.end_of_block,
            end_of_line: self.end_of_line,
            rows_are_byte_aligned: byte_aligned,
            invert_black: false,
        }
    }
}

pub fn decode_ccitt_within(
    data: &[u8],
    params: &CcittParams,
    max_rows: u32,
    work: &mut u64,
) -> Result<Vec<u8>, CodecError> {
    let rows = params.rows_for(max_rows);
    let stride = u64::try_from(params.columns).unwrap_or(0).div_ceil(8);
    let pixel_work = stride.saturating_mul(u64::from(rows));
    let read_work = (data.len() as u64).saturating_mul(4);
    pay(work, pixel_work.saturating_add(read_work))?;

    let width = u32::try_from(params.columns)
        .ok()
        .filter(|n| (1..=MAX_CCITT_COLUMNS).contains(n))
        .ok_or_else(|| {
            CodecError::Unsupported(format!("CCITT fax rows {} samples wide", params.columns))
        })?;
    if rows == 0 {
        return Ok(Vec::new());
    }

    // Align rows from Group 3 marked by EOL codes on their actual EOLs.
    // T.4 fill can place either end of an EOL on a byte boundary.
    let eol_first = data
        .iter()
        .position(|&byte| byte != 0)
        .is_some_and(|at| at >= 2 || at * 8 + data[at].leading_zeros() as usize >= 11);
    let settings = params.settings(
        width,
        rows,
        params.encoded_byte_align && (params.k < 0 || !eol_first),
    );
    let mut sink = PackedRows::new(width, rows, params.black_is_1);
    let _ = run_fax(data, settings, &mut sink);
    sink.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CcittErrorKind {
    UnexpectedEof,
    Overflow,
    InvalidData,
}

impl std::fmt::Display for CcittErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self {
            Self::UnexpectedEof => "unexpected end of CCITT stream",
            Self::Overflow => "CCITT stream overflow",
            Self::InvalidData => "invalid CCITT data",
        };
        f.write_str(reason)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CcittRawOutput {
    pub data: Vec<u8>,
    pub rows_decoded: u32,
    pub bytes_consumed: usize,
    pub error: Option<CcittErrorKind>,
}

pub fn decode_ccitt_raw(
    data: &[u8],
    params: &CcittParams,
    max_rows: u32,
) -> Result<CcittRawOutput, CodecError> {
    use hayro_ccitt::DecodeError;

    let width = u32::try_from(params.columns)
        .ok()
        .filter(|n| (1..=MAX_CCITT_COLUMNS).contains(n))
        .ok_or_else(|| CodecError::Corrupt {
            filter: FILTER,
            detail: format!(
                "CCITT columns {} outside 1..={MAX_CCITT_COLUMNS}",
                params.columns
            ),
        })?;
    let settings = params.settings(width, params.rows_for(max_rows), params.encoded_byte_align);
    let mut sink = PackedRows::new(width, settings.rows, params.black_is_1);
    let status = run_fax(data, settings, &mut sink);
    let rows_decoded = sink.y;
    let output = sink.finish()?;
    let (bytes_consumed, error) = match status {
        Ok(used) => (used, None),
        Err(error) => {
            let used = if rows_decoded == 0 {
                0
            } else {
                // The codec reports byte consumption on success only. A second
                // pass to the last completed row recovers the boundary. This
                // sink discards pixels and avoids allocating another image.
                run_fax(
                    data,
                    hayro_ccitt::DecodeSettings {
                        rows: rows_decoded,
                        ..settings
                    },
                    &mut DiscardRows,
                )
                .unwrap_or(data.len())
            };
            let reason = match error {
                DecodeError::UnexpectedEof => CcittErrorKind::UnexpectedEof,
                DecodeError::Overflow => CcittErrorKind::Overflow,
                _ => CcittErrorKind::InvalidData,
            };
            (used, Some(reason))
        }
    };
    Ok(CcittRawOutput {
        data: output,
        rows_decoded,
        bytes_consumed,
        error,
    })
}

fn run_fax(
    data: &[u8],
    settings: hayro_ccitt::DecodeSettings,
    sink: &mut impl hayro_ccitt::Decoder,
) -> Result<usize, hayro_ccitt::DecodeError> {
    hayro_ccitt::decode(data, sink, &mut hayro_ccitt::DecoderContext::new(settings))
}

struct DiscardRows;
impl hayro_ccitt::Decoder for DiscardRows {
    fn push_pixel(&mut self, _: bool) {}
    fn push_pixel_chunk(&mut self, _: bool, _: u32) {}
    fn next_line(&mut self) {}
}

/// One row of pixel bits is retained until the decoder confirms its end.
/// All padding bits stay at zero, including on black-is-one images.
pub(crate) struct PackedRows {
    data: Vec<u8>,
    row: Vec<u8>,
    width: usize,
    rows: u32,
    x: usize,
    y: u32,
    black_bit: bool,
    out_of_memory: bool,
}

impl PackedRows {
    pub(crate) fn new(width: u32, rows: u32, black_bit: bool) -> Self {
        let width = width as usize;
        Self {
            data: Vec::new(),
            row: vec![0; width.div_ceil(8)],
            width,
            rows,
            x: 0,
            y: 0,
            black_bit,
            out_of_memory: false,
        }
    }

    pub(crate) fn run(&mut self, black: bool, count: usize) {
        let start = self.x;
        self.x = self.x.saturating_add(count).min(self.width);
        if self.y == self.rows || black != self.black_bit || start == self.x {
            return;
        }
        let end = self.x;
        let first = start / 8;
        let last = (end - 1) / 8;
        let head = 0xff >> (start % 8);
        let tail = 0xff << ((8 - end % 8) % 8);
        if first == last {
            self.row[first] |= head & tail;
        } else {
            self.row[first] |= head;
            self.row[first + 1..last].fill(0xff);
            self.row[last] |= tail;
        }
    }

    pub(crate) fn end_line(&mut self) {
        if self.y < self.rows {
            self.y += 1;
            if !self.out_of_memory {
                if self.data.try_reserve(self.row.len()).is_ok() {
                    self.data.extend(&self.row);
                } else {
                    self.out_of_memory = true;
                }
            }
        }
        self.row.fill(0);
        self.x = 0;
    }

    pub(crate) fn finish(self) -> Result<Vec<u8>, CodecError> {
        if self.out_of_memory {
            return Err(CodecError::LimitExceeded(
                self.width.div_ceil(8).saturating_mul(self.rows as usize),
            ));
        }
        Ok(self.data)
    }
}

impl hayro_ccitt::Decoder for PackedRows {
    fn push_pixel(&mut self, white: bool) {
        self.run(!white, 1)
    }
    fn push_pixel_chunk(&mut self, white: bool, chunks: u32) {
        self.run(!white, (chunks as usize).saturating_mul(8))
    }
    fn next_line(&mut self) {
        self.end_line()
    }
}
