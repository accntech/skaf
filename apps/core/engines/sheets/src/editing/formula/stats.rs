//! Numeric aggregates preserve the distinction between values supplied directly
//! and values read from worksheet cells.
use super::{Arg, Scalar};
use std::collections::HashMap;

mod criteria;

const VALUE: Scalar = Scalar::Error("#VALUE!");
const NUM: Scalar = Scalar::Error("#NUM!");
const DIV_ZERO: Scalar = Scalar::Error("#DIV/0!");
const NA: Scalar = Scalar::Error("#N/A");

pub(super) fn call(name: &str, args: &[Arg]) -> Scalar {
    match name {
        "COUNT" | "COUNTA" | "COUNTBLANK" => count(name, args),
        "COUNTIF" | "SUMIF" => criteria::conditional(name, args),
        "SUBTOTAL" => subtotal(args),
        "SUMPRODUCT" => sum_product(args),
        "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2" => paired_sum(name, args),
        "SMALL" | "LARGE" => rank(name, args),
        "MODE" | "MODE.SNGL" => mode(args),
        "AVEDEV" | "AVERAGE" | "AVERAGEA" | "DEVSQ" | "MAX" | "MAXA" | "MEDIAN" | "MIN"
        | "MINA" | "PRODUCT" | "STDEV" | "STDEV.S" | "STDEVP" | "STDEV.P" | "STDEVA"
        | "STDEVPA" | "SUM" | "SUMSQ" | "VAR" | "VAR.S" | "VARP" | "VAR.P" | "VARA" | "VARPA" => {
            aggregate(name, args)
        }
        _ => Scalar::Unknown,
    }
}

fn count(name: &str, args: &[Arg]) -> Scalar {
    if name == "COUNTBLANK" && !matches!(args, [range] if range.is_ref()) {
        return VALUE;
    }
    let mut count = 0usize;
    for arg in args {
        for value in &arg.values {
            if *value == Scalar::Unknown {
                return Scalar::Unknown;
            }
            let include = match name {
                "COUNTA" => !matches!(value, Scalar::Blank) || arg.is_missing(),
                "COUNTBLANK" => {
                    matches!(value, Scalar::Blank)
                        || matches!(value, Scalar::Text(s) if s.is_empty())
                }
                _ => {
                    matches!(value, Scalar::Number(_)) || (!arg.is_ref() && value.numeric().is_ok())
                }
            };
            count += usize::from(include);
        }
    }
    Scalar::Number(count as f64)
}

fn numbers(args: &[Arg], include_logical_text: bool) -> Result<Vec<f64>, Scalar> {
    let mut output = Vec::new();
    for arg in args {
        for value in &arg.values {
            let number = match value {
                Scalar::Number(n) => *n,
                Scalar::Error(_) | Scalar::Unknown => return Err(value.clone()),
                Scalar::Blank if arg.is_missing() => 0.0,
                Scalar::Blank => continue,
                _ if !arg.is_ref() => value.numeric()?,
                Scalar::Boolean(b) if include_logical_text => f64::from(*b),
                Scalar::Text(_) if include_logical_text => 0.0,
                _ => continue,
            };
            output.push(number);
        }
    }
    Ok(output)
}

