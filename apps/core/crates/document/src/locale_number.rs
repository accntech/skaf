//! Parse and format the localized numbers shown in document tables.

pub fn decimal_separator(lang: Option<&str>) -> char {
    let mut pieces = lang.unwrap_or("").trim().split(['-', '_']);
    let primary = pieces.next().unwrap_or("");
    let territory = pieces.next().unwrap_or("");
    let matches = |codes: &[&str]| codes.iter().any(|code| territory.eq_ignore_ascii_case(code));
    if primary.eq_ignore_ascii_case("de") && matches(&["CH", "LI"])
        || primary.eq_ignore_ascii_case("it") && matches(&["CH"])
        || primary.eq_ignore_ascii_case("es") && matches(&["419", "CU", "DO", "GT", "HN", "MX", "NI", "PA", "PE", "PR", "SV", "US"])
    {
        return '.';
    }

    // All codes here have two ASCII letters. Use a small folded key so a
    // table with one locale can parse many values without allocating a tag.
    let Ok([first, second]) = <[u8; 2]>::try_from(primary.trim().as_bytes()) else { return '.' };
    match [first.to_ascii_lowercase(), second.to_ascii_lowercase()] {
        [b'a', b'f' | b'z']
        | [b'b', b'e' | b'g' | b's']
        | [b'c', b'a' | b's']
        | [b'd', b'a']
        | [b'd', b'e']
        | [b'e', b'l' | b's' | b't' | b'u']
        | [b'f', b'i' | b'o' | b'r']
        | [b'g', b'l']
        | [b'h', b'r' | b'u' | b'y']
        | [b'i', b'd' | b's' | b't']
        | [b'k', b'a' | b'k' | b'y']
        | [b'l', b'b' | b't' | b'v']
        | [b'm', b'k' | b'n']
        | [b'n', b'b' | b'l' | b'n' | b'o']
        | [b'p', b'l' | b't']
        | [b'r', b'o' | b'u']
        | [b's', b'k' | b'l' | b'q' | b'r' | b'v']
        | [b't', b'r']
        | [b'u', b'k' | b'z']
        | [b'v', b'i'] => ',',
        _ => '.',
    }
}

fn space(ch: char) -> bool {
    matches!(ch, ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}')
}

fn decorative(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '$' | '€' | '£' | '¥' | '¢' | '₽' | '₴' | '₺' | '₹' | '₩' | '₪' | '₫' | '฿' | '₱' | '₸' | '₼' | '₾')
}

fn bare_amount(mut amount: &str) -> &str {
    amount = amount.trim_matches(decorative);
    if let Some(rest) = amount.strip_prefix("B/.").filter(|rest| rest.starts_with(char::is_whitespace)) {
        amount = rest.trim_matches(decorative);
    }
    if let Some(rest) = amount.strip_suffix("B/.").filter(|rest| rest.ends_with(char::is_whitespace)) {
        amount = rest.trim_matches(decorative);
    }
    if let Some((value, unit)) = amount.rsplit_once(space) {
        let len = unit.chars().take(4).count();
        if (1..=3).contains(&len) && unit.chars().all(|ch| ch.is_alphabetic() || ch == '.') {
            amount = value;
        }
    }
    if let Some((code, value)) = amount.split_once(space)
        && code.len() == 3
        && code.bytes().all(|ch| ch.is_ascii_uppercase())
    {
        amount = value;
    }
    amount.trim_matches(decorative)
}

const MAX_AMOUNT_BYTES: usize = 400;

struct Number {
    buffer: [u8; MAX_AMOUNT_BYTES + 4],
    len: usize,
}

impl Number {
    fn new(negative: bool) -> Self {
        let mut buffer = [0; MAX_AMOUNT_BYTES + 4];
        let prefix = if negative { b"-0".as_slice() } else { b"0" };
        buffer[..prefix.len()].copy_from_slice(prefix);
        Self { buffer, len: prefix.len() }
    }

    fn write(&mut self, digits: &[u8]) {
        let next = self.len + digits.len();
        self.buffer[self.len..next].copy_from_slice(digits);
        self.len = next;
    }

