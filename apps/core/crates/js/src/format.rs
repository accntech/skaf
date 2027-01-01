use super::host::{arg, error, s, text};
use super::run::{MAX_PRINTF_OUTPUT_BYTES, MAX_PRINTF_WIDTH_PRECISION};
use super::{Context, JsDate, JsResult, JsString, JsValue, formcalc};

/// `util.printf(cFormat, …)`: `%[,n][+ 0#][width][.prec](d|f|s|x)`, where `,0` groups
/// thousands with commas (the default), `,1` doesn't, `,2` uses `.` and `,`, `,3` uses `.`
/// without grouping.
pub(crate) fn printf(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let format = text(&arg(args, 0), ctx)?;
    let mut remaining = format.as_str();
    let mut arguments = args.iter().skip(1);
    let mut output = String::new();

    while let Some((literal, spec)) = remaining.split_once('%') {
        append_literal(&mut output, literal)?;
        if let Some(tail) = spec.strip_prefix('%') {
            append_literal(&mut output, "%")?;
            remaining = tail;
            continue;
        }
        let mut cursor = spec.chars();
        let style = if cursor.as_str().starts_with(',') {
            cursor.next();
            cursor.next().and_then(|flag| flag.to_digit(10)).unwrap_or_default()
        } else {
            1
        };
        let flags = cursor.as_str();
        let end = flags.find(|ch| !matches!(ch, '+' | ' ' | '0' | '#')).unwrap_or(flags.len());
        let (flags, mut tail) = flags.split_at(end);
        let width = printf_count(&mut tail)?;
        let precision = if let Some(digits) = tail.strip_prefix('.') {
            tail = digits;
            Some(printf_count(&mut tail)?)
        } else {
            None
        };
        let mut conversion = tail.chars();
        let kind = conversion.next().unwrap_or('s');
        remaining = conversion.as_str();
        let value = arguments.next().cloned().unwrap_or_else(JsValue::undefined);
        let mut sign = "";
        let body = match kind {
            'f' | 'd' => {
                let number = value.to_number(ctx)?;
                let (magnitude, places) = if kind == 'd' { (number.trunc(), 0) } else { (number, precision.unwrap_or(6)) };
                sign = if magnitude < 0.0 {
                    "-"
                } else if flags.contains('+') {
                    "+"
                } else if flags.contains(' ') {
                    " "
                } else {
                    ""
                };
                decimal_text(format!("{:.*}", places, magnitude.abs()), style)
            }
            'x' => format!("{:X}", value.to_number(ctx)? as i64),
            _ => {
                let mut string = text(&value, ctx)?;
                if let Some((end, _)) = precision.and_then(|places| string.char_indices().nth(places)) {
                    string.truncate(end);
                }
                string
            }
        };
        let padding = width.saturating_sub(sign.len() + body.chars().count());
        check_printf_size(output.len().saturating_add(body.len()).saturating_add(sign.len()).saturating_add(padding))?;
        if flags.contains('0') && matches!(kind, 'd' | 'f') {
            output.push_str(sign);
            output.extend(std::iter::repeat_n('0', padding));
        } else {
            output.extend(std::iter::repeat_n(' ', padding));
            output.push_str(sign);
        }
        output.push_str(&body);
    }
    append_literal(&mut output, remaining)?;
    Ok(s(&output))
}

fn check_printf_size(bytes: usize) -> JsResult<()> {
    if bytes <= MAX_PRINTF_OUTPUT_BYTES { Ok(()) } else { Err(error(format!("util.printf output exceeds {MAX_PRINTF_OUTPUT_BYTES} bytes"))) }
}

fn append_literal(output: &mut String, literal: &str) -> JsResult<()> {
    check_printf_size(output.len().saturating_add(literal.len()))?;
    output.push_str(literal);
    Ok(())
}

