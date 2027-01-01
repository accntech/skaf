use super::structure::{del_col, del_row};
use super::{CmdError, CmdResult, Paragraph, Path, Pos, RevisionKind, Selection, Session, StoryRef, Value, sel_result};
use crate::CellRange;
use crate::cmd::{anchored_text_boxes_before_delete, controls, new_revision, repair_deleted_text_boxes, track_delete_as};

/// Backspace removes a whole row or column selection. Other selections fall through to clearing text.
pub(crate) fn backspace_cells(s: &mut Session) -> Option<CmdResult> {
    let range = s.cell_range()?;
    let (table, _, _) = s.sel.drag.end.path.cell()?;
    if range.story != s.sel.drag.end.story || range.table != table {
        return None;
    }
    let shape = s.doc.table(range.story, &table)?;
    let delete = if range.cols == (0, shape.cols().saturating_sub(1)) {
        del_row
    } else if range.rows == (0, shape.rows.len().saturating_sub(1)) {
        del_col
    } else {
        return None;
    };
    let multicell = shape.rows.iter().flat_map(|row| &row.cells).nth(1).is_some();
    if multicell && range.cells(shape).len() < 2 {
        return None;
    }
    let anchors = anchored_text_boxes_before_delete(s);
    let result = delete(s, &Value::Null);
    if result.is_ok()
        && let Some(anchors) = anchors
    {
        repair_deleted_text_boxes(s, &anchors);
    }
    s.clear_column_block();
    Some(result)
}

/// Clear the same set of cells selected by Copy, including the grid widened by merged cells.
pub(in crate::cmd) fn clear_range_cells(s: &mut Session, range: &CellRange) -> Result<(), CmdError> {
    let Some(shape) = s.doc.table(range.story, &range.table) else { return Ok(()) };
    let (first, end, found) = shape.slice_bounds(range.rows, range.cols);
    let spans = if found {
        let range = CellRange { bounds: crate::doc_state::GridBounds { cols: (first, end.saturating_sub(1)), ..range.bounds }, ..range.clone() };
        selected_spans(s, &range)
    } else {
        Vec::new()
    };
    if guard_delete(s, &spans)?.is_none() {
        for (start, end) in spans.iter().rev().filter(|(start, end)| start != end) {
            s.doc.delete_range(start, end)?;
        }
    }
    s.clear_column_block();
    if let Some((first, _)) = spans.first() {
        s.sel = Selection::caret(s.doc.clamp(first));
    }
    Ok(())
}

/// Delete clears cell contents and retains the end-of-cell paragraph formatting.
pub(crate) fn clear_cells(s: &mut Session) -> Option<CmdResult> {
    if s.doc.settings.track_changes {
        return None;
    }
    let range = s.cell_range()?;
    s.doc.table(range.story, &range.table)?;
    let spans = selected_spans(s, range);
    let depth = range.table.0.len() + 2;
    let anchors = anchored_text_boxes_before_delete(s);
    let result = clear_selected(s, depth, &spans);
    if result.is_ok()
        && let Some(anchors) = anchors
    {
        repair_deleted_text_boxes(s, &anchors);
    }
    Some(result)
}

fn selected_spans(s: &Session, range: &CellRange) -> Vec<(Pos, Pos)> {
    let Some(shape) = s.doc.table(range.story, &range.table) else { return Vec::new() };
    let cells: Vec<_> = range.cells(shape).into_iter().map(|(row, cell)| cell_prefix(&range.table, row, cell)).collect();
    text_spans(s, range.story, &cells)
}