    fn integer(&mut self, text: &str, separator: char) -> bool {
        if text.bytes().all(|byte| byte.is_ascii_digit()) {
            self.write(text.as_bytes());
            return true;
        }
        let mut groups = text.split(|ch| ch == separator || matches!(ch, '\'' | '’') || space(ch));
        if let Some(first) = groups.next()
            && (1..=3).contains(&first.len())
            && !first.starts_with('0')
            && first.bytes().all(|byte| byte.is_ascii_digit())
        {
            self.write(first.as_bytes());
            for next in groups {
                if next.len() != 3 || !next.bytes().all(|byte| byte.is_ascii_digit()) {
                    return false;
                }
                self.write(next.as_bytes());
            }
            return true;
        }
        false
    }

    fn finish(mut self, fraction: &str, prefix: usize) -> Option<f64> {
        if !fraction.bytes().all(|byte| byte.is_ascii_digit()) || prefix == self.len && fraction.is_empty() {
            return None;
        }
        self.write(b".");
        self.write(fraction.as_bytes());
        self.write(b"0");
        let value: f64 = std::str::from_utf8(&self.buffer[..self.len]).ok()?.parse().ok()?;
        value.is_finite().then_some(value)
    }
}

/// Interpret punctuation, group separators, currency and percentage labels
/// according to the convention used by table sorting and formulas.
pub fn parse_number(text: &str, lang: Option<&str>) -> Option<f64> {
    parse_amount(text, decimal_separator(lang), true)
}

fn parse_amount(text: &str, decimal: char, can_retry: bool) -> Option<f64> {
    let text = text.trim();
    let mut body = bare_amount(text.strip_suffix('%').unwrap_or(text));
    let &first = body.as_bytes().first()?;
    let negative = body.starts_with(['-', '−', '–']);
    if negative || first == b'+' {
        body = bare_amount(body.get(body.chars().next()?.len_utf8()..)?);
    }
    if body.is_empty() || body.len() > MAX_AMOUNT_BYTES {
        return None;
    }

    let grouping = if decimal == '.' { ',' } else { '.' };
    let split = body.split_once(decimal);
    let (integer, fraction) = split.unwrap_or((body, ""));
    let mut number = Number::new(negative);
    let prefix = number.len;
    if number.integer(integer, grouping) {
        return number.finish(fraction, prefix);
    }

    // A single period doubles as decimal punctuation in a comma locale
    // when the preceding text cannot be read as a grouped integer.
    if can_retry && decimal == ',' && split.is_none() {
        let dot = body.as_bytes().iter().position(|&byte| byte == b'.')?;
        if body.as_bytes()[dot + 1..].contains(&b'.') {
            return None;
        }
        let mut retry = [0u8; MAX_AMOUNT_BYTES + 1];
        let start = usize::from(negative);
        let end = start + body.len();
        retry[0] = b'-';
        retry[start..end].copy_from_slice(body.as_bytes());
        retry[start + dot] = b',';
        return parse_amount(std::str::from_utf8(&retry[..end]).ok()?, decimal, false);
    }
    None
}

