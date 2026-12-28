//! Word date pictures use explicit calendar tokens and quoted literal text.
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Locale {
    English,
    Brazil,
    German,
    Austrian,
}

impl Locale {
    fn read(language: Option<&str>) -> Self {
        let mut parts = language.unwrap_or("").trim().split(['-', '_']);
        let tag = parts.next().unwrap_or("");
        if tag.eq_ignore_ascii_case("pt") {
            Self::Brazil
        } else if tag.eq_ignore_ascii_case("de") {
            if parts.any(|piece| piece.eq_ignore_ascii_case("AT")) { Self::Austrian } else { Self::German }
        } else {
            Self::English
        }
    }

    fn month(self, month: usize, abbreviated: bool) -> &'static str {
        let i = month.saturating_sub(1);
        let calendar = match (self, abbreviated) {
            (Self::English, false) => "January February March April May June July August September October November December",
            (Self::English, true) => "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec",
            (Self::Brazil, false) => "janeiro fevereiro março abril maio junho julho agosto setembro outubro novembro dezembro",
            (Self::Brazil, true) => "jan fev mar abr mai jun jul ago set out nov dez",
            (Self::German, false) => "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
            (Self::German, true) => "Jan Feb Mrz Apr Mai Jun Jul Aug Sep Okt Nov Dez",
            (Self::Austrian, false) => "Jänner Februar März April Mai Juni Juli August September Oktober November Dezember",
            (Self::Austrian, true) => "Jän Feb Mrz Apr Mai Jun Jul Aug Sep Okt Nov Dez",
        };
        let mut names = calendar.split(' ');
        let first = names.next().unwrap_or("");
        if i == 0 { first } else { names.nth(i - 1).unwrap_or(first) }
    }

    fn weekday(self, days: i64, abbreviated: bool) -> &'static str {
        let calendar = match (self, abbreviated) {
            (Self::English, false) => "Monday Tuesday Wednesday Thursday Friday Saturday Sunday",
            (Self::English, true) => "Mon Tue Wed Thu Fri Sat Sun",
            (Self::Brazil, false) => "segunda-feira terça-feira quarta-feira quinta-feira sexta-feira sábado domingo",
            (Self::Brazil, true) => "seg ter qua qui sex sáb dom",
            (_, false) => "Montag Dienstag Mittwoch Donnerstag Freitag Samstag Sonntag",
            (_, true) => "Mo Di Mi Do Fr Sa So",
        };
        calendar.split(' ').nth((days.rem_euclid(7) as usize + 3) % 7).unwrap_or("")
    }
}

pub fn default_date_picture(language: Option<&str>) -> &'static str {
    match Locale::read(language) {
        Locale::English => "M/d/yyyy",
        Locale::Brazil => "dd/MM/yyyy",
        Locale::German | Locale::Austrian => "dd.MM.yyyy",
    }
}

pub fn default_time_picture(language: Option<&str>) -> &'static str {
    match Locale::read(language) {
        Locale::German | Locale::Austrian => "HH:mm",
        Locale::English | Locale::Brazil => "h:mm am/pm",
    }
}

pub fn format_date(picture: &str) -> String {
    format_date_in(picture, None)
}

pub fn format_date_in(picture: &str, language: Option<&str>) -> String {
    let utc = crate::cmd::now_unix();
    format_date_at_in(picture, language, utc, crate::cmd::local_offset_secs(utc))
}

pub fn format_date_at(picture: &str, unix: u64, offset_secs: i64) -> String {
    format_date_at_in(picture, None, unix, offset_secs)
}

pub fn format_date_at_in(picture: &str, language: Option<&str>, unix: u64, offset_secs: i64) -> String {
    let (year, month, day, clock, civil_day) = crate::cmd::local_civil(unix, offset_secs);
    format_date_parts_in(picture, language, year, month as usize, day, clock, civil_day)
}

pub fn format_date_parts(picture: &str, year: i64, month: usize, day: u32, time: (u32, u32, u32), civil_day: i64) -> String {
    format_date_parts_in(picture, None, year, month, day, time, civil_day)
}

/// Format in one pass, keeping quote parsing separate from calendar fields.
pub fn format_date_parts_in(
    mut picture: &str,
    language: Option<&str>,
    year: i64,
    month: usize,
    day: u32,
    (hour, minute, second): (u32, u32, u32),
    civil_day: i64,
) -> String {
    let locale = Locale::read(language);
    let mut out = String::with_capacity(picture.len().min(256));
    let mut quoted = false;
    while let Some(&head) = picture.as_bytes().first() {
        if head == b'\'' {
            picture = &picture[1..];
            if let Some(tail) = picture.strip_prefix('\'') {
                out.push('\'');
                picture = tail;
            } else {
                quoted = !quoted;
            }
            continue;
        }
        if quoted {
            let count = picture.find('\'').unwrap_or(picture.len());
            out.push_str(&picture[..count]);
            picture = &picture[count..];
            continue;
        }
        if matches!(head, b'a' | b'A')
            && let Some(token) = [b"am/pm".as_slice(), b"a/p"]
                .into_iter()
                .find(|token| picture.as_bytes().get(..token.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(token)))
        {
            out.push_str(if hour < 12 { "AM" } else { "PM" });
            picture = &picture[token.len()..];
            continue;
        }
        if !b"yYMdDHhms".contains(&head) {
            // This scalar can be non-ASCII, so resume on a UTF-8 boundary.
            let Some(literal) = picture.chars().next() else { break };
            out.push(literal);
            picture = &picture[literal.len_utf8()..];
            continue;
        }
        let width = picture.as_bytes().iter().take_while(|&&b| b == head).count();
        picture = &picture[width..];
        let number = match head {
            b'M' if width >= 3 => {
                out.push_str(locale.month(month, width == 3));
                continue;
            }
            b'd' | b'D' if width >= 3 => {
                out.push_str(locale.weekday(civil_day, width == 3));
                continue;
            }
            b'M' => {
                let _ = write!(out, "{month:0width$}", width = width.min(2));
                continue;
            }
            b'y' | b'Y' => {
                let (value, digits) = if width >= 4 { (year, 4) } else { (year % 100, 2) };
                let _ = write!(out, "{value:0digits$}");
                continue;
            }
            b'd' | b'D' => day,
            b'H' => hour,
            b'h' => match hour % 12 {
                0 => 12,
                n => n,
            },
            b'm' => minute,
            _ => second,
        };
        let _ = write!(out, "{number:0width$}", width = width.min(2));
    }
    out
}
