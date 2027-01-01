use std::collections::HashSet;
use std::io::{self, Write};
use std::path::Path;

use super::filter::apply_filter;
use super::merge::update_after_recipient_change;
use super::{CmdError, CmdResult, Session, Value, json, p};

#[derive(Clone, Copy)]
pub struct CsvLimits<Count = usize> {
    max_cells: Count,
    max_fields: Count,
    max_bytes: Count,
}

const MAX_RECORDS: usize = formats::sheet::MAX_ROWS;

impl<Count: Copy> CsvLimits<Count> {
    pub const fn new(max_fields: Count, max_cells: Count, max_bytes: Count) -> Self {
        Self { max_fields, max_cells, max_bytes }
    }
}

impl CsvLimits {
    /// Apply the same output size bounds to a list regardless of input format.
    const LIST: Self = Self::new(formats::sheet::MAX_COLS, 2_000_000, 64 * 1024 * 1024);

    fn permits_table(self, rows: usize, columns: usize) -> bool {
        rows.checked_mul(columns).is_some_and(|size| size <= self.max_cells)
    }

    fn recipient_table(self, rows: usize, columns: usize) -> Result<(), CmdError> {
        if rows > MAX_RECORDS {
            return Err(CmdError::Failed(format!("the recipient list can't have more than {MAX_RECORDS} records")));
        }
        if !self.permits_table(rows, columns) {
            return Err(CmdError::Failed(format!("the recipient list can't have more than {} cells", self.max_cells)));
        }
        Ok(())
    }
}

pub const RECIPIENT_LIMITS: CsvLimits = CsvLimits::LIST;
pub const MAX_FIELDS: usize = CsvLimits::LIST.max_fields;
pub const MAX_CELLS: usize = CsvLimits::LIST.max_cells;
pub const MAX_TEXT_BYTES: usize = CsvLimits::LIST.max_bytes;
const DELIMITED_EXTENSIONS: [&str; 3] = ["csv", "tsv", "txt"];
const SHEET_EXTENSIONS: &[&str] = formats::sheet::EXTENSIONS;
pub const RECIPIENT_EXTENSIONS: &[&str] = &{
    let mut formats = [""; DELIMITED_EXTENSIONS.len() + SHEET_EXTENSIONS.len()];
    let mut index = 0;
    while index < formats.len() {
        formats[index] =
            if index < DELIMITED_EXTENSIONS.len() { DELIMITED_EXTENSIONS[index] } else { SHEET_EXTENSIONS[index - DELIMITED_EXTENSIONS.len()] };
        index += 1;
    }
    formats
};
const MAX_SOURCE_BYTES: u64 = crate::io::MAX_READ_FILE;

fn fmt_bytes(bytes: usize) -> String {
    const MEBIBYTE: usize = 1024 * 1024;
    match bytes / MEBIBYTE {
        0 => format!("{bytes} bytes"),
        blocks => format!("{blocks} MB"),
    }
}

fn first_record(input: &str) -> &str {
    let discarded: usize = input.split_inclusive(['\n', '\r']).take_while(|line| line.trim().is_empty()).map(str::len).sum();
    &input[discarded..]
}

enum CsvQuote {
    Unquoted,
    Quoted,
}

fn delimiter(input: &str) -> u8 {
    let mut counts = [0usize; 3];
    let mut quote = CsvQuote::Unquoted;
    for byte in first_record(input).bytes() {
        match (&quote, byte) {
            (CsvQuote::Unquoted, b'"') => quote = CsvQuote::Quoted,
            (CsvQuote::Quoted, b'"') => quote = CsvQuote::Unquoted,
            (CsvQuote::Quoted, _) => {}
            (CsvQuote::Unquoted, byte) => match byte {
                b',' => counts[0] += 1,
                b';' => counts[1] += 1,
                b'\t' => counts[2] += 1,
                b'\r' | b'\n' => break,
                _ => {}
            },
        }
    }
    // Equal counts prefer tabs, then semicolons, including the single-column case.
    if counts[2] >= counts[1].max(counts[0]) {
        b'\t'
    } else if counts[1] >= counts[0] {
        b';'
    } else {
        b','
    }
}

