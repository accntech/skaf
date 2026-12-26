//! Table drawing. Page hit tests borrow layout cells and allocate only
//! for the grid selected by the stroke.
use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::Value;
use skaf_docs_geom::Rect;
use skaf_docs_layout::{DocLayout, Placed};
use skaf_docs_model::{
    Block, Cell, Path, Pos, Row, StoryRef, Table,
    props::{HeightRule, VMerge},
    table::{MAX_COLS, MAX_ROWS},
};
use std::collections::BTreeMap;

mod edges;
pub use edges::{EraseTarget, erase_target};
#[cfg(test)]
mod tests;

pub const MIN_RECT: f32 = 12.;
pub const ERASER_REACH: f32 = 4.;
const CLEARANCE: f32 = 3.;
const MISS: &str = "Draw the line across a table cell.";
const BORDER: &str = "A border already occupies that position.";
const PARTIAL: &str = "Draw the line from one edge of the merged cell to the other.";

pub fn specs() -> Vec<CommandSpec> {
    let draw_spec = CommandSpec::new("table.draw", "Draw cell boundaries", "Insert › Tables", draw);
    let erase_spec = CommandSpec::new("table.eraser", "Erase cell borders", "Table Layout › Draw", edges::erase);
    let stroke = r#"{"page": n, "x0": pt, "y0": pt, "x1": pt, "y1": pt, "story"?: StoryRef} On a zero-based page, draw a rectangle of at least 12 × 12 points to create a table. A vertical or horizontal stroke splits the crossed cells."#;
    let eraser = r#"{"page": n, "x": pt, "y": pt} Pick a shared border within four points. Rectangular cells merge. Other shapes retain their cells with the edge hidden."#;
    vec![draw_spec.params(stroke), erase_spec.params(eraser)]
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Stroke<Coordinate = f32, Frame = Rect> {
    Rect(Frame),
    Cut(CutDirection, Coordinate, [Coordinate; 2]),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum CutDirection {
    Vertical,
    Horizontal,
}

impl Stroke {
    fn line((x0, y0): (f32, f32), (x1, y1): (f32, f32), (x, y): (f32, f32), horizontal: bool) -> Self {
        let (direction, fixed, (a, b)) = if horizontal { (CutDirection::Horizontal, y, (x0, x1)) } else { (CutDirection::Vertical, x, (y0, y1)) };
        Self::Cut(direction, fixed, [a.min(b), a.max(b)])
    }
}
type Slot = (usize, usize);
#[derive(Clone, Copy)]
struct Tile<'a> {
    story: StoryRef,
    owner: &'a Path,
    at: Slot,
    bounds: Rect,
}
impl Tile<'_> {
    fn contains(self, x: f32, y: f32) -> bool {
        let r = self.bounds;
        (r.x..=r.right()).contains(&x) && (r.y..=r.bottom()).contains(&y)
    }
}

fn tiles(doc: &DocLayout, page: usize) -> impl Iterator<Item = Tile<'_>> {
    doc.pages.get(page).into_iter().flat_map(|p| &p.items).filter_map(|item| {
        let Placed::Cell { rect, table, row, cell, story, .. } = item else { return None };
        Some(Tile { bounds: *rect, at: (*row, *cell), story: *story, owner: table })
    })
}

