//! Read saved spreadsheet values for recipient lists. The readers only load
//! the selected sheet and never evaluate formulas, macros or external links.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};
use zip::ZipArchive;

mod ods;
#[cfg(test)]
mod tests;
mod xls;
mod xlsx;
#[cfg(feature = "test-support")]
pub use xls::xls_fixture;

pub const EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xls", "ods"];

pub fn is_extension(extension: &str) -> bool {
    let suffix = extension.trim_start_matches('.');
    EXTENSIONS.iter().any(|format| suffix.eq_ignore_ascii_case(format))
}

pub const MAX_COLS: usize = 1000;
pub const MAX_ROWS: usize = 100_000;
pub const MAX_CELL_CHARS: usize = 32_767;
const MAX_OUTPUT_CELLS: usize = 2_000_000;
const MAX_OUTPUT_TEXT_BYTES: usize = 64 << 20;
const PART_BYTES: u64 = 128 << 20;
const BOOK_BYTES: u64 = 256 << 20;
pub type NumberedRows = BTreeMap<u32, Vec<String>>;
type Content = (Vec<String>, NumberedRows);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Kind {
    Xlsx,
    Xls,
    Ods,
}

#[derive(Debug, Copy, Clone)]
pub enum Pick<'a, Position = usize> {
    /// Require exact spelling even if another tab differs only in case.
    Exact(&'a str),
    Index(Position),
    Name(&'a str),
}

impl<'a> From<u64> for Pick<'a> {
    fn from(position: u64) -> Self {
        Pick::Index(position).native()
    }
}

impl<'a> Pick<'a, u64> {
    /// A workbook index that exceeds the host address space must never
    /// wrap to an existing sheet.
    pub fn native(self) -> Pick<'a> {
        match self {
            Self::Index(index) => Pick::Index(usize::try_from(index).unwrap_or(usize::MAX)),
            Self::Name(name) => Pick::Name(name),
            Self::Exact(name) => Pick::Exact(name),
        }
    }
}

fn resolve(tabs: &[String], pick: Pick<'_>) -> Result<usize, String> {
    let requested = match pick {
        Pick::Index(index) => return tabs.get(index).map(|_| index).ok_or_else(|| String::from("no such sheet")),
        Pick::Name(name) => name,
        Pick::Exact(name) => return tabs.iter().position(|tab| tab == name).ok_or_else(|| format!("no sheet named `{name}`")),
    };
    let mut candidates = tabs.iter().enumerate().filter(|(_, name)| name.eq_ignore_ascii_case(requested));
    let (index, first) = candidates.next().ok_or_else(|| format!("no sheet named `{requested}`"))?;
    if first == requested {
        return Ok(index);
    }
    Ok(candidates.find(|(_, name)| *name == requested).map_or(index, |(id, _)| id))
}

#[test]
fn sheet_selection_checks_indices_and_prefers_exact_names() {
    let names = [String::from("DATA"), String::from("Data")];
    assert_eq!(resolve(&names, Pick::Exact("Data")), Ok(1));
    assert!(resolve(&names, Pick::Exact("dATa")).is_err());
    assert_eq!(resolve(&names, Pick::Name("Data")), Ok(1));
    assert_eq!(resolve(&names, Pick::Name("data")), Ok(0));
    assert!(resolve(&names, Pick::from(u64::MAX)).is_err());
}

struct Archive<'a> {
    package: ZipArchive<Cursor<&'a [u8]>>,
    remaining: u64,
    names: HashMap<String, usize>,
}

impl<'a> Archive<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, String> {
        let package = archive::open_zip(bytes, 65_536).map_err(|e| e.to_string())?;
        let mut names = HashMap::with_capacity(package.len());
        let mut budget = 8usize << 20;
        for (i, name) in package.file_names().enumerate() {
            let name = name.map_err(|e| e.to_string())?;
            budget = budget.checked_sub(name.len()).ok_or("Workbook part names are too large")?;
            if names.insert(name.to_ascii_lowercase(), i).is_some() {
                return Err("Ambiguous workbook part name".into());
            }
        }
        Ok(Self { package, remaining: BOOK_BYTES, names })
    }
    fn has(&self, name: &str) -> bool {
        self.names.contains_key(&name.to_ascii_lowercase())
    }
    fn part(&mut self, name: &str) -> Result<Vec<u8>, String> {
        let index = *self.names.get(&name.to_ascii_lowercase()).ok_or("Missing workbook part")?;
        let file = self.package.by_index(index).map_err(|e| e.to_string())?;
        let expected = file.size();
        let limit = self.remaining.min(PART_BYTES);
        if expected > limit || file.is_dir() || file.encrypted() {
            return Err("Invalid or oversized workbook part".into());
        }
        let mut content = Vec::with_capacity(expected.min(65536) as usize);
        file.take(expected + 1).read_to_end(&mut content).map_err(|e| e.to_string())?;
        if content.len() as u64 != expected {
            return Err("Incorrect workbook part length".into());
        }
        self.remaining -= expected;
        Ok(content)
    }
}

