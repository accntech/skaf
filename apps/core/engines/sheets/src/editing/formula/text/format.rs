//! Locale-independent numeric formats used by Excel formulas.
use super::super::Scalar;

pub(super) fn general(n: f64) -> String {
    if n == 0. {
        return "0".into();
    }
    let scientific = format!("{:.14e}", n);
    let Some((mantissa, exp)) = scientific.split_once('e') else {
        return n.to_string();
    };
    let Ok(exp) = exp.parse::<i32>() else {
        return n.to_string();
    };
    if !(-9..11).contains(&exp) {
        return format!(
            "{}E{:+03}",
            mantissa.trim_end_matches('0').trim_end_matches('.'),
            exp
        );
    }
    let decimal = format!("{:.*}", (14 - exp) as usize, n);
    if decimal.contains('.') {
        decimal.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        decimal
    }
}

fn group(digits: &str) -> String {
    let mut result = String::new();
    for (i, c) in digits.char_indices() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    result
}

pub(super) fn dollar(n: f64, places: f64) -> Result<String, Scalar> {
    let places = places.trunc() as i32;
    if places > 253 {
        return Err(Scalar::Error("#VALUE!"));
    }
    let mut n_abs = n.abs();
    if places < 0 {
        let scale = 10f64.powi(places.saturating_neg());
        n_abs = if scale.is_finite() {
            (n_abs / scale).round() * scale
        } else {
            0.
        };
    }
    let digits = fixed(n_abs, places.max(0) as usize);
    let (whole, fraction) = digits.split_once('.').unwrap_or((&digits, ""));
    let mut formatted = format!("${}", group(whole));
    if !fraction.is_empty() {
        formatted.push('.');
        formatted.push_str(fraction);
    }
    if n < 0. {
        formatted = format!("({formatted})");
    }
    Ok(formatted)
}

fn fixed(n: f64, places: usize) -> String {
    let scale = 10f64.powi(places as i32);
    let scaled = n * scale;
    let rounded = if scaled.is_finite() {
        scaled.round() / scale
    } else {
        n
    };
    format!("{rounded:.places$}")
}

pub(super) fn numeric_text(n: f64, code: &str) -> Result<String, Scalar> {
    if code.eq_ignore_ascii_case("general") {
        return Ok(general(n));
    }
    let sections: Vec<_> = code.split(';').collect();
    let index = if n < 0. && sections.len() >= 2 {
        1
    } else if n == 0. && sections.len() >= 3 {
        2
    } else {
        0
    };
    let code = sections[index];
    if code.is_empty() {
        return Ok(String::new());
    }
    let first = code.find(['0', '#']).ok_or(Scalar::Unknown)?;
    let last = code.rfind(['0', '#']).ok_or(Scalar::Unknown)?;
    let (prefix, suffix) = (&code[..first], &code[last + 1..]);
    fn literal(fragment: &str) -> Option<String> {
        let mut quoted = false;
        let mut chars = fragment.chars();
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => quoted = !quoted,
                '\\' if !quoted => s.push(chars.next()?),
                c if quoted || "$%() +-".contains(c) => s.push(c),
                _ => return None,
            }
        }
        (!quoted).then_some(s)
    }
    let prefix = literal(prefix).ok_or(Scalar::Unknown)?;
    let suffix = literal(suffix).ok_or(Scalar::Unknown)?;
    let number_code = &code[first..=last];
    let (int_code, frac_code) = number_code.split_once('.').unwrap_or((number_code, ""));
    if !int_code.chars().all(|c| "#0,".contains(c))
        || !frac_code.chars().all(|c| "#0".contains(c))
        || frac_code.len() > 253
    {
        return Err(Scalar::Unknown);
    }
    let scaled = if code.ends_with('%') {
        n.abs() * 100.
    } else {
        n.abs()
    };
    if !scaled.is_finite() {
        return Err(Scalar::Error("#NUM!"));
    }
    let rendered = fixed(scaled, frac_code.len());
    let (int, frac) = rendered.split_once('.').unwrap_or((&rendered, ""));
    let width = int_code.matches('0').count();
    let mut int = if int == "0" && width == 0 {
        String::new()
    } else {
        format!("{int:0>width$}")
    };
    if int_code.contains(',') {
        int = group(&int);
    }
    let min_fraction = frac_code.rfind('0').map_or(0, |pos| pos + 1);
    let frac = &frac[..min_fraction.max(frac.trim_end_matches('0').len())];
    let sign = if n < 0. && index == 0 { "-" } else { "" };
    let dot = if frac.is_empty() { "" } else { "." };
    Ok(format!("{sign}{prefix}{int}{dot}{frac}{suffix}"))
}

pub(super) fn value(source: &str) -> Result<f64, Scalar> {
    const BAD: Scalar = Scalar::Error("#VALUE!");
    let source = source.trim();
    let (source, negative) =
        if let Some(inner) = source.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            (inner.trim(), true)
        } else {
            (source, false)
        };
    let (sign, source) = if let Some(rest) = source.strip_prefix('-') {
        (-1., rest)
    } else {
        (1., source.strip_prefix('+').unwrap_or(source))
    };
    let source = source.strip_prefix('$').unwrap_or(source).trim();
    let (number, percent) = source
        .strip_suffix('%')
        .map_or((source, false), |v| (v.trim(), true));
    if number.contains(',') {
        let before_decimal = number.split(['.', 'e', 'E']).next().unwrap_or_default();
        let mut groups = before_decimal.split(',');
        let first = groups.next().unwrap_or_default();
        if !(1..=3).contains(&first.len())
            || !first.bytes().all(|b| b.is_ascii_digit())
            || groups.any(|g| g.len() != 3 || !g.bytes().all(|b| b.is_ascii_digit()))
            || number[before_decimal.len()..].contains(',')
        {
            return Err(BAD);
        }
    }
    let numeric = number.replace(',', "").parse::<f64>().map_err(|_| BAD)?;
    if !numeric.is_finite() {
        return Err(BAD);
    }
    let n = numeric * sign * if negative { -1. } else { 1. };
    Ok(if percent { n / 100. } else { n })
}
