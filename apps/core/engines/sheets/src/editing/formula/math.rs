use super::{Arg, Scalar};
use std::f64::consts::{PI, TAU};

const VALUE: Scalar = Scalar::Error("#VALUE!");
const NUM: Scalar = Scalar::Error("#NUM!");
const DIV_ZERO: Scalar = Scalar::Error("#DIV/0!");

pub(super) fn call(name: &str, args: &[Arg]) -> Scalar {
    match evaluate(name, args) {
        Ok(value) => Scalar::finite(value),
        Err(error) => error,
    }
}

fn evaluate(name: &str, args: &[Arg]) -> Result<f64, Scalar> {
    let (min, max) = match name {
        "PI" => (0, 0),
        "ABS" | "ACOS" | "ACOSH" | "ASIN" | "ASINH" | "ATAN" | "ATANH" | "COS" | "COSH"
        | "DEGREES" | "EVEN" | "EXP" | "FACT" | "INT" | "LN" | "LOG10" | "ODD" | "RADIANS"
        | "SIGN" | "SIN" | "SINH" | "SQRT" | "TAN" | "TANH" => (1, 1),
        "IRR" | "LOG" | "TRUNC" => (1, 2),
        "ATAN2" | "CEILING" | "COMBIN" | "FLOOR" | "MOD" | "POWER" | "ROUND" | "ROUNDDOWN"
        | "ROUNDUP" => (2, 2),
        "POISSON" | "POISSON.DIST" => (3, 3),
        "FV" | "NPER" | "PMT" | "PV" => (3, 5),
        "RATE" => (3, 6),
        "NPV" => (2, 255),
        _ => return Err(Scalar::Unknown),
    };
    if !(min..=max).contains(&args.len()) {
        return Err(VALUE);
    }
    match name {
        "PI" => return Ok(PI),
        "IRR" => return irr(args),
        "NPV" => return npv(args),
        "FV" | "NPER" | "PMT" | "PV" | "RATE" => return financial(name, args),
        "POISSON" | "POISSON.DIST" => return poisson(args),
        _ => {}
    }
    let x = args[0].numeric()?;
    let y = optional_number(args, 1, if name == "LOG" { 10. } else { 0. })?;
    match name {
        "ABS" => Ok(x.abs()),
        "ACOS" => Ok(x.acos()),
        "ACOSH" => Ok(x.acosh()),
        "ASIN" => Ok(x.asin()),
        "ASINH" => Ok(x.asinh()),
        "ATAN" => Ok(x.atan()),
        "ATAN2" if x == 0. && y == 0. => Err(DIV_ZERO),
        "ATAN2" => Ok(y.atan2(x)),
        "ATANH" => Ok(x.atanh()),
        "CEILING" => multiple(x, y, true),
        "COMBIN" => combination(x, y),
        "COS" => Ok(x.cos()),
        "COSH" => Ok(x.cosh()),
        "DEGREES" => Ok(x.to_degrees()),
        "EVEN" if x != 0. => Ok((2. * (x.abs() / 2.).ceil().max(1.)).copysign(x)),
        "EVEN" => Ok(0.),
        "EXP" => Ok(x.exp()),
        "FACT" if !(0. ..171.).contains(&x) => Err(NUM),
        "FACT" => Ok((2..=x as u32).map(f64::from).product()),
        "FLOOR" => multiple(x, y, false),
        "INT" => Ok(x.floor()),
        "LN" => Ok(x.ln()),
        "LOG" if y <= 0. || y == 1. => Err(NUM),
        "LOG" => Ok(x.log(y)),
        "LOG10" => Ok(x.log10()),
        "MOD" if y == 0. => Err(DIV_ZERO),
        "MOD" => {
            let remainder = x % y;
            if remainder != 0. && remainder.is_sign_negative() != y.is_sign_negative() {
                Ok(remainder + y)
            } else {
                Ok(remainder)
            }
        }
        "ODD" => Ok((2. * ((x.abs() - 1.) / 2.).ceil() + 1.).copysign(x)),
        "POWER" if x == 0. && y == 0. => Err(NUM),
        "POWER" if x == 0. && y < 0. => Err(DIV_ZERO),
        "POWER" => Ok(x.powf(y)),
        "RADIANS" => Ok(x.to_radians()),
        "ROUND" => Ok(round_decimal(x, y, Rounding::Nearest)),
        "ROUNDDOWN" | "TRUNC" => Ok(round_decimal(x, y, Rounding::TowardZero)),
        "ROUNDUP" => Ok(round_decimal(x, y, Rounding::AwayFromZero)),
        "SIGN" if x == 0. => Ok(0.),
        "SIGN" => Ok(x.signum()),
        "SIN" => Ok(x.sin()),
        "SINH" => Ok(x.sinh()),
        "SQRT" => Ok(x.sqrt()),
        "TAN" => Ok(x.tan()),
        "TANH" => Ok(x.tanh()),
        _ => Err(Scalar::Unknown),
    }
}

