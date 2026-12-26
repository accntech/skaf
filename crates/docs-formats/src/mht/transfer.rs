//! Body transfer decoders. Output is allocated only for resources the importer uses.

use std::borrow::Cow;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Encoding {
    #[default]
    Identity,
    Base64,
    QuotedPrintable,
}

impl Encoding {
    pub(super) fn from_header(value: &str) -> Self {
        let scheme = value.split([' ', '\t', ';', '(']).next().unwrap_or("");
        if scheme.eq_ignore_ascii_case("base64") {
            Self::Base64
        } else if scheme.eq_ignore_ascii_case("quoted-printable") {
            Self::QuotedPrintable
        } else {
            Self::Identity
        }
    }

    pub(super) fn decode(self, wire: &[u8], budget: usize) -> Option<Cow<'_, [u8]>> {
        match self {
            Self::Identity => (wire.len() <= budget).then_some(Cow::Borrowed(wire)),
            Self::Base64 => base64(wire, budget).map(Cow::Owned),
            Self::QuotedPrintable => quoted_printable(wire, budget).map(Cow::Owned),
        }
    }
}

struct Output {
    data: Vec<u8>,
    limit: usize,
}

impl Output {
    fn new(guess: usize, limit: usize) -> Self {
        // Avoid reserving a large output buffer for padded or malformed input.
        Self { data: Vec::with_capacity(guess.min(limit).min(16 * 1024)), limit }
    }

    fn extend(&mut self, bytes: &[u8]) -> Option<()> {
        if bytes.len() > self.limit - self.data.len() {
            return None;
        }
        // Keep the requested capacity inside the decoded budget.
        let wanted = self.data.len() + bytes.len();
        if wanted > self.data.capacity() {
            let reserve = self.data.capacity().max(16).saturating_mul(2).max(wanted).min(self.limit);
            self.data.try_reserve_exact(reserve - self.data.len()).ok()?;
        }
        self.data.extend_from_slice(bytes);
        Some(())
    }
}

fn base64(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Output::new(input.len() / 4 * 3, limit);
    let mut value = 0u16;
    let mut bits = 0;
    for &byte in input {
        let sextet = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                value = 0;
                bits = 0;
                continue;
            }
            // RFC 2045 ignores line breaks and other characters outside the alphabet.
            _ => continue,
        };
        value = (value << 6) | u16::from(sextet);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.extend(&[(value >> bits) as u8])?;
            value &= (1 << bits) - 1;
        }
    }
    Some(out.data)
}

pub(super) fn hex_pair(a: u8, b: u8) -> Option<u8> {
    fn hex(n: u8) -> Option<u8> {
        match n {
            b'0'..=b'9' => Some(n - b'0'),
            b'A'..=b'F' => Some(n - b'A' + 10),
            b'a'..=b'f' => Some(n - b'a' + 10),
            _ => None,
        }
    }
    Some(hex(a)? * 16 + hex(b)?)
}

fn quoted_printable(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Output::new(input.len(), limit);
    for line in input.split_inclusive(|&byte| byte == b'\n') {
        let (text, newline) = if let Some(text) = line.strip_suffix(b"\r\n") {
            (text, b"\r\n".as_slice())
        } else if let Some(text) = line.strip_suffix(b"\n") {
            (text, b"\n".as_slice())
        } else {
            (line, b"".as_slice())
        };
        let end = text.iter().rposition(|&b| !matches!(b, b' ' | b'\t')).map_or(0, |i| i + 1);
        let text = &text[..end];
        let soft = text.strip_suffix(b"=").or_else(|| if newline.is_empty() { text.strip_suffix(b"=\r") } else { None });
        let mut text = soft.unwrap_or(text);
        while let Some(next) = text.iter().position(|&b| b == b'=') {
            out.extend(&text[..next])?;
            text = &text[next..];
            match text {
                [b'=', a, b, rest @ ..] if hex_pair(*a, *b).is_some() => {
                    out.extend(&[hex_pair(*a, *b)?])?;
                    text = rest;
                }
                _ => {
                    out.extend(b"=")?;
                    text = &text[1..];
                }
            }
        }
        out.extend(text)?;
        if soft.is_none() {
            out.extend(newline)?;
        }
    }
    Some(out.data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_common_mime_wrapping_without_exceeding_the_decoded_budget() {
        assert_eq!(base64(b"SGk= S*Gk=\r\n", 4).as_deref(), Some(b"HiHi".as_slice()));
        assert!(base64(b"SGk=SGk=", 3).is_none());
        assert_eq!(base64(b"YWI", 2).as_deref(), Some(b"ab".as_slice()));
        assert_eq!(quoted_printable(b"caf=E9= \t\r\n =3D\t\n=ZZ =", 11).as_deref(), Some(b"caf\xe9 =\n=ZZ ".as_slice()));
        assert!(quoted_printable(b"=31=32=33", 2).is_none());
    }
}