fn open_zip(bytes: &[u8], pick: Option<Pick<'_>>) -> Result<(Kind, Content), String> {
    let mut book = Archive::open(bytes)?;
    if book.has("content.xml") && !book.has("xl/workbook.xml") {
        return ods::read(&book.part("content.xml")?, pick).map(|data| (Kind::Ods, data));
    }
    xlsx::read(&mut book, pick).map(|data| (Kind::Xlsx, data))
}
pub fn detect(bytes: &[u8]) -> Option<Kind> {
    if bytes.starts_with(b"PK") { open_zip(bytes, None).ok().map(|(format, _)| format) } else { xls::contains_book(bytes).then_some(Kind::Xls) }
}
fn load(bytes: &[u8], choice: Option<Pick<'_>>) -> Result<Content, String> {
    if bytes.starts_with(b"PK") { open_zip(bytes, choice).map(|(_, contents)| contents) } else { xls::read(bytes, choice) }
}
pub fn sheet_names(bytes: &[u8]) -> Result<Vec<String>, String> {
    load(bytes, None).map(|(tabs, _)| tabs)
}
pub fn read_rows(bytes: &[u8], pick: Pick<'_>) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    read_numbered_rows(bytes, pick).map(|(names, rows)| (names, rows.into_values().collect()))
}

/// Populated rows keyed by zero-based source row, preserving sparse positions.
pub fn read_numbered_rows(bytes: &[u8], pick: Pick<'_>) -> Result<Content, String> {
    load(bytes, Some(pick))
}

pub fn field_names(row: &[String]) -> Vec<String> {
    let mut result = Vec::with_capacity(row.len());
    let mut used = HashSet::with_capacity(row.len());
    let mut counters = HashMap::new();
    for (idx, raw) in row.iter().enumerate() {
        let mut name = raw.trim().to_string();
        if name.is_empty() {
            name = format!("Column {}", idx + 1);
        }
        let folded = name.to_ascii_lowercase();
        if !used.insert(folded.clone()) {
            let next = counters.entry(folded.clone()).or_insert(2usize);
            while !used.insert(format!("{folded} {next}")) {
                *next += 1;
            }
            name.push(' ');
            name.push_str(&next.to_string());
            *next += 1;
        }
        result.push(name);
    }
    result
}

