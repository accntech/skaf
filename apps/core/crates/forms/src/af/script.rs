use super::calc::{js_tokens, notation_js, notation_range, notation_tokens};
use super::format::{DATE_PRESETS, TIME_PRESETS};
use super::{CalcOp, Calculate, Format, Validate};

// ── parsing scripts ─────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Arg {
    Num(f64),
    Str(String),
    Bool(bool),
    List(Vec<Arg>),
}

impl Arg {
    fn num(&self) -> Option<f64> {
        let number = match self {
            Arg::Num(number) => return Some(*number),
            Arg::Bool(flag) => return Some(if *flag { 1.0 } else { 0.0 }),
            Arg::Str(text) => text.trim().parse::<f64>().ok()?,
            Arg::List(_) => return None,
        };
        number.is_finite().then_some(number)
    }

    pub(super) fn string(&self) -> Option<String> {
        match self {
            Arg::Str(s) => Some(s.clone()),
            Arg::Num(n) => Some(n.to_string()),
            _ => None,
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Arg::Bool(b) => *b,
            Arg::Num(n) => *n != 0.0,
            Arg::Str(s) => !s.is_empty(),
            Arg::List(l) => !l.is_empty(),
        }
    }
}

/// How deeply script arguments and field notation may nest; deeper input is rejected rather
/// than recursed into (a hostile file could otherwise overflow the stack).
pub(super) const MAX_NESTING: usize = 64;

