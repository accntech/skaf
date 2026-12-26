//! Table selection, insertion, movement, and autofit from page coordinates.

use std::{
    collections::{HashMap, HashSet},
    ops::ControlFlow,
};

use serde_json::Value;
use skaf_docs_geom::{Point, Rect};
use skaf_docs_layout::{DocLayout, Placed, hit::LineHit};
use skaf_docs_model::{Document, Path, Pos, StoryRef, Table, para::Anchor, props::TableFloat};

use super::table_resize::{self, DrawnRow, Edge, PageTable, REACH, ResizeTarget, clean_reach, holds, span};
use super::{sel_result, table};
use crate::{CellRange, CmdError, CmdResult, CommandSpec, Selection, Session, p};

const COLUMN_ABOVE: f32 = 6.0;
const COLUMN_BELOW: f32 = 1.5;
const ROW_LEFT: f32 = 24.0;
const CELL_EDGE: f32 = 5.5;
pub(crate) const INSERT_REACH: f32 = 3.5;
const INSERT_OUT: f32 = 14.0;
const BUTTON_OUT: f32 = 8.0;
const HANDLE_SIZE: f32 = 8.0;
const HANDLE_GAP: f32 = 2.0;
const MAX_MOVE: f32 = 1584.0;

pub fn specs() -> Vec<CommandSpec> {
    type Gesture = (&'static str, &'static str, &'static str, fn(&mut Session, &Value) -> CmdResult, &'static str, bool);
    let routes: [Gesture; 4] = [
        (
            "table.selectAt",
            "Click to Select Table Cells",
            "Table Layout › Table › Select",
            select_at,
            r#"{"page": n, "x": pt, "y": pt, "toX"?: pt, "toY"?: pt, "reach"?: pt, "extend"?: bool, "anchorRow"?: n} (Click in a row, column, cell or table selection area. Drag to select through toX and toY. Shift-click with extend to select rows from the row at anchorRow or from the current selection.)"#,
            true,
        ),
        (
            "table.insertAt",
            "Click to Add a Row or Column",
            "Table Layout › Rows & Columns",
            insert_at,
            r#"{"page": n, "x": pt, "y": pt, "reach"?: pt} (Click an insert area to add and select that row or column.)"#,
            false,
        ),
        (
            "table.moveDrag",
            "Move Table by Dragging",
            "Table Layout › Table",
            move_drag,
            r#"{"page": n, "x": pt, "y": pt, "toX": pt, "toY": pt, "reach"?: pt} (Drag a table's move handle in the main body. The table floats at the drop position.)"#,
            false,
        ),
        (
            "table.fitColumn",
            "Double-Click to AutoFit the Column",
            "Table Layout › Cell Size",
            fit_column,
            r#"{"page": n, "x": pt, "y": pt, "reach"?: pt} (Fit the column before the border to its contents.)"#,
            false,
        ),
    ];
    routes
        .into_iter()
        .map(|(id, label, ribbon, command, schema, selection_only)| {
            let entry = CommandSpec::new(id, label, ribbon, command).params(schema);
            if selection_only { entry.pure() } else { entry }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot<Index = usize> {
    Handle,
    Insert(Axis, Index),
    Select(Axis, Index),
    Cell(Index, Index),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target<Geometry = ResizeTarget> {
    pub action: Spot,
    pub geom: Geometry,
}

impl<Geometry> Target<Geometry> {
    fn with_geometry<T>(&self, geometry: T) -> Target<T> {
        Target { action: self.action, geom: geometry }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsertMark<Point = (f32, f32)> {
    pub center: Point,
    pub guide: [Point; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpotArea<Geometry = ResizeTarget> {
    pub hitbox: Rect,
    pub target: Target<Geometry>,
}

impl<Geometry> SpotArea<Geometry> {
    pub fn holds(&self, x: f32, y: f32) -> bool {
        holds(self.hitbox, x, y)
    }
}

impl SpotArea<&ResizeTarget> {
    fn into_owned(self) -> SpotArea {
        SpotArea { hitbox: self.hitbox, target: self.target.with_geometry(self.target.geom.clone()) }
    }
}

pub fn handle(table: &ResizeTarget) -> Rect {
    table.corner_control(true, HANDLE_SIZE, HANDLE_GAP)
}

fn starts_on_page(table: &ResizeTarget) -> bool {
    table.rows.first().is_some_and(|row| row.row == 0)
}

fn drawn_column(table: &ResizeTarget, x: f32) -> usize {
    let count = table.cols.len().saturating_sub(1);
    let drawn = table.cols.get(1..).unwrap_or_default().partition_point(|edge| *edge <= x).min(count.saturating_sub(1));
    if table.rtl { count.saturating_sub(1 + drawn) } else { drawn }
}

fn drawn_row(table: &ResizeTarget, y: f32) -> usize {
    table.rows.iter().find(|row| row.bottom > y).or_else(|| table.rows.last()).map_or(0, |row| row.row)
}

struct RowMargin {
    bounds: (f32, f32),
    blockers: Vec<(f32, f32)>,
}

impl RowMargin {
    fn new(layout: &DocLayout, doc: &Document, page: usize, table: &ResizeTarget, lines: &[LineHit<'_>]) -> Option<Self> {
        if !movable(table) || doc.table(table.story, &table.table)?.props.float.is_some() {
            return None;
        }
        let page = layout.pages.get(page)?;
        let bounds = if table.rtl { (table.right().max(page.body.right()), page.w) } else { (0.0, table.left().min(page.body.x)) };
        let mut blockers: Vec<_> = lines
            .iter()
            .filter(|line| line.source.path.0.len() <= 1 && if table.rtl { line.right > table.right() } else { line.left < table.left() })
            .map(|line| (line.top, line.bottom))
            .collect();
        blockers.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut bottom = f32::NEG_INFINITY;
        for (_, end) in &mut blockers {
            bottom = bottom.max(*end);
            *end = bottom;
        }
        Some(Self { bounds, blockers })
    }

    fn area(&self, row: &DrawnRow) -> Option<Rect> {
        let limit = self.blockers.partition_point(|&(top, _)| top < row.bottom - 0.5);
        if limit > 0 && self.blockers[limit - 1].1 > row.top + 0.5 {
            return None;
        }
        let (left, right) = self.bounds;
        Some(span(left, row.top, right, row.bottom))
    }
}

// Yield hit areas in priority order. A pointer lookup can stop without
// building a list or copying table geometry for unselected regions.
fn visit_regions<B>(
    group: &PageTable,
    margin: Option<&RowMargin>,
    reach: f32,
    mut visit: impl FnMut(Rect, Spot) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let table = &group.target;
    let left = table.left();
    let top = table.top();
    if starts_on_page(table) {
        let square = handle(table);
        let pad = reach * 0.5;
        visit(span(square.x - pad, square.y - pad, square.right() + pad, square.bottom() + pad), Spot::Handle)?;
    }

    let borders = table.rows.iter().fold(0u64, |mask, row| mask | row.visible_edges);
    for (line, x) in table.cols.iter().copied().enumerate() {
        if borders & (1u64 << line) != 0 {
            visit(span(x - INSERT_REACH, top - INSERT_OUT, x + INSERT_REACH, top), Spot::Insert(Axis::Vertical, table.grid_line(line)))?;
        }
    }
    let count = table.cols.len().saturating_sub(1);
    for (drawn, edges) in table.cols.windows(2).enumerate() {
        let logical = if table.rtl { count - 1 - drawn } else { drawn };
        visit(span(edges[0], top - COLUMN_ABOVE, edges[1], top + COLUMN_BELOW), Spot::Select(Axis::Vertical, logical))?;
    }

    let (min, max) = (left - ROW_LEFT, left - 0.01);
    let mut previous = None;
    for row in &table.rows {
        // Measured rows are unique and ordered, so only the preceding row
        // can have emitted this row's start boundary.
        for (index, y) in [(row.row, row.top), (row.row.saturating_add(1), row.bottom)] {
            if previous.replace(index) != Some(index) {
                visit(span(min, y - INSERT_REACH, max, y + INSERT_REACH), Spot::Insert(Axis::Horizontal, index))?;
            }
        }
    }
    for row in &table.rows {
        visit(span(min, row.top, max, row.bottom), Spot::Select(Axis::Horizontal, row.row))?;
    }
    if let Some(margin) = margin {
        for row in &table.rows {
            if let Some(area) = margin.area(row) {
                visit(area, Spot::Select(Axis::Horizontal, row.row))?;
            }
        }
    }
    let inside = CELL_EDGE.max(reach + 2.5);
    for cell in &group.cells {
        let rect = cell.rect;
        visit(span(rect.x, rect.y, rect.x + inside, rect.bottom()), Spot::Cell(cell.row, cell.cell))?;
    }
    ControlFlow::Continue(())
}

fn body_lines(layout: &DocLayout, story: StoryRef, page: usize) -> Vec<LineHit<'_>> {
    if story != StoryRef::Body {
        return Vec::new();
    }
    layout.pages.get(page).map(|page| skaf_docs_layout::hit::page_lines(page, story)).unwrap_or_default()
}

pub fn spots(layout: &DocLayout, doc: &Document, story: StoryRef, page: usize, reach: f32) -> Vec<SpotArea> {
    let reach = clean_reach(reach);
    let lines = body_lines(layout, story, page);
    let mut result = Vec::new();
    for group in table_resize::page_tables(layout, doc, page).into_iter().filter(|group| group.target.story == story) {
        let margin = RowMargin::new(layout, doc, page, &group.target, &lines);
        let _ = visit_regions(&group, margin.as_ref(), reach, |area, spot| {
            let borrowed = SpotArea { hitbox: area, target: Target { action: spot, geom: &group.target } };
            result.push(borrowed.into_owned());
            ControlFlow::<()>::Continue(())
        });
    }
    result
}

pub fn target_at(layout: &DocLayout, doc: &Document, story: StoryRef, page: usize, x: f32, y: f32, reach: f32) -> Option<Target> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let reach = clean_reach(reach);
    let tables = table_resize::page_tables(layout, doc, page);
    if table_resize::pick_border(tables.iter().map(|group| &group.target), x, y, reach).is_some() {
        return None;
    }
    let lines = body_lines(layout, story, page);
    let mut best = None::<Target>;
    for group in tables {
        let table = &group.target;
        if table.story != story || best.as_ref().is_some_and(|prior| prior.geom.table.0.len() >= table.table.0.len()) {
            continue;
        }
        let margin = RowMargin::new(layout, doc, page, table, &lines);
        if let ControlFlow::Break(spot) = visit_regions(&group, margin.as_ref(), reach, |area, spot| {
            let region = SpotArea { hitbox: area, target: Target { action: spot, geom: table } };
            if region.holds(x, y) { ControlFlow::Break(region.target.action) } else { ControlFlow::Continue(()) }
        }) {
            best = Some(Target { action: spot, geom: group.target });
        }
    }
    best
}

pub fn handle_table(layout: &DocLayout, doc: &Document, story: StoryRef, page: usize, x: f32, y: f32, reach: f32) -> Option<ResizeTarget> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let pad = clean_reach(reach) * 0.5;
    table_resize::tables_on(layout, doc, page)
        .into_iter()
        .filter(|table| {
            if table.story != story || !starts_on_page(table) {
                return false;
            }
            let handle = handle(table);
            let (start, end) = if table.rtl { (table.left(), handle.right() + pad) } else { (handle.x - pad, table.right()) };
            holds(span(start, handle.y - pad, end, table.bottom()), x, y)
        })
        .max_by_key(|table| table.table.0.len())
}

pub fn caret_handles(layout: &DocLayout, doc: &Document, story: StoryRef, table: &Path, page: usize) -> (Option<Rect>, Option<Rect>) {
    let last = doc.table(story, table).and_then(|grid| grid.rows.len().checked_sub(1));
    // Scan this page once for both ends. Only consult a neighbor if it could
    // suppress a repeated first or last row.
    let edges = |number: usize| {
        let mut first = false;
        let mut end = false;
        if let Some(sheet) = layout.pages.get(number) {
            for item in &sheet.items {
                let Placed::Cell { story: owner, table: path, row, .. } = item else { continue };
                if *owner != story || path != table {
                    continue;
                }
                first |= *row == 0;
                end |= Some(*row) == last;
                if first && end {
                    break;
                }
            }
        }
        (first, end)
    };
    let (starts, ends) = edges(page);
    let show_move = starts && !page.checked_sub(1).is_some_and(|n| edges(n).0);
    let show_size = ends && !page.checked_add(1).is_some_and(|n| edges(n).1);
    if show_move || show_size {
        for target in table_resize::tables_on(layout, doc, page) {
            if target.story == story && target.table == *table {
                return (show_move.then(|| handle(&target)), show_size.then(|| target.handle()));
            }
        }
    }
    (None, None)
}

impl InsertMark {
    fn along(center: (f32, f32), a: f32, b: f32, fixed: f32, vertical: bool) -> Self {
        let point = |offset| if vertical { (fixed, offset) } else { (offset, fixed) };
        Self { center, guide: [point(a), point(b)] }
    }
}

pub fn insert_mark(target: &Target) -> Option<InsertMark> {
    let table = &target.geom;
    let mark = match target.action {
        Spot::Insert(Axis::Vertical, line) => {
            let x = *table.cols.get(table.grid_line(line))?;
            InsertMark::along((x, table.top() - BUTTON_OUT), table.top(), table.bottom(), x, true)
        }
        Spot::Insert(Axis::Horizontal, line) => {
            let height = line
                .checked_sub(1)
                .and_then(|prior| table.rows.iter().find(|row| row.row == prior))
                .map(|row| row.bottom)
                .or_else(|| table.rows.iter().find(|row| row.row == line).map(|row| row.top))?;
            InsertMark::along((table.left() - BUTTON_OUT, height), table.left(), table.right(), height, false)
        }
        _ => return None,
    };
    Some(mark)
}

pub fn movable(table: &ResizeTarget) -> bool {
    (table.story, table.table.0.len()) == (StoryRef::Body, 1)
}

fn bounded_move(distance: f32) -> f32 {
    if distance.is_finite() { distance.clamp(-MAX_MOVE, MAX_MOVE) } else { 0.0 }
}

pub fn moved_to(layout: &DocLayout, page: usize, table: &ResizeTarget, dx: f32, dy: f32) -> (f32, f32) {
    let (width, usable_bottom) = layout.pages.get(page).map_or((0.0, 0.0), |page| (page.w, page.body.bottom()));
    let limit_x = (width - (table.right() - table.left())).max(0.0);
    let limit_y = (usable_bottom - (table.bottom() - table.top())).max(0.0);
    let clean = |position: f32, offset, limit: f32| {
        if position.is_finite() && limit.is_finite() { (position + bounded_move(offset)).clamp(0.0, limit) } else { 0.0 }
    };
    (clean(table.left(), dx, limit_x), clean(table.top(), dy, limit_y))
}

fn page_cells(layout: &DocLayout) -> impl Iterator<Item = (usize, &Placed)> {
    layout.pages.iter().enumerate().flat_map(|(page, layout)| layout.items.iter().map(move |item| (page, item)))
}

pub fn cell_rects(layout: &DocLayout, doc: &Document, range: &CellRange) -> Vec<(usize, Rect)> {
    let Some(table) = doc.table(range.story, &range.table) else { return Vec::new() };
    let selected: HashSet<_> = range.iter_cells(table).collect();
    page_cells(layout)
        .filter_map(|(page, item)| {
            let Placed::Cell { rect, story, table, row, cell, covered: false, .. } = item else { return None };
            (*story == range.story && table == &range.table && selected.contains(&(*row, *cell))).then_some((page, *rect))
        })
        .collect()
}

struct SelectedRows<'a> {
    doc: &'a Document,
    start: &'a Pos,
    end: &'a Pos,
    known: HashMap<&'a [u32], HashMap<usize, bool>>,
}

impl<'a> SelectedRows<'a> {
    fn whole(&mut self, table: &'a [u32], row: usize) -> bool {
        let Some(row_number) = u32::try_from(row).ok() else { return false };
        let previous = self.known.entry(table).or_default();
        *previous.entry(row).or_insert_with(|| {
            let locate = |position: &Pos| position.path.0.strip_prefix(table).and_then(|path| path.first().copied());
            let a = locate(self.start);
            let b = locate(self.end);
            if a.is_some() && b.is_some() {
                return false;
            }
            let a_inside = a == Some(row_number);
            let b_inside = b == Some(row_number);
            let endpoints = if a_inside || b_inside { table::row_ends(self.doc, self.start.story, &Path(table.to_vec()), row) } else { None };
            let before = if a_inside {
                endpoints.as_ref().is_some_and(|(first, _)| first == self.start)
            } else {
                self.start.path.0.iter().cmp(table.iter().chain(std::iter::once(&row_number))).is_lt()
            };
            let after = if b_inside {
                endpoints.as_ref().is_some_and(|(_, last)| last == self.end)
            } else {
                self.end.path.0.iter().cmp(table.iter().chain(std::iter::once(&row_number))).is_gt()
            };
            before && after
        })
    }

    fn outer_whole(&mut self, mut table: &'a [u32]) -> bool {
        while let Some((outer, [row, _, _])) = table.split_last_chunk::<3>() {
            if self.whole(outer, *row as usize) {
                return true;
            }
            table = outer;
        }
        false
    }
}

pub fn selection_rects(layout: &DocLayout, doc: &Document, a: &Pos, b: &Pos, page_hint: usize) -> Vec<(usize, Rect)> {
    let mut text = layout.selection_rects(doc, a, b, page_hint);
    if a.story != b.story {
        return text;
    }
    let mut selected = SelectedRows { doc, start: a.min(b), end: a.max(b), known: HashMap::new() };
    let mut covered = HashMap::<usize, Vec<Rect>>::new();
    let mut cells = Vec::new();
    for (page, item) in page_cells(layout) {
        let Placed::Cell { rect, story, table, row, covered: false, .. } = item else { continue };
        if *story == a.story && selected.whole(&table.0, *row) && !selected.outer_whole(&table.0) {
            cells.push((page, *rect));
            covered.entry(page).or_default().push(*rect);
        }
    }
    text.retain(|(page, rect)| {
        let center = Point::new(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
        covered.get(page).is_none_or(|areas| !areas.iter().any(|area| area.contains(center)))
    });
    text.extend(cells);
    text
}

struct Click {
    page: usize,
    x: f32,
    y: f32,
    reach: f32,
}

impl Click {
    fn parse(args: &Value) -> Result<Self, CmdError> {
        let page = table_resize::click_page(args)?;
        Ok(Self { page, x: p::req_f32(args, "x")?, y: p::req_f32(args, "y")?, reach: p::f32(args, "reach").unwrap_or(REACH) })
    }

    fn target(&self, layout: &DocLayout, session: &Session) -> Result<Target, CmdError> {
        if self.page >= layout.pages.len() {
            return Err(CmdError::Params(format!("Page {} does not exist.", self.page)));
        }
        target_at(layout, &session.doc, session.sel.drag.end.story, self.page, self.x, self.y, self.reach)
            .ok_or_else(|| CmdError::Failed("Click a table selection area or its button.".into()))
    }

    fn drag(&self, args: &Value) -> Result<(f32, f32), CmdError> {
        Ok((p::req_f32(args, "toX")? - self.x, p::req_f32(args, "toY")? - self.y))
    }
}

fn select_at(session: &mut Session, args: &Value) -> CmdResult {
    let click = Click::parse(args)?;
    let Target { action: spot, geom: target } = click.target(&session.layout(), session)?;
    let table = table_at(session, &target)?;
    let last_row = table.rows.len().saturating_sub(1);
    let last_col = table.cols().saturating_sub(1);
    let to = p::f32(args, "toX").zip(p::f32(args, "toY"));
    let (rows, cols) = match spot {
        Spot::Handle => ((0, last_row), (0, last_col)),
        Spot::Select(Axis::Vertical, column) => {
            let end = to.map_or(column, |(x, _)| drawn_column(&target, x));
            ((0, last_row), (column, end))
        }
        Spot::Select(Axis::Horizontal, row) => {
            let end = to.map_or(row, |(_, y)| drawn_row(&target, y));
            let start = if p::bool(args, "extend").unwrap_or(false) {
                match p::u64(args, "anchorRow") {
                    Some(index) => usize::try_from(index).unwrap_or(usize::MAX).min(last_row),
                    None => anchor_row(session, &target.table, row),
                }
            } else {
                row
            };
            ((start, end), (0, last_col))
        }
        Spot::Cell(row, cell) => {
            let (first, last) = table::grid_cols(table, row, cell);
            let (end_row, left, right) = to.map_or((row, first, last), |(x, y)| {
                let endpoint = drawn_column(&target, x);
                (drawn_row(&target, y), first.min(endpoint), last.max(endpoint))
            });
            ((row, end_row), (left, right))
        }
        Spot::Insert(_, _) => return Err(CmdError::Failed("Click a selection area away from the insert button.".into())),
    };
    table::select_range(session, target.story, &target.table, rows, cols)
}

fn table_at<'a>(session: &'a Session, target: &ResizeTarget) -> Result<&'a Table, CmdError> {
    session.doc.table(target.story, &target.table).ok_or_else(|| CmdError::Failed("Choose a position occupied by a table.".into()))
}

pub fn anchor_row(session: &Session, table: &Path, clicked: usize) -> usize {
    if let Some(range) = session.cell_range().filter(|range| range.table == *table) {
        if clicked < range.rows.0 {
            return range.rows.1;
        }
        return range.rows.0;
    }
    session.sel.drag.start.path.cell().filter(|(path, _, _)| path == table).map_or(clicked, |(_, row, _)| row)
}

enum Insertion {
    Row(usize),
    Column(usize),
}

impl Insertion {
    fn caret(&self, table: &Table) -> Result<(usize, usize, bool), CmdError> {
        match *self {
            Self::Row(line) => Ok((line.saturating_sub(1), 0, line != 0)),
            Self::Column(line) => {
                for (row_id, row) in table.rows.iter().enumerate() {
                    let mut grid = row.first_grid();
                    for (cell_id, cell) in row.cells.iter().enumerate() {
                        if line == grid {
                            return Ok((row_id, cell_id, false));
                        }
                        grid = grid.saturating_add(cell.span());
                    }
                    if line == grid
                        && let Some(last) = row.cells.len().checked_sub(1)
                    {
                        return Ok((row_id, last, true));
                    }
                }
                Err(CmdError::Failed("Choose a position on a column border.".into()))
            }
        }
    }

    fn selected(&self) -> ((usize, usize), (usize, usize)) {
        match *self {
            Self::Row(row) => ((row, row), (0, usize::MAX)),
            Self::Column(col) => ((0, usize::MAX), (col, col)),
        }
    }
}

fn insert_at(session: &mut Session, args: &Value) -> CmdResult {
    let click = Click::parse(args)?;
    let target = click.target(&session.layout(), session)?;
    let shape = match target.action {
        Spot::Insert(Axis::Horizontal, line) => Insertion::Row(line),
        Spot::Insert(Axis::Vertical, line) => Insertion::Column(line),
        _ => return Err(CmdError::Failed("Use an insert button outside the selection area.".into())),
    };
    let table = table_at(session, &target.geom)?;
    let (row, cell, after) = shape.caret(table)?;
    let original = (table.rows.len(), table.cols());
    let mut address = target.geom.table.clone();
    address.0.extend([
        u32::try_from(row).map_err(|_| CmdError::Params("invalid table row".into()))?,
        u32::try_from(cell).map_err(|_| CmdError::Params("invalid table column".into()))?,
        0,
    ]);
    session.column = None;
    session.sel = Selection::caret(Pos::new(target.geom.story, address, 0));
    match shape {
        Insertion::Row(_) => table::row(session, after)?,
        Insertion::Column(_) => table::col(session, after)?,
    };
    let table = table_at(session, &target.geom)?;
    if (table.rows.len(), table.cols()) == original {
        return Err(CmdError::Failed("The table has reached its row or column limit.".into()));
    }
    let (rows, columns) = shape.selected();
    table::select_range(session, target.geom.story, &target.geom.table, rows, columns)
}

pub fn corner(layout: &DocLayout, story: StoryRef, address: &Path) -> Option<(usize, f32, f32)> {
    layout.pages.iter().enumerate().find_map(|(index, page)| {
        let mut hits = page.items.iter().filter_map(|item| match item {
            Placed::Cell { rect, story: owner, table, .. } if *owner == story && table == address && rect.x.is_finite() && rect.y.is_finite() => {
                Some(*rect)
            }
            _ => None,
        });
        let hit = hits.next()?;
        Some(hits.fold((index, hit.x, hit.y), |(_, x, y), cell| (index, x.min(cell.x), y.min(cell.y))))
    })
}

fn move_drag(session: &mut Session, args: &Value) -> CmdResult {
    let click = Click::parse(args)?;
    let (dx, dy) = click.drag(args)?;
    let layout = session.layout();
    let target = click.target(&layout, session)?;
    if target.action != Spot::Handle {
        return Err(CmdError::Failed("Click the move handle on a table.".into()));
    }
    let geom = target.geom;
    if !movable(&geom) {
        return Err(CmdError::Failed("Select a table in the main text before moving it.".into()));
    }
    let (x, y) = moved_to(&layout, click.page, &geom, dx, dy);
    if (x - geom.left()).abs() < 0.01 && (y - geom.top()).abs() < 0.01 {
        return sel_result(session);
    }

    let table = session.doc.table_mut(geom.story, &geom.table)?;
    let position = table.props.float.get_or_insert_with(|| TableFloat {
        h_rel: Anchor::Column,
        v_rel: Anchor::Paragraph,
        dist: [9.0, 0.0, 9.0, 0.0],
        overlap: true,
        ..Default::default()
    });
    (position.h_align, position.v_align) = (None, None);
    table_resize::touch(session, &geom)?;
    if let Some((page, actual_x, actual_y)) = corner(&session.layout(), geom.story, &geom.table)
        && page == click.page
    {
        if let Some(float) = session.doc.table_mut(geom.story, &geom.table)?.props.float.as_mut() {
            float.x = bounded_move(float.x + x - actual_x);
            float.y = bounded_move(float.y + y - actual_y);
        }
        table_resize::touch(session, &geom)?;
    }
    sel_result(session)
}

fn fit_column(session: &mut Session, args: &Value) -> CmdResult {
    let click = Click::parse(args)?;
    let layout = session.layout();
    let target = table_resize::resize_target(&layout, &session.doc, click.page, click.x, click.y, click.reach)
        .filter(|target| matches!(target.edge, Edge::Line(table_resize::Axis::Across, _)))
        .ok_or_else(|| CmdError::Failed("Choose a position on a column border.".into()))?;
    let Edge::Line(table_resize::Axis::Across, drawn) = target.edge else { return sel_result(session) };
    let table = table_at(session, &target)?;
    let logical = target.grid_line(drawn).checked_sub(1).ok_or_else(|| CmdError::Failed("Choose a border with a column to its left.".into()))?;
    let measured = skaf_docs_layout::measure_table_columns(&session.doc, table);
    let &(min, preferred) = measured.get(logical).ok_or_else(|| CmdError::Failed("Choose an existing column.".into()))?;
    let current = (target.cols[drawn] - target.cols[target.grid_line(logical)]).abs();
    let available = current + space_after(&layout, &session.doc, click.page, &target).max(0.0);
    let delta = preferred.min(available.max(min)) - current;
    if let Some(widths) = target.plan(if target.rtl { -delta } else { delta }, 0.0, true).widths {
        let table = session.doc.table_mut(target.story, &target.table)?;
        let keep = table_resize::placed_at_offset(table);
        table_resize::set_widths(table, widths);
        table_resize::touch(session, &target)?;
        if keep {
            table_resize::keep_start_edge(session, click.page, &target)?;
        }
    }
    sel_result(session)
}

fn space_after(layout: &DocLayout, doc: &Document, page: usize, table: &ResizeTarget) -> f32 {
    let Some(page_box) = layout.pages.get(page) else { return 0.0 };
    let mut margin = if table.rtl { page_box.body.x } else { page_box.body.right() };
    if let Some((outer, row, cell)) = table.table.cell()
        && let Some(parent) = doc.table(table.story, &outer)
        && let Some(bounds) = table_resize::cell_box(layout, page, table.story, &outer, row, cell)
    {
        let padding = skaf_docs_layout::cell_margins(doc, parent, row, cell);
        margin = if table.rtl { margin.max(bounds.x + padding[1]) } else { margin.min(bounds.right() - padding[3]) };
    }
    if table.rtl { table.left() - margin } else { margin - table.right() }
}

#[cfg(test)]
mod tests;