fn aggregate(name: &str, args: &[Arg]) -> Scalar {
    let include_logical_text = matches!(
        name,
        "AVERAGEA" | "MINA" | "MAXA" | "VARA" | "VARPA" | "STDEVA" | "STDEVPA"
    );
    let mut values = match numbers(args, include_logical_text) {
        Ok(values) => values,
        Err(error) => return error,
    };
    let count = values.len() as f64;
    let result = match name {
        "SUM" => values.iter().sum(),
        "SUMSQ" => values.iter().map(|n| n * n).sum(),
        "PRODUCT" if values.is_empty() => 0.,
        "PRODUCT" => values.iter().product(),
        "MIN" | "MINA" => values.into_iter().reduce(f64::min).unwrap_or(0.),
        "MAX" | "MAXA" => values.into_iter().reduce(f64::max).unwrap_or(0.),
        "AVERAGE" | "AVERAGEA" if values.is_empty() => return DIV_ZERO,
        "AVERAGE" | "AVERAGEA" => values.iter().sum::<f64>() / count,
        "MEDIAN" if values.is_empty() => return NUM,
        "MEDIAN" => {
            let middle = values.len() / 2;
            values.sort_unstable_by(f64::total_cmp);
            if values.len().is_multiple_of(2) {
                values[middle].midpoint(values[middle - 1])
            } else {
                values[middle]
            }
        }
        "DEVSQ" | "AVEDEV" if values.is_empty() => return NUM,
        _ => {
            let sample = matches!(
                name,
                "STDEV" | "STDEV.S" | "STDEVA" | "VAR" | "VAR.S" | "VARA"
            );
            if values.is_empty() || (sample && values.len() < 2) {
                return DIV_ZERO;
            }
            // Center at the first observation before computing the mean to
            // preserve small differences between large, nearly equal values.
            let origin = values[0];
            let offset = values.iter().map(|x| x - origin).sum::<f64>() / count;
            let deviations = values.iter().map(|x| (x - origin) - offset);
            if name == "AVEDEV" {
                deviations.map(f64::abs).sum::<f64>() / count
            } else {
                let sum = deviations.map(|d| d * d).sum::<f64>();
                match name {
                    "DEVSQ" => sum,
                    _ => {
                        let variance = sum / if sample { count - 1. } else { count };
                        if name.starts_with("STDEV") {
                            variance.sqrt()
                        } else {
                            variance
                        }
                    }
                }
            }
        }
    };
    Scalar::finite(result)
}

fn mode(args: &[Arg]) -> Scalar {
    let mut counts = HashMap::new();
    let mut order = Vec::new();
    for arg in args {
        for value in &arg.values {
            let number = match value {
                Scalar::Number(n) => *n,
                Scalar::Error(_) | Scalar::Unknown => return value.clone(),
                _ if arg.values.len() == 1 => return VALUE,
                _ => continue,
            };
            let key = if number == 0. { 0 } else { number.to_bits() };
            let count = counts.entry(key).or_insert(0usize);
            if *count == 0 {
                order.push(key);
            }
            *count += 1;
        }
    }
    let mut best_count = 1;
    let mut result = NA;
    for key in order {
        if counts[&key] > best_count {
            best_count = counts[&key];
            result = Scalar::Number(f64::from_bits(key));
        }
    }
    result
}

fn rank(name: &str, args: &[Arg]) -> Scalar {
    let [data, k] = args else { return VALUE };
    let k = match k.numeric() {
        Ok(k) => k.ceil(),
        Err(error) => return error,
    };
    let mut values = match numbers(std::slice::from_ref(data), false) {
        Ok(values) => values,
        Err(error) => return error,
    };
    if !(1.0..=values.len() as f64).contains(&k) {
        return NUM;
    }
    let index = if name == "LARGE" {
        values.len() - k as usize
    } else {
        k as usize - 1
    };
    let (_, value, _) = values.select_nth_unstable_by(index, f64::total_cmp);
    Scalar::Number(*value)
}

fn subtotal(args: &[Arg]) -> Scalar {
    let Some((kind, data)) = args.split_first() else {
        return VALUE;
    };
    if data.is_empty() {
        return VALUE;
    }
    let number = match kind.numeric() {
        Ok(number) => number.trunc(),
        Err(error) => return error,
    };
    let function = match number as i64 {
        1 | 101 => "AVERAGE",
        2 | 102 => "COUNT",
        3 | 103 => "COUNTA",
        4 | 104 => "MAX",
        5 | 105 => "MIN",
        6 | 106 => "PRODUCT",
        7 | 107 => "STDEV",
        8 | 108 => "STDEVP",
        9 | 109 => "SUM",
        10 | 110 => "VAR",
        11 | 111 => "VARP",
        _ => return VALUE,
    };
    call(function, data)
}