fn optional_number(args: &[Arg], index: usize, default: f64) -> Result<f64, Scalar> {
    match args.get(index) {
        Some(arg) if !arg.is_missing() => arg.numeric(),
        _ => Ok(default),
    }
}

fn multiple(number: f64, significance: f64, ceiling: bool) -> Result<f64, Scalar> {
    if number == 0. {
        return Ok(0.);
    }
    if significance == 0. {
        return if ceiling { Ok(0.) } else { Err(DIV_ZERO) };
    }
    if number > 0. && significance < 0. {
        return Err(NUM);
    }
    let quotient = number / significance;
    if !quotient.is_finite() {
        return Ok(number);
    }
    if quotient == 0. {
        return Ok(match (ceiling, quotient.is_sign_negative()) {
            (true, false) => significance,
            (false, true) => -significance,
            _ => 0.,
        });
    }
    let nearest = quotient.round();
    // Exact decimal multiples can be off by one unit in the last place after division.
    let multiple = if (quotient - nearest).abs() <= quotient.abs() * f64::EPSILON {
        nearest
    } else if ceiling {
        quotient.ceil()
    } else {
        quotient.floor()
    };
    Ok(multiple * significance)
}

fn combination(number: f64, chosen: f64) -> Result<f64, Scalar> {
    let n = number.trunc();
    let k = chosen.trunc();
    if number < 0. || chosen < 0. || n < k {
        return Err(NUM);
    }
    let k = k.min(n - k);
    // Even the smallest combination for an effective k this large overflows.
    if k >= 1024. {
        return Err(NUM);
    }
    let mut result = 1.;
    for i in 1..=k as u32 {
        let i = f64::from(i);
        result *= (n - k + i) / i;
    }
    Ok(result)
}

enum Rounding {
    Nearest,
    TowardZero,
    AwayFromZero,
}

fn round_decimal(number: f64, digits: f64, mode: Rounding) -> f64 {
    let places = digits.trunc().clamp(-309., 324.) as i32;
    if number == 0. {
        return 0.;
    }
    // Work with the shortest round-tripping decimal representation so that
    // scaling does not put decimal ties such as 1.005 on the wrong side.
    let scientific = format!("{:e}", number.abs());
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return number;
    };
    let Ok(exponent) = exponent.parse::<i32>() else {
        return number;
    };
    let (coefficient, length) = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .fold((0_u64, 0_i32), |(value, length), digit| {
            (value * 10 + u64::from(digit - b'0'), length + 1)
        });
    let discard = length - 1 - exponent - places;
    if discard <= 0 {
        return number;
    }
    let rounded = if discard > length {
        u64::from(matches!(mode, Rounding::AwayFromZero))
    } else {
        let scale = 10_u64.pow(discard as u32);
        let remainder = coefficient % scale;
        let increment = match mode {
            Rounding::Nearest => remainder >= scale / 2,
            Rounding::AwayFromZero => remainder != 0,
            Rounding::TowardZero => false,
        };
        coefficient / scale + u64::from(increment)
    };
    format!("{rounded}e{}", -places)
        .parse::<f64>()
        .unwrap_or(f64::NAN)
        .copysign(number)
}

