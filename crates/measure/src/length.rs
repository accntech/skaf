//! Parse complete dimension labels copied from drawings.
pub const MAX_LENGTH_TEXT: usize = 64;

/// Largest value read, in the unit the text names: a billion of any unit here is past any
/// drawing, and refusing it here names the cause instead of a scale-factor error later.
pub const MAX_LENGTH_VALUE: f64 = 1e9;

/// Why a typed length could not be read.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum LengthError {
    #[error("type the real length, for example 55 5/8\" or 4'-7 1/2\"")]
    Empty,
    #[error("a length is at most {MAX_LENGTH_TEXT} characters")]
    TooLong,
    #[error("couldn't read {input:?} as a length; try 55 5/8\", 4'-7 1/2\", 12', 1200mm, or a plain number like 55.625")]
    Unrecognised { input: String },
    #[error("{input:?} has a fraction divided by zero")]
    ZeroDenominator { input: String },
    /// Read correctly, but zero, negative or not finite: a different number is needed, not
    /// different typing.
    #[error("a length must be greater than zero, and {input:?} is not")]
    NotPositive { input: String },
    /// `4'-15"` is typed meaning `5'-3"`; normalising it would calibrate against a length the
    /// user did not write.
    #[error("{input:?} has {inches} inches after the feet; that part should be under 12")]
    InchesOutOfRange { input: String, inches: f64 },
    #[error("{input:?} is longer than any drawing measures; the most read is {MAX_LENGTH_VALUE}")]
    TooLarge { input: String },
}

/// The unit a typed length named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthUnit {
    Millimeter,
    Centimeter,
    Meter,
    Kilometer,
    Inch,
    /// Feet alone (`12'`, `12 ft`).
    Foot,
    /// Feet and inches together (`4'-7 1/2"`); the value is in feet.
    FeetInches,
    Yard,
    Mile,
}

impl LengthUnit {
    pub fn label(self) -> &'static str {
        ["mm", "cm", "m", "km", "in", "ft", "ft", "yd", "mi"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypedLength {
    pub value: f64,
    pub unit: Option<LengthUnit>,
}

use LengthUnit::{Centimeter, FeetInches, Foot, Inch, Kilometer, Meter, Mile, Millimeter, Yard};

const UNIT_NAMES: [(&str, LengthUnit); 16] = [
    ("inches", Inch),
    ("inch", Inch),
    ("in", Inch),
    ("feet", Foot),
    ("ft", Foot),
    ("yards", Yard),
    ("yard", Yard),
    ("yd", Yard),
    ("miles", Mile),
    ("mile", Mile),
    ("mi", Mile),
    ("km", Kilometer),
    ("mm", Millimeter),
    ("cm", Centimeter),
    ("m", Meter),
    ("\"", Inch),
];

pub fn parse_length(input: &str) -> Result<TypedLength, LengthError> {
    if input.chars().nth(MAX_LENGTH_TEXT).is_some() {
        return Err(LengthError::TooLong);
    }
    let normalized = input.replace(['\u{2032}', '\u{2018}', '\u{2019}'], "'").replace(['\u{2033}', '\u{201c}', '\u{201d}'], "\"");
    let text = normalized.trim();
    if text.is_empty() {
        return Err(LengthError::Empty);
    }
    let parser = Parse { input };
    let parsed = if let Some((feet, tail)) = text.split_once('\'') {
        parser.architectural(feet.trim(), tail.trim())?
    } else {
        let (number, unit) = match_unit(text);
        let value =
            if matches!(unit, Some(Meter | Millimeter | Centimeter | Kilometer)) { parser.number(number)? } else { parser.quantity(number)? };
        TypedLength { value, unit }
    };
    if parsed.value.is_nan() || parsed.value <= 0.0 || parsed.value.is_infinite() {
        Err(LengthError::NotPositive { input: input.into() })
    } else if parsed.value > MAX_LENGTH_VALUE {
        Err(LengthError::TooLarge { input: input.into() })
    } else {
        Ok(parsed)
    }
}

fn match_unit(text: &str) -> (&str, Option<LengthUnit>) {
    UNIT_NAMES
        .iter()
        .find_map(|(name, unit)| {
            let partition = text.len().checked_sub(name.len())?;
            let (value, suffix) = text.split_at_checked(partition)?;
            suffix.eq_ignore_ascii_case(name).then_some((value.trim_end(), Some(*unit)))
        })
        .unwrap_or((text, None))
}

struct Parse<'a> {
    input: &'a str,
}

impl Parse<'_> {
    fn invalid(&self) -> LengthError {
        LengthError::Unrecognised { input: self.input.into() }
    }

