//! Formatting for the number dictionaries in a PDF measurement scale.
use craft_pdf::cos::{Dict, Document, Object, PdfString};
use serde::Serialize;
use std::fmt::Write as _;

pub const MAX_UNITS: usize = 8;
const MAX_TEXT: usize = 24;
const DECIMALS: [i64; 7] = [1, 10, 100, 1000, 10000, 100000, 1000000];
const MAX_DENOMINATOR: i64 = 65536;
const NUDGE: f64 = 1e-6;

/// How the part of the last unit below a whole one shows (`F`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Remainder {
    /// `/D`: decimals, to `1 / denominator`.
    Decimal,
    /// `/F`: a fraction in `denominator`ths.
    Fraction,
    /// `/R`: rounded to whole units.
    Round,
    /// `/T`: cut off to whole units.
    Truncate,
}

/// One number format dictionary.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NumberFormat {
    /// `U`: the unit's label.
    pub unit: String,
    /// `C`: this unit in one of the previous element's unit (or, for the first element, in what
    /// the measure dictionary's entry converts from).
    pub factor: f64,
    /// `F`.
    pub remainder: Remainder,
    /// `D`: the decimal precision (a power of ten) or the fraction's denominator; 1 for whole units.
    pub denominator: i64,
    /// `FD`: decimals keep their trailing zeros and fractions are not reduced.
    pub exact: bool,
    /// `RT`: between groups of thousands.
    pub thousands: String,
    /// `RD`: the decimal point.
    pub decimal: String,
    /// `PS`: before the label.
    pub before: String,
    /// `SS`: after the label.
    pub after: String,
    /// `O /P`: the label goes before the number instead of after it.
    pub prefix: bool,
}

/// The number format arrays of an imported scale that a single-unit decimal scale can't stand
/// for: compound units (feet and inches), fractions, or values cut off to whole units.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Formats {
    /// `X`: changes along the x axis (and the y axis when there is no `Y`).
    pub x: Vec<NumberFormat>,
    /// `Y`: changes along the y axis, in its own units, as read.
    pub y: Option<Vec<NumberFormat>>,
    /// `CYX`: y-axis units in one x-axis unit, as read with `y` (1 without it).
    pub cyx: f64,
    /// `D`: distances.
    pub distance: Vec<NumberFormat>,
    /// `A`: areas.
    pub area: Vec<NumberFormat>,
}

impl NumberFormat {
    pub(crate) fn dictionary(&self) -> Object {
        let mut dict = Dict::new();
        for (key, text) in
            [(b"U".as_slice(), &self.unit), (b"RT", &self.thousands), (b"RD", &self.decimal), (b"PS", &self.before), (b"SS", &self.after)]
        {
            dict.set(key.to_vec(), PdfString::text(text));
        }
        let mode = ["D", "F", "R", "T"][self.remainder as usize];
        for (key, value) in [
            (b"Type".as_slice(), Object::name("NumberFormat")),
            (b"C", Object::Real(self.factor)),
            (b"F", Object::name(mode)),
            (b"FD", Object::Bool(self.exact)),
            (b"O", Object::name(if self.prefix { "P" } else { "S" })),
        ] {
            dict.set(key.to_vec(), value);
        }
        if self.remainder.step_default().is_some() {
            dict.set(b"D".to_vec(), Object::Int(self.denominator));
        }
        Object::Dict(dict)
    }
}

impl Remainder {
    fn step_default(self) -> Option<i64> {
        [Some(100), Some(16), None, None][self as usize]
    }

    fn allows(self, denominator: i64) -> bool {
        match self {
            Self::Decimal => DECIMALS.contains(&denominator),
            Self::Fraction => (1..=MAX_DENOMINATOR).contains(&denominator),
            Self::Round | Self::Truncate => denominator == 1,
        }
    }
}

impl Formats {
    fn all(&self) -> impl Iterator<Item = &[NumberFormat]> {
        [Some(self.x.as_slice()), self.y.as_deref(), Some(&self.distance), Some(&self.area)].into_iter().flatten()
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        check_factor(self.cyx)?;
        for array in self.all() {
            validate(array)?;
        }
        Ok(())
    }

