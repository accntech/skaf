//! Interleaved JPEG encode from T.81 Annex A, B, F and K.
//! Pixels are converted one MCU at a time. Optimized entropy coding uses
//! two transforms over the source and retains no image-wide coefficients.

use std::fmt;

use crate::{DC_TABLES, TABLES, Tables, append_tables, codes::optimal, entropy::Output};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChromaSubsampling {
    #[default]
    S444,
    S422,
    S420,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncodeError {
    InvalidInput(String),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::InvalidInput(reason) = self;
        write!(f, "invalid JPEG input: {reason}")
    }
}

impl std::error::Error for EncodeError {}

const LUMA_EXAMPLE: [[u8; 8]; 8] = [
    [16, 11, 10, 16, 24, 40, 51, 61],
    [12, 12, 14, 19, 26, 58, 60, 55],
    [14, 13, 16, 24, 40, 57, 69, 56],
    [14, 17, 22, 29, 51, 87, 80, 62],
    [18, 22, 37, 56, 68, 109, 103, 77],
    [24, 35, 55, 64, 81, 104, 113, 92],
    [49, 64, 78, 87, 103, 121, 120, 101],
    [72, 92, 95, 98, 112, 100, 103, 99],
];
const CHROMA_EXAMPLE: [[u8; 8]; 8] = [
    [17, 18, 24, 47, 99, 99, 99, 99],
    [18, 21, 26, 66, 99, 99, 99, 99],
    [24, 26, 56, 99, 99, 99, 99, 99],
    [47, 66, 99, 99, 99, 99, 99, 99],
    [99; 8],
    [99; 8],
    [99; 8],
    [99; 8],
];

const ZIGZAG: [usize; 64] = {
    let mut order = [0; 64];
    let mut index = 0;
    let mut sum: usize = 0;
    while sum < 15 {
        let low = sum.saturating_sub(7);
        let high = if sum < 8 { sum } else { 7 };
        let mut row = low;
        while row <= high {
            let y = if sum.is_multiple_of(2) {
                low + high - row
            } else {
                row
            };
            order[index] = 8 * y + sum - y;
            index += 1;
            row += 1;
        }
        sum += 1;
    }
    order
};

const JFIF: &[u8; 14] = b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0";

type Frequencies = [[u64; 256]; TABLES];

fn empty_frequencies() -> Box<Frequencies> {
    vec![[0; 256]; TABLES]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!())
}

enum Event {
    Restart(u8),
    Symbol {
        table: usize,
        symbol: u8,
        bits: u8,
        value: u16,
    },
}

struct Source<'a> {
    pixels: &'a [u8],
    width: u16,
    height: u16,
    channels: usize,
    step_x: usize,
    step_y: usize,
    mcu_columns: usize,
    mcu_rows: usize,
    restart_interval: usize,
    quantization: [[u8; 64]; 2],
    weights: [[f32; 4]; 8],
}

fn error(detail: impl Into<String>) -> EncodeError {
    EncodeError::InvalidInput(detail.into())
}

fn scaled(table: &[[u8; 8]; 8], scale: u32) -> [u8; 64] {
    std::array::from_fn(|index| {
        let value = u32::from(table[index / 8][index % 8]);
        ((value * scale + 50) / 100).clamp(1, 255) as u8
    })
}