    fn architectural(&self, feet: &str, remainder: &str) -> Result<TypedLength, LengthError> {
        let value = self.quantity(feet)?;
        if remainder.is_empty() {
            return Ok(TypedLength { value, unit: Some(Foot) });
        }
        let raw_inches = remainder.strip_prefix('-').unwrap_or(remainder).trim();
        let (text, marker) = match_unit(raw_inches);
        if marker.is_some_and(|u| u != Inch) || feet.starts_with(['-', '+']) || text.starts_with(['-', '+']) {
            return Err(self.invalid());
        }
        let inches = self.quantity(text)?;
        if (0.0..12.0).contains(&inches) {
            Ok(TypedLength { value: value + inches / 12.0, unit: Some(FeetInches) })
        } else {
            Err(LengthError::InchesOutOfRange { input: self.input.into(), inches })
        }
    }

    fn quantity(&self, input: &str) -> Result<f64, LengthError> {
        let Some((top, bottom)) = input.split_once('/') else { return self.number(input) };
        let top = top.trim_end();
        let bottom = bottom.trim();
        let (whole, numerator) = top.rsplit_once(char::is_whitespace).map_or(("", top), |(a, b)| (a.trim(), b));
        let signed = |s: &str| s.starts_with(['+', '-']);
        if signed(bottom) || (!whole.is_empty() && (signed(whole) || signed(numerator))) {
            return Err(self.invalid());
        }
        let top = self.number(numerator)?;
        let bottom = self.number(bottom)?;
        if bottom == 0.0 {
            return Err(LengthError::ZeroDenominator { input: self.input.into() });
        }
        Ok(if whole.is_empty() { 0.0 } else { self.number(whole)? } + top / bottom)
    }

    fn number(&self, text: &str) -> Result<f64, LengthError> {
        let text = text.trim();
        if !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E' | b',')) {
            return Err(self.invalid());
        }
        if !text.contains(',') {
            return text.parse().map_err(|_| self.invalid());
        }
        // Validate groups independently from the exponent and decimal fraction.
        let integer_end = text.find(['.', 'e', 'E']).unwrap_or(text.len());
        let (integer, fractional) = text.split_at(integer_end);
        let digits = integer.trim_start_matches(['-', '+']);
        if fractional.contains(',') {
            return Err(self.invalid());
        }
        for (i, group) in digits.split(',').enumerate() {
            if !group.bytes().all(|b| b.is_ascii_digit()) || group.is_empty() || group.len() > 3 || (i > 0 && group.len() != 3) {
                return Err(self.invalid());
            }
        }
        text.replace(',', "").parse().map_err(|_| self.invalid())
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::float_cmp)]
mod tests {
    use super::*;

    fn ok(s: &str) -> TypedLength {
        parse_length(s).unwrap_or_else(|e| panic!("{s:?} should parse: {e}"))
    }
    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn inches_with_a_fraction_read_as_written() {
        let p = ok("55 5/8\"");
        assert!(near(p.value, 55.625), "{}", p.value);
        assert_eq!(p.unit, Some(LengthUnit::Inch));
        assert!(near(ok("5/8\"").value, 0.625));
        assert!(near(ok("7 1/2 in").value, 7.5));
    }

    #[test]
    fn feet_and_inches_with_hyphen_space_or_nothing_between() {
        for s in ["4'-7 1/2\"", "4' 7 1/2\"", "4'7 1/2\""] {
            let p = ok(s);
            assert!(near(p.value, 4.625), "{s:?} gave {}", p.value);
            assert_eq!(p.unit, Some(LengthUnit::FeetInches), "{s:?}");
            assert_eq!(LengthUnit::FeetInches.label(), "ft");
        }
    }

    #[test]
    fn feet_alone() {
        for s in ["12'", "12 ft", "12 feet"] {
            let p = ok(s);
            assert_eq!((p.value, p.unit), (12.0, Some(LengthUnit::Foot)), "{s:?}");
        }
    }

    #[test]
    fn metric_suffixes_and_mm_is_not_m() {
        assert_eq!(ok("1200mm").unit, Some(LengthUnit::Millimeter));
        assert!(near(ok("1200mm").value, 1200.0));
        assert_eq!(ok("1.2 m").unit, Some(LengthUnit::Meter));
        assert_eq!(ok("30 CM").unit, Some(LengthUnit::Centimeter));
        assert_eq!(ok("1.5 km").unit, Some(LengthUnit::Kilometer));
        assert!(near(ok("1,200mm").value, 1200.0));
    }

    #[test]
    fn yards_and_miles() {
        for s in ["2 yd", "2 yard", "2 yards"] {
            assert_eq!(ok(s).unit, Some(LengthUnit::Yard), "{s}");
        }
        for s in ["2 mi", "2 mile", "2 miles"] {
            assert_eq!(ok(s).unit, Some(LengthUnit::Mile), "{s}");
        }
    }

    #[test]
    fn a_bare_number_names_no_unit() {
        let p = ok("55.625");
        assert!(near(p.value, 55.625));
        assert_eq!(p.unit, None);
        assert!(near(ok("55 5/8").value, 55.625));
    }

