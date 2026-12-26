//! Structural table commands and caret placement after a grid edit.

use std::collections::BTreeSet;

use serde_json::Value;
use skaf_docs_model::{Block, Paragraph, Path, Pos, Table};

use super::{
    cells::{cell, selected_cells},
    clear::{cell_prefix, guard_delete, text_spans},
    layout::{fix_caret, sync_cell_widths},
};
use crate::cmd::sel_result;
use crate::{CmdError, CmdResult, Selection, Session, p};

fn selected_rows(session: &Session) -> BTreeSet<usize> {
    selected_cells(session).into_iter().map(|(row, _)| row).collect()
}

pub(in crate::cmd) fn row(session: &mut Session, below: bool) -> CmdResult {
    let (address, focus_row, focus_cell) = cell(session)?;
    let count = selected_rows(session).len().max(1);
    let insertion = focus_row + usize::from(below);
    let table = session.doc.table_mut(session.sel.drag.end.story, &address)?;
    for _ in 0..count {
        table.insert_row(insertion, focus_row);
    }
    fix_caret(session, &address, insertion, focus_cell)
}

pub(in crate::cmd) fn col(session: &mut Session, right: bool) -> CmdResult {
    let (address, row, index) = cell(session)?;
    let table = session.doc.table_mut(session.sel.drag.end.story, &address)?;
    let grid_start = table.grid_col(row, index);
    let offset = if right { table.rows.get(row).and_then(|row| row.cells.get(index)).map_or(1, |cell| cell.span()) } else { 0 };
    let original_cols = table.grid.len();
    let original_width = table.total_width();
    table.insert_col(grid_start.saturating_add(offset));
    let inserted_width = table.total_width();
    if table.grid.len() > original_cols && original_width > 0. && inserted_width.is_finite() && inserted_width > 0. {
        let scale = original_width / inserted_width;
        for width in &mut table.grid {
            *width *= scale;
        }
    }
    sync_cell_widths(table);
    fix_caret(session, &address, row, index + usize::from(right))
}

pub(super) fn del_row(session: &mut Session, _: &Value) -> CmdResult {
    let (address, focus_row, _) = cell(session)?;
    let story = session.sel.drag.end.story;
    let rows = selected_rows(session);
    if session.doc.table(story, &address).is_none_or(|table| rows.len() >= table.rows.len()) {
        return delete_table_at(session, &address);
    }
    let prefixes: Vec<_> = rows
        .iter()
        .map(|&row| {
            let mut prefix = address.0.clone();
            prefix.push(row as u32);
            prefix
        })
        .collect();
    let affected = text_spans(session, story, &prefixes);
    if let Some(result) = guard_delete(session, &affected)? {
        return Ok(result);
    }
    let table = session.doc.table_mut(story, &address)?;
    for row in rows.into_iter().rev() {
        table.delete_row(row);
    }
    fix_caret(session, &address, focus_row, 0)
}

pub(super) fn del_col(session: &mut Session, _: &Value) -> CmdResult {
    let (address, focus_row, focus_cell) = cell(session)?;
    let story = session.sel.drag.end.story;
    let table = session.doc.table(story, &address).ok_or_else(|| CmdError::Failed("no table".into()))?;
    if table.grid.len() < 2 {
        return delete_table_at(session, &address);
    }
    let mut remove = vec![false; table.grid.len()];
    for (row, index) in selected_cells(session) {
        let start = table.grid_col(row, index).min(remove.len());
        let span = table.rows.get(row).and_then(|row| row.cells.get(index)).map_or(1, |cell| cell.span());
        let end = start.saturating_add(span).min(remove.len());
        remove[start..end].fill(true);
    }
    if !remove.iter().any(|&selected| selected)
        && let Some(column) = remove.get_mut(table.grid_col(focus_row, focus_cell))
    {
        *column = true;
    }
    if remove.iter().all(|&selected| selected) {
        return delete_table_at(session, &address);
    }

    // Check the text in cells that disappear. A cell that keeps part of its
    // span retains its contents, including any protected controls.
    let mut prefixes = Vec::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        let mut cursor = row.first_grid().min(remove.len());
        for (index, cell) in row.cells.iter().enumerate() {
            let end = cursor.saturating_add(cell.span()).min(remove.len());
            if cursor < end && remove[cursor..end].iter().all(|&selected| selected) {
                prefixes.push(cell_prefix(&address, row_index, index));
            }
            cursor = end;
        }
    }
    let affected = text_spans(session, story, &prefixes);
    if let Some(result) = guard_delete(session, &affected)? {
        return Ok(result);
    }
    let table = session.doc.table_mut(story, &address)?;
    for (index, selected) in remove.into_iter().enumerate().rev() {
        if selected {
            table.delete_col(index);
        }
    }
    if table.rows.is_empty() {
        return delete_table_at(session, &address);
    }
    fix_caret(session, &address, focus_row, focus_cell.saturating_sub(1))
}

