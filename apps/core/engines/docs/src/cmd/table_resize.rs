//! Plan and apply a table resize in the coordinates of the displayed page.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use units::Rect;
use layout::{DocLayout, Placed};
#[cfg(test)]
use document::Cell;
use document::props::{Align, HeightRule, VMerge};
use document::table::MAX_COLS;
use document::{Document, Path, StoryRef, Table};

use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub const REACH: f32 = 3.0;
pub const HANDLE: f32 = 6.0;
pub const MIN_COL: f32 = 6.0;
pub const MIN_ROW: f32 = 4.0;
const MAX_LEN: f32 = 1584.0;

pub fn specs() -> Vec<CommandSpec> {
    let command = CommandSpec::new("table.resizeDrag", "Drag to Change the Table Size", "Table Layout › Cell Size", resize_drag);
    let arguments = r#"{"page": n, "x": pt, "y": pt, "toX": pt, "toY": pt, "shift"?: bool, "ctrl"?: bool, "reach"?: pt} (Drag a row border, column border or the resize handle. Coordinates are page points and pages start at 0. Shift resizes only the column before the border. Ctrl distributes the change proportionally across the columns after it. The default reach is 3 points.)"#;
    Vec::from([command.params(arguments)])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge<Index = usize> {
    Line(Axis, Index),
    Corner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Across,
    Down,
}

impl<Index> Edge<Index> {
    fn distance(self, (x, y): (f32, f32), line: f32) -> f32 {
        match self {
            Self::Line(Axis::Across, _) => (x - line).abs(),
            Self::Line(Axis::Down, _) => (y - line).abs(),
            Self::Corner => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Share {
    neighbours: usize,
}

#[allow(non_upper_case_globals)]
impl Share {
    pub const Neighbour: Self = Self { neighbours: 1 };
    pub const LeftOnly: Self = Self { neighbours: 0 };
    pub const Proportional: Self = Self { neighbours: usize::MAX };

    fn modifiers(shift: bool, proportional: bool) -> Self {
        if proportional {
            Self::Proportional
        } else if shift {
            Self::LeftOnly
        } else {
            Self::Neighbour
        }
    }
}

impl Default for Share {
    fn default() -> Self {
        Self::Neighbour
    }
}

impl From<bool> for Share {
    fn from(shift: bool) -> Self {
        Self::modifiers(shift, false)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrawnRow {
    pub row: usize,
    pub top: f32,
    pub bottom: f32,
    /// Physical grid lines visible on this row.
    pub(crate) visible_edges: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResizeTarget {
    pub story: StoryRef,
    pub table: Path,
    pub edge: Edge,
    /// Page positions from left to right. Model indices start on the right for RTL tables.
    pub cols: Vec<f32>,
    pub rows: Vec<DrawnRow>,
    pub rtl: bool,
    pub ends_here: bool,
    /// Selected rows and their cell boundaries in model grid order.
    pub only: Vec<(usize, Vec<usize>)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan<Widths = Vec<f32>, Heights = Vec<(usize, f32)>, CellWidths = Vec<(usize, Vec<f32>)>> {
    pub widths: Option<Widths>,
    pub heights: Heights,
    pub column_changes: ColumnChanges<CellWidths>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnChanges<CellWidths> {
    pub indent_by: Option<f32>,
    pub cells: CellWidths,
}

impl<Widths, Heights, CellWidths> std::ops::Deref for Plan<Widths, Heights, CellWidths> {
    type Target = ColumnChanges<CellWidths>;

    fn deref(&self) -> &Self::Target {
        &self.column_changes
    }
}

impl Plan {
    fn borrowed(&self) -> Plan<&[f32], &[(usize, f32)], &[(usize, Vec<f32>)]> {
        Plan {
            widths: self.widths.as_deref(),
            heights: &self.heights,
            column_changes: ColumnChanges { indent_by: self.indent_by, cells: &self.cells },
        }
    }

    fn empty(&self) -> bool {
        let view = self.borrowed();
        view.widths.is_none() && view.heights.is_empty() && view.cells.is_empty()
    }
}

impl ResizeTarget {
    pub fn left(&self) -> f32 {
        self.corner(false).0
    }

    pub fn right(&self) -> f32 {
        self.corner(true).0
    }

    pub fn top(&self) -> f32 {
        self.corner(false).1
    }

    pub fn bottom(&self) -> f32 {
        self.corner(true).1
    }

    fn corner(&self, last: bool) -> (f32, f32) {
        let (column, row) = if last { (self.cols.last(), self.rows.last()) } else { (self.cols.first(), self.rows.first()) };
        let x = column.copied().unwrap_or_default();
        let y = match row {
            Some(row) if last => row.bottom,
            Some(row) => row.top,
            None => 0.0,
        };
        (x, y)
    }

    pub fn widths(&self) -> Vec<f32> {
        let mut widths = Vec::with_capacity(self.cols.len().saturating_sub(1));
        widths.extend(self.cols.array_windows().map(|&[start, end]| distance_or_zero(start, end)));
        widths
    }

    pub fn handle(&self) -> Rect {
        self.corner_control(false, HANDLE, 1.0)
    }

    /// Place a square at the logical start/top or end/bottom corner,
    /// respecting the direction of the displayed table.
    pub(super) fn corner_control(&self, leading: bool, size: f32, gap: f32) -> Rect {
        let left = leading != self.rtl;
        let edge = if left { self.left() } else { self.right() };
        let x = match (leading, left) {
            (true, true) => edge - (size + gap),
            (false, true) => edge - size - gap,
            (_, false) => edge + gap,
        };
        let y = if leading { self.top() - (gap + size) } else { self.bottom() + gap };
        Rect::new(x, y, size, size)
    }

    pub fn grid_line(&self, drawn: usize) -> usize {
        if !self.rtl {
            return drawn;
        }
        self.cols.len().saturating_sub(drawn.saturating_add(1))
    }

    fn axis_x(&self, model_index: usize) -> Option<f32> {
        let x = *self.cols.get(self.grid_line(model_index))?;
        Some(if self.rtl { -x } else { x })
    }

    fn start_cols(&self) -> Vec<f32> {
        (0..self.cols.len()).filter_map(|line| self.axis_x(line)).collect()
    }

    fn valid(&self) -> bool {
        (2..=MAX_COLS + 1).contains(&self.cols.len())
            && finite_distance(self.left(), self.right()).is_some()
            && self.cols.windows(2).all(|column| finite_distance(column[0], column[1]).is_some())
            && self.rows.iter().all(|row| finite_distance(row.top, row.bottom).is_some())
    }

    pub fn plan(&self, horizontal: f32, vertical: f32, share: impl Into<Share>) -> Plan {
        if !self.valid() {
            return Plan::default();
        }
        let dx = drag_offset(if self.rtl { -horizontal } else { horizontal });
        let dy = drag_offset(vertical);
        match self.edge {
            Edge::Line(Axis::Down, index) => {
                let Some(row) = self.rows.iter().find(|row| row.row == index) else { return Plan::default() };
                let height = (row.bottom - row.top + dy).clamp(MIN_ROW, MAX_LEN);
                Plan { heights: vec![(index, height)], ..Default::default() }
            }
            Edge::Corner => self.scale(dx, dy),
            Edge::Line(Axis::Across, drawn) => {
                if drawn >= self.cols.len() {
                    return Plan::default();
                }
                self.resize_column(self.grid_line(drawn), dx, share.into())
            }
        }
    }

    fn widths_by_grid(&self) -> Vec<f32> {
        let mut widths = self.widths();
        if self.rtl {
            widths.reverse();
        }
        widths
    }

    fn scale(&self, dx: f32, dy: f32) -> Plan {
        let kx = scale_factor(self.right() - self.left(), dx);
        let ky = scale_factor(self.bottom() - self.top(), dy);
        let widths = kx.map(|ratio| self.widths_by_grid().into_iter().map(|w| (w * ratio).clamp(MIN_COL, MAX_LEN)).collect());
        let heights = ky
            .map(|ratio| self.rows.iter().map(|row| (row.row, ((row.bottom - row.top) * ratio).clamp(MIN_ROW, MAX_LEN))).collect())
            .unwrap_or_default();
        Plan { widths, heights, ..Default::default() }
    }

    fn resize_column(&self, line: usize, dx: f32, share: Share) -> Plan {
        if line == 0 {
            let mut widths = self.widths_by_grid();
            let Some(first) = widths.first_mut() else { return Plan::default() };
            let delta = dx.clamp(*first - MAX_LEN, *first - MIN_COL);
            *first -= delta;
            return Plan { widths: Some(widths), column_changes: ColumnChanges { indent_by: Some(delta), cells: Vec::new() }, ..Default::default() };
        }
        if self.only.is_empty() {
            let mut widths = self.widths_by_grid();
            return match share_out(&mut widths, line - 1, dx, share) {
                Some(_) => Plan { widths: Some(widths), ..Default::default() },
                None => Plan::default(),
            };
        }

        let mut rows = Vec::new();
        let mut allowed = None::<f32>;
        for (row, edges) in &self.only {
            let Some(index) = edges.iter().position(|&edge| edge == line).and_then(|index| index.checked_sub(1)) else { continue };
            let widths = edges.windows(2).map(|ends| finite_distance(self.axis_x(ends[0])?, self.axis_x(ends[1])?)).collect::<Option<Vec<_>>>();
            let Some(widths) = widths else { continue };
            let Some(drag) = ColumnDrag::new(&widths, index, dx, share) else { continue };
            if allowed.is_none_or(|nearest| drag.delta.abs() < nearest.abs()) {
                allowed = Some(drag.delta);
            }
            rows.push((*row, widths, index));
        }
        let Some(delta) = allowed else { return Plan::default() };
        let cells = rows
            .into_iter()
            .map(|(row, mut widths, index)| {
                share_out(&mut widths, index, delta, share);
                (row, widths)
            })
            .collect();
        Plan { column_changes: ColumnChanges { cells, indent_by: None }, ..Default::default() }
    }

    pub fn planned_x(&self, plan: &Plan, row: Option<usize>, drawn: usize) -> f32 {
        let line = self.grid_line(drawn);
        let start = self.axis_x(0).unwrap_or(0.0) + plan.indent_by.unwrap_or(0.0);
        let selected = row.and_then(|row| {
            let (_, widths) = plan.cells.iter().find(|(id, _)| *id == row)?;
            let (_, boundaries) = self.only.iter().find(|(id, _)| *id == row)?;
            let index = boundaries.iter().position(|&edge| edge == line)?;
            let left = boundaries.first().and_then(|&edge| self.axis_x(edge)).unwrap_or(start);
            Some(left + widths.iter().take(index).sum::<f32>())
        });
        let axis = selected.unwrap_or_else(|| match &plan.widths {
            Some(widths) => start + widths.iter().take(line).sum::<f32>(),
            None => self.axis_x(line).unwrap_or(start),
        });
        if self.rtl { -axis } else { axis }
    }

    pub fn planned_edges(&self, plan: &Plan) -> (f32, f32) {
        (self.planned_x(plan, None, 0), self.planned_x(plan, None, self.cols.len().saturating_sub(1)))
    }

    pub fn limit_to_selection(&mut self, session: &Session, y: f32) {
        self.only.clear();
        let Edge::Line(Axis::Across, drawn) = self.edge else { return };
        let line = self.grid_line(drawn);
        if line == 0 {
            return;
        }
        let Some(table) = session.doc.table(self.story, &self.table) else { return };
        let Some(((first, last), (start, end))) = self.selection_bounds(session, table) else { return };
        if !(start..=end).contains(&line) || !self.rows.iter().any(|row| (first..=last).contains(&row.row) && (row.top..=row.bottom).contains(&y)) {
            return;
        }
        let Some(rows) = table.rows.get(first..=last) else { return };
        let mut limited = Vec::with_capacity(rows.len());
        for (offset, row) in rows.iter().enumerate() {
            let row_id = first + offset;
            let mut before = row.first_grid();
            let mut boundaries = Vec::with_capacity(row.cells.len() + 1);
            boundaries.push(before);
            for cell in &row.cells {
                let after = before.saturating_add(cell.span());
                if line == before || line == after {
                    let continues_above = row_id == first && cell.props.vmerge == VMerge::Continue;
                    let continues_below = row_id == last
                        && cell.props.vmerge != VMerge::None
                        && table
                            .cell_at_grid(row_id + 1, before)
                            .and_then(|col| table.rows.get(row_id + 1)?.cells.get(col))
                            .is_some_and(|cell| cell.props.vmerge == VMerge::Continue);
                    if continues_above || continues_below {
                        return;
                    }
                }
                boundaries.push(after);
                before = after;
            }
            limited.push((row_id, boundaries));
        }
        self.only = limited;
    }

    fn selection_bounds(&self, session: &Session, table: &Table) -> Option<((usize, usize), (usize, usize))> {
        let borders = |cells: &[(usize, usize)]| {
            let mut min = usize::MAX;
            let mut max = 0;
            for &(row, cell) in cells {
                let start = table.grid_col(row, cell);
                let width = table.rows.get(row)?.cells.get(cell)?.span();
                min = min.min(start);
                max = max.max(start.saturating_add(width));
            }
            (min <= max).then_some((min, max))
        };
        if let Some(range) = session.cell_range().filter(|range| range.table == self.table && range.story == self.story) {
            return Some((range.rows, borders(&range.cells(table))?));
        }
        let (a, b) = session.sel.ordered();
        if a == b || a.story != self.story || b.story != self.story {
            return None;
        }
        let aa = cell_address(&self.table, &a.path)?;
        let bb = cell_address(&self.table, &b.path)?;
        if aa == bb {
            return None;
        }
        Some(((aa.0.min(bb.0), aa.0.max(bb.0)), borders(&[aa, bb])?))
    }
}

fn cell_address(table: &Path, point: &Path) -> Option<(usize, usize)> {
    let &[row, col, _, ..] = point.0.strip_prefix(table.0.as_slice())? else { return None };
    Some((row as usize, col as usize))
}

fn finite_distance(start: f32, end: f32) -> Option<f32> {
    let width = end - start;
    (width.is_finite() && width >= 0.0).then_some(width)
}

fn distance_or_zero(start: f32, end: f32) -> f32 {
    finite_distance(start, end).unwrap_or(0.0)
}

fn drag_offset(points: f32) -> f32 {
    if points.is_finite() { points.clamp(-MAX_LEN, MAX_LEN) } else { 0.0 }
}

fn scale_factor(length: f32, delta: f32) -> Option<f32> {
    if length <= 1.0 {
        return None;
    }
    let scale = ((length + delta) / length).clamp(0.01, 100.0);
    ((scale - 1.0).abs() > 0.001).then_some(scale)
}

struct ColumnDrag {
    delta: f32,
    method: Share,
    tail: f32,
}

impl ColumnDrag {
    fn new(widths: &[f32], before: usize, requested: f32, share: Share) -> Option<Self> {
        let left = *widths.get(before)?;
        let right = &widths[before + 1..];
        let least = (MIN_COL - left).min(0.0);
        match share {
            Share::Neighbour if !right.is_empty() => {
                let max = (right[0] - MIN_COL).max(0.0);
                Some(Self { method: share, delta: requested.clamp(least, max), tail: 0.0 })
            }
            Share::Proportional if !right.is_empty() => {
                let (total, min) = right.iter().fold((0.0_f32, f32::INFINITY), |(sum, min), &w| (sum + w, min.min(w)));
                if total.is_finite() && total > 0.0 && min > 0.0 {
                    let max = (total * (1.0 - (MIN_COL / min).min(1.0))).max(0.0);
                    return Some(Self { method: share, delta: requested.clamp(least, max), tail: total });
                }
                Self::leftward(left, requested)
            }
            _ => Self::leftward(left, requested),
        }
    }

    fn leftward(left: f32, dx: f32) -> Option<Self> {
        if !left.is_finite() {
            return None;
        }
        let delta = (left + dx).clamp(MIN_COL.min(left), MAX_LEN.max(left)) - left;
        Some(Self { delta, method: Share::LeftOnly, tail: 0.0 })
    }
}

fn share_out(widths: &mut [f32], before: usize, requested: f32, share: Share) -> Option<f32> {
    let drag = ColumnDrag::new(widths, before, requested, share)?;
    widths[before] += drag.delta;
    match drag.method {
        Share::Neighbour => widths[before + 1] -= drag.delta,
        Share::Proportional => {
            let scale = (drag.tail - drag.delta) / drag.tail;
            for width in &mut widths[before + 1..] {
                *width *= scale;
            }
        }
        _ => {}
    }
    Some(drag.delta)
}

#[derive(Clone, Copy)]
pub(crate) struct DrawnCell {
    pub(crate) rect: Rect,
    pub(crate) row: usize,
    pub(crate) cell: usize,
}

pub(crate) struct PageTable {
    pub(crate) target: ResizeTarget,
    pub(crate) cells: Vec<DrawnCell>,
}

fn page_cells(layout: &DocLayout, page: usize) -> impl Iterator<Item = (StoryRef, &Path, DrawnCell)> {
    layout.pages.get(page).into_iter().flat_map(|page| &page.items).filter_map(|item| {
        let Placed::Cell { rect, story, table, row, cell, .. } = item else { return None };
        finite_distance(rect.x, rect.right())?;
        finite_distance(rect.y, rect.bottom())?;
        Some((*story, table, DrawnCell { rect: *rect, row: *row, cell: *cell }))
    })
}

pub(crate) fn cell_box(layout: &DocLayout, page: usize, story: StoryRef, path: &Path, row: usize, cell: usize) -> Option<Rect> {
    page_cells(layout, page)
        .find_map(|(owner, table, bounds)| (owner == story && table == path && bounds.row == row && bounds.cell == cell).then_some(bounds.rect))
}

pub(crate) fn page_tables(layout: &DocLayout, doc: &Document, page: usize) -> Vec<PageTable> {
    let mut positions = HashMap::new();
    let mut groups = Vec::<(StoryRef, &Path, Vec<DrawnCell>)>::new();
    for (story, table, cell) in page_cells(layout, page) {
        let index = *positions.entry((story, table)).or_insert_with(|| {
            let index = groups.len();
            groups.push((story, table, Vec::new()));
            index
        });
        groups[index].2.push(cell);
    }
    groups
        .into_iter()
        .filter_map(|(story, path, cells)| {
            let table = doc.table(story, path)?;
            let (cols, rows) = measure_geometry(table, &cells)?;
            let ends_here = rows.last().is_some_and(|row| row.row.checked_add(1) == Some(table.rows.len()));
            Some(PageTable {
                target: ResizeTarget {
                    edge: Edge::Corner,
                    story,
                    table: path.clone(),
                    cols,
                    rows,
                    ends_here,
                    rtl: table.props.bidi_visual,
                    only: Vec::new(),
                },
                cells,
            })
        })
        .collect()
}

pub(crate) fn tables_on(layout: &DocLayout, doc: &Document, page: usize) -> Vec<ResizeTarget> {
    page_tables(layout, doc, page).into_iter().map(|group| group.target).collect()
}

pub(crate) fn rendered_widths(session: &mut Session, story: StoryRef, path: &Path) -> Option<Vec<f32>> {
    let layout = session.page_layout();
    let page = layout.caret_on(&session.sel.drag.end, session.page_hint)?.page;
    let page = layout.pages.get(page)?;
    let table = session.doc.table(story, path)?;
    let mut spacing = HashMap::new();
    let cells: Vec<_> = page.items.iter().chain(&page.header).chain(&page.footer).filter_map(|item| {
        let Placed::Cell { rect, story: owner, table: address, row, cell, .. } = item else { return None };
        if *owner != story || address != path || rect.w <= 0. {
            return None;
        }
        let gap = *spacing.entry(*row).or_insert_with(|| layout::cell_spacing(&session.doc, table, *row));
        let rect = Rect::new(rect.x - gap / 2., rect.y, rect.w + gap, rect.h);
        Some(DrawnCell { rect, row: *row, cell: *cell })
    }).collect();
    let (edges, _) = measure_geometry(table, &cells)?;
    let mut widths: Vec<_> = edges.array_windows().map(|&[start, end]| distance_or_zero(start, end)).collect();
    if table.props.bidi_visual {
        widths.reverse();
    }
    (!widths.is_empty() && widths.iter().all(|width| *width > 0.)).then_some(widths)
}

#[derive(Default)]
struct RowGeometry {
    visible_edges: u64,
    tops: Option<(f32, f32)>,
    model: Vec<usize>,
}

fn measure_geometry(table: &Table, cells: &[DrawnCell]) -> Option<(Vec<f32>, Vec<DrawnRow>)> {
    let count = table.cols();
    if !(1..=MAX_COLS).contains(&count) {
        return None;
    }
    // The grid has one boundary more than its column count.
    const { assert!(MAX_COLS < u64::BITS as usize) };
    let mut known = vec![None; count + 1];
    let mut rows = BTreeMap::<usize, RowGeometry>::new();
    let rtl = table.props.bidi_visual;
    for cell in cells {
        let row = table.rows.get(cell.row)?;
        let draw = rows.entry(cell.row).or_insert_with(|| {
            let mut model = Vec::with_capacity(row.cells.len() + 1);
            let mut column = row.first_grid();
            model.push(column);
            for cell in &row.cells {
                column = column.saturating_add(cell.span()).min(count);
                model.push(column);
            }
            RowGeometry { model, ..Default::default() }
        });
        let first = *draw.model.get(cell.cell)?;
        let last = *draw.model.get(cell.cell.checked_add(1)?)?;
        if first > last || last > count {
            return None;
        }
        let (left, right) = if rtl { (count - last, count - first) } else { (first, last) };
        known[left].get_or_insert(cell.rect.x);
        known[right].get_or_insert(cell.rect.right());
        draw.visible_edges |= (1u64 << left) | (1u64 << right);

        let (top, bottom) = (cell.rect.y, cell.rect.bottom());
        draw.tops = Some(draw.tops.map_or((top, bottom), |(prior_top, prior_bottom)| (top.min(prior_top), bottom.min(prior_bottom))));
    }
    let x = fill_grid_lines(table, &known, count)?;
    let measured: Vec<_> = rows
        .into_iter()
        .filter_map(|(row, geometry)| {
            let (top, bottom) = geometry.tops?;
            Some(DrawnRow { row, top, bottom: bottom.max(top), visible_edges: geometry.visible_edges })
        })
        .collect();
    let mut measured = measured;
    for row in 1..measured.len() {
        let (older, later) = measured.split_at_mut(row);
        let current = &later[0];
        let previous = &mut older[row - 1];
        if current.row == previous.row.saturating_add(1) {
            previous.bottom = previous.bottom.min(current.top).max(previous.top);
        }
    }
    Some((x, measured))
}

fn fill_grid_lines(table: &Table, known: &[Option<f32>], count: usize) -> Option<Vec<f32>> {
    let start = known.first().copied().flatten()?;
    known.last().copied().flatten()?;
    let mut weights = Vec::with_capacity(count + 1);
    weights.push(0.0_f64);
    let mut sum = 0.0_f64;
    for drawn in 0..count {
        let grid = if table.props.bidi_visual { count - 1 - drawn } else { drawn };
        let relative = table.grid.get(grid).copied().filter(|w| table.grid.len() == count && w.is_finite() && *w > 0.0).unwrap_or(1.0);
        sum += f64::from(relative);
        weights.push(sum);
    }

    let mut cols = Vec::with_capacity(count + 1);
    cols.push(start);
    let (mut previous, mut left) = (0, start);
    for (last, end) in known.iter().enumerate().skip(1).filter_map(|(index, &x)| x.map(|x| (index, x))) {
        let right = end.max(left);
        finite_distance(left, right)?;
        let span = weights[last] - weights[previous];
        for line in previous + 1..last {
            let ratio = if span > 0.0 { (weights[line] - weights[previous]) / span } else { 0.0 };
            let point = f64::from(left) + (f64::from(right) - f64::from(left)) * ratio;
            cols.push(point as f32);
        }
        cols.push(right);
        (previous, left) = (last, right);
    }
    finite_distance(start, left)?;
    Some(cols)
}

pub(crate) fn span(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
    let width = distance_or_zero(left, right);
    let height = distance_or_zero(top, bottom);
    Rect::new(left, top, width, height)
}

pub(crate) fn clean_reach(reach: f32) -> f32 {
    if !reach.is_finite() { REACH } else { reach.clamp(0.5, 24.0) }
}

pub(crate) fn holds(area: Rect, x: f32, y: f32) -> bool {
    (area.x..=area.right()).contains(&x) && (area.y..=area.bottom()).contains(&y)
}

pub fn table_under(layout: &DocLayout, doc: &Document, page: usize, x: f32, y: f32, reach: f32) -> Option<ResizeTarget> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let pad = clean_reach(reach) * 0.5;
    tables_on(layout, doc, page)
        .into_iter()
        .filter(|table| {
            let area = span(table.left(), table.top(), table.right(), table.bottom());
            let handle = table.handle();
            let corner = span(handle.x - pad, handle.y - pad, handle.right() + pad, handle.bottom() + pad);
            table.ends_here && (holds(area, x, y) || holds(corner, x, y))
        })
        .max_by_key(|table| table.table.0.len())
}

/// Enumerate edge regions without copying their table geometry.
fn each_border(table: &ResizeTarget, reach: f32, mut visit: impl FnMut(Rect, Edge, f32)) {
    let half = reach * 0.5;
    if table.ends_here {
        let handle = table.handle();
        let min_y = if table.rtl { table.bottom() + super::table_mouse::INSERT_REACH } else { f32::NEG_INFINITY };
        let region = span(handle.x - half, (handle.y - half).max(min_y), handle.right() + half, handle.bottom() + half);
        visit(region, Edge::Corner, 0.0);
    }

    for (line, &x) in table.cols.iter().enumerate() {
        let right = x + if line == 0 { reach.min(1.0) } else { reach };
        let mut start = None;
        let mut bottom = 0.0;
        for row in &table.rows {
            if row.visible_edges.checked_shr(line as u32).is_some_and(|mask| mask & 1 != 0) {
                start.get_or_insert(row.top);
                bottom = row.bottom;
            } else if let Some(top) = start.take() {
                visit(span(x - reach, top, right, bottom), Edge::Line(Axis::Across, line), x);
            }
        }
        if let Some(top) = start {
            visit(span(x - reach, top, right, bottom), Edge::Line(Axis::Across, line), x);
        }
    }

    let (left, right) = (table.left(), table.right());
    for row in &table.rows {
        let bounds = span(left, row.bottom - reach, right, row.bottom + reach);
        visit(bounds, Edge::Line(Axis::Down, row.row), row.bottom);
    }
}

pub fn borders(layout: &DocLayout, doc: &Document, page: usize, reach: f32) -> Vec<(Rect, ResizeTarget)> {
    let mut regions = Vec::new();
    let reach = clean_reach(reach);
    for table in tables_on(layout, doc, page) {
        each_border(&table, reach, |area, edge, _| regions.push((area, ResizeTarget { edge, ..table.clone() })));
    }
    regions
}

pub fn resize_target(layout: &DocLayout, doc: &Document, page: usize, x: f32, y: f32, reach: f32) -> Option<ResizeTarget> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    pick_border(&tables_on(layout, doc, page), x, y, clean_reach(reach))
}

pub(crate) fn pick_border<'a>(tables: impl IntoIterator<Item = &'a ResizeTarget>, x: f32, y: f32, reach: f32) -> Option<ResizeTarget> {
    let mut score = (f32::INFINITY, 0);
    let mut best = None;
    for table in tables {
        let depth = table.table.0.len();
        let mut edge_hit = None;
        each_border(table, reach, |area, edge, coord| {
            if !holds(area, x, y) {
                return;
            }
            let distance = edge.distance((x, y), coord);
            if distance <= reach && (distance < score.0 - 0.01 || (distance <= score.0 + 0.01 && depth > score.1)) {
                score = (distance, depth);
                edge_hit = Some(edge);
            }
        });
        if let Some(edge) = edge_hit {
            best = Some((table, edge));
        }
    }
    best.map(|(table, edge)| ResizeTarget { edge, ..table.clone() })
}

pub(crate) fn click_page(args: &Value) -> Result<usize, CmdError> {
    let index = p::u64(args, "page").ok_or_else(|| CmdError::Params("Supply the number for `page`.".into()))?;
    Ok(usize::try_from(index).unwrap_or(usize::MAX))
}

fn resize_drag(session: &mut Session, args: &Value) -> CmdResult {
    let page = click_page(args)?;
    let from = (p::req_f32(args, "x")?, p::req_f32(args, "y")?);
    let to = (p::req_f32(args, "toX")?, p::req_f32(args, "toY")?);
    let share = Share::modifiers(p::bool(args, "shift").unwrap_or_default(), p::bool(args, "ctrl").unwrap_or_default());
    let layout = session.layout();
    if page >= layout.pages.len() {
        return Err(CmdError::Params(format!("Page {page} does not exist.")));
    }
    let reach = p::f32(args, "reach").unwrap_or(REACH);
    let mut target = resize_target(&layout, &session.doc, page, from.0, from.1, reach)
        .ok_or_else(|| CmdError::Failed("Click a table border or resize handle.".into()))?;
    target.limit_to_selection(session, from.1);
    let plan = target.plan(to.0 - from.0, to.1 - from.1, share);
    if plan.empty() {
        return sel_result(session);
    }
    let Plan { widths, heights, column_changes: ColumnChanges { indent_by, cells } } = plan;

    let table = session.doc.table_mut(target.story, &target.table)?;
    let hold_anchor = indent_by.is_none() && (widths.is_some() || !cells.is_empty()) && placed_at_offset(table);
    if let Some(widths) = widths {
        set_widths(table, widths);
    }
    for &(row, height) in &heights {
        if let Some(row) = table.rows.get_mut(row) {
            row.props.height = Some(height);
            if row.props.height_rule != HeightRule::Exact {
                row.props.height_rule = HeightRule::AtLeast;
            }
        }
    }
    let adjusted_start = indent_by.filter(|&distance| move_start_edge(table, distance, true));
    if !cells.is_empty() {
        regrid(table, &target.start_cols(), &cells)?;
    }
    touch(session, &target)?;

    if let Some(wanted) = adjusted_start {
        let current = bounds_near_page(&session.layout(), page, &target);
        let got = current.map(|(x, right)| if target.rtl { target.right() - right } else { x - target.left() });
        if let Some(distance) = got.filter(|got| (got - wanted).abs() > 0.05) {
            move_start_edge(session.doc.table_mut(target.story, &target.table)?, wanted - distance, false);
            touch(session, &target)?;
        }
    } else if hold_anchor {
        keep_start_edge(session, page, &target)?;
    }

    if !heights.is_empty() {
        reconcile_heights(session, page, &target, &heights)?;
    }
    sel_result(session)
}

fn reconcile_heights(session: &mut Session, page: usize, target: &ResizeTarget, heights: &[(usize, f32)]) -> Result<(), CmdError> {
    let first_layout = session.layout();
    let drawn = measured_heights(&first_layout, &session.doc, page, target);
    let table = session.doc.table_mut(target.story, &target.table)?;
    let mut checked = Vec::new();
    for &(index, desired) in heights {
        let Some(&measured) = drawn.get(&index) else { continue };
        if let Some(row) = table.rows.get_mut(index)
            && measured > desired + 0.05
            && matches!(row.props.height_rule, HeightRule::AtLeast | HeightRule::Exact)
        {
            row.props.height = Some((2.0 * desired - measured).max(1.0));
            checked.push((index, desired, measured));
        }
    }
    if checked.is_empty() {
        return Ok(());
    }

    touch(session, target)?;
    let second_layout = session.layout();
    let corrected = measured_heights(&second_layout, &session.doc, page, target);
    let table = session.doc.table_mut(target.story, &target.table)?;
    for (index, desired, original) in checked {
        if corrected.get(&index).copied().unwrap_or(original) >= original - 0.05
            && let Some(row) = table.rows.get_mut(index)
        {
            row.props.height = Some(desired);
        }
    }
    touch(session, target)
}

fn move_start_edge(table: &mut Table, points: f32, first_changed: bool) -> bool {
    if let Some(anchor) = table.props.float.as_mut() {
        anchor.h_align = None;
        let delta = if !table.props.bidi_visual {
            points
        } else if first_changed {
            0.0
        } else {
            -points
        };
        anchor.x = drag_offset(anchor.x + delta);
        return true;
    }
    if matches!(table.props.align, Some(Align::Center | Align::Right)) {
        return false;
    }
    table.props.indent = Some(drag_offset(table.props.indent.unwrap_or_default() + points));
    true
}

/// Read the source edges or calculate the dragged edges from their widths.
/// This visits a row without allocating another copy of its geometry.
fn row_boundaries<'a>(row: &'a document::table::Row, coordinates: &'a [f32], changed: Option<&'a [f32]>) -> impl Iterator<Item = f32> + 'a {
    let start = coordinates.first().copied().unwrap_or_default();
    let original = move |line: usize| coordinates.get(line).or_else(|| coordinates.last()).copied().unwrap_or(start) - start;
    let mut column = row.first_grid();
    let mut position = original(column);
    let edited = changed.filter(|widths| widths.len() == row.cells.len());
    std::iter::once(position).chain(row.cells.iter().enumerate().map(move |(index, cell)| {
        if let Some(widths) = edited {
            position += widths[index];
        } else {
            column = column.saturating_add(cell.span());
            position = original(column);
        }
        position
    }))
}

/// Merge the per-row cell boundaries into a shared grid, then remap each cell's span.
fn regrid(table: &mut Table, coordinates: &[f32], changed: &[(usize, Vec<f32>)]) -> Result<(), CmdError> {
    let edits: BTreeMap<_, _> = changed.iter().map(|(row, widths)| (*row, widths.as_slice())).collect();
    // Most rows reuse the same few boundary positions. Intern exact
    // coordinates before sorting. Apply the geometric tolerance to the
    // ordered result so that insertion order cannot affect the grid.
    let mut distinct = HashSet::from([0.0f32.to_bits()]);
    for (index, row) in table.rows.iter().enumerate() {
        for edge in row_boundaries(row, coordinates, edits.get(&index).copied()) {
            if !edge.is_finite() {
                return Err(CmdError::Failed("invalid table boundary".into()));
            }
            distinct.insert(edge.to_bits());
        }
    }
    let mut grid: Vec<_> = distinct.into_iter().map(f32::from_bits).collect();
    grid.sort_unstable_by(f32::total_cmp);
    grid.dedup_by(|higher, lower| (*higher - *lower).abs() < 0.01);
    if grid.len() > MAX_COLS + 1 {
        return Err(CmdError::Failed(format!("Limit the table to {MAX_COLS} columns.")));
    }

    // Validate all rows before mutating the table. A flat run of spans
    // replaces a separately allocated vector for every row.
    let mut starts = Vec::with_capacity(table.rows.len());
    let mut spans = Vec::new();
    for (index, row) in table.rows.iter().enumerate() {
        let mut lines = row_boundaries(row, coordinates, edits.get(&index).copied()).map(|edge| nearest_line(&grid, edge));
        let first = lines.next().unwrap_or(0);
        starts.push(first as u32);
        let mut last = first;
        for next in lines {
            let width = next.saturating_sub(last);
            if width == 0 {
                return Err(CmdError::Failed("Increase the cell widths before moving this border.".into()));
            }
            spans.push(width as u32);
            last = next;
        }
    }

    table.grid = grid.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let mut spans = spans.into_iter();
    for (row, first) in table.rows.iter_mut().zip(starts) {
        row.props.grid_before = first;
        for (cell, width) in row.cells.iter_mut().zip(spans.by_ref()) {
            cell.props.span = width;
        }
    }
    clear_preferred_width(table);
    Ok(())
}

fn nearest_line(grid: &[f32], x: f32) -> usize {
    let index = grid.partition_point(|&edge| edge < x);
    match (index.checked_sub(1).and_then(|before| grid.get(before)), grid.get(index)) {
        (Some(&a), Some(&b)) if x - a <= b - x => index - 1,
        (Some(_), None) => index - 1,
        _ => index,
    }
}

fn clear_preferred_width(table: &mut Table) {
    table.props.width = None;
    table.props.width_pct = None;
    super::table::sync_cell_widths(table);
}

pub(crate) fn set_widths(table: &mut Table, widths: Vec<f32>) {
    if widths.len() == table.cols() && widths.iter().all(|width| width.is_finite() && *width >= 0.0) {
        table.grid = widths;
        clear_preferred_width(table);
    }
}

pub(crate) fn placed_at_offset(table: &Table) -> bool {
    let Some(placement) = table.props.float.as_ref() else {
        return false;
    };
    placement.h_align.is_none()
}

pub(crate) fn keep_start_edge(session: &mut Session, page: usize, target: &ResizeTarget) -> Result<(), CmdError> {
    if !target.rtl {
        return Ok(());
    }
    let Some((left, right)) = bounds_near_page(&session.layout(), page, target) else { return Ok(()) };
    let delta = (right - left) - (target.right() - target.left());
    if !delta.is_finite() || delta.abs() <= 0.05 {
        return Ok(());
    }
    let grid = session.doc.table_mut(target.story, &target.table)?;
    move_start_edge(grid, delta, false);
    touch(session, target)
}

fn owned_cells<'a>(layout: &'a DocLayout, page: usize, target: &'a ResizeTarget) -> impl Iterator<Item = DrawnCell> + 'a {
    page_cells(layout, page).filter_map(|(story, path, cell)| (story == target.story && path == &target.table).then_some(cell))
}

fn pages_by_proximity(length: usize, start: usize) -> impl Iterator<Item = usize> {
    std::iter::once(start).chain(
        (1..length)
            .flat_map(move |distance| [start.checked_add(distance).filter(|&page| page < length), start.checked_sub(distance)].into_iter().flatten()),
    )
}

fn bounds_near_page(layout: &DocLayout, page: usize, target: &ResizeTarget) -> Option<(f32, f32)> {
    pages_by_proximity(layout.pages.len(), page).find_map(|candidate| {
        let mut cells = owned_cells(layout, candidate, target);
        let first = cells.next()?.rect;
        Some(cells.fold((first.x, first.right()), |(min, max), cell| (min.min(cell.rect.x), max.max(cell.rect.right()))))
    })
}

fn measured_heights(layout: &DocLayout, doc: &Document, page: usize, target: &ResizeTarget) -> BTreeMap<usize, f32> {
    let Some(table) = doc.table(target.story, &target.table) else { return BTreeMap::new() };
    let rows = pages_by_proximity(layout.pages.len(), page).find_map(|candidate| {
        let cells: Vec<_> = owned_cells(layout, candidate, target).collect();
        measure_geometry(table, &cells).map(|(_, rows)| rows)
    });
    rows.into_iter().flatten().map(|row| (row.row, row.bottom - row.top)).collect()
}

pub(crate) fn touch(session: &mut Session, target: &ResizeTarget) -> Result<(), CmdError> {
    fn invalidate(table: &mut Table, limit: usize) {
        use document::Block;
        if limit == 0 {
            return;
        }
        for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
            for block in &mut cell.blocks {
                match std::sync::Arc::make_mut(block) {
                    Block::Text(text) => text.touch(),
                    Block::Grid(nested) => invalidate(nested, limit - 1),
                }
            }
        }
    }

    let table = session.doc.table_mut(target.story, &target.table)?;
    invalidate(table, document::table::MAX_TABLE_DEPTH + 1);
    session.touch();
    Ok(())
}

#[cfg(test)]
mod tests;