fn printf_count(input: &mut &str) -> JsResult<usize> {
    let mut number = 0;
    while let Some(&digit @ b'0'..=b'9') = input.as_bytes().first() {
        number = number * 10 + usize::from(digit - b'0');
        if number > MAX_PRINTF_WIDTH_PRECISION {
            return Err(error(format!("util.printf width or precision exceeds {MAX_PRINTF_WIDTH_PRECISION}")));
        }
        *input = &input[1..];
    }
    Ok(number)
}

fn decimal_text(mut text: String, style: u32) -> String {
    if !matches!(style, 0 | 2) {
        if style == 3
            && let Some(point) = text.find('.')
        {
            text.replace_range(point..=point, ",");
        }
        return text;
    }
    // Rust's fixed-precision numeric formatter produces only ASCII.
    let (integer, fraction) = text.split_once('.').map_or((text.as_str(), None), |(i, f)| (i, Some(f)));
    let mut normalized = String::with_capacity(text.len() + integer.len() / 3);
    let mut rest = integer;
    let leading = rest.len() % 3;
    normalized.push_str(&rest[..leading]);
    rest = &rest[leading..];
    while !rest.is_empty() {
        if !normalized.is_empty() {
            normalized.push(if style == 2 { '.' } else { ',' });
        }
        let (group, tail) = rest.split_at(3);
        normalized.push_str(group);
        rest = tail;
    }
    if let Some(digits) = fraction {
        normalized.push(if style == 2 { ',' } else { '.' });
        normalized.push_str(digits);
    }
    normalized
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// Month and weekday names (weekdays from Sunday): full, then short.
type Names = ([&'static str; 12], [&'static str; 12], [&'static str; 7], [&'static str; 7]);

const ENGLISH: Names = (
    MONTHS,
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    DAYS,
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
);

static NAMES: std::sync::RwLock<Names> = std::sync::RwLock::new(ENGLISH);

/// Sets the month and weekday names `util.printd` writes for `mmmm`, `mmm`, `dddd` and `ddd`
/// (weekdays from Sunday), as a localized Acrobat writes its own language's (#5303).
/// `util.scand` reads them as well as English.
pub fn set_date_names(months: [&'static str; 12], months_short: [&'static str; 12], days: [&'static str; 7], days_short: [&'static str; 7]) {
    *NAMES.write().unwrap_or_else(std::sync::PoisonError::into_inner) = (months, months_short, days, days_short);
}

/// `text` with the month and weekday names of `lists` (in the order months, short months,
/// weekdays, short weekdays) written as their English names, so a parser that reads English
/// reads them. The longest name wins at each place, case ignored, and only a whole name: one
/// that doesn't continue a word, nor end in a digit that a number continues. A name may hold
/// digits ("10月"), spaces ("tháng 10"), dots ("ม.ค.") or combining vowel signs, which a
/// word-by-word reader would split (#5303). Where a weekday and a month share a name (Italian
/// "mar"), the order of the format's name fields (`mmm`, `ddd`) decides. English names are
/// found too, so that one typed ("Tue" before "Mar") fills its field of the format as a
/// localized one does.
fn english_names(text: &str, fmt: &str, lists: [&[&str]; 4]) -> String {
    const EN: [&[&str]; 4] = [&MONTHS, &MONTHS, &DAYS, &DAYS];
    // No date is this long: hostile text is left as it is rather than scanned name by name.
    if text.len() > MAX_DATE_TEXT_BYTES {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let typed_english: [&[&str]; 4] = [&ENGLISH.0, &ENGLISH.1, &ENGLISH.2, &ENGLISH.3];
    // Each name as folded chars, whether it is a month, and its English name.
    let mut names: Vec<(Vec<Fold>, bool, &str)> = Vec::new();
    for (k, (list, en)) in lists.into_iter().zip(EN).chain(typed_english.into_iter().zip(EN)).enumerate() {
        for (name, english) in list.iter().zip(en.iter()) {
            // A short name ending in a dot ("mar.") is also read typed without it, as the same
            // kind of name, so that where it equals another ("Mar", March) the format decides.
            let bare = name.trim_end_matches('.');
            for name in std::iter::once(*name).chain((bare.len() < name.len()).then_some(bare)) {
                let n: Vec<_> = name.chars().take(MAX_NAME_CHARS + 1).map(fold).collect();
                if !n.is_empty() && n.len() <= MAX_NAME_CHARS {
                    names.push((n, k % 4 < 2, english));
                }
            }
        }
    }
    // Fold each input scalar once. Group candidates by first scalar to avoid
    // comparing every locale name at each character.
    let normalized: Vec<_> = chars.iter().copied().map(fold).collect();
    let mut candidates = std::collections::HashMap::<Fold, Vec<_>>::new();
    for (needle, month, english) in names {
        candidates.entry(needle[0].clone()).or_default().push((needle, month, english));
    }
    let mut fields = fmt.chars().peekable();
    let mut expected = Vec::new();
    while let Some(c) = fields.next() {
        let mut count = 1;
        while fields.next_if_eq(&c).is_some() {
            count += 1;
        }
        if count >= 3 && matches!(c, 'd' | 'm') {
            expected.push(c == 'm');
        }
    }
    let mut expected = expected.into_iter().peekable();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let mut chosen = None;
        let mut priority = (0, false);
        if let Some(options) = candidates.get(&normalized[i]) {
            for (word, month, english) in options {
                let end = i + word.len();
                let score = (word.len(), expected.peek() == Some(month));
                if score <= priority || normalized.get(i..end) != Some(word.as_slice()) {
                    continue;
                }
                let first = word.first().and_then(Fold::first);
                if i > 0 && chars[i - 1].is_alphabetic() && first.is_some_and(char::is_alphabetic) {
                    continue;
                }
                if let (Some(last), Some(next)) = (word.last().and_then(Fold::first), chars.get(end))
                    && (last.is_ascii_digit() && next.is_ascii_digit() || last.is_alphabetic() && next.is_alphabetic())
                {
                    continue;
                }
                priority = score;
                chosen = Some((end, *english));
            }
        }
        if let Some((end, name)) = chosen {
            if priority.1 {
                expected.next();
            }
            if out.ends_with(char::is_alphanumeric) {
                out.push(' ');
            }
            out.push_str(name);
            if chars.get(end).is_some_and(|c| c.is_alphanumeric()) {
                out.push(' ');
            }
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// `c` as names are compared: lower case, with the capital I and the Turkish dotted and dotless
/// i all "i", and a combining dot above (U+0307) dropped, so that "EKİM", "SALI" and "MAYIS" are
/// Turkish "Ekim", "Salı" and "Mayıs", which lower-casing alone makes "ekim" with a dotted i,
/// "sali" and "mayis" (#5303). The Greek final sigma is a sigma, since a capital Σ, which
/// lower-cases to σ on its own, ends "ΙΑΝΟΥΆΡΙΟΣ" for "Ιανουάριος". One piece for each char, so
/// positions in the text stay aligned.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Fold {
    Empty,
    One(char),
    Many(String),
}

impl Fold {
    fn first(&self) -> Option<char> {
        match self {
            Self::Empty => None,
            Self::One(c) => Some(*c),
            Self::Many(s) => s.chars().next(),
        }
    }
}

fn fold(c: char) -> Fold {
    let scalar = match c {
        'ı' | 'İ' => 'i',
        'ς' => 'σ',
        other => other,
    };
    let mut chars = scalar.to_lowercase().filter(|&v| v != '\u{307}');
    match (chars.next(), chars.next()) {
        (None, _) => Fold::Empty,
        (Some(one), None) => Fold::One(one),
        (Some(a), Some(b)) => Fold::Many([a, b].into_iter().chain(chars).collect()),
    }
}

fn folded(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for scalar in s.chars() {
        match fold(scalar) {
            Fold::Empty => {}
            Fold::One(v) => out.push(v),
            Fold::Many(chars) => out.push_str(&chars),
        }
    }
    out
}

/// Typed dates longer than this are not searched for names.
const MAX_DATE_TEXT_BYTES: usize = 1024;

/// Names longer than this are not looked for (settings are trusted, but a cap keeps the scan cheap).
const MAX_NAME_CHARS: usize = 32;

fn names() -> Names {
    *NAMES.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

std::thread_local! {
    /// Whether `util.printd` on this thread writes English names, whatever the date language.
    static PRINTD_ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `run` with `util.printd` writing English month and weekday names when `english` (scripts
/// it starts carry this to their own thread): for an appearance whose fonts can't draw the date
/// language's names, which would come out as `?` (#5303). `util.scand` still reads both.
pub fn with_english_printd<R>(english: bool, run: impl FnOnce() -> R) -> R {
    PRINTD_ENGLISH.with(|setting| {
        struct Reset<'a>(&'a std::cell::Cell<bool>, bool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let _scope = Reset(setting, setting.replace(english));
        run()
    })
}

/// Whether [`with_english_printd`] is on for this thread.
pub(crate) fn printd_english() -> bool {
    PRINTD_ENGLISH.with(std::cell::Cell::get)
}

/// The names `util.printd` writes.
fn printd_names() -> Names {
    if printd_english() { ENGLISH } else { names() }
}

/// User-defined date objects can have getters with side effects. Read each
/// component once, in calendar order, and reject non-finite values before formatting.
fn date_components(receiver: &JsValue, ctx: &mut Context) -> JsResult<[i64; 7]> {
    const GETTERS: [&str; 7] = ["getFullYear", "getMonth", "getDate", "getDay", "getHours", "getMinutes", "getSeconds"];
    let invalid = || error("util.printd needs a Date");
    let object = receiver.as_object().ok_or_else(invalid)?;
    let mut numbers = [0; 7];
    for (slot, method) in numbers.iter_mut().zip(GETTERS) {
        let getter = object.get(JsString::from(method), ctx)?;
        let number = getter.as_callable().ok_or_else(invalid)?.call(receiver, &[], ctx)?.to_number(ctx)?;
        if !number.is_finite() {
            return Err(error("invalid date"));
        }
        *slot = number as i64;
    }
    Ok(numbers)
}

/// `util.printd(cFormat, oDate)`: yyyy yy mmmm mmm mm m dddd ddd dd d HH H hh h MM M ss s tt,
/// and the numeric formats 0 (D:yyyymmddHHMMss), 1 (yyyy.mm.dd HH:MM:ss) and 2 (m/d/yy h:MM:ss tt).
pub(crate) fn printd(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    use std::borrow::Cow;
    let spec = arg(args, 0);
    let fmt = match spec.as_number() {
        Some(code) => Cow::Borrowed(match code as i32 {
            0 => "D:yyyymmddHHMMss",
            1 => "yyyy.mm.dd HH:MM:ss",
            _ => "m/d/yy h:MM:ss tt",
        }),
        None => Cow::Owned(text(&spec, ctx)?),
    };
    let [y, mo, day, wd, h, mi, sec] = date_components(&arg(args, 1), ctx)?;
    let mut out = String::with_capacity(fmt.len().min(4096));
    let (months, months_short, days, days_short) = printd_names();
    use std::fmt::Write;
    let mut picture = fmt.chars().peekable();
    while let Some(c) = picture.next() {
        let mut count = 1;
        if "ymdHhMst".contains(c) {
            while picture.next_if_eq(&c).is_some() {
                count += 1;
            }
        }
        #[cfg(test)]
        PRINTD_SCANNED.fetch_add(count as u64, std::sync::atomic::Ordering::Relaxed);
        match (c, count) {
            ('y', 4..) => {
                let _ = write!(out, "{y:04}");
            }
            ('y', _) => {
                let _ = write!(out, "{:02}", y % 100);
            }
            ('m', 3..) => out.push_str((if count == 3 { months_short } else { months })[mo.rem_euclid(12) as usize]),
            ('d', 3..) => out.push_str((if count == 3 { days_short } else { days })[wd.rem_euclid(7) as usize]),
            ('t', _) => {
                let meridian = if h < 12 { "am" } else { "pm" };
                out.push_str(&meridian[..count.min(2)]);
            }
            ('m' | 'd' | 'H' | 'h' | 'M' | 's', _) => {
                let value = match c {
                    'm' => mo.saturating_add(1),
                    'd' => day,
                    'H' => h,
                    'h' => {
                        if h % 12 == 0 {
                            12
                        } else {
                            h % 12
                        }
                    }
                    'M' => mi,
                    _ => sec,
                };
                let width = count.min(2);
                let _ = write!(out, "{value:0width$}");
            }
            ('\\', _) => out.push(picture.next().unwrap_or('\\')),
            _ => out.push(c),
        }
    }
    Ok(s(&out))
}

/// A field of a `util.scand` format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DateUnit {
    /// `yyyy`: four digits.
    Year,
    /// `yy`: two digits, read as 1950–2049.
    ShortYear,
    Month,
    /// `mmm`, `mmmm`: a month's name or its three-letter abbreviation.
    MonthName,
    Day,
    /// `ddd`, `dddd`: a weekday's name, read and not checked.
    Weekday,
    Hour,
    /// `h`, `hh`: 0–12, with `tt` for the afternoon.
    Hour12,
    Minute,
    Second,
    /// `t`, `tt`: am or pm.
    AmPm,
}

impl DateUnit {
    /// A year, month or day: a format needs one of these for `util.scand` to read anything.
    fn is_date(self) -> bool {
        matches!(self, Self::Year | Self::ShortYear | Self::Month | Self::MonthName | Self::Day)
    }

    /// Read from a run of digits, not from letters.
    fn is_numeric(self) -> bool {
        !matches!(self, Self::MonthName | Self::Weekday | Self::AmPm)
    }
}

/// A piece of a `util.scand` format.
#[derive(Debug, PartialEq, Eq)]
enum ScanPart {
    /// A field, the digits it takes when typed together with the next one (`width`), and whether
    /// the next one follows it with nothing between them in the format (`joined`).
    Field { unit: DateUnit, width: usize, joined: bool },
    /// Letters the format writes as they are, which the text must have there.
    Word(String),
}

/// The fields and literal words of a `util.scand` format, in order. A numeric field is marked
/// `joined` when another numeric field follows it directly; anything but letters and digits
/// outside a field is left out.
fn scan_parts(fmt: &str) -> Vec<ScanPart> {
    let mut parts = Vec::new();
    let mut mask = fmt.chars().peekable();
    let mut literal = String::new();
    let mut adjacent = false;
    while let Some(ch) = mask.next() {
        let unit = match ch {
            'y' => DateUnit::Year,
            'm' => DateUnit::Month,
            'd' => DateUnit::Day,
            'H' => DateUnit::Hour,
            'h' => DateUnit::Hour12,
            'M' => DateUnit::Minute,
            's' => DateUnit::Second,
            't' => DateUnit::AmPm,
            _ => {
                adjacent = false;
                let ch = if ch == '\\' { mask.next() } else { Some(ch) };
                if let Some(c) = ch.filter(|c| c.is_alphanumeric()) {
                    literal.push(c);
                } else if !literal.is_empty() {
                    parts.push(ScanPart::Word(std::mem::take(&mut literal)));
                }
                continue;
            }
        };
        if !literal.is_empty() {
            parts.push(ScanPart::Word(std::mem::take(&mut literal)));
        }
        let mut n = 1;
        while mask.next_if_eq(&ch).is_some() {
            n += 1;
        }
        let (unit, width) = match (unit, n) {
            (DateUnit::Year, 1..=3) => (DateUnit::ShortYear, 2),
            (DateUnit::Year, _) => (DateUnit::Year, 4),
            (DateUnit::Month, 3..) => (DateUnit::MonthName, 0),
            (DateUnit::Day, 3..) => (DateUnit::Weekday, 0),
            (DateUnit::AmPm, _) => (unit, 0),
            _ => (unit, n.min(2)),
        };
        if adjacent
            && unit.is_numeric()
            && let Some(ScanPart::Field { joined, .. }) = parts.last_mut()
        {
            *joined = true;
        }
        adjacent = unit.is_numeric();
        parts.push(ScanPart::Field { unit, width, joined: false });
    }
    if !literal.is_empty() {
        parts.push(ScanPart::Word(literal));
    }
    parts
}

/// A run of digits or of letters in the text `util.scand` reads.
enum ScanToken<'a> {
    Digits(&'a str),
    Letters(&'a str),
}

/// The text's runs of digits and of letters, in order; anything else only separates them, and
/// may not begin or end the text. `None` when it does.
fn scan_tokens(text: &str) -> Option<Vec<ScanToken<'_>>> {
    let recognized = |c: char| c.is_ascii_digit() || c.is_alphabetic();
    if !recognized(text.chars().next()?) || !recognized(text.chars().next_back()?) {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c| !recognized(c));
        let digits = rest.starts_with(|c: char| c.is_ascii_digit());
        let end =
            if digits { rest.bytes().take_while(u8::is_ascii_digit).count() } else { rest.find(|c: char| !c.is_alphabetic()).unwrap_or(rest.len()) };
        let (run, tail) = rest.split_at(end);
        out.push(if digits { ScanToken::Digits(run) } else { ScanToken::Letters(run) });
        rest = tail;
    }
    Some(out)
}

/// What `util.scand` reads.
#[derive(Debug, PartialEq, Eq)]
enum Scanned {
    /// The text is empty: today, at noon.
    Today,
    /// A date and time: year, month (1–12), day, hours, minutes, seconds.
    At(i32, u32, u32, u32, u32, u32),
}

/// The fields `util.scand` has read so far.
#[derive(Default)]
struct ScanValues {
    y: Option<i32>,
    mo: Option<u32>,
    d: Option<u32>,
    h: Option<u32>,
    mi: Option<u32>,
    sec: Option<u32>,
    pm: Option<bool>,
    /// The hour was read from `h` or `hh`.
    twelve: bool,
}

impl ScanValues {
    /// Records `v` as the value of `unit`: a `yy` year as 1950–2049, and an `h` or `hh` hour
    /// marked as 12-hour. Month names, weekdays and am/pm are not read here.
    fn set(&mut self, unit: DateUnit, v: u32) {
        let destination = match unit {
            DateUnit::Year | DateUnit::ShortYear => {
                let offset = if unit == DateUnit::Year {
                    0
                } else if v < 50 {
                    2000
                } else {
                    1900
                };
                self.y = i32::try_from(v).ok().and_then(|year| year.checked_add(offset));
                return;
            }
            DateUnit::Month => &mut self.mo,
            DateUnit::Day => &mut self.d,
            DateUnit::Hour12 | DateUnit::Hour => {
                self.twelve |= unit == DateUnit::Hour12;
                &mut self.h
            }
            DateUnit::Minute => &mut self.mi,
            DateUnit::Second => &mut self.sec,
            _ => return,
        };
        *destination = Some(v);
    }
}

/// Reads `text` by a `util.scand` format, as another viewer was observed to (black-box):
///
/// - Fields may be separated by anything but digits and letters, whether or not the format
///   separates them, but nothing may come before the first or after the last.
/// - Digits typed together fill the format's fields written together with exactly as many
///   digits as each has letters (`yyyymd`: 4, 1 and 1). A run of digits for one field alone may
///   have one or two, except a four-digit year.
/// - `yy` is 1950–2049; month names may be written in full or as three letters, in any case.
/// - Impossible dates are refused, but a month or day of 0 is read as 1.
/// - A format with no year, month or day reads nothing; an empty text is today, at noon.
///
/// Not observed: a year left out is `this_year`, and a month or day left out is 1.
fn scan_date(fmt: &str, text: &str, this_year: i32) -> Option<Scanned> {
    let parts = scan_parts(fmt);
    if !parts.iter().any(|p| matches!(p, ScanPart::Field { unit, .. } if unit.is_date())) {
        return None;
    }
    if text.is_empty() {
        return Some(Scanned::Today);
    }
    let mut fields = parts.as_slice();
    let mut values = ScanValues::default();
    let locale = names();
    for token in scan_tokens(text)? {
        let (field, tail) = fields.split_first()?;
        match (field, token) {
            (ScanPart::Word(literal), ScanToken::Letters(word) | ScanToken::Digits(word)) if literal.to_lowercase() == word.to_lowercase() => {}
            (ScanPart::Field { unit, .. }, ScanToken::Letters(word)) => match unit {
                DateUnit::MonthName => {
                    values.mo = Some(named(&locale.0, word).or_else(|| named(&locale.1, word)).or_else(|| named(&MONTHS, word))? + 1);
                }
                DateUnit::Weekday => {
                    named(&locale.2, word).or_else(|| named(&locale.3, word)).or_else(|| named(&DAYS, word))?;
                }
                DateUnit::AmPm if word.eq_ignore_ascii_case("am") || word.eq_ignore_ascii_case("a") => values.pm = Some(false),
                DateUnit::AmPm if word.eq_ignore_ascii_case("pm") || word.eq_ignore_ascii_case("p") => values.pm = Some(true),
                _ => return None,
            },
            (ScanPart::Field { unit, .. }, ScanToken::Digits(digits)) if unit.is_numeric() => {
                fields = read_date_digits(fields, digits, &mut values)?;
                continue;
            }
            _ => return None,
        }
        fields = tail;
    }
    if !fields.is_empty() {
        return None;
    }
    let (year, month, day) = (values.y.unwrap_or(this_year), values.mo.unwrap_or(1).max(1), values.d.unwrap_or(1).max(1));
    if month > 12 || i64::from(day) > i64::from(formcalc::days_in(year.into(), month)) {
        return None;
    }
    let hours = match (values.h.unwrap_or(0), values.pm) {
        (13.., _) if values.twelve => return None,
        (12, Some(false)) => 0,
        (hour @ 0..12, Some(true)) => hour + 12,
        (hour, _) => hour,
    };
    let minute = values.mi.unwrap_or_default();
    let second = values.sec.unwrap_or_default();
    (hours < 24 && minute < 60 && second < 60).then_some(Scanned::At(year, month, day, hours, minute, second))
}

fn read_date_digits<'a>(fields: &'a [ScanPart], digits: &str, values: &mut ScanValues) -> Option<&'a [ScanPart]> {
    let mut length = 0;
    for (index, field) in fields.iter().enumerate() {
        let ScanPart::Field { width, joined, .. } = field else { break };
        length += width;
        if length == digits.len() {
            let mut rest = digits;
            for field in &fields[..=index] {
                let ScanPart::Field { unit, width, .. } = field else { return None };
                let (span, tail) = rest.split_at(*width);
                values.set(*unit, span.parse().ok()?);
                rest = tail;
            }
            return Some(&fields[index + 1..]);
        }
        if length > digits.len() || !joined {
            break;
        }
    }
    match fields.split_first()? {
        (ScanPart::Field { unit, .. }, tail) if *unit != DateUnit::Year && digits.len() <= 2 => {
            values.set(*unit, digits.parse().ok()?);
            Some(tail)
        }
        _ => None,
    }
}

/// The index of the name `word` is, in full or as its first three letters, in any case.
fn named(names: &[&str], word: &str) -> Option<u32> {
    let word = folded(word);
    let i = names.iter().position(|n| {
        let n = folded(n);
        // A short name may end in a dot ("Okt."); three letters may be cut from any name.
        word == n || word == n.trim_end_matches('.') || n.chars().take(3).eq(word.chars())
    })?;
    u32::try_from(i).ok()
}

/// `util.scand(cFormat, cDate)`: the date `cDate` gives by a `util.printd` format, as a local
/// `Date`, or `null` when it doesn't read as one (see [`scan_date`]). Only text is read.
pub(crate) fn scand(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(input) = args.get(1).and_then(JsValue::as_string) else { return Ok(JsValue::null()) };
    let picture = text(&arg(args, 0), ctx)?;
    let locale = names();
    let source = english_names(&input.to_std_string_escaped(), &picture, [&locale.0, &locale.1, &locale.2, &locale.3]);
    let date = JsDate::new(ctx);
    let year = date.get_full_year(ctx)?.to_number(ctx)?;
    let year = if year.is_finite() { year as i32 } else { 2000 };
    let clock = match scan_date(&picture, &source, year) {
        None => return Ok(JsValue::null()),
        Some(Scanned::Today) => [12, 0, 0, 0],
        Some(Scanned::At(year, month, day, hour, minute, second)) => {
            date.set_full_year(&[year.into(), (month - 1).into(), day.into()], ctx)?;
            [hour, minute, second, 0]
        }
    };
    date.set_hours(&clock.map(JsValue::from), ctx)?;
    Ok(date.into())
}

/// `util.printx(cFormat, cSource)`: `?` any character, `X` letter or digit, `A` letter, `9`
/// digit, `*` the rest, `\` escape, `>` / `<` / `=` upper / lower / as is.
pub(crate) fn printx(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    enum MaskCase {
        AsWritten,
        Upper,
        Lower,
    }

    let mask = text(&arg(args, 0), ctx)?;
    let value = text(&arg(args, 1), ctx)?;
    let mut pattern = mask.chars();
    let mut input = value.chars();
    let mut out = String::new();
    let mut case = MaskCase::AsWritten;
    while let Some(token) = pattern.next() {
        let mut append = |c: char| match case {
            MaskCase::AsWritten => out.push(c),
            MaskCase::Upper => out.extend(c.to_uppercase()),
            MaskCase::Lower => out.extend(c.to_lowercase()),
        };
        match token {
            '>' => case = MaskCase::Upper,
            '<' => case = MaskCase::Lower,
            '=' => case = MaskCase::AsWritten,
            '\\' => out.push(pattern.next().unwrap_or('\\')),
            '*' => input.by_ref().for_each(append),
            'X' | 'A' | '9' | '?' => {
                if let Some(c) = input.find(|c| match token {
                    'X' => c.is_alphanumeric(),
                    'A' => c.is_alphabetic(),
                    '9' => c.is_ascii_digit(),
                    _ => true,
                }) {
                    append(c);
                }
            }
            literal => out.push(literal),
        }
    }
    Ok(s(&out))
}

// ── stack safety ────────────────────────────────────────────────────────────────────────────
//
// boa's parser and compiler recurse once per nesting level and have no limit of their own: about
// a hundred nested parentheses overflow a 2 MiB stack, which aborts the whole app. Scripts come
// from documents, so `run` refuses nesting no real form needs and runs the engine on a thread
// with a large stack (address space, committed only as it is used). Together these bound the
// stack a script can use: brackets and prefix operators by the limits below, and every other
// construct (a few KiB per level, several bytes of source each) by the length limit.

/// Bytes `util.printd` has scanned for runs of a format character, for tests that bound its work.
#[cfg(test)]
pub(crate) static PRINTD_SCANNED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
