//! Skaf form data and comment interchange.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};
use forms::{FieldKind, FieldValue};

mod appearance;
mod common;
mod fdf;
mod wire;
mod xfdf;

#[cfg(test)]
use common::{MAX_DEPTH, MAX_XML_DEPTH, arr, nums_of, parse_hex, text_of, xml_nesting_depth};
use common::{check_form_xml_depth, el_text, esc, parse_form_xml, xml_name};
pub use fdf::export_fdf;
use fdf::{ImportBudget, fdf_body, import_fdf, walk_fdf};
#[cfg(test)]
use fdf::{MAX_FDF_BYTES, MAX_FDF_OBJECTS};
use wire::SUBTYPES;
pub use wire::is_xfdf_comments;
#[cfg(test)]
use xfdf::{LOCKED, find_by_name};
pub use xfdf::{Outline, comment_count, comment_outlines, comment_pages, comments_bounds, export_xfdf, export_xfdf_comments, import_comments};
use xfdf::{apply_values, import_xfdf};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_format;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum DataError {
    #[error("this file isn't XFDF, FDF, XML or text form data")]
    UnknownFormat,
    #[error("the file can't be read: {0}")]
    Malformed(String),
    #[error("nothing in the file matches this document")]
    NothingImported,
    /// Every value the file gave for this document's fields was refused ([`Report::rejected`]):
    /// the names, as the caller wants them said.
    #[error("the form refused every value in the file, so nothing was imported: {0}")]
    Refused(String),
    #[error("FDF export exceeds the {0} limit; no data was exported")]
    ExportLimit(&'static str),
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
}

/// What export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xfdf,
    Fdf,
    Xml,
    Csv,
    Txt,
    /// An XFA form's data as an XML Data Package (the engine writes it; for a form without
    /// XFA packets it is the XML format).
    Xdp,
}

impl Format {
    pub fn from_extension(ext: &str) -> Option<Format> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "xfdf" => Format::Xfdf,
            "fdf" => Format::Fdf,
            "xml" => Format::Xml,
            "xdp" => Format::Xdp,
            "csv" => Format::Csv,
            "txt" | "tab" | "tsv" => Format::Txt,
            _ => return None,
        })
    }
}

/// What import did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub comments: usize,
    pub fields: usize,
    /// Field values the form refused (format, validation, unknown options).
    pub rejected: Vec<String>,
    /// What the import left out of a comment it did import, each as "name: why" (an appearance
    /// it could not read: the comment is drawn from its other entries instead).
    pub skipped: Vec<String>,
    /// Comments whose action (/A or /AA) was not imported: an action can run code or open a file,
    /// so none is carried in. The comment itself is imported; each entry is its name.
    pub actions_dropped: Vec<String>,
}

type Values = Vec<(String, Vec<String>)>;

fn field_data(doc: &Document) -> impl Iterator<Item = (String, Vec<String>)> {
    forms::fields(doc).into_iter().filter_map(|field| {
        let values = match field.kind {
            FieldKind::PushButton | FieldKind::Signature => return None,
            FieldKind::CheckBox | FieldKind::Radio if field.value.is_empty() => vec![String::from("Off")],
            _ => field.export_values(),
        };
        Some((field.name, values))
    })
}

/// Export tabular field names and values, escaping spreadsheet formulas on write.
pub fn export_data(doc: &Document, format: Format) -> String {
    if matches!(format, Format::Xml | Format::Xdp) {
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fields xmlns:xfdf=\"http://ns.adobe.com/xfdf-transition/\">\n");
        for (name, values) in field_data(doc) {
            let tag = xml_name(&name);
            let _ = write!(xml, "<{tag}");
            if tag != name {
                let _ = write!(xml, " xfdf:original=\"{}\"", esc(&name));
            }
            let _ = writeln!(xml, ">{}</{tag}>", esc(&values.join(", ")));
        }
        xml.push_str("</fields>\n");
        return xml;
    }

    let csv = format == Format::Csv;
    let separator = if csv { ',' } else { '\t' };
    let mut names = String::new();
    let mut data = String::new();
    for (i, (name, values)) in field_data(doc).enumerate() {
        if i != 0 {
            names.push(separator);
            data.push(separator);
        }
        cell(&mut names, &name, csv, true);
        cell(&mut data, &values.join(", "), csv, true);
    }
    names.push('\n');
    names.push_str(&data);
    names.push('\n');
    names
}

