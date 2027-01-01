//! Plan a grid paste before adopting any clipboard media. A false result
//! lets the general paste command handle nested or non-rectangular content.
use crate::{CmdError, Selection, Session};
use document::{
    Block, Cell, InlineObject, Path, Pos, Row, StoryRef,
    edit::Fragment,
    para::Wrap,
    props::{CellProps, VMerge},
    table::{MAX_COLS, MAX_ROWS},
};

#[derive(Clone, Copy, Default)]
pub(super) enum Appearance {
    #[default]
    Copied,
    Local,
}

impl Appearance {
    fn transfer(self, target: &mut CellProps, source: &CellProps) {
        if let Self::Copied = self {
            // Formatting travels independently of layout and revision IDs.
            target.borders = source.borders;
            target.diagonal_borders.clone_from(&source.diagonal_borders);
            target.shading_record = source.shading_record;
            target.shading = source.shading;
            target.theme_fill = source.theme_fill;
            target.partial_margins = source.partial_margins;
            target.margins = source.margins;
            target.valign = source.valign;
            target.hide_mark = source.hide_mark;
            target.no_wrap_set = source.no_wrap_set;
            target.no_wrap = source.no_wrap;
            target.text_direction_set = source.text_direction_set;
            target.text_direction = source.text_direction;
        }
    }
}

struct ClipboardGrid {
    index: usize,
    width: usize,
    height: usize,
    merged: bool,
}

fn supported_content(cell: &Cell) -> bool {
    cell.boundary.markers().is_empty()
        && !cell.blocks.is_empty()
        && cell.blocks.iter().all(|block| {
            let Block::Text(p) = block.as_ref() else { return false };
            p.section.is_none()
                && p.objects.iter().all(|object| matches!(object, InlineObject::Image {ole:None, float, ..} if float.wrap == Wrap::Inline))
        })
}

fn contiguous(row: &Row) -> bool {
    row.props.exceptions.is_none() && row.first_grid() == 0 && row.grid_after() == 0
}

impl ClipboardGrid {
    fn inspect(fragment: &Fragment) -> Option<Self> {
        let mut active =
            fragment.blocks.iter().enumerate().filter(|(_, block)| !matches!(block, Block::Text(p) if p.objects.is_empty() && p.is_empty()));
        let (index, Block::Grid(source)) = active.next()? else {
            return None;
        };
        let height = source.rows.len();
        if active.next().is_some() || !source.boundary.markers().is_empty() || !(1..=MAX_ROWS).contains(&height) {
            return None;
        }
        // A continued merge needs the exact same interval directly above it.
        // Remember the next eligible row per start column, avoiding row scans.
        let mut links = [(0usize, 0usize); MAX_COLS];
        let mut width = 0;
        let mut merged = false;
        for (y, row) in source.rows.iter().enumerate() {
            if !contiguous(row) || !row.boundary.markers().is_empty() || row.cells.is_empty() {
                return None;
            }
            let mut x = 0usize;
            for cell in &row.cells {
                let n = cell.span();
                let end = x.checked_add(n)?;
                if end > MAX_COLS || !supported_content(cell) {
                    return None;
                }
                let state = cell.props.vmerge;
                if state == VMerge::Continue && links[x] != (y, n) {
                    return None;
                }
                if state != VMerge::None {
                    links[x] = (y + 1, n);
                }
                merged |= n != 1 || state != VMerge::None;
                x = end;
            }
            if y == 0 {
                width = x
            } else if x != width {
                return None;
            }
        }
        Some(Self { index, width, height, merged })
    }
}

// Replacing a cell discards all of its children. Reject that operation if
// it could detach a control or a separate story, including in nested tables.
fn replaceable(cell: &Cell, remaining: usize) -> bool {
    remaining > 0
        && cell.boundary.markers().is_empty()
        && cell.blocks.iter().all(|b| match b.as_ref() {
            Block::Text(p) => {
                p.objects.iter().all(|o| !matches!(o, InlineObject::ControlStart { .. } | InlineObject::ControlEnd) && o.text_boxes().is_empty())
            }
            Block::Grid(t) => {
                t.boundary.markers().is_empty()
                    && t.rows.iter().all(|r| r.boundary.markers().is_empty() && r.cells.iter().all(|c| replaceable(c, remaining - 1)))
            }
        })
}

#[derive(PartialEq)]
struct Anchor {
    path: Path,
    story: StoryRef,
    row: usize,
    column: usize,
}

enum Operation {
    Splice,
    Replace { rows: usize, columns: usize },
}

impl Anchor {
    fn caret(editor: &Session) -> Option<Self> {
        let at = &editor.sel.drag.end;
        let (path, row, column) = at.path.cell()?;
        Some(Self { path, story: at.story, row, column })
    }
    fn choose(&self, editor: &Session, grid: &ClipboardGrid, at_caret: bool) -> Option<Operation> {
        let table = editor.doc.table(self.story, &self.path)?;
        let nc = table.grid.len();
        let nr = table.rows.len();
        let first = table.rows.get(self.row)?;
        if self.column >= nc || nc > MAX_COLS || nr > MAX_ROWS || (nc == 1 && grid.width > 1) {
            return None;
        }
        let insert = at_caret && nc > 1 && self.column == 0 && grid.width == nc;
        let bottom = self.row.checked_add(grid.height)?;
        let right = self.column.checked_add(grid.width)?;
        if insert {
            if nr.checked_add(grid.height)? > MAX_ROWS || first.cells.iter().any(|c| c.props.vmerge == VMerge::Continue) {
                return None;
            }
        } else if grid.merged || !table.boundary.markers().is_empty() || bottom > MAX_ROWS || right > MAX_COLS {
            return None;
        }
        for (y, row) in table.rows.iter().enumerate() {
            if !contiguous(row) || row.cells.len() > nc {
                return None;
            }
            if insert {
                if row.cells.iter().map(Cell::span).sum::<usize>() != nc {
                    return None;
                }
                continue;
            }
            if row.cells.len() != nc || !row.boundary.markers().is_empty() {
                return None;
            }
            for (x, cell) in row.cells.iter().enumerate() {
                if cell.span() != 1 || cell.props.vmerge != VMerge::None || !cell.boundary.markers().is_empty() {
                    return None;
                }
                if (self.row..bottom).contains(&y) && (self.column..right).contains(&x) && !replaceable(cell, 17) {
                    return None;
                }
            }
        }
        Some(if insert { Operation::Splice } else { Operation::Replace { rows: bottom, columns: right } })
    }

