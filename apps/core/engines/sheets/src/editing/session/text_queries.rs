//! Persist local delimited-text queries without altering imported connection parts.

use std::{collections::BTreeMap, path::Path};

use opc::LazyPackage;
use sha2::{Digest, Sha256};
use xml_tree::{El, Local, Node};

use super::{CellEdit, CellKind, CellMerge, CellValue, Error, WorkbookSession, grid};
use crate::editing::{PACKAGE_LIMITS, Parts, qualified, trees};

const QUERY_URI: &str = "urn:skaf:worksheet:text-query:1";
const MAX_QUERY_CELLS: u64 = 16_384;
const MAX_PATH_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextQuerySource {
    pub path: String,
    pub tab_separated: bool,
    pub trim: bool,
    pub header: bool,
}

struct Query {
    source: TextQuerySource,
    rows: u32,
    columns: u32,
    digest: String,
}

fn valid_source(source: &TextQuerySource) -> bool {
    let path = Path::new(&source.path);
    source.path.len() <= MAX_PATH_BYTES
        && source.path.chars().all(xml_tree::is_xml_char)
        && !source.path.chars().any(char::is_control)
        && path.is_absolute()
        && path.extension().is_some_and(|ext| {
            ["csv", "tsv", "tab"]
                .iter()
                .any(|candidate| ext.eq_ignore_ascii_case(candidate))
        })
}

fn valid_dimensions(rows: u32, columns: u32) -> bool {
    rows > 0
        && columns > 0
        && columns <= grid::MAX_COLUMNS
        && u64::from(rows) * u64::from(columns) <= MAX_QUERY_CELLS
}

impl WorkbookSession {
    /// Read Skaf connections. Workbook-authored Power Query parts remain opaque.
    pub fn local_text_query_sources(&self) -> Result<Vec<(usize, TextQuerySource)>, Error> {
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let mut sources = Vec::new();
        for (physical, part) in self.model.parts.sheets.iter().enumerate() {
            let Some(part) = part else {
                continue;
            };
            let worksheet = super::load_sheet(&mut package, part)?;
            if let Some(query) = read_query(&worksheet)? {
                sources.push((self.position_of(physical), query.source));
            }
        }
        sources.sort_by_key(|(sheet, _)| *sheet);
        Ok(sources)
    }