fn clear_selected(s: &mut Session, depth: usize, spans: &[(Pos, Pos)]) -> CmdResult {
    let first_block = |p: &Pos| {
        let mut path = p.path.0[..depth].to_vec();
        path.push(0);
        Pos::new(p.story, Path(path), 0)
    };
    validate_deletions(s, spans)?;
    for (start, end) in spans.iter().rev() {
        let Some(format) = s.doc.para_at(end).map(|para| (para.props.clone(), para.mark.clone())) else { continue };
        s.doc.delete_range(start, end)?;
        let first = first_block(start);
        let only_block = s.doc.container(first.story, &first.path).is_some_and(|blocks| blocks.len() == 1);
        if only_block && let Ok(para) = s.doc.para_mut(first.story, &first.path) {
            (para.props, para.mark) = format;
            para.touch();
        }
    }
    let caret = spans.first().map_or_else(|| s.sel.drag.end.clone(), |(first, _)| s.doc.clamp(&first_block(first)));
    s.sel = Selection::caret(caret);
    s.clear_rectangular_selection();
    s.goal_x = None;
    s.clear_pending_formatting();
    controls::restore_placeholder(s)?;
    sel_result(s)
}

pub(super) fn cell_prefix(table: &Path, row: usize, cell: usize) -> Vec<u32> {
    let mut path = table.0.clone();
    path.extend([row as u32, cell as u32]);
    path
}

/// Collect first and last editable positions beneath each requested path prefix.
pub(super) fn text_spans(s: &Session, story: StoryRef, prefixes: &[Vec<u32>]) -> Vec<(Pos, Pos)> {
    if prefixes.is_empty() {
        return Vec::new();
    }
    let paths = s.doc.para_paths(story);
    prefixes
        .iter()
        .filter_map(|prefix| {
            // Document paths are sorted. All descendants sort together immediately after the prefix.
            let first = paths.partition_point(|path| path.0.as_slice() < prefix.as_slice());
            let remaining = &paths[first..];
            let count = remaining.partition_point(|path| path.0.starts_with(prefix));
            let last = remaining.get(count.checked_sub(1)?)?.clone();
            let off = s.doc.para(story, &last).map_or(0, Paragraph::len);
            Some((Pos::new(story, remaining.first()?.clone(), 0), Pos::new(story, last, off)))
        })
        .collect()
}

fn validate_deletions(s: &mut Session, spans: &[(Pos, Pos)]) -> Result<(), CmdError> {
    if let Some((start, _)) = spans.first() {
        controls::check_deletions(s, start.story, spans.iter().map(|(start, end)| (start, end)))?;
    }
    Ok(())
}

/// Validate every range before editing. When tracking, preserve table structure and mark live text.
pub(super) fn guard_delete(s: &mut Session, spans: &[(Pos, Pos)]) -> Result<Option<Value>, CmdError> {
    validate_deletions(s, spans)?;
    if !s.doc.settings.track_changes {
        return Ok(None);
    }
    match span_contents(s, spans) {
        SpanContents::Empty => return Ok(None),
        SpanContents::Deleted => {
            let message = "The table's text is already marked deleted. Accept or reject the change before continuing.";
            s.status = message.into();
            return Err(CmdError::Failed(message.into()));
        }
        SpanContents::Live => {}
    }
    let revision = new_revision(s, RevisionKind::Delete);
    for (start, end) in spans.iter().rev() {
        track_delete_as(s, start, end, revision)?;
    }
    if let Some((first, _)) = spans.first() {
        s.sel = Selection::caret(s.doc.clamp(first));
    }
    sel_result(s).map(Some)
}

#[derive(Clone, Copy)]
enum SpanContents {
    Empty,
    Deleted,
    Live,
}

fn span_contents(s: &Session, spans: &[(Pos, Pos)]) -> SpanContents {
    let mut contents = SpanContents::Empty;
    for (start, end) in spans {
        for path in s.doc.paths_between(start, end) {
            let Some(para) = s.doc.para(start.story, &path) else { continue };
            let left = if path == start.path { start.off } else { 0 };
            let right = if path == end.path { end.off } else { para.len() };
            for (range, character) in para.run_ranges() {
                if range.end > left && range.start < right && !range.is_empty() {
                    if character.del.is_none() {
                        return SpanContents::Live;
                    }
                    contents = SpanContents::Deleted;
                }
            }
        }
    }
    contents
}
