//! Clock access for document metadata, date fields and tracked edits.
use chrono::Datelike;

const EPOCH_KEY: &str = "SOURCE_DATE_EPOCH";
const END_OF_YEAR_9999: u64 = 253_402_300_799;
const DAY: u64 = 86400;
type Civil = (i64, u32, u32, (u32, u32, u32), i64);

#[cfg(test)]
thread_local! {
    pub static TEST_ZONE:std::cell::Cell<Option<fn(u64)->i64>>=const{std::cell::Cell::new(None)};
    pub static TEST_NOW:std::cell::Cell<Option<u64>>=const{std::cell::Cell::new(None)};
}

pub fn now_unix() -> u64 {
    #[cfg(test)]
    if let Some(simulated) = TEST_NOW.get() {
        return simulated;
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let seconds = js_sys::Date::now() / 1000.;
        if seconds.is_finite() { seconds as u64 } else { 0 }
    }
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()
    }
}
pub fn now_iso() -> String {
    iso_from_unix_secs(now_unix())
}

fn parse_epoch(source: &str) -> Option<u64> {
    match source.trim().parse() {
        Ok(timestamp @ 0..=END_OF_YEAR_9999) => Some(timestamp),
        _ => None,
    }
}
fn issue(input: Option<&str>) -> Option<String> {
    let raw = input.filter(|s| !s.trim().is_empty())?;
    if parse_epoch(raw).is_some() {
        return None;
    }
    Some(format!(
        "SOURCE_DATE_EPOCH={raw:?} is not a whole number of seconds from 1970 to 9999-12-31, so saved and exported files take the clock's date"
    ))
}
pub fn source_date_epoch_problem() -> Option<String> {
    issue(std::env::var(EPOCH_KEY).ok().as_deref())
}

pub(crate) fn pinned_or(read: impl Fn(&str) -> Option<String>, fallback: impl Fn() -> u64) -> u64 {
    match read(EPOCH_KEY).as_deref().and_then(parse_epoch) {
        Some(seconds) => seconds,
        None => fallback(),
    }
}
pub fn saved_iso() -> String {
    let seconds = pinned_or(
        |key| {
            let value = std::env::var(key).ok();
            if let Some(message) = issue(value.as_deref()) {
                log::warn!("{message}");
            }
            value
        },
        now_unix,
    );
    iso_from_unix_secs(seconds)
}

#[cfg(not(target_arch = "wasm32"))]
fn offset(when: u64) -> i64 {
    let Some(moment) = i64::try_from(when).ok().and_then(|stamp| chrono::DateTime::from_timestamp(stamp, 0)) else { return 0 };
    std::panic::catch_unwind(|| moment.with_timezone(&chrono::Local).offset().local_minus_utc()).map(i64::from).unwrap_or_default()
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn offset(when: u64) -> i64 {
    let millis = js_sys::wasm_bindgen::JsValue::from_f64(1000. * when as f64);
    let west = js_sys::Date::new(&millis).get_timezone_offset();
    if (-1560.0..=1560.).contains(&west) { -60 * (west as i64) } else { 0 }
}
#[cfg(all(target_arch = "wasm32", not(target_os = "unknown")))]
fn offset(_: u64) -> i64 {
    0
}

pub fn local_offset_secs(seconds: u64) -> i64 {
    #[cfg(test)]
    if let Some(convert) = TEST_ZONE.get() {
        return convert(seconds);
    }
    const LIMIT: i64 = 26 * 3600;
    offset(seconds).clamp(-LIMIT, LIMIT)
}

/// The Gregorian calendar repeats every four centuries. Reduce to the dates
/// starting at the Unix epoch before asking chrono for month and day.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    const PERIOD: i64 = 146097;
    let epoch = chrono::DateTime::UNIX_EPOCH.date_naive();
    let anchor = epoch + chrono::Days::new(days.rem_euclid(PERIOD) as u64);
    let year = days.div_euclid(PERIOD) * 400 + i64::from(anchor.year());
    (year, anchor.month(), anchor.day())
}
fn hms(seconds: u32) -> (u32, u32, u32) {
    let minutes = seconds / 60;
    (minutes / 60, minutes % 60, seconds % 60)
}
pub fn iso_from_unix_secs(instant: u64) -> String {
    let (yyyy, mm, dd) = civil_from_days((instant / DAY) as i64);
    let (h, m, s) = hms((instant % DAY) as u32);
    format!("{yyyy:04}-{mm:02}-{dd:02}T{h:02}:{m:02}:{s:02}Z")
}
pub fn local_civil(instant: u64, zone: i64) -> Civil {
    let time = instant.min(i64::MAX as u64) as i64;
    let wall = time.saturating_add(zone);
    let date = wall.div_euclid(DAY as i64);
    let (y, m, d) = civil_from_days(date);
    (y, m, d, hms(wall.rem_euclid(DAY as i64) as u32), date)
}
pub fn local_now() -> Civil {
    let instant = now_unix();
    local_civil(instant, local_offset_secs(instant))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_covers_leap_days_and_extended_years() {
        for (when, want) in [
            (0, "1970-01-01T00:00:00Z"),
            (1, "1970-01-01T00:00:01Z"),
            (951782400, "2000-02-29T00:00:00Z"),
            (1735689599, "2024-12-31T23:59:59Z"),
            (1791208980, "2026-10-05T14:03:00Z"),
            (END_OF_YEAR_9999, "9999-12-31T23:59:59Z"),
            (END_OF_YEAR_9999 + 1, "10000-01-01T00:00:00Z"),
            (10000000000000, "318857-05-20T17:46:40Z"),
        ] {
            assert_eq!(iso_from_unix_secs(when), want);
        }
        for (days, ymd) in [
            (20734, (2026, 10, 8)),
            (95026602, (262144, 1, 1)),
            (99000000, (273022, 10, 18)),
            (-96465964, (-262145, 3, 1)),
            (-99000000, (-269083, 3, 17)),
        ] {
            assert_eq!(civil_from_days(days), ymd);
        }
        for low in [i64::MIN, -146098, -1, 0, 1, i64::MAX - 146097] {
            let (y, m, d) = civil_from_days(low);
            assert_eq!(civil_from_days(low + 146097), (y + 400, m, d));
        }
        assert_eq!(local_civil(0, -1), (1969, 12, 31, (23, 59, 59), -1));
    }

    #[test]
    fn pinned_save_time_uses_only_valid_epoch_seconds() {
        for (raw, want) in [("0", 0), (" 1791208980 ", 1791208980), ("253402300799", END_OF_YEAR_9999)] {
            assert_eq!(issue(Some(raw)), None);
            assert_eq!(
                pinned_or(
                    |key| {
                        assert_eq!(key, "SOURCE_DATE_EPOCH");
                        Some(raw.into())
                    },
                    || panic!("unexpected clock access")
                ),
                want
            );
        }
        for raw in [
            None,
            Some(""),
            Some("  "),
            Some("later"),
            Some("1e9"),
            Some("1791208980.5"),
            Some("-1"),
            Some("253402300800"),
            Some("9223372036854775807"),
            Some("99999999999999999999"),
        ] {
            let why = issue(raw);
            if let Some(text) = raw.filter(|v| !v.trim().is_empty()) {
                let message = why.unwrap();
                assert!(message.contains(&format!("{text:?}")) && message.contains("clock"));
            } else {
                assert!(why.is_none());
            }
            assert_eq!(pinned_or(|_| raw.map(String::from), || 33), 33);
        }
    }
}