fn sum_product(args: &[Arg]) -> Scalar {
    let Some(first) = args.first() else {
        return VALUE;
    };
    if args
        .iter()
        .any(|arg| arg.rows != first.rows || arg.columns != first.columns)
    {
        return VALUE;
    }
    let mut sum = 0.;
    for index in 0..first.values.len() {
        let mut product = 1.;
        for arg in args {
            let value = &arg.values[index];
            product *= match value {
                Scalar::Number(n) => *n,
                Scalar::Error(_) | Scalar::Unknown => return value.clone(),
                _ if first.values.len() == 1 && arg.is_ref() => return VALUE,
                _ if first.values.len() == 1 => match value.numeric() {
                    Ok(n) => n,
                    Err(error) => return error,
                },
                _ => 0.,
            };
        }
        sum += product;
    }
    Scalar::finite(sum)
}

fn paired_sum(name: &str, args: &[Arg]) -> Scalar {
    let [left, right] = args else {
        return VALUE;
    };
    if left.values.len() != right.values.len() {
        return NA;
    }
    for arg in args {
        if let Some(error) = arg
            .values
            .iter()
            .find(|v| matches!(v, Scalar::Error(_) | Scalar::Unknown))
        {
            return error.clone();
        }
    }
    let mut pairs = 0usize;
    let mut sum = 0.;
    for (a, b) in left.values.iter().zip(&right.values) {
        if let (Scalar::Number(x), Scalar::Number(y)) = (a, b) {
            pairs += 1;
            sum += match name {
                "SUMX2MY2" => x * x - y * y,
                "SUMX2PY2" => x * x + y * y,
                _ => (x - y) * (x - y),
            };
        }
    }
    if pairs == 0 {
        DIV_ZERO
    } else {
        Scalar::finite(sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(values: Vec<Scalar>) -> Arg {
        let mut arg = Arg::new(Scalar::Blank);
        arg.rows = values.len();
        arg.reference = Some((0, 0, 0));
        arg.values = values;
        arg
    }

    #[test]
    fn aggregate_coercion_depends_on_the_argument_source() {
        let args = [
            range(vec![
                Scalar::Boolean(true),
                Scalar::Text("9".into()),
                Scalar::Blank,
            ]),
            Arg::new(Scalar::Text("2".into())),
        ];
        assert_eq!(call("SUM", &args), Scalar::Number(2.));
        assert_eq!(call("AVERAGEA", &args), Scalar::Number(1.));
    }

    #[test]
    fn variance_preserves_spread_between_close_large_values() {
        let origin = 1e16;
        let args = [range(vec![
            Scalar::Number(origin),
            Scalar::Number(origin + 2.),
        ])];
        assert_eq!(call("VAR", &args), Scalar::Number(2.));
        assert_eq!(call("VARP", &args), Scalar::Number(1.));
    }

    #[test]
    fn paired_sum_ignores_both_entries_when_one_is_text() {
        let args = [
            range(vec![Scalar::Number(5.), Scalar::Text("8".into())]),
            range(vec![Scalar::Number(3.), Scalar::Number(2.)]),
        ];
        assert_eq!(call("SUMXMY2", &args), Scalar::Number(4.));
    }

    #[test]
    fn countif_handles_wildcards_escapes_and_error_criteria() {
        let data = || {
            range(vec![
                Scalar::Text("Draft*".into()),
                Scalar::Text("drafts".into()),
                DIV_ZERO,
            ])
        };
        let criteria = |s: &str| Arg::new(Scalar::Text(s.into()));
        assert_eq!(
            call("COUNTIF", &[data(), criteria("d?af*")]),
            Scalar::Number(2.)
        );
        assert_eq!(
            call("COUNTIF", &[data(), criteria("draft~*")]),
            Scalar::Number(1.)
        );
        assert_eq!(
            call("COUNTIF", &[data(), Arg::new(DIV_ZERO)]),
            Scalar::Number(1.)
        );
    }
}
