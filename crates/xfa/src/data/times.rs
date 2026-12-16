//! XFA time fields (#8411): a time picture clause as an Acrobat time pattern, and a time of day
//! between its canonical form in the data (`HH:MM:SS`, XFA 3.3 "Canonical Format", p. 1046) and
//! that pattern.

use super::Field;
use crate::model::Ui;
use baya_pdf_model::time_picture::time_tokens;
pub(crate) use baya_pdf_model::time_picture::{pattern_to_canonical, time_pattern_is_ambiguous};

/// The pattern a time field without a time picture shows and is typed in: the canonical form.
pub(crate) const CANONICAL_TIME: &str = "HH:MM:ss";

/// The Acrobat time pattern (`AFTime_FormatEx` letters: `h`/`hh` and `H`/`HH` hours, `M`/`MM`
/// minutes, `s`/`ss` seconds, `tt` AM or PM) of an XFA time picture clause such as
/// `time{h:MM A}` (XFA 3.3, "Time Pictures", pp. 1173–1174), or `None` when it isn't one or has
/// a symbol this doesn't read (`k`, `K`, `FFF`, zones, quoted text).
pub(crate) fn time_letters(picture: &str) -> Option<String> {
    // Of several alternatives, the first: the one a field shows and keeps its value in.
    let first = crate::picture::alternatives(picture).next()?;
    let inner = first.trim().strip_prefix("time")?.trim_start().strip_prefix('{')?.strip_suffix('}')?;
    let mut output = String::with_capacity(inner.len());
    let mut hours = false;
    for run in inner.as_bytes().chunk_by(|a, b| a == b) {
        let symbol = run[0];
        match symbol {
            b'H' | b'h' | b'M' | b'S' if run.len() <= 2 => {
                hours |= matches!(symbol, b'H' | b'h');
                let target = if symbol == b'S' { 's' } else { char::from(symbol) };
                output.extend(std::iter::repeat_n(target, run.len()));
            }
            b'A' if run.len() == 1 => output.push_str("tt"),
            b':' | b'.' | b' ' | b'-' | b',' => output.extend(std::iter::repeat_n(char::from(symbol), run.len())),
            _ => return None,
        }
    }
    hours.then_some(output)
}

/// Whether `f` holds a time of day: a date-time widget whose value is a `<time/>` or whose edit
/// or display picture is a time picture.
fn pictures(field: &Field) -> impl Iterator<Item = &str> {
    field.picture.as_deref().into_iter().chain(field.display_picture.as_deref())
}
pub(crate) fn is_time_field(f: &Field) -> bool {
    f.ui == Ui::DateTimeEdit && (f.time || pictures(f).any(is_time_picture))
}

/// Whether the first alternative of `picture` is a time clause alone (`time{…}`), not a date and
/// time picture such as `time{HH:MM} date{YYYY-MM-DD}`, which stays a date field.
fn is_time_picture(picture: &str) -> bool {
    let Some(clause) = crate::picture::alternatives(picture).next() else { return false };
    let Some((head, body)) = clause.trim().split_once('{') else { return false };
    head.trim_end() == "time" && body.trim_end().strip_suffix('}').is_some_and(|inside| !inside.contains('}'))
}

/// The pattern a time field is typed in: its edit picture's, else its display picture's, else
/// the canonical one.
pub(crate) fn time_pattern(f: &Field) -> String {
    pictures(f).find_map(time_letters).unwrap_or_else(|| CANONICAL_TIME.into())
}

/// A canonical time (`HH:MM:SS`, `HH:MM`, `HH`, their basic forms `HHMMSS` and `HHMM`, with
/// optional `.FFF` milliseconds and a zone, which are dropped) as hours, minutes and seconds.
fn read_canonical(text: &str) -> Option<(u32, u32, u32)> {
    let trimmed = text.trim();
    let mut time = trimmed.strip_suffix('Z').unwrap_or(trimmed);
    if let Some((clock, zone)) = time.split_once(['+', '-']) {
        let mut digits = 0;
        for byte in zone.bytes() {
            match byte {
                b'0'..=b'9' => digits += 1,
                b':' => {}
                _ => return None,
            }
        }
        if !matches!(digits, 2 | 4) {
            return None;
        }
        time = clock;
    }
    if let Some((clock, ms)) = time.split_once('.') {
        if ms.len() != 3 || !ms.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        time = clock;
    }
    let separated = time.as_bytes().contains(&b':');
    let mut input = time.as_bytes();
    let mut values = [0; 3];
    for (at, value) in values.iter_mut().enumerate() {
        let [a @ b'0'..=b'9', b @ b'0'..=b'9', rest @ ..] = input else { return None };
        *value = u32::from(a - b'0') * 10 + u32::from(b - b'0');
        if *value >= [24, 60, 60][at] {
            return None;
        }
        if rest.is_empty() {
            return Some((values[0], values[1], values[2]));
        }
        input = if separated { rest.strip_prefix(b":")? } else { rest };
    }
    None
}

