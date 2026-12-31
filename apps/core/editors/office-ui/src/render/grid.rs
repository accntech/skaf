//! Excel-parity worksheet viewport. Variable column widths and row heights stay
//! in sparse f64 prefix-sum axes so 1,048,576 × 16,384 coordinates scroll at
//! O(log K) cost while preserving exact workbook typography, number formats,
//! borders, fills, merges, text overflow, comments, and Excel interactions.
mod oriented_text;
#[cfg(test)]
mod number_format_tests;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashSet},
    rc::Rc,
};

use gpui::{prelude::*, *};
use gpui_base::input::{InputAccessibility, InputEditorStyle};
use gpui_component::{
    WindowExt as _,
    dialog::{DialogClose, DialogFooter},
    input::TextareaState,
    menu::{ContextMenuExt as _, PopupMenuItem, ShowContextMenu},
    scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
};
use skaf_sheets_engine::{
    BorderEdge, BorderStyle, CellBorders, CellMerge, CellStyle, DEFAULT_COL_WIDTH_PX,
    DEFAULT_ROW_HEIGHT_PX, FormattedCell, HorizontalAlign, SheetLayout, TextOrientation,
    VerticalAlign, WorkbookSession,
};
use ui::{Colors, col};
use unicode_segmentation::UnicodeSegmentation as _;

use super::{
    OfficeView,
    ranges::{CellRange, FillDirection, Position},
    short_text,
};
use crate::document::{CellKind, GRID_COLUMNS, GRID_ROWS, Target, column_label};

pub(super) const ROW_HEADER_WIDTH: f32 = 40.;
pub(super) const COLUMN_HEADER_HEIGHT: f32 = 20.;
const MIN_COL_WIDTH: f64 = 16.;
const MAX_COL_WIDTH: f64 = 1200.;
const MIN_ROW_HEIGHT: f64 = 12.;
const MAX_ROW_HEIGHT: f64 = 600.;

/// Excel green accent color for selection outlines, active headers, and active sheet tabs.
/// The worksheet surface stays light-paper themed even in dark mode so Excel cell colors,
/// fills, and borders always render with true fidelity.
pub(super) fn excel_accent() -> Rgba {
    rgb(0x107c41)
}

fn row_header_width(max_row_index: u32) -> f32 {
    let label = max_row_index.saturating_add(1);
    if label >= 1_000_000 {
        64.
    } else if label >= 100_000 {
        56.
    } else if label >= 10_000 {
        48.
    } else {
        ROW_HEADER_WIDTH
    }
}

fn activate_grid_header(
    header: Stateful<Div>,
    accent: Rgba,
    activate: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let mouse_activate = activate.clone();
    header
        .focusable()
        .tab_stop(false)
        .focus_visible(move |style| style.bg(accent.opacity(0.22)))
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            mouse_activate(w, cx);
            w.prevent_default();
        })
        .on_click(move |event, w, cx| {
            // Mouse selection already happens on press so the grid keeps focus.
            if !matches!(event, ClickEvent::Mouse(_)) {
                activate(w, cx);
            }
        })
}

#[derive(Clone, Debug)]
struct AxisEntry {
    index: u32,
    size: f64,
    /// Cumulative sum of `(entry.size - default_size)` for all entries up to and including this one.
    cum_delta: f64,
}

/// Sparse prefix-sum coordinate map over up to 1,048,576 rows or 16,384 columns.
#[derive(Clone, Debug)]
struct AxisMetrics {
    default_size: f64,
    count: u32,
    entries: Vec<AxisEntry>,
}

impl AxisMetrics {
    fn uniform(default_size: f64, count: u32) -> Self {
        Self {
            default_size,
            count,
            entries: Vec::new(),
        }
    }

    fn build(
        default_size: f64,
        count: u32,
        explicit: &BTreeMap<u32, f64>,
        hidden: &HashSet<u32>,
        user_overrides: &BTreeMap<(usize, u32), f64>,
        sheet: usize,
        resize_preview: Option<(u32, f64)>,
    ) -> Self {
        let mut combined: BTreeMap<u32, f64> = BTreeMap::new();
        for (&idx, &size) in explicit {
            if idx < count {
                combined.insert(idx, size);
            }
        }
        for &idx in hidden {
            if idx < count {
                combined.insert(idx, 0.0);
            }
        }
        for (&(s, idx), &size) in user_overrides.range((sheet, 0)..=(sheet, u32::MAX)) {
            if s == sheet && idx < count {
                combined.insert(idx, size);
            }
        }
        if let Some((index, size)) = resize_preview {
            combined.insert(index, size);
        }
        let mut entries = Vec::with_capacity(combined.len());
        let mut cum = 0.0;
        for (index, size) in combined {
            if (size - default_size).abs() < 1e-6 {
                continue;
            }
            cum += size - default_size;
            entries.push(AxisEntry {
                index,
                size,
                cum_delta: cum,
            });
        }
        Self {
            default_size,
            count,
            entries,
        }
    }

    fn size_of(&self, index: u32) -> f64 {
        match self.entries.binary_search_by_key(&index, |e| e.index) {
            Ok(pos) => self.entries[pos].size,
            Err(_) => self.default_size,
        }
    }

    /// Unzoomed start offset of `index` (`0..=count`).
    fn offset_of(&self, index: u32) -> f64 {
        let clamped = index.min(self.count);
        let pos = self.entries.partition_point(|e| e.index < clamped);
        let delta = if pos == 0 {
            0.0
        } else {
            self.entries[pos - 1].cum_delta
        };
        f64::from(clamped) * self.default_size + delta
    }

    fn total_extent(&self) -> f64 {
        let delta = self.entries.last().map_or(0.0, |e| e.cum_delta);
        (f64::from(self.count) * self.default_size + delta).max(self.default_size)
    }

