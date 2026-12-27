//! Local letter generation. Recipient data belongs to the tab, never to the
//! saved template. Finishing in a separate session preserves the source history.
use anyhow::{Context, Result, ensure};
use serde_json::json;
pub use skaf_docs_engine::cmd::mailings::MergeState;
use skaf_docs_engine::{
    Session,
    cmd::insert::base64_encode,
    cmd::mailings::{
        MAX_CELLS, MAX_FIELDS, MAX_TEXT_BYTES, field_column, has_merge_fields, merge_fields,
    },
    doc::Document,
    io,
};
use std::{collections::HashMap, path::Path};

#[derive(Debug)]
pub enum RecipientFormatError {
    Encoding,
    Empty,
}

impl std::fmt::Display for RecipientFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Encoding => "Choose a UTF-8 CSV file.",
            Self::Empty => "The recipient list has no records.",
        })
    }
}

impl std::error::Error for RecipientFormatError {}

pub fn read_recipients(path: &Path) -> Result<MergeState> {
    let bytes = io::read_regular_file_within(path, MAX_TEXT_BYTES as u64)
        .context("Choose a readable recipient list up to 64 MiB.")?;
    let csv = std::str::from_utf8(&bytes)
        .context(RecipientFormatError::Encoding)?
        .trim_start_matches('\u{feff}');
    ensure!(!csv.trim().is_empty(), RecipientFormatError::Empty);
    let mut session = Session::new(Document::new());
    session.run("mailings.start", &json!({"kind":"letters"}))?;
    session.run("mailings.recipients", &json!({"csv":csv}))?;
    ensure!(!session.merge.rows.is_empty(), RecipientFormatError::Empty);
    Ok(session.merge)
}

pub fn merge_letters(template: &Session) -> Result<Document> {
    let mut result = Session::new(template.doc.clone());
    result.merge = template.merge.clone();
    result.run("mailings.finish", &json!({}))?;
    Ok(result.doc)
}

pub enum AutofillSource {
    Sheets(Vec<String>),
    Data {
        merge: MergeState,
        sheet: Option<String>,
    },
}

/// The sheet index is zero-based and refers to the order returned by `Sheets`.
pub fn read_autofill_source(path: &Path, sheet_index: Option<usize>) -> Result<AutofillSource> {
    let mut session = Session::new(Document::new());
    session.run("mailings.start", &json!({"kind":"letters"}))?;
    let mut params = json!({
        "path": path.to_string_lossy(),
        "sheet": sheet_index.map(|index| index.saturating_add(1)),
    });
    if path.to_str().is_none() {
        // Read by native path when the file name cannot be represented as UTF-8.
        let bytes = io::read_regular_file_within(path, MAX_TEXT_BYTES as u64)
            .context("Choose a readable spreadsheet up to 64 MiB.")?;
        params["data"] = json!(base64_encode(&bytes));
    }
    let mut status = session.run("mailings.recipients", &params)?;
    if status["chooseSheet"].as_bool() == Some(true) {
        return Ok(AutofillSource::Sheets(serde_json::from_value(
            status["sheets"].take(),
        )?));
    }
    ensure!(!session.merge.rows.is_empty(), RecipientFormatError::Empty);
    Ok(AutofillSource::Data {
        merge: session.merge,
        sheet: status["sheet"].as_str().map(str::to_owned),
    })
}

pub fn autofill_fields(template: &Session) -> Vec<String> {
    merge_fields(&template.doc)
}

pub fn autofill_has_fields(template: &Session) -> bool {
    has_merge_fields(&template.doc)
}

pub fn autofill_column(
    field: &str,
    source: &MergeState,
    matches: &HashMap<String, usize>,
) -> Option<usize> {
    if let Some(&column) = matches.get(field) {
        return (column < source.headers.len()).then_some(column);
    }
    field_column(&source.headers, field)
}

pub fn autofill_missing_rows(
    fields: &[String],
    source: &MergeState,
    matches: &HashMap<String, usize>,
) -> Vec<bool> {
    let columns = autofill_columns(fields, source, matches);
    source
        .rows
        .iter()
        .map(|row| missing_value(row, &columns))
        .collect()
}