    /// Attach a source to an empty worksheet, or explicitly refresh a previously attached source.
    /// The caller supplies values after reading the user-authorized local file.
    pub fn apply_local_text_query(
        &mut self,
        sheet: usize,
        source: &TextQuerySource,
        values: &[Vec<CellValue<'_>>],
        refresh: bool,
    ) -> Result<bool, Error> {
        self.write_local_text_query(sheet, source, values, refresh.then_some(source))
    }

    /// Re-evaluate one existing source with edited delimiter and import settings.
    pub fn reconfigure_local_text_query(
        &mut self,
        sheet: usize,
        previous: &TextQuerySource,
        options: &TextQuerySource,
        values: &[Vec<CellValue<'_>>],
    ) -> Result<bool, Error> {
        if previous.path != options.path {
            return Err(Error::Edit(
                "Choose a new connection to use a different file.",
            ));
        }
        self.write_local_text_query(sheet, options, values, Some(previous))
    }

    fn write_local_text_query(
        &mut self,
        sheet: usize,
        source: &TextQuerySource,
        values: &[Vec<CellValue<'_>>],
        expected: Option<&TextQuerySource>,
    ) -> Result<bool, Error> {
        if !valid_source(source) {
            return Err(Error::Edit(
                "Choose a local CSV or TSV file with a valid absolute path.",
            ));
        }
        if !self.has_cell_grid(sheet) {
            return Err(Error::UnsupportedEdit);
        }
        let rows = u32::try_from(values.len()).map_err(|_| Error::TooLarge)?;
        let columns = u32::try_from(values.iter().map(Vec::len).max().unwrap_or(0))
            .map_err(|_| Error::TooLarge)?;
        if !valid_dimensions(rows, columns) {
            return Err(Error::Edit(
                "A local text query must fit in at most 16,384 worksheet cells.",
            ));
        }
        if values
            .iter()
            .flatten()
            .any(|value| matches!(value, CellValue::Formula(_)))
        {
            return Err(Error::Edit(
                "Text query data must contain literal cell values.",
            ));
        }

        let physical = self.sheet_at(sheet);
        let previous = if let Some(part) = self
            .model
            .parts
            .sheets
            .get(physical)
            .and_then(Option::as_deref)
        {
            let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
            read_query(&super::load_sheet(&mut package, part)?)?
        } else {
            // Newly inserted worksheets only have package parts after the staged
            // structure is encoded. They cannot yet have a native connection.
            None
        };
        if expected != previous.as_ref().map(|old| &old.source) {
            return Err(Error::Edit(
                "The worksheet no longer matches the selected text connection.",
            ));
        }
        if let Some(old) = &previous {
            if self.query_digest(sheet, old.rows, old.columns)? != old.digest {
                return Err(Error::Edit(
                    "The connected cells changed since import. Refresh would replace those edits.",
                ));
            }
        }
        let exists = |row, column| {
            previous
                .as_ref()
                .is_some_and(|old| row < old.rows && column < old.columns)
        };
        let declared = |rows, cols| CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: rows - 1,
            last_col: cols - 1,
        };
        let new_range = declared(rows, columns);
        let old_range = previous.as_ref().map(|old| declared(old.rows, old.columns));
        let overlaps = |range: CellMerge| {
            new_range.overlaps(range) || old_range.is_some_and(|old| old.overlaps(range))
        };
        if self
            .sheet_tables(sheet)
            .any(|(_, table)| overlaps(table.range))
            || self
                .sheet_layout(sheet)
                .is_some_and(|layout| layout.merges.iter().copied().any(overlaps))
        {
            return Err(Error::Edit(
                "The text query overlaps a table or merged cells.",
            ));
        }
        let mut edits = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                let info = self.cell(sheet, row, column)?;
                let occupied = info.value.is_some()
                    || info.formula.is_some()
                    || info.state != super::CellState::Blank;
                if !exists(row, column)
                    && (occupied
                        || self.cell_hyperlink(sheet, row, column).is_some()
                        || self.cell_comment_thread(sheet, row, column).is_some())
                {
                    return Err(Error::Edit(
                        "The text query grew into cells outside its original output.",
                    ));
                }
                let value = values[row as usize]
                    .get(column as usize)
                    .copied()
                    .unwrap_or(CellValue::Blank);
                if occupied || value != CellValue::Blank {
                    edits.push(CellEdit {
                        sheet,
                        row,
                        column,
                        value,
                    });
                }
            }
        }
        if let Some(old) = &previous {
            for row in 0..old.rows {
                for column in 0..old.columns {
                    if row >= rows || column >= columns {
                        edits.push(CellEdit {
                            sheet,
                            row,
                            column,
                            value: CellValue::Blank,
                        });
                    }
                }
            }
        }
        let mut draft = self.clone();
        draft.edit_cells(&edits)?;
        let digest = draft.query_digest(sheet, rows, columns)?;
        if previous.as_ref().is_some_and(|old| {
            old.digest == digest
                && old.rows == rows
                && old.columns == columns
                && &old.source == source
        }) {
            return Ok(false);
        }
        let saved = draft.save_bytes()?;
        let parts = Parts::open(&super::Workbook::open(&saved)?)?;
        let part = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let mut worksheet = trees(&mut package, part)?.0;
        write_query(&mut worksheet, source, rows, columns, &digest);
        let bytes = opc::rewrite_parts(
            &saved,
            &PACKAGE_LIMITS,
            BTreeMap::from([(opc::normalize(part), opc::encode_xml(&worksheet))]),
        )?;
        self.install_structural_bytes(bytes)?;
        Ok(true)
    }

    fn query_digest(&self, sheet: usize, rows: u32, columns: u32) -> Result<String, Error> {
        let mut hash = Sha256::new();
        hash.update(rows.to_le_bytes());
        hash.update(columns.to_le_bytes());
        for row in 0..rows {
            for column in 0..columns {
                let info = self.cell(sheet, row, column)?;
                if info.formula.is_some()
                    || !matches!(
                        info.state,
                        super::CellState::Blank | super::CellState::Literal
                    )
                {
                    return Err(Error::Edit(
                        "Connected cells contain computed values. Refresh would replace their edits.",
                    ));
                }
                let Some(value) = info.value else {
                    hash.update([0]);
                    continue;
                };
                match value.kind {
                    CellKind::Number => {
                        let number: f64 = value.text.parse().map_err(|_| {
                            Error::Edit("A number in the text query cannot be read.")
                        })?;
                        hash.update([1]);
                        hash.update(if number == 0. { 0. } else { number }.to_le_bytes());
                    }
                    CellKind::Boolean => {
                        hash.update([2, u8::from(value.text.eq_ignore_ascii_case("true"))])
                    }
                    CellKind::Text => {
                        hash.update([3]);
                        hash.update((value.text.len() as u64).to_le_bytes());
                        hash.update(value.text.as_bytes());
                    }
                }
            }
        }
        Ok(format!("{:x}", hash.finalize()))
    }
}

