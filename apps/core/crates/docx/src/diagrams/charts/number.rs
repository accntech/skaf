//! Compile chart label formats once per axis or series.

use document::chart::MAX_FMT;

#[derive(Default)]
struct Pattern {
    prefix: String,
    suffix: String,
    grouping: bool,
    percent: bool,
    digits: usize,
    decimals: usize,
    scientific: Option<Exponent>,
    numeric: bool,
}

struct Exponent {
    leading_zeros: usize,
    plus: bool,
}

#[derive(Default)]
pub(super) struct Format {
    positive: Option<Pattern>,
    negative: Option<Pattern>,
}

impl Format {
    pub(super) fn new(code: Option<&str>) -> Self {
        let Some(code) = code.filter(|s| !s.eq_ignore_ascii_case("general") && !s.is_empty() && s.len() <= MAX_FMT * 4) else {
            return Self::default();
        };
        let mut sections = sections(code);
        let positive = sections.next().map(Pattern::new);
        let negative = sections.next().filter(|s| !s.is_empty()).map(Pattern::new);
        Self { positive, negative }
    }

    pub(super) fn render(&self, value: f64, step: Option<f64>) -> String {
        let negative = value < 0.0;
        let explicit = if negative { self.negative.as_ref() } else { None };
        let Some(pattern) = explicit.or(self.positive.as_ref()) else {
            return general(value, step);
        };
        pattern.render(value, negative && explicit.is_none())
    }
}

enum PatternPhase {
    Prefix,
    Fields,
    Suffix,
}

impl PatternPhase {
    fn finish_fields(&mut self) {
        if matches!(self, Self::Fields) {
            *self = Self::Suffix;
        }
    }
}

impl Pattern {
    fn new(code: &str) -> Self {
        let mut style = Self::default();
        let mut scan = code.chars().peekable();
        let mut quoted = false;
        let mut fields = String::new();
        let mut phase = PatternPhase::Prefix;
        while let Some(ch) = scan.next() {
            let literal = if matches!(phase, PatternPhase::Prefix) { &mut style.prefix } else { &mut style.suffix };
            if ch == '"' {
                quoted = !quoted;
            } else if quoted {
                literal.push(ch);
            } else {
                match ch {
                    '[' => {
                        let tag: String = scan.by_ref().take_while(|&ch| ch != ']').collect();
                        if let Some(currency) = tag.strip_prefix('$') {
                            literal.push_str(currency.split('-').next().unwrap_or_default());
                        }
                    }
                    '\\' | '_' | '*' => {
                        if let Some(next) = scan.next() {
                            match ch {
                                '\\' => literal.push(next),
                                '_' => literal.push(' '),
                                _ => {}
                            }
                        }
                    }
                    '#' | '0' | '?' if !matches!(phase, PatternPhase::Suffix) => {
                        phase = PatternPhase::Fields;
                        fields.push(ch);
                    }
                    '.' | ',' if matches!(phase, PatternPhase::Fields) => fields.push(ch),
                    'E' | 'e' if matches!(phase, PatternPhase::Fields) && scan.peek().is_some_and(|ch| matches!(ch, '+' | '-' | '0')) => {
                        let plus = scan.next_if(|ch| matches!(ch, '+' | '-')) == Some('+');
                        let mut leading_zeros = 0;
                        while scan.next_if_eq(&'0').is_some() {
                            leading_zeros += 1;
                        }
                        style.scientific = Some(Exponent { plus, leading_zeros: leading_zeros.clamp(1, 8) });
                        phase.finish_fields();
                    }
                    '%' => {
                        style.percent = true;
                        literal.push(ch);
                        phase.finish_fields();
                    }
                    _ => {
                        literal.push(ch);
                        phase.finish_fields();
                    }
                }
            }
        }
        style.numeric = !matches!(phase, PatternPhase::Prefix);
        let (integer, fraction) = fields.split_once('.').unwrap_or((&fields, ""));
        style.grouping = integer.contains(',');
        style.digits = integer.bytes().filter(|&b| b == b'0').count().min(16);
        style.decimals = fraction.bytes().filter(|&b| matches!(b, b'#' | b'0' | b'?')).count().min(16);
        style
    }

    fn render(&self, value: f64, minus: bool) -> String {
        if !self.numeric {
            return general(value, Some(1.0));
        }
        let magnitude = value.abs() * if self.percent { 100.0 } else { 1.0 };
        if !magnitude.is_finite() || magnitude >= 1.0e18 {
            return general(value, None);
        }

        let mut out = String::with_capacity(self.prefix.len() + self.suffix.len() + 24);
        if minus {
            out.push('-');
        }
        out.push_str(&self.prefix);
        let places = self.decimals;
        if let Some(exponent) = &self.scientific {
            let raw = format!("{magnitude:.places$e}");
            if let Some((digits, power)) = raw.split_once('e') {
                let power = power.parse::<i32>().unwrap_or(0);
                out.push_str(digits);
                out.push('E');
                if power < 0 {
                    out.push('-');
                } else if exponent.plus {
                    out.push('+');
                }
                let power = power.unsigned_abs();
                let zeros = exponent.leading_zeros;
                out.push_str(&format!("{power:0zeros$}"));
            } else {
                out.push_str(&raw);
            }
        } else {
            let raw = format!("{magnitude:.places$}");
            let (integer, fraction) = raw.split_once('.').unwrap_or((&raw, ""));
            let len = integer.len().max(self.digits);
            for (i, digit) in std::iter::repeat_n('0', len - integer.len()).chain(integer.chars()).enumerate() {
                if self.grouping && i > 0 && (len - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(digit);
            }
            if !fraction.is_empty() {
                out.push('.');
                out.push_str(fraction);
            }
        }
        out.push_str(&self.suffix);
        out
    }
}

fn sections(code: &str) -> impl Iterator<Item = &str> {
    enum SectionScan {
        Plain,
        Quoted,
        ConsumeNext,
    }
    let mut state = SectionScan::Plain;
    code.split(move |ch| {
        state = match (&state, ch) {
            (SectionScan::ConsumeNext, _) | (SectionScan::Quoted, '"') => SectionScan::Plain,
            (SectionScan::Plain, '"') | (SectionScan::Quoted, _) => SectionScan::Quoted,
            (SectionScan::Plain, '\\' | '_' | '*') => SectionScan::ConsumeNext,
            (SectionScan::Plain, _) => return ch == ';',
        };
        false
    })
}

fn general(value: f64, step: Option<f64>) -> String {
    let magnitude = value.abs();
    if magnitude >= 1.0e9 || (magnitude > 0.0 && magnitude < 1.0e-6) {
        return format!("{value:.4e}");
    }
    if let Some(step) = step {
        let places = (0..7)
            .find(|p| {
                let n = step * 10f64.powi(*p);
                (n.round() - n).abs() <= 1.0e-7
            })
            .unwrap_or(6) as usize;
        return format!("{value:.places$}");
    }
    let fixed = format!("{value:.6}");
    fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::Format;

    #[test]
    fn formats_currency_negative_sections_exponents_and_literals() {
        let cases = [
            ("$#,##0.00;[Red]($#,##0.00)", -1234.125, "($1,234.12)"),
            ("0.0E+00", -0.045, "-4.5E-02"),
            ("0.0%", 0.042, "4.2%"),
            ("0.0\\%", 4.2, "4.2%"),
            ("0.0 \"USD; net\"", 4.2, "4.2 USD; net"),
        ];
        for (code, value, expected) in cases {
            assert_eq!(Format::new(Some(code)).render(value, None), expected);
        }
    }
}