fn autofill_columns(
    fields: &[String],
    source: &MergeState,
    matches: &HashMap<String, usize>,
) -> Vec<Option<usize>> {
    fields
        .iter()
        .map(|field| autofill_column(field, source, matches))
        .collect()
}

fn missing_value(row: &[String], columns: &[Option<usize>]) -> bool {
    columns.iter().any(|column| {
        column
            .and_then(|index| row.get(index))
            .is_none_or(|value| value.trim().is_empty())
    })
}

/// Preview on a separate document so saving and undoing still use the template.
pub fn autofill_preview_document(
    template: &Session,
    source: &MergeState,
    matches: &HashMap<String, usize>,
    row: usize,
) -> Result<Document> {
    ensure!(row < source.rows.len(), "Choose a row to preview.");
    let mut preview = Session::new(template.doc.clone());
    preview.merge = autofill_records(source, matches, row..source.rows.len(), row)?;
    preview.run("mailings.goToRecord", &json!({"record": row + 1}))?;
    Ok(preview.doc)
}

pub fn create_autofill_documents(
    template: &Session,
    source: &MergeState,
    matches: &HashMap<String, usize>,
    included: &[bool],
) -> Result<(Document, usize)> {
    ensure!(
        included.len() == source.rows.len(),
        "Choose rows from the current spreadsheet."
    );
    let indices: Vec<_> = included
        .iter()
        .enumerate()
        .filter_map(|(row, &include)| include.then_some(row))
        .collect();
    ensure!(!indices.is_empty(), "Select at least one row.");
    let columns = autofill_columns(&autofill_fields(template), source, matches);
    for &row in &indices {
        ensure!(
            !missing_value(&source.rows[row], &columns),
            "Row {} is missing a required value. Update the spreadsheet or exclude that row.",
            row + 1
        );
    }
    let mut result = Session::new(template.doc.clone());
    result.merge = autofill_records(source, matches, indices.into_iter(), 0)?;
    let mut summary = result.run("mailings.finish", &json!({}))?;
    let created = serde_json::from_value(summary["records"].take())?;
    ensure!(
        created != 0,
        "The template's rules excluded every selected row."
    );
    Ok((result.doc, created))
}

fn autofill_records(
    source: &MergeState,
    matches: &HashMap<String, usize>,
    indices: impl ExactSizeIterator<Item = usize>,
    preceding_rows: usize,
) -> Result<MergeState> {
    let mut headers = source.headers.clone();
    let mut original_columns: Vec<_> = (0..headers.len()).collect();
    let mut mappings: Vec<_> = matches.iter().collect();
    mappings.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    for (field, &source_column) in mappings {
        ensure!(
            source_column < source.headers.len(),
            "Choose a column for {field}."
        );
        if let Some(target) = headers
            .iter()
            .position(|name| name.eq_ignore_ascii_case(field))
        {
            original_columns[target] = source_column;
        } else {
            headers.push(field.clone());
            original_columns.push(source_column);
        }
    }
    ensure!(
        headers.len() <= MAX_FIELDS && headers.len().saturating_mul(indices.len()) <= MAX_CELLS,
        "The matched spreadsheet has too many cells. Choose fewer rows or columns."
    );

    let mut rows = Vec::with_capacity(preceding_rows + indices.len());
    // Preview walks forward. Retain the original indices for record-number fields
    // without copying the contents of rows the preview never reads.
    rows.resize_with(preceding_rows, Vec::new);
    let mut remaining_text = MAX_TEXT_BYTES;
    for index in indices {
        let row = &source.rows[index];
        let mut values = Vec::with_capacity(headers.len());
        for &column in &original_columns {
            let value = row.get(column).map_or("", String::as_str);
            remaining_text = remaining_text.checked_sub(value.len()).context(
                "The matched spreadsheet contains too much text. Choose fewer rows or columns.",
            )?;
            values.push(value.to_owned());
        }
        rows.push(values);
    }

    Ok(MergeState {
        kind: "letters".into(),
        headers,
        rows,
        ..MergeState::default()
    })
}
