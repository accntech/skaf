use super::path::template_field;
use super::{Field, Template};

/// The date letters (`yyyy-mm-dd`, `yyyymmdd`) of an XFA date picture clause such as
/// `date{YYYY-MM-DD}`, or `None` when it has none this reads (empty, or with symbols beyond
/// years, months, days and separators).
pub(crate) fn date_letters(picture: &str) -> Option<String> {
    let content = picture.split_once('{').and_then(|(_, tail)| tail.split_once('}')).map_or(picture, |(body, _)| body).trim();
    if content.is_empty() {
        return None;
    }
    let mut output = String::with_capacity(content.len());
    for symbol in content.bytes() {
        output.push(char::from(match symbol {
            b'Y' | b'M' | b'D' | b'J' => symbol.to_ascii_lowercase(),
            b'E' => b'd',
            b'-' | b'/' | b'.' | b',' | b' ' | b':' => symbol,
            _ => return None,
        }));
    }
    Some(output)
}

/// The date letters of `f`'s data picture, when it holds a whole date. A data picture without a
/// year, a month or a day can't hold the date the field shows, so such a field's data keeps
/// ISO dates.
pub(crate) fn data_date_letters(f: &Field) -> Option<String> {
    let pattern = date_letters(f.data_picture.as_deref()?)?;
    let mut seen = 0u8;
    for piece in tokens(&pattern) {
        seen |= match piece {
            Token::Year(2 | 4) => 1,
            Token::Month(1 | 2) => 2,
            Token::Day(1 | 2) => 4,
            _ => 0,
        };
        if seen == 7 {
            break;
        }
    }
    (seen == 7).then_some(pattern)
}

/// A date as the data holds it, written in `data_pattern` (the field's data picture), read as
/// an ISO date. A value that doesn't match, or a field without a data picture, is taken as it
/// is: the data holds ISO dates by default.
pub(crate) fn data_to_iso(value: &str, data_pattern: Option<&str>) -> String {
    data_pattern.and_then(|p| pattern_to_iso(value, p)).unwrap_or_else(|| value.to_string())
}

/// An ISO date as the data should hold it: in `data_pattern` when the field has one and the
/// date reads back from it unchanged (a two-digit year holds only 1930 to 2029), else as ISO.
pub(crate) fn iso_to_data(iso: String, data_pattern: Option<&str>) -> String {
    let Some(pattern) = data_pattern else {
        return iso;
    };
    let candidate = iso_to_pattern(&iso, pattern);
    if pattern_to_iso(&candidate, pattern).is_some_and(|date| date == iso) { candidate } else { iso }
}

/// The date letters of the data picture of the field `som` names, when it has one.
pub(super) fn data_date_pattern(tpl: Option<&Template>, som: &str) -> Option<String> {
    tpl.and_then(|t| template_field(t, som)).and_then(data_date_letters)
}

/// The century split of a two-digit year (`yy`), XFA picture clauses' default: `00` to `29` are
/// 2000 to 2029 and `30` to `99` are 1930 to 1999 (XFA 3.3, chapter 26, Picture Clause Reference,
/// p. 1171, which makes 30 the default and lets the century split be set otherwise).
const CENTURY_SPLIT: u32 = 30;

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// The weekday (0 = Sunday) of a proleptic Gregorian date.
fn weekday(y: u32, m: u32, d: u32) -> usize {
    // March starts the computational year, so leap days always fall at its end.
    let year = i64::from(y) - i64::from(m <= 2);
    let march_month = (i64::from(m) + 9).rem_euclid(12);
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + (153 * march_month + 2) / 5 + i64::from(d) - 1;
    (days + 3).rem_euclid(7) as usize
}

/// The index and length of the name in `names` that `text` starts with (ignoring case),
/// cut to `abbr` letters when that is set.
fn name_at(text: &str, names: &[&str], abbr: bool) -> Option<(usize, usize)> {
    for (index, name) in names.iter().enumerate() {
        let width = if abbr { 3 } else { name.len() };
        if let Some((prefix, want)) = text.as_bytes().get(..width).zip(name.as_bytes().get(..width))
            && prefix.eq_ignore_ascii_case(want)
        {
            return Some((index, width));
        }
    }
    None
}

#[derive(Clone, Copy)]
enum Token<'a> {
    Year(usize),
    Month(usize),
    Day(usize),
    Literal(&'a str),
}

