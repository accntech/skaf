use serde::{Deserialize, Serialize};

use super::*;
use crate::editing::style::excel_col_width_to_px;

pub(super) mod hyperlink_move;
pub(super) mod links;
mod movement;
mod review;
pub(super) mod table_movement;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipboardComment {
    pub(in crate::editing) root: ClipboardMessage,
    pub(in crate::editing) replies: Vec<ClipboardMessage>,
    pub(in crate::editing) threaded: bool,
    pub(in crate::editing) resolved: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::editing) struct ClipboardMessage {
    pub author: Option<String>,
    pub text: String,
    pub timestamp: Option<String>,
}

impl WorkbookSession {
    pub fn clipboard_comment(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
    ) -> Option<ClipboardComment> {
        let comment = self.cell_comment_thread(sheet, row, column)?;
        let snapshot = |message: &comments::CommentMessage| ClipboardMessage {
            author: message.author.clone(),
            text: message.text.clone(),
            timestamp: message.timestamp.and_then(|value| {
                value
                    .format(&time::format_description::well_known::Rfc3339)
                    .ok()
            }),
        };
        Some(ClipboardComment {
            root: snapshot(&comment.root),
            replies: comment.replies.iter().map(snapshot).collect(),
            threaded: comment.is_thread(),
            resolved: comment.is_resolved(),
        })
    }

    pub fn paste_cell_comments(
        &mut self,
        sheet: usize,
        entries: &[(u32, u32, ClipboardComment)],
    ) -> Result<bool, Error> {
        if entries.is_empty() {
            return Ok(false);
        }
        let mut next = self.clone();
        let mut sheet_id = next.sheet_at(sheet);
        if next
            .model
            .parts
            .sheets
            .get(sheet_id)
            .and_then(Option::as_deref)
            .is_none()
        {
            next = Self::open(next.save_bytes()?.into())?;
            next.base = WorkbookBase::Rebased;
            sheet_id = next.sheet_at(sheet);
        }
        for (row, column, comment) in entries {
            next.check_layout_target(sheet_id, *row, *column)?;
            let worksheet = next
                .model
                .parts
                .sheets
                .get(sheet_id)
                .and_then(Option::as_deref)
                .ok_or(Error::UnsupportedEdit)?;
            let (record, parts) = comments::paste_comment(
                (*row, *column),
                comment,
                &next.model.parts.main,
                worksheet,
                &next.model.bytes,
                &next.changes.comment_parts,
                next.cell_comment_thread(sheet, *row, *column),
            )?;
            let changes = Arc::make_mut(&mut next.changes);
            changes.removed_comments.remove(&(sheet_id, *row, *column));
            changes
                .comments
                .insert((sheet_id, *row, *column), Arc::new(record));
            changes.comment_parts.extend(parts);
        }
        *self = next;
        Ok(true)
    }

    fn clear_cell_comments(&mut self, sheet: usize, entries: &[(u32, u32)]) -> Result<(), Error> {
        if entries.is_empty() {
            return Ok(());
        }
        let index = self.sheet_at(sheet);
        let worksheet = self
            .model
            .parts
            .sheets
            .get(index)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        for &(row, column) in entries {
            self.check_layout_target(index, row, column)?;
            let Some(existing) = self.cell_comment_thread(sheet, row, column) else {
                continue;
            };
            let removal = comments::clear_comment(
                (row, column),
                existing,
                worksheet,
                &self.model.bytes,
                &self.changes.comment_parts,
            )?;
            let changes = Arc::make_mut(&mut self.changes);
            changes.comments.remove(&(index, row, column));
            changes.removed_comments.insert((index, row, column));
            changes.comment_parts.extend(removal);
        }
        Ok(())
    }