impl<'a> Source<'a> {
    fn new(
        pixels: &'a [u8],
        width: usize,
        height: usize,
        channels: usize,
        quality: u8,
        subsampling: ChromaSubsampling,
    ) -> Result<Self, EncodeError> {
        let size = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(channels));
        if !matches!(channels, 1 | 3 | 4)
            || width == 0
            || height == 0
            || width > usize::from(u16::MAX)
            || height > usize::from(u16::MAX)
            || size.is_none_or(|n| n > pixels.len())
        {
            return Err(error(format!(
                "{width}x{height}, {channels} channels, {} bytes",
                pixels.len()
            )));
        }
        let (step_x, step_y) = if channels == 1 {
            (1, 1)
        } else {
            match subsampling {
                ChromaSubsampling::S444 => (1, 1),
                ChromaSubsampling::S422 => (2, 1),
                ChromaSubsampling::S420 => (2, 2),
            }
        };
        let mcu_columns = width.div_ceil(8 * step_x);
        let mcu_rows = height.div_ceil(8 * step_y);
        let restart_interval = if mcu_rows > 1 {
            (mcu_rows / 64)
                .max(1)
                .min(usize::from(u16::MAX) / mcu_columns)
                * mcu_columns
        } else {
            0
        };
        let quality = u32::from(quality.clamp(1, 100));
        let scale = if quality < 50 {
            5000 / quality
        } else {
            200 - 2 * quality
        };
        let weights = std::array::from_fn(|frequency| {
            std::array::from_fn(|sample| {
                let phase = (2 * sample + 1) * frequency;
                let scale = if frequency == 0 {
                    std::f64::consts::FRAC_1_SQRT_2
                } else {
                    1.0
                };
                (((phase as f64) * std::f64::consts::PI / 16.0).cos() * scale * 0.5) as f32
            })
        });
        Ok(Self {
            pixels,
            width: width as u16,
            height: height as u16,
            channels,
            step_x,
            step_y,
            mcu_columns,
            mcu_rows,
            restart_interval,
            quantization: [scaled(&LUMA_EXAMPLE, scale), scaled(&CHROMA_EXAMPLE, scale)],
            weights,
        })
    }

    fn color_count(&self) -> usize {
        if self.channels == 1 { 1 } else { 3 }
    }

    fn fill(&self, planes: &mut [[f32; 256]; 3], x: usize, y: usize) {
        let width = usize::from(self.width);
        let height = usize::from(self.height);
        let stride = self.step_x * 8;
        for local_y in 0..self.step_y * 8 {
            let source_y = (y + local_y).min(height - 1);
            for local_x in 0..stride {
                let source_x = (x + local_x).min(width - 1);
                let offset = (source_y * width + source_x) * self.channels;
                let destination = local_y * stride + local_x;
                if self.channels == 1 {
                    planes[0][destination] = f32::from(self.pixels[offset]) - 128.0;
                } else {
                    let r = f32::from(self.pixels[offset]);
                    let g = f32::from(self.pixels[offset + 1]);
                    let b = f32::from(self.pixels[offset + 2]);
                    planes[0][destination] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    planes[1][destination] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                    planes[2][destination] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                }
            }
        }
    }

    fn quantize(&self, samples: &[f32; 64], table: usize) -> [i16; 64] {
        let mut horizontal = [[0.0; 8]; 8];
        for (row, output) in samples.as_chunks::<8>().0.iter().zip(&mut horizontal) {
            *output = transform(row, &self.weights);
        }
        let mut natural = [0_i16; 64];
        for (x, _) in horizontal.iter().enumerate() {
            let column = horizontal.map(|row| row[x]);
            for (y, value) in transform(&column, &self.weights).into_iter().enumerate() {
                let index = 8 * y + x;
                natural[index] =
                    (value / f32::from(self.quantization[table][index])).round() as i16;
            }
        }
        if self.channels == 1 {
            // The DC and fourth-frequency basis use exact equal magnitudes.
            // Their product is 1/8, so preserve integer half-step rounding.
            for frequency_y in [0, 4] {
                for frequency_x in [0, 4] {
                    let sum: i32 = samples
                        .iter()
                        .enumerate()
                        .map(|(index, &sample)| {
                            let flip_x = frequency_x == 4 && (index % 8 + 1) % 4 >= 2;
                            let flip_y = frequency_y == 4 && (index / 8 + 1) % 4 >= 2;
                            let sample = sample as i32;
                            if flip_x ^ flip_y { -sample } else { sample }
                        })
                        .sum();
                    let position = frequency_y * 8 + frequency_x;
                    natural[position] = (sum as f32
                        / (8.0 * f32::from(self.quantization[table][position])))
                    .round() as i16;
                }
            }
        }
        ZIGZAG.map(|index| natural[index])
    }

    fn walk(
        &self,
        rows: std::ops::Range<usize>,
        mut emit: impl FnMut(Event) -> Option<()>,
    ) -> Option<()> {
        let (sx, sy) = (self.step_x, self.step_y);
        let mut planes = [[0.0; 256]; 3];
        let mut dc = [0; 3];
        let mut mcu = rows.start * self.mcu_columns;
        let stride = sx * 8;
        for y in rows {
            for x in 0..self.mcu_columns {
                if self.restart_interval != 0
                    && mcu != 0
                    && mcu.is_multiple_of(self.restart_interval)
                {
                    let sequence = mcu / self.restart_interval - 1;
                    emit(Event::Restart(0xd0 | ((sequence & 7) as u8)))?;
                    dc = [0; 3];
                }
                self.fill(&mut planes, x * stride, y * sy * 8);
                for by in 0..sy {
                    for bx in 0..sx {
                        let block = std::array::from_fn(|index| {
                            let row = by * 8 + index / 8;
                            let column = bx * 8 + index % 8;
                            planes[0][row * stride + column]
                        });
                        token_block(self.quantize(&block, 0), &mut dc[0], 0, &mut emit)?;
                    }
                }
                let chroma_columns = (usize::from(self.width) - x * stride)
                    .min(stride)
                    .div_ceil(sx);
                let chroma_rows = (usize::from(self.height) - y * sy * 8)
                    .min(sy * 8)
                    .div_ceil(sy);
                for component in 1..self.color_count() {
                    let block = std::array::from_fn(|index| {
                        // Extend the reduced chroma grid after box filtering.
                        // For an even edge that repeats the last complete
                        // pair of source samples, rather than its last pixel.
                        let row = sy * (index / 8).min(chroma_rows - 1);
                        let column = sx * (index % 8).min(chroma_columns - 1);
                        let offset = row * stride + column;
                        let plane = &planes[component];
                        match (sx, sy) {
                            (2, 2) => {
                                (plane[offset]
                                    + plane[offset + 1]
                                    + plane[offset + stride]
                                    + plane[offset + stride + 1])
                                    * 0.25
                            }
                            (2, 1) => (plane[offset] + plane[offset + 1]) * 0.5,
                            _ => plane[offset],
                        }
                    });
                    token_block(self.quantize(&block, 1), &mut dc[component], 1, &mut emit)?;
                }
                mcu += 1;
            }
        }
        Some(())
    }

    fn header(&self, apps: &[(u8, Vec<u8>)], codes: &Tables, out: &mut Output) -> Option<()> {
        out.append(&[255, 216])?;
        if !apps.iter().any(|(marker, _)| *marker == 0xe0) {
            segment(out, 0xe0, JFIF)?;
        }
        for (marker, payload) in apps {
            segment(out, *marker, payload)?;
        }
        let count = self.color_count();
        for (table, quantization) in
            self.quantization
                .iter()
                .enumerate()
                .take(if count == 1 { 1 } else { 2 })
        {
            let mut payload = [0; 65];
            payload[0] = table as u8;
            for (destination, index) in payload[1..].iter_mut().zip(ZIGZAG) {
                *destination = quantization[index];
            }
            segment(out, 0xdb, &payload)?;
        }
        let mut frame = [0; 15];
        frame[0] = 8;
        frame[1..3].copy_from_slice(&self.height.to_be_bytes());
        frame[3..5].copy_from_slice(&self.width.to_be_bytes());
        frame[5] = count as u8;
        frame[6..9].copy_from_slice(&[1, ((self.step_x << 4) | self.step_y) as u8, 0]);
        frame[9..].copy_from_slice(&[2, 0x11, 1, 3, 0x11, 1]);
        segment(out, 0xc0, &frame[..6 + 3 * count])?;
        append_tables(codes, out)?;
        if self.restart_interval != 0 {
            segment(out, 0xdd, &(self.restart_interval as u16).to_be_bytes())?;
        }
        let mut scan = [count as u8, 1, 0, 2, 0x11, 3, 0x11, 0, 0, 0];
        let tail = 1 + 2 * count;
        scan[tail..tail + 3].copy_from_slice(&[0, 63, 0]);
        segment(out, 0xda, &scan[..tail + 3])
    }
}