fn financial(name: &str, args: &[Arg]) -> Result<f64, Scalar> {
    let first = args[0].numeric()?;
    let second = args[1].numeric()?;
    let third = args[2].numeric()?;
    let fourth = optional_number(args, 3, 0.)?;
    let timing = optional_number(args, 4, 0.)?;
    if name == "RATE" {
        let guess = optional_number(args, 5, 0.1)?;
        return rate(first, second, third, fourth, timing, guess);
    }
    let rate = first;
    if name == "NPER" {
        let (payment, present, future) = (second, third, fourth);
        if rate == 0. {
            return divide(-(present + future), payment);
        }
        let offset = payment * (1. + rate * timing);
        let denominator = offset + rate * present;
        let ratio_minus_one = -rate * (future + present) / denominator;
        let log_ratio = if ratio_minus_one.abs() < 0.5 {
            ratio_minus_one.ln_1p()
        } else {
            ((offset - rate * future) / denominator).ln()
        };
        return Ok(log_ratio / rate.ln_1p());
    }
    let (periods, amount, balance) = (second, third, fourth);
    let (growth, annuity) = annuity_factors(rate, periods);
    let payment_factor = (1. + rate * timing) * annuity;
    match name {
        // Apply payment timing before the annuity factor. The order matters
        // when two large cash flows nearly cancel.
        "FV" => Ok(-(balance * growth + amount * (1. + rate * timing) * annuity)),
        "PV" => divide(-(balance + amount * payment_factor), growth),
        "PMT" => divide(-(balance + amount * growth), payment_factor),
        _ => Err(Scalar::Unknown),
    }
}

fn divide(numerator: f64, denominator: f64) -> Result<f64, Scalar> {
    if denominator == 0. {
        Err(DIV_ZERO)
    } else {
        Ok(numerator / denominator)
    }
}

fn annuity_factors(rate: f64, periods: f64) -> (f64, f64) {
    if rate == 0. {
        return (1., periods);
    }
    if rate.abs() < 1e-6 {
        let log_growth = periods * rate.ln_1p();
        return (log_growth.exp(), log_growth.exp_m1() / rate);
    }
    let growth = (1. + rate).powf(periods);
    (growth, (growth - 1.) / rate)
}

fn npv(args: &[Arg]) -> Result<f64, Scalar> {
    let rate = args[0].numeric()?;
    if rate == -1. {
        return Err(DIV_ZERO);
    }
    let mut flows = Vec::new();
    let base = 1. + rate;
    for arg in &args[1..] {
        if arg.is_ref() || arg.values.len() != 1 {
            for value in &arg.values {
                match value {
                    Scalar::Number(number) => flows.push(*number),
                    Scalar::Unknown => return Err(Scalar::Unknown),
                    _ => {}
                }
            }
        } else {
            flows.push(arg.numeric()?);
        }
    }
    Ok(flows
        .into_iter()
        .rev()
        .fold(0., |value, amount| (value + amount) / base))
}

fn irr(args: &[Arg]) -> Result<f64, Scalar> {
    let mut flows = Vec::new();
    for value in &args[0].values {
        match value {
            Scalar::Number(number) => flows.push(*number),
            Scalar::Error(_) | Scalar::Unknown => return Err(value.clone()),
            _ => {}
        }
    }
    if !flows.iter().any(|&number| number < 0.) || !flows.iter().any(|&number| number > 0.) {
        return Err(NUM);
    }
    let guess = optional_number(args, 1, 0.1)?;
    let scale = flows.iter().copied().map(f64::abs).fold(0., f64::max);
    solve_rate(guess, scale, |rate| {
        let base = 1. + rate;
        let mut value = 0.;
        let mut derivative = 0.;
        for &amount in flows.iter().rev() {
            derivative = (derivative - value / base) / base;
            value = amount + value / base;
        }
        (value, derivative)
    })
}