struct CsvReader {
    budget: CsvLimits<usize>,
    text_available: usize,
    rows: Vec<Vec<String>>,
    row: Vec<String>,
    field: String,
    width: usize,
    populated: bool,
}

impl CsvReader {
    fn new(limits: CsvLimits) -> Self {
        Self { budget: limits, text_available: limits.max_bytes, rows: Vec::new(), row: Vec::new(), field: String::new(), width: 0, populated: false }
    }

    fn character(&mut self, scalar: char) -> Result<(), CmdError> {
        self.text_available = self
            .text_available
            .checked_sub(scalar.len_utf8())
            .ok_or_else(|| CmdError::Failed(format!("The CSV exceeds its limit of {} of text.", fmt_bytes(self.budget.max_bytes))))?;
        self.field.push(scalar);
        self.populated = true;
        Ok(())
    }

    fn column(&mut self) -> Result<(), CmdError> {
        if self.row.len() == self.budget.max_fields {
            return Err(CmdError::Failed(format!("Limit the CSV to {} columns.", self.budget.max_fields)));
        }
        self.row.push(std::mem::take(&mut self.field));
        Ok(())
    }

    fn record(&mut self) -> Result<(), CmdError> {
        self.column()?;
        if !self.populated {
            self.row.clear();
            return Ok(());
        }
        self.width = self.width.max(self.row.len());
        let count = self.rows.len() + 1;
        if !self.budget.permits_table(count, self.width) {
            return Err(CmdError::Failed(format!(
                "Limit the CSV to {} cells, measured as the number of records times the widest record.",
                self.budget.max_cells
            )));
        }
        if count > MAX_RECORDS + 1 {
            return Err(CmdError::Failed(format!("the CSV can't have more than {MAX_RECORDS} records plus a header")));
        }
        self.rows.push(std::mem::take(&mut self.row));
        self.populated = false;
        Ok(())
    }
}

/// Read quoted CSV, TSV or semicolon-separated text within the given shape and text budgets.
/// The first complete, nonblank record determines the delimiter.
pub fn parse_csv(input: &str, limits: &CsvLimits) -> Result<Vec<Vec<String>>, CmdError> {
    let separator = char::from(delimiter(input));
    let mut reader = CsvReader::new(*limits);
    let mut input = input.chars().peekable();
    let mut quote = CsvQuote::Unquoted;
    while let Some(scalar) = input.next() {
        match (&quote, scalar) {
            (CsvQuote::Quoted, '"') if input.next_if_eq(&'"').is_some() => reader.character('"')?,
            (CsvQuote::Quoted, '"') => quote = CsvQuote::Unquoted,
            (CsvQuote::Quoted, scalar) => reader.character(scalar)?,
            (CsvQuote::Unquoted, '"') => quote = CsvQuote::Quoted,
            (CsvQuote::Unquoted, '\r' | '\n') => {
                if scalar == '\r' {
                    input.next_if_eq(&'\n');
                }
                reader.record()?;
            }
            (CsvQuote::Unquoted, scalar) if scalar == separator => reader.column()?,
            (CsvQuote::Unquoted, scalar) => reader.character(scalar)?,
        }
    }
    reader.record()?;
    Ok(reader.rows)
}

pub(super) fn cell(value: &Value) -> String {
    plain_cell(value).map_or_else(|| value.to_string(), str::to_owned)
}

fn plain_cell(value: &Value) -> Option<&str> {
    if value.is_null() {
        return Some("");
    }
    value.as_str()
}

fn too_much_text() -> CmdError {
    CmdError::Failed(format!("the recipient list can't have more than {} of text", fmt_bytes(MAX_TEXT_BYTES)))
}

fn json_cell_depth(value: &Value, remaining: usize) -> bool {
    match value {
        Value::Array(children) => remaining > 0 && children.iter().all(|child| json_cell_depth(child, remaining - 1)),
        Value::Object(children) => remaining > 0 && children.values().all(|child| json_cell_depth(child, remaining - 1)),
        _ => true,
    }
}

