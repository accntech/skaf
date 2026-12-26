use std::fmt;

#[derive(Debug)]
pub enum CodecError {
    Corrupt {
        filter: &'static str,
        detail: String,
    },
    LimitExceeded(usize),
    Unsupported(String),
    Spent,
}
impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt { filter, detail } => write!(f, "{filter}: corrupt data: {detail}"),
            Self::LimitExceeded(max) => {
                write!(f, "decoded output exceeds the limit of {max} bytes")
            }
            Self::Unsupported(reason) => write!(f, "unsupported filter: {reason}"),
            Self::Spent => f.write_str("more image decoding than one operation may do"),
        }
    }
}
impl std::error::Error for CodecError {}

#[derive(Debug)]
pub struct Failure {
    pub error: CodecError,
    pub partial: Vec<u8>,
    pub discarded: usize,
}
impl Failure {
    pub fn corrupt(filter: &'static str, detail: impl Into<String>, partial: Vec<u8>) -> Self {
        Self {
            error: CodecError::Corrupt {
                filter,
                detail: detail.into(),
            },
            partial,
            discarded: 0,
        }
    }
    pub fn limit(max: usize) -> Self {
        Self {
            error: CodecError::LimitExceeded(max),
            partial: Vec::new(),
            discarded: 0,
        }
    }
}
pub type Step = Result<Vec<u8>, Failure>;

pub fn pay(budget: &mut u64, count: u64) -> Result<(), CodecError> {
    if count <= *budget {
        *budget -= count;
        Ok(())
    } else {
        *budget = 0;
        Err(CodecError::Spent)
    }
}
pub fn is_pdf_whitespace(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn append(out: &mut Vec<u8>, bytes: &[u8], max: usize) -> Result<(), Failure> {
    if bytes.len() > max.saturating_sub(out.len()) || out.try_reserve(bytes.len()).is_err() {
        return Err(Failure::limit(max));
    }
    out.extend_from_slice(bytes);
    Ok(())
}

pub mod asciihex {
    use super::*;
    pub fn decode(data: &[u8], max: usize) -> Step {
        let mut out = Vec::new();
        let mut high = None;
        for (i, byte) in data.iter().copied().enumerate() {
            if byte == b'>' {
                break;
            }
            if is_pdf_whitespace(byte) {
                continue;
            }
            let Some(digit) = char::from(byte).to_digit(16).map(|n| n as u8) else {
                return Err(Failure::corrupt(
                    "ASCIIHexDecode",
                    format!("invalid character 0x{byte:02x} at offset {i}"),
                    out,
                ));
            };
            if let Some(h) = high.take() {
                append(&mut out, &[h | digit], max)?;
            } else {
                high = Some(digit << 4);
            }
        }
        if let Some(h) = high {
            append(&mut out, &[h], max)?;
        }
        Ok(out)
    }

    pub fn encode(data: &[u8]) -> Vec<u8> {
        let digits = b"0123456789ABCDEF";
        let mut out = Vec::new();
        for byte in data {
            out.push(digits[usize::from(byte >> 4)]);
            out.push(digits[usize::from(byte & 15)]);
        }
        out.push(b'>');
        out
    }
}

pub mod ascii85 {
    use super::*;

    pub fn decode(data: &[u8], max: usize) -> Step {
        const FILTER: &str = "ASCII85Decode";
        let body = data
            .iter()
            .position(|&b| !is_pdf_whitespace(b))
            .map_or(&[][..], |i| &data[i..]);
        let mut iter = body
            .strip_prefix(b"<~")
            .unwrap_or(body)
            .iter()
            .copied()
            .enumerate();
        let mut value = 0u64;
        let mut digits = 0usize;
        let mut out = Vec::new();
        while let Some((i, byte)) = iter.next() {
            match byte {
                c if is_pdf_whitespace(c) => continue,
                b'~' => {
                    if iter
                        .find(|&(_, b)| !is_pdf_whitespace(b))
                        .is_some_and(|(_, b)| b == b'>')
                    {
                        break;
                    }
                    return Err(Failure::corrupt(FILTER, "invalid end marker", out));
                }
                b'z' if digits == 0 => append(&mut out, &[0; 4], max)?,
                b'!'..=b'u' => {
                    digits += 1;
                    value = value * 85 + u64::from(byte - b'!');
                    if digits == 5 {
                        let Ok(word) = u32::try_from(value) else {
                            return Err(Failure::corrupt(
                                FILTER,
                                format!("group ending at {i} exceeds 2^32"),
                                out,
                            ));
                        };
                        append(&mut out, &word.to_be_bytes(), max)?;
                        digits = 0;
                        value = 0;
                    }
                }
                b'z' => {
                    return Err(Failure::corrupt(
                        FILTER,
                        format!("'z' inside a group at {i}"),
                        out,
                    ));
                }
                _ => {
                    return Err(Failure::corrupt(
                        FILTER,
                        format!("invalid character 0x{byte:02x} at {i}"),
                        out,
                    ));
                }
            }
        }
        if digits == 1 {
            return Err(Failure::corrupt(
                FILTER,
                "final group has a single character",
                out,
            ));
        }
        if digits > 1 {
            for _ in digits..5 {
                value = value * 85 + 84;
            }
            let Ok(word) = u32::try_from(value) else {
                return Err(Failure::corrupt(FILTER, "final group exceeds 2^32", out));
            };
            append(&mut out, &word.to_be_bytes()[..digits - 1], max)?;
        }
        Ok(out)
    }

    pub fn encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for input in data.chunks(4) {
            let mut group = [0; 4];
            group[..input.len()].copy_from_slice(input);
            let mut word = u32::from_be_bytes(group);
            if word == 0 && input.len() == 4 {
                out.push(b'z');
                continue;
            }
            let mut code = [0; 5];
            for c in code.iter_mut().rev() {
                *c = b'!' + (word % 85) as u8;
                word /= 85;
            }
            out.extend_from_slice(&code[..input.len() + 1]);
        }
        out.extend_from_slice(b"~>");
        out
    }
}