fn rate(
    periods: f64,
    payment: f64,
    present: f64,
    future: f64,
    timing: f64,
    guess: f64,
) -> Result<f64, Scalar> {
    if periods <= 0. {
        return Err(NUM);
    }
    let scale = present.abs().max(future.abs()).max(payment.abs());
    solve_rate(guess, scale, |rate| {
        let (growth, annuity) = annuity_factors(rate, periods);
        let growth_derivative = periods * growth / (1. + rate);
        let annuity_derivative = if rate.abs() * periods.max(1.) < 1e-5 {
            let second = periods * (periods - 1.) / 2.;
            let third = second * (periods - 2.) / 3.;
            second + 2. * third * rate
        } else {
            (growth_derivative - annuity) / rate
        };
        let timing_factor = 1. + rate * timing;
        (
            present * growth + payment * timing_factor * annuity + future,
            present * growth_derivative
                + payment * (timing * annuity + timing_factor * annuity_derivative),
        )
    })
}

fn solve_rate(
    mut guess: f64,
    scale: f64,
    evaluate: impl Fn(f64) -> (f64, f64),
) -> Result<f64, Scalar> {
    if guess <= -1. {
        return Err(NUM);
    }
    for _ in 0..40 {
        let (value, derivative) = evaluate(guess);
        if value.abs() <= scale * 1e-12 {
            return Ok(guess);
        }
        let next = guess - value / derivative;
        if !next.is_finite() {
            break;
        }
        // Keep Newton iteration in the domain of the discount factor.
        guess = if next > -1. { next } else { (guess - 1.) / 2. };
    }
    Err(NUM)
}

fn poisson(args: &[Arg]) -> Result<f64, Scalar> {
    let events = args[0].numeric()?;
    let mean = args[1].numeric()?;
    let cumulative = match args[2].scalar() {
        Scalar::Text(text) if text.eq_ignore_ascii_case("true") => true,
        Scalar::Text(text) if text.eq_ignore_ascii_case("false") => false,
        value => value.numeric()? != 0.,
    };
    if events < 0. || mean < 0. {
        return Err(NUM);
    }
    let count = events.trunc();
    if mean == 0. {
        return Ok(f64::from(cumulative || count == 0.));
    }
    if !cumulative {
        return Ok(poisson_mass(count, mean));
    }
    if mean >= 1e8 {
        // At large means the continuity and skewness corrections keep the
        // normal approximation accurate without a tail sum of unbounded size.
        let z = ((count - mean) + 0.5) / mean.sqrt();
        if z.abs() > 40. {
            return Ok(f64::from(z > 0.));
        }
        let density = (-0.5 * z * z).exp() / TAU.sqrt();
        let tail = normal_tail(z.abs(), density);
        let normal_cdf = if z < 0. { tail } else { 1. - tail };
        return Ok((normal_cdf + density * (1. - z * z) / (6. * mean.sqrt())).clamp(0., 1.));
    }
    let lower_tail = count < mean;
    let mut position = if lower_tail { count } else { count + 1. };
    let mut term = poisson_mass(position, mean);
    let mut sum = term;
    loop {
        if lower_tail {
            term *= position / mean;
            position -= 1.;
        } else {
            position += 1.;
            term *= mean / position;
        }
        if term <= sum * f64::EPSILON {
            break;
        }
        sum += term;
    }
    Ok(if lower_tail { sum } else { 1. - sum }.clamp(0., 1.))
}

fn normal_tail(z: f64, density: f64) -> f64 {
    if z < 1.5 {
        // Integrate the standard normal density's Taylor series from zero.
        let mut term = z;
        let mut integral = z;
        for n in 1..=20 {
            let n = f64::from(n);
            term *= -0.5 * z * z / n;
            integral += term / (2. * n + 1.);
        }
        0.5 - integral / TAU.sqrt()
    } else {
        // The continued fraction for the normal tail converges away from zero.
        let fraction = (1..=128)
            .rev()
            .fold(0., |tail, n| f64::from(n) / (z + tail));
        density / (z + fraction)
    }
}

