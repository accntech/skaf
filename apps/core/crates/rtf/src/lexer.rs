//! Streaming, borrowed tokens. Binary payloads never enter the structural scanner.

// RTF payloads may hold document text, images, or attached files. Keep
// token diagnostics bounded even for a single enormous binary control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escape {
    CodePage(u8),
    Control(u8),
    OptionalDestination,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Token<'a> {
    Open,
    Close,
    Word { name: &'a str, param: Option<i32> },
    Escape(Escape),
    Text(&'a [u8]),
    Bin(&'a [u8]),
}

impl std::fmt::Debug for Token<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open => f.write_str("Open"),
            Self::Close => f.write_str("Close"),
            Self::Escape(value) => value.fmt(f),
            Self::Word { name, param } => f.debug_struct("Word").field("name", &name.get(..name.len().min(64))).field("param", param).finish(),
            Self::Bin(bytes) | Self::Text(bytes) => {
                let kind = if matches!(self, Self::Bin(_)) { "Bin" } else { "Text" };
                f.debug_struct(kind).field("bytes", &bytes.len()).finish()
            }
        }
    }
}

#[test]
fn debug_output_omits_run_and_attachment_bytes() {
    let bytes = [42; 65536];
    for unit in [Token::Text(&bytes), Token::Bin(&bytes)] {
        let summary = format!("{unit:?}");
        assert!(summary.contains("65536") && summary.len() < 40 && !summary.contains("42"));
    }
}

pub fn is_rtf(bytes: &[u8]) -> bool {
    // Match only the signature. The parser still validates version, groups
    // and payloads. Skip leading whitespace only when it is actually present.
    const MAGIC: &[u8] = b"{\\rtf";
    match bytes.first() {
        Some(b'{') => bytes.starts_with(MAGIC),
        Some(c) if c.is_ascii_whitespace() => bytes.trim_ascii_start().starts_with(MAGIC),
        _ => false,
    }
}

#[derive(Clone)]
pub struct Tokens<'a> {
    original: &'a [u8],
    rest: &'a [u8],
    next: NextToken,
}

#[derive(Clone, Copy)]
enum NextToken {
    Syntax,
    Binary(usize),
}

impl std::fmt::Debug for Tokens<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let binary = match self.next {
            NextToken::Syntax => None,
            NextToken::Binary(bytes) => Some(bytes),
        };
        f.debug_struct("Tokens")
            .field("offset", &self.offset())
            .field("remaining", &self.rest.len())
            .field("binary", &binary)
            .finish()
    }
}

impl<'a> Tokens<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Self {
            original: input,
            rest: input,
            next: NextToken::Syntax,
        }
    }

    pub fn offset(&self) -> usize {
        self.original.len() - self.rest.len()
    }

    fn take(&mut self, bytes: usize) -> &'a [u8] {
        let (head, tail) = self.rest.split_at(bytes.min(self.rest.len()));
        self.rest = tail;
        head
    }

    /// Read arbitrary-length numbers in a single pass without constructing
    /// a temporary string. One past u32::MAX is a distinct overflow state.
    fn number(&mut self, name: &str) -> Option<i32> {
        let negative = self.rest.first() == Some(&b'-');
        let start = usize::from(negative);
        let mut input = self.rest.get(start..)?;
        if !input.first()?.is_ascii_digit() {
            return None;
        }
        const TOO_BIG: u64 = u32::MAX as u64 + 1;
        let mut magnitude = 0u64;
        while let [digit @ b'0'..=b'9', tail @ ..] = input {
            magnitude = (magnitude * 10 + u64::from(*digit - b'0')).min(TOO_BIG);
            input = tail;
        }
        self.rest = input;
        if negative {
            return Some(-(magnitude.min(1 << 31) as i64) as i32);
        }
        let packed_time = matches!(name, "revdttm" | "revdttmdel" | "crdate" | "prdate" | "atndate");
        if packed_time && magnitude < TOO_BIG { Some(magnitude as i32) } else { Some(magnitude.min(i32::MAX as u64) as i32) }
    }

    fn control_word(&mut self) -> Token<'a> {
        let width = self.rest.iter().take(32).take_while(|c| c.is_ascii_alphabetic()).count();
        let name = std::str::from_utf8(self.take(width)).unwrap_or_default();
        let param = self.number(name);
        if self.rest.starts_with(b" ") {
            self.take(1);
        }
        if name == "bin" {
            self.next = param
                .and_then(|n| usize::try_from(n).ok())
                .map_or(NextToken::Syntax, NextToken::Binary);
        }
        Token::Word { name, param }
    }
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) enum HexPair {
    #[default]
    Empty,
    High(u8),
}