pub(super) fn del_table(session: &mut Session, _: &Value) -> CmdResult {
    delete_table_at(session, &cell(session)?.0)
}

pub(in crate::cmd) fn selected_table(session: &Session) -> Option<Path> {
    let entire_grid = session.cell_range().filter(|range| {
        session
            .doc
            .table(range.story, &range.table)
            .is_some_and(|table| (range.rows, range.cols) == ((0, table.rows.len().saturating_sub(1)), (0, table.cols().saturating_sub(1))))
    });
    entire_grid.map(|range| range.table.clone()).or_else(|| {
        let (start, end) = session.sel.ordered();
        session.doc.whole_table(&start, &end)
    })
}

pub(in crate::cmd) fn delete_table_at(session: &mut Session, address: &Path) -> CmdResult {
    let story = session.sel.drag.end.story;
    let affected = text_spans(session, story, std::slice::from_ref(&address.0));
    if let Some(result) = guard_delete(session, &affected)? {
        return Ok(result);
    }
    session.doc.remove_block(story, address)?;
    let target = Pos::new(story, address.clone(), 0);
    session.sel = Selection::caret(session.doc.clamp(&target));
    sel_result(session)
}

pub(super) fn merge(session: &mut Session, _: &Value) -> CmdResult {
    let (address, _, _) = cell(session)?;
    let selection = selected_cells(session);
    if selection.len() < 2 {
        return Err(CmdError::Failed("Select at least two cells to merge.".into()));
    }
    let (top, bottom, left, right) = selection.iter().fold((usize::MAX, 0, usize::MAX, 0), |(top, bottom, left, right), &(row, col)| {
        (top.min(row), bottom.max(row), left.min(col), right.max(col))
    });
    let table = session.doc.table_mut(session.sel.drag.end.story, &address)?;
    let begin = table.grid_col(top, left);
    let trailing_span = table.rows.get(top).and_then(|row| row.cells.get(right)).map_or(1, |cell| cell.span());
    let last = table.grid_col(top, right) + trailing_span - 1;
    table.merge(top, bottom, begin, last);
    fix_caret(session, &address, top, left)
}

fn grid_target(table: &Table, row: usize, cell: usize) -> (usize, usize) {
    (table.vertical_extent(row, cell).map_or(row, |(first, _)| first), table.grid_col(row, cell))
}

/// Return one grid address per selected cell, using the origin of a vertical merge.
pub fn split_targets(session: &Session) -> Vec<(usize, usize)> {
    let Some(table) = cell(session).ok().and_then(|(address, _, _)| session.doc.table(session.sel.drag.end.story, &address)) else {
        return Vec::new();
    };
    let mut targets = selected_cells(session)
        .into_iter()
        .filter_map(|(row, index)| {
            table.rows.get(row)?.cells.get(index)?;
            Some(grid_target(table, row, index))
        })
        .collect::<Vec<_>>();
    targets.sort_unstable();
    targets.dedup();
    targets
}

/// One split request can target a merged area or a set of independent cells.
/// Grid positions remain valid when we work from the last column back to the first.
struct Division {
    across: usize,
    down: usize,
    joined: bool,
}

impl Division {
    fn check_rows(&self, available: usize) -> Result<(), CmdError> {
        if self.down <= available {
            return Ok(());
        }
        Err(CmdError::Params(format!("The number must be between 1 and {available}.")))
    }

