use chrono::{Datelike, NaiveDate};

const GREGORIAN_CYCLE: i64 = 400;
const DAYS_PER_CYCLE: i128 = 146_097;
const UNIX_START: i128 = 719_163;

#[derive(Clone, Copy)]
pub(super) struct Date {
    year: i64,
    month: u32,
    day: u32,
}

impl Date {
    pub(super) fn parse(input: &str) -> Option<Self> {
        let bytes = input.trim().as_bytes();
        let [a, b, c, d, b'-', e, f, b'-', g, h, ..] = *bytes else { return None };
        let numbers = [a, b, c, d, e, f, g, h];
        if !numbers.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let [a, b, c, d, e, f, g, h] = numbers.map(|digit| u32::from(digit - b'0'));
        let (year, month, day) = (1000 * a + 100 * b + 10 * c + d, 10 * e + f, 10 * g + h);
        if year == 0 {
            return None;
        }
        NaiveDate::from_ymd_opt(year as i32, month, day).map(|_| Self { year: i64::from(year), month, day })
    }

    pub(super) fn picture(self, template: &str) -> String {
        format_date_value(template, self.year, self.month, self.day)
    }

    pub(super) fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub(super) fn midnight(self) -> String {
        let mut timestamp = self.iso();
        timestamp.push_str("T00:00:00Z");
        timestamp
    }
}

pub fn parse_date(input: &str) -> Option<(i64, u32, u32)> {
    Date::parse(input).map(|parsed| (parsed.year, parsed.month, parsed.day))
}

pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 => 28 + u32::from(year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let reduced = year.rem_euclid(GREGORIAN_CYCLE) as i32;
    let Some(date) = NaiveDate::from_ymd_opt(reduced, month, day) else {
        return 0;
    };
    let cycle = i128::from(year.div_euclid(GREGORIAN_CYCLE));
    let absolute = cycle * DAYS_PER_CYCLE + i128::from(date.num_days_from_ce());
    i64::try_from(absolute - UNIX_START).unwrap_or_default()
}

pub fn format_date_value(picture: &str, year: i64, month: u32, day: u32) -> String {
    crate::cmd::insert::format_date_parts(picture, year, month as usize, day, (0, 0, 0), days_from_civil(year, month, day))
}