pub(super) struct Parser<'a> {
    pub(super) s: &'a [u8],
    pub(super) i: usize,
    pub(super) depth: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        fn newline(bytes: &[u8]) -> bool {
            matches!(bytes, [b'\n' | b'\r', ..] | [0xE2, 0x80, 0xA8 | 0xA9, ..])
        }
        while let Some(remaining) = self.s.get(self.i..) {
            let width = match remaining {
                [byte, ..] if byte.is_ascii_whitespace() => 1,
                [0xE2, 0x80, 0xA8 | 0xA9, ..] => 3,
                [b'/', b'/', body @ ..] => {
                    let end = body.iter().enumerate().find(|&(index, _)| newline(&body[index..])).map_or(body.len(), |(index, _)| index);
                    2 + end
                }
                [b'/', b'*', body @ ..] => body.windows(2).position(|pair| pair == b"*/").map_or(remaining.len(), |end| 4 + end),
                _ => return,
            };
            self.i += width;
        }
    }

    fn ident(&mut self, word: &[u8]) -> bool {
        let Some(tail) = self.s.get(self.i..).and_then(|rest| rest.strip_prefix(word)) else { return false };
        let continues = match tail {
            [0xE2, 0x80, 0xA8 | 0xA9, ..] | [] => false,
            [next, ..] => next.is_ascii_alphanumeric() || matches!(*next, b'_' | b'$') || !next.is_ascii(),
        };
        if continues {
            return false;
        }
        self.i += word.len();
        true
    }

    pub(super) fn string(&mut self) -> Option<String> {
        let delimiter = self.byte()?;
        let mut decoded = Vec::new();
        loop {
            let remaining = self.s.get(self.i..)?;
            let stop = remaining.iter().position(|&byte| byte == delimiter || byte == b'\\')?;
            decoded.extend_from_slice(&remaining[..stop]);
            self.i += stop;
            if self.byte()? == delimiter {
                return Some(String::from_utf8_lossy(&decoded).into_owned());
            }
            self.escape(&mut decoded)?;
        }
    }

    fn byte(&mut self) -> Option<u8> {
        let byte = *self.s.get(self.i)?;
        self.i += 1;
        Some(byte)
    }

    fn hex(&mut self, count: usize) -> Option<u32> {
        let end = self.i.checked_add(count)?;
        let bytes = self.s.get(self.i..end)?;
        let value = bytes.iter().try_fold(0u32, |partial, &digit| Some(partial * 16 + char::from(digit).to_digit(16)?))?;
        self.i = end;
        Some(value)
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Option<()> {
        let marker = self.byte()?;
        let character = match marker {
            b'\n' => return Some(()),
            b'\r' => {
                if self.s.get(self.i) == Some(&b'\n') {
                    self.i += 1;
                }
                return Some(());
            }
            0xE2 if matches!(self.s.get(self.i..), Some([0x80, 0xA8 | 0xA9, ..])) => {
                self.i += 2;
                return Some(());
            }
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'v' => '\u{b}',
            b'0' => '\0',
            b'x' => char::from_u32(self.hex(2)?)?,
            b'u' => self.unicode_escape()?,
            other => {
                out.push(other);
                return Some(());
            }
        };
        out.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        Some(())
    }

    fn unicode_escape(&mut self) -> Option<char> {
        let replacement = '\u{fffd}';
        let code = if self.s.get(self.i) == Some(&b'{') {
            self.i += 1;
            let first = char::from(self.byte()?).to_digit(16)?;
            let mut value = first;
            loop {
                let next = self.byte()?;
                if next == b'}' {
                    break;
                }
                value = (value * 16 + char::from(next).to_digit(16)?).min(0x110000);
                if value == 0x110000 {
                    return None;
                }
            }
            value
        } else {
            let high = self.hex(4)?;
            let mut code = high;
            if (0xd800..=0xdbff).contains(&high) && self.s.get(self.i..).is_some_and(|rest| rest.starts_with(b"\\u")) {
                let rewind = self.i;
                self.i += 2;
                if let Some(low) = self.hex(4).filter(|low| (0xdc00..=0xdfff).contains(low)) {
                    code = 0x10000 + ((high - 0xd800) << 10) + low - 0xdc00;
                } else {
                    self.i = rewind;
                }
            }
            code
        };
        Some(char::from_u32(code).unwrap_or(replacement))
    }

    fn arg(&mut self) -> Option<Arg> {
        self.ws();
        let lead = *self.s.get(self.i)?;
        let closer = match lead {
            b'"' | b'\'' => return self.string().map(Arg::Str),
            b'[' => b']',
            b'n' if self.ident(b"new") => {
                self.ws();
                if !self.ident(b"Array") {
                    return None;
                }
                self.ws();
                if self.s.get(self.i) != Some(&b'(') {
                    return None;
                }
                b')'
            }
            b't' if self.ident(b"true") => return Some(Arg::Bool(true)),
            b'f' if self.ident(b"false") => return Some(Arg::Bool(false)),
            b'+' | b'-' | b'.' | b'0'..=b'9' | b'e' | b'E' => return self.numeric_arg(),
            _ => return None,
        };
        self.i += 1;
        self.nested(closer).map(Arg::List)
    }

    fn numeric_arg(&mut self) -> Option<Arg> {
        let remaining = self.s.get(self.i..)?;
        let is_numeric = |byte: &u8| byte.is_ascii_digit() || matches!(*byte, b'.' | b'-' | b'+' | b'e' | b'E');
        let end = remaining.iter().position(|byte| !is_numeric(byte)).unwrap_or(remaining.len());
        self.i += end;
        let number = std::str::from_utf8(&remaining[..end]).ok()?.parse::<f64>().ok()?;
        number.is_finite().then_some(Arg::Num(number))
    }

    /// A list inside another, at most [`MAX_NESTING`] deep.
    fn nested(&mut self, close: u8) -> Option<Vec<Arg>> {
        if self.depth >= MAX_NESTING {
            return None;
        }
        self.depth += 1;
        let out = self.list(close);
        self.depth -= 1;
        out
    }

    fn list(&mut self, end: u8) -> Option<Vec<Arg>> {
        let mut arguments = Vec::new();
        loop {
            self.ws();
            if self.s.get(self.i) == Some(&end) {
                self.i += 1;
                return Some(arguments);
            }
            arguments.push(self.arg()?);
            self.ws();
            let boundary = self.byte()?;
            if boundary == end {
                return Some(arguments);
            }
            if boundary != b',' {
                return None;
            }
        }
    }
}

