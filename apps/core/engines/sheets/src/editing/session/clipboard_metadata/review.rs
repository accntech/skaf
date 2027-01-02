use std::collections::BTreeSet;

use crate::Error;

use super::WorkbookSession;

impl WorkbookSession {
    /// Return the logical positions of notes and comments on the worksheet.
    pub fn cell_comment_positions(&self, sheet: usize) -> Vec<(u32, u32)> {
        let physical = self.sheet_at(sheet);
        let mut cells = self
            .layout_for_sheet(physical)
            .into_iter()
            .flat_map(|layout| layout.comments.keys().copied())
            .collect::<BTreeSet<_>>();
        cells.extend(
            self.changes
                .comments
                .range((physical, 0, 0)..=(physical, u32::MAX, u32::MAX))
                .map(|(&(_, row, column), _)| (row, column)),
        );
        cells.retain(|&(row, column)| {
            !self
                .changes
                .removed_comments
                .contains(&(physical, row, column))
        });
        cells.into_iter().collect()
    }

    /// Stage removal of a cell note or comment thread and its worksheet marker.
    pub fn delete_cell_comment(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
    ) -> Result<bool, Error> {
        let physical = self.sheet_at(sheet);
        self.check_layout_target(physical, row, column)?;
        if self.sheet_protected(sheet) {
            return Err(Error::Edit("The worksheet is protected."));
        }
        if self.cell_comment_thread(sheet, row, column).is_none() {
            return Ok(false);
        }
        self.clear_cell_comments(sheet, &[(row, column)])?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_review_deletes_one_thread_and_preserves_other_notes() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        assert!(book.create_cell_note(0, 1, 0, "Prior note")?);
        assert!(book.create_threaded_comment(0, 2, 1, "A comment to delete")?);
        assert!(book.reply_to_cell_comment(0, 2, 1, "A reply to delete")?);
        assert_eq!(book.cell_comment_positions(0), [(1, 0), (2, 1)]);
        assert!(book.delete_cell_comment(0, 2, 1)?);
        assert!(!book.delete_cell_comment(0, 2, 1)?);
        let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(reopened.cell_comment_positions(0), [(1, 0)]);
        assert_eq!(reopened.cell_comment(0, 1, 0), Some("Prior note"));
        assert!(reopened.cell_comment_thread(0, 2, 1).is_none());
        Ok(())
    }
}
