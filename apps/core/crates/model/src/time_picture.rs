//! Read timestamps entered in XFA time pictures.

use std::str::CharIndices;

/// A token boundary is a UTF-8 scalar, except for a run of one time field letter.
struct Tokens<'a> {
    picture: &'a str,
    boundaries: std::iter::Peekable<CharIndices<'a>>,
}

impl<'a> Tokens<'a> {
    fn new(picture: &'a str) -> Self {
        Self { picture, boundaries: picture.char_indices().peekable() }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let (begin, value) = self.boundaries.next()?;
        if matches!(value, 'H' | 'h' | 'M' | 's' | 't') {
            while self.boundaries.next_if(|&(_, next)| value == next).is_some() {}
        }
        let end = self.boundaries.peek().map_or(self.picture.len(), |&(index, _)| index);
        self.picture.get(begin..end)
    }
}

pub fn time_tokens(pattern: &str) -> Vec<String> {
    Tokens::new(pattern).map(str::to_owned).collect()
}

pub fn pattern_to_canonical(text: &str, pattern: &str) -> Option<String> {
    let mut first = None;
    for_each_time(text, pattern, |time| {
        first = Some(time);
        false
    });
    first.map(|[h, m, s]| format!("{h:02}:{m:02}:{s:02}"))
}

pub fn time_pattern_is_ambiguous(text: &str, pattern: &str) -> bool {
    let mut first = None;
    let mut ambiguous = false;
    for_each_time(text, pattern, |time| {
        if let Some(previous) = first {
            ambiguous = previous != time;
            !ambiguous
        } else {
            first = Some(time);
            true
        }
    });
    ambiguous
}

enum Rule<'a> {
    Digits { field: usize, wide: bool, twelve: bool },
    Marker,
    Whitespace,
    Literal(&'a str),
}

fn validate(pattern: &str) -> Option<Vec<Rule<'_>>> {
    let mut used = 0;
    Tokens::new(pattern)
        .map(|token| {
            let field: u8 = match token.as_bytes().first()? {
                b'H' | b'h' => 1,
                b'M' => 2,
                b's' => 4,
                b't' => 8,
                _ => 0,
            };
            if used & field != 0 {
                return None;
            }
            used |= field;
            Some(match (field, token.len()) {
                (1 | 2 | 4, 1 | 2) => Rule::Digits { field: field.trailing_zeros() as usize, wide: token.len() == 2, twelve: token.starts_with('h') },
                (8, 1 | 2) => Rule::Marker,
                (0, 1) if token == " " => Rule::Whitespace,
                _ => Rule::Literal(token),
            })
        })
        .collect()
}

#[derive(Clone, Copy, Default)]
struct Clock {
    hour: Option<u8>,
    minute: u8,
    second: u8,
    twelve: bool,
    evening: bool,
}

impl Clock {
    fn finish(self) -> Option<[u8; 3]> {
        let mut hour = self.hour?;
        if self.twelve {
            if !(1..=12).contains(&hour) {
                return None;
            }
            hour = hour % 12 + u8::from(self.evening) * 12;
        }
        (hour < 24 && self.minute < 60 && self.second < 60).then_some([hour, self.minute, self.second])
    }
}

#[derive(Clone, Copy)]
struct Reading<'a> {
    rest: &'a str,
    clock: Clock,
    position: usize,
}

impl<'a> Reading<'a> {
    fn number(self, width: usize, field: usize, twelve: bool) -> Option<Self> {
        let bytes = self.rest.as_bytes().get(..width)?;
        let mut number = 0;
        for &digit in bytes {
            if !digit.is_ascii_digit() {
                return None;
            }
            number = number * 10 + digit - b'0';
        }
        let mut clock = self.clock;
        match field {
            0 => {
                clock.hour = Some(number);
                clock.twelve = twelve;
            }
            1 => clock.minute = number,
            _ => clock.second = number,
        }
        Some(Self { rest: self.rest.get(width..)?, clock, ..self })
    }
}

fn for_each_time(text: &str, pattern: &str, mut visit: impl FnMut([u8; 3]) -> bool) {
    let Some(rules) = validate(pattern) else { return };
    let mut options = Vec::new();
    let mut reading = Reading { rest: text.trim(), clock: Clock::default(), position: 0 };
    loop {
        if let Some(rule) = rules.get(reading.position) {
            reading.position += 1;
            let next = match rule {
                Rule::Digits { field, wide, twelve } => {
                    if !wide && let Some(short) = reading.number(1, *field, *twelve) {
                        options.push(short);
                    }
                    reading.number(2, *field, *twelve)
                }
                Rule::Marker => {
                    let bytes = reading.rest.as_bytes();
                    if let Some(b'a' | b'A' | b'p' | b'P') = bytes.first() {
                        reading.clock.evening = matches!(bytes[0], b'p' | b'P');
                        let width = if matches!(bytes.get(1), Some(b'm' | b'M')) { 2 } else { 1 };
                        reading.rest.get(width..).map(|rest| Reading { rest, ..reading })
                    } else {
                        None
                    }
                }
                Rule::Whitespace => Some(Reading { rest: reading.rest.trim_start(), ..reading }),
                Rule::Literal(literal) => reading.rest.strip_prefix(literal).map(|rest| Reading { rest, ..reading }),
            };
            if let Some(next) = next {
                reading = next;
                continue;
            }
        } else if reading.rest.is_empty()
            && let Some(time) = reading.clock.finish()
            && !visit(time)
        {
            return;
        }
        // Only the three numeric fields branch, with the widest reading tried first.
        let Some(alternate) = options.pop() else { return };
        reading = alternate;
    }
}

#[cfg(test)]
mod ambiguity_tests {
    use super::*;

    #[test]
    fn reports_only_distinct_valid_readings_without_changing_normal_parse() {
        assert_eq!(pattern_to_canonical("111", "HM").as_deref(), Some("11:01:00"));
        assert!(time_pattern_is_ambiguous("111", "HM"));
        assert!(!time_pattern_is_ambiguous("000", "HM"));
        assert!(!time_pattern_is_ambiguous("0111", "HM"));
        assert!(!time_pattern_is_ambiguous("999", "HM"));
        assert!(!time_pattern_is_ambiguous("111", "HHMHH"));
    }

    #[test]
    fn unicode_literals_and_compact_time_pictures() {
        assert_eq!(time_tokens("h時MM分 tt"), ["h", "時", "MM", "分", " ", "tt"]);
        assert_eq!(pattern_to_canonical("1時05分\u{a0}pm", "h時MM分 tt").as_deref(), Some("13:05:00"));
        assert_eq!(pattern_to_canonical("905", "HMM").as_deref(), Some("09:05:00"));
        assert_eq!(pattern_to_canonical("12pm", "ht").as_deref(), Some("12:00:00"));
        assert_eq!(pattern_to_canonical("12am", "ht").as_deref(), Some("00:00:00"));
        assert!(pattern_to_canonical("0am", "ht").is_none());
        assert!(pattern_to_canonical("9é", "H").is_none());
    }
}
