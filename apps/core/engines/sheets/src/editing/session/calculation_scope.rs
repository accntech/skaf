use std::sync::Arc;

use super::{Error, FormulaPhase, WorkbookSession};

impl WorkbookSession {
    /// Refresh formulas on one worksheet, using the current values of other sheets.
    pub fn recalculate_sheet(&mut self, position: usize) -> Result<usize, Error> {
        if position >= self.sheet_names().len() {
            return Err(Error::SheetIndex(position));
        }
        if !self.has_cell_grid(position) {
            return Err(Error::UnsupportedEdit);
        }
        let worksheet = self.sheet_at(position);
        let changes = Arc::make_mut(&mut self.changes);
        let dirty = self
            .model
            .programs
            .keys()
            .filter(|key| key.0 == worksheet && !changes.edits.contains_key(key))
            .chain(changes.programs.keys().filter(|key| key.0 == worksheet))
            .map(|&key| (key, FormulaPhase::Ready))
            .collect();
        self.recalculated =
            self.model
                .calculate_scope(changes, dirty, self.order.as_deref(), Some(worksheet));
        changes.refresh_calculation |= self.recalculated > 0;
        Ok(self.recalculated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::formula::Scalar;
    use crate::{CellValue, new_workbook};

    #[test]
    fn calculates_the_reordered_sheet_and_keeps_other_sheet_caches() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let peer = book.add_sheet()?;
        book.edit_cell(peer, 0, 0, CellValue::Formula("4+3"))?;
        book.edit_cell(0, 0, 0, CellValue::Formula("Sheet2!A1+1"))?;
        book.edit_cell(0, 0, 1, CellValue::Formula("A1*2"))?;
        assert!(book.move_sheet(peer, 0)?);

        let first = book.sheet_at(0);
        let second = book.sheet_at(1);
        Arc::make_mut(&mut book.changes)
            .results
            .insert((first, 0, 0), Scalar::Number(11.));
        Arc::make_mut(&mut book.changes)
            .results
            .insert((second, 0, 0), Scalar::Number(3.));
        let snapshot = book.clone();
        assert!(book.shares_content_snapshot(&snapshot));
        assert_eq!(book.recalculate_sheet(1)?, 2);
        assert!(!book.shares_content_snapshot(&snapshot));
        assert_eq!(snapshot.cell(1, 0, 0)?.value.unwrap().text, "3");
        assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "11");
        assert_eq!(book.cell(1, 0, 0)?.value.unwrap().text, "12");
        assert_eq!(book.cell(1, 0, 1)?.value.unwrap().text, "24");
        assert!(matches!(
            book.recalculate_sheet(2),
            Err(Error::SheetIndex(2))
        ));
        Ok(())
    }
}