pub mod runlength {
    use super::*;
    pub fn decode(data: &[u8], max: usize) -> Step {
        decode_prefix(data, max).map(|(output, _)| output)
    }

    pub fn decode_prefix(data: &[u8], max: usize) -> Result<(Vec<u8>, usize), Failure> {
        const FILTER: &str = "RunLengthDecode";
        let mut out = Vec::new();
        let mut consumed = 0;
        while let Some((&token, rest)) = data.get(consumed..).and_then(<[u8]>::split_first) {
            consumed += 1;
            match token {
                128 => break,
                0..=127 => {
                    let count = usize::from(token) + 1;
                    let Some(bytes) = rest.get(..count) else {
                        return Err(Failure::corrupt(FILTER, "truncated literal run", out));
                    };
                    append(&mut out, bytes, max)?;
                    consumed += count;
                }
                _ => {
                    let Some(&byte) = rest.first() else {
                        return Err(Failure::corrupt(FILTER, "truncated repeat run", out));
                    };
                    let count = 257 - usize::from(token);
                    append(&mut out, &[byte; 128][..count], max)?;
                    consumed += 1;
                }
            }
        }
        Ok((out, consumed))
    }

    pub fn encode_packbits_into(mut data: &[u8], out: &mut Vec<u8>) {
        fn run(data: &[u8]) -> usize {
            data.first().map_or(0, |first| {
                data.iter().take(128).take_while(|v| *v == first).count()
            })
        }
        while !data.is_empty() {
            let repeated = run(data);
            if repeated >= 3 {
                out.extend_from_slice(&[(257 - repeated) as u8, data[0]]);
                data = &data[repeated..];
                continue;
            }
            let mut n = 1;
            while n < data.len().min(128) && run(&data[n..]) < 3 {
                n += 1;
            }
            out.push((n - 1) as u8);
            out.extend_from_slice(&data[..n]);
            data = &data[n..];
        }
    }

    pub fn encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        encode_packbits_into(data, &mut out);
        out.push(128);
        out
    }
}