fn transform(samples: &[f32; 8], weights: &[[f32; 4]; 8]) -> [f32; 8] {
    let even: [f32; 4] = std::array::from_fn(|x| samples[x] + samples[7 - x]);
    let odd: [f32; 4] = std::array::from_fn(|x| samples[x] - samples[7 - x]);
    std::array::from_fn(|index| {
        let input = if index % 2 == 0 { &even } else { &odd };
        let kernel = weights[index];
        input[0] * kernel[0] + input[1] * kernel[1] + input[2] * kernel[2] + input[3] * kernel[3]
    })
}

fn magnitude(value: i16) -> (u8, u16) {
    let abs = value.unsigned_abs();
    let len = (u16::BITS - abs.leading_zeros()) as u8;
    let bits = if value < 0 { (1 << len) - 1 - abs } else { abs };
    (len, bits)
}

fn token_block(
    block: [i16; 64],
    predictor: &mut i16,
    table: usize,
    emit: &mut impl FnMut(Event) -> Option<()>,
) -> Option<()> {
    let (bits, value) = magnitude(block[0] - *predictor);
    emit(Event::Symbol {
        table,
        symbol: bits,
        bits,
        value,
    })?;
    *predictor = block[0];
    let mut zeroes = 0;
    let ac = DC_TABLES + table;
    for coefficient in block.into_iter().skip(1) {
        if coefficient == 0 {
            zeroes += 1;
            continue;
        }
        while zeroes >= 16 {
            emit(Event::Symbol {
                table: ac,
                symbol: 240,
                bits: 0,
                value: 0,
            })?;
            zeroes -= 16;
        }
        let (bits, value) = magnitude(coefficient);
        emit(Event::Symbol {
            table: ac,
            symbol: (zeroes << 4) | bits,
            bits,
            value,
        })?;
        zeroes = 0;
    }
    if zeroes != 0 {
        emit(Event::Symbol {
            table: ac,
            symbol: 0,
            bits: 0,
            value: 0,
        })?;
    }
    Some(())
}