/// The first genuine call to one of `names` in `js` and its arguments.
/// An unsupported first call returns `None`, preserving the custom-script fallback; later calls
/// must not substitute a different native rule. Comments, strings and unrelated identifiers are skipped.
fn first_call<'a>(js: &str, names: &[&'a str]) -> Option<(&'a str, Vec<Arg>)> {
    call_in_tokens(js, &js_tokens(js).0, names)
}

fn call_in_tokens<'a>(js: &str, tokens: &[super::calc::Token], names: &[&'a str]) -> Option<(&'a str, Vec<Arg>)> {
    use super::calc::Js;
    let mut previous_dot = false;
    for (index, (span, kind)) in tokens.iter().enumerate() {
        let member = std::mem::replace(&mut previous_dot, *kind == Js::Punct('.'));
        if member || *kind != Js::Ident {
            continue;
        }
        let Some(tail) = js.get(span.start..) else { continue };
        for &name in names.iter().filter(|name| tail.starts_with(**name)) {
            let position = span.start + name.len();
            let after = &tokens[index..];
            let consumed = if position == span.end {
                1
            } else if position < span.end {
                continue;
            } else {
                after.partition_point(|(token, _)| token.end <= position)
            };
            if after.get(consumed - 1).is_none_or(|(end, _)| end.end != position) {
                continue;
            }
            if let Some((open, Js::Punct('('))) = after.get(consumed) {
                let mut arguments = Parser { s: js.as_bytes(), i: open.end, depth: 0 };
                return arguments.list(b')').map(|values| (name, values));
            }
        }
    }
    None
}

pub(super) fn call(js: &str, name: &str) -> Option<Vec<Arg>> {
    first_call(js, &[name]).map(|(_, args)| args)
}

pub fn parse_format(js: &str) -> Option<Format> {
    const NAMES: [&str; 8] = [
        "AFNumber_Format",
        "AFPercent_Format",
        "AFDate_FormatEx",
        "AFDate_Format",
        "AFTime_FormatEx",
        "AFTime_Format",
        "AFSpecial_Format",
        "AFSpecial_KeystrokeEx",
    ];
    let (name, args) = first_call(js, &NAMES)?;
    let digit = |index| args.get(index).and_then(Arg::num).unwrap_or_default().clamp(0.0, 255.0) as u8;
    let decoded = match name {
        "AFNumber_Format" => Format::Number {
            decimals: digit(0),
            sep: digit(1),
            neg: digit(2),
            currency: args.get(4).and_then(Arg::string).unwrap_or_default(),
            prepend: args.get(5).is_none_or(Arg::truthy),
        },
        "AFPercent_Format" => Format::Percent { decimals: digit(0), sep: digit(1) },
        "AFSpecial_Format" => Format::Special(digit(0).min(3)),
        "AFSpecial_KeystrokeEx" => Format::Mask(args.first()?.string()?),
        other => {
            let date = other.starts_with("AFDate");
            let code = if other.ends_with("Ex") {
                args.first()?.string()?
            } else {
                let presets = if date { &DATE_PRESETS[..] } else { &TIME_PRESETS[..] };
                presets.get(usize::from(digit(0)))?.to_string()
            };
            if date { Format::Date(code) } else { Format::Time(code) }
        }
    };
    Some(decoded)
}

pub fn parse_validate(js: &str) -> Option<Validate> {
    let args = call(js, "AFRange_Validate")?;
    let mut bounds = [None, None];
    for (slot, index) in bounds.iter_mut().zip([0, 2]) {
        if args.get(index).is_some_and(Arg::truthy) {
            *slot = Some(args.get(index + 1)?.num()?);
        }
    }
    let [min, max] = bounds;
    Some(Validate::Range { min, max })
}