/// Bound both the emitted text and the allocation while serializing a cell.
struct CellBuffer {
    value: Vec<u8>,
    quota: usize,
}

impl Write for CellBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let end = self
            .value
            .len()
            .checked_add(bytes.len())
            .filter(|&end| end <= self.quota)
            .ok_or_else(|| io::Error::other("recipient text budget exhausted"))?;
        if end > self.value.capacity() {
            let capacity = self.value.capacity().saturating_mul(2).max(8).max(end).min(self.quota);
            self.value.try_reserve_exact(capacity - self.value.len()).map_err(io::Error::other)?;
        }
        self.value.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn budgeted_cell(value: &Value, remaining: &mut usize, trim: bool) -> Result<String, CmdError> {
    let bounded = |text: &str| {
        if text.len() > *remaining { Err(too_much_text()) } else { Ok(text.to_owned()) }
    };
    let output = match value {
        Value::Null | Value::String(_) => {
            let text = plain_cell(value).unwrap_or_default();
            bounded(if trim { text.trim() } else { text })?
        }
        Value::Bool(value) => bounded(if *value { "true" } else { "false" })?,
        Value::Number(value) => {
            let text = value.to_string();
            if text.len() > *remaining {
                return Err(too_much_text());
            }
            text
        }
        _ => {
            if !json_cell_depth(value, 32) {
                return Err(CmdError::Failed("a recipient cell contains too many nested values".into()));
            }
            let mut output = CellBuffer { value: Vec::new(), quota: *remaining };
            serde_json::to_writer(&mut output, value).map_err(|_| too_much_text())?;
            String::from_utf8(output.value).map_err(|error| CmdError::Failed(error.to_string()))?
        }
    };
    *remaining -= output.len();
    Ok(output)
}

#[test]
fn json_cell_cannot_spend_more_than_its_remaining_quota() {
    let cell = json!({"nested":[false,-11,"é"]});
    let expected = cell.to_string();
    let mut exact = expected.len();
    assert_eq!(budgeted_cell(&cell, &mut exact, false).unwrap(), expected);
    assert_eq!(exact, 0);
    let mut short = expected.len() - 1;
    assert!(budgeted_cell(&cell, &mut short, false).is_err());
    assert_eq!(short, expected.len() - 1);
}

#[test]
fn sparse_workbook_padding_is_charged_before_allocating_cells() {
    let mut rows = vec![vec!["value".to_owned()]; (MAX_CELLS / MAX_FIELDS) + 1];
    rows.insert(0, vec!["column".to_owned(); MAX_FIELDS]);
    let result = RecipientTable::rows(rows, true);
    assert!(matches!(result, Err(CmdError::Failed(reason)) if reason.contains("cells")));
}

struct RecipientTable {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl RecipientTable {
    fn json(fields: Option<&Vec<Value>>, rows: &[Value]) -> Result<Self, CmdError> {
        CsvLimits::LIST.recipient_table(rows.len(), 0)?;
        let mut remaining = MAX_TEXT_BYTES;
        let headers = if let Some(fields) = fields {
            check_width(fields.len())?;
            fields.iter().map(|field| budgeted_cell(field, &mut remaining, true)).collect::<Result<_, _>>()?
        } else {
            let mut names = Vec::new();
            let mut seen = HashSet::new();
            for row in rows {
                match row {
                    Value::Array(_) => return Err(CmdError::Params("Name the columns in `fields` when `rows` contains arrays.".into())),
                    Value::Object(record) => {
                        for key in record.keys().filter(|&key| seen.insert(key.as_str())) {
                            check_width(names.len() + 1)?;
                            remaining = remaining.checked_sub(key.len()).ok_or_else(too_much_text)?;
                            names.push(key.clone());
                        }
                    }
                    _ => {}
                }
            }
            names
        };
        let records = rows.iter().filter(|row| row.is_object() || row.is_array()).count();
        CsvLimits::LIST.recipient_table(records, headers.len())?;
        let mut data = Vec::with_capacity(records);
        for row in rows.iter().filter(|row| row.is_object() || row.is_array()) {
            let values = headers.iter().enumerate().map(|(index, key)| {
                let field = match row {
                    Value::Object(object) => object.get(key),
                    Value::Array(array) => array.get(index),
                    _ => None,
                };
                field.map_or_else(|| Ok(String::new()), |value| budgeted_cell(value, &mut remaining, false))
            });
            data.push(values.collect::<Result<_, _>>()?);
        }
        Ok(Self { headers, rows: data })
    }