pub fn format_number(value: f64, lang: Option<&str>) -> String {
    if !value.is_finite() {
        return String::from("0");
    }
    if value.fract() == 0.0 && value.abs() < 9.2e18 {
        return (value as i64).to_string();
    }
    let mut rendered = format!("{value:.2}");
    if rendered == "-0.00" {
        rendered.remove(0);
    }
    if decimal_separator(lang) == ','
        && let Some(decimal) = rendered.find('.')
    {
        rendered.replace_range(decimal..decimal + 1, ",");
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_and_signs_match_regional_formats() {
        for (tag, amount, expected) in [
            ("pl-PL", "1,5", 1.5),
            ("pl", "3,50", 3.5),
            ("pl", "1 250,00", 1250.0),
            ("pl", "1\u{a0}250,00 zł", 1250.0),
            ("pl", "1.250,00", 1250.0),
            ("pl", "-2,25", -2.25),
            ("pl", "PLN 12", 12.0),
            ("pl", "–2,5", -2.5),
            ("pl", "0.125", 0.125),
            ("pl", "0,125", 0.125),
            ("pl", "1.5", 1.5),
            ("pl", "1.", 1.0),
            ("pl", "10.", 10.0),
            ("pl", "12 %", 12.0),
            ("pl", "12%", 12.0),
            ("en", "$1,250", 1250.0),
            ("en", "PAB 1,250.50", 1250.5),
            ("en", "1,250.50", 1250.5),
            ("en", "1.5", 1.5),
            ("en", "12", 12.),
            ("en", ".5", 0.5),
            ("en", "1.", 1.),
            ("es_ES", "1.234,50", 1234.5),
            ("es-CU", "1.234", 1.234),
            ("es-PE", "1.234", 1.234),
            ("es-PE", "1,234.50", 1234.5),
            ("es-CU", "1,234.50", 1234.5),
            ("de_CH-extra", "1,234.50", 1234.5),
        ] {
            assert_eq!(parse_number(amount, Some(tag)), Some(expected), "{tag} {amount}");
        }
        for (locale, bad) in [("pl", "abc"), ("pl", "1,2,3"), ("pl", "%"), ("pl", "."), ("en", "1,5"), ("en", "0,125")] {
            assert_eq!(parse_number(bad, Some(locale)), None);
        }
        assert_eq!(decimal_separator(Some("de-DE")), ',');
    }

    #[test]
    fn balboa_words_need_space_and_do_not_make_fractions_valid() {
        for (locale, amount) in
            [("en", "B/. 1,234.50"), ("en", "1,234.50 B/."), ("en", "B/.\u{a0}1,234.50"), ("en", "B/. 1,234.50 B/."), ("es-PA", "B/. 1,234.50")]
        {
            assert_eq!(parse_number(amount, Some(locale)), Some(1234.5), "{amount}");
        }
        assert_eq!(parse_number("-B/. 1,234.50", Some("en")), Some(-1234.5));
        assert_eq!(parse_number("-B/. 1 250,50", Some("pl")), Some(-1250.5));
        for bad in [
            "B/.1,234.50",
            "1,234.50B/.",
            "B/ 1,234.50",
            "B/.",
            "1/.5",
            "1/.5 B/.",
            "B/. 1/.5",
            "2 B/. 1,234.50",
            "1,234.50 B/. 1,234.50",
            "1,234.50/2",
            "B/. 1,234.50,50",
        ] {
            assert!(parse_number(bad, Some("es-PA")).is_none(), "{bad}");
        }
    }

    #[test]
    fn finite_conversion_and_rendering() {
        for invalid in [
            &"1".repeat(350),
            &"9".repeat(400),
            &format!("-{}", "1".repeat(350)),
            &"9".repeat(500),
            "",
            "-",
            "+",
            ",",
            ".",
            "1e400",
            "inf",
            "NaN",
            "--1",
            "₽",
            "1 ,",
            " zł",
            "−",
        ] {
            for lang in [None, Some("pl"), Some("en"), Some("")] {
                assert!(parse_number(invalid, lang).is_none(), "{invalid}");
            }
        }
        assert!(parse_number(&"1".repeat(300), None).is_some_and(f64::is_finite));
        for (val, locale, display) in [
            (5.75, "pl", "5,75"),
            (5.75, "es-ES", "5,75"),
            (5.75, "es-CU", "5.75"),
            (5.75, "es-PE", "5.75"),
            (1350.0, "pl", "1350"),
            (-0.001, "pl", "0,00"),
            (-0.001, "en", "0.00"),
            (-0.0, "en", "0"),
            (f64::NAN, "en", "0"),
            (1e15, "en", "1000000000000000"),
            (2.5e15, "en", "2500000000000000"),
            (-1e15, "en", "-1000000000000000"),
            (9e18, "en", "9000000000000000000"),
            (1e15 + 0.5, "en", "1000000000000000.50"),
        ] {
            assert_eq!(format_number(val, Some(locale)), display);
        }
    }
}
