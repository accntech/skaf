use super::*;

/// Acrobat's AFDate_Format(n) / AFTime_Format(n) presets.
pub const DATE_PRESETS: [&str; 14] = [
    "m/d",
    "m/d/yy",
    "mm/dd/yy",
    "mm/yy",
    "d-mmm",
    "d-mmm-yy",
    "dd-mmm-yy",
    "yy-mm-dd",
    "mmm-yy",
    "mmmm-yy",
    "mmm d, yyyy",
    "mmmm d, yyyy",
    "m/d/yy h:MM tt",
    "m/d/yy HH:MM",
];

pub const TIME_PRESETS: [&str; 4] = ["HH:MM", "h:MM tt", "HH:MM:ss", "h:MM:ss tt"];

// ── running them ────────────────────────────────────────────────────────────────────────────

/// AFMakeNumber: a number from typed text (currency symbols, group separators, spaces and a
/// trailing % ignored; a comma decimal separator accepted).
pub fn make_number(s: &str) -> Option<f64> {
    let input = s.trim();
    if let Ok(number) = input.parse::<f64>() {
        return number.is_finite().then_some(number);
    }
    let ignored = |c: char| c.is_whitespace() || matches!(c, '$' | '€' | '£' | '¥' | '\'' | '%');
    let cleaned: String = input.chars().filter(|&character| !ignored(character)).collect();
    let negative = cleaned.starts_with('(') && cleaned.ends_with(')');
    let amount = cleaned.trim_start_matches('(').trim_end_matches(')');
    let european = match (amount.rfind(','), amount.rfind('.')) {
        (Some(comma), Some(dot)) => comma > dot,
        (Some(comma), None) => amount.len() - comma - 1 != 3,
        _ => false,
    };
    let normalized: String = amount
        .chars()
        .filter_map(|character| match (character, european) {
            ('.', true) | (',', false) => None,
            (',', true) => Some('.'),
            (other, _) => Some(other),
        })
        .collect();
    let number = normalized.parse::<f64>().ok()?;
    number.is_finite().then_some(if negative { -number } else { number })
}

/// A number as JavaScript prints it (integers without a fraction).
pub fn js_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") }
}