pub fn stroke(doc: &DocLayout, page: usize, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<Stroke> {
    let w = (x0 - x1).abs();
    let h = (y0 - y1).abs();
    if !(w.is_finite() && h.is_finite()) {
        return None;
    }
    let x = x0.midpoint(x1);
    let y = y0.midpoint(y1);
    let in_grid = tiles(doc, page).any(|tile| tile.contains(x, y) || tile.contains(x0, y0));
    if !in_grid {
        return (w >= MIN_RECT && h >= MIN_RECT).then(|| Stroke::Rect(Rect::new(x0.min(x1), y0.min(y1), w, h)));
    }
    if w.max(h) < 6. || w.min(h) > MIN_RECT.max(w.max(h) * 0.2) {
        return None;
    }
    Some(Stroke::line((x0, y0), (x1, y1), (x, y), w > h))
}

fn page(args: &Value) -> Result<usize, CmdError> {
    p::u64(args, "page").and_then(|v| usize::try_from(v).ok()).ok_or_else(|| CmdError::Params("Supply the number for `page`.".into()))
}
fn fail(msg: &str) -> CmdError {
    CmdError::Failed(msg.into())
}
fn draw(s: &mut Session, v: &Value) -> CmdResult {
    let n = page(v)?;
    let x = p::req_f32(v, "x0")?;
    let y = p::req_f32(v, "y0")?;
    let end = (p::req_f32(v, "x1")?, p::req_f32(v, "y1")?);
    let view = s.layout();
    let sheet = view.pages.get(n).ok_or_else(|| CmdError::Params(format!("no page {n}")))?;
    let mode = stroke(&view, n, x, y, end.0, end.1).ok_or_else(|| {
        fail("Draw a rectangle at least 12 points tall and wide outside a table. To split cells, draw a straight line horizontally or vertically through them.")
    })?;
    match mode {
        Stroke::Rect(r) => {
            let story = super::story_param(s, v);
            let point = view.hit(n, x, y, story).ok_or_else(|| fail("Choose a position with text to anchor the table."))?;
            create(s, s.doc.clamp(&point), r, sheet.body.x)
        }
        Stroke::Cut(direction, at, [first, last]) => cut(s, &view, n, direction == CutDirection::Vertical, at, first, last),
    }
}

fn create(s: &mut Session, point: Pos, rect: Rect, margin: f32) -> CmdResult {
    if point.path.cell().is_some() {
        return Err(fail("Draw the new table outside an existing table. Draw a line inside it to split its cells."));
    }
    let source = s.doc.para_at(&point).ok_or_else(|| fail("Choose a point inside a paragraph."))?;
    let length = source.len();
    let available = super::page::sect(s).text_width().max(18.);
    let width = rect.w.clamp(18., available);
    let mut table = Table::new(1, 1, width);
    table.props.width = Some(width);
    if rect.x > margin + 1. {
        table.props.indent = Some((rect.x - margin).min(available - width));
    }
    let row = &mut table.rows[0].props;
    row.height_rule = HeightRule::AtLeast;
    row.height = Some(rect.h.clamp(4., 1584.));
    let story = point.story;
    let mut location =
        if length > 0 && point.off > 0 { s.doc.split_paragraph(&Pos { off: length, ..point })?.paragraph.path } else { point.paragraph.path };
    s.doc.insert_block(story, &location, Block::Grid(table))?;
    location.0.extend([0, 0, 0]);
    s.sel = Selection::caret(Pos::new(story, location, 0));
    sel_result(s)
}

fn finish(s: &mut Session, story: StoryRef, path: &Path, (row, col): Slot) -> CmdResult {
    let mut at = path.clone();
    at.0.extend([row as u32, col as u32, 0]);
    s.sel = Selection::caret(s.doc.clamp(&Pos::new(story, at, 0)));
    super::table::touch_cells(s, path)?;
    sel_result(s)
}

fn cut(s: &mut Session, view: &DocLayout, n: usize, vertical: bool, line: f32, a: f32, b: f32) -> CmdResult {
    let center = a.midpoint(b);
    let intersects = |t: Tile<'_>| {
        let r = t.bounds;
        let (min, max, begin, end, size) = if vertical { (r.x, r.right(), r.y, r.bottom(), r.h) } else { (r.y, r.bottom(), r.x, r.right(), r.w) };
        line > min + CLEARANCE && line < max - CLEARANCE && b.min(end) - a.max(begin) >= size * 0.5
    };
    let middle = |t: Tile<'_>| if vertical { t.contains(line, center) } else { t.contains(center, line) };
    let target = tiles(view, n).filter(|t| middle(*t) || intersects(*t)).max_by_key(|t| (middle(*t), t.owner.0.len())).ok_or_else(|| fail(MISS))?;
    let (story, path) = (target.story, target.owner);
    let mut hits = BTreeMap::new();
    let mut bands = BTreeMap::<usize, (f32, f32)>::new();
    for tile in tiles(view, n).filter(|t| t.story == story && t.owner == path) {
        if intersects(tile) {
            hits.entry(tile.at).or_insert(tile.bounds);
        }
        if !vertical {
            let band = bands.entry(tile.at.0).or_insert((tile.bounds.y, tile.bounds.bottom()));
            band.0 = band.0.min(tile.bounds.y);
            band.1 = band.1.max(tile.bounds.bottom());
        }
    }
    let Some((&start, &rect)) = hits.first_key_value() else { return Err(fail(MISS)) };
    let focus = if vertical { columns(s.doc.table_mut(story, path)?, line, start, rect, &hits)? } else { rows(s, story, path, line, &hits, &bands)? };
    finish(s, story, path, focus)
}

