use document::{Block, Blocks, PARA_WALK_DEPTH};

use super::cells::{cell, cell_at, grid_cols, row_ends, selected_cells};
use super::{CmdError, CmdResult, Path, Pos, Selection, Session, StoryRef, Value, sel_result};
use crate::{CellRange, ColumnBlock};

/// Advance from the current cell to its row, table, and parent cell or story.
pub(crate) fn grow_select_all(s: &mut Session) -> Option<CmdResult> {
    let story = s.sel.drag.end.story;
    let (table, target) = if let Some(range) = s.cell_range().filter(|range| range.story == story) {
        let table = range.table.clone();
        let shape = s.doc.table(story, &table)?;
        let all_columns = range.cols == (0, shape.cols().saturating_sub(1));
        let all_rows = range.rows == (0, shape.rows.len().saturating_sub(1));
        if all_columns && all_rows {
            let (outer, row, cell) = table.cell()?;
            (outer, Some((row, Some(cell))))
        } else {
            let row = range.rows.0;
            let one_cell = !all_columns
                && row == range.rows.1
                && shape.rows.get(row).is_some_and(|cells| (0..cells.cells.len()).any(|cell| grid_cols(shape, row, cell) == range.cols));
            (table, one_cell.then_some((row, None)))
        }
    } else {
        let (start, end) = s.sel.ordered();
        let (table, row, cell) = start.path.cell()?;
        if end.path.cell().as_ref() != Some(&(table.clone(), row, cell)) {
            return None;
        }
        (table, Some((row, Some(cell))))
    };
    Some(select_cells(s, &table, target))
}

pub(super) fn select_cells(s: &mut Session, table: &Path, target: Option<(usize, Option<usize>)>) -> CmdResult {
    let story = s.sel.drag.end.story;
    let Some(shape) = s.doc.table(story, table) else { return sel_result(s) };
    let all_cols = (0, shape.cols().saturating_sub(1));
    let (rows, cols) = match target {
        Some((row, Some(cell))) => ((row, row), grid_cols(shape, row, cell)),
        Some((row, None)) => ((row, row), all_cols),
        None => ((0, shape.rows.len().saturating_sub(1)), all_cols),
    };
    select_range(s, story, table, rows, cols)
}

pub(super) fn select_column(s: &mut Session, _: &Value) -> CmdResult {
    let (table, row, cell) = cell(s)?;
    let story = s.sel.drag.end.story;
    let shape = s.doc.table(story, &table).ok_or_else(|| CmdError::Disabled("Place the cursor in a table.".into()))?;
    let columns = selected_cells(s).into_iter().fold(grid_cols(shape, row, cell), |(low, high), (row, cell)| {
        let (first, last) = grid_cols(shape, row, cell);
        (low.min(first), high.max(last))
    });
    select_range(s, story, &table, (0, shape.rows.len().saturating_sub(1)), columns)
}

/// Gather paragraph positions directly from selected cells, with the model's depth limit.
fn visit_cell_paragraphs(bl: &Blocks, path: &mut Vec<u32>, visit: &mut impl FnMut(&[u32], usize)) {
    if path.len() / 3 > PARA_WALK_DEPTH {
        return;
    }
    for (index, block) in bl.iter().enumerate() {
        path.push(index as u32);
        match block.as_ref() {
            Block::Text(paragraph) => visit(path, paragraph.len()),
            Block::Grid(nested) => {
                for (r, row) in nested.rows.iter().enumerate() {
                    for (c, cell) in row.cells.iter().enumerate() {
                        path.extend([r as u32, c as u32]);
                        visit_cell_paragraphs(&cell.blocks, path, visit);
                        path.truncate(path.len() - 2);
                    }
                }
            }
        }
        path.pop();
    }
}

