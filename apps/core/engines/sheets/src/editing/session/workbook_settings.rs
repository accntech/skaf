//! Workbook-level OOXML settings and user-defined ranges.

use std::collections::{BTreeMap, BTreeSet};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellMerge, Error, WorkbookSession, grid};
use crate::editing::{PACKAGE_LIMITS, qualified, trees};

/// Selection edges that contain labels for the adjoining data rows or columns.
#[derive(Clone, Copy, Debug, Default)]
pub struct WorksheetNameLabels {
    pub top: bool,
    pub left: bool,
    pub bottom: bool,
    pub right: bool,
}

impl WorkbookSession {
    pub fn workbook_structure_locked(&self) -> bool {
        self.model.parts.structure_locked
    }

    pub fn read_only_recommended(&self) -> bool {
        self.model.parts.read_only_recommended
    }

    pub fn uses_1904_date_system(&self) -> bool {
        self.model.parts.date_1904
    }

    pub fn calculate_on_save(&self) -> bool {
        self.model.parts.calculate_on_save
    }

    /// Change the workbook's date interpretation while retaining the stored serials.
    pub fn set_1904_date_system(&mut self, enabled: bool) -> Result<bool, Error> {
        if self.uses_1904_date_system() == enabled {
            return Ok(false);
        }
        let updated = self.edit_workbook_metadata(|root| {
            let value = u8::from(enabled);
            if let Some(settings) = root.child_mut(Local("workbookPr")) {
                settings.set_attr("date1904", value);
            } else {
                let settings = El::new(qualified(root, "workbookPr")).with_attr("date1904", value);
                insert_before(
                    root,
                    settings,
                    &["workbookProtection", "bookViews", "sheets"],
                );
            }
            Ok(true)
        })?;
        if updated {
            self.recalculate_if_automatic();
        }
        Ok(updated)
    }

    pub fn set_calculate_on_save(&mut self, enabled: bool) -> Result<bool, Error> {
        if self.calculate_on_save() == enabled {
            return Ok(false);
        }
        self.edit_workbook_metadata(|root| {
            let value = u8::from(enabled);
            if let Some(settings) = root.child_mut(Local("calcPr")) {
                settings.set_attr("calcOnSave", value);
            } else {
                let settings = El::new(qualified(root, "calcPr")).with_attr("calcOnSave", value);
                insert_before(
                    root,
                    settings,
                    &[
                        "oleSize",
                        "customWorkbookViews",
                        "pivotCaches",
                        "smartTagPr",
                        "smartTagTypes",
                        "webPublishing",
                        "fileRecoveryPr",
                        "webPublishObjects",
                        "extLst",
                    ],
                );
            }
            Ok(true)
        })
    }

    /// Change the structure lock on a workbook without replacing existing credentials.
    pub fn set_workbook_structure_locked(&mut self, locked: bool) -> Result<bool, Error> {
        if self.workbook_structure_locked() == locked {
            return Ok(false);
        }
        self.edit_workbook_metadata(|book| {
            if let Some(protection) = book.child_mut(Local("workbookProtection")) {
                if protection.attr("workbookPassword").is_some()
                    || protection.attr("workbookHashValue").is_some()
                    || protection.attr("workbookAlgorithmName").is_some()
                {
                    return Err(Error::Edit(
                        "This workbook uses password-protected structure settings.",
                    ));
                }
                protection.set_attr("lockStructure", if locked { "1" } else { "0" });
            } else {
                let protection =
                    El::new(qualified(book, "workbookProtection")).with_attr("lockStructure", "1");
                insert_before(
                    book,
                    protection,
                    &["bookViews", "sheets", "definedNames", "calcPr"],
                );
            }
            Ok(true)
        })
    }

    /// Store the workbook's read-only recommendation in its file metadata.
    pub fn set_read_only_recommended(&mut self, read_only: bool) -> Result<bool, Error> {
        if self.read_only_recommended() == read_only {
            return Ok(false);
        }
        self.edit_workbook_metadata(|book| {
            if let Some(sharing) = book.child_mut(Local("fileSharing")) {
                let current = matches!(sharing.attr("readOnlyRecommended"), Some("1" | "true"));
                if current == read_only {
                    return Ok(false);
                }
                sharing.set_attr("readOnlyRecommended", if read_only { "1" } else { "0" });
            } else if read_only {
                let sharing =
                    El::new(qualified(book, "fileSharing")).with_attr("readOnlyRecommended", "1");
                insert_before(
                    book,
                    sharing,
                    &["workbookPr", "workbookProtection", "bookViews", "sheets"],
                );
            } else {
                return Ok(false);
            }
            Ok(true)
        })
    }