    fn commit(self, editor: &mut Session, fragment: &Fragment, grid: ClipboardGrid, op: Operation, paint: Appearance) -> Result<bool, CmdError> {
        let mut blocks = editor.doc.adopt_fragment(fragment);
        let Some(Block::Grid(source)) = blocks.get_mut(grid.index) else {
            return Err(CmdError::Failed("Copy the table again before pasting.".into()));
        };
        let destination = editor.doc.table_mut(self.story, &self.path)?;
        match op {
            Operation::Replace { rows, columns } => {
                for x in destination.grid.len()..columns {
                    destination.insert_col(x);
                }
                for y in destination.rows.len()..rows {
                    destination.insert_row(y, y - 1);
                }
                for (target, original) in destination.rows[self.row..rows].iter_mut().zip(&mut source.rows) {
                    for (cell, content) in target.cells[self.column..columns].iter_mut().zip(&mut original.cells) {
                        paint.transfer(&mut cell.props, &content.props);
                        cell.blocks = std::mem::take(&mut content.blocks);
                    }
                }
            }
            Operation::Splice => {
                let template = &destination.rows[self.row];
                for row in &mut source.rows {
                    row.props.clone_from(&template.props);
                    row.props.header = false;
                    let (mut column, mut start, mut slot) = (0, 0, 0);
                    for cell in &mut row.cells {
                        while start + template.cells[slot].span() <= column {
                            start += template.cells[slot].span();
                            slot += 1;
                        }
                        let span = cell.span();
                        let mut props = template.cells[slot].props.clone();
                        if start != column || span != template.cells[slot].span() {
                            props.width = Some(destination.grid[column..column + span].iter().sum());
                            props.width_pct = None;
                        }
                        props.span = span as u32;
                        props.vmerge = cell.props.vmerge;
                        props.fmt_change = None;
                        props.merge_change = None;
                        paint.transfer(&mut props, &cell.props);
                        cell.props = props;
                        column += span;
                    }
                }
                destination.rows.splice(self.row..self.row, source.rows.drain(..));
            }
        }
        super::table::touch_cells(editor, &self.path)?;
        let mut path = self.path;
        path.0.extend([self.row as u32, self.column as u32, 0]);
        editor.sel = Selection::caret(Pos::new(self.story, path, 0));
        Ok(true)
    }
}

pub(super) fn paste_over_selection(editor: &mut Session, fragment: &Fragment) -> Result<bool, CmdError> {
    let Some(range) = editor.cell_range() else {
        return Ok(false);
    };
    if editor.doc.settings.track_changes || editor.doc.control_at(&editor.sel.ordered().0).is_some() {
        return Ok(false);
    }
    let Some(grid) = ClipboardGrid::inspect(fragment) else {
        return Ok(false);
    };
    let target = Anchor { story: range.story, path: range.table.clone(), row: range.rows.0, column: range.cols.0 };
    let Some(op) = target.choose(editor, &grid, false) else {
        return Ok(false);
    };
    target.commit(editor, fragment, grid, op, Appearance::Copied)?;
    editor.clear_pending_formatting();
    editor.goal_x = None;
    editor.clear_column_block();
    Ok(true)
}

pub(super) fn paste_cells_with_appearance(editor: &mut Session, fragment: &Fragment, paint: Appearance) -> Result<bool, CmdError> {
    if editor.doc.settings.track_changes || editor.cell_range().is_some() || !editor.sel.is_collapsed() {
        return Ok(false);
    }
    let Some(anchor) = Anchor::caret(editor) else {
        return Ok(false);
    };
    let Some(grid) = ClipboardGrid::inspect(fragment) else {
        return Ok(false);
    };
    let Some(initial) = anchor.choose(editor, &grid, true) else {
        return Ok(false);
    };
    if editor.doc.control_at(&editor.sel.drag.end).is_some_and(|s| s.control.showing_placeholder) {
        return Ok(false);
    }
    editor.forget_carried();
    if super::controls::prepare_edit(editor)?.is_some() {
        return Ok(false);
    }
    let Some(target) = Anchor::caret(editor) else {
        return Ok(false);
    };
    let op = if target == anchor {
        initial
    } else {
        let Some(updated) = target.choose(editor, &grid, true) else {
            return Ok(false);
        };
        updated
    };
    target.commit(editor, fragment, grid, op, paint)
}

pub fn paste_cells(editor: &mut Session, fragment: &Fragment) -> Result<bool, CmdError> {
    let appearance = Appearance::default();
    paste_cells_with_appearance(editor, fragment, appearance)
}