pub fn parse_calculate(js: &str) -> Option<Calculate> {
    let (tokens, comments) = js_tokens(js);
    if let Some(range) = notation_range(js, &comments) {
        return Some(Calculate::Notation(notation_text(js.get(range)?).to_owned()));
    }
    let (_, args) = call_in_tokens(js, &tokens, &["AFSimple_Calculate"])?;
    let [Arg::Str(operation), fields] = <[Arg; 2]>::try_from(args).ok()? else { return None };
    let op = CalcOp::from_code(&operation)?;
    let fields = match fields {
        Arg::List(items) => items.into_iter().map(|item| if let Arg::Str(text) = item { Some(text) } else { None }).collect::<Option<_>>()?,
        Arg::Str(names) => names.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect(),
        _ => return None,
    };
    Some(Calculate::Simple { op, fields })
}

// ── writing scripts (what Acrobat's tabs generate) ─────────────────────────────────────────

pub(super) fn js_str(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(text.len() + 2);
    encoded.push('"');
    for ch in text.chars() {
        match ch {
            '"' => encoded.push_str("\\\""),
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            '\t' => encoded.push_str("\\t"),
            ascii if ascii.is_ascii() && !ascii.is_control() => encoded.push(ascii),
            ch => {
                for &mut unit in ch.encode_utf16(&mut [0; 2]) {
                    encoded.push_str("\\u");
                    for shift in [12, 8, 4, 0] {
                        encoded.push(char::from(HEX[usize::from((unit >> shift) & 15)]));
                    }
                }
            }
        }
    }
    encoded.push('"');
    encoded
}

/// The (format, keystroke) scripts for a format.
pub fn format_js(f: &Format) -> Option<(String, String)> {
    let (family, suffix, args) = match f {
        Format::None => return None,
        Format::Mask(mask) => return Some((String::new(), format!("AFSpecial_KeystrokeEx({});", js_str(mask)))),
        Format::Number { decimals, sep, neg, currency, prepend } => {
            ("AFNumber", "", format!("{decimals}, {sep}, {neg}, 0, {}, {prepend}", js_str(currency)))
        }
        Format::Percent { decimals, sep } => ("AFPercent", "", format!("{decimals}, {sep}")),
        Format::Date(picture) => ("AFDate", "Ex", js_str(picture)),
        Format::Time(picture) => ("AFTime", "Ex", js_str(picture)),
        Format::Special(kind) => ("AFSpecial", "", kind.to_string()),
    };
    Some((format!("{family}_Format{suffix}({args});"), format!("{family}_Keystroke{suffix}({args});")))
}

pub fn validate_js(rule: &Validate) -> Option<String> {
    let Validate::Range { min, max } = *rule else { return None };
    let bounds = [min, max].map(|bound| format!("{}, {}", bound.is_some(), bound.unwrap_or(0.0)));
    let [lower, upper] = bounds;
    Some(format!("AFRange_Validate({lower}, {upper});"))
}

/// Why [`notation_storable`] refuses a notation, in the words the Calculate tab and the tools say it.
pub const NOTATION_NOT_STORABLE: &str = "the notation can't be stored as written: it is empty, or holds EVCALC or */, or ends in a lone \\";

/// Whether simplified field notation `expr` can be stored: the script keeps it in a comment,
/// between `BVCALC` and `EVCALC`, and it has to read back from there as the same names and
/// operators. One holding `EVCALC` or `*/` ends early, and one ending in a lone `\` escapes the
/// space after it. An empty one is refused too: it would be stored as `event.value = ;`.
pub fn notation_storable(expr: &str) -> bool {
    let expected = notation_tokens(expr);
    if expected.is_empty() {
        return false;
    }
    let Some(generated) = calculate_js(&Calculate::Notation(expr.to_owned())) else { return false };
    let Some(Calculate::Notation(read)) = parse_calculate(&generated) else { return false };
    let actual = notation_tokens(&read);
    actual.len() == expected.len()
        && actual.iter().zip(&expected).all(|((observed, _), (wanted, _))| read.get(observed.clone()) == expr.get(wanted.clone()))
}