    /// Define a workbook-scoped name for the selected rectangular range.
    pub fn define_range(
        &mut self,
        name: &str,
        sheet: usize,
        range: CellMerge,
    ) -> Result<bool, Error> {
        self.define_ranges(sheet, [(name.trim().to_owned(), range)])
    }

    /// Define names from nonempty labels on the selected edges, in one edit.
    pub fn define_names_from_selection(
        &mut self,
        sheet: usize,
        range: CellMerge,
        labels: WorksheetNameLabels,
    ) -> Result<bool, Error> {
        grid::coordinate(range.first_row, range.first_col)?;
        grid::coordinate(range.last_row, range.last_col)?;
        let WorksheetNameLabels {
            top,
            left,
            bottom,
            right,
        } = labels;
        if !(top || left || bottom || right) {
            return Err(Error::Edit(
                "Choose at least one edge that contains labels.",
            ));
        }
        let data = CellMerge {
            first_row: range.first_row + u32::from(top),
            first_col: range.first_col + u32::from(left),
            last_row: range
                .last_row
                .checked_sub(u32::from(bottom))
                .ok_or(Error::Edit(
                    "Include both labels and data in the selection.",
                ))?,
            last_col: range
                .last_col
                .checked_sub(u32::from(right))
                .ok_or(Error::Edit(
                    "Include both labels and data in the selection.",
                ))?,
        };
        if data.first_row > data.last_row || data.first_col > data.last_col {
            return Err(Error::Edit(
                "Include both labels and data in the selection.",
            ));
        }
        let rows = data.last_row - data.first_row + 1;
        let columns = data.last_col - data.first_col + 1;
        let label_count = rows * (u32::from(left) + u32::from(right))
            + columns * (u32::from(top) + u32::from(bottom));
        if label_count > 4_096 {
            return Err(Error::Edit("Select up to 4,096 labels at a time."));
        }
        let mut names = Vec::new();
        for (_, row) in [(top, range.first_row), (bottom, range.last_row)]
            .into_iter()
            .filter(|(enabled, _)| *enabled)
        {
            for col in data.first_col..=data.last_col {
                if let Some(name) = self.selection_name_label(sheet, row, col)? {
                    names.push((
                        name,
                        CellMerge {
                            first_col: col,
                            last_col: col,
                            ..data
                        },
                    ));
                }
            }
        }
        for (_, col) in [(left, range.first_col), (right, range.last_col)]
            .into_iter()
            .filter(|(enabled, _)| *enabled)
        {
            for row in data.first_row..=data.last_row {
                if let Some(name) = self.selection_name_label(sheet, row, col)? {
                    names.push((
                        name,
                        CellMerge {
                            first_row: row,
                            last_row: row,
                            ..data
                        },
                    ));
                }
            }
        }
        if names.is_empty() {
            return Err(Error::Edit("The selected edges do not contain any names."));
        }
        self.define_ranges(sheet, names)
    }