fn boundary(t: &Table, row: usize, grid: usize) -> Option<usize> {
    t.cell_at_grid(row, grid).filter(|c| t.grid_col(row, *c) == grid)
}
fn continuation(t: &Table, row: usize, grid: usize) -> Option<usize> {
    boundary(t, row, grid).filter(|c| t.rows[row].cells[*c].props.vmerge == VMerge::Continue)
}
fn validate_merges(t: &Table, hits: &BTreeMap<Slot, Rect>) -> Result<(), CmdError> {
    for &(row, col) in hits.keys() {
        let cell = t.rows.get(row).and_then(|r| r.cells.get(col)).ok_or_else(|| fail(MISS))?;
        if cell.props.vmerge == VMerge::None {
            continue;
        }
        let grid = t.grid_col(row, col);
        if cell.props.vmerge == VMerge::Continue && row > 0 && t.cell_at_grid(row - 1, grid).is_none_or(|c| !hits.contains_key(&(row - 1, c))) {
            return Err(fail(PARTIAL));
        }
        if let Some(c) = continuation(t, row + 1, grid)
            && !hits.contains_key(&(row + 1, c))
        {
            return Err(fail(PARTIAL));
        }
    }
    Ok(())
}
fn divide(row: &mut Row, col: usize, left: usize, total: usize) {
    let source = &mut row.cells[col];
    let mut empty = Cell::empty();
    empty.props = source.props.clone();
    source.props.span = left as u32;
    empty.props.span = (total - left) as u32;
    row.cells.insert(col + 1, empty);
}

fn columns(t: &mut Table, x: f32, start: Slot, rect: Rect, hits: &BTreeMap<Slot, Rect>) -> Result<Slot, CmdError> {
    validate_merges(t, hits)?;
    let mut edges = vec![0.];
    for width in &t.grid {
        edges.push(edges.last().copied().unwrap_or_default() + width.max(0.));
    }
    let (row, col) = start;
    let first = t.grid_col(row, col);
    let Some(&begin) = edges.get(first) else { return Err(fail(MISS)) };
    let last = first.saturating_add(t.rows[row].cells[col].span()).min(t.grid.len());
    let split = begin + ((x - rect.x) / rect.w.max(1.)) * (edges[last] - begin);
    if !split.is_finite() || split <= 0. {
        return Err(fail(MISS));
    }
    if let Some(mark) = (1..t.grid.len()).find(|&k| (edges[k] - split).abs() < CLEARANCE) {
        let mut used = false;
        for &(r, c) in hits.keys().rev() {
            let base = t.grid_col(r, c);
            let width = t.rows[r].cells[c].span();
            if base < mark && mark - base < width {
                divide(&mut t.rows[r], c, mark - base, width);
                used = true;
            }
        }
        if !used {
            return Err(fail(BORDER));
        }
    } else {
        if t.grid.len() >= MAX_COLS {
            return Err(CmdError::Failed(format!("Limit the table to {MAX_COLS} columns.")));
        }
        let old = edges.partition_point(|v| *v <= split).saturating_sub(1);
        if old >= t.grid.len() {
            return Err(fail(BORDER));
        }
        let widths = [split - edges[old], edges[old + 1] - split];
        if widths.iter().any(|v| !v.is_finite() || *v < CLEARANCE) {
            return Err(fail(BORDER));
        }
        t.grid.splice(old..=old, widths);
        for r in 0..t.rows.len() {
            let Some(c) = t.cell_at_grid(r, old) else { continue };
            let base = t.grid_col(r, c);
            let total = t.rows[r].cells[c].span() + 1;
            if hits.contains_key(&(r, c)) {
                divide(&mut t.rows[r], c, old + 1 - base, total);
            } else {
                t.rows[r].cells[c].props.span = total as u32;
            }
        }
    }
    super::table::sync_cell_widths(t);
    Ok((row, col + 1))
}

