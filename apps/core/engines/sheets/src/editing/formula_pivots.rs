//! Resolve saved PivotTable reports for GETPIVOTDATA. Keep the report as
//! displayed until it is refreshed by the application that owns the pivot.
use super::formula::{Address, Scalar};
use gridcraft_engine::{
    core::{CellError, CellRef, Value},
    io::open_bytes,
    model::{Cell, PivotTable, Workbook},
    pivot::index_cells,
};
use std::sync::{Arc, OnceLock};

#[derive(Debug)]
pub(super) struct PivotReports {
    source: Option<(Arc<[u8]>, Vec<String>)>,
    index: OnceLock<Vec<(usize, PivotTable)>>,
}

impl PivotReports {
    pub(super) fn read(bytes: &Arc<[u8]>, has_caches: bool, source_names: &[String]) -> Self {
        Self {
            source: has_caches.then(|| (Arc::clone(bytes), source_names.to_vec())),
            index: OnceLock::new(),
        }
    }
    fn build_index(bytes: &[u8], source_names: &[String]) -> Vec<(usize, PivotTable)> {
        let Ok((book, _)) = open_bytes("workbook.xlsx", bytes) else {
            return Vec::new();
        };
        let mut reports = Vec::new();
        for (sheet_index, sheet) in book.sheets.iter().enumerate() {
            let Some(source_sheet) = source_names.iter().position(|name| name == &sheet.name)
            else {
                continue;
            };
            for table in &sheet.pivots {
                if table.data_index.cells().is_none() {
                    let Ok(cells) = index_cells(&book, sheet_index, table) else {
                        continue;
                    };
                    table.data_index.set_cells(cells);
                }
                reports.push((source_sheet, table.clone()));
            }
        }
        reports
    }

    pub(super) fn project(
        &self,
        target: &mut Workbook,
        position: impl Fn(usize) -> usize,
        lookup: impl Fn(Address) -> Scalar,
    ) {
        let Some((source, names)) = &self.source else {
            return;
        };
        for (sheet, table) in self.index.get_or_init(|| Self::build_index(source, names)) {
            let (Some(range), Some(cells), Some(target_sheet)) = (
                table.last_range,
                table.data_index.cells(),
                target.sheet_mut(position(*sheet)),
            ) else {
                continue;
            };
            target_sheet.pivots.push(table.clone());
            for cell in cells {
                let coord = CellRef::new(
                    range.start.row.saturating_add(cell.row),
                    range.start.col.saturating_add(cell.col),
                );
                if !range.contains(coord) {
                    continue;
                }
                let value = match lookup((*sheet, coord.row, coord.col)) {
                    Scalar::Number(n) => Value::number(n),
                    Scalar::Boolean(b) => Value::Bool(b),
                    Scalar::Text(s) => Value::from(s),
                    Scalar::Blank => Value::Empty,
                    Scalar::Error(e) => {
                        Value::Error(CellError::parse(e).unwrap_or(CellError::Value))
                    }
                    Scalar::Unknown => Value::Error(CellError::Calc),
                };
                if let Some(existing) = target_sheet.cells.get_mut(coord) {
                    existing.value = value;
                } else {
                    target_sheet.cells.set(coord, Cell::value(value));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, WorkbookSession};
    use gridcraft_engine::{
        io::save_bytes,
        model::{PivotField, PivotFunc, PivotValue},
        pivot::refresh,
    };

    #[test]
    fn looks_up_an_item_and_grand_total_from_an_imported_report()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut original = Workbook::new();
        let sheet = original.sheet_mut(0).unwrap();
        let source = [
            [Value::from("Region"), Value::from("Sales")],
            [Value::from("East"), Value::Number(3.)],
            [Value::from("West"), Value::Number(5.)],
            [Value::from("East"), Value::Number(7.)],
        ];
        for (r, row) in source.into_iter().enumerate() {
            for (c, value) in row.into_iter().enumerate() {
                sheet
                    .cells
                    .set(CellRef::new(r as u32, c as u32), Cell::value(value));
            }
        }
        sheet.pivots.push(PivotTable {
            id: 1,
            name: "SalesByRegion".into(),
            source: "Sheet1!A1:B4".into(),
            anchor: CellRef::new(0, 3),
            rows: vec![PivotField {
                source_col: "Region".into(),
                ..Default::default()
            }],
            values: vec![PivotValue {
                source_col: "Sales".into(),
                name: "Sum of Sales".into(),
                func: PivotFunc::Sum,
                ..Default::default()
            }],
            ..Default::default()
        });
        refresh(&mut original, 0, 0, false)?;
        let bytes = save_bytes(&original, "regional-sales.xlsx")?;
        let mut session = WorkbookSession::open(bytes.into())?;
        session.edit_cell(
            0,
            0,
            7,
            CellValue::Formula(r#"GETPIVOTDATA("Sales",D1,"Region","East")"#),
        )?;
        session.edit_cell(
            0,
            1,
            7,
            CellValue::Formula(r#"GETPIVOTDATA("Sum of Sales",D1)"#),
        )?;
        assert_eq!(session.grid_cell(0, 0, 7)?.unwrap().text, "10");
        assert_eq!(session.grid_cell(0, 1, 7)?.unwrap().text, "15");
        let reopened = WorkbookSession::open(session.save_bytes()?.into())?;
        assert_eq!(reopened.grid_cell(0, 0, 7)?.unwrap().text, "10");
        Ok(())
    }
}