fn tokens(mut input: &str) -> impl Iterator<Item = Token<'_>> {
    std::iter::from_fn(move || {
        let ch = input.chars().next()?;
        let first = ch.to_ascii_lowercase();
        let count = if matches!(first, 'y' | 'm' | 'd') {
            input.as_bytes().iter().take_while(|&&b| b.to_ascii_lowercase() == first as u8).count()
        } else {
            ch.len_utf8()
        };
        let (word, rest) = input.split_at(count);
        input = rest;
        Some(match first {
            'y' => Token::Year(count),
            'm' => Token::Month(count),
            'd' => Token::Day(count),
            _ => Token::Literal(word),
        })
    })
}

pub(crate) fn date_tokens(pattern: &str) -> Vec<String> {
    tokens(pattern)
        .map(|t| match t {
            Token::Year(n) => "y".repeat(n),
            Token::Day(n) => "d".repeat(n),
            Token::Month(n) => "m".repeat(n),
            Token::Literal(s) => s.into(),
        })
        .collect()
}

pub fn iso_to_pattern(iso: &str, pattern: &str) -> String {
    use std::fmt::Write;
    let mut components = iso.trim().split('-');
    let mut next = || components.next()?.parse::<u32>().ok();
    let (Some(y), Some(m), Some(d)) = (next(), next(), next()) else { return iso.into() };
    if components.next().is_some() {
        return iso.into();
    }
    let mut out = String::with_capacity(pattern.len());
    for token in tokens(pattern) {
        match token {
            Token::Year(4) => {
                let _ = write!(out, "{y:04}");
            }
            Token::Year(2) => {
                let _ = write!(out, "{:02}", y % 100);
            }
            Token::Month(n @ 1..=2) | Token::Day(n @ 1..=2) => {
                let value = if matches!(token, Token::Day(_)) { d } else { m };
                let _ = write!(out, "{value:0n$}");
            }
            Token::Month(n @ 3..=4) | Token::Day(n @ 3..=4) => {
                let name = if matches!(token, Token::Day(_)) {
                    WEEKDAYS[weekday(y, m, d)]
                } else {
                    let Some(&name) = m.checked_sub(1).and_then(|i| MONTHS.get(i as usize)) else { return iso.into() };
                    name
                };
                out.push_str(if n == 3 { &name[..3] } else { name });
            }
            Token::Literal(literal) => out.push_str(literal),
            _ => return iso.into(),
        }
    }
    out
}

pub fn pattern_to_iso(text: &str, pattern: &str) -> Option<String> {
    let mut rest = text.trim();
    let (mut year, mut month, mut day, mut expected) = (None, None, None, None);
    for token in tokens(pattern) {
        match token {
            Token::Literal(word) => rest = rest.strip_prefix(word)?,
            Token::Day(n @ 3..=4) | Token::Month(n @ 3..=4) => {
                let day_name = matches!(token, Token::Day(_));
                let names = if day_name { WEEKDAYS.as_slice() } else { MONTHS.as_slice() };
                let (i, used) = name_at(rest, names, n == 3)?;
                if day_name {
                    expected = Some(i);
                } else {
                    month = Some(i as u32 + 1);
                }
                rest = &rest[used..];
            }
            Token::Year(n @ (2 | 4)) | Token::Month(n @ 1..=2) | Token::Day(n @ 1..=2) => {
                let max = if n == 1 { 2 } else { n };
                let count = rest.bytes().take(max).take_while(u8::is_ascii_digit).count();
                if count == 0 || (n > 1 && count < n) {
                    return None;
                }
                let (digits, remaining) = rest.split_at(count);
                let value = digits.parse::<u32>().ok()?;
                rest = remaining;
                match token {
                    Token::Year(2) => year = Some(if value < CENTURY_SPLIT { 2000 + value } else { 1900 + value }),
                    Token::Year(_) => year = Some(value),
                    Token::Month(_) => month = Some(value),
                    _ => day = Some(value),
                }
            }
            _ => return None,
        }
    }
    let (y, m, d) = (year?, month?, day?);
    (rest.is_empty() && (1..=12).contains(&m) && (1..=31).contains(&d) && expected.is_none_or(|w| w == weekday(y, m, d)))
        .then(|| format!("{y:04}-{m:02}-{d:02}"))
}