    pub(crate) fn held_bytes(&self) -> usize {
        self.all().flatten().fold(0usize, |bytes, n| {
            [&n.unit, &n.thousands, &n.decimal, &n.before, &n.after]
                .into_iter()
                .fold(bytes.saturating_add(size_of::<NumberFormat>()), |sum, text| sum.saturating_add(text.len()))
        })
    }
}

pub(crate) fn plain_precision(formats: &[NumberFormat]) -> Option<u8> {
    let [unit] = formats else { return None };
    match unit.remainder {
        Remainder::Round => Some(0),
        Remainder::Decimal => DECIMALS.iter().position(|&d| d == unit.denominator).map(|i| i as u8),
        _ => None,
    }
}

pub(crate) fn read(doc: &Document, object: &Object) -> Result<Vec<NumberFormat>, &'static str> {
    let resolved = doc.resolve(object);
    let list = resolved.as_array().ok_or("invalid measurement number format")?;
    let Some((last, leading)) = list.split_last() else { return Err("empty number format") };
    if list.len() > MAX_UNITS {
        return Err("number formats of more than 8 units are not supported");
    }
    let mut result = Vec::with_capacity(list.len());
    for value in leading {
        result.push(decode(doc, value, false)?);
    }
    result.push(decode(doc, last, true)?);
    Ok(result)
}

fn decode(doc: &Document, object: &Object, last: bool) -> Result<NumberFormat, &'static str> {
    let field = doc.resolve(object);
    let field = field.as_dict().ok_or("invalid number format dictionary")?;
    let get = |k: &[u8]| field.get(k).map(|v| doc.resolve(v));
    let get_text = |k: &[u8], fallback: &str| get(k).as_deref().and_then(Object::as_string).map_or_else(|| fallback.to_owned(), PdfString::to_text);
    let mut mode = Remainder::Decimal;
    let mut denominator = 100;
    let mut exact = false;
    if last {
        mode = match get(b"F").as_deref().and_then(Object::as_name) {
            Some(b"F") => Remainder::Fraction,
            Some(b"R") => Remainder::Round,
            Some(b"T") => Remainder::Truncate,
            Some(b"D") | None => Remainder::Decimal,
            _ => return Err("unknown measurement number format"),
        };
        denominator = mode.step_default().map_or(1, |n| get(b"D").as_deref().and_then(Object::as_int).unwrap_or(n));
        if !mode.allows(denominator) {
            return Err("unsupported measurement precision");
        }
        exact = matches!(get(b"FD").as_deref(), Some(Object::Bool(true)));
    }
    let mut decimal = get_text(b"RD", ".");
    if decimal.is_empty() {
        decimal.push('.');
    }
    Ok(NumberFormat {
        unit: get_text(b"U", ""),
        factor: get(b"C").as_deref().and_then(Object::as_f64).ok_or("missing conversion factor")?,
        remainder: mode,
        denominator,
        exact,
        thousands: get_text(b"RT", ","),
        decimal,
        before: get_text(b"PS", " "),
        after: get_text(b"SS", " "),
        prefix: matches!(get(b"O").as_deref().and_then(Object::as_name), Some(b"P")),
    })
}

fn check_factor(factor: f64) -> Result<(), &'static str> {
    if (1e-12..=1e12).contains(&factor) { Ok(()) } else { Err("scale factors must be finite and between 1e-12 and 1e12") }
}

fn validate(formats: &[NumberFormat]) -> Result<(), &'static str> {
    let Some(last) = formats.last().filter(|_| formats.len() <= MAX_UNITS) else { return Err("number formats have 1 to 8 units") };
    let valid_text = |s: &str| !s.chars().any(char::is_control) && s.chars().nth(MAX_TEXT).is_none();
    for unit in formats {
        check_factor(unit.factor)?;
        if unit.unit.trim().is_empty() || !valid_text(&unit.unit) {
            return Err("unit labels must be 1 to 24 printable characters");
        }
        if ![&unit.thousands, &unit.decimal, &unit.before, &unit.after].into_iter().all(|s| valid_text(s)) {
            return Err("number format separators must be at most 24 printable characters");
        }
    }
    if !last.remainder.allows(last.denominator) {
        return Err("unsupported measurement precision");
    }
    Ok(())
}

