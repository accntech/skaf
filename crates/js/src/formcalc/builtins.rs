use super::ast::Expr;
use super::dates::{MAX_DAYS, civil_from_days, days_from_civil, format_date, parse_date};
use super::parser::parse;
use super::value::{Val, fixed, is_numeric_text, parse_num};
use super::words::{decode_entities, word_num};
use super::{EVAL_TOO_LONG, Interp, MAX_STRING, R, STRING_TOO_LONG, XfaKind, is_limit};

fn encode_text(input: &str, markup: bool) -> R<String> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len().min(MAX_STRING));
    for ch in input.chars() {
        if markup {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                _ => out.push(ch),
            }
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                out.push('%');
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 15)]));
            }
        }
        if out.len() > MAX_STRING {
            return Err(STRING_TOO_LONG.into());
        }
    }
    Ok(out)
}

fn decode_url(input: String) -> String {
    if !input.as_bytes().contains(&b'%') {
        return input;
    }
    let mut bytes = input.into_bytes();
    let (mut read, mut write) = (0, 0);
    while read < bytes.len() {
        let escaped = if let [b'%', hi, lo, ..] = &bytes[read..] {
            char::from(*hi).to_digit(16).zip(char::from(*lo).to_digit(16)).map(|(a, b)| ((a << 4) | b) as u8)
        } else {
            None
        };
        bytes[write] = escaped.unwrap_or(bytes[read]);
        write += 1;
        read += if escaped.is_some() { 3 } else { 1 };
    }
    bytes.truncate(write);
    String::from_utf8(bytes).unwrap_or_else(|invalid| String::from_utf8_lossy(invalid.as_bytes()).into_owned())
}