    fn selection_name_label(
        &self,
        sheet: usize,
        row: u32,
        col: u32,
    ) -> Result<Option<String>, Error> {
        use super::CellState;
        let cell = self.cell(sheet, row, col)?;
        if matches!(
            cell.state,
            CellState::Error | CellState::Stale | CellState::Unavailable
        ) {
            return Ok(None);
        }
        let Some(value) = cell.value else {
            return Ok(None);
        };
        let mut name = String::new();
        let mut separator = false;
        for ch in value.text.trim().chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.') {
                if separator && !name.is_empty() && !name.ends_with('_') {
                    name.push('_');
                }
                name.push(ch);
                separator = false;
            } else {
                separator = true;
            }
        }
        if name.is_empty() {
            return Ok(None);
        }
        if !valid_range_name(&name) {
            name.insert(0, '_');
        }
        name.truncate(255);
        Ok(Some(name))
    }

    fn define_ranges(
        &mut self,
        sheet: usize,
        ranges: impl IntoIterator<Item = (String, CellMerge)>,
    ) -> Result<bool, Error> {
        if !self.can_edit_sheet_structure() {
            return Err(Error::Edit("The workbook structure is protected."));
        }
        let sheet_name = self
            .sheet_names()
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?;
        let sheet = sheet_name.replace('\'', "''");
        let mut definitions = Vec::new();
        let mut new_names = BTreeSet::new();
        for (name, range) in ranges {
            if !valid_range_name(&name) {
                return Err(Error::Edit(
                    "Enter a name such as Sales_Total. Names cannot be cell references.",
                ));
            }
            if !new_names.insert(name.to_ascii_lowercase()) {
                return Err(Error::Edit(
                    "The selected labels would create duplicate names.",
                ));
            }
            let first = absolute_address(range.first_row, range.first_col)?;
            let last = absolute_address(range.last_row, range.last_col)?;
            if range.first_row > range.last_row || range.first_col > range.last_col {
                return Err(Error::Edit("Select a rectangular cell range."));
            }
            let reference = if first == last {
                format!("'{sheet}'!{first}")
            } else {
                format!("'{sheet}'!{first}:{last}")
            };
            definitions.push((name, reference));
        }
        self.edit_workbook_metadata(|book| {
            let defined_name = qualified(book, "definedName");
            let definitions = definitions.into_iter().map(|(name, reference)| {
                El::new(&defined_name)
                    .with_attr("name", name)
                    .with_text(reference)
            });
            if let Some(names) = book.child_mut(Local("definedNames")) {
                if names.elements().any(|existing| {
                    existing.is(Local("definedName"))
                        && existing.attr("localSheetId").is_none()
                        && existing
                            .attr("name")
                            .is_some_and(|value| new_names.contains(&value.to_ascii_lowercase()))
                }) {
                    return Err(Error::Edit("That workbook name already exists."));
                }
                names.children.extend(definitions.map(Node::from));
            } else {
                let mut names = El::new(qualified(book, "definedNames"));
                names.children.extend(definitions.map(Node::from));
                insert_before(
                    book,
                    names,
                    &[
                        "calcPr",
                        "oleSize",
                        "customWorkbookViews",
                        "pivotCaches",
                        "extLst",
                    ],
                );
            }
            Ok(true)
        })
    }

    pub(super) fn edit_workbook_metadata(
        &mut self,
        edit: impl FnOnce(&mut El) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        self.edit_workbook_metadata_with_parts(|book, _| edit(book))
    }

    pub(super) fn edit_workbook_metadata_with_parts(
        &mut self,
        edit: impl FnOnce(&mut El, &super::Parts) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let bytes = self.save_bytes()?;
        let workbook = super::Workbook::open(&bytes)?;
        let parts = super::Parts::open(&workbook)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut book, _) = trees(&mut package, &parts.main)?;
        if !edit(&mut book, &parts)? {
            return Ok(false);
        }
        let replacements = BTreeMap::from([(parts.main, opc::encode_xml(&book))]);
        self.install_structural_bytes(opc::rewrite_parts(&bytes, &PACKAGE_LIMITS, replacements)?)?;
        Ok(true)
    }
}

pub(super) fn insert_before(book: &mut El, child: El, following: &[&str]) {
    let index = book
        .children
        .iter()
        .position(|node| matches!(node, Node::El(el) if following.contains(&el.local())))
        .unwrap_or(book.children.len());
    book.children.insert(index, child.into());
}