    #[test]
    fn typographic_quotes_mean_feet_and_inches() {
        assert!(near(ok("55 5/8\u{2033}").value, 55.625));
        assert!(near(ok("55 5/8\u{201D}").value, 55.625));
        let p = ok("4\u{2032}-7 1/2\u{2033}");
        assert_eq!((p.unit, near(p.value, 4.625)), (Some(LengthUnit::FeetInches), true));
    }

    #[test]
    fn an_inch_part_of_12_or_more_is_refused_not_carried() {
        match parse_length("4'-15\"") {
            Err(LengthError::InchesOutOfRange { inches, .. }) => assert!(near(inches, 15.0)),
            other => panic!("expected InchesOutOfRange, got {other:?}"),
        }
    }

    #[test]
    fn zero_negative_and_zero_denominators_are_refused_by_name() {
        for s in ["0", "-5", "0 mm", "-4'"] {
            assert!(matches!(parse_length(s), Err(LengthError::NotPositive { .. })), "{s}");
        }
        assert!(matches!(parse_length("5/0\""), Err(LengthError::ZeroDenominator { .. })));
        assert_eq!(parse_length("   "), Err(LengthError::Empty));
    }

    #[test]
    fn unreadable_text_is_refused_rather_than_guessed() {
        for s in ["abc", "5 5", "\"", "1/2/3", "55 5/8 furlongs", "inf", "NaN m", "infinity\"", "1e400 mm", "5'6'7\""] {
            assert!(parse_length(s).is_err(), "{s:?} should not have parsed");
        }
        // Rust's float parser takes these; they are words, not lengths that came out too big.
        for s in ["inf", "NaN m", "infinity\""] {
            assert!(matches!(parse_length(s), Err(LengthError::Unrecognised { .. })), "{s:?}");
        }
        let msg = parse_length("abc").map(|_| ()).unwrap_err().to_string();
        assert!(msg.contains("55 5/8") && msg.contains("1200mm"), "{msg}");
    }

    #[test]
    fn a_sign_or_a_second_hyphen_with_feet_and_inches_is_refused() {
        for s in ["-0'-6\"", "+4'-6\"", "4'--3\"", "4'--0\"", "4'-+3\"", "4'- -3\""] {
            assert!(matches!(parse_length(s), Err(LengthError::Unrecognised { .. })), "{s:?} gave {:?}", parse_length(s));
        }
    }

    #[test]
    fn a_length_past_any_drawing_is_refused_by_name() {
        for s in ["1e300 ft", "2e9 mm", "1000000001"] {
            assert!(matches!(parse_length(s), Err(LengthError::TooLarge { .. })), "{s:?} gave {:?}", parse_length(s));
        }
        assert!(near(ok("1e9 mm").value, 1e9));
    }

    #[test]
    fn long_or_multibyte_input_is_refused_without_panicking() {
        assert_eq!(parse_length(&"9".repeat(MAX_LENGTH_TEXT + 1)), Err(LengthError::TooLong));
        for s in ["é'", "'é", "5 é/8\"", "\u{2033}\u{2032}", "ü mm", "/", "'", "-'-\""] {
            assert!(parse_length(s).is_err(), "{s:?}");
        }
    }

    #[test]
    fn a_hyphen_after_the_feet_needs_inches_after_it() {
        for s in ["12'-", "12' -", "12'- "] {
            assert!(matches!(parse_length(s), Err(LengthError::Unrecognised { .. })), "{s:?} gave {:?}", parse_length(s));
        }
        assert!(near(ok("12'").value, 12.0));
        assert!(near(ok("12'-6\"").value, 12.5));
    }

    #[test]
    fn a_no_break_space_before_the_fraction_reads_like_a_space() {
        for s in ["55\u{a0}5/8\"", "55\u{2009}5/8 in"] {
            assert!(near(ok(s).value, 55.625), "{s:?}");
        }
    }

    #[test]
    fn a_sign_inside_a_mixed_number_or_under_the_bar_is_refused() {
        for s in ["-0 1/2\"", "-1 3/2\"", "1 -1/2\"", "+1 1/2\"", "-1/-2\"", "1/+2"] {
            assert!(matches!(parse_length(s), Err(LengthError::Unrecognised { .. })), "{s:?} gave {:?}", parse_length(s));
        }
        assert!(near(ok("1 1/2\"").value, 1.5));
    }

    #[test]
    fn a_comma_counts_only_between_whole_groups_of_three() {
        for s in ["1,2mm", "1,5 m", "12,00", "1,2345 mm", ",100mm", "100,mm", "1.2,5 mm", "1,,200mm"] {
            assert!(matches!(parse_length(s), Err(LengthError::Unrecognised { .. })), "{s:?} gave {:?}", parse_length(s));
        }
        assert!(near(ok("1,200mm").value, 1200.0));
        assert!(near(ok("12,345,678.5").value, 12_345_678.5));
    }
}