/// The canonical time `canonical` shown in `pattern` (`14:30:00` in `h:MM tt` → `2:30 PM`). A
/// value that isn't a canonical time comes back as it is: XFA keeps input no picture reads
/// (p. 156), and a data value is read canonically first, whatever order the picture puts its
/// fields in.
pub(crate) fn canonical_to_pattern(canonical: &str, pattern: &str) -> String {
    let Some(time) = read_canonical(canonical) else { return canonical.into() };
    render_time(time, pattern)
}

fn render_time((hour, minute, second): (u32, u32, u32), pattern: &str) -> String {
    use std::fmt::Write;
    let component = |token: &str| match token {
        "H" | "HH" => Some(hour),
        "h" | "hh" => Some((hour + 11) % 12 + 1),
        "M" | "MM" => Some(minute),
        "s" | "ss" => Some(second),
        _ => None,
    };
    let tokens = time_tokens(pattern);
    let mut adjacent = false;
    let mut output = String::with_capacity(pattern.len());
    let mut stream = tokens.iter().map(String::as_str).peekable();
    while let Some(token) = stream.next() {
        if let Some(value) = component(token) {
            let width = if adjacent || stream.peek().is_some_and(|s| component(s).is_some()) { 2 } else { token.len() };
            let _ = write!(output, "{value:0width$}");
            adjacent = true;
        } else {
            adjacent = false;
            match token {
                "tt" => output.push_str(if hour < 12 { "AM" } else { "PM" }),
                "t" => output.push(if hour < 12 { 'A' } else { 'P' }),
                text => output.push_str(text),
            }
        }
    }
    output
}