fn segment(out: &mut Output, marker: u8, payload: &[u8]) -> Option<()> {
    let len = u16::try_from(payload.len().checked_add(2)?).ok()?;
    out.append(&[255, marker])?;
    out.append(&len.to_be_bytes())?;
    out.append(payload)
}

/// Encode interleaved baseline JPEG with optimized Huffman tables.
pub fn encode_baseline(
    pixels: &[u8],
    width: usize,
    height: usize,
    channels: usize,
    quality: u8,
    sampling: ChromaSubsampling,
    apps: &[(u8, Vec<u8>)],
) -> Result<Vec<u8>, EncodeError> {
    let source = validated_source(pixels, width, height, channels, quality, sampling, apps)?;
    let frequencies =
        frequencies(&source).ok_or_else(|| error("compressed image exceeds addressable memory"))?;
    write_jpeg(&source, apps, &frequencies)
        .ok_or_else(|| error("compressed image exceeds addressable memory"))
}

/// Twice transform one MCU at a time. Working memory is independent of
/// image height. The caller retains the input and returned coded bytes.
pub fn encode_baseline_low_memory(
    pixels: &[u8],
    width: usize,
    height: usize,
    channels: usize,
    quality: u8,
    sampling: ChromaSubsampling,
    apps: &[(u8, Vec<u8>)],
) -> Result<Vec<u8>, EncodeError> {
    let source = validated_source(pixels, width, height, channels, quality, sampling, apps)?;
    let frequencies = count_symbols(&source, 0..source.mcu_rows)
        .ok_or_else(|| error("compressed image exceeds addressable memory"))?;
    write_jpeg(&source, apps, &frequencies)
        .ok_or_else(|| error("compressed image exceeds addressable memory"))
}