fn valid_range_name(name: &str) -> bool {
    let mut chars = name.chars();
    if name.len() > 255
        || !chars
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.'))
        || matches!(
            name.to_ascii_uppercase().as_str(),
            "R" | "C" | "TRUE" | "FALSE"
        )
    {
        return false;
    }
    let (letters, numbers) = name.split_at(
        name.find(|ch: char| !ch.is_ascii_alphabetic())
            .unwrap_or(name.len()),
    );
    if !letters.is_empty()
        && !numbers.is_empty()
        && numbers.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    !upper
        .strip_prefix('R')
        .and_then(|name| name.split_once('C'))
        .is_some_and(|(row, column)| {
            !row.is_empty()
                && !column.is_empty()
                && row.bytes().all(|byte| byte.is_ascii_digit())
                && column.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn absolute_address(row: u32, col: u32) -> Result<String, Error> {
    grid::coordinate(row, col)?;
    let plain = grid::reference((row, col));
    let number = plain
        .find(|ch: char| ch.is_ascii_digit())
        .ok_or(Error::Edit("Invalid cell reference."))?;
    Ok(format!("${}${}", &plain[..number], &plain[number..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn create_names_from_selection_uses_edges_and_rejects_conflicts_atomically() -> Result<(), Error>
    {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        for (row, col, value) in [
            (0, 0, CellValue::Text("Ignored Corner")),
            (0, 1, CellValue::Text("Gross Sales")),
            (0, 2, CellValue::Text("Net Sales")),
            (1, 0, CellValue::Text("Q1")),
            (1, 1, CellValue::Number(5.)),
            (1, 2, CellValue::Number(3.)),
            (2, 0, CellValue::Text("Q2")),
            (2, 1, CellValue::Number(7.)),
            (2, 2, CellValue::Number(4.)),
        ] {
            book.set_cell(0, row, col, value)?;
        }
        let range = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 2,
            last_col: 2,
        };
        let labels = WorksheetNameLabels {
            top: true,
            left: true,
            ..Default::default()
        };
        assert!(book.define_names_from_selection(0, range, labels)?);
        assert_eq!(book.named_ranges().len(), 4);
        assert!(book.named_ranges().iter().any(|entry| entry.name == "_Q1"));
        assert!(
            !book
                .named_ranges()
                .iter()
                .any(|entry| entry.name == "Ignored_Corner")
        );
        book.set_cell(0, 0, 3, CellValue::Formula("SUM(Gross_Sales)+SUM(_Q2)"))?;
        assert_eq!(book.cell(0, 0, 3)?.value.unwrap().text, "23");

        book.set_cell(0, 0, 2, CellValue::Text("Fresh Name"))?;
        assert!(book.define_names_from_selection(0, range, labels).is_err());
        let book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(book.named_ranges().len(), 4);
        assert!(
            !book
                .named_ranges()
                .iter()
                .any(|entry| entry.name == "Fresh_Name")
        );
        Ok(())
    }

    #[test]
    fn names_and_workbook_preferences_survive_reopen() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Number(7.))?;
        let selection = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 0,
            last_col: 0,
        };
        assert!(book.define_range("Sales_Total", 0, selection)?);
        assert!(book.define_range("sales_total", 0, selection).is_err());
        assert!(book.define_range("R1C1", 0, selection).is_err());
        book.set_cell(0, 0, 1, CellValue::Formula("=SUM(Sales_Total)"))?;
        assert!(book.set_read_only_recommended(true)?);
        assert!(book.set_workbook_structure_locked(true)?);

        let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(reopened.workbook_structure_locked());
        assert!(reopened.read_only_recommended());
        assert_eq!(reopened.named_ranges()[0].name, "Sales_Total");
        assert_eq!(reopened.named_ranges()[0].first_cell, (0, 0, 0));
        assert_eq!(reopened.cell(0, 0, 1)?.value.unwrap().text, "7");
        assert!(reopened.rename_sheet(0, "Renamed").is_err());
        assert!(reopened.set_workbook_structure_locked(false)?);
        assert!(reopened.rename_sheet(0, "Renamed")?);
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn date_system_and_recalculate_on_save_reopen_as_workbook_options() -> Result<(), Error> {
    use crate::{CellValue, new_workbook};
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Formula("DATE(1904,1,1)"))?;
    book.set_cell(0, 0, 1, CellValue::Number(40000.))?;
    assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "1462");
    assert!(book.set_1904_date_system(true)?);
    assert!(book.set_calculate_on_save(true)?);
    let book = WorkbookSession::open(book.save_bytes_for_filename("Settings.xlsx")?.into())?;
    assert!(book.uses_1904_date_system());
    assert!(book.calculate_on_save());
    assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "0");
    assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "40000");
    Ok(())
}
