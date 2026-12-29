//! Local letter generation. Word packages carry native Excel connections or
//! Skaf metadata for other spreadsheet sources. Generated copies omit the link.
use anyhow::{Context, Result, ensure};
use docx::mail_merge::{self, Source};
use serde::{Deserialize, Serialize};
use serde_json::json;
pub use skaf_docs_engine::cmd::mailings::MergeState;
use skaf_docs_engine::{
    Session,
    cmd::insert::base64_encode,
    cmd::mailings::{
        MAX_CELLS, MAX_FIELDS, MAX_TEXT_BYTES, bind_merge_fields, field_column, has_merge_fields,
        merge_fields, merge_record,
    },
    doc::Document,
    io,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use url::Url;

pub const AUTOFILL_LINK_PROP: &str = "skaf.autofill";

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AutofillLink {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub matches: BTreeMap<String, String>,
}

pub fn autofill_link(doc: &Document) -> Option<AutofillLink> {
    let raw = doc.custom_prop(AUTOFILL_LINK_PROP)?;
    let link: AutofillLink = serde_json::from_str(raw).ok()?;
    (!link.path.trim().is_empty()).then_some(link)
}

/// Read local spreadsheet links from Word as well as Skaf templates.
pub fn autofill_link_for_document(
    doc: &Document,
    document_path: Option<&Path>,
) -> Option<AutofillLink> {
    let saved = autofill_link(doc);
    let Some(native) = mail_merge::source(doc) else {
        return saved;
    };
    // When Word has changed the source, do not silently open the old file.
    let path = source_path(&native.target, document_path)?;
    let path = path.to_str()?.to_owned();
    let matches = saved
        .filter(|link| link.path == path && link.sheet == native.sheet)
        .map(|link| link.matches)
        .unwrap_or_default();
    Some(AutofillLink {
        path,
        sheet: native.sheet,
        matches,
    })
}

fn excel_source(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["xlsx", "xlsm", "xls"]
                .iter()
                .any(|format| ext.eq_ignore_ascii_case(format))
        })
}

fn source_path(target: &str, document_path: Option<&Path>) -> Option<PathBuf> {
    #[cfg(windows)]
    let drive_path = target.as_bytes().get(1) == Some(&b':')
        && target
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic);
    #[cfg(not(windows))]
    let drive_path = false;
    let url = if drive_path {
        Url::from_file_path(target).ok()?
    } else {
        match Url::parse(target) {
            Ok(url) => url,
            Err(url::ParseError::RelativeUrlWithoutBase) => Url::from_file_path(document_path?)
                .ok()?
                .join(target)
                .ok()?,
            Err(_) => return None,
        }
    };
    if url.scheme() != "file"
        || url.host_str().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = url.to_file_path().ok()?;
    (excel_source(&path)
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")))
    .then_some(path)
}

pub(crate) fn needs_word_connection(doc: &Document) -> bool {
    mail_merge::source(doc).is_none()
        && autofill_link(doc).is_some_and(|link| {
            let path = Path::new(&link.path);
            excel_source(path)
                && link.sheet.is_some_and(|sheet| !sheet.is_empty())
                && Url::from_file_path(path).is_ok()
        })
}

/// Publish native Excel settings and point mapped Word fields at their actual
/// spreadsheet columns. Work on the serialized copy to keep the editor's
/// field labels and undo history intact.
pub(crate) fn prepare_word_template<'a>(
    mut doc: Cow<'a, Document>,
    template_path: &Path,
) -> Cow<'a, Document> {
    let Some(link) = autofill_link(&doc) else {
        return doc;
    };
    let path = Path::new(&link.path);
    let sheet = link.sheet.filter(|sheet| !sheet.is_empty());
    let (true, Some(sheet), Ok(uri)) = (excel_source(path), sheet, Url::from_file_path(path))
    else {
        return doc;
    };
    let original = mail_merge::source(&doc);
    if !original.as_ref().is_some_and(|source| {
        source.sheet.as_ref() == Some(&sheet)
            && source_path(&source.target, Some(template_path)).as_deref() == Some(path)
    }) {
        mail_merge::set_source(
            doc.to_mut(),
            Some(&Source {
                target: uri.into(),
                sheet: Some(sheet),
            }),
        );
    }
    let names = merge_fields(&doc)
        .into_iter()
        .map(|field| {
            let source = link.matches.get(&field).unwrap_or(&field);
            // Word exposes spaces in Excel headers as underscores in MERGEFIELD codes.
            let name = source.replace(' ', "_");
            (field, name)
        })
        .collect();
    bind_merge_fields(doc.to_mut(), &names);
    // The field codes now carry the mapping and native settings carry the link.
    doc.to_mut().remove_custom_prop(AUTOFILL_LINK_PROP);
    doc
}