    pub fn paste_column_widths(
        &mut self,
        sheet: usize,
        widths: &[(u32, f64)],
    ) -> Result<bool, Error> {
        let id = self.sheet_at(sheet);
        if let Some(rules) = self.check_sheet(id)? {
            rules.check_protection()?;
        }
        let mut layout = self.layout_for_sheet(id).cloned().unwrap_or_default();
        let mut units = BTreeMap::new();
        for &(column, pixels) in widths {
            grid::coordinate(0, column)?;
            if !pixels.is_finite() || !(0. ..=2000.).contains(&pixels) {
                return Err(Error::Edit(
                    "The clipboard contains an invalid column width.",
                ));
            }
            let width = ((pixels / 7. * 256.).round() as u32).min(255 * 256);
            if width == 0 {
                layout.hidden_cols.insert(column);
            } else {
                layout.hidden_cols.remove(&column);
                layout
                    .col_widths_px
                    .insert(column, excel_col_width_to_px(f64::from(width) / 256.));
            }
            units.insert(column, width);
        }
        if units.is_empty() {
            return Ok(false);
        }
        let changes = Arc::make_mut(&mut self.changes);
        changes
            .clipboard_columns
            .entry(id)
            .or_default()
            .extend(units);
        changes.layouts.insert(id, Arc::new(layout));
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_widths_and_threaded_comments_round_trip() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.create_threaded_comment(0, 0, 0, "Opening balance")?;
        book.reply_to_cell_comment(0, 0, 0, "Reconciled")?;
        let comment = book
            .clipboard_comment(0, 0, 0)
            .ok_or(Error::UnsupportedEdit)?;
        book.create_cell_note(0, 1, 1, "Prior note")?;
        book.paste_cell_comments(0, &[(1, 1, comment)])?;
        book.format_cells(0, (0, 1), (0, 1), |style| {
            style.set_builtin_number_format(14)
        })?;
        book.paste_column_widths(0, &[(1, 124.), (2, 0.)])?;
        let copy = WorkbookSession::open(book.save_bytes()?.into())?;
        let layout = copy.sheet_layout(0).ok_or(Error::UnsupportedEdit)?;
        assert_eq!(layout.col_width_px(1), 124.);
        assert!(layout.hidden_cols.contains(&2));
        assert_eq!(
            copy.resolved_cell_style(0, 0, 1)
                .ok_or(Error::UnsupportedEdit)?
                .num_fmt_id,
            14
        );
        let thread = copy
            .cell_comment_thread(0, 1, 1)
            .ok_or(Error::UnsupportedEdit)?;
        assert!(thread.is_thread());
        assert_eq!(thread.root.text, "Opening balance");
        assert_eq!(thread.replies.len(), 1);
        assert_eq!(thread.replies[0].text, "Reconciled");
        assert_eq!(thread.root.author.as_deref(), Some("Skaf"));
        Ok(())
    }