    fn rows(rows: Vec<Vec<String>>, has_headers: bool) -> Result<Self, CmdError> {
        if rows.is_empty() {
            return Err(CmdError::Failed("Add recipients to the list first.".into()));
        }
        let width = rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_FIELDS);
        let mut rows = rows.into_iter();
        let headers = if has_headers {
            let first = rows.next().unwrap_or_default();
            formats::sheet::field_names(&first[..first.len().min(MAX_FIELDS)])
        } else {
            (1..=width).map(|column| format!("Column {column}")).collect::<Vec<_>>()
        };
        // A sparse workbook can fit the reader's budget, then exceed the
        // recipient budget when every row gains the full header width.
        CsvLimits::LIST.recipient_table(rows.len(), headers.len())?;
        let rows = rows
            .map(|mut row| {
                row.resize_with(headers.len(), String::new);
                row
            })
            .collect();
        Ok(Self { headers, rows })
    }

    fn text(text: &str, headers: bool) -> Result<Self, CmdError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let data = if headers { first_record(text) } else { text };
        Self::rows(parse_csv(data, &RECIPIENT_LIMITS)?, headers)
    }

    fn install(self, s: &mut Session, keep_filter: bool) {
        let merge = &mut s.merge;
        merge.headers = self.headers;
        merge.source = self.rows;
        if keep_filter {
            apply_filter(s);
        } else {
            merge.rows.clone_from(&merge.source);
            merge.filter.clear();
            merge.sort.clear();
            merge.record = 0;
            merge.preview &= !merge.rows.is_empty();
            update_after_recipient_change(s);
        }
    }
}

fn check_width(count: usize) -> Result<(), CmdError> {
    if count > MAX_FIELDS {
        return Err(CmdError::Failed(format!("the recipient list can't have more than {MAX_FIELDS} columns")));
    }
    Ok(())
}

pub(super) fn edit(s: &mut Session, v: &Value) -> CmdResult {
    let Some(rows) = v.get("rows").and_then(Value::as_array) else {
        return Ok(json!({
            "headers": s.merge.headers, "rows": s.merge.source, "records": s.merge.rows.len(),
            "rules": super::filter::rules_json(&s.merge), "sort": super::filter::sort_json(&s.merge),
        }));
    };
    RecipientTable::json(v.get("fields").and_then(Value::as_array), rows)?.install(s, true);
    Ok(json!({"fields": s.merge.headers, "records": s.merge.rows.len(), "of": s.merge.source.len()}))
}

pub(super) fn recipients(s: &mut Session, v: &Value) -> CmdResult {
    let headers = p::bool(v, "headers").unwrap_or(true);
    let (table, sheet) = if let Some(rows) = v.get("rows").and_then(Value::as_array) {
        (RecipientTable::json(v.get("fields").and_then(Value::as_array), rows)?, None)
    } else if let Some(text) = p::str(v, "csv") {
        (RecipientTable::text(text, headers)?, None)
    } else {
        let bytes = source_bytes(v)?;
        let spreadsheet_name = p::str(v, "path").is_some_and(is_spreadsheet_name);
        if formats::sheet::detect(&bytes).is_some() || (spreadsheet_name && !formats::txt::is_text(&bytes)) {
            match workbook(&bytes, v.get("sheet"))? {
                WorkbookSelection::Choose(names) => return Ok(json!({"sheets": names, "chooseSheet": true})),
                WorkbookSelection::Open { chosen, rows } => (RecipientTable::rows(rows, headers)?, chosen),
            }
        } else {
            let text = decode(&bytes, v)?;
            if spreadsheet_name {
                check_disguised_sheet(&text)?;
            }
            (RecipientTable::text(&text, headers)?, None)
        }
    };
    table.install(s, false);
    let mut status = json!({"fields": s.merge.headers, "records": s.merge.rows.len()});
    if let Some(sheet) = sheet {
        status["sheet"] = json!(sheet);
    }
    Ok(status)
}