fn read_query(sheet: &El) -> Result<Option<Query>, Error> {
    let Some(ext) = sheet.child(Local("extLst")).and_then(|list| {
        list.children(Local("ext"))
            .find(|node| node.attr("uri") == Some(QUERY_URI))
    }) else {
        return Ok(None);
    };
    let malformed = || Error::Edit("The local text connection is invalid.");
    let node = ext.child(Local("textQuery")).ok_or_else(malformed)?;
    let path = node.attr("path").unwrap_or("").to_owned();
    let tab_separated = match node.attr("delimiter") {
        Some("tab") => true,
        Some("comma") => false,
        _ => return Err(malformed()),
    };
    let source = TextQuerySource {
        path,
        tab_separated,
        trim: node.attr("trim") == Some("1"),
        header: node.attr("header") == Some("1"),
    };
    let rows = node
        .attr("rows")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let columns = node
        .attr("columns")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let digest = node.attr("digest").unwrap_or("");
    if !valid_source(&source)
        || !valid_dimensions(rows, columns)
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(malformed());
    }
    Ok(Some(Query {
        source,
        rows,
        columns,
        digest: digest.to_owned(),
    }))
}

fn write_query(sheet: &mut El, source: &TextQuerySource, rows: u32, columns: u32, digest: &str) {
    if sheet.child(Local("extLst")).is_none() {
        sheet.push(El::new(qualified(sheet, "extLst")));
    }
    let list = sheet.child_mut(Local("extLst")).unwrap();
    list.children.retain(|node| !matches!(node, Node::El(ext) if ext.is(Local("ext")) && ext.attr("uri") == Some(QUERY_URI)));
    list.push(
        El::new(qualified(list, "ext"))
            .with_attr("uri", QUERY_URI)
            .with_child(
                El::new("skaf:textQuery")
                    .with_attr("xmlns:skaf", QUERY_URI)
                    .with_attr("path", &source.path)
                    .with_attr(
                        "delimiter",
                        if source.tab_separated { "tab" } else { "comma" },
                    )
                    .with_attr("trim", u8::from(source.trim))
                    .with_attr("header", u8::from(source.header))
                    .with_attr("rows", rows)
                    .with_attr("columns", columns)
                    .with_attr("digest", digest),
            ),
    );
}

#[test]
fn local_text_connections_reopen_refresh_safely_and_follow_their_worksheet() -> Result<(), Error> {
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    let query_sheet = book.add_sheet()?;
    let original = vec![
        vec![CellValue::Text("Name"), CellValue::Text("Units")],
        vec![CellValue::Text("Apples"), CellValue::Number(12.)],
        vec![CellValue::Text("Pears"), CellValue::Boolean(true)],
    ];
    let source = TextQuerySource {
        path: std::env::temp_dir()
            .join("sales.csv")
            .to_string_lossy()
            .into_owned(),
        tab_separated: false,
        trim: true,
        header: true,
    };
    assert!(book.apply_local_text_query(query_sheet, &source, &original, false)?);
    book.move_sheet(query_sheet, 0)?;
    let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(book.local_text_query_sources()?, vec![(0, source.clone())]);
    assert!(!book.apply_local_text_query(0, &source, &original, true)?);

    book.set_cell(0, 0, 2, CellValue::Text("Keep this"))?;
    let grown = vec![vec![
        CellValue::Text("Name"),
        CellValue::Text("Units"),
        CellValue::Number(1.),
    ]];
    assert!(
        book.apply_local_text_query(0, &source, &grown, true)
            .is_err()
    );
    assert_eq!(book.cell(0, 0, 2)?.value.unwrap().text, "Keep this");

    let mut updated = original[..2].to_vec();
    updated[1][1] = CellValue::Number(21.);
    assert!(book.apply_local_text_query(0, &source, &updated, true)?);
    let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(book.cell(0, 1, 1)?.value.unwrap().text, "21");
    assert!(book.cell(0, 2, 0)?.value.is_none());
    assert_eq!(book.cell(0, 0, 2)?.value.unwrap().text, "Keep this");
    let options = TextQuerySource {
        header: false,
        ..source.clone()
    };
    assert!(book.reconfigure_local_text_query(0, &source, &options, &updated)?);
    assert_eq!(book.local_text_query_sources()?, vec![(0, options.clone())]);
    book.set_cell(0, 1, 0, CellValue::Text("Manual correction"))?;
    assert!(
        book.apply_local_text_query(0, &options, &original, true)
            .is_err()
    );
    assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "Manual correction");
    Ok(())
}
