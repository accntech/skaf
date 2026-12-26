//! Lexical objects used by PDF character maps. The scanner does not execute
//! PostScript. See the Adobe PostScript Language Reference, third edition,
//! section 3.2, for the token and string representation.
#![no_std]
extern crate alloc;

mod strings;
pub use strings::String;

use alloc::vec::Vec;
use core::{fmt, str};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    SyntaxError,
    LimitCheck,
    UnsupportedType,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SyntaxError => "syntaxerror",
            Self::LimitCheck => "limitcheck",
            Self::UnsupportedType => "unsupported type",
        })
    }
}

impl core::error::Error for Error {}
pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Integer(i32),
    Real(f32),
}

impl Number {
    pub fn as_i32(self) -> i32 {
        match self {
            Self::Integer(value) => value,
            Self::Real(value) => value as i32,
        }
    }

    pub fn as_f32(self) -> f32 {
        match self {
            Self::Integer(value) => value as f32,
            Self::Real(value) => value,
        }
    }

    pub fn as_f64(self) -> f64 {
        match self {
            Self::Integer(value) => f64::from(value),
            Self::Real(value) => f64::from(value),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Name<'a> {
    token: &'a [u8],
    literal: bool,
}

impl<'a> Name<'a> {
    pub fn is_literal(&self) -> bool {
        self.literal
    }
    pub fn as_str(&self) -> Option<&'a str> {
        str::from_utf8(self.token).ok()
    }

    pub fn decode_into(&self, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        out.try_reserve(self.token.len())
            .map_err(|_| Error::LimitCheck)?;
        let mut bytes = self.token.iter().copied();
        while let Some(byte) = bytes.next() {
            let byte = if byte == b'#' {
                let high = strings::hex(bytes.next().ok_or(Error::SyntaxError)?)?;
                let low = strings::hex(bytes.next().ok_or(Error::SyntaxError)?)?;
                high << 4 | low
            } else {
                byte
            };
            out.push(byte);
        }
        Ok(())
    }

    pub fn decode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.decode_into(&mut out)?;
        Ok(out)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Array<'a>(&'a [u8]);

impl<'a> Array<'a> {
    pub fn objects(&self) -> Scanner<'a> {
        Scanner::new(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Object<'a> {
    Number(Number),
    Name(Name<'a>),
    String(String<'a>),
    Array(Array<'a>),
}

#[derive(Clone, Debug)]
pub struct Scanner<'a> {
    input: &'a [u8],
    pos: usize,
}

fn whitespace(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn regular(byte: u8) -> bool {
    !whitespace(byte) && !b"()<>[]{}/%".contains(&byte)
}

fn numeric_start(byte: u8) -> bool {
    matches!(byte, b'-' | b'+' | b'.' | b'0'..=b'9')
}

impl<'a> Scanner<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Self { input, pos: 0 }
    }

    pub fn at_end(&mut self) -> bool {
        self.skip_trivia();
        self.pos == self.input.len()
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn rest(&self) -> &'a [u8] {
        &self.input[self.pos..]
    }

    fn consume(&mut self, yes: impl Fn(u8) -> bool) {
        let consumed = self
            .rest()
            .iter()
            .position(|&byte| !yes(byte))
            .unwrap_or(self.rest().len());
        self.pos += consumed;
    }

    fn skip_trivia(&mut self) {
        loop {
            self.consume(whitespace);
            if self.peek() != Some(b'%') {
                break;
            }
            self.consume(|byte| !matches!(byte, b'\r' | b'\n'));
        }
    }

    pub fn parse_object_or_skip(&mut self) -> Result<Object<'a>> {
        self.skip_trivia();
        let at = self.pos;
        let start = self.peek();
        let result = self.parse_object();
        if result.is_err() {
            if start.is_some_and(numeric_start) {
                self.consume(regular);
            }
            if self.pos == at {
                self.next();
            }
        }
        result
    }

    pub fn parse_object(&mut self) -> Result<Object<'a>> {
        // These dictionaries are lexical wrappers around CMap fields.
        // Skip markers iteratively, including long runs of bare markers.
        loop {
            self.skip_trivia();
            if self.rest().starts_with(b"<<") || self.rest().starts_with(b">>") {
                self.pos += 2;
            } else {
                break;
            }
        }

        match self.peek().ok_or(Error::SyntaxError)? {
            b'(' | b'<' => self.string().map(Object::String),
            b'[' => self.array().map(Object::Array),
            b'{' => {
                self.pos += 1;
                Err(Error::UnsupportedType)
            }
            byte if numeric_start(byte) => self.number().map(Object::Number),
            byte if byte == b'/' || regular(byte) => {
                let literal = byte == b'/';
                self.pos += usize::from(literal);
                let start = self.pos;
                self.consume(regular);
                Ok(Object::Name(Name {
                    token: &self.input[start..self.pos],
                    literal,
                }))
            }
            _ => Err(Error::SyntaxError),
        }
    }

