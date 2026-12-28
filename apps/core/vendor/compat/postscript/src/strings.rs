use crate::{Error, Result, whitespace};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Encoding {
    Literal,
    Hexadecimal,
    Base85,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct String<'a> {
    encoding: Encoding,
    bytes: &'a [u8],
}

impl<'a> String<'a> {
    pub(crate) fn literal(bytes: &'a [u8]) -> Self {
        Self {
            encoding: Encoding::Literal,
            bytes,
        }
    }

    pub(crate) fn hexadecimal(bytes: &'a [u8]) -> Self {
        Self {
            encoding: Encoding::Hexadecimal,
            bytes,
        }
    }

    pub(crate) fn ascii85(bytes: &'a [u8]) -> Self {
        Self {
            encoding: Encoding::Base85,
            bytes,
        }
    }

    pub fn decode_into(&self, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        match self.encoding {
            Encoding::Literal => literal(self.bytes, out),
            Encoding::Hexadecimal => hexadecimal(self.bytes, out),
            Encoding::Base85 => base85(self.bytes, out),
        }
    }

    pub fn decode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.decode_into(&mut out)?;
        Ok(out)
    }
}

pub(crate) fn hex(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(Error::SyntaxError),
    }
}

fn hexadecimal(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.try_reserve(input.len().div_ceil(2))
        .map_err(|_| Error::LimitCheck)?;
    let mut digits = input.iter().copied().filter(|byte| !whitespace(*byte));
    while let Some(high) = digits.next() {
        let low = digits.next().map(hex).transpose()?.unwrap_or_default();
        out.push(hex(high)? << 4 | low);
    }
    Ok(())
}

fn octal(byte: u8) -> Option<u8> {
    (b'0'..=b'7').contains(&byte).then(|| byte - b'0')
}

fn literal(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.try_reserve(input.len())
        .map_err(|_| Error::LimitCheck)?;
    let mut chars = input.iter().copied().peekable();
    while let Some(byte) = chars.next() {
        match byte {
            b'\r' | b'\n' => {
                while matches!(chars.peek(), Some(b'\r' | b'\n')) {
                    chars.next();
                }
                out.push(b'\n');
            }
            b'\\' => {
                let next = chars.next().ok_or(Error::SyntaxError)?;
                let code = match next {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'f' => 12,
                    b'\r' | b'\n' => {
                        while matches!(chars.peek(), Some(b'\r' | b'\n')) {
                            chars.next();
                        }
                        continue;
                    }
                    b'0'..=b'7' => {
                        let mut value = next - b'0';
                        for _ in 0..2 {
                            let Some(digit) = chars.peek().copied().and_then(octal) else {
                                break;
                            };
                            chars.next();
                            value = (value << 3) | digit;
                        }
                        value
                    }
                    other => other,
                };
                out.push(code);
            }
            byte => out.push(byte),
        }
    }
    Ok(())
}

#[derive(Default)]
struct Base85Word {
    digits: u8,
    value: u32,
}

impl Base85Word {
    fn push(&mut self, digit: u8) -> Result<()> {
        self.digits += 1;
        self.value = self
            .value
            .checked_mul(85)
            .and_then(|value| value.checked_add(u32::from(digit)))
            .ok_or(Error::SyntaxError)?;
        Ok(())
    }

    fn flush(&mut self, out: &mut Vec<u8>) -> Result<()> {
        if self.digits == 0 {
            return Ok(());
        }
        if self.digits == 1 {
            return Err(Error::SyntaxError);
        }
        let width = usize::from(self.digits) - 1;
        while self.digits < 5 {
            self.push(84)?;
        }
        out.try_reserve(width).map_err(|_| Error::LimitCheck)?;
        out.extend_from_slice(&self.value.to_be_bytes()[..width]);
        *self = Self::default();
        Ok(())
    }
}

fn base85(input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let mut word = Base85Word::default();
    for byte in input.iter().copied().filter(|&byte| !whitespace(byte)) {
        match byte {
            b'!'..=b'u' => {
                word.push(byte - b'!')?;
                if word.digits == 5 {
                    word.flush(out)?;
                }
            }
            b'z' => {
                word.flush(out)?;
                out.try_reserve(4).map_err(|_| Error::LimitCheck)?;
                out.extend_from_slice(&[0; 4]);
            }
            b'~' => break,
            _ => return Err(Error::SyntaxError),
        }
    }
    word.flush(out)
}
