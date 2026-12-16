use super::MAX_STRING;

// ── lexer ───────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
    Newline,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    pub(super) tok: Tok,
    pub(super) line: usize,
}

const OPS: [&str; 20] = ["<=", ">=", "==", "<>", "..", "(", ")", "[", "]", ".", ",", "=", "<", ">", "+", "-", "*", "/", "&", "|"];

pub(super) fn lex(src: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut rest = src;
    let mut line = 1;
    let mut depth = 0usize;
    while let Some(ch) = rest.chars().next() {
        let start = line;
        let tail = &rest[ch.len_utf8()..];
        let (token, next) = match ch {
            '\n' => {
                line += 1;
                if depth == 0 {
                    tokens.push(Token { tok: Tok::Newline, line });
                }
                rest = tail;
                continue;
            }
            ' ' | '\t' | '\r' => {
                rest = tail;
                continue;
            }
            ';' | '/' if ch == ';' || tail.starts_with('/') => {
                rest = tail.find('\n').map_or("", |end| &tail[end..]);
                continue;
            }
            '"' => {
                let (value, next) = string(tail, &mut line)?;
                (Tok::Str(value), next)
            }
            ch if ch.is_ascii_digit() || (ch == '.' && tail.starts_with(|c: char| c.is_ascii_digit())) => {
                let end = number_length(rest, line)?;
                let value = rest[..end].parse().map_err(|_| format!("line {line}: bad number {}", &rest[..end]))?;
                (Tok::Num(value), &rest[end..])
            }
            '!' => (Tok::Ident("!".into()), tail),
            ch if ident(ch) => {
                let end = tail.find(|c: char| !(ident(c) || c.is_alphanumeric())).unwrap_or(tail.len());
                (Tok::Ident(rest[..ch.len_utf8() + end].into()), &tail[end..])
            }
            _ => {
                let op = OPS.iter().copied().find(|op| rest.starts_with(op)).ok_or_else(|| format!("line {line}: unexpected character {ch:?}"))?;
                match op {
                    "(" | "[" => depth += 1,
                    ")" | "]" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                (Tok::Op(op), &rest[op.len()..])
            }
        };
        tokens.push(Token { tok: token, line: start });
        rest = next;
    }
    tokens.extend([Token { tok: Tok::Newline, line }, Token { tok: Tok::Eof, line }]);
    Ok(tokens)
}

fn ident(c: char) -> bool {
    matches!(c, '_' | '$') || c.is_alphabetic()
}

fn exponent(s: &str) -> usize {
    let Some(tail) = s.strip_prefix(['e', 'E']) else { return 0 };
    let digits = tail.strip_prefix(['-', '+']).unwrap_or(tail);
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    if count == 0 || digits[count..].starts_with(|c: char| ident(c) || c.is_alphanumeric()) { 0 } else { s.len() - digits.len() + count }
}

fn number_length(src: &str, line: usize) -> Result<usize, String> {
    let whole = src.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = &src[whole..];
    if let Some(fraction) = rest.strip_prefix('.')
        && !fraction.starts_with('.')
        && (!fraction.starts_with(ident) || exponent(fraction) > 0)
    {
        let width = fraction.bytes().take_while(u8::is_ascii_digit).count();
        rest = &fraction[width..];
        if rest.strip_prefix('.').is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())) {
            return Err(format!("line {line}: bad number"));
        }
    }
    Ok(src.len() - rest.len() + exponent(rest))
}

fn escape(src: &str) -> Option<(char, usize)> {
    let (digits, width) = match src.as_bytes().get(1)? {
        b'u' => (4, 6),
        b'U' => (8, 10),
        _ => return None,
    };
    let hex = |s: &str| s.bytes().all(|c| c.is_ascii_hexdigit()).then(|| u32::from_str_radix(s, 16).ok()).flatten();
    let high = hex(src.get(2..2 + digits)?)?;
    if digits == 4 && (0xd800..=0xdbff).contains(&high) {
        let second = src.get(width..)?.strip_prefix("\\u")?.get(..4)?;
        let low = hex(second)?;
        if !(0xdc00..=0xdfff).contains(&low) {
            return None;
        }
        Some((char::from_u32(0x10000 + (high - 0xd800) * 1024 + (low - 0xdc00))?, 12))
    } else {
        Some((char::from_u32(high)?, width))
    }
}

fn string<'a>(mut rest: &'a str, line: &mut usize) -> Result<(String, &'a str), String> {
    let mut out = String::new();
    while let Some(ch) = rest.chars().next() {
        if let Some(tail) = rest.strip_prefix('"') {
            if let Some(next) = tail.strip_prefix('"') {
                out.push('"');
                rest = next;
            } else {
                return Ok((out, tail));
            }
        } else if ch == '\\'
            && let Some((value, width)) = escape(rest)
        {
            out.push(value);
            rest = &rest[width..];
        } else {
            *line += usize::from(ch == '\n');
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
        if out.len() > MAX_STRING {
            return Err(format!("line {line}: a string is too long"));
        }
    }
    Err(format!("line {line}: unterminated string"))
}
