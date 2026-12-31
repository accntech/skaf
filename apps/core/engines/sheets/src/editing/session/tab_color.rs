use super::{Arc, Error, WorkbookSession};

impl WorkbookSession {
    /// Return the effective RGB color of the worksheet tab at this position.
    pub fn sheet_tab_color(&self, position: usize) -> Option<u32> {
        let sheet = self.sheet_at(position);
        self.changes
            .tab_colors
            .get(&sheet)
            .copied()
            .unwrap_or_else(|| self.original_tab_color(sheet))
    }

    pub fn can_set_sheet_tab_color(&self, position: usize) -> bool {
        !self.model.parts.structure_locked && self.has_cell_grid(position)
    }

    /// Set a worksheet tab's RGB color, or clear it with `None`.
    pub fn set_sheet_tab_color(
        &mut self,
        position: usize,
        color: Option<u32>,
    ) -> Result<bool, Error> {
        let sheet = self.sheet_at(position);
        self.check_sheet(sheet)?;
        if self.model.parts.structure_locked {
            return Err(Error::Edit("The workbook structure is protected."));
        }
        if color.is_some_and(|rgb| rgb > 0xff_ffff) {
            return Err(Error::Edit("The tab color must be an RGB color."));
        }
        if self.sheet_tab_color(position) == color {
            return Ok(false);
        }

        let original = self.original_tab_color(sheet);
        let colors = &mut Arc::make_mut(&mut self.changes).tab_colors;
        if color == original {
            colors.remove(&sheet);
        } else {
            colors.insert(sheet, color);
        }
        Ok(true)
    }

    fn original_tab_color(&self, sheet: usize) -> Option<u32> {
        self.model.layouts.get(sheet)?.as_ref()?.tab_color
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CellValue;
    use crate::editing::grid::write_tab_color;
    use xml_tree::El;

    #[test]
    fn writing_tab_color_keeps_other_sheet_properties() {
        let properties = El::new("s:sheetPr")
            .with_attr("codeName", "Reports")
            .with_child(El::new("s:tabColor").with_attr("theme", "3"))
            .with_child(El::new("s:outlinePr"));
        let mut sheet = El::new("s:worksheet").with_child(properties);

        write_tab_color(&mut sheet, Some(0x123456));
        let properties = sheet.child("s:sheetPr").unwrap();
        let color = properties.child("s:tabColor").unwrap();
        assert_eq!(color.attr("rgb"), Some("FF123456"));
        assert_eq!(color.attr("theme"), None);
        assert_eq!(properties.attr("codeName"), Some("Reports"));

        write_tab_color(&mut sheet, None);
        let properties = sheet.child("s:sheetPr").unwrap();
        assert!(properties.child("s:tabColor").is_none());
        assert!(properties.child("s:outlinePr").is_some());
    }

    #[test]
    fn worksheet_tab_colors_survive_reorder_save_and_recovery() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        assert!(!book.set_sheet_tab_color(0, None)?);
        assert!(matches!(
            book.set_sheet_tab_color(1, Some(0x123456)),
            Err(Error::SheetIndex(1))
        ));
        assert!(book.set_sheet_tab_color(0, Some(0x123456))?);
        assert!(book.has_layout_edits());
        assert!(!book.set_sheet_tab_color(0, Some(0x123456))?);
        book.set_cell(0, 0, 0, CellValue::Text("Original worksheet"))?;
        let second = book.add_sheet()?;
        assert!(book.set_sheet_tab_color(second, Some(0xabcdef))?);
        book.set_cell(second, 0, 0, CellValue::Text("New worksheet"))?;
        assert!(book.move_sheet(second, 0)?);
        assert_eq!(book.sheet_tab_color(0), Some(0xabcdef));
        assert_eq!(book.sheet_tab_color(1), Some(0x123456));

        let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        let mut recovery = WorkbookSession::open(book.save_recovery_base()?.into())?;
        recovery.edit_cells(&book.draft_cells().collect::<Vec<_>>())?;
        for session in [&reopened, &recovery] {
            assert_eq!(session.sheet_tab_color(0), Some(0xabcdef));
            assert_eq!(session.sheet_tab_color(1), Some(0x123456));
            assert_eq!(session.cell(0, 0, 0)?.value.unwrap().text, "New worksheet");
            assert_eq!(
                session.cell(1, 0, 0)?.value.unwrap().text,
                "Original worksheet"
            );
        }

        assert!(reopened.set_sheet_tab_color(1, None)?);
        assert_eq!(reopened.sheet_tab_color(1), None);
        let saved = WorkbookSession::open(reopened.save_bytes()?.into())?;
        assert_eq!(saved.sheet_tab_color(0), Some(0xabcdef));
        assert_eq!(saved.sheet_tab_color(1), None);
        Ok(())
    }
}