pub fn set_autofill_link(doc: &mut Document, link: Option<&AutofillLink>) -> bool {
    let next = link.filter(|link| !link.path.trim().is_empty());
    if autofill_link(doc).as_ref() == next && (next.is_some() || mail_merge::source(doc).is_none())
    {
        return false;
    }
    match next {
        Some(link) => {
            if let Ok(raw) = serde_json::to_string(link) {
                if !excel_source(Path::new(&link.path)) {
                    mail_merge::set_source(doc, None);
                }
                doc.set_custom_prop(AUTOFILL_LINK_PROP, &raw);
                true
            } else {
                false
            }
        }
        None => {
            let had_source = mail_merge::source(doc).is_some();
            mail_merge::set_source(doc, None);
            doc.remove_custom_prop(AUTOFILL_LINK_PROP) || had_source
        }
    }
}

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

pub struct SavedAutofillSource {
    pub sheets: Vec<String>,
    pub data: Option<(MergeState, Option<String>)>,
}

/// Reload a previously saved spreadsheet link, selecting the saved sheet name
/// automatically when a multi-sheet workbook still contains it.
pub fn read_saved_autofill_source(
    path: &Path,
    sheet_name: Option<&str>,
) -> Result<SavedAutofillSource> {
    match read_autofill_source(path, None)? {
        AutofillSource::Data {
            sheet: Some(sheet), ..
        } if sheet_name.is_some_and(|target| !sheet.eq_ignore_ascii_case(target)) => {
            Ok(SavedAutofillSource {
                sheets: vec![sheet],
                data: None,
            })
        }
        AutofillSource::Data { merge, sheet } => Ok(SavedAutofillSource {
            sheets: Vec::new(),
            data: Some((merge, sheet)),
        }),
        AutofillSource::Sheets(sheets) => {
            if let Some(target) = sheet_name
                && let Some(index) = sheets
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(target))
                && let AutofillSource::Data { merge, sheet } =
                    read_autofill_source(path, Some(index))?
            {
                return Ok(SavedAutofillSource {
                    sheets,
                    data: Some((merge, sheet)),
                });
            }
            Ok(SavedAutofillSource { sheets, data: None })
        }
    }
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
    let indices = selected_autofill_rows(template, source, matches, included)?;
    let mut result = Session::new(template.doc.clone());
    result.merge = autofill_records(source, matches, indices.into_iter(), 0)?;
    let mut summary = result.run("mailings.finish", &json!({}))?;
    let created = serde_json::from_value(summary["records"].take())?;
    ensure!(
        created != 0,
        "The template's rules excluded every selected row."
    );
    result.doc.remove_custom_prop(AUTOFILL_LINK_PROP);
    mail_merge::set_source(&mut result.doc, None);
    Ok((result.doc, created))
}

/// Visit each filled document with its original spreadsheet record index.
pub fn for_each_autofill_document(
    template: &Session,
    source: &MergeState,
    matches: &HashMap<String, usize>,
    included: &[bool],
    mut visit: impl FnMut(usize, Document) -> Result<()>,
) -> Result<()> {
    let indices = selected_autofill_rows(template, source, matches, included)?;
    let records = autofill_records(source, matches, indices.iter().copied(), 0)?;
    for (record, source_row) in indices.into_iter().enumerate() {
        if let Some(mut document) = merge_record(&template.doc, &records, record)? {
            document.remove_custom_prop(AUTOFILL_LINK_PROP);
            mail_merge::set_source(&mut document, None);
            visit(source_row, document)?;
        }
    }
    Ok(())
}

fn selected_autofill_rows(
    template: &Session,
    source: &MergeState,
    matches: &HashMap<String, usize>,
    included: &[bool],
) -> Result<Vec<usize>> {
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
    Ok(indices)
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
    mappings.sort_unstable_by_key(|(left, _)| *left);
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