pub mod lzw {
    use super::*;
    use weezl::{
        BitOrder, LzwStatus,
        decode::{Configuration, Decoder},
        encode::Encoder,
    };

    fn reader(early: bool) -> Decoder {
        let configuration = if early {
            Configuration::with_tiff_size_switch(BitOrder::Msb, 8)
        } else {
            Configuration::new(BitOrder::Msb, 8)
        };
        configuration.with_yield_on_full_buffer(true).build()
    }

    pub fn decode(data: &[u8], early: bool, max: usize) -> Step {
        decode_prefix(data, early, max).map(|(output, _)| output)
    }
    pub fn decode_prefix(
        data: &[u8],
        early: bool,
        max: usize,
    ) -> Result<(Vec<u8>, usize), Failure> {
        let mut decoder = reader(early);
        let mut position = 0;
        let mut output = Vec::new();
        let mut scratch = [0u8; 8192];
        loop {
            let capacity = max
                .saturating_sub(output.len())
                .saturating_add(1)
                .min(scratch.len());
            let step = decoder.decode_bytes(&data[position..], &mut scratch[..capacity]);
            position += step.consumed_in;
            append(&mut output, &scratch[..step.consumed_out], max)?;
            match step.status {
                Ok(LzwStatus::Done) => return Ok((output, position)),
                Err(_) => {
                    return Err(Failure::corrupt(
                        "LZWDecode",
                        "invalid dictionary reference",
                        output,
                    ));
                }
                _ if step.consumed_in == 0 && step.consumed_out == 0 => {
                    return Err(Failure::corrupt("LZWDecode", "missing end of data", output));
                }
                _ => (),
            }
        }
    }

    pub fn encode(data: &[u8], early: bool) -> Vec<u8> {
        let mut encoder = if early {
            Encoder::with_tiff_size_switch(BitOrder::Msb, 8)
        } else {
            Encoder::new(BitOrder::Msb, 8)
        };
        encoder
            .encode(data)
            .expect("byte values fit the 8-bit LZW alphabet")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub predictor: i64,
    pub colors: i64,
    pub bits_per_component: i64,
    pub columns: i64,
    pub early_change: i64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            predictor: 1,
            colors: 1,
            bits_per_component: 8,
            columns: 1,
            early_change: 1,
        }
    }
}

pub mod ccitt;
pub mod jbig2;
mod jbig2_decode;
pub mod predictor;
pub use ccitt::{
    CcittErrorKind, CcittParams, CcittRawOutput, MAX_CCITT_COLUMNS, MAX_G4_COLUMNS,
    decode_ccitt_raw, decode_ccitt_within, encode_g4,
};
pub use jbig2::{
    MAX_JBIG2_COLUMNS, SharedJbig2, encode_jbig2, encode_jbig2_generic, encode_jbig2_shared,
};
pub use jbig2_decode::{MAX_JBIG2_PIXELS, decode_jbig2_within};

#[cfg(test)]
mod transform_tests {
    use super::*;

    #[test]
    fn lzw_width_modes_round_trip_and_obey_the_limit() {
        let bytes: Vec<_> = (0..8192u32)
            .map(|i| i.wrapping_mul(73).rotate_right(i % 17) as u8)
            .collect();
        for early in [false, true] {
            let packed = lzw::encode(&bytes, early);
            assert_eq!(lzw::decode(&packed, early, bytes.len()).unwrap(), bytes);
            let failure = lzw::decode(&packed, early, bytes.len() - 1).unwrap_err();
            assert!(matches!(failure.error, CodecError::LimitExceeded(_)));
        }
    }

    #[test]
    fn png_filter_failure_retains_only_rows_already_restored() {
        let p = Params {
            predictor: 15,
            columns: 2,
            ..Params::default()
        };
        let failure =
            predictor::decode(&p, vec![1, 20, 6, 254, 2, 3], "FlateDecode", None).unwrap_err();
        assert!(matches!(failure.error, CodecError::Corrupt { .. }));
        assert_eq!(failure.partial, [20, 26]);
    }
}
