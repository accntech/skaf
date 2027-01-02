use gridcraft_engine::{
    core::{CellRef, RangeRef},
    formula::{
        adjust::{Axis, Edit, adjust_if_changed},
        parse, print,
    },
};

use super::{CellMerge, WorkbookSession};

impl WorkbookSession {
    /// Rewrite workbook formulas whose references are affected by a cell deletion.
    pub fn deleted_formula_references(
        &self,
        sheet: usize,
        range: CellMerge,
        up: bool,
    ) -> impl Iterator<Item = (usize, u32, u32, String)> + '_ {
        let deletion = Edit::DeleteCells {
            axis: if up { Axis::Rows } else { Axis::Cols },
            range: RangeRef::new(
                CellRef::new(range.first_row, range.first_col),
                CellRef::new(range.last_row, range.last_col),
            ),
        };
        self.formula_positions()
            .filter_map(move |(host, row, column)| {
                let formula = self.cell(host, row, column).ok()?.formula?;
                let parsed = parse(formula.strip_prefix('=').unwrap_or(&formula)).ok()?;
                let changed = adjust_if_changed(
                    &parsed,
                    self.sheet_names().get(host)?,
                    self.sheet_names().get(sheet)?,
                    &deletion,
                )?;
                Some((host, row, column, print(&changed)))
            })
    }
}

impl WorkbookSession {
    /// Rewrite references to cells moved between worksheets, including formulas carried by the move.
    pub fn moved_between_sheets_formula_references(
        &self,
        source_sheet: usize,
        destination_sheet: usize,
        from: CellMerge,
        to: (u32, u32),
    ) -> impl Iterator<Item = (usize, u32, u32, String)> + '_ {
        use gridcraft_engine::formula::{Expr, SheetSel};

        self.formula_positions()
            .filter_map(move |(host, row, column)| {
                let source_name = self.sheet_names().get(source_sheet)?;
                let destination_name = self.sheet_names().get(destination_sheet)?;
                let formula = self.cell(host, row, column).ok()?.formula?;
                let parsed = parse(formula.strip_prefix('=').unwrap_or(&formula)).ok()?;
                let carried = host == source_sheet && from.contains(row, column);
                let moved = if carried {
                    parsed.clone().map(&mut |node| match node {
                        Expr::Ref(mut reference) if reference.sheet == SheetSel::Current => {
                            reference.sheet = SheetSel::Named(source_name.clone());
                            Expr::Ref(reference)
                        }
                        node => node,
                    })
                } else {
                    parsed.clone()
                };
                let edit = Edit::MoveToSheet {
                    from: RangeRef::new(
                        CellRef::new(from.first_row, from.first_col),
                        CellRef::new(from.last_row, from.last_col),
                    ),
                    to_sheet: destination_name.clone(),
                    to_row: to.0,
                    to_col: to.1,
                };
                let new_host = if carried {
                    destination_name
                } else {
                    self.sheet_names().get(host)?
                };
                let result =
                    adjust_if_changed(&moved, new_host, source_name, &edit).unwrap_or(moved);
                (result != parsed).then(|| (host, row, column, print(&result)))
            })
    }
}

mod shift;
