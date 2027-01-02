use std::collections::{BTreeMap, HashSet};

use gridcraft_engine::formula::fold_name;

use super::{
    CellEdit, CellKind, CellState, CellValue, WorkbookSession, parse_range, range_reference,
};
use super::{CellMerge, El, LazyPackage, Local, PACKAGE_LIMITS, grid, qualified, trees};
use crate::{
    Error, Workbook,
    editing::{
        Parts,
        session::clipboard_metadata::table_movement::{
            CONTENT_TYPES, STRICT, STRICT_RELS, TABLE_CONTENT, TRANSITIONAL, TRANSITIONAL_RELS,
            attach_table, namespace, workbook_max_table_id,
        },
    },
};

const MAX_HEADING_LENGTH: usize = 255;

impl WorkbookSession {
    /// Create a table over the selected rectangle and return its generated name.
    ///
    /// Headerless tables treat every selected cell as data. When the first row is a
    /// header, the table fills blank headings and makes duplicate headings unique.
    pub fn create_table(
        &mut self,
        sheet: usize,
        range: CellMerge,
        first_row_is_header: bool,
    ) -> Result<String, Error> {
        let physical = self.sheet_at(sheet);
        self.check_layout_target(physical, range.first_row, range.first_col)?;
        grid::coordinate(range.last_row, range.last_col)?;
        if range.first_row > range.last_row
            || range.first_col > range.last_col
            || first_row_is_header && range.first_row == range.last_row
        {
            return Err(Error::Edit(
                "Select a rectangular range with at least one data row.",
            ));
        }
        if self
            .sheet_tables(sheet)
            .any(|(_, table)| range.overlaps(table.range))
        {
            return Err(Error::Edit("A table cannot overlap an existing table."));
        }
        if self
            .sheet_layout(sheet)
            .is_some_and(|layout| layout.merges.iter().any(|&merge| range.overlaps(merge)))
        {
            return Err(Error::Edit("Unmerge the cells before creating a table."));
        }
        let from = (physical, range.first_row, 0);
        let to = (physical, range.last_row, u32::MAX);
        if self
            .model
            .array_owners
            .range(from..=to)
            .any(|(&(_, _, column), _)| (range.first_col..=range.last_col).contains(&column))
            || self
                .changes
                .spill_values
                .range(from..=to)
                .any(|(&(_, _, column), _)| (range.first_col..=range.last_col).contains(&column))
        {
            return Err(Error::Edit(
                "Select a range without spilled or array formulas.",
            ));
        }

        let original = if first_row_is_header {
            (range.first_col..=range.last_col)
                .map(|column| self.read_table_heading(sheet, range.first_row, column))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![None; (range.last_col - range.first_col + 1) as usize]
        };
        let names = unique_headings(&original)?;
        let edits = if first_row_is_header {
            names
                .iter()
                .zip(&original)
                .enumerate()
                .filter_map(|(index, (name, previous))| {
                    (previous.as_ref() != Some(name)).then_some(CellEdit {
                        sheet,
                        row: range.first_row,
                        column: range.first_col + index as u32,
                        value: CellValue::Text(name),
                    })
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let mut draft = self.clone();
        if !edits.is_empty() {
            draft.edit_cells(&edits)?;
        }
        let bytes = draft.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let (name, bytes) = create_table_parts(
            &draft,
            &bytes,
            &parts,
            sheet,
            range,
            first_row_is_header,
            &names,
        )?;
        self.install_structural_bytes(bytes)?;
        Ok(name)
    }

    fn read_table_heading(
        &self,
        sheet: usize,
        row: u32,
        col: u32,
    ) -> Result<Option<String>, Error> {
        let cell = self.cell(sheet, row, col)?;
        if cell.state == CellState::Blank {
            return Ok(None);
        }
        let invalid_heading = Error::Edit(
            "Table headings must be plain text. Create a table without headings to keep the first row as data.",
        );
        let heading = cell
            .value
            .filter(|value| {
                cell.state == CellState::Literal
                    && cell.formula.is_none()
                    && value.kind == CellKind::Text
            })
            .ok_or(invalid_heading)?;
        if heading.text.encode_utf16().count() > MAX_HEADING_LENGTH {
            return Err(Error::Edit("A table heading cannot exceed 255 characters."));
        }
        if heading.text.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(heading.text))
    }
}

fn unique_headings(original: &[Option<String>]) -> Result<Vec<String>, Error> {
    let mut occupied: HashSet<_> = original
        .iter()
        .flatten()
        .map(|name| fold_name(name))
        .collect();
    let mut used = HashSet::new();
    original
        .iter()
        .enumerate()
        .map(|(index, heading)| {
            if let Some(name) = heading
                && used.insert(fold_name(name))
            {
                return Ok(name.clone());
            }
            let fallback = format!("Column{}", index + 1);
            let base = heading.as_deref().unwrap_or(&fallback);
            if occupied.insert(fold_name(base)) {
                used.insert(fold_name(base));
                return Ok(base.to_owned());
            }
            for number in 2..=u32::MAX {
                let suffix = format!("_{number}");
                // Keep the original Unicode characters intact while respecting Excel's UTF-16 limit.
                let mut remaining = MAX_HEADING_LENGTH - suffix.len();
                let prefix: String = base
                    .chars()
                    .take_while(|character| {
                        if character.len_utf16() > remaining {
                            return false;
                        }
                        remaining -= character.len_utf16();
                        true
                    })
                    .collect();
                let candidate = format!("{prefix}{suffix}");
                let key = fold_name(&candidate);
                if occupied.insert(key.clone()) {
                    used.insert(key);
                    return Ok(candidate);
                }
            }
            Err(Error::TooLarge)
        })
        .collect()
}

fn create_table_parts(
    book: &WorkbookSession,
    bytes: &[u8],
    parts: &Parts,
    sheet: usize,
    range: CellMerge,
    has_header: bool,
    headings: &[String],
) -> Result<(String, Vec<u8>), Error> {
    let path = parts
        .sheets
        .get(sheet)
        .and_then(Option::as_deref)
        .ok_or(Error::UnsupportedEdit)?;
    let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
    let (mut worksheet, _) = trees(&mut package, path)?;
    if worksheet
        .child_attr(Local("autoFilter"), "ref")
        .and_then(parse_range)
        .is_some_and(|filter| range.overlaps(filter))
    {
        return Err(Error::Edit(
            "Remove the worksheet filter before creating a table over it.",
        ));
    }
    let (sheet_namespace, relation_namespace) = match namespace(&worksheet) {
        Some(TRANSITIONAL) => (TRANSITIONAL, TRANSITIONAL_RELS),
        Some(STRICT) => (STRICT, STRICT_RELS),
        _ => {
            return Err(Error::Edit(
                "This worksheet uses an unsupported Excel XML namespace.",
            ));
        }
    };
    let id = workbook_max_table_id(&mut package, parts)?
        .checked_add(1)
        .ok_or(Error::TooLarge)?;
    let name = next_table_name(book, id)?;
    let table = table_element(sheet_namespace, &name, id, range, has_header, headings);
    let mut types = trees(&mut package, CONTENT_TYPES)?.0;
    let existing_overrides: HashSet<_> = types
        .children(Local("Override"))
        .filter_map(|item| item.attr("PartName"))
        .map(opc::normalize)
        .collect();
    let dir = opc::dir_of(&parts.main);
    let target = (id..=u32::MAX)
        .map(|number| format!("tables/table{number}.xml"))
        .map(|tail| {
            if dir.is_empty() {
                tail
            } else {
                format!("{dir}/{tail}")
            }
        })
        .find(|candidate| {
            !package.has(candidate) && !existing_overrides.contains(&opc::normalize(candidate))
        })
        .ok_or(Error::TooLarge)?;
    let rel_path = opc::rels_path(path);
    let has_rels = package.has(&rel_path);
    let mut relations = if has_rels {
        trees(&mut package, &rel_path)?.0
    } else {
        El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
    };
    let used_ids: HashSet<_> = relations
        .children(Local("Relationship"))
        .filter_map(|item| item.attr("Id"))
        .collect();
    let rid = (1..=u32::MAX)
        .map(|number| format!("rIdSkafTable{number}"))
        .find(|id| !used_ids.contains(id.as_str()))
        .ok_or(Error::TooLarge)?;
    relations.push(
        El::new(qualified(&relations, "Relationship"))
            .with_attr("Id", &rid)
            .with_attr("Type", format!("{relation_namespace}/table"))
            .with_attr("Target", opc::relative(path, &target)),
    );
    attach_table(&mut worksheet, relation_namespace, &rid)?;
    types.push(
        El::new(qualified(&types, "Override"))
            .with_attr("PartName", format!("/{target}"))
            .with_attr("ContentType", TABLE_CONTENT),
    );
    let mut replacements = BTreeMap::from([
        (opc::normalize(path), opc::encode_xml(&worksheet)),
        (opc::normalize(CONTENT_TYPES), opc::encode_xml(&types)),
    ]);
    let mut additions = BTreeMap::from([(target, opc::encode_xml(&table))]);
    if has_rels {
        replacements.insert(opc::normalize(&rel_path), opc::encode_xml(&relations));
    } else {
        additions.insert(rel_path, opc::encode_xml(&relations));
    }
    Ok((
        name,
        opc::rewrite_parts_with_additions(bytes, &PACKAGE_LIMITS, replacements, additions)?,
    ))
}

fn next_table_name(book: &WorkbookSession, first: u32) -> Result<String, Error> {
    let occupied: HashSet<_> = (0..book.sheet_names().len())
        .flat_map(|sheet| {
            book.sheet_tables(sheet)
                .map(|(_, table)| fold_name(&table.name))
        })
        .chain(
            book.model
                .parts
                .formula_names
                .iter()
                .map(|name| fold_name(&name.name)),
        )
        .collect();
    (first..=u32::MAX)
        .map(|id| format!("Table{id}"))
        .find(|name| !occupied.contains(&fold_name(name)))
        .ok_or(Error::TooLarge)
}

fn table_element(
    namespace: &str,
    name: &str,
    id: u32,
    range: CellMerge,
    has_header: bool,
    headings: &[String],
) -> El {
    let reference = range_reference(range);
    let mut table = El::new("table")
        .with_attr("xmlns", namespace)
        .with_attr("id", id)
        .with_attr("name", name)
        .with_attr("displayName", name)
        .with_attr("ref", &reference)
        .with_attr("headerRowCount", u32::from(has_header))
        .with_attr("totalsRowShown", 0);
    if has_header {
        table.push(El::new("autoFilter").with_attr("ref", reference));
    }
    let mut columns = El::new("tableColumns").with_attr("count", headings.len());
    for (index, heading) in headings.iter().enumerate() {
        columns.push(
            El::new("tableColumn")
                .with_attr("id", index + 1)
                .with_attr("name", heading),
        );
    }
    table.push(columns);
    table.push(
        El::new("tableStyleInfo")
            .with_attr("name", "TableStyleMedium2")
            .with_attr("showFirstColumn", 0)
            .with_attr("showLastColumn", 0)
            .with_attr("showRowStripes", 1)
            .with_attr("showColumnStripes", 0),
    );
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_table_with_unique_headings_and_preserves_data_after_reopening() -> Result<(), Error>
    {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        for (row, column, value) in [
            (0, 0, CellValue::Text("Amount")),
            (0, 1, CellValue::Text("amount")),
            (0, 2, CellValue::Text("Amount_2")),
            (1, 0, CellValue::Number(9.)),
            (2, 0, CellValue::Number(12.)),
            (1, 1, CellValue::Formula("A2+2")),
            (2, 3, CellValue::Text("Body data")),
        ] {
            book.set_cell(0, row, column, value)?;
        }
        let range = parse_range("A1:D3").unwrap();
        assert_eq!(book.create_table(0, range, true)?, "Table1");
        let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        let (_, table) = reopened.sheet_tables(0).next().unwrap();
        assert_eq!(table.range, range);
        assert!(table.has_header);
        assert_eq!(
            table.column_names,
            ["Amount", "amount_3", "Amount_2", "Column4"]
        );
        assert_eq!(reopened.cell(0, 0, 1)?.value.unwrap().text, "amount_3");
        assert_eq!(reopened.cell(0, 0, 3)?.value.unwrap().text, "Column4");
        assert_eq!(reopened.cell(0, 2, 3)?.value.unwrap().text, "Body data");
        assert_eq!(reopened.cell(0, 1, 1)?.formula.as_deref(), Some("A2+2"));
        assert!(reopened.auto_filter(0, 0, 0).is_some());
        Ok(())
    }

    #[test]
    fn headerless_table_keeps_the_first_data_row_and_multiple_table_parts() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Number(8.))?;
        book.set_cell(0, 0, 1, CellValue::Formula("A1+1"))?;
        let first = parse_range("A1:B2").unwrap();
        assert!(book.create_table(0, first, true).is_err());
        assert_eq!(book.sheet_tables(0).count(), 0);
        assert_eq!(book.create_table(0, first, false)?, "Table1");
        assert!(
            book.create_table(0, parse_range("B2:C4").unwrap(), false)
                .is_err()
        );
        let second = parse_range("E1:F2").unwrap();
        assert_eq!(book.create_table(0, second, true)?, "Table2");
        let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        let tables: Vec<_> = reopened.sheet_tables(0).map(|(_, table)| table).collect();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].range, first);
        assert_eq!(tables[1].range, second);
        assert_ne!(tables[0].part, tables[1].part);
        assert!(!tables[0].has_header);
        assert!(reopened.auto_filter(0, 0, 0).is_none());
        assert!(reopened.auto_filter(0, 0, 4).is_some());
        assert_eq!(reopened.cell(0, 0, 0)?.value.unwrap().text, "8");
        assert_eq!(reopened.cell(0, 0, 1)?.formula.as_deref(), Some("A1+1"));
        Ok(())
    }
}
