//! SEARCH accepts Excel wildcards. FIND treats its pattern literally.
use super::super::Scalar;

#[derive(Clone, Copy)]
enum Token {
    Many,
    One,
    Exact(char),
}

fn tokens(pattern: &str) -> Vec<Token> {
    let mut result = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        result.push(match c {
            '~' if matches!(chars.peek(), Some('?' | '*' | '~')) => {
                Token::Exact(chars.next().unwrap_or('~'))
            }
            '?' => Token::One,
            '*' => Token::Many,
            _ => Token::Exact(c),
        });
    }
    result
}

pub(super) fn find(
    pattern: &str,
    source: &str,
    start: usize,
    wildcard: bool,
) -> Result<usize, Scalar> {
    let offset = source
        .char_indices()
        .map(|(i, _)| i)
        .chain([source.len()])
        .nth(start)
        .ok_or(Scalar::Error("#VALUE!"))?;
    let source = &source[offset..];
    if !wildcard {
        return source
            .find(pattern)
            .map(|i| start + source[..i].chars().count() + 1)
            .ok_or(Scalar::Error("#VALUE!"));
    }
    let pattern = tokens(pattern);
    let source: Vec<_> = source.chars().collect();
    if pattern.len().saturating_mul(source.len()) > 8_000_000 {
        return Err(Scalar::Unknown);
    }
    // Each entry answers whether the remaining pattern can match a prefix at
    // this position. A star consumes either nothing or one more character.
    let mut matches = vec![true; source.len() + 1];
    for token in pattern.into_iter().rev() {
        match token {
            Token::Many => {
                for i in (0..source.len()).rev() {
                    matches[i] |= matches[i + 1];
                }
            }
            _ => {
                for (i, &c) in source.iter().enumerate() {
                    matches[i] = matches[i + 1]
                        && match token {
                            Token::One => true,
                            Token::Exact(needle) => c.to_lowercase().eq(needle.to_lowercase()),
                            Token::Many => return Err(Scalar::Unknown),
                        };
                }
                matches[source.len()] = false;
            }
        }
    }
    matches
        .iter()
        .position(|&b| b)
        .map(|i| start + i + 1)
        .ok_or(Scalar::Error("#VALUE!"))
}