/// `src` from its first notation token to its last: the spaces around it left out, but not an
/// escaped space that ends the last name (`Total\ `), as `str::trim` would.
fn notation_text(src: &str) -> &str {
    let mut token = super::calc::notation_entries(src);
    let Some((first, _)) = token.next() else { return "" };
    let end = token.last().map_or(first.end, |(last, _)| last.end);
    &src[first.start..end]
}

/// The `/AA /C` JavaScript that stores `c`; `None` when it stores none (no calculation, or a
/// blank custom script).
pub fn calculate_js(calculation: &Calculate) -> Option<String> {
    match calculation {
        Calculate::None => None,
        Calculate::Custom(script) if script.trim().is_empty() => None,
        Calculate::Custom(script) => Some(script.clone()),
        Calculate::Simple { op, fields } => {
            let mut script = format!("AFSimple_Calculate({}, new Array(", js_str(op.code()));
            for (index, field) in fields.iter().enumerate() {
                if index != 0 {
                    script.push_str(", ");
                }
                script.push_str(&js_str(field));
            }
            script.push_str("));");
            Some(script)
        }
        Calculate::Notation(expr) => Some(format!("/** BVCALC {expr} EVCALC **/ event.value = {};", notation_js(expr))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_first_validation_call_does_not_select_a_later_rule() {
        let js = "if (event.value < 50) AFRange_Validate(true, 10 + 5, false, 0); else AFRange_Validate(false, 0, true, 100);";
        assert_eq!(parse_validate(js), None);
        assert_eq!(
            parse_validate("AFRange_Validate(true, 15, false, 0); AFRange_Validate(false, 0, true, 100);"),
            Some(Validate::Range { min: Some(15.0), max: None })
        );
    }

    #[test]
    fn validation_call_still_skips_non_calls_before_literal_arguments() {
        let js = r#"// AFRange_Validate(true, 10 + 5, false, 0)
            "AFRange_Validate(true, 10 + 5, false, 0)";
            my_AFRange_Validate(true, 10 + 5, false, 0);
            other.AFRange_Validate(true, 10 + 5, false, 0);
            AFRange_Validate(false, 0, true, 100);"#;
        assert_eq!(parse_validate(js), Some(Validate::Range { min: None, max: Some(100.0) }));
    }

    #[test]
    fn unpaired_high_surrogate_at_end_of_string_does_not_abort_parsing() {
        let js = "AFDate_FormatEx(\"\\uD800\")";
        assert_eq!(parse_format(js), Some(Format::Date("\u{FFFD}".to_owned())));
    }

    #[test]
    fn call_skips_commented_or_prefixed_identifiers_and_rejects_infinite_numbers() {
        let js = "// AFPercent_Format(0, 0);\nmy_AFPercent_Format(0, 0); $AFPercent_Format(0, 0); AFPercent_Format (2, 1);";
        assert_eq!(parse_format(js), Some(Format::Percent { decimals: 2, sep: 1 }));

        assert_eq!(parse_validate("AFRange_Validate(true, 1e500, false, 0);"), None);
    }
    #[test]
    fn review_enabled_nonfinite_bound_is_unsupported() {
        for script in [r#"AFRange_Validate(true, "1e500", false, 0)"#, r#"AFRange_Validate(false, 0, true, "-1e500")"#] {
            assert_eq!(parse_validate(script), None);
        }
        assert_eq!(parse_validate(r#"AFRange_Validate(false, "1e500", false, "NaN")"#), Some(Validate::Range { min: None, max: None }));
    }

    #[test]
    fn review_format_after_postfix_division() {
        for op in ["++", "--"] {
            let js = format!("var y = x{op} / 2; AFPercent_Format(2, 1); var z = 1 / 2;");
            assert_eq!(parse_format(&js), Some(Format::Percent { decimals: 2, sep: 1 }));
            let commented = format!("var y = x/* comment */{op} / 2; AFPercent_Format(2, 1); var z = 1 / 2;");
            assert_eq!(parse_format(&commented), Some(Format::Percent { decimals: 2, sep: 1 }));
        }
        assert_eq!(parse_format("var of = 8; of / 2; AFPercent_Format(2, 1); var z = 1 / 2;"), Some(Format::Percent { decimals: 2, sep: 1 }));
        assert_eq!(
            parse_format("for (var x of /AFPercent_Format(0, 0)/g) {} AFPercent_Format(2, 1);"),
            Some(Format::Percent { decimals: 2, sep: 1 })
        );
        // A newline makes ++ a prefix operator; the following regex must remain opaque.
        for js in ["x\n++/AFPercent_Format(2, 1)/.lastIndex;", "x/*\n*/++/AFPercent_Format(2, 1)/.lastIndex;"] {
            assert_eq!(parse_format(js), None);
        }
    }

    #[test]
    fn review_format_after_brace_unicode() {
        assert_eq!(parse_format(r#"var s = "\u{1F600}"; AFPercent_Format(2, 1);"#), Some(Format::Percent { decimals: 2, sep: 1 }));
        assert_eq!(parse_format(r#"AFDate_FormatEx("\u{1F600}")"#), Some(Format::Date("😀".to_owned())));
        assert_eq!(parse_format(r#"AFDate_FormatEx("\u{00000041}\u0042\uD83D\uDE00")"#), Some(Format::Date("AB😀".to_owned())));
        for escape in ["\\u{}", "\\u{110000}", "\\u{xyz}", "\\u{41"] {
            assert_eq!(parse_format(&format!("AFDate_FormatEx(\"{escape}\")")), None);
        }
    }

    #[test]
    fn review_notation_separates_adjacent_operators() {
        let field = |name| format!("AFMakeNumber(this.getField(\"{name}\").value)");
        for (expr, operators) in [("a++b", "+ +"), ("a--b", "- -"), ("a+++b", "+ + +")] {
            let js = calculate_js(&Calculate::Notation(expr.to_owned())).unwrap();
            let executable = js.split("event.value = ").nth(1).unwrap();
            assert_eq!(executable, format!("{}{operators}{};", field("a"), field("b")));
            assert_eq!(super::super::calc::calculate(&Calculate::Notation(expr.to_owned()), &|_| vec!["2".to_owned()]), Some("4".to_owned()));
        }
    }

    #[test]
    fn format_and_calculate_respect_first_call_order_line_continuations_and_comments() {
        let js = "if (event.value < 0) AFNumber_Format(customDecimals, 0, 0, 0, \"\", true); else AFPercent_Format(2, 1);";
        assert_eq!(parse_format(js), None);
        assert_eq!(
            parse_format("AFPercent_Format(2, /* sep */ 1); AFNumber_Format(0, 0, 0, 0, \"\", true);"),
            Some(Format::Percent { decimals: 2, sep: 1 })
        );
        assert_eq!(parse_format("AFDate_FormatEx(\"dd-\\\nmmm-\\\r\nyyyy\");"), Some(Format::Date("dd-mmm-yyyy".to_owned())));
        assert_eq!(
            parse_calculate("AFSimple_Calculate(\"SUM\", new\t/* gap */ Array(\"a\", \"b\"));"),
            Some(Calculate::Simple { op: CalcOp::Sum, fields: vec!["a".to_owned(), "b".to_owned()] })
        );
        assert_eq!(parse_calculate("AFSimple_Calculate(\"SUM\", [\"a\", 123]);"), None);
        assert_eq!(parse_calculate("AFSimple_Calculate(\"SUM\", \"a, b\", extra);"), None);
    }
}