pub(crate) fn format(value: f64, formats: &[NumberFormat]) -> String {
    let Some((last, leading)) = formats.split_last().filter(|_| formats.len() <= MAX_UNITS) else { return String::new() };
    if !value.is_finite() {
        return String::new();
    }
    let divisor = if last.remainder.step_default().is_some() { last.denominator.max(1) } else { 1 };
    let mut counts = [0.0; MAX_UNITS];
    let mut radices = [1.0; MAX_UNITS];
    let last_index = leading.len();
    radices[last_index] = divisor as f64;
    for i in (0..last_index).rev() {
        radices[i] = radices[i + 1] * formats[i + 1].factor;
    }
    let mut rest = value.abs();
    for i in 0..last_index {
        let precision = if radices[i].is_finite() { radices[i].max(1.0) } else { 1.0 };
        counts[i] = (rest + NUDGE / precision).floor();
        rest = ((rest - counts[i]) * formats[i + 1].factor).max(0.0);
    }
    let ticks = rest * divisor as f64;
    counts[last_index] = if last.remainder == Remainder::Truncate { (ticks + NUDGE).floor() } else { ticks.round() };
    if !counts[..=last_index].iter().all(|x| x.is_finite()) {
        return String::new();
    }
    for i in (1..formats.len()).rev() {
        let radix = formats[i].factor * if i == last_index { divisor as f64 } else { 1.0 };
        if radix >= 1.0 && radix.fract() == 0.0 && counts[i] >= radix {
            counts[i] -= radix;
            counts[i - 1] += 1.0;
        }
    }
    let mut output = String::new();
    if value.is_sign_negative() && counts.iter().any(|&n| n > 0.0) {
        output.push('-');
    }
    for (i, unit) in formats.iter().enumerate() {
        let append_unit = |out: &mut String| {
            out.push_str(&unit.before);
            out.push_str(&unit.unit);
            out.push_str(&unit.after);
        };
        if unit.prefix {
            append_unit(&mut output);
        }
        if i < last_index {
            thousands(&mut output, &format!("{:.0}", counts[i]), &unit.thousands);
        } else {
            number(&mut output, unit, counts[i], divisor);
        }
        if !unit.prefix {
            append_unit(&mut output);
        }
    }
    output.trim().into()
}

fn number(out: &mut String, unit: &NumberFormat, steps: f64, denominator: i64) {
    let denom = denominator as f64;
    match unit.remainder {
        Remainder::Decimal => {
            let places = denominator.ilog10() as usize;
            let text = format!("{:.places$}", steps / denom);
            let (whole, remainder) = text.split_once('.').unwrap_or((&text, ""));
            thousands(out, whole, &unit.thousands);
            let remainder = if unit.exact { remainder } else { remainder.trim_end_matches('0') };
            if !remainder.is_empty() {
                out.push_str(&unit.decimal);
                out.push_str(remainder);
            }
        }
        Remainder::Fraction => {
            let numerator = steps.rem_euclid(denom) as i64;
            let whole = ((steps - numerator as f64) / denom).round();
            if numerator == 0 || whole > 0.0 {
                thousands(out, &format!("{whole:.0}"), &unit.thousands);
            }
            if numerator != 0 {
                if whole > 0.0 {
                    out.push(' ');
                }
                let common = if unit.exact { 1 } else { gcd(denominator, numerator) };
                let _ = write!(out, "{}/{}", numerator / common, denominator / common);
            }
        }
        _ => thousands(out, &format!("{steps:.0}"), &unit.thousands),
    }
}

