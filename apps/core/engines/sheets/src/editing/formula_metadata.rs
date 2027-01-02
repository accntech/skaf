//! Project workbook metadata used by formula evaluation. The OOXML package
//! and any staged edits remain the source for saving.
use std::sync::Arc;

use gridcraft_engine::{
    core::{CellRef, DateSystem, RangeRef},
    model::{DefinedName, Sheet, Table, TableColumn, TotalsFn, Workbook},
};
use xml_tree::El;

use super::session::SheetTable;

/// Formula names also include constants, named formulas and sheet-local names
/// that don't appear in the Go To range list.
pub(super) fn defined_names(book: &El) -> Vec<DefinedName> {
    book.child("x:definedNames")
        .into_iter()
        .flat_map(|names| names.children("x:definedName"))
        .filter_map(|entry| {
            let name = entry.attr("name")?;
            let scope = match entry.attr("localSheetId") {
                Some(sheet) => Some(sheet.parse().ok()?),
                None => None,
            };
            let text = entry.deep_text();
            let body = text.trim();
            Some(DefinedName {
                name: name.to_owned(),
                scope,
                formula: super::formula_file::from_file(body.strip_prefix('=').unwrap_or(body)),
                hidden: matches!(entry.attr("hidden"), Some("1" | "true")),
                comment: entry.attr("comment").unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

pub(super) fn workbook<'a>(
    sheet_names: &[String],
    date_1904: bool,
    names: &[DefinedName],
    tables: impl IntoIterator<Item = (usize, &'a SheetTable)>,
) -> Workbook {
    let mut book = Workbook::new();
    book.sheets = sheet_names
        .iter()
        .map(|name| Arc::new(Sheet::new(name)))
        .collect();
    if date_1904 {
        book.date_system = DateSystem::D1904;
    }
    book.names = names.to_vec();
    for (index, (sheet, table)) in tables.into_iter().enumerate() {
        if let Some(target) = book.sheet_mut(sheet) {
            target
                .tables
                .push(calculation_table(index as u32 + 1, table));
        }
    }
    book
}

fn calculation_table(id: u32, source: &SheetTable) -> Table {
    let r = source.range;
    Table {
        id,
        name: source.name.clone(),
        range: RangeRef::new(
            CellRef::new(r.first_row, r.first_col),
            CellRef::new(r.last_row, r.last_col),
        ),
        header_row: source.has_header,
        totals_row: source.has_totals,
        columns: source
            .column_names
            .iter()
            .map(|name| TableColumn {
                name: name.clone(),
                totals: TotalsFn::None,
                totals_label: None,
                formula: None,
                unique_name: None,
                xml: None,
            })
            .collect(),
        style: String::new(),
        banded_rows: false,
        banded_cols: false,
        first_col: false,
        last_col: false,
        filter_button: false,
        filter: Vec::new(),
        table_type: None,
        connection_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::{calc::evaluate, core::Value};

    #[test]
    fn formula_names_keep_sheet_scope_and_hidden_constants() {
        let xml = br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><definedNames>
            <definedName name="Rate" hidden="1">=2</definedName>
            <definedName name="Rate" localSheetId="1">3</definedName>
            <definedName name="Ignore" localSheetId="bad">10</definedName>
        </definedNames></workbook>"#;
        let names = defined_names(&crate::editing::options().parse(xml).unwrap());
        assert_eq!(names.len(), 2);
        assert!(names[0].hidden);
        let book = workbook(&["One".into(), "Two".into()], true, &names, []);
        assert_eq!(book.date_system, DateSystem::D1904);
        for (sheet, result) in [(0, 4.), (1, 6.)] {
            assert_eq!(
                evaluate(&book, sheet, CellRef::new(0, 0), "Rate*2"),
                Value::Number(result)
            );
        }
    }
}