/// A horizontal stroke can pass through a vertically merged cell. Reuse a
/// nearby physical row edge when possible, otherwise split the physical
/// row and continue each untouched column through the inserted row.
fn rows(
    s: &mut Session,
    story: StoryRef,
    path: &Path,
    y: f32,
    hits: &BTreeMap<Slot, Rect>,
    bands: &BTreeMap<usize, (f32, f32)>,
) -> Result<Slot, CmdError> {
    let source = s.doc.table(story, path).ok_or_else(|| fail(MISS))?;
    let physical = bands.iter().rev().find(|(_, range)| range.0 <= y + CLEARANCE && range.1 >= y - CLEARANCE);
    let Some((&r, &(top, mut bottom))) = physical else { return Err(fail(MISS)) };
    if let Some((next, _)) = bands.get(&(r + 1)) {
        bottom = bottom.min(*next);
    }
    let seam = r != 0 && (y - top).abs() <= CLEARANCE;
    let mut slices = BTreeMap::new();
    for &(row, col) in hits.keys() {
        let grid = source.grid_col(row, col);
        let Some(k) = boundary(source, r, grid) else { return Err(fail(PARTIAL)) };
        if row != r && (row > r || !(row + 1..=r).all(|other| continuation(source, other, grid).is_some())) {
            return Err(fail("Keep both ends of the line in the same row."));
        }
        let current = source.rows[r].cells[k].props.vmerge;
        if seam && current != VMerge::Continue {
            return Err(fail(BORDER));
        }
        let lower = continuation(source, r + 1, grid).is_some();
        slices.insert(k, (grid, lower));
    }
    let (&first, _) = slices.first_key_value().ok_or_else(|| fail(MISS))?;
    if seam {
        let t = s.doc.table_mut(story, path)?;
        for (k, (grid, below)) in slices {
            let prior = boundary(t, r - 1, grid).ok_or_else(|| fail(PARTIAL))?;
            let above = &mut t.rows[r - 1].cells[prior].props.vmerge;
            if *above == VMerge::Restart {
                *above = VMerge::None;
            }
            t.rows[r].cells[k].props.vmerge = if below { VMerge::Restart } else { VMerge::None };
        }
        return Ok((r, first));
    }
    if source.rows.len() >= MAX_ROWS {
        return Err(fail("Adding a row would exceed the table limit."));
    }
    let actual = source.rows.get(r).ok_or_else(|| fail(MISS))?;
    let exact = actual.props.height_rule == HeightRule::Exact;
    let padding =
        if exact { (0..actual.cells.len()).map(|cell| skaf_docs_layout::cell_margins(&s.doc, source, r, cell)[2]).fold(0f32, f32::max) } else { 0. };
    let table = s.doc.table_mut(story, path)?;
    let upper = &mut table.rows[r];
    let mut lower = Row { props: upper.props.clone(), cells: Vec::with_capacity(upper.cells.len()), boundary: Default::default() };
    lower.props.header = false;
    if top.is_finite() && bottom.is_finite() && top < bottom {
        for (props, height) in [(&mut upper.props, y - top), (&mut lower.props, bottom - y)] {
            props.height_rule = if exact { HeightRule::Exact } else { HeightRule::AtLeast };
            props.height = Some((height - padding).clamp(1., 1584.));
        }
    }
    for (index, cell) in upper.cells.iter_mut().enumerate() {
        let mut tail = Cell::empty();
        tail.props = cell.props.clone();
        tail.props.vmerge = match slices.get(&index) {
            Some((_, more)) => {
                if cell.props.vmerge == VMerge::Restart {
                    cell.props.vmerge = VMerge::None;
                }
                if *more { VMerge::Restart } else { VMerge::None }
            }
            None => {
                if cell.props.vmerge == VMerge::None {
                    cell.props.vmerge = VMerge::Restart;
                }
                VMerge::Continue
            }
        };
        lower.cells.push(tail);
    }
    table.rows.insert(r + 1, lower);
    Ok((r + 1, first))
}