impl HexPair {
    pub(crate) fn append(&mut self, data: &[u8], out: &mut Vec<u8>, limit: usize) -> bool {
        for nibble in data.iter().copied().filter_map(nibble) {
            match std::mem::take(self) {
                Self::Empty => *self = Self::High(nibble),
                Self::High(high) => {
                    if out.len() >= limit {
                        return false;
                    }
                    out.push((high << 4) | nibble);
                }
            }
        }
        true
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if let NextToken::Binary(size) = std::mem::replace(&mut self.next, NextToken::Syntax) {
            return Some(Token::Bin(self.take(size)));
        }
        loop {
            let first = *self.rest.first()?;
            let result = match first {
                b'\r' | b'\n' | 0 => {
                    self.take(1);
                    continue;
                }
                b'{' | b'}' => {
                    self.take(1);
                    if first == b'{' { Token::Open } else { Token::Close }
                }
                b'\\' => {
                    self.take(1);
                    let next = *self.rest.first()?;
                    if next.is_ascii_alphabetic() {
                        self.control_word()
                    } else {
                        self.take(1);
                        match next {
                            b'*' => Token::Escape(Escape::OptionalDestination),
                            b'\'' => {
                                let Some(hi) = self.rest.first().and_then(|&b| nibble(b)) else { continue };
                                self.take(1);
                                let Some(lo) = self.rest.first().and_then(|&b| nibble(b)) else { continue };
                                self.take(1);
                                Token::Escape(Escape::CodePage((hi << 4) | lo))
                            }
                            b'\r' | b'\n' => {
                                if next == b'\r' && self.rest.starts_with(b"\n") {
                                    self.take(1);
                                }
                                Token::Word { name: "par", param: None }
                            }
                            _ => Token::Escape(Escape::Control(next)),
                        }
                    }
                }
                _ => {
                    let width = self.rest.iter().position(|b| matches!(*b, b'{' | b'}' | b'\\' | b'\r' | b'\n' | 0)).unwrap_or(self.rest.len());
                    Token::Text(self.take(width))
                }
            };
            return Some(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_blobs_remain_opaque_and_bad_hex_preserves_braces() {
        let mut tokens = Tokens::new(br"{\rtf1\bin3 {}\ \'a}");
        assert_eq!(tokens.next(), Some(Token::Open));
        assert_eq!(tokens.next(), Some(Token::Word { name: "rtf", param: Some(1) }));
        assert_eq!(tokens.next(), Some(Token::Word { name: "bin", param: Some(3) }));
        assert_eq!(tokens.next(), Some(Token::Bin(b"{}\\")));
        assert_eq!(tokens.next(), Some(Token::Text(b" ")));
        assert_eq!(tokens.next(), Some(Token::Close));
    }
}

#[test]
fn numeric_overflow_distinguishes_packed_dates_and_preserves_the_delimiter() {
    let input = format!("\\revdttm4294967295\\revdttm4294967296\\a-{}\\z-!", "9".repeat(100_000));
    let tokens: Vec<_> = Tokens::new(input.as_bytes()).collect();
    assert_eq!(
        tokens,
        [
            Token::Word { name: "revdttm", param: Some(-1) },
            Token::Word { name: "revdttm", param: Some(i32::MAX) },
            Token::Word { name: "a", param: Some(i32::MIN) },
            Token::Word { name: "z", param: None },
            Token::Text(b"-!"),
        ]
    );
}