fn number_picture(value: f64, pattern: &str) -> String {
    let (whole, tail) = pattern.split_once('.').unwrap_or((pattern, ""));
    let decimals = tail.bytes().filter(|b| matches!(b, b'9' | b'z' | b'Z')).take(20).count();
    let digits = whole.bytes().filter(|&b| b == b'9').take(20).count();
    let width = digits + decimals + usize::from(decimals != 0);
    let magnitude = format!("{:0>width$}", fixed(value.abs(), decimals));
    let end = magnitude.find('.').unwrap_or(magnitude.len());
    let mut result = String::new();
    if value < 0.0 && magnitude.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
        result.push('-');
    }
    if pattern.contains('$') {
        result.push('$');
    }
    let grouping = pattern.contains(',');
    for (i, ch) in magnitude[..end].char_indices() {
        if grouping && i != 0 && (end - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(ch);
    }
    result.push_str(&magnitude[end..]);
    result
}
impl Interp<'_> {
    /// A built-in function: its result is never a string past [`MAX_STRING`], and work on
    /// long strings is charged to the step budget.
    pub(super) fn builtin(&mut self, name: &str, args: &[Expr]) -> R<Val> {
        let result = self.builtin_inner(name, args)?;
        match &result {
            Val::Str(value) if value.len() > MAX_STRING => Err(STRING_TOO_LONG.into()),
            Val::Str(value) => {
                self.charge((value.len() / 256) as u64)?;
                Ok(result)
            }
            _ => Ok(result),
        }
    }

    fn builtin_inner(&mut self, name: &str, args: &[Expr]) -> R<Val> {
        let lower = name.to_ascii_lowercase();
        for group in [Self::date_builtin, Self::financial_builtin, Self::unit_builtin] {
            if let Some(value) = group(self, &lower, args)? {
                return Ok(value);
            }
        }
        Ok(match lower.as_str() {
            "abs" | "ceil" | "floor" => {
                let value = self.arg_num(args, 0)?;
                Val::Num(match lower.as_str() {
                    "ceil" => value.ceil(),
                    "floor" => value.floor(),
                    _ => value.abs(),
                })
            }
            "mod" => {
                let (a, b) = (self.arg_num(args, 0)?, self.arg_num(args, 1)?);
                if b == 0.0 {
                    return Err("division by zero".into());
                }
                Val::Num(a - b * (a / b).trunc())
            }
            "round" => {
                let a = self.arg_num(args, 0)?;
                let places = if args.len() > 1 { self.arg_num(args, 1)?.clamp(0.0, 12.0) as i32 } else { 0 };
                let k = 10f64.powi(places);
                let scaled = a * k;
                if scaled.is_finite() { Val::Num(scaled.round() / k) } else { Val::Num(a) }
            }
            "count" => {
                // Non-null values and objects: an empty field doesn't count, a subform does.
                let mut count = 0;
                for candidate in self.arg_values_keeping(args, true)? {
                    let populated = match candidate {
                        Val::Node(id) => self.node(id).is_some_and(|node| match node.kind {
                            XfaKind::Field | XfaKind::ExclGroup => !node.value.is_empty(),
                            _ => true,
                        }),
                        value => !self.is_null(&value),
                    };
                    count += usize::from(populated);
                }
                Val::Num(count as f64)
            }
            "sum" | "avg" | "max" | "min" => {
                let vals = self.arg_values(args)?;
                let values = vals.iter().map(|v| self.to_num(v));
                match lower.as_str() {
                    "sum" => Val::Num(values.sum()),
                    "avg" if vals.is_empty() => Val::Null,
                    "avg" => Val::Num(values.sum::<f64>() / vals.len() as f64),
                    "max" => values.reduce(f64::max).map_or(Val::Null, Val::Num),
                    _ => values.reduce(f64::min).map_or(Val::Null, Val::Num),
                }
            }
            // ── logical
            "choose" => {
                let choice = self.arg_num(args, 0)?;
                if choice.is_finite() && choice >= 1.0 { self.arg(args, choice as usize)? } else { Val::Null }
            }
            "exists" => {
                let found = match args.first().map(|expr| self.all_of(expr)).transpose() {
                    Ok(nodes) => nodes.is_some_and(|v| !v.is_empty()),
                    Err(reason) if is_limit(&reason) => return Err(reason),
                    Err(_) => false,
                };
                Val::Num(f64::from(found))
            }
            "hasvalue" => {
                let input = self.arg(args, 0)?;
                Val::Num(f64::from(!self.is_null(&input) && !matches!(input, Val::Str(ref text) if text.trim().is_empty())))
            }
            "oneof" => {
                let needle = self.arg(args, 0)?;
                let candidates = self.arg_values(args.get(1..).unwrap_or_default())?;
                let base_cost = self.cost(&needle).saturating_add(1);
                for candidate in candidates {
                    self.charge(base_cost.saturating_add(self.cost(&candidate)))?;
                    if self.binary("==", needle.clone(), candidate).is_ok_and(|result| self.truthy(&result)) {
                        return Ok(Val::Num(1.0));
                    }
                }
                Val::Num(0.0)
            }
            "within" => {
                let v = self.arg(args, 0)?;
                let (lo, hi) = (self.arg(args, 1)?, self.arg(args, 2)?);
                let ok = self.binary(">=", v.clone(), lo).is_ok_and(|r| self.truthy(&r)) && self.binary("<=", v, hi).is_ok_and(|r| self.truthy(&r));
                Val::Num(if ok { 1.0 } else { 0.0 })
            }
            // ── strings
            "at" => {
                let (s, sub) = (self.arg_str(args, 0)?, self.arg_str(args, 1)?);
                Val::Num(if sub.is_empty() { 0.0 } else { s.find(&sub).map_or(0.0, |b| s[..b].chars().count() as f64 + 1.0) })
            }
            "concat" => {
                let mut joined = String::new();
                for position in 0..args.len() {
                    let text = self.arg_str(args, position)?;
                    if text.len() > MAX_STRING.saturating_sub(joined.len()) {
                        return Err(STRING_TOO_LONG.into());
                    }
                    joined.push_str(&text);
                }
                Val::Str(joined)
            }
            "left" | "right" => {
                let mut text = self.arg_str(args, 0)?;
                let width = self.arg_num(args, 1)?.max(0.0) as usize;
                if lower == "left" {
                    if let Some((end, _)) = text.char_indices().nth(width) {
                        text.truncate(end);
                    }
                } else if width == 0 {
                    text.clear();
                } else if let Some((begin, _)) = text.char_indices().rev().nth(width - 1) {
                    text.drain(..begin);
                }
                Val::Str(text)
            }
            "len" => Val::Num(self.arg_str(args, 0)?.chars().count() as f64),
            "lower" => Val::Str(self.arg_str(args, 0)?.to_lowercase()),
            "upper" => Val::Str(self.arg_str(args, 0)?.to_uppercase()),
            "ltrim" => Val::Str(self.arg_str(args, 0)?.trim_start().to_string()),
            "rtrim" => Val::Str(self.arg_str(args, 0)?.trim_end().to_string()),
            "space" => {
                let k = self.arg_num(args, 0)?.clamp(0.0, MAX_STRING as f64) as usize;
                Val::Str(" ".repeat(k))
            }
            "str" => {
                let v = self.arg_num(args, 0)?;
                let width = if args.len() > 1 { self.arg_num(args, 1)?.clamp(0.0, 1000.0) as usize } else { 10 };
                let prec = if args.len() > 2 { self.arg_num(args, 2)?.clamp(0.0, 20.0) as usize } else { 0 };
                let text = fixed(v, prec);
                Val::Str(if text.len() > width { "*".repeat(width) } else { format!("{text:>width$}") })
            }
            "substr" | "stuff" => {
                let mut input = self.arg_str(args, 0)?;
                let skip = (self.arg_num(args, 1)?.max(1.0) as usize).saturating_sub(1);
                let span = self.arg_num(args, 2)?.max(0.0) as usize;
                let offset = |text: &str, n| text.char_indices().nth(n).map_or(text.len(), |(p, _)| p);
                let begin = offset(&input, skip);
                let end = begin + offset(&input[begin..], span);
                if lower == "substr" {
                    input.truncate(end);
                    input.drain(..begin);
                } else {
                    let inserted = if args.len() > 3 { self.arg_str(args, 3)? } else { String::new() };
                    if inserted.len() > MAX_STRING.saturating_sub(input.len() - (end - begin)) {
                        return Err(STRING_TOO_LONG.into());
                    }
                    input.replace_range(begin..end, &inserted);
                }
                Val::Str(input)
            }
            "replace" => {
                let original = self.arg_str(args, 0)?;
                let search = self.arg_str(args, 1)?;
                let replacement = if args.len() > 2 { self.arg_str(args, 2)? } else { String::new() };
                if search.is_empty() || !original.contains(&search) {
                    return Ok(Val::Str(original));
                }
                let mut result = String::with_capacity(original.len().min(MAX_STRING));
                let mut remaining = MAX_STRING.saturating_sub(original.len());
                let mut parts = original.split(search.as_str());
                result.push_str(parts.next().unwrap_or_default());
                for part in parts {
                    remaining = remaining.checked_sub(replacement.len()).ok_or(STRING_TOO_LONG)?;
                    result.push_str(&replacement);
                    result.push_str(part);
                }
                Val::Str(result)
            }
            "wordnum" => {
                let v = self.arg_num(args, 0)?;
                let kind = if args.len() > 1 { self.arg_num(args, 1)? } else { 0.0 };
                Val::Str(word_num(v, kind == 2.0))
            }
            "uuid" => Val::Str(format!("{:032x}", (self.steps as u128).wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835))),
            "encode" | "decode" => {
                let s = self.arg_str(args, 0)?;
                let kind = if args.len() > 1 { self.arg_str(args, 1)?.to_ascii_lowercase() } else { "url".into() };
                Val::Str(match (lower.as_str(), kind.as_str()) {
                    ("encode", kind) => encode_text(&s, matches!(kind, "html" | "xml"))?,
                    ("decode", "html" | "xml") => decode_entities(&s, kind == "html"),
                    _ => decode_url(s),
                })
            }
            "format" => {
                // Number pictures: `9` digit, `z` optional digit, `,` separator, `.` point, `$`.
                let picture = self.arg_str(args, 0)?;
                let value = self.arg(args, 1)?;
                let date = picture.as_bytes().windows(2).any(|pair| pair.eq_ignore_ascii_case(b"yy") || pair.eq_ignore_ascii_case(b"dd"));
                if date {
                    let input = self.to_str(&value);
                    let day = parse_num(&input).filter(|day| is_numeric_text(&input) && day.abs() < MAX_DAYS);
                    let civil = day.map(|d| civil_from_days(d as i64)).or_else(|| parse_date(&input, "YYYY-MM-DD"));
                    Val::Str(civil.map_or(input, |(y, m, d)| format_date(y, m, d, &picture)))
                } else {
                    Val::Str(number_picture(self.to_num(&value), &picture))
                }
            }
            "parse" => {
                let pic = self.arg_str(args, 0)?;
                let s = self.arg_str(args, 1)?;
                if pic.to_ascii_uppercase().contains("YY") {
                    // The canonical form of a date is ISO.
                    return Ok(parse_date(&s, &pic).map_or(Val::Null, |(y, m, d)| Val::Str(format_date(y, m, d, "YYYY-MM-DD"))));
                }
                let cleaned: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
                parse_num(&cleaned).map_or(Val::Null, Val::Num)
            }
            "ref" => {
                let Some(e) = args.first() else { return Ok(Val::Null) };
                self.eval(e)?
            }
            "eval" => {
                let source = self.arg_str(args, 0)?;
                if source.len() > crate::MAX_SCRIPT_BYTES.saturating_sub(self.evaluated) {
                    return Err(EVAL_TOO_LONG.into());
                }
                self.evaluated += source.len();
                self.charge((source.len() / 16) as u64)?;
                self.block(&parse(&source)?)?.1
            }
            "get" | "post" | "put" => return Err(format!("{name}: network access is not available to form scripts")),
            _ => return Err(format!("unknown function {name}")),
        })
    }

    fn date_builtin(&mut self, lower: &str, args: &[Expr]) -> R<Option<Val>> {
        let value = match lower {
            "date" | "time" => {
                #[cfg(not(target_arch = "wasm32"))]
                let elapsed = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
                #[cfg(target_arch = "wasm32")]
                let elapsed = std::time::Duration::ZERO;
                let millis = elapsed.as_millis();
                Val::Num(if lower == "time" { millis % 86_400_000 } else { 25_568 + millis / 86_400_000 } as f64)
            }
            "date2num" | "isodate2num" => {
                let input = self.arg_str(args, 0)?;
                let custom = if lower == "date2num" && args.len() > 1 { Some(self.arg_str(args, 1)?) } else { None };
                let default = custom.as_deref().unwrap_or("YYYY-MM-DD");
                let days = [default, "YYYYMMDD", "YYYY-MM-DD"].into_iter().find_map(|pattern| parse_date(&input, pattern));
                Val::Num(days.map_or(0.0, |(y, m, d)| days_from_civil(y, m, d) as f64))
            }
            "num2date" => {
                let day = self.arg_num(args, 0)?;
                let pattern = if args.len() > 1 { self.arg_str(args, 1)? } else { "MMM D, YYYY".to_owned() };
                if day.abs() < MAX_DAYS {
                    let (y, m, d) = civil_from_days(day as i64);
                    Val::Str(format_date(y, m, d, &pattern))
                } else {
                    Val::Null
                }
            }
            "datefmt" | "localdatefmt" => {
                let index = self.arg_num(args, 0)? as i32;
                const STYLES: [&str; 5] = ["MMM D, YYYY", "M/D/YY", "MMM D, YYYY", "MMMM D, YYYY", "EEEE, MMMM D, YYYY"];
                Val::Str(STYLES.get(index as usize).unwrap_or(&STYLES[0]).to_string())
            }
            "timefmt" | "localtimefmt" => Val::Str("HH:MM:SS".into()),
            "num2time" | "num2gmtime" => {
                let ms = self.arg_num(args, 0)?;
                if !ms.is_finite() || ms < 0.0 {
                    return Ok(Some(Val::Null));
                }
                let s = (ms / 1000.0) as u64;
                Val::Str(format!("{:02}:{:02}:{:02}", (s / 3600) % 24, (s / 60) % 60, s % 60))
            }
            "time2num" | "isotime2num" => {
                let s = self.arg_str(args, 0)?;
                // ISO 8601 allows a leading "T", a trailing "Z" and fractional seconds.
                let text = s.trim();
                let middle = text.strip_prefix(['T', 't']).unwrap_or(text);
                let mut parts = middle.strip_suffix(['Z', 'z']).unwrap_or(middle).split(':').map(str::trim);
                let mut component = || parts.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or_default().min(1_000_000);
                let minutes = component() * 60 + component();
                let seconds = parts.next().and_then(|x| x.parse::<f64>().ok()).filter(|x| x.is_finite()).unwrap_or_default().clamp(0.0, 1_000_000.0);
                Val::Num((minutes * 60_000) as f64 + (seconds * 1000.0).round())
            }
            _ => return Ok(None),
        };
        Ok(Some(value))
    }

    fn financial_builtin(&mut self, lower: &str, args: &[Expr]) -> R<Option<Val>> {
        if lower == "npv" {
            let rate = self.arg_num(args, 0)?;
            let flows = self.arg_values(args.get(1..).unwrap_or_default())?;
            let discounted = flows.iter().zip(1i32..).map(|(flow, period)| self.to_num(flow) / (1.0 + rate).powi(period));
            return Ok(Some(Val::Num(discounted.sum())));
        }
        if !matches!(lower, "fv" | "pv" | "pmt" | "term" | "cterm" | "rate" | "ipmt" | "ppmt" | "apr") {
            return Ok(None);
        }
        let a = self.arg_num(args, 0)?;
        let b = self.arg_num(args, 1)?;
        let c = self.arg_num(args, 2)?;
        let payment = |balance: f64, rate: f64, periods: f64| {
            if rate == 0.0 { balance / periods } else { balance * rate / (1.0 - (1.0 + rate).powf(-periods)) }
        };
        let result = match lower {
            "fv" | "pv" if b == 0.0 => a * c,
            "fv" => a * (((1.0 + b).powf(c) - 1.0) / b),
            "pv" => a * ((1.0 - (1.0 + b).powf(-c)) / b),
            "pmt" if c <= 0.0 => return Err("Pmt needs a positive number of periods".into()),
            "pmt" => payment(a, b, c),
            "ipmt" | "ppmt" => {
                let start = self.arg_num(args, 3)?.max(1.0);
                let count = self.arg_num(args, 4)?.max(1.0);
                let rate = b / 12.0;
                let initial_interest = a * rate;
                // Several rounding operations separate an annual rate and its monthly interest.
                let tolerance = if initial_interest.is_finite() { initial_interest.abs() * (4.0 * f64::EPSILON) } else { 0.0 };
                if c < initial_interest - tolerance {
                    return Ok(Some(Val::Num(0.0)));
                }
                let mut balance = a;
                let mut total = 0.0;
                for month in 1..=((start + count - 1.0).min(10_000.0) as u32) {
                    self.step()?;
                    let interest = balance * rate;
                    let principal = (c - interest).min(balance);
                    if month >= start as u32 {
                        total += if lower == "ipmt" { interest } else { principal };
                    }
                    balance -= principal;
                    if balance <= 0.0 {
                        break;
                    }
                }
                total
            }
            kind if [a, b, c].into_iter().any(|v| v <= 0.0) => {
                let label = match kind {
                    "apr" => "Apr",
                    "term" => "Term",
                    "cterm" => "CTerm",
                    _ => "Rate",
                };
                return Err(format!("{label} needs positive arguments"));
            }
            "term" => ((c * b / a) + 1.0).ln() / (1.0 + b).ln(),
            "cterm" => (b / c).ln() / (1.0 + a).ln(),
            "rate" => (a / b).powf(c.recip()) - 1.0,
            _ => {
                let (mut low, mut high) = (0.0f64, 1.0f64);
                for _ in 0..200 {
                    let rate = (low + high) * 0.5;
                    if rate == low || rate == high {
                        break;
                    }
                    if payment(a, rate, c) > b { high = rate } else { low = rate }
                }
                (low + high) * 6.0
            }
        };
        Ok(Some(Val::Num(result)))
    }

    fn unit_builtin(&mut self, lower: &str, args: &[Expr]) -> R<Option<Val>> {
        if !matches!(lower, "unittype" | "unitvalue") {
            return Ok(None);
        }
        fn unit(name: &str) -> (&'static str, f64) {
            const UNITS: [(&str, f64, &[&str]); 4] = [
                ("mm", 25.4, &["mm", "millimeter", "millimeters"]),
                ("cm", 2.54, &["cm", "centimeter", "centimeters"]),
                ("pt", 72.0, &["pt", "point", "points"]),
                ("pc", 6.0, &["pc", "pica"]),
            ];
            let name = name.trim();
            UNITS
                .into_iter()
                .find(|(_, _, aliases)| aliases.iter().any(|alias| name.eq_ignore_ascii_case(alias)))
                .map_or(("in", 1.0), |(kind, scale, _)| (kind, scale))
        }
        let input = self.arg_str(args, 0)?;
        let suffix = input.trim().trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
        let (kind, source) = unit(suffix);
        if lower == "unittype" {
            return Ok(Some(Val::Str(kind.into())));
        }
        let target = if args.len() > 1 { self.arg_str(args, 1)? } else { String::new() };
        let scale = if target.trim().is_empty() { source } else { unit(&target).1 };
        Ok(Some(Val::Num(parse_num(&input).unwrap_or(0.0) / source * scale)))
    }
}