    pub fn parse_number(&mut self) -> Result<Number> {
        if let Object::Number(value) = self.parse_object()? {
            Ok(value)
        } else {
            Err(Error::SyntaxError)
        }
    }

    pub fn parse_name(&mut self) -> Result<Name<'a>> {
        if let Object::Name(value) = self.parse_object()? {
            Ok(value)
        } else {
            Err(Error::SyntaxError)
        }
    }

    pub fn parse_string(&mut self) -> Result<String<'a>> {
        if let Object::String(value) = self.parse_object()? {
            Ok(value)
        } else {
            Err(Error::SyntaxError)
        }
    }

    pub fn parse_array(&mut self) -> Result<Array<'a>> {
        if let Object::Array(value) = self.parse_object()? {
            Ok(value)
        } else {
            Err(Error::SyntaxError)
        }
    }

    fn number(&mut self) -> Result<Number> {
        let start = self.pos;
        let signed = matches!(self.peek(), Some(b'+' | b'-'));
        self.pos += usize::from(signed);
        let digits = self.pos;
        self.consume(|b| b.is_ascii_digit());
        let head = &self.input[digits..self.pos];
        if !signed && !head.is_empty() && self.peek() == Some(b'#') {
            let base = str::from_utf8(head)
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| (2..=36).contains(n))
                .ok_or(Error::SyntaxError)?;
            self.pos += 1;
            let radix_start = self.pos;
            self.consume(|b| b.is_ascii_alphanumeric());
            if self.peek().is_some_and(regular) {
                return Err(Error::SyntaxError);
            }
            let value = str::from_utf8(&self.input[radix_start..self.pos])
                .map_err(|_| Error::SyntaxError)?;
            return i32::from_str_radix(value, base)
                .map(Number::Integer)
                .map_err(|_| Error::SyntaxError);
        }

        let decimal = self.peek() == Some(b'.');
        if decimal {
            self.pos += 1;
            self.consume(|b| b.is_ascii_digit());
        }
        if head.is_empty() && !decimal {
            return Err(Error::SyntaxError);
        }
        let exponent = matches!(self.peek(), Some(b'e' | b'E'));
        if exponent {
            self.pos += 1;
            self.pos += usize::from(matches!(self.peek(), Some(b'+' | b'-')));
            self.consume(|b| b.is_ascii_digit());
        }
        if self.peek().is_some_and(regular) {
            return Err(Error::SyntaxError);
        }
        let value = str::from_utf8(&self.input[start..self.pos]).map_err(|_| Error::SyntaxError)?;
        if decimal || exponent {
            value
                .parse()
                .map(Number::Real)
                .map_err(|_| Error::SyntaxError)
        } else {
            value
                .parse()
                .map(Number::Integer)
                .map_err(|_| Error::SyntaxError)
        }
    }

    fn string(&mut self) -> Result<String<'a>> {
        let ascii85 = match self.next() {
            Some(b'(') => {
                let start = self.pos;
                let mut level = 1usize;
                while let Some(byte) = self.next() {
                    match byte {
                        b'\\' => {
                            self.next().ok_or(Error::SyntaxError)?;
                        }
                        b'(' => level += 1,
                        b')' => {
                            level -= 1;
                            if level == 0 {
                                return Ok(String::literal(&self.input[start..self.pos - 1]));
                            }
                        }
                        _ => {}
                    }
                }
                return Err(Error::SyntaxError);
            }
            Some(b'<') if self.peek() == Some(b'~') => {
                self.pos += 1;
                true
            }
            Some(b'<') => false,
            _ => return Err(Error::SyntaxError),
        };
        let start = self.pos;
        let delimiter = if ascii85 { b'~' } else { b'>' };
        self.consume(|byte| byte != delimiter);
        let end = self.pos;
        self.next().ok_or(Error::SyntaxError)?;
        if ascii85 {
            if self.peek() != Some(b'>') {
                return Err(Error::SyntaxError);
            }
            self.pos += 1;
        }
        let content = &self.input[start..end];
        Ok(if ascii85 {
            String::ascii85(content)
        } else {
            String::hexadecimal(content)
        })
    }

    fn array(&mut self) -> Result<Array<'a>> {
        self.pos += 1;
        let start = self.pos;
        let mut level = 1usize;
        loop {
            self.skip_trivia();
            match self.peek().ok_or(Error::SyntaxError)? {
                b'[' => {
                    level += 1;
                    self.pos += 1;
                }
                b']' => {
                    level -= 1;
                    self.pos += 1;
                    if level == 0 {
                        return Ok(Array(&self.input[start..self.pos - 1]));
                    }
                }
                b'<' if self.rest().starts_with(b"<<") => self.pos += 2,
                b'(' | b'<' => {
                    self.string()?;
                }
                _ => self.pos += 1,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_compound_objects_without_executing_them() {
        let mut reader =
            Scanner::new(b"<< /CMap#20Name [\n%example\n<i> (p[) (foo\\737\r\nbar) [ <~z~> ]] >>");
        let name = reader.parse_name().unwrap();
        assert!(name.is_literal());
        assert_eq!(name.decode().unwrap(), b"CMap Name");
        let mut array = reader.parse_array().unwrap().objects();
        assert_eq!(
            array.parse_string().unwrap().decode(),
            Err(Error::SyntaxError)
        );
        assert_eq!(array.parse_string().unwrap().decode().unwrap(), b"p[");
        assert_eq!(
            array.parse_string().unwrap().decode().unwrap(),
            b"foo\xdf\nbar"
        );
        assert_eq!(
            array
                .parse_array()
                .unwrap()
                .objects()
                .parse_string()
                .unwrap()
                .decode()
                .unwrap(),
            [0; 4]
        );
        assert!(reader.parse_object().is_err());
        assert!(reader.at_end());
    }

    #[test]
    fn recovery_advances_over_bad_tokens_and_respects_numbers() {
        let mut reader = Scanner::new(b"/A> 16#ff 9Bad .5 -3.1e2 /Last");
        assert_eq!(reader.parse_name().unwrap().as_str(), Some("A"));
        assert!(reader.parse_object_or_skip().is_err());
        assert_eq!(reader.parse_number(), Ok(Number::Integer(255)));
        assert!(reader.parse_object_or_skip().is_err());
        assert_eq!(reader.parse_number(), Ok(Number::Real(0.5)));
        assert_eq!(reader.parse_number(), Ok(Number::Real(-310.0)));
        assert_eq!(reader.parse_name().unwrap().as_str(), Some("Last"));
        assert!(reader.at_end());
    }

    #[test]
    fn odd_hex_digits_and_literals_follow_string_rules() {
        let mut reader = Scanner::new(b" <4 2f> (one\\\r\ntwo\rthree\\400\\n) ");
        assert_eq!(reader.parse_string().unwrap().decode().unwrap(), b"B\xf0");
        assert_eq!(
            reader.parse_string().unwrap().decode().unwrap(),
            b"onetwo\nthree\0\n"
        );
    }
}