fn poisson_mass(count: f64, mean: f64) -> f64 {
    if count < 16. {
        let log_factorial: f64 = (2..=count as u32).map(|n| f64::from(n).ln()).sum();
        return (count * mean.ln() - mean - log_factorial).exp();
    }
    // Stirling's expansion combined with the log likelihood ratio avoids
    // subtracting large nearly equal terms when count is close to the mean.
    let inverse = 1. / count;
    let inverse_squared = inverse * inverse;
    let correction = inverse
        * (1. / 12.
            + inverse_squared
                * (-1. / 360.
                    + inverse_squared
                        * (1. / 1260.
                            + inverse_squared * (-1. / 1680. + inverse_squared / 1188.))));
    let offset = (mean - count) / count;
    let deviance = if offset.abs() < 1e-3 {
        let series = 0.5 + offset * (-1. / 3. + offset * (0.25 + offset * (-0.2 + offset / 6.)));
        count * offset * offset * series
    } else {
        count * (count.ln() - mean.ln()) + (mean - count)
    };
    (-deviance - correction - (TAU.ln() + count.ln()) / 2.).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_decimal_ties_and_negative_places() {
        assert_eq!(round_decimal(1.005, 2., Rounding::Nearest), 1.01);
        assert_eq!(round_decimal(-1.005, 2., Rounding::Nearest), -1.01);
        assert_eq!(round_decimal(1.12, 2., Rounding::AwayFromZero), 1.12);
        assert_eq!(round_decimal(-123., -2., Rounding::TowardZero), -100.);
        assert_eq!(round_decimal(-123., -2., Rounding::AwayFromZero), -200.);
    }

    #[test]
    fn rounds_signed_multiples_and_handles_zero_significance() {
        assert_eq!(multiple(-2.5, 2., true), Ok(-2.));
        assert_eq!(multiple(-2.5, 2., false), Ok(-4.));
        assert_eq!(multiple(-2.5, -2., true), Ok(-4.));
        assert_eq!(multiple(-2.5, -2., false), Ok(-2.));
        assert_eq!(multiple(0., 0., false), Ok(0.));
        assert_eq!(multiple(1., 0., false), Err(DIV_ZERO));
        assert!((multiple(0.3, 0.1, false).unwrap() - 0.3).abs() < 1e-15);
    }

    #[test]
    fn solves_periodic_rates_including_zero() {
        assert!((rate(58., -200., 8_000., 0., 0., 0.1).unwrap() - 0.01354125764).abs() < 1e-10);
        assert!(rate(10., -100., 1_000., 0., 0., 0.1).unwrap().abs() < 1e-12);
        assert!((annuity_factors(1e-18, 10.).1 - 10.).abs() < 1e-12);
    }

    #[test]
    fn discounts_numeric_cash_flows_in_argument_order() {
        let mut range = Arg::range((0, 0, 0), 1, 3);
        range.values = vec![
            Scalar::Number(100.),
            Scalar::Text("300".into()),
            Scalar::Number(200.),
        ];
        let args = [
            Arg::new(Scalar::Number(1.)),
            range,
            Arg::new(Scalar::Text("400".into())),
        ];
        assert_eq!(call("NPV", &args), Scalar::Number(150.));
    }

    #[test]
    fn poisson_mass_stays_finite_at_large_means() {
        assert!((poisson_mass(2., 5.) - 0.08422433748856833).abs() < 1e-15);
        assert!((poisson_mass(1e10, 1e10) * 1e5 - 1. / TAU.sqrt()).abs() < 1e-10);
        let args = [
            Arg::new(Scalar::Number(2.)),
            Arg::new(Scalar::Number(5.)),
            Arg::new(Scalar::Boolean(true)),
        ];
        let Scalar::Number(cumulative) = call("POISSON", &args) else {
            panic!("expected a cumulative probability");
        };
        assert!((cumulative - 0.12465201948308113).abs() < 1e-15);
    }
}