fn number(n: f64) -> String {
    if !n.is_finite() {
        String::new()
    } else if n.fract() == 0. && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// Only populated rows need storage. Account for column gaps when accepting
/// a value so conversion to a rectangular row never needs a second copy.
#[derive(Default)]
struct SparseRows {
    data: BTreeMap<u32, Vec<String>>,
    cells: usize,
    bytes: usize,
}
impl SparseRows {
    fn push(&mut self, row: u32, col: u32, display: impl FnOnce() -> String) -> Result<(), String> {
        let i = col as usize;
        if row as usize >= MAX_ROWS || i >= MAX_COLS {
            return Ok(());
        }
        let mut value = display();
        if value.is_empty() {
            return Ok(());
        }
        if value.len() > MAX_CELL_CHARS
            && let Some((end, _)) = value.char_indices().nth(MAX_CELL_CHARS)
        {
            value.truncate(end);
        }
        if value.capacity() > value.len().saturating_mul(2) {
            value.shrink_to_fit();
        }
        let line = self.data.entry(row).or_default();
        let extra = (i + 1).saturating_sub(line.len());
        if self.cells + extra > MAX_OUTPUT_CELLS {
            return Err("spreadsheet recipients exceed the cell limit".into());
        }
        let live = self.bytes - line.get(i).map_or(0, String::len) + value.len();
        if live > MAX_OUTPUT_TEXT_BYTES {
            return Err("spreadsheet recipients exceed the text limit".into());
        }
        if extra != 0 {
            line.resize_with(i + 1, String::new);
            self.cells += extra;
        }
        line[i] = value;
        self.bytes = live;
        Ok(())
    }
}

#[test]
fn count_gaps_overwrites_and_ignored_columns_before_allocating() {
    let mut table = SparseRows::default();
    let last = MAX_COLS as u32 - 1;
    let count = (MAX_OUTPUT_CELLS / MAX_COLS) as u32;
    for i in 0..count {
        table.push(i, last, || "long text".to_string()).unwrap();
        table.push(i, last, || "x".to_string()).unwrap();
    }
    assert_eq!(table.bytes, count as usize);
    assert_eq!(table.cells, MAX_OUTPUT_CELLS);
    assert!(table.push(count, last, || "y".to_string()).is_err());
    let mut decoded = false;
    table
        .push(count, last + 1, || {
            decoded = true;
            String::new()
        })
        .unwrap();
    assert!(!decoded, "columns outside the import range must skip text decoding");
    assert_eq!((table.bytes, table.cells), (count as usize, MAX_OUTPUT_CELLS));
}

fn iso_datetime(value: &str) -> Option<String> {
    use chrono::{Datelike, NaiveDate, NaiveTime};
    let value = value.trim();
    let (date, time) = match value.split_once('T') {
        Some((date, time)) => (date, Some(clock(time)?)),
        None => (without_zone(value, true)?, None),
    };
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let mut result = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
    if let Some((time, fraction)) = time
        && (time != NaiveTime::MIN || !fraction.is_empty())
    {
        result.push(' ');
        result.push_str(&show_clock(time, fraction));
    }
    Some(result)
}

fn without_zone(value: &str, date: bool) -> Option<&str> {
    if let Some(utc) = value.strip_suffix('Z') {
        return Some(utc);
    }
    let at = value.len().saturating_sub(6);
    let Some((head, zone)) = value.split_at_checked(at) else { return Some(value) };
    if zone.starts_with(['+', '-']) && (!date || zone.contains(':')) {
        let offset = zone.as_bytes();
        if offset.len() != 6 || offset[3] != b':' || !offset[1..3].iter().chain(&offset[4..]).all(u8::is_ascii_digit) {
            return None;
        }
        let hours = (offset[1] - b'0') * 10 + (offset[2] - b'0');
        let minutes = (offset[4] - b'0') * 10 + (offset[5] - b'0');
        if hours > 14 || minutes > 59 || (hours == 14 && minutes != 0) {
            return None;
        }
        return Some(head);
    }
    Some(value)
}

fn clock(value: &str) -> Option<(chrono::NaiveTime, &str)> {
    use chrono::{NaiveTime, Timelike};

    let value = without_zone(value, false)?;
    let (whole, fraction) = match value.split_once('.') {
        Some((whole, fraction)) if !fraction.is_empty() && fraction.bytes().all(|c| c.is_ascii_digit()) => (whole, Some(fraction)),
        Some(_) => return None,
        None => (value, None),
    };
    let time = NaiveTime::parse_from_str(whole, "%H:%M:%S")
        .ok()
        .or_else(|| fraction.is_none().then(|| NaiveTime::parse_from_str(whole, "%H:%M").ok()).flatten())?;
    if time.nanosecond() != 0 {
        return None;
    }
    Some((time, fraction.unwrap_or_default().trim_end_matches('0')))
}

fn show_clock(time: chrono::NaiveTime, fraction: &str) -> String {
    use chrono::Timelike;

    let mut result = time.format(if time.second() == 0 && fraction.is_empty() { "%H:%M" } else { "%H:%M:%S" }).to_string();
    if !fraction.is_empty() {
        result.push('.');
        result.push_str(fraction);
    }
    result
}

fn numeric_unit(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn iso_time(value: &str) -> Option<String> {
    let value = value.trim();
    let (sign, duration) = value.strip_prefix('-').map_or(("", value), |rest| ("-", rest));
    let Some(duration) = duration.strip_prefix('P') else {
        let (time, fraction) = clock(value)?;
        return Some(show_clock(time, fraction));
    };
    let (days, clock) = duration.split_once('T').map_or((duration, None), |(days, clock)| (days, Some(clock)));
    let days = match days.strip_suffix('D') {
        Some(days) => days.parse::<u64>().ok()?,
        None if days.is_empty() && clock.is_some() => 0,
        None => return None,
    };
    let mut units = [0u64; 3];
    let mut fraction = "";
    if let Some(mut group) = clock {
        if group.is_empty() {
            return None;
        }
        let mut next = 0;
        while !group.is_empty() {
            let at = group.find(['H', 'M', 'S'])?;
            let (number, suffix) = group.split_at(at);
            let unit = match suffix.as_bytes().first()? {
                b'H' => 0,
                b'M' => 1,
                b'S' => 2,
                _ => return None,
            };
            if unit < next {
                return None;
            }
            next = unit + 1;
            let mut whole = number;
            if unit == 2
                && let Some((digits, decimal)) = number.split_once('.')
            {
                if decimal.is_empty() || !decimal.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                whole = digits;
                fraction = decimal.trim_end_matches('0');
            }
            units[unit] = numeric_unit(whole)?;
            group = &suffix[1..];
        }
    }

    let minutes = units[1].checked_add(units[2] / 60)?;
    let hour = days.checked_mul(24)?.checked_add(units[0])?.checked_add(minutes / 60)?;
    let minute = minutes % 60;
    let second = units[2] % 60;
    let sign = if hour == 0 && minute == 0 && second == 0 && fraction.is_empty() { "" } else { sign };
    Some(if !fraction.is_empty() {
        format!("{sign}{hour:02}:{minute:02}:{second:02}.{fraction}")
    } else if second != 0 {
        format!("{sign}{hour:02}:{minute:02}:{second:02}")
    } else {
        format!("{sign}{hour:02}:{minute:02}")
    })
}