/// Whether a time field showing `text` in `pattern` still holds the data value `old`: `old` is a
/// canonical time and shows as `text`. Then `old` stays in the data as it is, with the seconds,
/// fraction or zone the pattern doesn't show.
pub(crate) fn shows_data_time(old: &str, text: &str, pattern: &str) -> bool {
    read_canonical(old).is_some_and(|clock| render_time(clock, pattern) == text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_pictures_become_acrobat_time_patterns() {
        assert_eq!(time_letters("time{h:MM A}").as_deref(), Some("h:MM tt"));
        assert_eq!(time_letters("time{HH:MM:SS}").as_deref(), Some("HH:MM:ss"));
        assert_eq!(time_letters("time{hh.MM}").as_deref(), Some("hh.MM"));
        assert_eq!(time_letters("time{HH:MM}|time{HHMM}").as_deref(), Some("HH:MM"), "the first alternative");
        // The general pattern parser accepts these literals, but XFA picture conversion does not
        // emit them as widget formats: unsupported pictures fall back to the canonical pattern.
        assert_eq!(pattern_to_canonical("09m05S30", "HHmMMSss").as_deref(), Some("09:05:30"));
        assert_eq!(time_letters("time{HHmMMSss}"), None);
        let unsupported = Field { picture: Some("time{HHmMMSss}".into()), ..Field::default() };
        assert_eq!(time_pattern(&unsupported), CANONICAL_TIME);
        // Symbols this doesn't read, and pictures that aren't time pictures.
        for p in ["time{HH:MM:SS.FFF}", "time{k:MM}", "time{HH:MM Z}", "date{YYYY-MM-DD}", "time{MM:SS}", "HH:MM", "date{YYYYMMDD}|time{HH:MM}"] {
            assert_eq!(time_letters(p), None, "{p}");
        }
    }

    #[test]
    fn times_go_between_the_canonical_form_and_a_pattern() {
        for (canonical, pattern, shown) in [
            ("14:30:00", "h:MM tt", "2:30 PM"),
            ("00:05:09", "h:MM:ss tt", "12:05:09 AM"),
            ("12:00:00", "hh:MM tt", "12:00 PM"),
            ("09:07:00", "HH:MM", "09:07"),
            ("23:59:59", "H.MM.ss", "23.59.59"),
        ] {
            assert_eq!(canonical_to_pattern(canonical, pattern), shown, "{canonical} in {pattern}");
            assert_eq!(pattern_to_canonical(shown, pattern).as_deref(), Some(canonical), "{shown} in {pattern}");
        }
        // Other canonical spellings read too: basic form, milliseconds, zones.
        for canonical in ["143000", "14:30", "14:30:00.250", "14:30:00Z", "14:30:00+01:00", "14:30:00-0500", "1430"] {
            assert_eq!(canonical_to_pattern(canonical, "h:MM tt"), "2:30 PM", "{canonical}");
        }
        for text in ["14:30:00.2", "14:30:00.25", "14:30:00.2500", "14:30:00.é00"] {
            assert_eq!(canonical_to_pattern(text, "h:MM tt"), text, "invalid fraction stays as text");
        }
        // Adjacent short tokens must not change the meaning on a later read.
        for (canonical, pattern, shown) in [("01:11:00", "HM", "0111"), ("11:01:00", "HM", "1101"), ("09:05:07", "HMs", "090507")] {
            assert_eq!(canonical_to_pattern(canonical, pattern), shown);
            assert_eq!(pattern_to_canonical(shown, pattern).as_deref(), Some(canonical));
        }
        // Typing is forgiving about case and the space before AM/PM.
        assert_eq!(pattern_to_canonical("2:30pm", "h:MM tt").as_deref(), Some("14:30:00"));
        assert_eq!(pattern_to_canonical("2:30 p", "h:MM tt").as_deref(), Some("14:30:00"));
        // Not times: left as they are, and not read.
        for text in ["", "soon", "25:00:00", "14:60", "2026-03-05"] {
            assert_eq!(canonical_to_pattern(text, "h:MM tt"), text, "{text}");
        }
        // A one-letter number takes one digit when the next number needs the other.
        for (text, pattern, canonical) in [
            ("905", "HMM", "09:05:00"),
            ("1430", "HMM", "14:30:00"),
            ("1430", "HHMM", "14:30:00"),
            ("9:05", "H:MM", "09:05:00"),
            ("959", "HM", "09:59:00"),
            ("230PM", "hMMtt", "14:30:00"),
        ] {
            assert_eq!(pattern_to_canonical(text, pattern).as_deref(), Some(canonical), "{text} in {pattern}");
        }
        // A data value is read canonically, whatever order the picture puts its fields in.
        assert_eq!(canonical_to_pattern("09:14:23", "HH:ss:MM"), "09:23:14");
        assert_eq!(pattern_to_canonical("09:23:14", "HH:ss:MM").as_deref(), Some("09:14:23"));
        for (text, pattern) in [("13:30 PM", "h:MM tt"), ("2:30", "h:MM tt"), ("24:00", "HH:MM"), ("2:30 PM extra", "h:MM tt")] {
            assert_eq!(pattern_to_canonical(text, pattern), None, "{text} in {pattern}");
        }
    }

    #[test]
    fn a_pattern_from_a_file_is_read_in_bounded_time_and_depth() {
        // Run where a hang or a stack overflow fails the test rather than stalling it.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Repeated one-letter numbers once meant trying two widths each: some 2^31 ways here,
            // none of which reads the `x`.
            let repeated = pattern_to_canonical(&format!("{}x", "9".repeat(48)), &"HM".repeat(16));
            // A long run of literal text once meant a call per character.
            let colons = ":".repeat(200_000);
            let long = pattern_to_canonical(&format!("9{colons}05"), &format!("H{colons}MM"));
            let _ = tx.send((repeated, long));
        });
        let (repeated, long) = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("reads in bounded time");
        assert_eq!(repeated, None, "a pattern with more than one hour isn't read");
        assert_eq!(long.as_deref(), Some("09:05:00"));
        for p in ["HH:MM:HH", "h:MM tt tt", "HH:MM:ss:s"] {
            assert_eq!(pattern_to_canonical("09:05:00", p), None, "{p}");
        }
        // Literal letters aren't numbers: one `S` or `m` beside the seconds and minutes is fine.
        assert_eq!(pattern_to_canonical("09m05S30", "HHmMMSss").as_deref(), Some("09:05:30"));
    }

    #[test]
    fn a_field_showing_its_data_time_keeps_that_data() {
        for (old, text) in [("14:30:00Z", "2:30 PM"), ("08:15:00.250", "8:15 AM"), ("14:30:45", "2:30 PM"), ("1430", "2:30 PM")] {
            assert!(shows_data_time(old, text, "h:MM tt"), "{old} as {text}");
        }
        // Changed, or not a canonical time in the data.
        for (old, text) in [("14:30:00", "2:31 PM"), ("9:05 PM", "9:05 PM"), ("", "")] {
            assert!(!shows_data_time(old, text, "h:MM tt"), "{old} as {text}");
        }
    }

    #[test]
    fn only_a_time_clause_alone_makes_a_time_field() {
        for p in ["time{h:MM A}", " time {HH:MM}", "time{HH:MM}|date{YYYY-MM-DD}", "time{k:MM}"] {
            assert!(is_time_picture(p), "{p}");
        }
        for p in ["time{HH:MM} date{YYYY-MM-DD}", "date{YYYY-MM-DD} time{HH:MM}", "date{YYYY-MM-DD}", "HH:MM", ""] {
            assert!(!is_time_picture(p), "{p}");
        }
    }
}