/// A number with `decimals` places in separator style `sep` (0 "1,234.56", 1 "1234.56",
/// 2 "1.234,56", 3 "1234,56", 4 "1'234.56").
fn number_text(value: f64, decimals: u8, separator: u8) -> String {
    let scale = 10f64.powi(i32::from(decimals));
    let amount = value.abs();
    let decimal_units = amount * scale;
    let rounded = if decimal_units.is_finite() { decimal_units.round() / scale } else { amount };
    let decimal = usize::from(decimals);
    let base = format!("{rounded:.decimal$}");
    if separator == 1 {
        return base;
    }

    let fraction = base.find('.').unwrap_or(base.len());
    let grouping = match separator {
        2 => Some('.'),
        3 => None,
        4 => Some('\''),
        _ => Some(','),
    };
    let mut pretty = String::with_capacity(base.len() + fraction.saturating_sub(1) / 3);
    for (index, digit) in base[..fraction].char_indices() {
        if index != 0 && (fraction - index).is_multiple_of(3) {
            pretty.extend(grouping);
        }
        pretty.push(digit);
    }
    if fraction < base.len() {
        pretty.push(if matches!(separator, 2 | 3) { ',' } else { '.' });
        pretty.push_str(&base[fraction + 1..]);
    }
    pretty
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// The month and weekday names `mmmm`, `mmm`, `dddd` and `ddd` write (weekdays from Sunday), as
/// a localized Acrobat writes them in its own language (#5303).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateNames {
    pub months: [&'static str; 12],
    pub months_short: [&'static str; 12],
    pub days: [&'static str; 7],
    pub days_short: [&'static str; 7],
}

/// English, the names until the app sets others.
pub const ENGLISH_DATE_NAMES: DateNames = DateNames {
    months: MONTHS,
    months_short: ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    days: DAYS,
    days_short: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
};

static DATE_NAMES: std::sync::RwLock<DateNames> = std::sync::RwLock::new(ENGLISH_DATE_NAMES);

/// Sets the names date formats write from now on (the app's date language); typed dates are read
/// in them and in English.
pub fn set_date_names(names: DateNames) {
    *DATE_NAMES.write().unwrap_or_else(std::sync::PoisonError::into_inner) = names;
}

/// The names date formats write.
pub fn date_names() -> DateNames {
    *DATE_NAMES.read().unwrap_or_else(std::sync::PoisonError::into_inner)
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
fn english_names(text: &str, fmt: &str, lists: [&[&str]; 4], include_weekdays: bool) -> String {
    if text.len() > MAX_DATE_TEXT_BYTES {
        return text.to_owned();
    }
    let lookup = DateWords::compile(lists);
    let chars: Vec<char> = text.chars().collect();
    let normalized: Vec<String> = chars.iter().copied().map(fold).collect();
    let mut slots = picture_runs(fmt)
        .filter_map(|(field, run, _)| (run >= 3 && (field == 'm' || (include_weekdays && field == 'd'))).then_some(field == 'm'))
        .peekable();
    let mut output = String::with_capacity(text.len());
    let mut start = 0;
    while start < chars.len() {
        let Some(hit) = lookup.find(&chars, &normalized, start, slots.peek().copied()) else {
            output.push(chars[start]);
            start += 1;
            continue;
        };
        if slots.peek() == Some(&hit.month) {
            slots.next();
        }
        if output.ends_with(char::is_alphanumeric) {
            output.push(' ');
        }
        output.push_str(hit.english);
        start += hit.parts.len();
        if chars.get(start).is_some_and(|c| c.is_alphanumeric()) {
            output.push(' ');
        }
    }
    output
}

struct DateWord {
    parts: Vec<String>,
    month: bool,
    english: &'static str,
}

struct DateWords(std::collections::HashMap<String, Vec<DateWord>>);

impl DateWords {
    fn compile(lists: [&[&str]; 4]) -> Self {
        let standard = [&MONTHS[..], &ENGLISH_DATE_NAMES.months_short[..], &DAYS[..], &ENGLISH_DATE_NAMES.days_short[..]];
        let replacement = [&MONTHS[..], &MONTHS[..], &DAYS[..], &DAYS[..]];
        let mut lookup = Self(std::collections::HashMap::new());
        for source in [lists, standard] {
            for (category, (names, english)) in source.into_iter().zip(replacement).enumerate() {
                for (name, &english) in names.iter().zip(english) {
                    let bare = name.trim_end_matches('.');
                    for alias in std::iter::once(*name).chain((bare != *name).then_some(bare)) {
                        let parts: Vec<_> = alias.chars().take(MAX_NAME_CHARS + 1).map(fold).collect();
                        if let Some(first) = parts.first().filter(|_| parts.len() <= MAX_NAME_CHARS) {
                            lookup.0.entry(first.clone()).or_default().push(DateWord { parts, month: category < 2, english });
                        }
                    }
                }
            }
        }
        for group in lookup.0.values_mut() {
            group.sort_by_key(|word| std::cmp::Reverse(word.parts.len()));
        }
        lookup
    }

    fn find(&self, chars: &[char], normalized: &[String], start: usize, expected: Option<bool>) -> Option<&DateWord> {
        let candidates = self.0.get(&normalized[start])?;
        let mut first = None::<&DateWord>;
        for word in candidates {
            let size = word.parts.len();
            if first.is_some_and(|prior| prior.parts.len() > size) {
                break;
            }
            if normalized.get(start..start + size) != Some(&word.parts[..]) {
                continue;
            }
            let before = start.checked_sub(1).map(|i| chars[i]);
            let after = chars.get(start + size).copied();
            let begin = word.parts.first().and_then(|part| part.chars().next());
            let end = word.parts.last().and_then(|part| part.chars().next());
            let left_inside_word = begin.is_some_and(char::is_alphabetic) && before.is_some_and(char::is_alphabetic);
            let right_inside_word = match end {
                Some(c) if c.is_ascii_digit() => after.is_some_and(|c| c.is_ascii_digit()),
                Some(c) if c.is_alphabetic() => after.is_some_and(char::is_alphabetic),
                _ => false,
            };
            if !left_inside_word && !right_inside_word {
                if expected == Some(word.month) {
                    return Some(word);
                }
                first.get_or_insert(word);
            }
        }
        first
    }
}

fn picture_runs(mut format: &str) -> impl Iterator<Item = (char, usize, &str)> {
    std::iter::from_fn(move || {
        let first = format.chars().next()?;
        let offset = format.find(|c| c != first).unwrap_or(format.len());
        let (literal, rest) = format.split_at(offset);
        format = rest;
        Some((first, offset / first.len_utf8(), literal))
    })
}

/// `c` as names are compared: lower case, with the capital I and the Turkish dotted and dotless
/// i all "i", and a combining dot above (U+0307) dropped, so that "EKİM", "SALI" and "MAYIS" are
/// Turkish "Ekim", "Salı" and "Mayıs", which lower-casing alone makes "ekim" with a dotted i,
/// "sali" and "mayis" (#5303). The Greek final sigma is a sigma, since a capital Σ, which
/// lower-cases to σ on its own, ends "ΙΑΝΟΥΆΡΙΟΣ" for "Ιανουάριος". One piece for each char, so
/// positions in the text stay aligned.
fn fold(c: char) -> String {
    match c {
        'I' | 'ı' | 'İ' => "i".to_string(),
        'ς' => "σ".to_string(),
        _ => c.to_lowercase().filter(|&l| l != '\u{307}').collect(),
    }
}

/// `s` [`fold`]ed char by char.
fn folded(s: &str) -> String {
    s.chars().map(fold).collect()
}

/// Typed dates longer than this are not searched for names.
const MAX_DATE_TEXT_BYTES: usize = 1024;

/// Names longer than this are not looked for (settings are trusted, but a cap keeps the scan cheap).
const MAX_NAME_CHARS: usize = 32;

/// The month (1 to 12) a typed word names: a start of at least three letters of a month's name,
/// or its whole short name, in `names` or in English.
fn month_named(word: &str, names: &DateNames) -> Option<u32> {
    let normalized = folded(word);
    let long_enough = normalized.chars().nth(2).is_some();
    for (months, prefix) in [(&names.months, true), (&names.months_short, false), (&MONTHS, true)] {
        if prefix && !long_enough {
            continue;
        }
        let month = months.iter().position(|name| {
            let name = folded(name);
            if prefix { name.starts_with(&normalized) } else { name.trim_end_matches('.') == normalized }
        });
        if let Some(month) = month {
            return u32::try_from(month + 1).ok();
        }
    }
    None
}

/// A date and time read from text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub y: i32,
    pub m: u32,
    pub d: u32,
    pub hh: u32,
    pub mm: u32,
    pub ss: u32,
}

pub(super) fn days_in(year: i32, month: u32) -> u32 {
    const LENGTHS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let days = month.checked_sub(1).and_then(|index| LENGTHS.get(index as usize)).copied().unwrap_or(31);
    days + u32::from(month == 2 && year % 4 == 0 && (year % 100 != 0 || year % 400 == 0))
}

fn weekday(year: i32, month: u32, day: u32) -> usize {
    // Zeller's congruence counts from March, keeping February's leap day at the end.
    let year = i64::from(year) - i64::from(month <= 2);
    let month = match month {
        1 | 2 => i64::from(month) + 12,
        3..=12 => i64::from(month),
        _ => {
            // Keep the fallback used by partial or invalid dates.
            return (year + year / 4 - year / 100 + year / 400 + i64::from(day)).rem_euclid(7) as usize;
        }
    };
    let century = year.div_euclid(100);
    let within = year.rem_euclid(100);
    let saturday_zero = i64::from(day) + 13 * (month + 1) / 5 + within + within / 4 + century.div_euclid(4) + 5 * century;
    let legacy = (year / 4 - year.div_euclid(4)) - (year / 100 - century) + (year / 400 - year.div_euclid(400));
    (saturday_zero + 6 + legacy).rem_euclid(7) as usize
}

/// One field of a date format, in the order the format has them.
struct Part {
    /// `'y'`, `'m'`, `'d'`, `'H'`, `'M'` or `'s'`; a run of literal digits (the fixed year in
    /// "dd.mm.26") is `'#'`.
    kind: char,
    /// The value of a `'#'` run; 0 for the others.
    literal: u32,
    /// The digits the field takes when typed run together with the next one: 4 for "yyyy", 2 for
    /// "yy", "mm", "dd", "HH", "MM" and "ss". 0 when the width varies ("m", "d") or the field is
    /// a name ("mmm").
    width: usize,
    /// The next field follows with nothing between them ("yyyymmdd"), so one run of typed digits
    /// can hold both.
    joined: bool,
}

/// The fields of a format (year, month, day, hours, minutes, seconds and literal digits), in
/// order.
fn order(fmt: &str) -> Vec<Part> {
    let mut parts = Vec::<Part>::new();
    let mut previous_field = false;
    let mut digits = false;
    for (letter, width, literal) in picture_runs(fmt) {
        if letter.is_ascii_digit() {
            if digits && let Some(part) = parts.last_mut() {
                for digit in literal.bytes() {
                    part.literal = part.literal.saturating_mul(10).saturating_add(u32::from(digit - b'0'));
                }
            } else {
                let value = literal.bytes().fold(0u32, |value, digit| value.saturating_mul(10).saturating_add(u32::from(digit - b'0')));
                parts.push(Part { kind: '#', literal: value, width: 0, joined: false });
            }
            previous_field = false;
            digits = true;
            continue;
        }
        digits = false;

        let (kind, width) = match letter {
            'd' if width >= 3 => {
                // Weekday names are omitted. The trailing one or two characters after
                // a four-character weekday still form a day-of-month field.
                previous_field = false;
                match width % 4 {
                    remainder @ (1 | 2) => ('d', remainder),
                    _ => continue,
                }
            }
            'h' => ('H', width),
            'y' | 'm' | 'd' | 'H' | 'M' | 's' => (letter, width),
            _ => {
                previous_field = false;
                continue;
            }
        };
        let fixed = match (kind, width) {
            ('y', 2 | 4) | ('m' | 'd' | 'H' | 'M' | 's', 2) => width,
            _ => 0,
        };

        match parts.last_mut() {
            Some(part) if part.kind == kind => part.width = fixed,
            other => {
                if let Some(part) = other.filter(|part| part.kind != '#') {
                    part.joined = previous_field;
                }
                parts.push(Part { kind, literal: 0, width: fixed, joined: false });
            }
        }
        previous_field = true;
    }
    parts
}

/// Parse typed text against a date/time format (AFDate_KeystrokeEx's leniency: any
/// separators, month names, two-digit years, read as 1950 to 2049). `None` when it isn't a
/// valid date.
pub fn parse_date(text: &str, fmt: &str) -> Option<DateTime> {
    parse_date_split(text, fmt, 50)
}

/// [`parse_date`] with a two-digit year below `century_split` read as 20xx and the rest as 19xx.
pub(super) fn parse_date_split(text: &str, fmt: &str, century_split: i32) -> Option<DateTime> {
    let locale = date_names();
    let names: [&[&str]; 4] = [&locale.months, &locale.months_short, &locale.days, &locale.days_short];
    let parse = |read_weekday| read_date(&english_names(text, fmt, names, read_weekday), fmt, &locale, century_split);
    parse(true).or_else(|| fmt.contains("ddd").then(|| parse(false)).flatten())
}

/// Read a date/time without copying each digit run. Compact date fields consume prefixes
/// of a run; the unconsumed suffix remains at the head of the borrowed queue.
fn read_date(english: &str, fmt: &str, names: &DateNames, century_split: i32) -> Option<DateTime> {
    let text = english.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    let short_meridiem = |suffix| lower.strip_suffix(suffix).is_some_and(|rest| rest.trim_end().ends_with(|c: char| c.is_ascii_digit()));
    let pm = lower.contains("pm") || short_meridiem('p');
    let am = lower.contains("am") || short_meridiem('a');
    let mut month = None;
    let mut numbers = Digits { runs: VecDeque::new(), compact: false };
    let mut rest = text;
    while let Some((start, first)) = rest.char_indices().find(|(_, c)| c.is_alphanumeric()) {
        rest = &rest[start..];
        let numeric = first.is_ascii_digit();
        let end = rest
            .char_indices()
            .find_map(|(offset, c)| (!c.is_alphanumeric() || c.is_ascii_digit() != numeric).then_some(offset))
            .unwrap_or(rest.len());
        let (run, next) = rest.split_at(end);
        if numeric {
            numbers.runs.push_back(run);
        } else if let Some(value) = month_named(run, names) {
            month = Some(value);
        }
        rest = next;
    }

    let mut date = DateTime { y: 2000, m: 1, d: 1, hh: 0, mm: 0, ss: 0 };
    let parts = order(fmt);
    let mut date_left = parts.iter().filter(|part| matches!(part.kind, 'y' | 'd') || (part.kind == 'm' && month.is_none())).count();
    let mut time_left = parts.iter().filter(|part| matches!(part.kind, 'H' | 'M' | 's')).count();
    for (index, part) in parts.iter().enumerate() {
        if part.kind == '#' {
            if numbers.runs.front().and_then(|run| run.parse::<u32>().ok()) == Some(part.literal) {
                numbers.runs.pop_front();
                numbers.compact = false;
            }
            continue;
        }
        if part.kind == 'm'
            && let Some(month) = month
        {
            date.m = month;
            continue;
        }

        let next = parts.get(index + 1).map_or(0, |following| following.width);
        let (needed, optional) = match part.kind {
            'y' | 'm' | 'd' => (&mut date_left, false),
            'H' | 'M' | 's' => (&mut time_left, true),
            _ => continue,
        };
        let value = if optional && numbers.runs.is_empty() { 0 } else { numbers.take(part, *needed, next)? };
        *needed -= 1;
        match part.kind {
            'y' => {
                let year = i32::try_from(value).ok()?;
                date.y = if year >= 100 {
                    year
                } else if year < century_split {
                    2000 + year
                } else {
                    1900 + year
                };
            }
            'm' => date.m = value,
            'd' => date.d = value,
            'H' => date.hh = value,
            'M' => date.mm = value,
            's' => date.ss = value,
            _ => {}
        }
    }
    if !numbers.runs.is_empty() {
        return None;
    }
    if pm && date.hh < 12 {
        date.hh += 12;
    }
    if am && date.hh == 12 {
        date.hh = 0;
    }
    if fmt.contains(['y', 'm', 'd']) && (!(1..=12).contains(&date.m) || !(1..=days_in(date.y, date.m)).contains(&date.d)) {
        return None;
    }
    (date.hh < 24 && date.mm < 60 && date.ss < 60).then_some(date)
}

struct Digits<'a> {
    runs: VecDeque<&'a str>,
    compact: bool,
}

impl Digits<'_> {
    fn take(&mut self, part: &Part, needed: usize, next_width: usize) -> Option<u32> {
        let run = self.runs.pop_front()?;
        let was_compact = std::mem::take(&mut self.compact);
        let use_prefix = part.joined
            && part.width > 0
            && run.len() > part.width
            && (was_compact || (self.runs.len() < needed.saturating_sub(1) && run.len() - part.width >= next_width));
        if use_prefix {
            let (head, rest) = run.split_at(part.width);
            self.runs.push_front(rest);
            self.compact = true;
            return head.parse().ok();
        }
        if was_compact && part.width > 0 && run.len() != part.width {
            return None;
        }
        run.parse().ok()
    }
}

/// Format a date/time with Acrobat's date format letters.
pub fn format_date(dt: DateTime, fmt: &str) -> String {
    format_date_in(dt, fmt, &date_names())
}

/// [`format_date`] with month and weekday names from `names`.
pub fn format_date_in(dt: DateTime, fmt: &str, names: &DateNames) -> String {
    format_date_meridiem(dt, fmt, names, ["am", "pm"])
}

/// [`format_date_in`] with `tt` written as `meridiem` (morning, afternoon) and `t` as their first letters: an
/// XFA time picture's `A` is upper case (`2:30 PM`), where Acrobat's `tt` is lower case.
pub(crate) fn format_date_meridiem(dt: DateTime, fmt: &str, names: &DateNames, meridiem: [&str; 2]) -> String {
    let mut output = String::with_capacity(fmt.len());
    let meridiem = meridiem[usize::from(dt.hh >= 12)];
    let hour12 = (dt.hh % 12 + 11) % 12 + 1;
    for (kind, width, literal) in picture_runs(fmt) {
        let numeric = match kind {
            'y' if width >= 4 => (i64::from(dt.y), 4),
            'y' => (i64::from(dt.y.rem_euclid(100)), 2),
            'm' if width >= 3 => {
                let month = (dt.m as usize).checked_sub(1);
                if let Some((full, short)) = month.and_then(|i| names.months.get(i).zip(names.months_short.get(i))) {
                    output.push_str(if width >= 4 { full } else { short });
                    continue;
                }
                (i64::from(dt.m), 1)
            }
            'd' if width >= 3 => {
                let list = if width >= 4 { &names.days } else { &names.days_short };
                output.extend(list.get(weekday(dt.y, dt.m, dt.d)).copied());
                continue;
            }
            't' => {
                if width == 2 {
                    output.push_str(meridiem);
                } else {
                    output.extend(meridiem.chars().next());
                }
                continue;
            }
            'm' => (i64::from(dt.m), if width == 2 { 2 } else { 1 }),
            'd' => (i64::from(dt.d), if width == 2 { 2 } else { 1 }),
            'H' => (i64::from(dt.hh), if width == 2 { 2 } else { 1 }),
            'h' => (i64::from(hour12), if width == 2 { 2 } else { 1 }),
            'M' => (i64::from(dt.mm), if width == 2 { 2 } else { 1 }),
            's' => (i64::from(dt.ss), if width == 2 { 2 } else { 1 }),
            _ => {
                output.push_str(literal);
                continue;
            }
        };
        let (value, digits) = numeric;
        let _ = write!(output, "{value:0digits$}");
    }
    output
}

const SPECIAL_MASKS: [&str; 4] = ["99999", "99999-9999", "(999) 999-9999", "999-99-9999"];

fn mask_fits(mask: &str, text: &str) -> bool {
    let mut text = text.chars();
    mask.chars().all(|slot| text.next().is_some_and(|input| mask_character(slot, input))) && text.next().is_none()
}

fn mask_character(slot: char, input: char) -> bool {
    match slot {
        '9' => input.is_ascii_digit(),
        'A' => input.is_alphabetic(),
        'O' => input.is_alphanumeric(),
        'X' => true,
        literal => literal == input,
    }
}

/// Fill a mask from the typed characters that fit its slots.
fn apply_mask(mask: &str, text: &str) -> Option<String> {
    let mut typed = text.chars().filter(|ch| ch.is_alphanumeric());
    let mut formatted = String::with_capacity(mask.len());
    for slot in mask.chars() {
        let glyph = if matches!(slot, '9' | 'A' | 'O' | 'X') { typed.next().filter(|&input| mask_character(slot, input))? } else { slot };
        formatted.push(glyph);
    }
    typed.next().is_none().then_some(formatted)
}

/// The text shown for a value (the Format event).
pub fn format_value(f: &Format, value: &str) -> String {
    format_value_in(f, value, &date_names())
}

/// [`format_value`] with month and weekday names from `names`.
pub fn format_value_in(f: &Format, value: &str, names: &DateNames) -> String {
    let render = || match f {
        Format::Number { decimals, sep, neg, currency, prepend } => {
            let amount = make_number(value)?;
            let digits = number_text(amount, *decimals, *sep);
            let negative = amount < 0.0;
            let parentheses = negative && matches!(neg, 2 | 3);
            let mut output = String::with_capacity(digits.len() + currency.len() + 2);
            if negative {
                output.push(if parentheses { '(' } else { '-' });
            }
            if *prepend {
                output.push_str(currency);
            }
            output.push_str(&digits);
            if !*prepend {
                output.push_str(currency);
            }
            if parentheses {
                output.push(')');
            }
            Some(output)
        }
        Format::Percent { decimals, sep } => {
            let number = make_number(value)?;
            let mut output = number_text(number * 100.0, *decimals, *sep);
            if number < 0.0 {
                output.insert(0, '-');
            }
            output.push('%');
            Some(output)
        }
        Format::Date(fmt) | Format::Time(fmt) => Some(format_date_in(parse_date(value, fmt)?, fmt, names)),
        Format::Special(index) => apply_mask(SPECIAL_MASKS[usize::from((*index).min(3))], value),
        Format::Mask(mask) => apply_mask(mask, value),
        Format::None => None,
    };
    if value.is_empty() { String::new() } else { render().unwrap_or_else(|| value.to_owned()) }
}

/// The Keystroke event on commit: does the value fit the format? Returns the value to store
/// (numbers are normalised), or Acrobat's message.
pub fn keystroke(f: &Format, field: &str, value: &str) -> Result<String, String> {
    if matches!(f, Format::None) {
        return Ok(value.to_owned());
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }

    let checked = match f {
        Format::Number { .. } | Format::Percent { .. } => make_number(value).map(js_number),
        Format::Date(fmt) | Format::Time(fmt) => return date_keystroke(fmt, field, value),
        Format::Mask(mask) => apply_mask(mask, value).map(|_| trimmed.to_owned()),
        Format::Special(kind) => {
            let mask = SPECIAL_MASKS[usize::from((*kind).min(3))];
            apply_mask(mask, value).filter(|applied| mask_fits(mask, applied)).map(|_| trimmed.to_owned())
        }
        Format::None => Some(value.to_owned()),
    };
    checked.ok_or_else(|| format!("The value entered does not match the format of the field [ {field} ]"))
}

pub(super) fn date_keystroke(fmt: &str, field: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || parse_date(value, fmt).is_some() {
        Ok(trimmed.to_owned())
    } else {
        Err(format!("Invalid date/time: please ensure that the date/time exists. Field [ {field} ] should match format {fmt}"))
    }
}

/// The Validate event: `Err` with Acrobat's message when the value is out of range.
pub fn validate(rule: &Validate, value: &str) -> Result<(), String> {
    let Validate::Range { min, max } = *rule else { return Ok(()) };
    let Some(value) = (!value.trim().is_empty()).then(|| make_number(value)).flatten() else { return Ok(()) };
    if min.is_none_or(|lower| value >= lower) && max.is_none_or(|upper| value <= upper) {
        return Ok(());
    }

    let mut error = String::from("Invalid value: must be ");
    if let Some(lower) = min {
        error.push_str("greater than or equal to ");
        error.push_str(&js_number(lower));
    }
    if let Some(upper) = max {
        if min.is_some() {
            error.push_str(" and ");
        }
        error.push_str("less than or equal to ");
        error.push_str(&js_number(upper));
    }
    error.push('.');
    Err(error)
}