fn pdf_document(bytes: &[u8]) -> Result<Document, DataError> {
    Document::open(std::sync::Arc::new(bytes.to_vec())).map_err(|error| DataError::Malformed(error.to_string()))
}

/// Read FDF, XFDF or PDF form values without opening an editor session.
pub fn data_values(bytes: &[u8]) -> Result<Values, DataError> {
    if bytes.starts_with(b"%FDF") {
        if bytes.len() > fdf::MAX_FDF_BYTES {
            return Err(DataError::Malformed("FDF exceeds 64 MiB".into()));
        }
        let source = pdf_document(bytes)?;
        let root = fdf_body(&source)?;
        let mut values = Vec::new();
        if let Some(list) = root.get(b"Fields").map(|entry| source.resolve(entry))
            && let Some(entries) = list.as_array()
        {
            walk_fdf(&source, entries, "", &mut values, 0, &mut Vec::new(), &mut ImportBudget::new())?;
        }
        Ok(values)
    } else if bytes.starts_with(b"%PDF") || bytes.windows(5).take(1024).any(|header| header == b"%PDF-") {
        Ok(field_data(&pdf_document(bytes)?).collect())
    } else {
        let decoded = String::from_utf8_lossy(bytes);
        let xml = decoded.trim_start_matches('\u{feff}').trim_start();
        check_form_xml_depth(xml)?;
        let root = parse_form_xml(xml).map_err(|_| DataError::UnknownFormat)?;
        if root.local() != "xfdf" {
            return Err(DataError::UnknownFormat);
        }
        let mut values = Vec::new();
        if let Some(fields) = root.child(craft_xml::Local("fields")) {
            common::walk_xfdf(fields, "", &mut values, 0, &mut 0)?;
        }
        Ok(values)
    }
}

pub fn merge_csv(files: &[Values]) -> String {
    merge_csv_with_columns(files).0
}

pub fn merge_csv_with_columns(files: &[Values]) -> (String, usize) {
    let mut columns = HashMap::new();
    let mut csv = String::new();
    for (name, _) in files.iter().flatten() {
        let index = columns.len();
        if let std::collections::hash_map::Entry::Vacant(column) = columns.entry(name.as_str()) {
            column.insert(index);
            if index != 0 {
                csv.push(',');
            }
            cell(&mut csv, name, true, false);
        }
    }
    csv.push('\n');
    let mut row = vec![None::<&[String]>; columns.len()];
    for values in files {
        for (name, data) in values {
            let _ = row[columns[name.as_str()]].get_or_insert(data.as_slice());
        }
        for (index, slot) in row.iter_mut().enumerate() {
            if index != 0 {
                csv.push(',');
            }
            if let Some(data) = slot.take() {
                cell(&mut csv, &data.join(", "), true, false);
            }
        }
        csv.push('\n');
    }
    (csv, columns.len())
}

fn formula(text: &str) -> bool {
    let text = text.trim_start();
    match text.as_bytes().first() {
        Some(b'=' | b'@') => true,
        Some(b'+' | b'-') => !text.parse::<f64>().is_ok_and(f64::is_finite),
        _ => false,
    }
}

fn cell(output: &mut String, text: &str, csv: bool, roundtrip: bool) {
    let probe = if roundtrip { text.trim_start_matches('\'') } else { text };
    let protect = formula(probe);
    let quote = csv && (text.contains([',', '"', '\r', '\n', '\t']) || (roundtrip && text.is_empty()));
    if quote {
        output.push('"');
    }
    if protect {
        output.push('\'');
    }
    for ch in text.chars() {
        if csv && ch == '"' {
            output.push('"');
        }
        output.push(if !csv && matches!(ch, '\r' | '\n' | '\t') { ' ' } else { ch });
    }
    if quote {
        output.push('"');
    }
}

fn unguard(mut text: String) -> String {
    if text.starts_with('\'') && formula(text.trim_start_matches('\'')) {
        text.remove(0);
    }
    text
}