fn source_bytes(params: &Value) -> Result<Vec<u8>, CmdError> {
    if let Some(encoded) = p::str(params, "data") {
        let encoded = encoded.trim();
        if (encoded.len() as u64) > MAX_SOURCE_BYTES.div_ceil(3) * 4 {
            return Err(CmdError::Failed("the recipient file exceeds the size limit".into()));
        }
        let bytes = crate::cmd::insert::base64_decode(encoded).ok_or_else(|| CmdError::Params("Supply valid base64 in `data`.".into()))?;
        if bytes.len() as u64 > MAX_SOURCE_BYTES {
            return Err(CmdError::Failed("the recipient file exceeds the size limit".into()));
        }
        return Ok(bytes);
    }
    let path = p::str(params, "path").ok_or_else(|| CmdError::Params("Supply recipient data via `csv`, `path`, `data` or `rows`.".into()))?;
    crate::io::read_file_capped(path, MAX_SOURCE_BYTES, "recipient file").map_err(CmdError::Failed)
}

pub fn is_spreadsheet_name(name: &str) -> bool {
    Path::new(name).extension().and_then(std::ffi::OsStr::to_str).is_some_and(formats::sheet::is_extension)
}

fn decode(bytes: &[u8], params: &Value) -> Result<String, CmdError> {
    match p::str(params, "encoding").unwrap_or_default().trim() {
        "" => Ok(crate::io::decode_text(bytes)),
        label => formats::txt::decode_as(bytes, label).ok_or_else(|| CmdError::Params(format!("The encoding `{label}` is not supported."))),
    }
}

fn check_disguised_sheet(text: &str) -> Result<(), CmdError> {
    let text = text.trim_start().trim_start_matches('\u{feff}');
    let format = if text.starts_with("<?xml") {
        "an XML spreadsheet"
    } else if text.starts_with('<') {
        "a web page (HTML)"
    } else {
        return Ok(());
    };
    Err(CmdError::Failed(format!(
        "this spreadsheet file is {format}, not a workbook; open it in a spreadsheet program, save it as .xlsx or .csv and select it again"
    )))
}

enum WorkbookSelection {
    Choose(Vec<String>),
    Open { chosen: Option<String>, rows: Vec<Vec<String>> },
}

fn workbook(bytes: &[u8], sheet: Option<&Value>) -> Result<WorkbookSelection, CmdError> {
    use formats::sheet::{Pick, read_rows, sheet_names};
    let pick = match sheet {
        Some(Value::String(name)) => Pick::Name(name),
        None | Some(Value::Null) => {
            let names = sheet_names(bytes).map_err(CmdError::Failed)?;
            if names.len() > 1 {
                return Ok(WorkbookSelection::Choose(names));
            }
            Pick::Index(0)
        }
        Some(value) => {
            let index = value
                .as_u64()
                .and_then(|index| index.checked_sub(1))
                .ok_or_else(|| CmdError::Params("Give a sheet name or supply a positive integer for `sheet`, starting at 1.".into()))?;
            Pick::from(index)
        }
    };
    let (names, rows) = read_rows(bytes, pick).map_err(CmdError::Failed)?;
    let chosen = match pick {
        Pick::Index(index) => names.get(index).cloned(),
        Pick::Exact(name) => names.iter().find(|candidate| candidate.as_str() == name).cloned(),
        Pick::Name(name) => names
            .iter()
            .find(|candidate| candidate.as_str() == name)
            .or_else(|| names.iter().find(|candidate| candidate.eq_ignore_ascii_case(name.trim())))
            .cloned(),
    };
    Ok(WorkbookSelection::Open { chosen, rows })
}