fn validated_source<'a>(
    pixels: &'a [u8],
    width: usize,
    height: usize,
    channels: usize,
    quality: u8,
    sampling: ChromaSubsampling,
    apps: &[(u8, Vec<u8>)],
) -> Result<Source<'a>, EncodeError> {
    let source = Source::new(pixels, width, height, channels, quality, sampling)?;
    if apps
        .iter()
        .any(|(marker, payload)| !(0xe0..=0xef).contains(marker) || payload.len() > 65_533)
    {
        return Err(error(
            "APP markers must be 0xE0..=0xEF with payloads no larger than 65533 bytes",
        ));
    }
    Ok(source)
}

fn count_symbols(source: &Source<'_>, rows: std::ops::Range<usize>) -> Option<Box<Frequencies>> {
    let mut counts = empty_frequencies();
    source.walk(rows, |event| {
        if let Event::Symbol { table, symbol, .. } = event {
            counts[table][usize::from(symbol)] += 1;
        }
        Some(())
    })?;
    Some(counts)
}

fn frequencies(source: &Source<'_>) -> Option<Box<Frequencies>> {
    #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
    if source.restart_interval != 0 {
        use rayon::prelude::*;

        let band_rows = source.restart_interval / source.mcu_columns;
        let bands = source.mcu_rows.div_ceil(band_rows);
        return (0..bands)
            .into_par_iter()
            .map(|band| {
                let start = band * band_rows;
                let end = (start + band_rows).min(source.mcu_rows);
                count_symbols(source, start..end)
            })
            .try_reduce(empty_frequencies, |mut left, right| {
                for (a, b) in left.iter_mut().flatten().zip(right.iter().flatten()) {
                    *a += b;
                }
                Some(left)
            });
    }
    count_symbols(source, 0..source.mcu_rows)
}

fn write_jpeg(
    source: &Source<'_>,
    apps: &[(u8, Vec<u8>)],
    frequencies: &Frequencies,
) -> Option<Vec<u8>> {
    let mut tables = std::array::from_fn(|_| None);
    for (table, used) in tables.iter_mut().zip(frequencies) {
        if used.iter().any(|&count| count > 0) {
            *table = Some(optimal(used)?);
        }
    }

    let metadata = apps.iter().fold(0_usize, |total, (_, bytes)| {
        total.saturating_add(bytes.len() + 4)
    });
    let blocks = source.step_x * source.step_y + source.color_count() - 1;
    let capacity = source
        .mcu_columns
        .saturating_mul(source.mcu_rows)
        .saturating_mul(blocks * 512)
        .saturating_add(metadata)
        .saturating_add(4096)
        .min(isize::MAX as usize);
    let mut output = Output::new(Vec::new(), capacity);
    source.header(apps, &tables, &mut output)?;
    source.walk(0..source.mcu_rows, |event| match event {
        Event::Restart(marker) => {
            output.end_interval()?;
            output.append(&[255, marker])
        }
        Event::Symbol {
            table,
            symbol,
            bits,
            value,
        } => {
            let code = tables[table].as_ref()?.codes[usize::from(symbol)];
            output.push(
                (u32::from(code.bits) << bits) | u32::from(value),
                code.len + bits,
            )
        }
    })?;
    output.end_interval()?;
    output.append(&[255, 217])?;
    Some(output.bytes)
}