/// Detect tabs in the first record without mistaking a tab in quoted CSV for a delimiter.
fn tab_separated(text: &str) -> bool {
    let mut quoted = false;
    let mut begins_cell = true;
    for byte in text.bytes() {
        if quoted {
            if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'\t' => return true,
                b'\n' | b'\r' => return false,
                b'"' if begins_cell => quoted = true,
                b',' => {
                    begins_cell = true;
                    continue;
                }
                _ => {}
            }
        }
        // A quote immediately after the end of a quoted segment is half of an escape.
        begins_cell = byte == b'"';
    }
    quoted && text.lines().next().is_some_and(|line| line.contains('\t'))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CsvQuote {
    Unquoted,
    Quoted,
}

impl CsvQuote {
    fn delimiter(self) -> Self {
        match self {
            Self::Unquoted => Self::Quoted,
            Self::Quoted => Self::Unquoted,
        }
    }
}

#[derive(Default)]
enum CsvRecords {
    #[default]
    Header,
    Values(Vec<String>),
}

/// Only read the two records we can import. A quoted empty record is meaningful.
fn csv_rows(text: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut input = text.chars().peekable();
    let mut records = CsvRecords::Header;
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quotes = CsvQuote::Unquoted;
    let mut quoted_field_seen = false;
    loop {
        match input.next() {
            Some('"') if quotes == CsvQuote::Quoted && input.next_if_eq(&'"').is_some() => field.push('"'),
            Some('"') => {
                quotes = quotes.delimiter();
                quoted_field_seen = true;
            }
            Some(',') if quotes == CsvQuote::Unquoted => row.push(std::mem::take(&mut field)),
            Some('\r') if quotes == CsvQuote::Unquoted && input.peek() == Some(&'\n') => {}
            item @ (Some('\n') | None) if quotes == CsvQuote::Unquoted || item.is_none() => {
                if quoted_field_seen || !row.is_empty() || !field.is_empty() {
                    row.push(std::mem::take(&mut field));
                    match records {
                        CsvRecords::Header => records = CsvRecords::Values(std::mem::take(&mut row)),
                        CsvRecords::Values(names) => return Some((names, row)),
                    }
                }
                quoted_field_seen = false;
                item?;
            }
            Some(ch) => field.push(ch),
            None => return None,
        }
    }
}

fn aligned_values(names: impl IntoIterator<Item = String>, data: impl IntoIterator<Item = String>) -> Values {
    names.into_iter().zip(data).map(|(name, value)| (unguard(name), vec![unguard(value)])).collect()
}

fn tsv_rows(text: &str) -> Result<Values, DataError> {
    let mut rows = text.lines();
    let names = rows.next().ok_or(DataError::UnknownFormat)?;
    let data = rows.next().ok_or(DataError::UnknownFormat)?;
    Ok(aligned_values(names.split('\t').map(str::to_owned), data.split('\t').map(str::to_owned)))
}

fn table_rows(text: &str) -> Result<Values, DataError> {
    if text.trim_start().starts_with('<') {
        check_form_xml_depth(text)?;
        let xml = parse_form_xml(text).map_err(|error| DataError::Malformed(error.to_string()))?;
        return Ok(xml
            .elements()
            .map(|node| (node.attr_local("original").unwrap_or_else(|| node.local()).to_owned(), vec![el_text(node)]))
            .collect());
    }
    if !tab_separated(text)
        && let Some((names, data)) = csv_rows(text)
        && (names.len() != 1 || data.len() <= 1)
    {
        return Ok(aligned_values(names, data));
    }
    tsv_rows(text)
}

/// Apply a complete import transaction to the document.
pub fn import(doc: &mut Document, bytes: &[u8]) -> Result<Report, DataError> {
    let mut pending = doc.clone();
    let report = if bytes.starts_with(b"%FDF") {
        import_fdf(&mut pending, bytes)?
    } else {
        let decoded = String::from_utf8_lossy(bytes);
        let text = decoded.trim_start_matches('\u{feff}');
        let xfdf = if text.trim_start().starts_with('<') { import_xfdf(&mut pending, text.trim_start()) } else { Err(DataError::UnknownFormat) };
        match xfdf {
            Err(DataError::UnknownFormat) => {
                let mut report = Report::default();
                let values = table_rows(text)?;
                apply_values(&mut pending, &values, &mut report);
                report
            }
            result => result?,
        }
    };
    if (report.comments, report.fields) == (0, 0) && report.rejected.is_empty() {
        return Err(DataError::NothingImported);
    }
    *doc = pending;
    Ok(report)
}
