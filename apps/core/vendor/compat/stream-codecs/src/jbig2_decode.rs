//! Bounded PDF image output using the established JBIG2 decoder.
use crate::{CodecError, ccitt::PackedRows};

pub const MAX_JBIG2_PIXELS: u64 = 1 << 28;

pub fn decode_jbig2_within(
    data: &[u8],
    globals: Option<&[u8]>,
    columns: u32,
    rows: u32,
    max: usize,
    work: &mut u64,
) -> Result<Vec<u8>, CodecError> {
    if rows == 0 {
        return Ok(Vec::new());
    }
    if *work == 0 {
        return Err(CodecError::Spent);
    }
    let input_size = globals.map_or(data.len(), |table| data.len().saturating_add(table.len()));
    hayro_jbig2::charge_reading(work, input_size).map_err(|_| CodecError::Spent)?;

    let malformed = |detail| CodecError::Corrupt {
        filter: "JBIG2Decode",
        detail,
    };
    let image = hayro_jbig2::Image::new_embedded(data, globals)
        .map_err(|err| malformed(err.to_string()))?;
    let actual = (image.width(), image.height());
    if actual != (columns, rows) {
        return Err(malformed(format!(
            "a page of {} × {} pixels for an image of {columns} × {rows}",
            actual.0, actual.1
        )));
    }
    if u64::from(columns) * u64::from(rows) > MAX_JBIG2_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "JBIG2 pages of {columns} × {rows} pixels"
        )));
    }
    let bytes = (columns as usize).div_ceil(8).checked_mul(rows as usize);
    if bytes.is_none_or(|size| size > max) {
        return Err(CodecError::LimitExceeded(max));
    }

    let mut packed = PackedRows::new(columns, rows, false);
    if let Err(err) = image.decode_within(&mut packed, work) {
        return Err(if *work == 0 {
            CodecError::Spent
        } else {
            malformed(err.to_string())
        });
    }
    packed.finish()
}

impl hayro_jbig2::Decoder for PackedRows {
    fn push_pixel(&mut self, black: bool) {
        self.run(black, 1)
    }
    fn push_pixel_chunk(&mut self, black: bool, chunks: u32) {
        self.run(black, (chunks as usize).saturating_mul(8))
    }
    fn next_line(&mut self) {
        self.end_line()
    }
}
