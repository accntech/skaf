// ── values ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Val {
    Null,
    Num(f64),
    Str(String),
    /// A form object, by index in the host.
    Node(usize),
    /// Several objects or values (`Row[*]`, `Row[*].Amount`).
    List(Vec<Val>),
    Host,
    Layout,
    Event,
    /// `xfa` itself (`xfa.form`, `xfa.host`, …).
    Xfa,
    /// The instance manager of `name` under `parent`.
    Im(usize, String),
    /// A property object whose contents are not modelled (`$.border.fill…`): reads give
    /// another sink, writes change nothing.
    Sink,
}

/// A number as FormCalc prints it: integers without a fraction, otherwise to at most 12
/// decimals and 15 significant digits, without trailing zeros. 15 digits is the most a double
/// holds for every value, so a value typed with up to 15 digits prints back as typed
/// (`279893.88 * 1` is `279893.88`, not `279893.880000000005`), and the binary noise past
/// them never shows. The 12 decimals hide noise left by sums that should be zero.
pub(super) fn num_text(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n.is_sign_negative() { "-Infinity" } else { "Infinity" }.into();
    }
    if n == 0.0 {
        return "0".into();
    }
    if n.fract() == 0.0 {
        return format!("{n:.0}");
    }

    // Fractional precision changes only at powers of ten from 1000 through 1e14.
    let precision = [1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14].partition_point(|&threshold| n.abs() >= threshold);
    let places = 12 - precision;
    let mut out = format!("{n:.places$}");
    if places != 0 {
        let end = out.trim_end_matches('0').trim_end_matches('.').len();
        out.truncate(end);
    }
    if out == "-0" {
        out.remove(0);
    }
    out
}

/// Format decimal places with ties rounded away from zero.
pub(super) fn fixed(v: f64, decimals: usize) -> String {
    let factor = 10_f64.powi(decimals.min(20) as i32);
    let nearest = (v * factor).round();
    let value = if nearest == 0.0 {
        0.0
    } else if nearest.is_finite() {
        nearest / factor
    } else {
        v
    };
    format!("{value:.decimals$}")
}

/// Read a signed decimal prefix. A missing exponent value leaves the significand intact.
pub(super) fn parse_num(s: &str) -> Option<f64> {
    let input = s.trim_start();
    let unsigned = input.strip_prefix(['-', '+']).unwrap_or(input);
    let integers = unsigned.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = &unsigned[integers..];
    let mut fractions = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        fractions = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        rest = &after_dot[fractions..];
    }
    if integers + fractions == 0 {
        return None;
    }
    if let Some(exponent) = rest.strip_prefix(['e', 'E']) {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        let count = digits.bytes().take_while(u8::is_ascii_digit).count();
        if count > 0 {
            rest = &digits[count..];
        }
    }
    input[..input.len() - rest.len()].parse::<f64>().ok().filter(|n| n.is_finite())
}

pub(super) fn is_numeric_text(s: &str) -> bool {
    matches!(s.trim().parse::<f64>(), Ok(number) if number.is_finite())
}