    /// First index whose end edge is strictly greater than `offset`.
    fn index_at(&self, offset: f64) -> u32 {
        if offset <= 0.0 || self.count == 0 {
            return 0;
        }
        let mut lo = 0u32;
        let mut hi = self.count;
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if self.offset_of(mid) <= offset {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn next_visible(&self, mut index: u32, delta: i32) -> u32 {
        if self.count == 0 {
            return 0;
        }
        let max_idx = self.count - 1;
        let step = delta.signum();
        if step == 0 {
            return index.min(max_idx);
        }
        let mut remaining = delta.unsigned_abs();
        while remaining > 0 {
            let candidate = if step > 0 {
                if index >= max_idx {
                    break;
                }
                index + 1
            } else {
                if index == 0 {
                    break;
                }
                index - 1
            };
            index = candidate;
            if self.size_of(index) > 0.0 {
                remaining -= 1;
            }
        }
        index
    }

    fn visible(&self, offset: f64, scale: f64, span: Pixels) -> Vec<VisibleSlot> {
        let mut slots = Vec::new();
        let view_end = offset + f64::from(f32::from(span)) / scale;
        let mut idx = self.index_at(offset);
        while idx < self.count {
            let start = self.offset_of(idx);
            if start >= view_end {
                break;
            }
            let sz = self.size_of(idx);
            if sz > 0.0 {
                slots.push(VisibleSlot {
                    index: idx,
                    pos: px(((start - offset) * scale) as f32),
                    size: px((sz * scale) as f32),
                });
            }
            idx += 1;
        }
        slots
    }
}

#[derive(Clone, Copy, Debug)]
struct VisibleSlot {
    index: u32,
    pos: Pixels,
    size: Pixels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeAxis {
    Column,
    Row,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SheetResize {
    sheet: usize,
    axis: ResizeAxis,
    index: u32,
    size: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
struct ResizeDrag {
    resize: SheetResize,
    start_mouse: Pixels,
    start_size: f64,
}

impl ResizeDrag {
    fn new(
        sheet: usize,
        axis: ResizeAxis,
        index: u32,
        start_mouse: Pixels,
        start_size: f64,
    ) -> Self {
        Self {
            resize: SheetResize {
                sheet,
                axis,
                index,
                size: None,
            },
            start_mouse,
            start_size,
        }
    }

    fn update(&mut self, position: Point<Pixels>, scale: f64) {
        let (mouse, min, max) = match self.resize.axis {
            ResizeAxis::Column => (position.x, MIN_COL_WIDTH, MAX_COL_WIDTH),
            ResizeAxis::Row => (position.y, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT),
        };
        let delta = f64::from(f32::from(mouse - self.start_mouse)) / scale;
        let size = (self.start_size + delta).clamp(min, max);
        self.resize.size = (delta != 0. && (size - self.start_size).abs() >= 1e-6).then_some(size);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BorderDrawMode {
    Outline,
    Grid,
    Erase,
}

impl BorderDrawMode {
    fn accessibility_description(self) -> &'static str {
        match self {
            Self::Outline => "Draw border mode. Press Escape to stop.",
            Self::Grid => "Draw border grid mode. Press Escape to stop.",
            Self::Erase => "Erase border mode. Press Escape to stop.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BorderSide {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BorderHit {
    sheet: usize,
    range: CellRange,
    side: BorderSide,
}

impl BorderHit {
    fn stroke(self, end: Self, mode: BorderDrawMode) -> (CellRange, Option<BorderSide>) {
        let first = (
            self.range.first.0.min(end.range.first.0),
            self.range.first.1.min(end.range.first.1),
        );
        let last = (
            self.range.last.0.max(end.range.last.0),
            self.range.last.1.max(end.range.last.1),
        );
        let side = (self.range == end.range && mode != BorderDrawMode::Grid).then_some(self.side);
        (CellRange::new(first, last), side)
    }
}

#[derive(Clone)]
pub(crate) struct SheetGrid {
    focus: FocusHandle,
    scroll: GridScroll,
}

impl SheetGrid {
    pub(super) fn new(cx: &Context<OfficeView>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            scroll: GridScroll::default(),
        }
    }

    pub(crate) fn focus(&self, w: &mut Window, cx: &mut Context<OfficeView>) {
        w.focus(&self.focus, cx);
    }

    pub(super) fn is_focused(&self, w: &Window) -> bool {
        self.focus.is_focused(w)
    }

    pub(crate) fn jump(&self, (row, column): (u32, u32)) {
        self.finish_edit();
        let x = self.scroll.col_axis.borrow().offset_of(column);
        let y = self.scroll.row_axis.borrow().offset_of(row);
        self.scroll.x.set(x);
        self.scroll.y.set(y);
    }

    pub(crate) fn origin(&self) -> (u32, u32) {
        (
            self.scroll.row_axis.borrow().index_at(self.scroll.y.get()),
            self.scroll.col_axis.borrow().index_at(self.scroll.x.get()),
        )
    }

    pub(crate) fn offset(&self) -> (f64, f64) {
        (self.scroll.x.get(), self.scroll.y.get())
    }

    pub(crate) fn restore_offset(&self, (x, y): (f64, f64)) {
        self.finish_edit();
        self.scroll.set_position(x, y);
    }

    pub(super) fn reveal(&self, row: u32, column: u32) {
        self.scroll.reveal(row, column);
    }

    pub(super) fn set_scale(&self, zoom: f32) {
        self.scroll.scale.set(f64::from(zoom) / 100.);
    }

    pub(crate) fn sync_sheet(&self, sheet: usize, layout: Option<&SheetLayout>) {
        self.scroll.sync_axes(sheet, layout);
    }

    pub(crate) fn swap_resize(&self, resize: SheetResize) -> SheetResize {
        let mut sizes = match resize.axis {
            ResizeAxis::Column => self.scroll.user_col_widths.borrow_mut(),
            ResizeAxis::Row => self.scroll.user_row_heights.borrow_mut(),
        };
        let key = (resize.sheet, resize.index);
        let size = match resize.size {
            Some(size) => sizes.insert(key, size),
            None => sizes.remove(&key),
        };
        SheetResize { size, ..resize }
    }

    pub(crate) fn resizing(&self) -> bool {
        self.scroll.resize_drag.get().is_some()
    }

    pub(crate) fn inline_active(&self) -> bool {
        self.scroll.inline_active.get()
    }

    pub(crate) fn finish_edit(&self) {
        self.scroll.inline_active.set(false);
    }

    pub(crate) fn set_selection_end(&self, end: Option<Position>) {
        self.scroll.selection_end.set(end);
    }

    pub(crate) fn selection_end(&self) -> Option<Position> {
        self.scroll.selection_end.get()
    }

    pub(super) fn border_draw_mode(&self) -> Option<BorderDrawMode> {
        self.scroll.border_draw_mode.get()
    }

    pub(super) fn set_border_draw_mode(&mut self, mode: BorderDrawMode) {
        self.scroll.border_draw_mode.set(Some(mode));
        self.scroll.border_hover.set(None);
        self.scroll.border_start.set(None);
    }

    pub(crate) fn clear_border_draw_mode(&mut self) {
        self.scroll.border_draw_mode.set(None);
        self.scroll.border_hover.set(None);
        self.scroll.border_start.set(None);
    }
}

/// Scroll offsets are unzoomed so zooming keeps the visible origin stable.
#[derive(Clone)]
struct GridScroll(Rc<GridScrollState>);

impl Default for GridScroll {
    fn default() -> Self {
        Self(Rc::new(GridScrollState::default()))
    }
}

struct GridScrollState {
    bounds: Cell<Bounds<Pixels>>,
    frame_width: Cell<Pixels>,
    scale: Cell<f64>,
    x: Cell<f64>,
    y: Cell<f64>,
    inline_active: Cell<bool>,
    selection_end: Cell<Option<Position>>,
    selecting: Cell<bool>,
    fill_dragging: Cell<bool>,
    fill_target: Cell<Option<Position>>,
    resize_drag: Cell<Option<ResizeDrag>>,
    border_draw_mode: Cell<Option<BorderDrawMode>>,
    border_hover: Cell<Option<BorderHit>>,
    border_start: Cell<Option<BorderHit>>,
    col_axis: RefCell<AxisMetrics>,
    row_axis: RefCell<AxisMetrics>,
    user_col_widths: RefCell<BTreeMap<(usize, u32), f64>>,
    user_row_heights: RefCell<BTreeMap<(usize, u32), f64>>,
}

impl Default for GridScrollState {
    fn default() -> Self {
        Self {
            bounds: Cell::default(),
            frame_width: Cell::default(),
            scale: Cell::new(1.0),
            x: Cell::new(0.0),
            y: Cell::new(0.0),
            inline_active: Cell::new(false),
            selection_end: Cell::new(None),
            selecting: Cell::new(false),
            fill_dragging: Cell::new(false),
            fill_target: Cell::new(None),
            resize_drag: Cell::new(None),
            border_draw_mode: Cell::new(None),
            border_hover: Cell::new(None),
            border_start: Cell::new(None),
            col_axis: RefCell::new(AxisMetrics::uniform(DEFAULT_COL_WIDTH_PX, GRID_COLUMNS)),
            row_axis: RefCell::new(AxisMetrics::uniform(DEFAULT_ROW_HEIGHT_PX, GRID_ROWS)),
            user_col_widths: RefCell::new(BTreeMap::new()),
            user_row_heights: RefCell::new(BTreeMap::new()),
        }
    }
}

impl std::ops::Deref for GridScroll {
    type Target = GridScrollState;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl GridScroll {
    fn border_hit(
        &self,
        sheet: usize,
        layout: Option<&SheetLayout>,
        position: Point<Pixels>,
    ) -> Option<BorderHit> {
        let viewport = self.bounds.get();
        if !viewport.contains(&position) {
            return None;
        }
        let offset = position - viewport.origin;
        let scale = self.scale();
        let x = self.x.get() + f64::from(f32::from(offset.x)) / scale;
        let y = self.y.get() + f64::from(f32::from(offset.y)) / scale;
        let cols = self.col_axis.borrow();
        let rows = self.row_axis.borrow();
        let cell = (rows.index_at(y), cols.index_at(x));
        let range = layout
            .and_then(|layout| layout.merge_at(cell.0, cell.1))
            .map_or_else(
                || CellRange::new(cell, cell),
                |m| CellRange::new((m.first_row, m.first_col), (m.last_row, m.last_col)),
            );
        let side = [
            (BorderSide::Top, y - rows.offset_of(range.first.0)),
            (BorderSide::Bottom, rows.offset_of(range.last.0 + 1) - y),
            (BorderSide::Left, x - cols.offset_of(range.first.1)),
            (BorderSide::Right, cols.offset_of(range.last.1 + 1) - x),
        ]
        .into_iter()
        .min_by(|(_, a), (_, b)| a.total_cmp(b))?
        .0;
        Some(BorderHit { sheet, range, side })
    }

    fn sync_axes(&self, sheet: usize, layout: Option<&SheetLayout>) {
        let user_cols = self.user_col_widths.borrow();
        let user_rows = self.user_row_heights.borrow();
        let empty_map = BTreeMap::new();
        let empty_set = HashSet::new();
        let preview = |axis| {
            let drag = self
                .resize_drag
                .get()
                .filter(|drag| drag.resize.sheet == sheet && drag.resize.axis == axis)?;
            Some((drag.resize.index, drag.resize.size?))
        };
        let (col_default, col_explicit, col_hidden) = match layout {
            Some(l) => (l.default_col_width_px, &l.col_widths_px, &l.hidden_cols),
            None => (DEFAULT_COL_WIDTH_PX, &empty_map, &empty_set),
        };
        let (row_default, row_explicit, row_hidden) = match layout {
            Some(l) => (l.default_row_height_px, &l.row_heights_px, &l.hidden_rows),
            None => (DEFAULT_ROW_HEIGHT_PX, &empty_map, &empty_set),
        };
        *self.col_axis.borrow_mut() = AxisMetrics::build(
            col_default,
            GRID_COLUMNS,
            col_explicit,
            col_hidden,
            &user_cols,
            sheet,
            preview(ResizeAxis::Column),
        );
        *self.row_axis.borrow_mut() = AxisMetrics::build(
            row_default,
            GRID_ROWS,
            row_explicit,
            row_hidden,
            &user_rows,
            sheet,
            preview(ResizeAxis::Row),
        );
    }

    fn scale(&self) -> f64 {
        self.scale.get().max(0.01)
    }

    fn limits(&self) -> (f64, f64) {
        let viewport = self.bounds.get().size;
        let scale = self.scale();
        (
            (self.col_axis.borrow().total_extent() - f64::from(f32::from(viewport.width)) / scale)
                .max(0.),
            (self.row_axis.borrow().total_extent() - f64::from(f32::from(viewport.height)) / scale)
                .max(0.),
        )
    }

    fn set_position(&self, x: f64, y: f64) -> bool {
        let (max_x, max_y) = self.limits();
        let x = x.clamp(0., max_x);
        let y = y.clamp(0., max_y);
        let previous_x = self.x.replace(x);
        let previous_y = self.y.replace(y);
        (x, y) != (previous_x, previous_y)
    }

    fn scroll_by(&self, delta: Point<Pixels>) -> bool {
        let scale = self.scale();
        let changed = self.set_position(
            self.x.get() - f64::from(f32::from(delta.x)) / scale,
            self.y.get() - f64::from(f32::from(delta.y)) / scale,
        );
        if changed {
            self.inline_active.set(false);
        }
        changed
    }

    fn reveal(&self, row: u32, column: u32) {
        fn reveal_axis(offset: f64, first: f64, cell: f64, viewport: f64) -> f64 {
            if first < offset || viewport < cell {
                first
            } else if first + cell > offset + viewport {
                first + cell - viewport
            } else {
                offset
            }
        }
        let height = self.bounds.get().size.height;
        let scale = self.scale();
        let height = f64::from(f32::from(height)) / scale;
        let (y, gutter) = {
            let rows = self.row_axis.borrow();
            let y = reveal_axis(
                self.y.get(),
                rows.offset_of(row),
                rows.size_of(row).max(1.0),
                height,
            )
            .clamp(0., (rows.total_extent() - height).max(0.));
            (y, px(row_header_width(rows.index_at(y + height))))
        };
        // A jump to larger row numbers can widen the gutter in the next frame.
        // Place the destination using the width that frame will actually have.
        let width = f64::from(f32::from((self.frame_width.get() - gutter).max(px(0.)))) / scale;
        let cols = self.col_axis.borrow();
        let x = reveal_axis(
            self.x.get(),
            cols.offset_of(column),
            cols.size_of(column).max(1.0),
            width,
        )
        .clamp(0., (cols.total_extent() - width).max(0.));
        self.x.set(x);
        self.y.set(y);
    }
}

impl ScrollbarHandle for GridScroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    fn content_size(&self) -> Size<Pixels> {
        size(
            px((self.col_axis.borrow().total_extent() * self.scale()) as f32),
            px((self.row_axis.borrow().total_extent() * self.scale()) as f32),
        )
    }

    fn offset(&self) -> Point<Pixels> {
        point(
            px((-self.x.get() * self.scale()) as f32),
            px((-self.y.get() * self.scale()) as f32),
        )
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let old = self.offset();
        let scale = self.scale();
        let extent = self.content_size() - self.viewport_bounds().size;
        let (max_x, max_y) = self.limits();
        let axis = |current: Pixels, previous, extent: Pixels, exact, limit| {
            if current == previous {
                exact
            } else if current <= -extent {
                limit
            } else {
                -f64::from(f32::from(current)) / scale
            }
        };
        if self.set_position(
            axis(offset.x, old.x, extent.width, self.x.get(), max_x),
            axis(offset.y, old.y, extent.height, self.y.get(), max_y),
        ) {
            self.inline_active.set(false);
        }
    }
}

fn fill_drag_range(base: CellRange, target: Position) -> Option<(CellRange, FillDirection)> {
    let (row, column) = target;
    let (up, down) = (base.first.0.saturating_sub(row), row.saturating_sub(base.last.0));
    let (left, right) = (base.first.1.saturating_sub(column), column.saturating_sub(base.last.1));
    let vertical = up.max(down);
    let horizontal = left.max(right);
    if vertical > 0 && vertical >= horizontal {
        if up > 0 {
            Some((CellRange::new((row, base.first.1), base.last), FillDirection::Up))
        } else {
            Some((CellRange::new(base.first, (row, base.last.1)), FillDirection::Down))
        }
    } else if left > 0 {
        Some((CellRange::new((base.first.0, column), base.last), FillDirection::Left))
    } else if right > 0 {
        Some((CellRange::new(base.first, (base.last.0, column)), FillDirection::Right))
    } else {
        None
    }
}

struct GridFrame {
    book: WorkbookSession,
    grid: SheetGrid,
    editor: WeakEntity<OfficeView>,
    sheet: usize,
    selection: Option<Target>,
    focused: bool,
    range: Option<CellRange>,
    reference_range: Option<CellRange>,
    inline_input: Option<(Entity<TextareaState>, CellKind)>,
    border_draw_mode: Option<BorderDrawMode>,
    gridlines: bool,
    busy: bool,
    zoom: f32,
    dark: bool,
}

impl OfficeView {
    pub(super) fn workbook(&self, colors: Colors, window: &Window, cx: &Context<Self>) -> AnyElement {
        let sheet = self.displayed_sheet();
        let Some(book) = self
            .workbook_session()
            .filter(|book| book.has_cell_grid(sheet))
        else {
            return col()
                .flex_1()
                .p_4()
                .text_color(colors.muted)
                .child("This tab has no editable cell grid.")
                .into_any_element();
        };
        self.sheets
            .grid
            .sync_sheet(sheet, book.sheet_layout(sheet));
        let editing_sheet = sheet == self.index;
        let border_draw_mode = self.sheets.grid.border_draw_mode().filter(|_| {
            editing_sheet && !self.busy && !self.sheets.grid.inline_active() && !self.draft_changed(cx)
        });
        let frame = GridFrame {
            book: book.clone(),
            grid: self.sheets.grid.clone(),
            editor: cx.weak_entity(),
            sheet,
            selection: self.selection.filter(|_| editing_sheet),
            focused: self.sheets.grid.is_focused(window),
            range: self
                .selected_range()
                .filter(|range| editing_sheet && range.first != range.last),
            reference_range: self.picked_formula_range(cx),
            inline_input: (editing_sheet && self.sheets.grid.inline_active())
                .then(|| (self.input.clone(), self.cell_kind)),
            border_draw_mode,
            gridlines: self.sheets.gridlines,
            busy: self.busy,
            zoom: self.sheets.zoom,
            dark: colors.dark,
        };
        let grid = self.sheets.grid.clone();
        let frame_editor = cx.weak_entity();
        div()
            .id("office-grid-scroll")
            .debug_selector(|| "office-grid-scroll".into())
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .role(Role::Grid)
            .aria_label("Worksheet cells")
            .when_some(border_draw_mode, |grid, mode| {
                grid.aria_description(mode.accessibility_description())
            })
            .track_focus(&self.sheets.grid.focus)
            .on_action(cx.listener(|view, _: &ShowContextMenu, w, cx| {
                if !view.sheets.grid.focus.is_focused(w)
                    || !view
                        .selection
                        .is_some_and(|target| view.show_cell_comment(target, w, cx))
                {
                    cx.propagate();
                }
            }))
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                let scroll = &view.sheets.grid.scroll;
                if let Some(mut drag) = scroll.resize_drag.get() {
                    let previous = drag.resize.size;
                    drag.update(event.position, scroll.scale());
                    if drag.resize.size != previous {
                        scroll.resize_drag.set(Some(drag));
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, w, cx| view.finish_grid_drag(w, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, w, cx| view.finish_grid_drag(w, cx)),
            )
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape"
                    && !view.sheets.grid.inline_active()
                    && view.sheets.grid.border_draw_mode().is_some()
                {
                    view.sheets.grid.clear_border_draw_mode();
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if view.sheets.grid.inline_active() && !view.busy {
                    match event.keystroke.key.as_str() {
                        "escape" => {
                            view.revert_draft(w, cx);
                            w.focus(&view.sheets.grid.focus, cx);
                            w.prevent_default();
                            cx.stop_propagation();
                        }
                        "tab" => {
                            let backward = event.keystroke.modifiers.shift;
                            view.commit_and_step(0, if backward { -1 } else { 1 }, w, cx);
                            w.prevent_default();
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }
            }))
            .on_key_down(cx.listener(Self::grid_key))
            .on_pinch(cx.listener(|view, event: &PinchEvent, w, cx| {
                if event.delta != 0. {
                    let factor = (1. + event.delta).clamp(0.5, 2.0);
                    view.set_sheet_zoom(view.sheets.zoom * factor, w, cx);
                    cx.stop_propagation();
                }
            }))
            .on_scroll(move |event, w, cx| {
                if event.modifiers.control || event.modifiers.platform {
                    let dy = f32::from(event.delta.pixel_delta(px(24.)).y);
                    if dy != 0. {
                        let factor = (1. + dy * 0.004).clamp(0.8, 1.25);
                        if let Some(editor) = frame_editor.upgrade() {
                            editor.update(cx, |view, cx| {
                                view.set_sheet_zoom(view.sheets.zoom * factor, w, cx);
                            });
                        }
                        cx.stop_propagation();
                        return;
                    }
                }
                let mut delta = event
                    .delta
                    .pixel_delta(px(DEFAULT_ROW_HEIGHT_PX as f32 * grid.scroll.scale() as f32));
                if event.modifiers.shift && delta.x == px(0.) {
                    delta = point(delta.y, px(0.));
                }
                if grid.scroll.scroll_by(delta) {
                    cx.stop_propagation();
                    if let Some(editor) = frame_editor.upgrade() {
                        cx.notify(editor.entity_id());
                    }
                }
            })
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let mut grid = frame.render(bounds, window, cx).into_any_element();
                        grid.prepaint_as_root(
                            bounds.origin,
                            size(
                                AvailableSpace::Definite(bounds.size.width),
                                AvailableSpace::Definite(bounds.size.height),
                            ),
                            window,
                            cx,
                        );
                        grid
                    },
                    |_, mut grid, window, cx| grid.paint(window, cx),
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    fn border_draw_hit(&self, sheet: usize, position: Point<Pixels>) -> Option<BorderHit> {
        if sheet != self.index || self.browsing_formula_sheet() {
            return None;
        }
        let layout = self.workbook_session()?.sheet_layout(sheet);
        self.sheets.grid.scroll.border_hit(sheet, layout, position)
    }

    fn finish_border_draw(&mut self, hit: Option<BorderHit>, w: &mut Window, cx: &mut Context<Self>) {
        let scroll = &self.sheets.grid.scroll;
        let start = scroll.border_start.take();
        let mode = self.sheets.grid.border_draw_mode();
        let hover_changed = scroll.border_hover.replace(hit) != hit;
        if start.is_some() || hover_changed {
            cx.notify();
        }
        if let (Some(start), Some(end), Some(mode)) = (start, hit, mode)
            && start.sheet == end.sheet
            && self.allow_navigation(cx)
        {
            let (range, side) = start.stroke(end, mode);
            self.apply_drawn_sheet_border(range, mode, side, w, cx);
        }
    }

    fn finish_grid_drag(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.insert_formula_reference(w, cx);
        self.sheets.grid.scroll.selecting.set(false);
        if let Some(drag) = self.sheets.grid.scroll.resize_drag.take()
            && drag.resize.size.is_some()
        {
            if !self.busy {
                self.record_grid_resize(drag.resize);
            }
            cx.notify();
        }
        if self.sheets.grid.scroll.fill_dragging.replace(false) {
            if let Some(target) = self.sheets.grid.scroll.fill_target.take()
                && let Some(base) = self.selected_range()
                && let Some((expanded, direction)) = fill_drag_range(base, target)
            {
                self.fill_from_selection(base, expanded, direction, w, cx);
            }
            cx.notify();
        }
    }

    fn start_grid_resize(&mut self, drag: ResizeDrag, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.draft_changed(cx) && !self.browsing_formula_sheet() {
            self.sheets.grid.focus(w, cx);
            w.prevent_default();
        }
        self.sheets.grid.scroll.resize_drag.set(Some(drag));
    }

    fn record_grid_resize(&mut self, resize: SheetResize) {
        let previous = self.sheets.grid.swap_resize(resize);
        self.history.apply_view(previous);
    }

    pub(super) fn commit_and_step(
        &mut self,
        row_delta: i32,
        col_delta: i32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Target::Cell(_, row, column)) = self.selection {
            self.finish_formula_references(w, cx);
            let (next_row, next_col) = self.step_grid_position((row, column), row_delta, col_delta);
            if self.draft_changed(cx) {
                self.apply_input_and_select(Some(Target::Cell(self.index, next_row, next_col)), w, cx);
            } else {
                let next = (self.index, next_row, next_col);
                self.go_to_range(next, next, w, cx);
            }
        }
    }

    fn step_grid_position(&self, (row, column): Position, row_delta: i32, col_delta: i32) -> Position {
        let merge = self.workbook_session().and_then(|book| book.sheet_layout(self.index))
            .and_then(|layout| layout.merge_at(row, column));
        let scroll = &self.sheets.grid.scroll;
        let row = if row_delta == 0 { row } else {
            let edge = merge.map_or(row, |merge| if row_delta > 0 { merge.last_row } else { merge.first_row });
            scroll.row_axis.borrow().next_visible(edge, row_delta)
        };
        let column = if col_delta == 0 { column } else {
            let edge = merge.map_or(column, |merge| if col_delta > 0 { merge.last_col } else { merge.first_col });
            scroll.col_axis.borrow().next_visible(edge, col_delta)
        };
        self.resolve_merge_anchor(row, column)
    }

    fn grid_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sheets.grid.focus.is_focused(w) || self.busy {
            return;
        }
        let Some(Target::Cell(_, anchor_row, anchor_column)) = self.selection else {
            return;
        };
        let extend = event.keystroke.modifiers.shift;
        let cmd = event.keystroke.modifiers.secondary(cx);
        if event.keystroke.key == "1"
            && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && !extend
            && !event.keystroke.modifiers.alt
        {
            self.show_format_cells(w, cx);
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let (row, column) = if extend {
            self.sheets
                .grid
                .selection_end()
                .unwrap_or((anchor_row, anchor_column))
        } else {
            (anchor_row, anchor_column)
        };
        let scroll = &self.sheets.grid.scroll;
        let default_row = scroll.row_axis.borrow().default_size.max(1.0);
        let page =
            ((f64::from(f32::from(scroll.bounds.get().size.height)) / scroll.scale() / default_row)
                .floor() as i32)
                .max(1);

        let step_row = |r: u32, d: i32| scroll.row_axis.borrow().next_visible(r, d);

        let to = match event.keystroke.key.as_str() {
            "left" if cmd => (row, self.jump_data_col(row, column, -1)),
            "right" if cmd => (row, self.jump_data_col(row, column, 1)),
            "up" if cmd => (self.jump_data_row(row, column, -1), column),
            "down" if cmd => (self.jump_data_row(row, column, 1), column),
            "left" => self.step_grid_position((row, column), 0, -1),
            "right" => self.step_grid_position((row, column), 0, 1),
            "up" => self.step_grid_position((row, column), -1, 0),
            "down" => self.step_grid_position((row, column), 1, 0),
            "tab" => {
                let (next_row, next_col) = self.step_grid_position((anchor_row, anchor_column), 0, if extend { -1 } else { 1 });
                self.select(Target::Cell(self.index, next_row, next_col), w, cx);
                if self.selection == Some(Target::Cell(self.index, next_row, next_col)) {
                    self.sheets.grid.scroll.reveal(next_row, next_col);
                    cx.notify();
                }
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            "pageup" => (step_row(row, -page), column),
            "pagedown" => (step_row(row, page), column),
            "home" if cmd => (0, 0),
            "home" => (row, 0),
            "enter" => {
                if !extend && event.keystroke.modifiers.alt {
                    self.focus_cell_editor(w, cx);
                } else {
                    let (next_row, next_col) = self.step_grid_position((anchor_row, anchor_column), if extend { -1 } else { 1 }, 0);
                    self.select(Target::Cell(self.index, next_row, next_col), w, cx);
                    if self.selection == Some(Target::Cell(self.index, next_row, next_col)) {
                        self.sheets.grid.scroll.reveal(next_row, next_col);
                        cx.notify();
                    }
                }
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            "f2" => {
                self.focus_cell_editor(w, cx);
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            "backspace" | "delete" => {
                self.clear_cells(w, cx);
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            "c" | "v" if cmd => {
                if event.keystroke.key == "c" {
                    self.copy_cells(w, cx);
                } else {
                    self.paste_cells(w, cx);
                }
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            "d" | "r" if (cmd || event.keystroke.modifiers.control) && !extend => {
                let direction = if event.keystroke.key == "d" {
                    FillDirection::Down
                } else {
                    FillDirection::Right
                };
                self.fill_cells(direction, w, cx);
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            _ => {
                // Excel UX: typing any printable character while focused on a cell starts inline editing.
                if !cmd
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.is_empty()
                    && ch.chars().all(|c| !c.is_control())
                {
                    self.start_typed_cell_edit(ch, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
                return;
            }
        };
        if extend && self.allow_navigation(cx) {
            self.sheets.grid.set_selection_end(Some(to));
            self.sheets.grid.scroll.reveal(to.0, to.1);
            cx.notify();
        } else if !extend {
            let resolved = self.resolve_merge_anchor(to.0, to.1);
            self.select(Target::Cell(self.index, resolved.0, resolved.1), w, cx);
            if self.selection == Some(Target::Cell(self.index, resolved.0, resolved.1)) {
                self.sheets.grid.scroll.reveal(resolved.0, resolved.1);
                cx.notify();
            }
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    fn jump_data_row(&self, row: u32, col: u32, dir: i32) -> u32 {
        let Some(book) = self.workbook_session() else {
            return row;
        };
        let occupied = |r: u32| book.grid_cell(self.index, r, col).ok().flatten().is_some();
        let max_row = book
            .row_extents(self.index)
            .ok()
            .and_then(|m| m.keys().next_back().copied())
            .unwrap_or(row);
        if dir < 0 {
            if row == 0 {
                return 0;
            }
            let start_occ = occupied(row) && occupied(row - 1);
            let mut r = row - 1;
            while r > 0 && occupied(r) == start_occ {
                r -= 1;
            }
            if start_occ && !occupied(r) { r + 1 } else { r }
        } else {
            let limit = max_row.max(row);
            if row >= limit {
                return row;
            }
            let start_occ = occupied(row) && occupied(row + 1);
            let mut r = row + 1;
            while r < limit && occupied(r) == start_occ {
                r += 1;
            }
            if start_occ && !occupied(r) { r - 1 } else { r }
        }
    }

    fn jump_data_col(&self, row: u32, col: u32, dir: i32) -> u32 {
        let Some(book) = self.workbook_session() else {
            return col;
        };
        let occupied = |c: u32| book.grid_cell(self.index, row, c).ok().flatten().is_some();
        let max_col = book
            .row_extents(self.index)
            .ok()
            .and_then(|m| m.values().copied().max())
            .unwrap_or(col);
        if dir < 0 {
            if col == 0 {
                return 0;
            }
            let start_occ = occupied(col) && occupied(col - 1);
            let mut c = col - 1;
            while c > 0 && occupied(c) == start_occ {
                c -= 1;
            }
            if start_occ && !occupied(c) { c + 1 } else { c }
        } else {
            let limit = max_col.max(col);
            if col >= limit {
                return col;
            }
            let start_occ = occupied(col) && occupied(col + 1);
            let mut c = col + 1;
            while c < limit && occupied(c) == start_occ {
                c += 1;
            }
            if start_occ && !occupied(c) { c - 1 } else { c }
        }
    }

    pub(crate) fn resolve_merge_anchor(&self, row: u32, col: u32) -> (u32, u32) {
        self.workbook_session()
            .and_then(|book| book.sheet_layout(self.index))
            .and_then(|layout| layout.merge_at(row, col))
            .map_or((row, col), |m| (m.first_row, m.first_col))
    }

    fn focus_cell_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_edit_selected_cell() {
            self.sheets.grid.clear_border_draw_mode();
            self.sheets.grid.set_selection_end(None);
            self.sheets.grid.scroll.inline_active.set(true);
            self.input.update(cx, |input, cx| {
                input.focus(w, cx);
                let text = input.value();
                let last_line = text.lines().last().unwrap_or_default();
                let line = text.bytes().filter(|byte| *byte == b'\n').count() as u32;
                let column = if text.ends_with('\n') {
                    0
                } else {
                    last_line.encode_utf16().count() as u32
                };
                input.set_cursor_position(gpui_component::input::Position::new(line, column), w, cx);
            });
            cx.notify();
        }
    }

    fn start_typed_cell_edit(&mut self, initial: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_edit_selected_cell() {
            self.sheets.grid.clear_border_draw_mode();
            self.sheets.grid.set_selection_end(None);
            self.sheets.grid.scroll.inline_active.set(true);
            let looks_numeric = initial
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | '+'));
            if self.selected_cell_uses_text_format() {
                self.cell_kind = CellKind::Text;
            } else if self.baseline.text.is_empty() || self.baseline.text.starts_with('=') {
                self.cell_kind = if looks_numeric {
                    CellKind::Number
                } else {
                    CellKind::Text
                };
            }
            let text = initial.to_owned();
            self.input.update(cx, |input, cx| {
                let column = text.encode_utf16().count() as u32;
                input.set_value(text, w, cx);
                input.set_cursor_position(gpui_component::input::Position::new(0, column), w, cx);
            });
            cx.notify();
        }
    }

    fn select_grid_cell(
        &mut self,
        target: Target,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let target = match target {
            Target::Cell(sheet, r, c) if !extend => {
                let (ar, ac) = self.resolve_merge_anchor(r, c);
                Target::Cell(sheet, ar, ac)
            }
            other => other,
        };
        if !extend
            && self.selection != Some(target)
            && self.can_edit_selected_cell()
            && self.draft_changed(cx)
        {
            self.apply_input_and_select(Some(target), w, cx);
            return false;
        }
        if !self.allow_navigation(cx) {
            return false;
        }
        if extend
            && let (Some(Target::Cell(..)), Target::Cell(_, row, column)) = (self.selection, target)
        {
            self.sheets.grid.set_selection_end(Some((row, column)));
        } else if self.selection != Some(target) || self.sheets.grid.selection_end().is_some() {
            self.select(target, w, cx);
        }
        w.focus(&self.sheets.grid.focus, cx);
        cx.notify();
        true
    }

    fn show_cell_comment(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Target::Cell(sheet, row, column) = target else {
            return false;
        };
        if sheet != self.index {
            return false;
        }
        let Some(text) = self
            .workbook_session()
            .and_then(|book| book.cell_comment(sheet, row, column))
            .map(SharedString::from)
        else {
            return false;
        };
        if self.select_grid_cell(target, false, w, cx) {
            let title: SharedString =
                format!("Comment on {}{}", column_label(column), row + 1).into();
            let text = if text.trim().is_empty() {
                SharedString::from("This comment has no text.")
            } else {
                text
            };
            w.open_dialog(cx, move |dialog, w, _| {
                dialog
                    .title(title.clone())
                    .centered()
                    .close_button(false)
                    .child(
                        div()
                            .id("sheet-comment-text")
                            .debug_selector(|| "sheet-comment-text".into())
                            .max_h(w.viewport_size().height * 0.45)
                            .overflow_y_scroll()
                            .whitespace_normal()
                            .child(text.clone()),
                    )
                    .footer(
                        DialogFooter::new()
                            .child(DialogClose::new().trigger(|button| button.label("Close"))),
                    )
            });
        }
        true
    }

    fn select_entire_column(&mut self, column: u32, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        self.select(Target::Cell(self.index, 0, column), w, cx);
        self.sheets
            .grid
            .set_selection_end(Some((GRID_ROWS - 1, column)));
        w.focus(&self.sheets.grid.focus, cx);
        cx.notify();
    }

    fn select_entire_row(&mut self, row: u32, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        self.select(Target::Cell(self.index, row, 0), w, cx);
        self.sheets
            .grid
            .set_selection_end(Some((row, GRID_COLUMNS - 1)));
        w.focus(&self.sheets.grid.focus, cx);
        cx.notify();
    }

    fn select_used_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        self.select(Target::Cell(self.index, 0, 0), w, cx);
        self.sheets
            .grid
            .set_selection_end(Some((GRID_ROWS - 1, GRID_COLUMNS - 1)));
        w.focus(&self.sheets.grid.focus, cx);
        cx.notify();
    }

    fn auto_fit_column(&mut self, sheet: usize, column: u32, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(book) = self.workbook_session() else {
            return;
        };
        let mut best_chars = 8usize;
        if let Ok(extents) = book.row_extents(sheet) {
            for &row in extents.keys().take(500) {
                if let Ok(Some(cell)) = book.formatted_cell(sheet, row, column) {
                    let is_merged = book
                        .sheet_layout(sheet)
                        .and_then(|l| l.merge_at(row, column))
                        .is_some_and(|m| m.last_col > m.first_col);
                    if !is_merged {
                        let line_max = cell
                            .text
                            .lines()
                            .map(|l| l.chars().count())
                            .max()
                            .unwrap_or(0);
                        best_chars = best_chars.max(line_max);
                    }
                }
            }
        }
        let width = ((best_chars as f64) * 7.6 + 14.0).clamp(40.0, 520.0);
        let current = self.sheets.grid.scroll.col_axis.borrow().size_of(column);
        if (width - current).abs() < 1e-6 {
            return;
        }
        self.record_grid_resize(SheetResize {
            sheet,
            axis: ResizeAxis::Column,
            index: column,
            size: Some(width),
        });
        cx.notify();
    }

    fn auto_fit_row(&mut self, sheet: usize, row: u32, w: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(book) = self.workbook_session() else {
            return;
        };
        let Ok(columns) = book.row_cell_columns(sheet, row) else {
            return;
        };
        let layout = book.sheet_layout(sheet);
        let mut height = layout.map_or(DEFAULT_ROW_HEIGHT_PX, |l| l.default_row_height_px);
        let col_axis = self.sheets.grid.scroll.col_axis.borrow();
        let default_style = CellStyle::default();
        for column in columns {
            let width = col_axis.size_of(column);
            if width <= 0. || layout.and_then(|l| l.merge_at(row, column)).is_some() {
                continue;
            }
            let Ok(Some(cell)) = book.formatted_cell(sheet, row, column) else {
                continue;
            };
            if cell.text.is_empty() {
                continue;
            }
            let style = book
                .resolved_cell_style(sheet, row, column)
                .unwrap_or(&default_style);
            let text_height = cell_text_height(&cell, style, px(width as f32), w);
            height = height.max(f64::from(f32::from(text_height)));
        }
        drop(col_axis);
        let height = height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        let current = self.sheets.grid.scroll.row_axis.borrow().size_of(row);
        if (height - current).abs() < 1e-6 {
            return;
        }
        self.record_grid_resize(SheetResize {
            sheet,
            axis: ResizeAxis::Row,
            index: row,
            size: Some(height),
        });
        cx.notify();
    }
}

/// Geometry and styling collected for a single border/comment/selection overlay pass.
struct PaintOverlay {
    gridlines: bool,
    grid_color: Rgba,
    default_border_color: Rgba,
    accent: Rgba,
    col_lines: Vec<Pixels>,
    row_lines: Vec<Pixels>,
    merges: Vec<Bounds<Pixels>>,
    fills: Vec<(Bounds<Pixels>, Rgba)>,
    borders: Vec<(Bounds<Pixels>, skaf_sheets_engine::CellBorders)>,
    comments: Vec<Bounds<Pixels>>,
    selection_rect: Option<Bounds<Pixels>>,
    selection_is_range: bool,
    fill_preview_rect: Option<Bounds<Pixels>>,
}

struct CellText {
    element: AnyElement,
    spill_bounds: Option<Bounds<Pixels>>,
}

impl GridFrame {
    fn render(&self, bounds: Bounds<Pixels>, window: &Window, cx: &mut App) -> Div {
        let accent = excel_accent();
        let sheet_bg = rgb(0xffffff);
        let grid_color = rgb(0xd4d4d4);
        let (header_bg, header_border, header_active_bg, header_accent) = if self.dark {
            (rgb(0x252525), rgb(0x3a3a3a), rgb(0x333333), rgb(0x33b66f))
        } else {
            (rgb(0xf3f3f3), rgb(0xc8c8c8), rgb(0xe6e6e6), accent)
        };
        let sheet_fg = rgb(0x111111);
        let heading = px(COLUMN_HEADER_HEIGHT);
        let scroll = &self.grid.scroll;
        scroll.frame_width.set(bounds.size.width);
        let scale = f64::from(self.zoom) / 100.;
        scroll.scale.set(scale);
        let approx_span_h = (bounds.size.height - heading).max(px(0.));
        let max_vis_row = {
            let rows = scroll.row_axis.borrow();
            let view_end = scroll.y.get() + f64::from(f32::from(approx_span_h)) / scale;
            rows.index_at(view_end)
        };
        let gutter = px(row_header_width(max_vis_row));
        let span = size((bounds.size.width - gutter).max(px(0.)), approx_span_h);
        scroll
            .bounds
            .set(Bounds::new(bounds.origin + point(gutter, heading), span));
        scroll.set_position(scroll.x.get(), scroll.y.get());
        if self.inline_input.is_some()
            && let Some(Target::Cell(_, row, column)) = self.selection
        {
            scroll.reveal(row, column);
        }

        let scroll_x = scroll.x.get();
        let scroll_y = scroll.y.get();
        let col_axis = scroll.col_axis.borrow().clone();
        let row_axis = scroll.row_axis.borrow().clone();
        let visible_cols = col_axis.visible(scroll_x, scale, span.width);
        let visible_rows = row_axis.visible(scroll_y, scale, span.height);
        let layout = self.book.sheet_layout(self.sheet);

        let active_range = self.range.or_else(|| {
            let Target::Cell(_, r, c) = self.selection? else {
                return None;
            };
            if let Some(m) = layout.and_then(|l| l.merge_at(r, c)) {
                Some(CellRange::new(
                    (m.first_row, m.first_col),
                    (m.last_row, m.last_col),
                ))
            } else {
                Some(CellRange::new((r, c), (r, c)))
            }
        });

        let selection_flush_top = active_range
            .is_some_and(|r| ((row_axis.offset_of(r.first.0) - scroll_y) * scale).abs() < 0.5);
        let selection_flush_left = active_range
            .is_some_and(|r| ((col_axis.offset_of(r.first.1) - scroll_x) * scale).abs() < 0.5);

        let col_header = self.render_column_headers(
            &visible_cols,
            gutter,
            heading,
            span.width,
            header_bg,
            header_border,
            header_active_bg,
            header_accent,
            active_range,
            !selection_flush_top,
            &col_axis,
        );
        let row_header = self.render_row_headers(
            &visible_rows,
            gutter,
            heading,
            span.height,
            header_bg,
            header_border,
            header_active_bg,
            header_accent,
            active_range,
            !selection_flush_left,
            &row_axis,
        );

        let first_vis_row = visible_rows.first().map_or(0, |s| s.index);
        let last_vis_row = visible_rows.last().map_or(0, |s| s.index);
        let first_vis_col = visible_cols.first().map_or(0, |s| s.index);
        let last_vis_col = visible_cols.last().map_or(0, |s| s.index);

        let rect_of = |r1: u32, c1: u32, r2: u32, c2: u32| -> Bounds<Pixels> {
            let x1 = (col_axis.offset_of(c1) - scroll_x) * scale;
            let x2 = (col_axis.offset_of(c2 + 1) - scroll_x) * scale;
            let y1 = (row_axis.offset_of(r1) - scroll_y) * scale;
            let y2 = (row_axis.offset_of(r2 + 1) - scroll_y) * scale;
            Bounds::new(
                point(px(x1 as f32), px(y1 as f32)),
                size(px((x2 - x1).max(0.0) as f32), px((y2 - y1).max(0.0) as f32)),
            )
        };

        // Collect merges intersecting the visible viewport.
        let mut visible_merges: Vec<CellMerge> = Vec::new();
        if let Some(layout) = layout {
            for &m in &layout.merges {
                if m.last_row >= first_vis_row
                    && m.first_row <= last_vis_row
                    && m.last_col >= first_vis_col
                    && m.first_col <= last_vis_col
                {
                    visible_merges.push(m);
                }
            }
        }

        // Clamp large selection rectangles (such as full-column or full-row selections)
        // to the visible viewport with a small off-screen pad so GPU quads never overflow
        // and visible edges stay crisp.
        let clamp_to_viewport = |rect: Bounds<Pixels>| -> Option<Bounds<Pixels>> {
            let pad = px(4.);
            let min_x = -pad;
            let min_y = -pad;
            let max_x = span.width + pad;
            let max_y = span.height + pad;
            if rect.right() < min_x
                || rect.left() > max_x
                || rect.bottom() < min_y
                || rect.top() > max_y
            {
                return None;
            }
            let x1 = rect.left().clamp(min_x, max_x);
            let y1 = rect.top().clamp(min_y, max_y);
            let x2 = rect.right().clamp(min_x, max_x);
            let y2 = rect.bottom().clamp(min_y, max_y);
            Some(Bounds::from_corners(point(x1, y1), point(x2, y2)))
        };

        let raw_selection_rect =
            active_range.map(|r| rect_of(r.first.0, r.first.1, r.last.0, r.last.1));
        let reference_rect = self.reference_range
            .map(|r| rect_of(r.first.0, r.first.1, r.last.0, r.last.1))
            .and_then(clamp_to_viewport);
        let raw_fill_preview = self
            .grid
            .scroll
            .fill_dragging
            .get()
            .then(|| {
                let base = active_range?;
                let target = self.grid.scroll.fill_target.get()?;
                let (expanded, _) = fill_drag_range(base, target)?;
                Some(rect_of(expanded.first.0, expanded.first.1, expanded.last.0, expanded.last.1))
            })
            .flatten();

        let mut overlay = PaintOverlay {
            gridlines: self.gridlines,
            grid_color,
            default_border_color: rgb(0x000000),
            accent,
            col_lines: visible_cols.iter().map(|s| s.pos + s.size).collect(),
            row_lines: visible_rows.iter().map(|s| s.pos + s.size).collect(),
            merges: visible_merges
                .iter()
                .map(|m| rect_of(m.first_row, m.first_col, m.last_row, m.last_col))
                .collect(),
            fills: Vec::new(),
            borders: Vec::new(),
            comments: Vec::new(),
            selection_rect: raw_selection_rect.and_then(clamp_to_viewport),
            selection_is_range: self.range.is_some(),
            fill_preview_rect: raw_fill_preview.and_then(clamp_to_viewport),
        };

        let mut hit_cells: Vec<AnyElement> = Vec::new();
        let mut text_elements: Vec<AnyElement> = Vec::new();
        let mut spill_bounds = Vec::new();
        let mut add_cell_text = |row, column, merge| {
            if let Some(text) = self.build_cell_text(
                row,
                column,
                merge,
                &col_axis,
                &row_axis,
                scroll_x,
                scroll_y,
                scale,
                span.width,
                layout,
                window,
            ) {
                text_elements.push(text.element);
                spill_bounds.extend(text.spill_bounds);
            }
        };

        // Populate fills, borders, comments, interactive hit targets, and text for visible cells.
        for r_slot in &visible_rows {
            let r = r_slot.index;
            // Also check up to 8 columns to the left of the viewport for text overflowing rightward.
            let left_probe_start = first_vis_col.saturating_sub(8);
            for probe_col in left_probe_start..first_vis_col {
                if layout.and_then(|l| l.merge_at(r, probe_col)).is_some() {
                    continue;
                }
                add_cell_text(r, probe_col, None);
            }

            for c_slot in &visible_cols {
                let col_idx = c_slot.index;
                let cell_bounds = Bounds::new(
                    point(c_slot.pos, r_slot.pos),
                    size(c_slot.size, r_slot.size),
                );
                let merge = layout.and_then(|l| l.merge_at(r, col_idx));

                let style = self.book.cell_style(self.sheet, r, col_idx);
                let cell_borders = style.map_or_else(CellBorders::default, |s| s.borders);
                let borders = if let Some(m) = merge {
                    let anchor_borders = self
                        .book
                        .cell_style(self.sheet, m.first_row, m.first_col)
                        .map_or_else(CellBorders::default, |s| s.borders);
                    merged_cell_borders(m, r, col_idx, cell_borders, anchor_borders)
                } else {
                    if let Some(fill) = style.and_then(|s| s.fill) {
                        overlay.fills.push((cell_bounds, rgb(fill)));
                    }
                    cell_borders
                };
                if !borders.is_empty() {
                    overlay.borders.push((cell_bounds, borders));
                }

                // A merge has one text element and one hit target, built below.
                if merge.is_some() {
                    continue;
                }

                if self.book.cell_comment(self.sheet, r, col_idx).is_some() {
                    overlay.comments.push(cell_bounds);
                }

                hit_cells.push(self.hit_cell(r, col_idx, cell_bounds, None));
                add_cell_text(r, col_idx, None);
            }
        }

        // Render visible merged cells as single unified boxes.
        for &m in &visible_merges {
            let m_bounds = rect_of(m.first_row, m.first_col, m.last_row, m.last_col);
            if let Some(style) = self.book.cell_style(self.sheet, m.first_row, m.first_col)
                && let Some(fill) = style.fill
            {
                overlay.fills.push((m_bounds, rgb(fill)));
            }
            if self
                .book
                .cell_comment(self.sheet, m.first_row, m.first_col)
                .is_some()
            {
                overlay.comments.push(m_bounds);
            }
            hit_cells.push(self.hit_cell(m.first_row, m.first_col, m_bounds, Some(m)));
            add_cell_text(m.first_row, m.first_col, Some(m));
        }

        let mut inline_spills_right = false;
        // Inline editor positioned directly over the active cell/merge.
        let inline_editor = self.inline_input.as_ref().and_then(|_| {
            let Target::Cell(_, row, column) = self.selection? else {
                return None;
            };
            let cell_bounds = match layout.and_then(|l| l.merge_at(row, column)) {
                Some(m) => rect_of(m.first_row, m.first_col, m.last_row, m.last_col),
                None => rect_of(row, column, row, column),
            };
            let (edit_bounds, field) =
                self.inline_editor((row, column), cell_bounds, span, window, cx)?;
            inline_spills_right = edit_bounds.right() > cell_bounds.right();
            let outline = Bounds::new(
                cell_bounds.origin,
                size(cell_bounds.size.width, edit_bounds.size.height),
            );
            overlay.selection_rect = clamp_to_viewport(outline);
            Some(field)
        });

        // Keep the selection corner visible during horizontal overflow. Dragging to fill is
        // only available after editing ends.
        let can_fill = self.inline_input.is_none();
        let handle_bounds = if can_fill {
            raw_selection_rect
        } else {
            overlay.selection_rect
        };
        let fill_handle_pos =
            (!self.busy
                && self.border_draw_mode.is_none()
                && (can_fill || inline_spills_right)
                && self.reference_range.is_none())
                .then_some(handle_bounds)
                .flatten()
                .filter(|sel| {
                    sel.right() >= px(0.)
                        && sel.right() <= span.width + px(4.)
                        && sel.bottom() >= px(0.)
                        && sel.bottom() <= span.height + px(4.)
                })
                .map(|sel| point(sel.right() - px(0.5), sel.bottom() - px(0.5)));

        let fill_handle = fill_handle_pos.map(|center| {
            let grid = self.grid.clone();
            div()
                .id("sheet-fill-handle")
                .debug_selector(move || {
                    if can_fill {
                        "sheet-fill-handle".into()
                    } else {
                        "sheet-inline-selection-corner".into()
                    }
                })
                .absolute()
                .left(gutter + center.x - px(4.))
                .top(heading + center.y - px(4.))
                .w(px(8.))
                .h(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .bg(sheet_bg)
                .when(can_fill, |handle| {
                    handle.cursor(CursorStyle::Crosshair).on_mouse_down(
                        MouseButton::Left,
                        move |_, _, cx| {
                            grid.scroll.fill_dragging.set(true);
                            grid.scroll.fill_target.set(None);
                            cx.stop_propagation();
                        },
                    )
                })
                .child(div().w(px(5.)).h(px(5.)).bg(accent))
        });

        let corner_editor = self.editor.clone();
        let corner_triangle_color = if self.dark {
            rgb(0x5c5c5c)
        } else {
            rgb(0xb8b8b8)
        };
        let corner = div()
            .id("sheet-select-all")
            .role(Role::Button)
            .aria_label("Select all cells")
            .aria_disabled(self.busy)
            .absolute()
            .left_0()
            .top_0()
            .w(gutter)
            .h(heading)
            .bg(header_bg)
            .border_b_1()
            .border_r_1()
            .border_color(header_border)
            .when(!self.busy, |corner| {
                activate_grid_header(corner.cursor_pointer(), accent, move |w, cx| {
                    let _ = corner_editor.update(cx, |view, cx| view.select_used_sheet(w, cx));
                })
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, _| {
                        let mut path = PathBuilder::fill();
                        let pad = px(3.);
                        let size = px(15.);
                        let right = b.right() - pad;
                        let bottom = b.bottom() - pad;
                        path.move_to(point(right, bottom));
                        path.line_to(point(right, bottom - size));
                        path.line_to(point(right - size, bottom));
                        path.close();
                        if let Ok(built) = path.build() {
                            window.paint_path(built, corner_triangle_color);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );

        let bg_fills = overlay.fills.clone();
        let bg_merges = overlay.merges.clone();
        let bg_col_lines = overlay.col_lines.clone();
        let bg_row_lines = overlay.row_lines.clone();
        let bg_gridlines = overlay.gridlines;
        let bg_grid_color = overlay.grid_color;
        let sel_overlay_rect = overlay.selection_rect;
        let sel_overlay_range = overlay.selection_is_range;
        let sel_overlay_preview = overlay.fill_preview_rect;
        let sel_overlay_accent = overlay.accent;
        let border_draw_layer = self.border_draw_mode.map(|mode| {
            let preview = scroll
                .border_hover
                .get()
                .filter(|hit| hit.sheet == self.sheet)
                .and_then(|_| scroll.border_hit(self.sheet, layout, window.mouse_position()))
                .and_then(|hit| {
                    let start = scroll.border_start.get().unwrap_or(hit);
                    let (range, side) = start.stroke(hit, mode);
                    let rect = rect_of(range.first.0, range.first.1, range.last.0, range.last.1);
                    clamp_to_viewport(rect).map(|rect| (rect, side))
                });
            let color = if mode == BorderDrawMode::Erase {
                Colors::new(false).danger
            } else {
                accent
            };
            self.border_draw_layer(gutter, heading, span, preview, color)
        });
        // Selection border paints in the outer seam-straddling layer so top/left edges at row 1 / col A
        // straddle the header border cleanly without being clipped by the cell viewport.
        overlay.selection_rect = None;
        overlay.fill_preview_rect = None;

        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(header_bg)
            .text_xs()
            .text_color(rgb(0x4a4a4a))
            .child(corner)
            .child(col_header)
            .child(row_header)
            .child(
                div()
                    .absolute()
                    .left(gutter)
                    .top(heading)
                    .w(span.width)
                    .h(span.height)
                    .overflow_hidden()
                    .bg(sheet_bg)
                    .text_color(sheet_fg)
                    // Layer 1: Gridlines, gaps for merges and text overflow, and cell fills
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, window, _| {
                                if bg_gridlines {
                                    for &x in &bg_col_lines {
                                        let gx = b.origin.x + x - px(1.);
                                        window.paint_quad(gpui::fill(
                                            Bounds::new(
                                                point(gx, b.origin.y),
                                                size(px(1.), b.size.height),
                                            ),
                                            bg_grid_color,
                                        ));
                                    }
                                    paint_gridline_gaps(
                                        b.origin,
                                        &bg_col_lines,
                                        &spill_bounds,
                                        sheet_bg,
                                        window,
                                    );
                                    for &y in &bg_row_lines {
                                        let gy = b.origin.y + y - px(1.);
                                        window.paint_quad(gpui::fill(
                                            Bounds::new(
                                                point(b.origin.x, gy),
                                                size(b.size.width, px(1.)),
                                            ),
                                            bg_grid_color,
                                        ));
                                    }
                                }
                                // Paint sheet background over merged interiors to erase internal gridlines.
                                for &m in &bg_merges {
                                    let rect = Bounds::new(
                                        b.origin + m.origin,
                                        size(
                                            (m.size.width - px(1.)).max(px(0.)),
                                            (m.size.height - px(1.)).max(px(0.)),
                                        ),
                                    );
                                    window.paint_quad(gpui::fill(rect, sheet_bg));
                                }
                                for &(rect, fill) in &bg_fills {
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(b.origin + rect.origin, rect.size),
                                        fill,
                                    ));
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    // Layer 2: Interactive cell hit boxes
                    .children(hit_cells)
                    // Layer 3: Styled text & spillover layer
                    .children(text_elements)
                    // Layer 4: Crisp workbook borders (including double accounting borders)
                    // and red comment triangles
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, window, _| paint_overlay(b, &overlay, window),
                        )
                        .absolute()
                        .inset_0(),
                    )
                    // Layer 5: Inline editor
                    .children(inline_editor),
            )
            // Selection outline straddles the 1 px gridline / header seams cleanly without clipping.
            .child(
                div()
                    .absolute()
                    .left(gutter - px(2.))
                    .top(heading - px(2.))
                    .w(span.width + px(3.))
                    .h(span.height + px(3.))
                    .overflow_hidden()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, window, _| {
                                let cell_origin = b.origin + point(px(2.), px(2.));
                                paint_selection_overlay(
                                    cell_origin,
                                    sel_overlay_rect,
                                    sel_overlay_range,
                                    !inline_spills_right,
                                    sel_overlay_preview,
                                    sel_overlay_accent,
                                    window,
                                );
                                paint_selection_overlay(
                                    cell_origin,
                                    reference_rect,
                                    true,
                                    true,
                                    None,
                                    rgb(0x2476cf),
                                    window,
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .children(fill_handle)
            .children(border_draw_layer)
            .child({
                let thumb = rgb(0x9b9b9b).opacity(0.85);
                let thumb_hover = rgb(0x7c7c7c).opacity(0.92);
                let thumb_active = rgb(0x666666).opacity(0.95);
                let clear = gpui::transparent_black();
                let bar_track = px(9.5);
                div()
                    .absolute()
                    .left(gutter)
                    .top(heading)
                    .w(span.width)
                    .h(span.height)
                    .child(
                        Scrollbar::new(scroll)
                            .id("sheet-scrollbars")
                            .styles(move |styles| {
                                styles
                                    .track(|style| {
                                        style.width(bar_track).bg(clear).border_color(clear)
                                    })
                                    .track_hover(|style| {
                                        style.width(bar_track).bg(clear).border_color(clear)
                                    })
                                    .track_active(|style| {
                                        style.width(bar_track).bg(clear).border_color(clear)
                                    })
                                    .thumb(|style| {
                                        style
                                            .width(px(6.5))
                                            .inset(px(1.5))
                                            .radius(px(3.5))
                                            .bg(thumb)
                                    })
                                    .thumb_hover(|style| {
                                        style
                                            .width(px(7.))
                                            .inset(px(1.5))
                                            .radius(px(3.5))
                                            .bg(thumb_hover)
                                    })
                                    .thumb_active(|style| {
                                        style
                                            .width(px(7.))
                                            .inset(px(1.5))
                                            .radius(px(3.5))
                                            .bg(thumb_active)
                                    })
                            })
                            .mode(ScrollbarMode::Always),
                    )
            })
    }

    fn border_draw_layer(
        &self,
        gutter: Pixels,
        heading: Pixels,
        span: Size<Pixels>,
        preview: Option<(Bounds<Pixels>, Option<BorderSide>)>,
        color: Rgba,
    ) -> impl IntoElement {
        let sheet = self.sheet;
        let start_editor = self.editor.clone();
        let hover_editor = self.editor.clone();
        let finish_editor = self.editor.clone();
        let cancel_editor = self.editor.clone();
        let exit_editor = self.editor.clone();
        div()
            .id("sheet-border-draw")
            .absolute()
            .left(gutter)
            .top(heading)
            .w(span.width)
            .h(span.height)
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                let _ = start_editor.update(cx, |view, cx| {
                    if let Some(hit) = view.border_draw_hit(sheet, event.position)
                        && view.allow_navigation(cx)
                    {
                        view.sheets.grid.scroll.border_start.set(Some(hit));
                        view.sheets.grid.scroll.border_hover.set(Some(hit));
                        view.sheets.grid.focus(w, cx);
                        w.prevent_default();
                        cx.notify();
                    }
                });
                cx.stop_propagation();
            })
            .on_mouse_move(move |event, _, cx| {
                let _ = hover_editor.update(cx, |view, cx| {
                    let hit = view.border_draw_hit(sheet, event.position);
                    if view.sheets.grid.scroll.border_hover.replace(hit) != hit {
                        cx.notify();
                    }
                });
            })
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |hovered, _, cx| {
                if !*hovered {
                    let _ = exit_editor.update(cx, |view, cx| {
                        if view.sheets.grid.scroll.border_hover.take().is_some() {
                            cx.notify();
                        }
                    });
                }
            })
            .on_mouse_up(MouseButton::Left, move |event, w, cx| {
                let _ = finish_editor.update(cx, |view, cx| {
                    let hit = view.border_draw_hit(sheet, event.position);
                    view.finish_border_draw(hit, w, cx);
                });
                cx.stop_propagation();
            })
            .on_mouse_up_out(MouseButton::Left, move |_, w, cx| {
                let _ = cancel_editor.update(cx, |view, cx| view.finish_border_draw(None, w, cx));
            })
            .when_some(preview, |layer, (rect, side)| {
                layer.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            paint_border_preview(
                                Bounds::new(bounds.origin + rect.origin, rect.size),
                                side,
                                color,
                                window,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
    }

    fn inline_editor(
        &self,
        (row, column): Position,
        cell: Bounds<Pixels>,
        viewport: Size<Pixels>,
        window: &Window,
        cx: &mut App,
    ) -> Option<(Bounds<Pixels>, Div)> {
        let (input, kind) = self.inline_input.as_ref()?;
        let available_width = viewport.width - cell.left();
        let cell_width = cell.size.width.min(available_width);
        let available_height = viewport.height - cell.top();
        if cell_width <= px(0.) || available_height <= px(0.) {
            return None;
        }

        let style = self
            .book
            .resolved_cell_style(self.sheet, row, column)
            .cloned()
            .unwrap_or_default();
        let fill = rgb(style.fill.unwrap_or(0xffffff));
        let ink = resolve_text_color(style.font.color, style.fill);
        let scale = self.zoom / 100.;
        let font_size = cell_font_size(&style, scale);
        let line_height = (font_size * 1.15).ceil();
        let mut font = window.text_style().font();
        if let Some(family) = style.font.family.as_deref() {
            font.family = map_excel_font(family);
        }
        if style.font.bold {
            font.weight = FontWeight::BOLD;
        }
        if style.font.italic {
            font.style = gpui::FontStyle::Italic;
        }

        let draft = input.read(cx).value();
        let align = if draft.starts_with('=') {
            HorizontalAlign::Left
        } else {
            cell_horizontal_alignment(&style, *kind)
        };
        let pad = px(3.5 * scale).max(px(2.)).min(cell_width / 4.);
        let indent = px(f32::from(style.alignment.indent) * 8. * scale).min(cell_width / 4.);
        let (left, right) = match align {
            HorizontalAlign::Right => (pad, pad + indent),
            HorizontalAlign::Center | HorizontalAlign::CenterContinuous => (pad, pad),
            _ => (pad + indent, pad),
        };
        // The textarea reserves space at the end of each line for the caret.
        let horizontal_insets = left + right + px(10.);
        let wrap_width = (cell_width - horizontal_insets).max(px(1.));
        let wraps = style.alignment.wrap_text;
        let max_lines = (f32::from(available_height) / f32::from(line_height)).ceil() as usize;
        let run = TextRun {
            len: draft.len(),
            font: font.clone(),
            color: ink.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines = window
            .text_system()
            .shape_text(
                draft,
                font_size,
                &[run],
                wraps.then_some(wrap_width),
                Some(max_lines),
            )
            .unwrap_or_default();
        let rows = lines
            .iter()
            .map(|line| line.row_count())
            .sum::<usize>()
            .max(1);
        let text_height = line_height * rows;
        let height = cell
            .size
            .height
            .max(text_height + px(2.))
            .min(available_height);
        let free_height = (height - text_height).max(px(0.));
        let top = match style.alignment.vertical {
            VerticalAlign::Top => px(1.).min(free_height),
            VerticalAlign::Center | VerticalAlign::Justify | VerticalAlign::Distributed => {
                free_height / 2.
            }
            VerticalAlign::Bottom => (free_height - px(1.)).max(px(0.)),
        };
        let used_width = lines
            .iter()
            .map(|line| line.width())
            .max()
            .unwrap_or_default();
        let width = if wraps || used_width == px(0.) {
            cell_width
        } else {
            cell_width
                .max((used_width + horizontal_insets).ceil())
                .min(available_width)
        };
        let free_width = (width - horizontal_insets - used_width).max(px(0.));
        let horizontal_offset = match align {
            HorizontalAlign::Right => free_width,
            HorizontalAlign::Center | HorizontalAlign::CenterContinuous => free_width / 2.,
            _ => px(0.),
        };
        let bounds = Bounds::new(cell.origin, size(width, height));
        // Keep the formula bar's editing state, with a palette and padding from the sheet.
        input.update(cx, |input, cx| {
            input.set_disabled(self.busy, cx);
            input.set_accessibility(
                InputAccessibility::new(Some(Role::MultilineTextInput))
                    .with_label(Some("Edit active cell".into())),
            );
            input.set_editor_paddings(Edges {
                top,
                left: left + horizontal_offset,
                right,
                bottom: px(0.),
            });
            input.set_editor_style(InputEditorStyle {
                foreground: ink.into(),
                background: fill.into(),
                caret: ink.into(),
                selection: excel_accent().opacity(0.24).into(),
                ..InputEditorStyle::default()
            });
        });
        let background = div().absolute().inset_0().bg(fill).when(
            self.gridlines && width > cell_width && height == cell.size.height,
            |background| background.bottom(px(1.)),
        );
        let editor = div()
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(width)
            .h(height)
            .overflow_hidden()
            .occlude()
            .font(font)
            .text_size(font_size)
            .line_height(line_height)
            .text_color(ink)
            .when(style.font.underline, |editor| editor.underline())
            .when(style.font.strike, |editor| editor.line_through())
            .debug_selector(|| "sheet-inline-edit".into())
            .child(background)
            .child(input.clone());
        Some((bounds, editor))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_column_headers(
        &self,
        visible_cols: &[VisibleSlot],
        gutter: Pixels,
        heading: Pixels,
        width: Pixels,
        bg: Rgba,
        border_color: Rgba,
        active_bg: Rgba,
        accent: Rgba,
        active_range: Option<CellRange>,
        show_accent_bar: bool,
        col_axis: &AxisMetrics,
    ) -> Div {
        let (fg, muted) = if self.dark {
            (rgb(0xb8b8b8), rgb(0xa3a3a3))
        } else {
            (rgb(0x4a4a4a), rgb(0x555555))
        };
        div()
            .debug_selector(|| "sheet-column-headers".into())
            .absolute()
            .left(gutter)
            .top_0()
            .w(width)
            .h(heading)
            .overflow_hidden()
            .bg(bg)
            .children(visible_cols.iter().map(|slot| {
                let col_idx = slot.index;
                let selected =
                    active_range.is_some_and(|r| (r.first.1..=r.last.1).contains(&col_idx));
                let selected_column = selected
                    && active_range.is_some_and(|r| r.first.0 == 0 && r.last.0 + 1 == GRID_ROWS);
                let draw_bar = selected && show_accent_bar;
                let click_editor = self.editor.clone();
                let dbl_editor = self.editor.clone();
                let resize_editor = self.editor.clone();
                let sheet = self.sheet;
                let start_size = col_axis.size_of(col_idx);
                let label = column_label(col_idx);
                div()
                    .id(("sheet-col-header", col_idx as usize))
                    .role(Role::ColumnHeader)
                    .aria_label(format!("Column {label}"))
                    .aria_selected(selected_column)
                    .aria_column_index(col_idx as usize)
                    .aria_disabled(self.busy)
                    .absolute()
                    .left(slot.pos)
                    .top_0()
                    .w(slot.size)
                    .h(heading)
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_r_1()
                    .when(!draw_bar, |el| el.border_b_1())
                    .border_color(border_color)
                    .text_size(px(11.))
                    .text_color(if selected { accent } else { muted })
                    .when(selected, |el| {
                        el.bg(active_bg).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!self.busy, |el| {
                        activate_grid_header(el, accent, move |w, cx| {
                            let _ = click_editor.update(cx, |view, cx| {
                                view.select_entire_column(col_idx, w, cx);
                            });
                        })
                    })
                    .child(
                        div()
                            .text_color(if selected { accent } else { fg })
                            .child(label),
                    )
                    .when(draw_bar, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(2.))
                                .bg(accent),
                        )
                    })
                    .child(
                        div()
                            .id(("sheet-col-resize", col_idx as usize))
                            .absolute()
                            .right(px(-3.))
                            .top_0()
                            .w(px(6.))
                            .h(heading)
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                                let drag = ResizeDrag::new(
                                    sheet,
                                    ResizeAxis::Column,
                                    col_idx,
                                    event.position.x,
                                    start_size,
                                );
                                let _ = resize_editor.update(cx, |view, cx| {
                                    view.start_grid_resize(drag, w, cx);
                                });
                                cx.stop_propagation();
                            })
                            .on_click(move |event: &ClickEvent, w, cx| {
                                if event.click_count() >= 2 {
                                    let _ = dbl_editor.update(cx, |view, cx| {
                                        view.finish_grid_drag(w, cx);
                                        view.auto_fit_column(sheet, col_idx, cx);
                                    });
                                    cx.stop_propagation();
                                }
                            }),
                    )
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row_headers(
        &self,
        visible_rows: &[VisibleSlot],
        gutter: Pixels,
        heading: Pixels,
        height: Pixels,
        bg: Rgba,
        border_color: Rgba,
        active_bg: Rgba,
        accent: Rgba,
        active_range: Option<CellRange>,
        show_accent_bar: bool,
        row_axis: &AxisMetrics,
    ) -> Div {
        let (fg, muted) = if self.dark {
            (rgb(0xb8b8b8), rgb(0xa3a3a3))
        } else {
            (rgb(0x4a4a4a), rgb(0x555555))
        };
        div()
            .debug_selector(|| "sheet-row-headers".into())
            .absolute()
            .left_0()
            .top(heading)
            .w(gutter)
            .h(height)
            .overflow_hidden()
            .bg(bg)
            .children(visible_rows.iter().map(|slot| {
                let row_idx = slot.index;
                let selected =
                    active_range.is_some_and(|r| (r.first.0..=r.last.0).contains(&row_idx));
                let selected_row = selected
                    && active_range.is_some_and(|r| r.first.1 == 0 && r.last.1 + 1 == GRID_COLUMNS);
                let draw_bar = selected && show_accent_bar;
                let click_editor = self.editor.clone();
                div()
                    .id(("sheet-row-header", row_idx as usize))
                    .role(Role::RowHeader)
                    .aria_label(format!("Row {}", row_idx + 1))
                    .aria_selected(selected_row)
                    .aria_row_index(row_idx as usize)
                    .aria_disabled(self.busy)
                    .absolute()
                    .left_0()
                    .top(slot.pos)
                    .w(gutter)
                    .h(slot.size)
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_b_1()
                    .when(!draw_bar, |el| el.border_r_1())
                    .border_color(border_color)
                    .text_size(px(11.))
                    .text_color(if selected { accent } else { muted })
                    .when(selected, |el| {
                        el.bg(active_bg).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!self.busy, |el| {
                        activate_grid_header(el, accent, move |w, cx| {
                            let _ = click_editor.update(cx, |view, cx| {
                                view.select_entire_row(row_idx, w, cx);
                            });
                        })
                    })
                    .child(
                        div()
                            .text_color(if selected { accent } else { fg })
                            .child((row_idx + 1).to_string()),
                    )
                    .when(draw_bar, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .w(px(2.))
                                .bg(accent),
                        )
                    })
            }))
            // A resize handle straddles a border and needs to sit above both headers.
            .children(visible_rows.iter().map(|slot| {
                let row_idx = slot.index;
                let resize_editor = self.editor.clone();
                let fit_editor = self.editor.clone();
                let sheet = self.sheet;
                let start_size = row_axis.size_of(row_idx);
                div()
                    .id(("sheet-row-resize", row_idx as usize))
                    .absolute()
                    .left_0()
                    .top(slot.pos + slot.size - px(3.))
                    .w(gutter)
                    .h(px(5.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                        let drag = ResizeDrag::new(
                            sheet,
                            ResizeAxis::Row,
                            row_idx,
                            event.position.y,
                            start_size,
                        );
                        let _ = resize_editor.update(cx, |view, cx| {
                            view.start_grid_resize(drag, w, cx);
                        });
                        cx.stop_propagation();
                    })
                    .on_click(move |event, w, cx| {
                        if event.click_count() >= 2 {
                            let _ = fit_editor.update(cx, |view, cx| {
                                view.finish_grid_drag(w, cx);
                                view.auto_fit_row(sheet, row_idx, w, cx);
                            });
                            cx.stop_propagation();
                        }
                    })
            }))
    }

    fn hit_cell(
        &self,
        row: u32,
        column: u32,
        bounds: Bounds<Pixels>,
        merge: Option<CellMerge>,
    ) -> AnyElement {
        let target = Target::Cell(self.sheet, row, column);
        let active = self.selection == Some(target);
        let range = self.range.filter(|range| range.contains((row, column)));
        let address = format!("{}{}", column_label(column), row + 1);
        let cell = self
            .book
            .formatted_cell(self.sheet, row, column)
            .ok()
            .flatten();
        let label = match cell {
            Some(c) if !c.text.is_empty() => format!("{address}, {}", short_text(&c.text, 120)),
            _ => address.clone(),
        };
        let editor = self.editor.clone();
        let drag_editor = self.editor.clone();
        let click_editor = self.editor.clone();
        let end_pos = merge.map_or((row, column), |m| (m.last_row, m.last_col));
        let input_active = self.inline_input.is_some() && active;
        let has_comment = self.book.cell_comment(self.sheet, row, column).is_some();
        let marker_label = (!self.busy && !input_active && has_comment)
            .then(|| format!("Show comment on {address}"));
        let cell = div()
            .id((
                "sheet-cell",
                (row as usize) * GRID_COLUMNS as usize + column as usize,
            ))
            .debug_selector(move || format!("sheet-cell-{address}"))
            .role(Role::GridCell)
            .aria_label(label)
            .aria_selected(active || range.is_some())
            .when(active && self.focused, |cell| cell.aria_active_descendant())
            .when(has_comment, |cell| cell.aria_description("Has a comment"))
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .when(!self.busy && !input_active, |cell| {
                cell.on_mouse_down(MouseButton::Left, move |event, w, cx| {
                    let _ = editor.update(cx, |view, cx| {
                        if view.begin_formula_reference(target, event.modifiers.shift, w, cx) {
                            return;
                        }
                        let started = view.select_grid_cell(target, event.modifiers.shift, w, cx);
                        view.sheets.grid.scroll.selecting.set(started);
                    });
                })
                .on_mouse_move(move |event, _, cx| {
                    if event.dragging() {
                        let _ = drag_editor.update(cx, |view, cx| {
                            if view.update_formula_reference(end_pos, cx) {
                                return;
                            }
                            if view.sheets.grid.scroll.fill_dragging.get() {
                                if view.sheets.grid.scroll.fill_target.get() != Some(end_pos) {
                                    view.sheets.grid.scroll.fill_target.set(Some(end_pos));
                                    cx.notify();
                                }
                            } else if view.sheets.grid.scroll.selecting.get()
                                && view.sheets.grid.selection_end() != Some(end_pos)
                            {
                                view.sheets.grid.set_selection_end(Some(end_pos));
                                cx.notify();
                            }
                        });
                    }
                })
                .on_click(move |event: &ClickEvent, w, cx| {
                    let edit = event.click_count() >= 2;
                    if edit || matches!(event, ClickEvent::Touch(_) | ClickEvent::Keyboard(_)) {
                        let _ = click_editor.update(cx, |view, cx| {
                            if view.begin_formula_reference(target, false, w, cx) {
                                view.insert_formula_reference(w, cx);
                                return;
                            }
                            if view.select_grid_cell(target, false, w, cx) && edit {
                                view.focus_cell_editor(w, cx);
                            }
                        });
                    }
                })
            });
        let Some(marker_label) = marker_label else {
            return cell.into_any_element();
        };

        let marker_editor = self.editor.clone();
        let menu_editor = self.editor.clone();
        cell.child(
            div()
                .id("sheet-comment-marker")
                .debug_selector(|| "sheet-comment-marker".into())
                .role(Role::Button)
                .aria_label(marker_label)
                .absolute()
                .top_0()
                .right_0()
                .w(px(12.).min(bounds.size.width))
                .h(px(12.).min(bounds.size.height))
                .cursor_pointer()
                .tooltip(|_, cx| ui::tooltip("Show comment", cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    let _ =
                        marker_editor.update(cx, |view, cx| view.show_cell_comment(target, w, cx));
                }),
        )
        .context_menu(move |menu, _, _| {
            let editor = menu_editor.clone();
            menu.accessibility_label("Cell actions").item(
                PopupMenuItem::new("Show Comment").on_click(move |_, w, cx| {
                    let _ = editor.update(cx, |view, cx| view.show_cell_comment(target, w, cx));
                }),
            )
        })
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn build_cell_text(
        &self,
        row: u32,
        column: u32,
        merge: Option<CellMerge>,
        col_axis: &AxisMetrics,
        row_axis: &AxisMetrics,
        scroll_x: f64,
        scroll_y: f64,
        scale: f64,
        viewport_width: Pixels,
        layout: Option<&SheetLayout>,
        window: &Window,
    ) -> Option<CellText> {
        if self.inline_input.is_some() && self.selection == Some(Target::Cell(self.sheet, row, column))
        {
            return None;
        }
        let formatted = self.book.formatted_cell(self.sheet, row, column).ok()??;
        if formatted.text.is_empty() {
            return None;
        }
        let style = self
            .book
            .resolved_cell_style(self.sheet, row, column)
            .cloned()
            .unwrap_or_default();

        let (start_row, end_row, start_col, mut end_col) = match merge {
            Some(m) => (m.first_row, m.last_row, m.first_col, m.last_col),
            None => (row, row, column, column),
        };

        // Resolve horizontal alignment (General aligns numbers right, booleans center, text left).
        let align = cell_horizontal_alignment(&style, formatted.kind);

        // Support Excel's Center Across Selection (`centerContinuous`).
        let mut center_continuous_span = false;
        if merge.is_none() && align == HorizontalAlign::CenterContinuous {
            let mut next = column + 1;
            while next < GRID_COLUMNS && next - column < 32 {
                let empty = self
                    .book
                    .grid_cell(self.sheet, row, next)
                    .ok()
                    .flatten()
                    .is_none();
                let continues = self
                    .book
                    .cell_style(self.sheet, row, next)
                    .is_some_and(|s| s.alignment.horizontal == HorizontalAlign::CenterContinuous);
                if empty && continues {
                    end_col = next;
                    center_continuous_span = true;
                    next += 1;
                } else {
                    break;
                }
            }
        }

        // Compute spillover range for non-wrapped text into empty adjacent cells.
        let cell_left = (col_axis.offset_of(start_col) - scroll_x) * scale;
        let cell_right = (col_axis.offset_of(end_col + 1) - scroll_x) * scale;
        let mut box_left = cell_left;
        let mut box_right = cell_right;
        let box_top = (row_axis.offset_of(start_row) - scroll_y) * scale;
        let box_bottom = (row_axis.offset_of(end_row + 1) - scroll_y) * scale;

        let can_spill = merge.is_none()
            && !center_continuous_span
            && !style.alignment.wrap_text
            && style.alignment.orientation == TextOrientation::default()
            && formatted.kind != CellKind::Number;

        if can_spill {
            let is_empty_neighbor = |c: u32| -> bool {
                if layout.and_then(|l| l.merge_at(row, c)).is_some() {
                    return false;
                }
                self.book
                    .grid_cell(self.sheet, row, c)
                    .ok()
                    .flatten()
                    .is_none_or(|cell| cell.text.is_empty())
            };
            let max_spill_cols = 24u32;
            match align {
                HorizontalAlign::Left | HorizontalAlign::General => {
                    let mut c = end_col + 1;
                    let limit = (end_col + max_spill_cols).min(GRID_COLUMNS);
                    while c < limit
                        && (col_axis.offset_of(c) - scroll_x) * scale
                            < f64::from(f32::from(viewport_width)) + 200.0
                        && is_empty_neighbor(c)
                    {
                        box_right = (col_axis.offset_of(c + 1) - scroll_x) * scale;
                        c += 1;
                    }
                }
                HorizontalAlign::Right => {
                    let mut c = start_col;
                    let limit = start_col.saturating_sub(max_spill_cols);
                    while c > limit && is_empty_neighbor(c - 1) {
                        c -= 1;
                        box_left = (col_axis.offset_of(c) - scroll_x) * scale;
                    }
                }
                HorizontalAlign::Center => {
                    let mut lc = start_col;
                    let mut rc = end_col + 1;
                    let mut left_space = 0.0;
                    let mut right_space = 0.0;
                    for _ in 0..12 {
                        if lc > 0 && is_empty_neighbor(lc - 1) {
                            lc -= 1;
                            left_space += col_axis.size_of(lc) * scale;
                        } else {
                            break;
                        }
                    }
                    for _ in 0..12 {
                        if rc < GRID_COLUMNS && is_empty_neighbor(rc) {
                            right_space += col_axis.size_of(rc) * scale;
                            rc += 1;
                        } else {
                            break;
                        }
                    }
                    let symmetric = left_space.min(right_space);
                    box_left -= symmetric;
                    box_right += symmetric;
                }
                _ => {}
            }
        }

        // Skip text completely outside the horizontal viewport.
        if box_right <= 0.0 || box_left >= f64::from(f32::from(viewport_width)) {
            return None;
        }

        let text_color =
            resolve_text_color(formatted.format_color.or(style.font.color), style.fill);
        let font_px = cell_font_size(&style, scale as f32);
        let indent_px = px(f32::from(style.alignment.indent) * 8.0 * (scale as f32));
        let pad_x = px((3.5 * scale as f32).max(2.0));
        let bounds = Bounds::new(
            point(px(box_left as f32), px(box_top as f32)),
            size(
                px((box_right - box_left).max(0.0) as f32),
                px((box_bottom - box_top).max(0.0) as f32),
            ),
        );

        let mut container = div()
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .overflow_hidden();

        if style.alignment.orientation != TextOrientation::default() {
            return Some(CellText {
                element: container
                    .child(oriented_text::oriented_text(
                        cell_display_text(&formatted.text),
                        style,
                        align,
                        font_px,
                        pad_x + indent_px,
                        text_color,
                    ))
                    .into_any_element(),
                spill_bounds: None,
            });
        }

        container = container
            .flex()
            .px(pad_x)
            .text_size(font_px)
            .line_height(relative(1.15))
            .text_color(text_color);

        if let Some(family) = style.font.family.as_deref() {
            container = container.font_family(map_excel_font(family));
        }
        if style.font.bold {
            container = container.font_weight(FontWeight::BOLD);
        }
        if style.font.italic {
            container = container.italic();
        }
        if style.font.underline {
            container = container.underline();
        }
        if style.font.strike {
            container = container.line_through();
        }

        container = match style.alignment.vertical {
            VerticalAlign::Top => container.items_start().pt(px(1.)),
            VerticalAlign::Center | VerticalAlign::Justify | VerticalAlign::Distributed => {
                container.items_center()
            }
            VerticalAlign::Bottom => container.items_end().pb(px(1.)),
        };

        if let Some(at) = formatted.blank_fill_at {
            let (before, after) = formatted.text.split_at(at);
            let before = short_text(before.trim_end(), 512);
            let after = short_text(after.trim_start(), 512);
            return Some(CellText {
                element: container
                    .justify_between()
                    .child(div().whitespace_nowrap().child(before))
                    .child(div().whitespace_nowrap().child(after))
                    .into_any_element(),
                spill_bounds: None,
            });
        }

        let (left_pad, right_pad) = match align {
            HorizontalAlign::Right => (pad_x, pad_x + indent_px),
            HorizontalAlign::Center | HorizontalAlign::CenterContinuous => (pad_x, pad_x),
            _ => (pad_x + indent_px, pad_x),
        };
        container = match align {
            HorizontalAlign::Right => container.justify_end(),
            HorizontalAlign::Center | HorizontalAlign::CenterContinuous => {
                container.justify_center()
            }
            _ => container.justify_start(),
        }
        .pl(left_pad)
        .pr(right_pad);

        let display_text: SharedString = cell_display_text(&formatted.text).into();
        // The spill box can extend past the end of the text into other empty cells.
        let spill_bounds = (self.gridlines
            && !style.alignment.wrap_text
            && (center_continuous_span || box_left < cell_left || box_right > cell_right))
            .then(|| {
                let run = cell_text_run(&style, display_text.len(), window);
                let lines = window
                    .text_system()
                    .shape_text(display_text.clone(), font_px, &[run], None, None)
                    .ok()?;
                let width = lines
                    .iter()
                    .map(|line| line.width())
                    .fold(px(0.), Pixels::max);
                let free_width = (bounds.size.width - left_pad - right_pad - width).max(px(0.));
                let offset = match align {
                    HorizontalAlign::Right => free_width,
                    HorizontalAlign::Center | HorizontalAlign::CenterContinuous => free_width / 2.,
                    _ => px(0.),
                };
                let left = bounds.left() + left_pad + offset;
                let right = (left + width).min(bounds.right());
                (left < right).then(|| {
                    Bounds::from_corners(point(left, bounds.top()), point(right, bounds.bottom()))
                })
            })
            .flatten();

        let text_el = if style.alignment.wrap_text {
            div()
                .w_full()
                .when(align == HorizontalAlign::Right, |el| el.text_right())
                .when(
                    matches!(
                        align,
                        HorizontalAlign::Center | HorizontalAlign::CenterContinuous
                    ),
                    |el| el.text_center(),
                )
                .child(display_text)
        } else {
            div().whitespace_nowrap().child(display_text)
        };

        Some(CellText {
            element: container.child(text_el).into_any_element(),
            spill_bounds,
        })
    }
}

fn cell_display_text(value: &str) -> String {
    let mut chars = value.chars();
    let mut text: String = chars
        .by_ref()
        .take(512)
        .map(|ch| if ch.is_control() && ch != '\n' { ' ' } else { ch })
        .collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

fn cell_text_height(cell: &FormattedCell, style: &CellStyle, width: Pixels, w: &Window) -> Pixels {
    let font_size = cell_font_size(style, 1.);
    let line_height = (font_size * 1.15).ceil();
    let text = cell_display_text(&cell.text);
    let TextOrientation::Degrees(degrees) = style.alignment.orientation else {
        return line_height * text.graphemes(true).count() + px(2.);
    };
    if degrees == 0 {
        if cell.blank_fill_at.is_some() {
            return line_height + px(1.);
        }
        if !style.alignment.wrap_text {
            return line_height * text.split('\n').count() + px(1.);
        }
    }

    let run = cell_text_run(style, text.len(), w);
    let indent = match cell_horizontal_alignment(style, cell.kind) {
        HorizontalAlign::Center | HorizontalAlign::CenterContinuous => px(0.),
        _ => px(f32::from(style.alignment.indent) * 8.),
    };
    let wrap_width = (degrees == 0).then_some((width - px(7.) - indent).max(px(1.)));
    let lines = w
        .text_system()
        .shape_text(text.into(), font_size, &[run], wrap_width, None)
        .unwrap_or_default();
    let rows = lines.iter().map(|line| line.row_count()).sum::<usize>().max(1);
    let text_height = line_height * rows;
    if degrees == 0 {
        return text_height + px(1.);
    }
    let (sin, cos) = f32::from(degrees).to_radians().sin_cos();
    let text_width = lines
        .iter()
        .map(|line| line.width())
        .fold(px(0.), Pixels::max);
    (text_width * sin.abs() + text_height * cos.abs()).ceil() + px(2.)
}

fn cell_text_run(style: &CellStyle, len: usize, window: &Window) -> TextRun {
    let mut run = window.text_style().to_run(len);
    if let Some(family) = style.font.family.as_deref() {
        run.font.family = map_excel_font(family);
    }
    if style.font.bold {
        run.font.weight = FontWeight::BOLD;
    }
    if style.font.italic {
        run.font.style = FontStyle::Italic;
    }
    run
}

fn paint_gridline_gaps(
    origin: Point<Pixels>,
    col_lines: &[Pixels],
    spill_bounds: &[Bounds<Pixels>],
    background: Rgba,
    window: &mut Window,
) {
    for &spill in spill_bounds {
        let first = col_lines.partition_point(|&x| x <= spill.left());
        let end = col_lines.partition_point(|&x| x < spill.right());
        if first < end {
            // Horizontal gridlines and cell formatting paint after this gap.
            let left = col_lines[first] - px(1.);
            let rect = Bounds::new(
                origin + point(left, spill.top()),
                size(col_lines[end - 1] - left, spill.size.height),
            );
            window.paint_quad(gpui::fill(rect, background));
        }
    }
}

fn cell_horizontal_alignment(style: &CellStyle, kind: CellKind) -> HorizontalAlign {
    match style.alignment.horizontal {
        HorizontalAlign::General => match kind {
            CellKind::Number => HorizontalAlign::Right,
            CellKind::Boolean => HorizontalAlign::Center,
            CellKind::Text => HorizontalAlign::Left,
        },
        other => other,
    }
}

fn cell_font_size(style: &CellStyle, scale: f32) -> Pixels {
    px((style.font.size_pt.unwrap_or(11.0) * 1.25 * scale).max(6.0))
}

fn map_excel_font(name: &str) -> SharedString {
    match name.trim() {
        "Times New Roman" | "Times" => "Times New Roman".into(),
        "Calibri" | "Aptos" | "Aptos Narrow" => "Helvetica Neue".into(),
        "Arial" | "Helvetica" => "Arial".into(),
        "Courier New" | "Consolas" => "Courier New".into(),
        other => other.to_owned().into(),
    }
}

fn resolve_text_color(explicit: Option<u32>, fill: Option<u32>) -> Rgba {
    match explicit {
        Some(color) => rgb(color),
        None => {
            if let Some(bg) = fill {
                let r = f32::from(((bg >> 16) & 0xFF) as u8);
                let g = f32::from(((bg >> 8) & 0xFF) as u8);
                let b = f32::from((bg & 0xFF) as u8);
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                if lum < 120.0 {
                    rgb(0xffffff)
                } else {
                    rgb(0x000000)
                }
            } else {
                rgb(0x000000)
            }
        }
    }
}

fn merged_cell_borders(
    merge: CellMerge,
    row: u32,
    col: u32,
    cell: CellBorders,
    anchor: CellBorders,
) -> CellBorders {
    // Excel places the anchor's borders on the perimeter. A boundary cell can
    // override its segment, but a border inside the merge never draws.
    CellBorders {
        top: cell.top.or(anchor.top).filter(|_| row == merge.first_row),
        bottom: cell
            .bottom
            .or(anchor.bottom)
            .filter(|_| row == merge.last_row),
        left: cell.left.or(anchor.left).filter(|_| col == merge.first_col),
        right: cell
            .right
            .or(anchor.right)
            .filter(|_| col == merge.last_col),
    }
}

fn paint_overlay(origin_bounds: Bounds<Pixels>, overlay: &PaintOverlay, window: &mut Window) {
    let ox = origin_bounds.origin.x;
    let oy = origin_bounds.origin.y;

    // 1. Workbook borders (drawn crisp over gridlines and fills).
    for &(rect, borders) in &overlay.borders {
        let rect = Bounds::new(origin_bounds.origin + rect.origin, rect.size);
        for (side, edge) in [
            (BorderSide::Top, borders.top),
            (BorderSide::Bottom, borders.bottom),
            (BorderSide::Left, borders.left),
            (BorderSide::Right, borders.right),
        ] {
            if let Some(edge) = edge {
                paint_cell_border(rect, side, edge, overlay.default_border_color, window);
            }
        }
    }

    // 2. Red top-right comment indicator triangles (matching Excel).
    let comment_red = rgb(0xd92626);
    for &rect in &overlay.comments {
        let right = ox + rect.right() - px(1.);
        let top = oy + rect.top();
        let tri = px(6.);
        let mut path = PathBuilder::fill();
        path.move_to(point(right - tri, top));
        path.line_to(point(right, top));
        path.line_to(point(right, top + tri));
        path.close();
        if let Ok(built) = path.build() {
            window.paint_path(built, comment_red);
        }
    }
}

/// Paint the Excel selection border centered on the 1 px gridline / header seams
/// (`[x1 - 1.5 .. x2 + 0.5, y1 - 1.5 .. y2 + 0.5]`) so surrounding gridlines
/// align dead center with all four sides of the focus box.
fn paint_selection_overlay(
    cell_origin: Point<Pixels>,
    selection_rect: Option<Bounds<Pixels>>,
    selection_is_range: bool,
    paint_right_edge: bool,
    fill_preview_rect: Option<Bounds<Pixels>>,
    accent: Rgba,
    window: &mut Window,
) {
    let ox = cell_origin.x;
    let oy = cell_origin.y;
    if let Some(sel) = selection_rect {
        let tint_rect = Bounds::new(point(ox + sel.origin.x, oy + sel.origin.y), sel.size);
        if selection_is_range {
            window.paint_quad(gpui::fill(tint_rect, accent.opacity(0.10)));
        }
        let stroke = px(2.);
        // Gridlines occupy [edge - 1 .. edge] (2 Retina px wide); center a 2 px (4 Retina px)
        // border symmetrically at [edge - 1.5 .. edge + 0.5] on all four sides.
        let left = ox + sel.left() - px(1.5);
        let top = oy + sel.top() - px(1.5);
        let right = ox + sel.right() + px(0.5);
        let bottom = oy + sel.bottom() + px(0.5);
        let width = (right - left).max(px(0.));
        let height = (bottom - top).max(px(0.));
        // Top
        window.paint_quad(gpui::fill(
            Bounds::new(point(left, top), size(width, stroke)),
            accent,
        ));
        // Bottom
        window.paint_quad(gpui::fill(
            Bounds::new(point(left, bottom - stroke), size(width, stroke)),
            accent,
        ));
        // Left
        window.paint_quad(gpui::fill(
            Bounds::new(point(left, top), size(stroke, height)),
            accent,
        ));
        // Leave the right edge open where the draft continues into neighboring cells.
        if paint_right_edge {
            window.paint_quad(gpui::fill(
                Bounds::new(point(right - stroke, top), size(stroke, height)),
                accent,
            ));
        }
    }

    if let Some(preview) = fill_preview_rect {
        let rect = Bounds::new(
            point(
                ox + preview.origin.x - px(1.),
                oy + preview.origin.y - px(1.),
            ),
            size(preview.size.width + px(1.), preview.size.height + px(1.)),
        );
        paint_dashed_rect(rect, accent, window);
    }
}

pub(super) fn border_dash_pattern(style: BorderStyle) -> &'static [f32] {
    match style {
        BorderStyle::Hair => &[0.5, 1.0],
        BorderStyle::Dotted => &[1.0, 2.0],
        BorderStyle::Dashed => &[4.0, 2.0],
        BorderStyle::MediumDashed => &[6.0, 3.0],
        BorderStyle::DashDot => &[4.5, 2.0, 1.0, 2.0],
        BorderStyle::MediumDashDot => &[6.0, 2.5, 1.5, 2.5],
        BorderStyle::DashDotDot => &[4.5, 2.0, 1.0, 2.0, 1.0, 2.0],
        BorderStyle::MediumDashDotDot => &[6.0, 2.5, 1.5, 2.5, 1.5, 2.5],
        BorderStyle::SlantDashDot => &[5.0, 1.0, 1.0, 1.0],
        BorderStyle::Thin | BorderStyle::Medium | BorderStyle::Thick | BorderStyle::Double => &[],
    }
}

pub(super) fn border_thickness(style: BorderStyle) -> f32 {
    match style {
        BorderStyle::Hair => 0.5,
        BorderStyle::Medium
        | BorderStyle::MediumDashed
        | BorderStyle::MediumDashDot
        | BorderStyle::MediumDashDotDot
        | BorderStyle::SlantDashDot => 2.,
        BorderStyle::Thick => 3.,
        _ => 1.,
    }
}

fn paint_cell_border(
    rect: Bounds<Pixels>,
    side: BorderSide,
    edge: BorderEdge,
    default_color: Rgba,
    window: &mut Window,
) {
    let color = edge.color.map_or(default_color, rgb);
    let horizontal = matches!(side, BorderSide::Top | BorderSide::Bottom);
    let leading = matches!(side, BorderSide::Top | BorderSide::Left);
    let length = if horizontal {
        rect.size.width
    } else {
        rect.size.height
    };
    let boundary = match side {
        BorderSide::Top => rect.top(),
        BorderSide::Bottom => rect.bottom(),
        BorderSide::Left => rect.left(),
        BorderSide::Right => rect.right(),
    };
    let mut segment = |offset: Pixels, length: Pixels, inset: Pixels, thickness: Pixels| {
        let cross = if leading {
            boundary + inset
        } else {
            boundary - inset - thickness
        };
        let bounds = if horizontal {
            Bounds::new(point(rect.left() + offset, cross), size(length, thickness))
        } else {
            Bounds::new(point(cross, rect.top() + offset), size(thickness, length))
        };
        window.paint_quad(gpui::fill(bounds, color));
    };

    if edge.style == BorderStyle::Double {
        segment(px(0.), length, px(0.), px(1.));
        segment(px(0.), length, px(2.), px(1.));
        return;
    }

    let thickness = px(border_thickness(edge.style));
    let pattern = border_dash_pattern(edge.style);
    if pattern.is_empty() {
        segment(px(0.), length, px(0.), thickness);
    } else {
        let mut offset = px(0.);
        for pair in pattern.chunks_exact(2).cycle() {
            if offset >= length {
                break;
            }
            segment(offset, px(pair[0]).min(length - offset), px(0.), thickness);
            offset += px(pair[0] + pair[1]);
        }
    }
}

fn paint_border_preview(
    rect: Bounds<Pixels>,
    side: Option<BorderSide>,
    color: Rgba,
    window: &mut Window,
) {
    if let Some(side) = side {
        let edge = BorderEdge {
            style: BorderStyle::Medium,
            color: None,
        };
        paint_cell_border(rect, side, edge, color, window);
    } else {
        paint_dashed_rect(rect, color, window);
    }
}

fn paint_dashed_rect(rect: Bounds<Pixels>, color: Rgba, window: &mut Window) {
    let x1 = f32::from(rect.left());
    let x2 = f32::from(rect.right());
    let y1 = f32::from(rect.top());
    let y2 = f32::from(rect.bottom());
    let mut x = x1;
    while x < x2 {
        let seg = (x2 - x).min(4.0);
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(x), px(y1)), size(px(seg), px(1.5))),
            color,
        ));
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(x), px(y2 - 1.5)), size(px(seg), px(1.5))),
            color,
        ));
        x += 7.0;
    }
    let mut y = y1;
    while y < y2 {
        let seg = (y2 - y).min(4.0);
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(x1), px(y)), size(px(1.5), px(seg))),
            color,
        ));
        window.paint_quad(gpui::fill(
            Bounds::new(point(px(x2 - 1.5), px(y)), size(px(1.5), px(seg))),
            color,
        ));
        y += 7.0;
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, px, size};
    use skaf_sheets_engine::{BorderEdge, BorderStyle, CellBorders, CellMerge};

    use super::{AxisMetrics, BorderDrawMode, BorderSide, GridScroll, merged_cell_borders};

    #[test]
    fn border_draw_hit_respects_viewport_zoom_and_scroll() {
        let scroll = GridScroll::default();
        *scroll.col_axis.borrow_mut() = AxisMetrics::uniform(40., 20);
        *scroll.row_axis.borrow_mut() = AxisMetrics::uniform(20., 20);
        scroll.bounds.set(Bounds::new(
            point(px(50.), px(30.)),
            size(px(200.), px(160.)),
        ));
        scroll.scale.set(2.);
        scroll.x.set(40.);
        scroll.y.set(20.);

        assert!(scroll.border_hit(4, None, point(px(45.), px(50.))).is_none());
        let start = scroll
            .border_hit(4, None, point(px(128.), px(50.)))
            .unwrap();
        assert_eq!(start.sheet, 4);
        assert_eq!(start.range.first, (1, 1));
        assert_eq!(
            start.stroke(start, BorderDrawMode::Outline).1,
            Some(BorderSide::Right),
        );
        assert_eq!(
            start.stroke(start, BorderDrawMode::Erase).1,
            Some(BorderSide::Right),
        );
        assert_eq!(start.stroke(start, BorderDrawMode::Grid).1, None);

        let end = scroll
            .border_hit(4, None, point(px(156.), px(136.)))
            .unwrap();
        let (range, side) = end.stroke(start, BorderDrawMode::Outline);
        assert_eq!(range.first, (1, 1));
        assert_eq!(range.last, (3, 2));
        assert_eq!(side, None);
    }

    #[test]
    fn merged_cell_borders_only_paint_the_perimeter() {
        let range = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 1,
            last_col: 1,
        };
        let thin = Some(BorderEdge {
            style: BorderStyle::Thin,
            color: None,
        });
        let double = Some(BorderEdge {
            style: BorderStyle::Double,
            color: None,
        });
        let anchor = CellBorders {
            top: thin,
            bottom: thin,
            left: thin,
            right: thin,
        };
        assert_eq!(
            merged_cell_borders(range, 0, 0, anchor, anchor),
            CellBorders {
                top: thin,
                left: thin,
                ..CellBorders::default()
            }
        );
        assert_eq!(
            merged_cell_borders(range, 0, 1, CellBorders::default(), anchor),
            CellBorders {
                top: thin,
                right: thin,
                ..CellBorders::default()
            }
        );
        let last = CellBorders {
            top: double,
            bottom: double,
            ..CellBorders::default()
        };
        assert_eq!(
            merged_cell_borders(range, 1, 1, last, anchor),
            CellBorders {
                bottom: double,
                right: thin,
                ..CellBorders::default()
            }
        );
    }
}
