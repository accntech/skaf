use chrono::{Datelike, Days, NaiveDate};

use super::options::PdfOptions;
use super::{DateTime, Document, Metadata};

type Civil = (i64, u8, u8, u8, u8, u8);

/// Resolve document properties once so the PDF catalog can opt into title display.
pub(crate) fn metadata(doc: &Document, opts: &PdfOptions) -> (Metadata, bool) {
    let core = &doc.core;
    let name = skaf_docs_model::APPLICATION_NAME;
    let title = opts.title.as_deref().unwrap_or(&core.title);
    let title_for_viewer = present(title);
    let mut record = Metadata::new().creator(name.to_owned()).producer(name.to_owned());
    if title_for_viewer {
        record = record.title(title.to_owned());
    }
    let author = opts.author.as_deref().or_else(|| (!doc.settings.remove_personal_info).then_some(core.creator.as_str()));
    if let Some(name) = author.filter(|name| present(name)) {
        record = record.authors(vec![name.to_owned()]);
    }
    if let Some(description) = [&core.subject, &core.description].into_iter().find(|value| present(value)) {
        record = record.description(description.clone());
    }
    let keywords = core.keywords.split([',', ';']).map(str::trim).filter(|part| !part.is_empty()).map(str::to_owned).collect();
    record = record.keywords(keywords);
    if let Some(created) = parse_iso(&core.created).or_else(|| unix_seconds_now().map(civil)) {
        record = record.creation_date(pdf_date(created));
    }
    if let Some(language) = doc.styles.default_chr.lang.as_ref().filter(|code| !code.is_empty() && code.is_ascii()) {
        record = record.language(language.clone());
    }
    (record, title_for_viewer)
}

fn present(value: &str) -> bool {
    !value.trim().is_empty()
}

fn pdf_date((year, month, day, hour, min, sec): Civil) -> DateTime {
    DateTime::new(year.clamp(0, 9999) as u16).month(month).day(day).hour(hour).minute(min).second(sec).utc_offset_hour(0).utc_offset_minute(0)
}

/// Test the writer's creation-date acceptance before substituting a deterministic fallback.
pub fn reads_as_date(s: &str) -> bool {
    parse_iso(s).is_some()
}

/// Import the civil fields that office document properties supply. Optional clock fields
/// default to zero, and offset suffixes are outside the fixed-width fields.
pub(crate) fn parse_iso(s: &str) -> Option<Civil> {
    let value = s.trim();
    let field = |start, width| value.get(start..start + width)?.parse::<i64>().ok();
    let year = field(0, 4)?;
    let month = field(5, 2)?;
    let day = field(8, 2)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let clock = |at, max| field(at, 2).unwrap_or(0).clamp(0, max) as u8;
    Some((year, month as u8, day as u8, clock(11, 23), clock(14, 59), clock(17, 59)))
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn unix_seconds_now() -> Option<i64> {
    let since_epoch = std::time::UNIX_EPOCH.elapsed().ok()?;
    i64::try_from(since_epoch.as_secs()).ok()
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn unix_seconds_now() -> Option<i64> {
    let instant = js_sys::Date::now();
    (instant.is_finite() && instant > 0.0).then_some((instant / 1000.0) as i64)
}

/// A Gregorian cycle gives calendar fields for every i64 Unix timestamp, including
/// dates outside chrono's representable year range.
pub(crate) fn civil(timestamp: i64) -> Civil {
    const DAY: i64 = 24 * 60 * 60;
    const CYCLE: i64 = 146_097;
    let days = timestamp.div_euclid(DAY);
    let clock = timestamp.rem_euclid(DAY);
    let cycles = days.div_euclid(CYCLE);
    let within_cycle = days.rem_euclid(CYCLE) as u64;
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1);
    let date = epoch.and_then(|epoch| epoch.checked_add_days(Days::new(within_cycle)));
    let (year, month, day) = date.map_or((1970, 1, 1), |date| (i64::from(date.year()), date.month() as u8, date.day() as u8));
    // Even i64::MAX seconds represent fewer than 300 billion years.
    (year + cycles * 400, month, day, (clock / 3600) as u8, (clock % 3600 / 60) as u8, (clock % 60) as u8)
}
