//! Excel string functions and serial date/time functions.
use super::super::style::general_number;
use super::{Arg, Scalar};

mod dates;
mod format;
mod search;

const BAD: Scalar = Scalar::Error("#VALUE!");

pub(super) fn parse_number(source: &str) -> Result<f64, Scalar> {
    format::value(source)
}

pub(super) fn display(value: &Scalar) -> Result<String, Scalar> {
    Ok(match value {
        Scalar::Number(n) => general_number(*n),
        Scalar::Boolean(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Scalar::Blank => String::new(),
        Scalar::Text(s) => s.clone(),
        other => return Err(other.clone()),
    })
}

fn index(n: f64, minimum: usize) -> Result<usize, Scalar> {
    if n.trunc() < minimum as f64 {
        Err(BAD)
    } else {
        Ok(n as usize)
    }
}

fn chr(n: f64) -> Result<char, Scalar> {
    // Windows-1252 replaces ISO-8859-1's C1 control range.
    const C1: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";
    match n.trunc() as i64 {
        n @ 1..=127 | n @ 160..=255 => Ok(char::from(n as u8)),
        n @ 128..=159 => C1.chars().nth(n as usize - 128).ok_or(BAD),
        _ => Err(BAD),
    }
}

pub(super) fn call(name: &str, args: &[Arg], date_1904: bool) -> Scalar {
    evaluate(name, args, date_1904).unwrap_or_else(|e| e)
}

fn evaluate(name: &str, args: &[Arg], date_1904: bool) -> Result<Scalar, Scalar> {
    let arity = match name {
        "CONCATENATE" => 1..=255,
        "DOLLAR" | "HYPERLINK" | "LEFT" | "RIGHT" => 1..=2,
        "DAYS360" | "SEARCH" | "FIND" => 2..=3,
        "SUBSTITUTE" => 3..=4,
        "MID" | "DATE" | "TIME" => 3..=3,
        "REPLACE" => 4..=4,
        "EXACT" | "TEXT" => 2..=2,
        "CHAR" | "CLEAN" | "LOWER" | "UPPER" | "TRIM" | "T" | "LEN" | "VALUE" | "YEAR"
        | "MONTH" | "DAY" | "HOUR" | "MINUTE" | "SECOND" => 1..=1,
        _ => return Err(Scalar::Unknown),
    };
    if !arity.contains(&args.len()) {
        return Err(BAD);
    }
    let num = |i: usize| args[i].numeric();
    let optional = |i: usize, default: f64| args.get(i).map_or(Ok(default), Arg::numeric);
    let string = |i: usize| display(args[i].scalar());
    let shift = if date_1904 { 1462. } else { 0. };
    let calendar = |i: usize| {
        let n = num(i)?;
        if n < 0. {
            return Err(Scalar::Error("#NUM!"));
        }
        Ok(n + shift)
    };
    let text = match name {
        "CHAR" => chr(num(0)?)?.to_string(),
        "CLEAN" => string(0)?.chars().filter(|&c| c >= ' ').collect(),
        "CONCATENATE" => {
            let mut joined = String::new();
            for arg in args {
                let piece = display(arg.scalar())?;
                if joined.len().saturating_add(piece.len()) > 32767 * 4 {
                    return Err(BAD);
                }
                joined.push_str(&piece);
            }
            joined
        }
        "LOWER" => string(0)?.to_lowercase(),
        "UPPER" => string(0)?.to_uppercase(),
        "TRIM" => string(0)?
            .split(' ')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        "LEN" => return Ok(Scalar::Number(string(0)?.chars().count() as f64)),
        "EXACT" => return Ok(Scalar::Boolean(string(0)? == string(1)?)),
        "T" => match args[0].scalar() {
            Scalar::Text(s) => s.clone(),
            error @ (Scalar::Error(_) | Scalar::Unknown) => return Err(error.clone()),
            _ => String::new(),
        },
        "LEFT" | "RIGHT" => {
            let s = string(0)?;
            let count = index(optional(1, 1.)?, 0)?;
            if name == "LEFT" {
                s.chars().take(count).collect()
            } else {
                s.chars()
                    .skip(s.chars().count().saturating_sub(count))
                    .collect()
            }
        }
        "MID" => {
            let s = string(0)?;
            let start = index(num(1)?, 1)? - 1;
            s.chars().skip(start).take(index(num(2)?, 0)?).collect()
        }
        "REPLACE" => {
            let s = string(0)?;
            let start = index(num(1)?, 1)? - 1;
            let count = index(num(2)?, 0)?;
            let mut chars = s.chars();
            let mut result: String = chars.by_ref().take(start).collect();
            result.push_str(&string(3)?);
            result.extend(chars.skip(count));
            result
        }
        "FIND" | "SEARCH" => {
            let needle = string(0)?;
            let hay = string(1)?;
            let start = index(optional(2, 1.)?, 1)? - 1;
            return Ok(Scalar::Number(
                search::find(&needle, &hay, start, name == "SEARCH")? as f64,
            ));
        }
        "SUBSTITUTE" => {
            let s = string(0)?;
            let old = string(1)?;
            let new = string(2)?;
            let which = args
                .get(3)
                .map(|arg| index(arg.numeric()?, 1))
                .transpose()?;
            if old.is_empty() {
                s
            } else if let Some(which) = which {
                if let Some((i, _)) = s.match_indices(&old).nth(which - 1) {
                    let mut result = s;
                    result.replace_range(i..i + old.len(), &new);
                    result
                } else {
                    s
                }
            } else {
                let occurrences = s.matches(&old).count();
                let bytes = (s.len() - occurrences * old.len())
                    .saturating_add(occurrences.saturating_mul(new.len()));
                if bytes > 32767 * 4 {
                    return Err(BAD);
                }
                s.replace(&old, &new)
            }
        }
        "HYPERLINK" => {
            let location = string(0)?;
            if let Some(friendly) = args.get(1) {
                return Ok(friendly.scalar().clone());
            }
            location
        }
        "VALUE" => {
            let n = match args[0].scalar() {
                Scalar::Text(s) => parse_number(s)?,
                Scalar::Number(n) => *n,
                Scalar::Blank => 0.,
                e @ (Scalar::Error(_) | Scalar::Unknown) => return Err(e.clone()),
                Scalar::Boolean(_) => return Err(BAD),
            };
            return Ok(Scalar::finite(n));
        }
        "DOLLAR" => format::dollar(num(0)?, optional(1, 2.)?)?,
        "TEXT" => format::numeric_text(num(0)?, &string(1)?)?,
        "DATE" => {
            let serial = dates::date(num(0)?, num(1)?, num(2)?)? as f64 - shift;
            if serial < 0. {
                return Err(Scalar::Error("#NUM!"));
            }
            return Ok(Scalar::Number(serial));
        }
        "YEAR" | "MONTH" | "DAY" => {
            let (y, m, d) = dates::parts(calendar(0)?)?;
            return Ok(Scalar::Number(match name {
                "YEAR" => y,
                "MONTH" => m,
                _ => d,
            } as f64));
        }
        "DAYS360" => {
            let european = match args.get(2).map(Arg::scalar) {
                Some(Scalar::Text(s)) if s.eq_ignore_ascii_case("true") => true,
                Some(Scalar::Text(s)) if s.eq_ignore_ascii_case("false") => false,
                _ => optional(2, 0.)? != 0.,
            };
            return Ok(Scalar::Number(
                dates::days360(calendar(0)?, calendar(1)?, european)? as f64,
            ));
        }
        "TIME" => return Ok(Scalar::Number(dates::time(num(0)?, num(1)?, num(2)?)?)),
        "HOUR" | "MINUTE" | "SECOND" => {
            let s = dates::seconds(num(0)?)?;
            return Ok(Scalar::Number(match name {
                "HOUR" => s / 3600,
                "MINUTE" => s / 60 % 60,
                _ => s % 60,
            } as f64));
        }
        _ => return Err(Scalar::Unknown),
    };
    if text.chars().count() > 32767 {
        return Err(BAD);
    }
    Ok(Scalar::Text(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txt(s: &str) -> Arg {
        Arg::new(Scalar::Text(s.into()))
    }
    fn n(v: f64) -> Arg {
        Arg::new(Scalar::Number(v))
    }

    #[test]
    fn search_wildcards_and_unicode_positions() {
        assert_eq!(
            call("SEARCH", &[txt("b~*?"), txt("αB*x")], false),
            Scalar::Number(2.)
        );
        assert_eq!(
            call("FIND", &[txt("x"), txt("αx"), n(2.)], false),
            Scalar::Number(2.)
        );
        assert_eq!(call("SEARCH", &[txt("x"), txt("x"), n(0.)], false), BAD);
        assert_eq!(
            call("MID", &[txt("abλcd"), n(2.), n(2.)], false),
            Scalar::Text("bλ".into())
        );
    }

    #[test]
    fn number_formatting_and_currency() {
        assert_eq!(
            call("DOLLAR", &[n(-12345.5), n(0.)], false),
            Scalar::Text("($12,346)".into())
        );
        assert_eq!(
            call("TEXT", &[n(5.1), txt("000.##")], false),
            Scalar::Text("005.1".into())
        );
        for (num, code, expected) in [
            (2., "0%", "200%"),
            (321.321, "#.##", "321.32"),
            (2534., "$#,##0.00", "$2,534.00"),
        ] {
            assert_eq!(
                call("TEXT", &[n(num), txt(code)], false),
                Scalar::Text(expected.into())
            );
        }
        assert_eq!(
            call("VALUE", &[txt(" $1,234.50 ")], false),
            Scalar::Number(1234.5)
        );
        assert_eq!(call("VALUE", &[txt("12,34")], false), BAD);
    }

    #[test]
    fn calendar_epochs_and_time_rollover() {
        assert_eq!(
            call("DATE", &[n(1904.), n(1.), n(1.)], true),
            Scalar::Number(0.)
        );
        assert_eq!(call("YEAR", &[n(0.)], true), Scalar::Number(1904.));
        assert_eq!(
            call("TIME", &[n(27.), n(0.), n(0.)], false),
            Scalar::Number(0.125)
        );
        assert_eq!(
            call("DAYS360", &[n(534.), n(1.00001)], false),
            Scalar::Number(-526.)
        );
    }
}