fn thousands(out: &mut String, digits: &str, separator: &str) {
    let mut rest = digits;
    let first = digits.len() % 3;
    if first > 0 {
        let (head, tail) = rest.split_at(first);
        out.push_str(head);
        rest = tail;
    }
    let mut separate = first > 0;
    while !rest.is_empty() {
        let (next, tail) = rest.split_at(3);
        if separate {
            out.push_str(separator);
        }
        out.push_str(next);
        separate = true;
        rest = tail;
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn unit(unit: &str, factor: f64, remainder: Remainder, denominator: i64) -> NumberFormat {
        NumberFormat {
            unit: unit.into(),
            factor,
            remainder,
            denominator,
            exact: false,
            thousands: ",".into(),
            decimal: ".".into(),
            before: " ".into(),
            after: " ".into(),
            prefix: false,
        }
    }

    fn feet_inches(denominator: i64) -> Vec<NumberFormat> {
        vec![unit("ft", 1.0 / 864.0, Remainder::Decimal, 100), unit("in", 12.0, Remainder::Fraction, denominator)]
    }

    /// A file of a catalog, an empty page tree and `objects`, numbered from 3.
    fn doc_with(objects: &[&str]) -> Document {
        let pdf = baya_pdf_testkit::Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R >>").obj("<< /Type /Pages /Kids [] /Count 0 >>").objs(objects);
        Document::open(Arc::new(pdf.build())).unwrap()
    }

    /// Reads `array`, stored by reference as the object after `objects` (numbered from 3).
    fn parsed(objects: &[&str], array: &str) -> Result<Vec<NumberFormat>, &'static str> {
        let doc = doc_with(&[objects, &[array]].concat());
        let num = u32::try_from(objects.len() + 3).unwrap();
        read(&doc, &Object::Ref(craft_pdf::cos::ObjRef { num, generation: 0 }))
    }

    /// The miles, feet and eighths of inches that show "1 mi 2,378 ft 7 5/8 in".
    #[test]
    fn compound_units_show_whole_units_then_the_rest() {
        let formats =
            vec![unit("mi", 1.0, Remainder::Decimal, 100), unit("ft", 5280.0, Remainder::Decimal, 100), unit("in", 12.0, Remainder::Fraction, 8)];
        assert_eq!(format(1.4505, &formats), "1 mi 2,378 ft 7 5/8 in");
        // A remainder reduces (4/8 is 1/2) unless FD keeps its denominator.
        assert_eq!(format(3.0 + 6.5 / 12.0, &feet_inches(8)), "3 ft 6 1/2 in");
        let mut exact = feet_inches(8);
        exact[1].exact = true;
        assert_eq!(format(3.0 + 6.5 / 12.0, &exact), "3 ft 6 4/8 in");
        // No fractional part: the whole number alone; under one unit: the fraction alone.
        assert_eq!(format(2.5, &feet_inches(16)), "2 ft 6 in");
        assert_eq!(format(1.0 / 96.0, &feet_inches(16)), "0 ft 1/8 in");
    }

    /// A remainder that rounds up to a whole one of the unit before carries into it, through
    /// every unit that becomes whole in turn.
    #[test]
    fn a_remainder_that_rounds_up_carries() {
        assert_eq!(format(1.0 - 1e-4, &feet_inches(16)), "1 ft 0 in");
        let formats = vec![unit("yd", 1.0, Remainder::Decimal, 100), unit("ft", 3.0, Remainder::Decimal, 100), unit("in", 12.0, Remainder::Round, 1)];
        assert_eq!(format(2.0 - 1e-4, &formats), "2 yd 0 ft 0 in");
        // A factor that isn't whole has no whole count to carry: the rounded rest stays.
        let odd = vec![unit("a", 1.0, Remainder::Decimal, 100), unit("b", 2.5, Remainder::Round, 1)];
        assert_eq!(format(1.9, &odd), "1 a 2 b");
        // A whole unit stored a hair below itself is still whole, factor whole or not.
        assert_eq!(format(2.0 - 1e-10, &odd), "2 a 0 b");
        // ... but a value a step of the last unit short of it is not, however small the step.
        let metres = vec![unit("km", 1.0, Remainder::Decimal, 100), unit("m", 1000.0, Remainder::Decimal, 1000)];
        assert_eq!(format(1.0 - 9e-7, &metres), "0 km 999.999 m");
        let miles =
            vec![unit("mi", 1.0, Remainder::Decimal, 100), unit("ft", 5280.0, Remainder::Decimal, 100), unit("in", 12.0, Remainder::Fraction, 64)];
        assert_eq!(format(1.0 - 9e-7, &miles), "0 mi 5,279 ft 11 15/16 in");
        // A value stored a hair below a whole step still cuts to it.
        let cut = vec![unit("ft", 1.0, Remainder::Decimal, 100), unit("in", 12.0, Remainder::Truncate, 1)];
        assert_eq!(format(3.4999999999, &cut), "3 ft 6 in");
        assert_eq!(format(3.49, &cut), "3 ft 5 in");
    }

    /// Single-unit decimals, rounding and cutting, with the spec's separators and label position.
    #[test]
    fn decimals_separators_and_label_position() {
        let mut decimal = unit("m", 1.0, Remainder::Decimal, 1000);
        assert_eq!(format(1234.5, std::slice::from_ref(&decimal)), "1,234.5 m");
        decimal.exact = true;
        assert_eq!(format(1234.5, std::slice::from_ref(&decimal)), "1,234.500 m");
        let euro = NumberFormat { thousands: ".".into(), decimal: ",".into(), ..decimal.clone() };
        assert_eq!(format(1_234_567.25, std::slice::from_ref(&euro)), "1.234.567,250 m");
        assert_eq!(format(7.0, &[unit("m", 1.0, Remainder::Decimal, 100)]), "7 m");
        assert_eq!(format(7.6, &[unit("m", 1.0, Remainder::Round, 1)]), "8 m");
        assert_eq!(format(7.6, &[unit("m", 1.0, Remainder::Truncate, 1)]), "7 m");
        let prefixed = NumberFormat { prefix: true, before: String::new(), after: String::new(), ..unit("$", 1.0, Remainder::Decimal, 100) };
        assert_eq!(format(12.5, &[prefixed]), "$12.5");
        let tight = vec![
            NumberFormat { before: String::new(), after: String::new(), ..unit("'", 1.0, Remainder::Decimal, 100) },
            NumberFormat { before: String::new(), after: String::new(), ..unit("\"", 12.0, Remainder::Fraction, 4) },
        ];
        assert_eq!(format(12.0 + 3.25 / 12.0, &tight), "12'3 1/4\"");
        // Negative values keep their sign; nothing shows for none and for non-finite values.
        assert_eq!(format(-2.5, &feet_inches(16)), "-2 ft 6 in");
        assert_eq!(format(-0.0, &feet_inches(16)), "0 ft 0 in");
        assert_eq!(format(1.0, &[]), "");
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(format(bad, &feet_inches(16)), "");
        }
        // The largest values a scale allows show in full, without an exponent.
        let huge = format(1e30, &feet_inches(16));
        assert!(huge.starts_with("1,000,000,000,000,000,019,884,624,838,656 ft"), "{huge}");
        // A fraction of a value too large to be exact still has a numerator below its denominator.
        let fraction = format(1e30, &[unit("in", 1.0, Remainder::Fraction, 3)]);
        let tokens: Vec<&str> = fraction.split_whitespace().collect();
        assert!(matches!(tokens.as_slice(), [_, "in"] | [_, "1/3" | "2/3", "in"]), "{fraction}");
    }

    /// Every entry is read with its default, references resolved, and written back as read.
    #[test]
    fn arrays_read_with_defaults_and_write_back() {
        let source = "[<< /U (ft) /C 0.5 >> << /U 3 0 R /C 4 0 R /F 5 0 R /D 8 /FD true /RT (.) /RD () /PS () /SS (-) /O /P >>]";
        let read_back = parsed(&["(in)", "12", "/F"], source).unwrap();
        assert_eq!(read_back[0], unit("ft", 0.5, Remainder::Decimal, 100));
        let inches = &read_back[1];
        assert_eq!((inches.unit.as_str(), inches.factor, inches.remainder, inches.denominator), ("in", 12.0, Remainder::Fraction, 8));
        assert!(inches.exact && inches.prefix);
        assert_eq!((inches.thousands.as_str(), inches.decimal.as_str(), inches.before.as_str(), inches.after.as_str()), (".", ".", "", "-"));
        assert_eq!(parsed(&[], "[<< /U (in) /C 1 /F /F >>]").unwrap()[0].denominator, 16);
        // Written out and read again, nothing changes.
        let written = Object::Array(read_back.iter().map(NumberFormat::dictionary).collect());
        assert_eq!(read(&doc_with(&[]), &written).unwrap(), read_back);
        assert_eq!(plain_precision(&read_back), None);
        assert_eq!(plain_precision(&read_back[..1]), Some(2));
        assert_eq!(plain_precision(&[unit("m", 1.0, Remainder::Round, 1)]), Some(0));
        assert_eq!(plain_precision(&[unit("m", 1.0, Remainder::Fraction, 16)]), None);
        assert_eq!(plain_precision(&[unit("m", 1.0, Remainder::Truncate, 1)]), None);
    }

    /// What can't be shown faithfully is refused with a reason, before anything is formatted.
    #[test]
    fn unreadable_arrays_are_refused() {
        let units = |n: usize| format!("[{}]", vec!["<< /U (u) /C 1 >>"; n].join(" "));
        let nine = units(9);
        for (source, reason) in [
            ("[]", "empty number format"),
            ("<< /U (ft) /C 1 >>", "invalid measurement number format"),
            (nine.as_str(), "number formats of more than 8 units are not supported"),
            ("[(ft)]", "invalid number format dictionary"),
            ("[<< /U (ft) /C 1 /F /X >>]", "unknown measurement number format"),
            ("[<< /U (ft) >>]", "missing conversion factor"),
            ("[<< /U (ft) /C 0 >>]", "scale factors must be finite and between 1e-12 and 1e12"),
            ("[<< /C 1 >>]", "unit labels must be 1 to 24 printable characters"),
            ("[<< /U (ft) /C 1 /D 12 >>]", "unsupported measurement precision"),
            ("[<< /U (ft) /C 1 /D 10000000 >>]", "unsupported measurement precision"),
            ("[<< /U (ft) /C 1 /F /F /D 0 >>]", "unsupported measurement precision"),
            ("[<< /U (ft) /C 1 /F /F /D 65537 >>]", "unsupported measurement precision"),
            ("[<< /U (ft) /C 1 /SS (aaaaaaaaaaaaaaaaaaaaaaaaa) >>]", "number format separators must be at most 24 printable characters"),
        ] {
            assert_eq!(parsed(&[], source).and_then(|f| validate(&f).map(|()| f)), Err(reason), "{source}");
        }
        assert_eq!(parsed(&[], "[<< /U (ft) /C 1 /F /F /D 65536 >>]").unwrap()[0].denominator, 65536);
        // Only the last element's `/F` and `/D` format a remainder; earlier elements' `/F` and `/D` are ignored.
        assert_eq!(parsed(&[], "[<< /U (ft) /C 1 /F /X /D 12 >> << /U (in) /C 12 /F /F /D 16 >>]").map(|f| f.len()), Ok(2));
        assert_eq!(parsed(&[], &units(MAX_UNITS)).map(|f| f.len()), Ok(MAX_UNITS));
    }

    /// What formats hold is counted for the listing bound.
    #[test]
    fn formats_count_their_text() {
        let f = Formats {
            x: feet_inches(16),
            y: Some(feet_inches(16)),
            cyx: 1.0,
            distance: feet_inches(16),
            area: vec![unit("ft²", 1.0, Remainder::Decimal, 100)],
        };
        // Each element holds its label and "," "." " " " " (4 bytes).
        let elements = 3 * 2 + 1;
        assert_eq!(f.held_bytes(), 3 * ((2 + 4) + (2 + 4)) + ("ft²".len() + 4) + elements * std::mem::size_of::<NumberFormat>());
        assert_eq!(f.validate(), Ok(()));
        let bad = Formats { cyx: 0.0, ..f.clone() };
        assert_eq!(bad.validate(), Err("scale factors must be finite and between 1e-12 and 1e12"));
        let bad = Formats { y: Some(Vec::new()), ..f };
        assert_eq!(bad.validate(), Err("number formats have 1 to 8 units"));
    }
}