/// Install a whole-cell selection and its per-paragraph edit segments.
pub(crate) fn select_range(s: &mut Session, story: StoryRef, table: &Path, rows: (usize, usize), cols: (usize, usize)) -> CmdResult {
    let shape = s.doc.table(story, table).ok_or_else(|| CmdError::Failed("Choose a position occupied by a table.".into()))?;
    let bound = |(a, b): (usize, usize), size: usize| {
        let last = size.saturating_sub(1);
        (a.min(b).min(last), a.max(b).min(last))
    };
    let rows = bound(rows, shape.rows.len());
    let cols = bound(cols, shape.cols());
    let stream = rows.0 == rows.1 || cols == (0, shape.cols().saturating_sub(1));
    let range = CellRange { story, table: table.clone(), bounds: crate::doc_state::GridBounds { rows, cols }, stream };
    let mut path = table.0.clone();
    let mut segments = Vec::new();
    let mut last_direct = None;
    for (row, cell) in range.cells(shape) {
        path.extend([row as u32, cell as u32]);
        visit_cell_paragraphs(&shape.rows[row].cells[cell].blocks, &mut path, &mut |steps, length| {
            let end = Pos::new(story, Path(steps.to_vec()), length);
            if steps.len() == table.0.len() + 3 {
                last_direct = Some(segments.len());
            }
            let start = Pos { off: 0, ..end.clone() };
            segments.push((start, end));
        });
        path.truncate(table.0.len());
    }
    let Some((first, last)) = segments.first().zip(segments.last()) else {
        return Err(CmdError::Failed("The selected area contains no cells.".into()));
    };
    let focus = last_direct.map_or(&last.1, |index| &segments[index].1);
    let sel = Selection::new(first.0.clone(), focus.clone());
    s.sel = sel.clone();
    s.column_selection = crate::session::ColumnSelectionState::Selected(ColumnBlock { sel, axes: Some(crate::doc_state::ColumnAxes(0.0, 0.0)), segments, cells: Some(range) });
    s.widened = None;
    s.goal_x = None;
    s.clear_pending_formatting();
    sel_result(s)
}

/// Extend a selection and retain its unwidened endpoints for the next movement.
pub(crate) fn extend_selection(s: &mut Session, to: Pos) {
    s.sel.drag.end = to;
    s.clear_column_block();
    s.widened = None;
    // A plain paragraph has no enclosing row. Keep the anchor in place on
    // the common shift-arrow path without allocating copies of both paths.
    let std::ops::Range { start: anchor, end: focus } = &s.sel.drag;
    if anchor.story == focus.story && (anchor.path.0.len() >= 3 || focus.path.0.len() >= 3) {
        let goal = s.goal_x;
        let before = s.sel.clone();
        widen(s, &before);
        s.goal_x = goal;
        s.widened = crate::session::Widened::capture(&s.sel, before);
    }
}

/// A forward extension out of a cell first selects its end mark.
pub(crate) fn select_cell_first(s: &mut Session, ends: &Selection, to: &Pos, cells: Option<&CellRange>) -> bool {
    let std::ops::Range { start: anchor, end: focus } = &ends.drag;
    if anchor.story != focus.story || to.story != focus.story || to <= focus {
        return false;
    }
    let common = anchor.path.0.iter().zip(&focus.path.0).take_while(|(a, b)| a == b).count();
    // A paragraph's final index is not part of any containing cell's path.
    let depth = common.min(anchor.path.0.len().saturating_sub(1)).min(focus.path.0.len().saturating_sub(1));
    let depth = depth - depth % 3;
    if depth == 0 || to.path.0.starts_with(&focus.path.0[..depth]) {
        return false;
    }
    let Some((table, row, cell)) = cell_at(&focus.path.0, depth - 3) else { return false };
    let Some(shape) = s.doc.table(focus.story, &table) else { return false };
    let cols = grid_cols(shape, row, cell);
    if cells.is_some_and(|range| range.story == focus.story && range.table == table && range.rows == (row, row) && range.cols == cols) {
        return false;
    }
    select_range(s, focus.story, &table, (row, row), cols).is_ok()
}

fn widen(s: &mut Session, ends: &Selection) {
    let std::ops::Range { start: anchor, end: focus } = &ends.drag;
    if anchor.story != focus.story {
        return;
    }
    let a = &anchor.path.0;
    let b = &focus.path.0;
    // A complete common triple identifies a containing table cell. Move straight to the first
    // level at which the selection crosses a cell, crosses a block, or reaches its paragraph.
    let level = a.as_chunks::<3>().0.iter().zip(b.as_chunks::<3>().0).take_while(|(a, b)| a == b).count() * 3;
    let Some((&a_block, &b_block)) = a.get(level).zip(b.get(level)) else { return };
    let story = focus.story;
    let (a_cell, b_cell) = (cell_at(a, level), cell_at(b, level));
    if a_block == b_block {
        if let (Some((table, ar, ac)), Some((_, br, bc))) = (a_cell, b_cell)
            && let Some(shape) = s.doc.table(story, &table)
        {
            let (a0, a1) = grid_cols(shape, ar, ac);
            let (b0, b1) = grid_cols(shape, br, bc);
            let _ = select_range(s, story, &table, (ar, br), (a0.min(b0), a1.max(b1)));
        }
        return;
    }
    let forward = a_block < b_block;
    if let Some((table, row, _)) = a_cell
        && let Some((start, end)) = row_ends(&s.doc, story, &table, row)
    {
        s.sel.drag.start = if forward { start } else { end };
    }
    if let Some((table, row, _)) = b_cell
        && let Some((start, end)) = row_ends(&s.doc, story, &table, row)
    {
        s.sel.drag.end = if forward { end } else { start };
    }
}