    fn apply(&self, table: &mut Table, (row, column): (usize, usize)) -> Result<(), CmdError> {
        let Some(index) = table.cell_at_grid(row, column) else { return Ok(()) };
        if let Some((_, height)) = table.vertical_extent(row, index)
            && height > 1
        {
            if (self.across, self.down) == (1, 1) && !self.joined {
                return Ok(());
            }
            self.check_rows(height)?;
            if !height.is_multiple_of(self.down) {
                return Err(CmdError::Params(format!("Choose a whole number that divides {height} evenly.")));
            }
        }
        if table.split_cell_grid(row, index, self.across, self.down) {
            Ok(())
        } else {
            Err(CmdError::Failed(format!("Select fewer than {} new rows to stay within the table's row limit.", self.down)))
        }
    }
}

pub(super) fn split(session: &mut Session, request: &Value) -> CmdResult {
    let mut cells = split_targets(session);
    let dimension = |key, default| p::u64(request, key).unwrap_or(default).clamp(1, 63) as usize;
    let plan = Division {
        down: dimension("rows", 1),
        across: dimension("columns", 2),
        joined: cells.len() > 1 && p::bool(request, "mergeFirst") != Some(false),
    };
    if plan.joined {
        plan.check_rows(selected_rows(session).len())?;
        merge(session, &Value::Null)?;
        cells.clear();
    }
    let (path, row, cell_index) = cell(session)?;
    let table = session.doc.table_mut(session.sel.drag.end.story, &path)?;
    let origin = match cells.as_slice() {
        [] => grid_target(table, row, cell_index),
        [only] => *only,
        [first, ..] => {
            if plan.down != 1 {
                return Err(CmdError::Params("Set `rows` to 1 when splitting several cells individually.".into()));
            }
            *first
        }
    };
    if cells.len() <= 1 {
        plan.apply(table, origin)?;
    } else {
        cells.sort_unstable_by_key(|&(row, col)| (col, row));
        for address in cells.into_iter().rev() {
            plan.apply(table, address)?;
        }
    }
    let new_index = table.cell_at_grid(origin.0, origin.1).unwrap_or(cell_index);
    fix_caret(session, &path, origin.0, new_index)
}

pub(super) fn split_table(session: &mut Session, _: &Value) -> CmdResult {
    let (path, at, _) = cell(session)?;
    if at == 0 {
        return Err(CmdError::Failed("The split needs a row after the first.".into()));
    }
    let parent = session.sel.drag.end.story;
    let start = path.last();
    if start > u32::MAX as usize - 2 {
        return Err(CmdError::Failed("table address exceeds the block limit".into()));
    }
    let second = session.doc.table_mut(parent, &path)?.split_off(at);
    let added = [Block::Text(Paragraph::new()), Block::Grid(second)];
    let separator = path.with_last(start + 1);
    for (address, block) in [&separator, &path.with_last(start + 2)].into_iter().zip(added) {
        session.doc.insert_block(parent, address, block)?;
    }
    session.sel = Selection::caret(Pos::new(parent, separator, 0));
    sel_result(session)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use skaf_docs_model::{Document, StoryRef};

    use super::*;

    #[test]
    fn deleting_a_leading_grid_gap_preserves_the_protected_cell_next_to_it() {
        let mut session = Session::new(Document::new());
        session.run("insert.table", &json!({"rows": 2, "cols": 3})).unwrap();
        let address = Path(vec![0]);
        let in_cell = |row, cell, off| Pos::new(StoryRef::Body, Path(vec![0, row, cell, 0]), off);
        let rows = &mut session.doc.table_mut(StoryRef::Body, &address).unwrap().rows;
        rows[0].cells.remove(0);
        rows[0].props.grid_before = 1;
        session.sel = Selection::caret(in_cell(0, 0, 0));
        session.run("text.insert", &json!({"text": "locked"})).unwrap();
        session.sel = Selection::new(in_cell(0, 0, 0), in_cell(0, 0, 3));
        session.run("developer.richText", &json!({"tag": "preserve"})).unwrap();
        session.run("developer.properties", &json!({"control": "preserve", "lockDelete": true})).unwrap();

        session.sel = Selection::caret(in_cell(1, 0, 0));
        session.run("table.deleteColumn", &Value::Null).unwrap();
        let table = session.doc.table(StoryRef::Body, &address).unwrap();
        assert_eq!(table.grid.len(), 2);
        assert_eq!(table.rows[0].props.grid_before, 0);
        assert_eq!(table.rows[0].cells.len(), 2);
        assert_eq!(session.doc.control_ranges(StoryRef::Body).len(), 1);
        assert!(session.run("table.deleteColumn", &Value::Null).is_err());
    }
}
