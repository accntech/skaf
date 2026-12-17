use time::{Date, Duration, Month, macros::date};

/// 2000-01-01 in the FormCalc calendar, whose first day is 1900-01-01.
const ANCHOR_DAY: i128 = 36525;
const CYCLE: i128 = 146097;

const ANCHOR: Date = date!(2000 - 01 - 01);

fn calendar_date(year: i32, month: u32, day: u32) -> Option<Date> {
    Date::from_calendar_date(year, Month::try_from(u8::try_from(month).ok()?).ok()?, u8::try_from(day).ok()?).ok()
}

pub(super) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let offset = i128::from(y) - 2000;
    let cycle = offset.div_euclid(400);
    let within = 2000 + offset.rem_euclid(400) as i32;
    let Some(date) = calendar_date(within, m, d) else {
        return 0;
    };
    let distance = date.to_julian_day() - ANCHOR.to_julian_day();
    i64::try_from(ANCHOR_DAY + cycle * CYCLE + i128::from(distance)).unwrap_or_default()
}

pub(super) fn civil_from_days(day: i64) -> (i64, u32, u32) {
    let distance = i128::from(day) - ANCHOR_DAY;
    let cycles = distance.div_euclid(CYCLE);
    let offset = distance.rem_euclid(CYCLE) as i64;
    let date = ANCHOR.saturating_add(Duration::days(offset));
    let year = i128::from(date.year()) + cycles * 400;
    (year as i64, u32::from(u8::from(date.month())), u32::from(date.day()))
}

/// Day numbers (and years) beyond this are refused rather than computed.
pub(super) const MAX_DAYS: f64 = 1e8;

/// The century split of a two-digit year (`YY`), XFA picture clauses' default: `00` to `29` are
/// 2000 to 2029 and `30` to `99` are 1930 to 1999 (XFA 3.3, chapter 26, Picture Clause Reference,
/// p. 1171, which makes 30 the default and lets the century split be set otherwise).
const CENTURY_SPLIT: i64 = 30;

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Iterate the picture once, grouping field tokens and preserving literal characters.
fn tokens(picture: &str, weekdays: bool) -> impl Iterator<Item = (char, usize)> + '_ {
    let mut input = picture.chars().peekable();
    std::iter::from_fn(move || {
        let ch = input.next()?;
        let field = ch.to_ascii_uppercase();
        let mut width = 1;
        if matches!(field, 'M' | 'D' | 'Y') {
            while input.next_if(|next| next.eq_ignore_ascii_case(&field)).is_some() {
                width += 1;
            }
            Some((field, width))
        } else if weekdays && ch == 'E' {
            while input.next_if_eq(&'E').is_some() {
                width += 1;
            }
            Some((ch, width))
        } else {
            Some((ch, 0))
        }
    })
}

pub(super) fn parse_date(text: &str, picture: &str) -> Option<(i64, u32, u32)> {
    let mut rest = text.trim();
    let mut year = None;
    let (mut month, mut day) = (1, 1);
    for (field, width) in tokens(picture, false) {
        if width == 0 {
            rest = rest.strip_prefix(field)?;
        } else if field == 'M' && width >= 3 {
            let (index, consumed) = MONTHS.iter().enumerate().find_map(|(i, name)| {
                [name.len(), 3].into_iter().find(|&n| rest.get(..n).is_some_and(|prefix| prefix.eq_ignore_ascii_case(&name[..n]))).map(|n| (i, n))
            })?;
            month = index as u32 + 1;
            rest = &rest[consumed..];
        } else {
            let n = rest.bytes().take(if width == 1 { 2 } else { width }).take_while(u8::is_ascii_digit).count();
            let value = rest[..n].parse::<i64>().ok()?;
            rest = &rest[n..];
            match field {
                'M' => month = u32::try_from(value).ok()?,
                'D' => day = u32::try_from(value).ok()?,
                _ => {
                    year = Some(if width > 2 {
                        value
                    } else if value < CENTURY_SPLIT {
                        2000 + value
                    } else {
                        1900 + value
                    })
                }
            }
        }
    }
    let year = year?;
    ((-200_000..=200_000).contains(&year) && calendar_date(year.rem_euclid(400) as i32, month, day).is_some()).then_some((year, month, day))
}

pub(crate) fn days_in(y: i64, m: u32) -> u32 {
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if calendar_date(y.rem_euclid(400) as i32, 2, 29).is_some() => 29,
        2 => 28,
        _ => 31,
    }
}

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub(super) fn format_date(y: i64, m: u32, d: u32, picture: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(picture.len());
    for (field, width) in tokens(picture, true) {
        match (field, width) {
            (_, 0) => out.push(field),
            ('Y', 1 | 2) => {
                let _ = write!(out, "{:02}", y.rem_euclid(100));
            }
            ('Y', _) => {
                let _ = write!(out, "{y:04}");
            }
            ('D' | 'M', 1 | 2) | ('D', _) => {
                let value = if field == 'M' { m } else { d };
                let places = width.min(2);
                let _ = write!(out, "{value:0places$}");
            }
            ('M', _) => {
                let name = MONTHS.get((m as usize).saturating_sub(1)).copied().unwrap_or("");
                out.push_str(if width == 3 { name.get(..3).unwrap_or_default() } else { name });
            }
            _ => {
                let i = days_from_civil(y, m, d).rem_euclid(7) as usize;
                if width < 3 {
                    out.push(char::from(b'1' + i as u8));
                } else {
                    let name = WEEKDAYS[i];
                    out.push_str(if width == 3 { &name[..3] } else { name });
                }
            }
        }
    }
    out
}
