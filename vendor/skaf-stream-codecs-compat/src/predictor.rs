use crate::{CodecError, Failure, Params, Step};

struct Row {
    colors: usize,
    depth: usize,
    samples: usize,
    bytes: usize,
    pixel_bytes: usize,
}

impl Row {
    fn new(p: &Params) -> Result<Self, String> {
        let positive = |label, value| {
            usize::try_from(value)
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("invalid {label} {value}"))
        };
        let colors = positive("Colors", p.colors)?;
        let columns = positive("Columns", p.columns)?;
        let depth = match p.bits_per_component {
            n @ (1 | 2 | 4 | 8 | 16) => n as usize,
            n => return Err(format!("invalid BitsPerComponent {n}")),
        };
        let samples = colors
            .checked_mul(columns)
            .ok_or("scanline exceeds platform size")?;
        let bytes = samples
            .checked_mul(depth)
            .ok_or("scanline exceeds platform size")?
            .div_ceil(8);
        let pixel_bytes = colors
            .checked_mul(depth)
            .ok_or("pixel exceeds platform size")?
            .div_ceil(8);
        Ok(Self {
            colors,
            depth,
            samples,
            bytes,
            pixel_bytes,
        })
    }

    fn tiff(&self, data: &mut [u8], encoding: bool) {
        let mask = ((1u32 << self.depth) - 1) as u16;
        for row in data.chunks_mut(self.bytes) {
            let count = self.samples.min(row.len().saturating_mul(8) / self.depth);
            for step in self.colors..count {
                let sample = if encoding {
                    count - 1 - (step - self.colors)
                } else {
                    step
                };
                let bit = sample * self.depth;
                let previous = (sample - self.colors) * self.depth;
                let value = read_sample(row, bit, self.depth, mask);
                let left = read_sample(row, previous, self.depth, mask);
                let value = if encoding {
                    value.wrapping_sub(left)
                } else {
                    value.wrapping_add(left)
                };
                let byte = bit / 8;
                if self.depth == 16 {
                    row[byte..byte + 2].copy_from_slice(&value.to_be_bytes());
                } else {
                    let shift = 8 - self.depth - bit % 8;
                    row[byte] =
                        (row[byte] & !(mask << shift) as u8) | ((value & mask) << shift) as u8;
                }
            }
        }
    }
}

fn read_sample(row: &[u8], bit: usize, depth: usize, mask: u16) -> u16 {
    let byte = bit / 8;
    if depth == 16 {
        u16::from_be_bytes([row[byte], row[byte + 1]])
    } else {
        u16::from(row[byte] >> (8 - depth - bit % 8)) & mask
    }
}

fn png_at(row: &[u8], previous: &[u8], i: usize, pixel: usize, filter: u8) -> u8 {
    let before = i.checked_sub(pixel);
    let left = before.map_or(0, |j| row[j]);
    let above = previous.get(i).copied().unwrap_or(0);
    match filter {
        0 => 0,
        1 => left,
        2 => above,
        3 => ((u16::from(left) + u16::from(above)) / 2) as u8,
        _ => {
            let diagonal = before.and_then(|j| previous.get(j)).copied().unwrap_or(0);
            let estimate = i16::from(left) + i16::from(above) - i16::from(diagonal);
            let a = estimate.abs_diff(i16::from(left));
            let b = estimate.abs_diff(i16::from(above));
            let c = estimate.abs_diff(i16::from(diagonal));
            if a <= b && a <= c {
                left
            } else if b <= c {
                above
            } else {
                diagonal
            }
        }
    }
}

pub fn decode(p: &Params, mut data: Vec<u8>, name: &'static str, rows: Option<usize>) -> Step {
    if p.predictor == 1 {
        return Ok(data);
    }
    let row = Row::new(p).map_err(|reason| Failure::corrupt(name, reason, Vec::new()))?;
    if p.predictor == 2 {
        row.tiff(&mut data, false);
        return Ok(data);
    }
    if !(10..=15).contains(&p.predictor) {
        return Err(Failure::corrupt(
            name,
            format!("invalid Predictor {}", p.predictor),
            Vec::new(),
        ));
    }
    if rows.is_some_and(|n| row.bytes.checked_mul(n) == Some(data.len())) && !data.is_empty() {
        return Err(Failure::corrupt(
            name,
            "PNG predictor rows carry no filter-type bytes",
            data,
        ));
    }
    let mut read = 0;
    let mut written = 0usize;
    while read < data.len() {
        let filter = data[read];
        if filter > 4 {
            data.truncate(written);
            return Err(Failure::corrupt(
                name,
                format!("invalid PNG row filter {filter}"),
                data,
            ));
        }
        read += 1;
        let length = row.bytes.min(data.len() - read);
        data.copy_within(read..read + length, written);
        let (before, current) = data.split_at_mut(written);
        let previous = written
            .checked_sub(row.bytes)
            .map_or(&[][..], |start| &before[start..]);
        let current = &mut current[..length];
        for i in 0..length {
            current[i] =
                current[i].wrapping_add(png_at(current, previous, i, row.pixel_bytes, filter));
        }
        written += length;
        read += length;
    }
    data.truncate(written);
    Ok(data)
}

pub fn encode(p: &Params, data: &[u8]) -> Result<Vec<u8>, CodecError> {
    if p.predictor == 1 {
        return Ok(data.to_vec());
    }
    let row = Row::new(p).map_err(CodecError::Unsupported)?;
    if p.predictor == 2 {
        let mut output = data.to_vec();
        row.tiff(&mut output, true);
        return Ok(output);
    }
    if !(10..=15).contains(&p.predictor) {
        return Err(CodecError::Unsupported(format!(
            "invalid Predictor {}",
            p.predictor
        )));
    }
    let size = data
        .len()
        .checked_add(data.len().div_ceil(row.bytes))
        .ok_or(CodecError::LimitExceeded(usize::MAX))?;
    let mut output = Vec::new();
    output
        .try_reserve(size)
        .map_err(|_| CodecError::LimitExceeded(size))?;
    let mut previous = &[][..];
    for line in data.chunks(row.bytes) {
        let filter = if p.predictor == 15 {
            (0..=4)
                .min_by_key(|&filter| {
                    line.iter().enumerate().fold(0usize, |score, (i, &sample)| {
                        let residual =
                            sample.wrapping_sub(png_at(line, previous, i, row.pixel_bytes, filter));
                        score.saturating_add((residual as i8).unsigned_abs() as usize)
                    })
                })
                .unwrap_or(0)
        } else {
            (p.predictor - 10) as u8
        };
        output.push(filter);
        output.extend(line.iter().enumerate().map(|(i, &sample)| {
            sample.wrapping_sub(png_at(line, previous, i, row.pixel_bytes, filter))
        }));
        previous = line;
    }
    Ok(output)
}