    #[test]
    fn external_paste_links_cache_cells_and_reopen_without_source_file() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        #[cfg(windows)]
        let path = Path::new("C:\\missing\\old # books.xlsx");
        #[cfg(not(windows))]
        let path = Path::new("/missing/old # books.xlsx");
        book.paste_external_links(
            &[0],
            path,
            "Other Sheet",
            &[((1, 2), (0, 1), CellValue::Number(13.))],
        )?;
        let copy = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(
            copy.cell(0, 1, 2)?
                .value
                .ok_or(Error::UnsupportedEdit)?
                .text,
            "13"
        );
        assert_eq!(copy.external_workbooks().len(), 1);
        assert!(
            copy.external_workbooks()[0]
                .target
                .ends_with("old%20%23%20books.xlsx")
        );
        Ok(())
    }

    use std::path::Path;

    #[test]
    fn moves_cells_between_workbooks_rewrites_both_sets_of_formulas_and_moves_notes()
    -> Result<(), Error> {
        let mut source = WorkbookSession::open(crate::new_workbook()?.into())?;
        let mut destination = WorkbookSession::open(crate::new_workbook()?.into())?;
        source.edit_cell(0, 0, 0, CellValue::Number(10.))?;
        source.edit_cell(0, 1, 0, CellValue::Number(20.))?;
        source.edit_cell(0, 0, 1, CellValue::Formula("$A$1+A2"))?;
        source.edit_cell(0, 0, 2, CellValue::Formula("A1+1"))?;
        source.create_cell_note(0, 0, 0, "Moved note")?;
        #[cfg(windows)]
        let (source_path, destination_path) = (
            Path::new("C:\\source.xlsx"),
            Path::new("C:\\destination.xlsx"),
        );
        #[cfg(not(windows))]
        let (source_path, destination_path) =
            (Path::new("/source.xlsx"), Path::new("/destination.xlsx"));
        source.move_cells_to_workbook(
            0,
            CellMerge {
                first_row: 0,
                last_row: 0,
                first_col: 0,
                last_col: 1,
            },
            Some(source_path),
            &mut destination,
            0,
            (2, 3),
            Some(destination_path),
        )?;
        let source = WorkbookSession::open(source.save_bytes()?.into())?;
        let destination = WorkbookSession::open(destination.save_bytes()?.into())?;
        assert_eq!(source.cell(0, 0, 0)?.state, CellState::Blank);
        assert_eq!(source.cell_comment(0, 0, 0), None);
        assert_eq!(
            source
                .cell(0, 0, 2)?
                .value
                .ok_or(Error::UnsupportedEdit)?
                .text,
            "11"
        );
        assert_eq!(destination.cell_comment(0, 2, 3), Some("Moved note"));
        assert_eq!(
            destination
                .cell(0, 2, 4)?
                .value
                .ok_or(Error::UnsupportedEdit)?
                .text,
            "30"
        );
        Ok(())
    }

    #[test]
    fn moves_whole_merges_hyperlinks_and_partial_formula_ranges_across_workbooks()
    -> Result<(), Error> {
        use xml_tree::El;
        let mut source = WorkbookSession::open(crate::new_workbook()?.into())?;
        let mut destination = WorkbookSession::open(crate::new_workbook()?.into())?;
        source.edit_cell(0, 0, 0, CellValue::Number(5.))?;
        source.edit_cell(0, 1, 0, CellValue::Number(2.))?;
        source.edit_cell(0, 2, 0, CellValue::Number(3.))?;
        source.edit_cell(0, 0, 3, CellValue::Formula("SUM(A1:A3)"))?;
        let merge = CellMerge {
            first_row: 0,
            last_row: 0,
            first_col: 0,
            last_col: 1,
        };
        source.merge_cells(0, merge, MergeMode::Across)?;
        let bytes = source.save_bytes()?;
        let part = source.model.parts.sheets[0]
            .as_deref()
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = crate::editing::trees(&mut package, part)?;
        let ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let list = El::new("hyperlinks").with_child(
            El::new("hyperlink")
                .with_attr("ref", "A1")
                .with_attr("xmlns:r", ns)
                .with_attr("r:id", "rIdCutHyperlink")
                .with_attr("tooltip", "Moved link"),
        );
        worksheet.push(list);
        let rels = El::new("Relationships")
            .with_attr("xmlns", opc::NS_RELATIONSHIPS)
            .with_child(
                El::new("Relationship")
                    .with_attr("Id", "rIdCutHyperlink")
                    .with_attr("Type", format!("{ns}/hyperlink"))
                    .with_attr("Target", "https://example.org/workbook")
                    .with_attr("TargetMode", "External"),
            );
        let linked = opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            [(opc::normalize(part), opc::encode_xml(&worksheet))].into(),
            [(opc::rels_path(part), opc::encode_xml(&rels))].into(),
        )?;
        let mut source = WorkbookSession::open(linked.into())?;
        #[cfg(windows)]
        let target_path = Path::new("C:\\destination.xlsx");
        #[cfg(not(windows))]
        let target_path = Path::new("/destination.xlsx");
        source.move_cells_to_workbook(
            0,
            merge,
            None,
            &mut destination,
            0,
            (3, 2),
            Some(target_path),
        )?;
        assert!(
            source
                .sheet_layout(0)
                .ok_or(Error::UnsupportedEdit)?
                .merge_at(0, 0)
                .is_none()
        );
        assert!(source.cell_hyperlink(0, 0, 0).is_none());
        assert_eq!(
            source
                .cell(0, 0, 3)?
                .value
                .ok_or(Error::UnsupportedEdit)?
                .text,
            "10"
        );
        let target_layout = destination.sheet_layout(0).ok_or(Error::UnsupportedEdit)?;
        assert_eq!(
            target_layout.merge_at(3, 2),
            Some(CellMerge {
                first_row: 3,
                last_row: 3,
                first_col: 2,
                last_col: 3,
            })
        );
        assert_eq!(
            destination.cell_hyperlink(0, 3, 2),
            Some(&CellHyperlink::External(
                "https://example.org/workbook".to_owned()
            ))
        );
        Ok(())
    }
}
