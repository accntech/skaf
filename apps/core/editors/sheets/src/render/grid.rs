//! Excel-parity worksheet viewport. Variable column widths and row heights stay
//! in sparse f64 prefix-sum axes so 1,048,576 × 16,384 coordinates scroll at
//! O(log K) cost while preserving exact workbook typography, number formats,
//! borders, fills, merges, text overflow, comments, and Excel interactions.
#[cfg(test)]
mod number_format_tests;
#[cfg(test)]
mod mouse_tests;
mod filter_shortcut;
mod frozen;
use frozen::PaneAxis;
mod drawings;
use drawings::{DrawingDrag, DrawingMove, RotationDrag};
mod cell_menu;
mod header_menu;
mod linked_picture;
mod move_motion;
mod oriented_text;
mod shift_motion;
mod shortcuts;
mod tables;
mod workbook_borders;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{prelude::*, *};
use gpui_base::input::{InputAccessibility, InputEditorStyle};
use gpui_component::{
    input::TextareaState,
    scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
};
use skaf_sheets_engine::{
    BorderStyle, CellBorders, CellMerge, CellStyle, DrawingObject, DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX,
    FormulaReferenceKind, FormattedCell, HorizontalAlign, HyperlinkDestination, SheetLayout,
    TextOrientation, VerticalAlign, WorkbookSession,
};
use ui::{Colors, col, surface::SurfaceExt as _};
use unicode_segmentation::UnicodeSegmentation as _;
use workbook_borders::{BorderStroke, WorkbookBorders};
use shift_motion::ShiftMotion;
pub(super) use move_motion::{SheetMove, SheetMoveAnimation};
pub(super) use shift_motion::SheetShiftAnimation;
use move_motion::{MoveFrame, MoveMotion, MoveText};
use tables::TableDrag;

use super::{
    OfficeView, SHEET_BACKGROUND, SHEET_FOREGROUND,
    comments::SheetCommentCard,
    ranges::{AutofillOptions, CellRange, FillDirection, FillPattern, InsertAxis, Position},
    references::{ReferenceOverlay, reference_color},
    sheet_selection_colors,
    short_text,
};
use crate::document::{CellKind, GRID_COLUMNS, GRID_ROWS, Target, column_label};

pub(super) const ROW_HEADER_WIDTH: f32 = 40.;
pub(super) const COLUMN_HEADER_HEIGHT: f32 = 20.;
const MIN_COL_WIDTH: f64 = 16.;
const MAX_COL_WIDTH: f64 = 1200.;
const MIN_ROW_HEIGHT: f64 = 12.;
const MAX_ROW_HEIGHT: f64 = 600.;
const RANGE_TINT_OPACITY: f32 = 0.10;
const DRAG_PREVIEW_OPACITY: f32 = 0.35;
const COPY_OUTLINE_DASH: f32 = 7.;
const COPY_OUTLINE_PERIOD: f32 = 9.;
const REFERENCE_HANDLE_SIZE: f32 = 8.;

fn reference_corner_bounds(
    center: Point<Pixels>,
    viewport: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    if center.x < viewport.left()
        || center.x > viewport.right()
        || center.y < viewport.top()
        || center.y > viewport.bottom()
    {
        return None;
    }
    let side = px(REFERENCE_HANDLE_SIZE);
    let half = side / 2.;
    // The left and top handles can straddle the headers. At the far edges of the
    // grid, keep the full square inside the window instead of clipping it.
    let origin = point(
        (center.x - half).min(viewport.right() - side),
        (center.y - half).min(viewport.bottom() - side),
    );
    Some(Bounds::new(origin, size(side, side)))
}
const HYPERLINK_HOLD: Duration = Duration::from_millis(500);

pub(super) fn selection_accent(colors: Colors) -> Rgba {
    let paper = rgb(SHEET_BACKGROUND);
    let accent = colors.button_primary;
    let black = rgb(0);
    // Darken pale accents just enough to distinguish the outline from the tinted paper.
    (0..=20)
        .map(|step| accent.blend(black.opacity(step as f32 * 0.05)))
        .find(|&ink| {
            let tinted_paper = paper.blend(ink.opacity(RANGE_TINT_OPACITY));
            ui::theme::contrast_ratio(ink, tinted_paper) >= 3.
        })
        .unwrap_or(black)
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
    ring: Rgba,
    activate: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let mouse_activate = activate.clone();
    header
        .focusable()
        .tab_stop(false)
        .focus_visible(move |style| style.border_color(ring))
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            mouse_activate(true, w, cx);
            w.prevent_default();
        })
        .on_click(move |event, w, cx| {
            // Mouse selection already happens on press so the grid keeps focus.
            if !matches!(event, ClickEvent::Mouse(_)) {
                activate(false, w, cx);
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
        if offset < 0.0 || self.count == 0 {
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

    fn visible(&self, offset: f64, scale: f64, span: Pixels, padding: Pixels) -> Vec<VisibleSlot> {
        let mut slots = Vec::new();
        let view_end = offset + f64::from(f32::from(span + padding)) / scale;
        let mut idx = self.index_at(offset - f64::from(f32::from(padding)) / scale);
        while idx < self.count {
            let start = self.offset_of(idx);
            if start >= view_end {
                break;
            }
            let sz = self.size_of(idx);
            if sz <= 0.0 {
                // Hidden slots share an offset. Jump across runs collapsed into one boundary.
                idx = (idx + 1).max(self.index_at(start));
                continue;
            }
            slots.push(VisibleSlot {
                index: idx,
                pos: px(((start - offset) * scale) as f32),
                size: px((sz * scale) as f32),
            });
            idx += 1;
        }
        slots
    }

    fn resize_boundaries<'a>(&'a self, slots: &'a [VisibleSlot]) -> impl Iterator<Item = (u32, Pixels, bool)> + 'a {
        let leading = slots.first().and_then(|slot| {
            let index = slot.index.checked_sub(1)?;
            (self.size_of(index) == 0.).then_some((index, slot.pos, true))
        });
        let trailing = slots.iter().map(move |slot| {
            let next = slot.index + 1;
            let hidden = next < self.count && self.size_of(next) == 0.;
            (if hidden { next } else { slot.index }, slot.pos + slot.size, hidden)
        });
        leading.into_iter().chain(trailing)
    }
}

#[derive(Clone, Copy, Debug)]
struct VisibleSlot {
    index: u32,
    pos: Pixels,
    size: Pixels,
}

fn slots_in_view(slots: &[VisibleSlot], span: Pixels) -> std::ops::Range<usize> {
    let first = slots.partition_point(|slot| slot.pos + slot.size <= px(0.));
    let end = slots.partition_point(|slot| slot.pos < span);
    first..end
}

fn header_accent_span(
    slots: &[VisibleSlot],
    selected: std::ops::RangeInclusive<u32>,
) -> Option<(Pixels, Pixels)> {
    let mut selected_slots = slots.iter().filter(|slot| selected.contains(&slot.index));
    let first = selected_slots.next()?;
    let last = selected_slots.next_back().unwrap_or(first);
    // Each divider occupies the last pixel of its header slot.
    let start = first.pos - px(1.);
    Some((start, last.pos + last.size - start))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridAxis {
    Column,
    Row,
}

impl GridAxis {
    fn selection_end(self, index: u32) -> Position {
        match self {
            Self::Column => (GRID_ROWS - 1, index),
            Self::Row => (index, GRID_COLUMNS - 1),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SheetResize {
    sheet: usize,
    axis: GridAxis,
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
        axis: GridAxis,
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
            GridAxis::Column => (position.x, MIN_COL_WIDTH, MAX_COL_WIDTH),
            GridAxis::Row => (position.y, MIN_ROW_HEIGHT, MAX_ROW_HEIGHT),
        };
        let delta = f64::from(f32::from(mouse - self.start_mouse)) / scale;
        let size = if self.start_size == 0. && delta <= 0. { 0. }
            else { (self.start_size + delta).clamp(min, max) };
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
    fn stroke(
        self,
        end: Self,
        mode: BorderDrawMode,
        layout: Option<&SheetLayout>,
    ) -> (CellRange, Option<BorderSide>) {
        let first = (
            self.range.first.0.min(end.range.first.0),
            self.range.first.1.min(end.range.first.1),
        );
        let last = (
            self.range.last.0.max(end.range.last.0),
            self.range.last.1.max(end.range.last.1),
        );
        let side = (self.range == end.range && mode != BorderDrawMode::Grid).then_some(self.side);
        (CellRange::new(first, last).including_merges(layout), side)
    }
}

#[derive(Clone)]
pub(crate) struct SheetGrid {
    focus: FocusHandle,
    scroll: GridScroll,
}

impl SheetGrid {
    pub(super) fn new(cx: &Context<OfficeView>, surface: Rc<Cell<crate::EditSurface>>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            scroll: GridScroll(Rc::new(GridScrollState {
                edit_surface: surface,
                ..Default::default()
            })),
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
        self.set_autofill_options(None);
        let (frozen_rows, frozen_cols) = self.scroll.frozen.get();
        let position = |metrics: &AxisMetrics, index: u32, fixed: u32| {
            (metrics.offset_of(index) - metrics.offset_of(fixed)).max(0.)
        };
        let x = position(&self.scroll.col_axis.borrow(), column, frozen_cols);
        let y = position(&self.scroll.row_axis.borrow(), row, frozen_rows);
        self.scroll.x.set(x);
        self.scroll.y.set(y);
    }

    pub(crate) fn origin(&self) -> (u32, u32) {
        let (fixed_rows, fixed_cols) = self.scroll.frozen.get();
        let rows = self.scroll.row_axis.borrow();
        let cols = self.scroll.col_axis.borrow();
        (
            rows.index_at(self.scroll.y.get() + rows.offset_of(fixed_rows)),
            cols.index_at(self.scroll.x.get() + cols.offset_of(fixed_cols)),
        )
    }

    pub(crate) fn offset(&self) -> (f64, f64) {
        (self.scroll.x.get(), self.scroll.y.get())
    }

    pub(crate) fn restore_offset(&self, (x, y): (f64, f64)) {
        self.finish_edit();
        self.set_autofill_options(None);
        self.scroll.set_position(x, y);
    }

    pub(super) fn reveal(&self, row: u32, column: u32) {
        self.scroll.reveal(row, column);
    }

    pub(super) fn set_scale(&self, zoom: f32) {
        self.scroll.scale.set(f64::from(zoom) / 100.);
    }

    pub(super) fn fit_selection(&self, range: CellRange, min_zoom: f32, max_zoom: f32) -> Option<f32> {
        let scroll = &self.scroll;
        let viewport_height = f64::from(f32::from(scroll.bounds.get().size.height));
        let frame_width = f64::from(f32::from(scroll.frame_width.get()));
        let (row_count, col_count) = range.dimensions();
        let fit_rows = row_count < GRID_ROWS;
        let fit_cols = col_count < GRID_COLUMNS;
        if viewport_height <= 0. || frame_width <= 0. || (!fit_rows && !fit_cols) {
            return None;
        }

        let rows = scroll.row_axis.borrow();
        let cols = scroll.col_axis.borrow();
        let (first_row, first_col) = range.first;
        let (last_row, last_col) = range.last;
        let (fixed_rows, fixed_cols) = scroll.frozen.get();
        let y = if fit_rows { (rows.offset_of(first_row) - rows.offset_of(fixed_rows)).max(0.) } else { scroll.y.get() };
        let x = if fit_cols { (cols.offset_of(first_col) - cols.offset_of(fixed_cols)).max(0.) } else { scroll.x.get() };
        let row_extent = rows.offset_of(last_row + 1) - y;
        let col_extent = cols.offset_of(last_col + 1) - x;
        if (fit_rows && row_extent <= 0.) || (fit_cols && col_extent <= 0.) {
            return None;
        }

        let min_scale = f64::from(min_zoom) / 100.;
        let max_scale = f64::from(max_zoom) / 100.;
        let available_width = |scale: f64| {
            if !scroll.headings.get() {
                return frame_width;
            }
            let last_visible_row = rows.index_at(y + viewport_height / scale);
            frame_width - f64::from(row_header_width(last_visible_row))
        };
        let mut scale = if fit_rows {
            (viewport_height / row_extent).clamp(min_scale, max_scale)
        } else {
            max_scale
        };
        if fit_cols {
            // A zoomed-out viewport may cross a row-number threshold and need a wider gutter.
            let width = available_width(min_scale);
            if width <= 0. {
                return None;
            }
            scale = scale.min((width / col_extent).max(min_scale));
        }
        let zoom = (scale * 100.).floor().clamp(f64::from(min_zoom), f64::from(max_zoom)) as f32;
        let scale = f64::from(zoom) / 100.;
        let width = available_width(scale);
        if width <= 0. {
            return None;
        }
        scroll.x.set(x.min((cols.total_extent() - width / scale).max(0.)));
        scroll.y.set(y.min((rows.total_extent() - viewport_height / scale).max(0.)));
        Some(zoom)
    }

    pub(crate) fn sync_sheet(&self, sheet: usize, layout: Option<&SheetLayout>) {
        self.scroll.sync_axes(sheet, layout);
    }

    pub(super) fn copied_column_width(&self, sheet: usize, column: u32) -> Option<f64> {
        self.scroll.user_col_widths.borrow().get(&(sheet, column)).copied()
    }

    pub(super) fn clear_column_width_overrides(&self, sheet: usize, columns: std::ops::RangeInclusive<u32>) {
        self.clear_size_overrides(GridAxis::Column, &[sheet], columns);
    }

    pub(super) fn clear_row_height_overrides(&self, sheet: usize, rows: std::ops::RangeInclusive<u32>) {
        self.clear_size_overrides(GridAxis::Row, &[sheet], rows);
    }

    fn clear_size_overrides(&self, axis: GridAxis, sheets: &[usize], indices: std::ops::RangeInclusive<u32>) {
        let sizes = match axis {
            GridAxis::Column => &self.scroll.user_col_widths,
            GridAxis::Row => &self.scroll.user_row_heights,
        };
        sizes.borrow_mut().retain(|&(sheet, index), _| {
            !sheets.contains(&sheet) || !indices.contains(&index)
        });
    }

    pub(crate) fn remap_sheet_sizes(&self, new_index: impl Fn(usize) -> Option<usize>) {
        for sizes in [&self.scroll.user_col_widths, &self.scroll.user_row_heights] {
            let mut sizes = sizes.borrow_mut();
            *sizes = std::mem::take(&mut *sizes)
                .into_iter()
                .filter_map(|((sheet, cell), size)| Some(((new_index(sheet)?, cell), size)))
                .collect();
        }
    }

    pub(crate) fn swap_resize(&self, resize: SheetResize) -> SheetResize {
        let mut sizes = match resize.axis {
            GridAxis::Column => self.scroll.user_col_widths.borrow_mut(),
            GridAxis::Row => self.scroll.user_row_heights.borrow_mut(),
        };
        let key = (resize.sheet, resize.index);
        let size = match resize.size {
            Some(size) => sizes.insert(key, size),
            None => sizes.remove(&key),
        };
        SheetResize { size, ..resize }
    }

    pub(crate) fn resizing(&self) -> bool {
        let pointer = self.scroll.pointer.get();
        pointer.axis().is_some() || pointer.dragging_drawing()
    }

    pub(crate) fn inline_active(&self) -> bool {
        matches!(self.scroll.edit_surface.get(), crate::EditSurface::Grid)
    }

    pub(crate) fn finish_edit(&self) {
        self.scroll.edit_surface.set(crate::EditSurface::Panel);
    }

    pub(crate) fn set_selection_end(&self, end: Option<Position>) {
        self.scroll.selection_end.set(end);
    }

    pub(crate) fn selection_end(&self) -> Option<Position> {
        self.scroll.selection_end.get()
    }

    pub(super) fn border_draw_mode(&self) -> Option<BorderDrawMode> {
        self.scroll.border.get().mode()
    }

    pub(super) fn set_border_draw_mode(&mut self, mode: BorderDrawMode) {
        self.scroll.format_painter.set(None);
        self.scroll
            .border
            .set(BorderGesture::Armed { mode, hover: None });
    }

    pub(crate) fn clear_border_draw_mode(&mut self) {
        self.scroll.border.set(BorderGesture::Inactive);
    }

    pub(super) fn format_painter_active(&self) -> bool {
        self.scroll.format_painter.get().is_some()
    }

    pub(super) fn set_format_painter(&self, source: Option<(usize, CellRange)>) {
        self.scroll.format_painter.set(source);
    }

    pub(super) fn autofill_options(&self) -> Option<AutofillOptions> {
        self.scroll.autofill_options.get()
    }

    pub(super) fn set_autofill_options(&self, options: Option<AutofillOptions>) {
        self.scroll.autofill_options.set(options);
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

#[derive(Clone, Copy)]
enum LinkPress {
    Pressed { target: Target, started: Instant },
    Held { target: Target },
}

impl LinkPress {
    fn at(self, now: Instant) -> Self {
        match self {
            Self::Pressed { target, started }
                if now.saturating_duration_since(started) >= HYPERLINK_HOLD =>
            {
                Self::Held { target }
            }
            phase => phase,
        }
    }
}

#[derive(Clone, Copy, Default)]
enum GridPointer {
    #[default]
    Idle,
    SelectCells { link: Option<LinkPress> },
    SelectHeader { sheet: usize, axis: GridAxis },
    Transfer(SelectionDrag),
    ResizeTable(TableDrag),
    MoveDrawing(DrawingMove),
    ResizeDrawing(DrawingDrag),
    RotateDrawing(RotationDrag),
    ResizeAxis(ResizeDrag),
    Fill { origin: Point<Pixels>, target: Option<Position> },
}

impl GridPointer {
    fn dragging_drawing(self) -> bool {
        matches!(self, Self::MoveDrawing(_) | Self::ResizeDrawing(_) | Self::RotateDrawing(_))
    }

    fn selecting_cells(self) -> bool {
        matches!(self, Self::SelectCells { .. })
    }

    fn header(self) -> Option<(usize, GridAxis)> {
        match self {
            Self::SelectHeader { sheet, axis } => Some((sheet, axis)),
            _ => None,
        }
    }

    fn transfer(self) -> Option<SelectionDrag> {
        match self {
            Self::Transfer(drag) => Some(drag),
            _ => None,
        }
    }

    fn table(self) -> Option<TableDrag> {
        match self {
            Self::ResizeTable(drag) => Some(drag),
            _ => None,
        }
    }

    fn axis(self) -> Option<ResizeDrag> {
        match self {
            Self::ResizeAxis(drag) => Some(drag),
            _ => None,
        }
    }

    fn link(self) -> Option<LinkPress> {
        match self {
            Self::SelectCells { link } => link,
            _ => None,
        }
    }

    fn filling(self) -> bool {
        matches!(self, Self::Fill { .. })
    }

    fn fill_target(self) -> Option<Position> {
        match self {
            Self::Fill { target, .. } => target,
            _ => None,
        }
    }

    fn clear_preview(self) -> Option<Self> {
        match self {
            Self::Fill { origin, target: Some(_) } => Some(Self::Fill { origin, target: None }),
            Self::Transfer(mut drag) if drag.preview.destination().is_some() => {
                drag.preview = TransferPreview::Captured;
                Some(Self::Transfer(drag))
            }
            Self::ResizeTable(mut drag) if drag.preview.is_some() => {
                drag.preview = None;
                Some(Self::ResizeTable(drag))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum BorderGesture {
    Inactive,
    Armed {
        mode: BorderDrawMode,
        hover: Option<BorderHit>,
    },
    Drawing {
        mode: BorderDrawMode,
        start: BorderHit,
        hover: Option<BorderHit>,
    },
}

impl BorderGesture {
    fn mode(self) -> Option<BorderDrawMode> {
        match self {
            Self::Inactive => None,
            Self::Armed { mode, .. } | Self::Drawing { mode, .. } => Some(mode),
        }
    }

    fn hover(self) -> Option<BorderHit> {
        match self {
            Self::Inactive => None,
            Self::Armed { hover, .. } | Self::Drawing { hover, .. } => hover,
        }
    }

    fn start(self) -> Option<BorderHit> {
        match self {
            Self::Drawing { start, .. } => Some(start),
            Self::Inactive | Self::Armed { .. } => None,
        }
    }

    fn with_hover(self, hover: Option<BorderHit>) -> Self {
        match self {
            Self::Inactive => Self::Inactive,
            Self::Armed { mode, .. } => Self::Armed { mode, hover },
            Self::Drawing { mode, start, .. } => Self::Drawing { mode, start, hover },
        }
    }

    fn press(self, start: BorderHit) -> Self {
        self.mode().map_or(Self::Inactive, |mode| Self::Drawing {
            mode,
            start,
            hover: Some(start),
        })
    }

    fn release(self, hover: Option<BorderHit>) -> Self {
        self.mode()
            .map_or(Self::Inactive, |mode| Self::Armed { mode, hover })
    }
}

struct GridScrollState {
    bounds: Cell<Bounds<Pixels>>,
    frame_width: Cell<Pixels>,
    frozen: Cell<Position>,
    headings: Cell<bool>,
    scale: Cell<f64>,
    x: Cell<f64>,
    y: Cell<f64>,
    edit_surface: Rc<Cell<crate::EditSurface>>,
    selection_end: Cell<Option<Position>>,
    selected_drawing: Cell<Option<DrawingObject>>,
    pointer: Cell<GridPointer>,
    autofill_options: Cell<Option<AutofillOptions>>,
    format_painter: Cell<Option<(usize, CellRange)>>,
    border: Cell<BorderGesture>,
    shift_motion: Cell<Option<ShiftMotion>>,
    move_motion: Cell<Option<MoveMotion>>,
    cursor: desktop_shell::cursor::PaperCursor,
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
            frozen: Cell::default(),
            headings: Cell::new(true),
            scale: Cell::new(1.0),
            x: Cell::new(0.0),
            y: Cell::new(0.0),
            edit_surface: Rc::default(),
            selection_end: Cell::new(None),
            selected_drawing: Cell::default(),
            pointer: Cell::default(),
            autofill_options: Cell::new(None),
            format_painter: Cell::new(None),
            border: Cell::new(BorderGesture::Inactive),
            shift_motion: Cell::new(None),
            move_motion: Cell::new(None),
            cursor: desktop_shell::cursor::PaperCursor::default(),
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
    fn pane<'a>(&self, axis: GridAxis, metrics: &'a AxisMetrics) -> PaneAxis<'a> {
        let (rows, cols) = self.frozen.get();
        let span = self.bounds.get().size;
        let (fixed, scroll, span) = match axis {
            GridAxis::Row => (rows, self.y.get(), span.height),
            GridAxis::Column => (cols, self.x.get(), span.width),
        };
        PaneAxis { metrics, fixed, scroll, scale: self.scale(), span }
    }

    fn cell_at(&self, pointer: Point<Pixels>) -> Option<Position> {
        let viewport = self.bounds.get();
        if !viewport.contains(&pointer) {
            return None;
        }
        let offset = pointer - viewport.origin;
        let rows = self.row_axis.borrow();
        let cols = self.col_axis.borrow();
        let row = rows.index_at(self.pane(GridAxis::Row, &rows).worksheet_offset_at(offset.y));
        let column = cols.index_at(self.pane(GridAxis::Column, &cols).worksheet_offset_at(offset.x));
        Some((row, column))
    }

    fn header_index_at(&self, axis: GridAxis, pointer: Point<Pixels>) -> Option<u32> {
        if !self.headings.get() {
            return None;
        }
        let viewport = self.bounds.get();
        let gutter = self.frame_width.get() - viewport.size.width;
        if pointer.x < viewport.left() - gutter || pointer.y < viewport.top() - px(COLUMN_HEADER_HEIGHT)
            || pointer.x >= viewport.right() || pointer.y >= viewport.bottom()
        {
            return None;
        }
        let (offset, span, metrics) = match axis {
            GridAxis::Column => (
                pointer.x - viewport.left(),
                viewport.size.width,
                &self.col_axis,
            ),
            GridAxis::Row => (
                pointer.y - viewport.top(),
                viewport.size.height,
                &self.row_axis,
            ),
        };
        (offset >= px(0.) && offset < span).then(|| {
            let metrics = metrics.borrow();
            metrics.index_at(self.pane(axis, &metrics).worksheet_offset_at(offset))
        })
    }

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
        let cols = self.col_axis.borrow();
        let rows = self.row_axis.borrow();
        let x = self.pane(GridAxis::Column, &cols).worksheet_offset_at(offset.x);
        let y = self.pane(GridAxis::Row, &rows).worksheet_offset_at(offset.y);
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
        self.frozen.set(layout.map_or((0, 0), |layout| (layout.frozen_rows, layout.frozen_cols)));
        let user_cols = self.user_col_widths.borrow();
        let user_rows = self.user_row_heights.borrow();
        let empty_map = BTreeMap::new();
        let empty_set = HashSet::new();
        let preview = |axis| {
            let drag = self
                .pointer
                .get()
                .axis()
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
            preview(GridAxis::Column),
        );
        *self.row_axis.borrow_mut() = AxisMetrics::build(
            row_default,
            GRID_ROWS,
            row_explicit,
            row_hidden,
            &user_rows,
            sheet,
            preview(GridAxis::Row),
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
            self.edit_surface.set(crate::EditSurface::Panel);
        }
        changed
    }

    fn reveal(&self, row: u32, column: u32) {
        self.reveal_axes(Some(row), Some(column));
    }

    fn reveal_axes(&self, row: Option<u32>, column: Option<u32>) {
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
        let (fixed_rows, fixed_cols) = self.frozen.get();
        let (y, gutter) = {
            let rows = self.row_axis.borrow();
            let frozen_height = rows.offset_of(fixed_rows);
            let y = row.filter(|&row| row >= fixed_rows && frozen_height < height).map_or(self.y.get(), |row| {
                reveal_axis(
                    self.y.get(),
                    rows.offset_of(row) - frozen_height,
                    rows.size_of(row).max(1.0),
                    height - frozen_height,
                )
                .clamp(0., (rows.total_extent() - height).max(0.))
            });
            let gutter = if self.headings.get() {
                px(row_header_width(rows.index_at(y + height)))
            } else {
                px(0.)
            };
            (y, gutter)
        };
        self.y.set(y);
        let Some(column) = column else { return };
        // A jump to larger row numbers can widen the gutter in the next frame.
        // Place the destination using the width that frame will actually have.
        let width = f64::from(f32::from((self.frame_width.get() - gutter).max(px(0.)))) / scale;
        let cols = self.col_axis.borrow();
        let frozen_width = cols.offset_of(fixed_cols);
        if column < fixed_cols || frozen_width >= width {
            return;
        }
        let x = reveal_axis(
            self.x.get(),
            cols.offset_of(column) - frozen_width,
            cols.size_of(column).max(1.0),
            width - frozen_width,
        )
        .clamp(0., (cols.total_extent() - width).max(0.));
        self.x.set(x);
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
            self.edit_surface.set(crate::EditSurface::Panel);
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

#[derive(Clone, Copy)]
struct SelectionDrag {
    source: CellRange,
    anchor: Position,
    pointer: Point<Pixels>,
    preview: TransferPreview,
}

#[derive(Clone, Copy, PartialEq)]
enum TransferPreview {
    Captured,
    Target {
        destination: CellRange,
        operation: TransferOperation,
    },
}

impl TransferPreview {
    fn destination(self) -> Option<CellRange> {
        match self {
            Self::Captured => None,
            Self::Target { destination, .. } => Some(destination),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum TransferOperation {
    Move,
    Copy,
    Insert { axis: InsertAxis, copy: bool },
}

impl TransferOperation {
    fn parts(self) -> (bool, Option<InsertAxis>) {
        match self {
            Self::Move => (false, None),
            Self::Copy => (true, None),
            Self::Insert { axis, copy } => (copy, Some(axis)),
        }
    }
}

impl SelectionDrag {
    fn at(self, pointer: Point<Pixels>, scroll: &GridScroll) -> Option<CellRange> {
        let delta = pointer - self.pointer;
        if delta.x.abs() < px(4.) && delta.y.abs() < px(4.) {
            return None;
        }
        let cell = scroll.cell_at(pointer)?;
        let destination = self.source.dragged_from(self.anchor, cell);
        (destination != self.source).then_some(destination)
    }

    fn operation(self, pointer: Point<Pixels>, modifiers: Modifiers) -> TransferOperation {
        let copy = copy_modifier(modifiers);
        if modifiers.shift {
            let delta = pointer - self.pointer;
            let axis = if self.source.whole_rows()
                || !self.source.whole_columns() && delta.y.abs() >= delta.x.abs() {
                InsertAxis::Down
            } else {
                InsertAxis::Right
            };
            TransferOperation::Insert { axis, copy }
        } else if copy {
            TransferOperation::Copy
        } else {
            TransferOperation::Move
        }
    }

    fn preview_at(
        self,
        pointer: Point<Pixels>,
        modifiers: Modifiers,
        scroll: &GridScroll,
    ) -> TransferPreview {
        match self.at(pointer, scroll) {
            None => TransferPreview::Captured,
            Some(destination) => TransferPreview::Target {
                destination,
                operation: self.operation(pointer, modifiers),
            },
        }
    }
}

fn copy_modifier(modifiers: Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.alt } else { modifiers.control }
}

fn copy_drag_address(
    range: CellRange,
    destination: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    offset: Point<Pixels>,
    window: &Window,
) -> Option<impl IntoElement> {
    let address = |(row, column)| format!("{}{}", column_label(column), row + 1);
    let label = if range.first == range.last {
        address(range.first)
    } else {
        format!("{}:{}", address(range.first), address(range.last))
    };
    let font_size = px(11.);
    let height = px(15.);
    let padding = px(3.);
    let run = window.text_style().to_run(label.len());
    let width = window.text_system()
        .shape_line(label.clone().into(), font_size, &[run], None)
        .width.ceil() + padding * 2.;
    if width > viewport.size.width || height > viewport.size.height {
        return None;
    }
    let gap = px(6.);
    let left = (destination.right() - px(5.) - width)
        .clamp(viewport.left(), viewport.right() - width);
    let below = destination.bottom() + gap;
    let top = if below + height <= viewport.bottom() {
        below
    } else {
        (destination.top() - gap - height).max(viewport.top())
    };
    let selector = format!("sheet-copy-drag-address-{label}");
    Some(div()
        .id("sheet-copy-drag-address")
        .debug_selector(move || selector.clone())
        .absolute()
        .left(offset.x + left)
        .top(offset.y + top)
        .w(width)
        .h(height)
        .px(padding)
        .flex()
        .items_center()
        .text_size(font_size)
        .text_color(rgb(SHEET_FOREGROUND))
        .bg(rgb(SHEET_BACKGROUND))
        .child(label))
}

fn outline_edges(rect: Bounds<Pixels>) -> [Bounds<Pixels>; 4] {
    let t = px(3.);
    let left = rect.left();
    let right = rect.right();
    let top = rect.top();
    let bottom = rect.bottom();
    [
        Bounds::from_corners(point(left, top - t), point(right, top + t)),
        Bounds::from_corners(point(left, bottom - t), point(right, bottom + t)),
        Bounds::from_corners(point(left - t, top), point(left + t, bottom)),
        Bounds::from_corners(point(right - t, top), point(right + t, bottom)),
    ]
}

fn comment_marker_bounds(cell: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size(cell.size.width.min(px(12.)), cell.size.height.min(px(12.)));
    Bounds::new(point(cell.right() - size.width, cell.top()), size)
}

struct GridFrame {
    book: WorkbookSession,
    grid: SheetGrid,
    editor: WeakEntity<OfficeView>,
    sheet: usize,
    selection: Option<Target>,
    drawing_selection: Option<DrawingObject>,
    drawing_interactive: bool,
    focused: bool,
    range: Option<CellRange>,
    fill_options: Option<AutofillOptions>,
    copy_outline: Option<(CellRange, Instant)>,
    references: Vec<ReferenceOverlay>,
    formula_arrows: Vec<(Position, Position)>,
    reference_dragging: bool,
    selection_handles: bool,
    inline_input: Option<(Entity<TextareaState>, CellKind)>,
    comment: Option<SheetCommentCard>,
    border_draw_mode: Option<BorderDrawMode>,
    format_painter: bool,
    drag_cursor: Option<CursorStyle>,
    held_link: Option<Target>,
    gridlines: bool,
    headings: bool,
    show_formulas: bool,
    busy: bool,
    revision: u64,
    zoom: f32,
    colors: Colors,
}

impl OfficeView {
    pub(super) fn workbook(&self, colors: Colors, window: &Window, cx: &Context<Self>) -> AnyElement {
        let sheet = self.displayed_sheet();
        let Some(book) = self
            .workbook_session()
            .filter(|book| book.has_cell_grid(sheet))
        else {
            self.sheets.grid.scroll.cursor.clear();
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
            editing_sheet
                && !self.busy()
                && !self.sheets.grid.inline_active()
                && !self.draft_changed(cx)
        });
        let format_painter = editing_sheet
            && !self.busy()
            && !self.draft_changed(cx)
            && !self.sheets.grid.inline_active()
            && self.sheets.grid.format_painter_active();
        let scroll = &self.sheets.grid.scroll;
        let drawing_selection = scroll.selected_drawing.get().filter(|object| {
            editing_sheet && book.has_drawing(sheet, *object)
        });
        let drawing_interactive = editing_sheet
            && !self.busy()
            && !self.sheets.grid.inline_active()
            && !self.draft_changed(cx)
            && border_draw_mode.is_none()
            && !format_painter;
        let drag_cursor = match scroll.pointer.get() {
            GridPointer::Transfer(_) => Some(if copy_modifier(window.modifiers()) {
                CursorStyle::DragCopy
            } else {
                CursorStyle::ClosedHand
            }),
            GridPointer::ResizeTable(_) => Some(CursorStyle::ResizeUpLeftDownRight),
            GridPointer::ResizeDrawing(drag) => Some(drag.cursor()),
            GridPointer::MoveDrawing(drag) if drag.started() => Some(CursorStyle::ClosedHand),
            GridPointer::RotateDrawing(_) => Some(CursorStyle::ClosedHand),
            GridPointer::ResizeAxis(drag) => Some(match drag.resize.axis {
                GridAxis::Column => CursorStyle::ResizeLeftRight,
                GridAxis::Row => CursorStyle::ResizeUpDown,
            }),
            _ => self.formula_reference_drag_cursor(),
        };
        let frame = GridFrame {
            book: book.clone(),
            grid: self.sheets.grid.clone(),
            editor: cx.weak_entity(),
            sheet,
            selection: self.selection.filter(|_| editing_sheet && drawing_selection.is_none()),
            drawing_selection,
            drawing_interactive,
            focused: self.sheets.grid.is_focused(window),
            range: self
                .selected_range()
                .filter(|range| editing_sheet && drawing_selection.is_none() && range.first != range.last),
            fill_options: self.recent_autofill_options(cx),
            copy_outline: self
                .sheets
                .copy_outline
                .as_ref()
                .filter(|outline| book.sheet_names().get(sheet) == Some(&outline.sheet))
                .map(|outline| (outline.range, outline.started)),
            references: self.reference_overlays(sheet, window, cx),
            formula_arrows: self.sheet_formula_arrows(sheet),
            reference_dragging: self.dragging_formula_reference(),
            selection_handles: editing_sheet && drawing_selection.is_none() && !self.busy() && !self.draft_changed(cx),
            inline_input: (editing_sheet && self.sheets.grid.inline_active())
                .then(|| (self.input.clone(), self.draft.kind)),
            comment: self.sheet_comment.as_ref().map(super::ActiveSheetComment::snapshot).filter(|comment| {
                editing_sheet && matches!(comment.target(), Target::Cell(index, ..) if index == sheet)
                    && !self.sheets.grid.inline_active() && border_draw_mode.is_none()
            }),
            border_draw_mode,
            format_painter,
            drag_cursor,
            held_link: scroll.pointer.get().link().and_then(|press| {
                match press.at(cx.background_executor().now()) {
                    LinkPress::Held { target } => Some(target),
                    LinkPress::Pressed { .. } => None,
                }
            }),
            gridlines: self.sheets.gridlines,
            headings: self.sheets.headings,
            show_formulas: self.sheets.show_formulas,
            busy: self.busy(),
            revision: self.history.revision(),
            zoom: self.sheets.zoom,
            colors,
        };
        let grid = self.sheets.grid.clone();
        let frame_editor = cx.weak_entity();
        let drawing_editor = cx.weak_entity();
        let grid_element = div()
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
            .when(format_painter, |grid| grid.aria_description("Format Painter. Select the destination cells or press Escape."))
            .track_focus(&self.sheets.grid.focus);
        let grid_element = self.header_menu_shortcuts(grid_element, cx)
            .on_modifiers_changed(cx.listener(|view, _, w, cx| {
                if view.selection.is_some() && view.sheets.grid.scroll.bounds.get().contains(&w.mouse_position()) {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                let scroll = &view.sheets.grid.scroll;
                let next = match scroll.pointer.get() {
                    GridPointer::ResizeTable(mut drag) if event.dragging() => {
                        let preview = scroll.cell_at(event.position)
                            .and_then(|cell| drag.range_at(event.position, cell));
                        if drag.preview == preview {
                            return;
                        }
                        drag.preview = preview;
                        GridPointer::ResizeTable(drag)
                    }
                    GridPointer::Transfer(mut drag) if event.dragging() => {
                        let preview = drag.preview_at(event.position, event.modifiers, scroll);
                        if drag.preview == preview {
                            return;
                        }
                        drag.preview = preview;
                        GridPointer::Transfer(drag)
                    }
                    GridPointer::ResizeAxis(mut drag) => {
                        let previous = drag.resize.size;
                        drag.update(event.position, scroll.scale());
                        if drag.resize.size == previous {
                            return;
                        }
                        GridPointer::ResizeAxis(drag)
                    }
                    GridPointer::Fill { origin, target: previous } if event.dragging() && !view.busy() => {
                        let target = (event.position != origin).then(|| scroll.cell_at(event.position)).flatten();
                        if previous == target {
                            return;
                        }
                        GridPointer::Fill { origin, target }
                    }
                    _ => {
                        if event.dragging() && !view.busy() {
                            view.update_grid_drag_endpoint(event.position, cx);
                        }
                        return;
                    }
                };
                scroll.pointer.set(next);
                cx.notify();
            }))
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                let pointer = &view.sheets.grid.scroll.pointer;
                if !*hovered && let Some(next) = pointer.get().clear_preview() {
                    pointer.set(next);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, w, cx| {
                    view.finish_pointer_drag(event, w, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, w, cx| {
                    view.finish_pointer_drag(event, w, cx);
                }),
            )
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, w, cx| {
                if event.keystroke.key == "escape" && view.escape_sheet_comment(w, cx) {
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape" {
                    let scroll = &view.sheets.grid.scroll;
                    let canceled = !matches!(scroll.pointer.take(), GridPointer::Idle)
                        | scroll.format_painter.take().is_some();
                    let cleared_drawing = !canceled && view.sheets.grid.clear_drawing_selection();
                    if view.cancel_formula_reference_drag() || canceled || cleared_drawing {
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                }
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
                if view.sheets.grid.inline_active() && !view.busy() {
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
                    let _ = frame_editor.update(cx, |view, cx| {
                        if view.sheet_comment.as_ref().is_some_and(super::ActiveSheetComment::is_preview) {
                            view.dismiss_sheet_comment(w, cx);
                        } else {
                            cx.notify();
                        }
                    });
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
                    move |_, mut grid, window, cx| {
                        grid.paint(window, cx);
                        if let Some(editor) = drawing_editor.upgrade()
                            && editor.read(cx).sheets.grid.scroll.pointer.get().dragging_drawing()
                        {
                            drawings::capture_drawing_motion(window, drawing_editor);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        self.worksheet_cell_menu(grid_element, cx).into_any_element()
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
        let previous = scroll.border.get();
        let start = previous.start();
        let mode = previous.mode();
        let hover_changed = previous.hover() != hit;
        scroll.border.set(previous.release(hit));
        if start.is_some() || hover_changed {
            cx.notify();
        }
        if let (Some(start), Some(end), Some(mode)) = (start, hit, mode)
            && start.sheet == end.sheet
            && self.allow_navigation(cx)
        {
            let layout = self.workbook_session().and_then(|book| book.sheet_layout(start.sheet));
            let (range, side) = start.stroke(end, mode, layout);
            self.apply_drawn_sheet_border(range, mode, side, w, cx);
        }
    }

    fn update_grid_drag_endpoint(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let scroll = &self.sheets.grid.scroll;
        let picking_reference = self.dragging_formula_reference();
        let header = scroll.pointer.get().header();
        if !picking_reference && header.is_none() && !scroll.pointer.get().selecting_cells() {
            return false;
        }
        let hit = if let Some((sheet, axis)) = header {
            (sheet == self.displayed_sheet())
                .then(|| scroll.header_index_at(axis, pointer))
                .flatten()
                .map(|index| axis.selection_end(index))
        } else {
            scroll.cell_at(pointer).map(|(row, column)| {
                let merge = self.workbook_session()
                    .and_then(|book| book.sheet_layout(self.displayed_sheet()))
                    .and_then(|layout| layout.merge_at(row, column));
                merge.map_or((row, column), |merge| {
                    let anchor = Target::Cell(self.displayed_sheet(), merge.first_row, merge.first_col);
                    if !picking_reference && self.selection == Some(anchor) {
                        (merge.first_row, merge.first_col)
                    } else {
                        (merge.last_row, merge.last_col)
                    }
                })
            })
        };
        if picking_reference {
            if let Some(end) = self.formula_drag_endpoint(pointer, hit) {
                return self.update_formula_reference(end, cx);
            }
        } else if let Some((row, column)) = hit {
            let end = (header.is_some()
                || self.selection != Some(Target::Cell(self.displayed_sheet(), row, column)))
                .then_some((row, column));
            if self.sheets.grid.selection_end() != end {
                self.sheets.grid.set_selection_end(end);
                cx.notify();
            }
        }
        false
    }

    fn finish_pointer_drag(
        &mut self,
        event: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked_reference = !self.busy() && self.update_grid_drag_endpoint(event.position, cx);
        let pointer = self.sheets.grid.scroll.pointer.take();
        match pointer {
            GridPointer::MoveDrawing(drag) => self.finish_drawing_move(drag, event.position, w, cx),
            GridPointer::RotateDrawing(drag) => self.finish_drawing_rotation(drag, event, w, cx),
            GridPointer::ResizeDrawing(drag) => {
                self.finish_drawing_resize(drag, event.position, w, cx);
            }
            GridPointer::ResizeTable(drag) => {
                if let Some(range) = self
                    .sheets
                    .grid
                    .scroll
                    .cell_at(event.position)
                    .and_then(|cell| drag.range_at(event.position, cell))
                    && self.index == drag.sheet
                    && self.allow_navigation(cx)
                {
                    self.commit_sheet_format(w, cx, move |book, sheet| {
                        book.resize_table(sheet, drag.index, range.last.0, range.last.1)
                    });
                }
                cx.notify();
            }
            GridPointer::SelectCells { link } => {
                let scroll = &self.sheets.grid.scroll;
                if let Some(press) = link {
                    if let LinkPress::Pressed {
                        target: target @ Target::Cell(_, target_row, target_col),
                        ..
                    } = press.at(cx.background_executor().now())
                        && self.selection == Some(target)
                        && self.sheets.grid.selection_end().is_none()
                        && let Some((row, column)) = scroll.cell_at(event.position)
                        && self.resolve_merge_anchor(row, column) == (target_row, target_col)
                    {
                        self.follow_cell_hyperlink(target, w, cx);
                    }
                    cx.notify();
                }
                let scroll = &self.sheets.grid.scroll;
                if scroll.cell_at(event.position).is_some()
                    && let Some((sheet, source)) = scroll.format_painter.take()
                {
                    self.paint_cell_format(sheet, source, w, cx);
                }
            }
            GridPointer::Transfer(drag) => {
                if let TransferPreview::Target {
                    destination,
                    operation,
                } = drag.preview_at(event.position, event.modifiers, &self.sheets.grid.scroll)
                {
                    let (copy, axis) = operation.parts();
                    self.transfer_selection(drag.source, destination, copy, axis, w, cx);
                }
                cx.notify();
            }
            _ => (),
        }
        if picked_reference {
            self.insert_formula_reference(w, cx);
        } else if self.cancel_formula_reference_drag() {
            cx.notify();
        }
        let scroll = &self.sheets.grid.scroll;
        match pointer {
            GridPointer::ResizeAxis(mut drag) => {
                drag.update(event.position, scroll.scale());
                if drag.resize.size.is_some() && !self.busy() {
                    self.record_grid_resize(drag.resize);
                }
                cx.notify();
            }
            GridPointer::Fill { origin, .. } => {
                if event.position != origin
                    && let Some(target) = scroll.cell_at(event.position)
                    && let Some(base) = self.selected_range()
                    && let Some((expanded, direction)) = fill_drag_range(base, target)
                {
                    let pattern = FillPattern::from_handle(copy_modifier(event.modifiers));
                    self.fill_from_selection(base, expanded, direction, pattern, w, cx);
                }
                cx.notify();
            }
            _ => (),
        }
    }

    fn start_hyperlink_press(&mut self, target: Target, w: &Window, cx: &mut Context<Self>) {
        let started = cx.background_executor().now();
        self.sheets
            .grid
            .scroll
            .pointer
            .set(GridPointer::SelectCells {
                link: Some(LinkPress::Pressed { target, started }),
            });
        cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(HYPERLINK_HOLD).await;
            let _ = cx.update(|_, cx| view.update(cx, |view, cx| {
                let pointer = &view.sheets.grid.scroll.pointer;
                if matches!(pointer.get().link(), Some(LinkPress::Pressed { target: current, started: at })
                    if (current, at) == (target, started))
                {
                    pointer.set(GridPointer::SelectCells { link: Some(LinkPress::Held { target }) });
                    cx.notify();
                }
            }));
        }).detach();
    }

    fn follow_cell_hyperlink(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        let Target::Cell(sheet, row, column) = target else { return };
        match self.workbook_session().and_then(|book| book.hyperlink_destination(sheet, row, column)) {
            Some(HyperlinkDestination::External(url)) => cx.open_url(url),
            Some(HyperlinkDestination::Cell(sheet, row, column)) => {
                self.go_to_range((sheet, row, column), (sheet, row, column), w, cx);
            }
            None => {}
        }
    }

    fn start_grid_resize(&mut self, drag: ResizeDrag, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if !self.draft_changed(cx) && !self.browsing_formula_sheet() {
            self.sheets.grid.focus(w, cx);
            w.prevent_default();
        }
        self.sheets.grid.scroll.pointer.set(GridPointer::ResizeAxis(drag));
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
        if self.busy() {
            return;
        }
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

    fn extend_grid_with_arrow(
        &mut self,
        anchor: Position,
        (row, column): Position,
        (row_delta, col_delta): (i32, i32),
        cx: &mut Context<Self>,
    ) {
        let (rows, columns) = CellRange::new(anchor, (row, column)).dimensions();
        let scroll = &self.sheets.grid.scroll;
        // Sheet-wide ranges have no movable edge on their full axis.
        let to = match (rows == GRID_ROWS, columns == GRID_COLUMNS) {
            (true, true) => return,
            (true, false) => (row, scroll.col_axis.borrow().next_visible(column, col_delta)),
            (false, true) => (scroll.row_axis.borrow().next_visible(row, row_delta), column),
            (false, false) => self.step_grid_position((row, column), row_delta, col_delta),
        };
        if to != (row, column) && self.allow_navigation(cx) {
            self.sheets.grid.set_selection_end((to != anchor).then_some(to));
            self.sheets.grid.scroll.reveal_axes(
                (rows != GRID_ROWS).then_some(to.0),
                (columns != GRID_COLUMNS).then_some(to.1),
            );
            cx.notify();
        }
    }

    fn grid_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.sheets.grid.focus.is_focused(w) || self.busy() {
            return;
        }
        let Some(Target::Cell(_, anchor_row, anchor_column)) = self.selection.filter(|_| !self.has_selected_drawing()) else {
            return;
        };
        if self.grid_shortcut(event, (anchor_row, anchor_column), w, cx) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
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
        let key = event.keystroke.key.as_str();
        let delta = match key {
            "left" => (0, -1),
            "right" => (0, 1),
            "up" => (-1, 0),
            "down" => (1, 0),
            _ => (0, 0),
        };
        if extend && !cmd && delta != (0, 0) {
            self.extend_grid_with_arrow((anchor_row, anchor_column), (row, column), delta, cx);
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let scroll = &self.sheets.grid.scroll;
        let default_row = scroll.row_axis.borrow().default_size.max(1.0);
        let page =
            ((f64::from(f32::from(scroll.bounds.get().size.height)) / scroll.scale() / default_row)
                .floor() as i32)
                .max(1);

        let step_row = |r: u32, d: i32| scroll.row_axis.borrow().next_visible(r, d);

        let to = match key {
            "left" if cmd => (row, self.jump_data_col(row, column, -1)),
            "right" if cmd => (row, self.jump_data_col(row, column, 1)),
            "up" if cmd => (self.jump_data_row(row, column, -1), column),
            "down" if cmd => (self.jump_data_row(row, column, 1), column),
            "left" | "right" | "up" | "down" => {
                self.step_grid_position((row, column), delta.0, delta.1)
            }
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
                let (next_row, next_col) = self.step_grid_position((anchor_row, anchor_column), if extend { -1 } else { 1 }, 0);
                self.select(Target::Cell(self.index, next_row, next_col), w, cx);
                if self.selection == Some(Target::Cell(self.index, next_row, next_col)) {
                    self.sheets.grid.scroll.reveal(next_row, next_col);
                    cx.notify();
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
        if self.can_edit_cell_formula() {
            self.sheet_comment = None;
            self.sheets.grid.clear_border_draw_mode();
            self.draft.surface.set(crate::EditSurface::Grid);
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
        if self.can_edit_cell_formula() {
            self.sheet_comment = None;
            self.sheets.grid.clear_border_draw_mode();
            self.draft.surface.set(crate::EditSurface::Grid);
            let looks_numeric = initial
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | '+'));
            if self.selected_cell_uses_text_format() {
                self.draft.kind = CellKind::Text;
            } else if self.draft.baseline.text.is_empty() || self.draft.baseline.text.starts_with('=') {
                self.draft.kind = if looks_numeric {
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
        self.sheets.grid.clear_drawing_selection();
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

    pub(super) fn show_cell_comment(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Target::Cell(sheet, row, column) = target else {
            return false;
        };
        if sheet != self.index || self.sheets.grid.inline_active() {
            return false;
        }
        if !self.workbook_session().is_some_and(|book| {
            book.cell_comment(sheet, row, column).is_some()
        }) {
            return false;
        }
        if self.sheet_comment.as_ref().is_some_and(|card| card.target() == target && !card.is_preview()) {
            return true;
        }
        if self.select_grid_cell(target, false, w, cx) {
            self.sheets.grid.scroll.reveal(row, column);
            self.open_sheet_comment(target, w, cx);
        }
        true
    }

    fn select_grid_header(
        &mut self,
        axis: GridAxis,
        index: u32,
        mouse_press: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (row, column, kind) = match axis {
            GridAxis::Column => (0, index, FormulaReferenceKind::Columns),
            GridAxis::Row => (index, 0, FormulaReferenceKind::Rows),
        };
        let sheet = self.displayed_sheet();
        if self.begin_reference_pick(sheet, (row, column), w.modifiers().shift, kind, w, cx) {
            if mouse_press {
                self.sheets.grid.scroll.pointer.set(GridPointer::SelectHeader { sheet, axis });
            } else {
                self.insert_formula_reference(w, cx);
            }
            return;
        }
        if !self.allow_navigation(cx) {
            return;
        }
        self.select(Target::Cell(self.index, row, column), w, cx);
        self.sheets.grid.set_selection_end(Some(axis.selection_end(index)));
        self.sheets
            .grid
            .scroll
            .pointer
            .set(if mouse_press { GridPointer::SelectHeader { sheet: self.index, axis } } else { GridPointer::Idle });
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
        if self.busy() {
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
            axis: GridAxis::Column,
            index: column,
            size: Some(width),
        });
        cx.notify();
    }

    fn auto_fit_row(&mut self, sheet: usize, row: u32, w: &Window, cx: &mut Context<Self>) {
        if self.busy() {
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
            axis: GridAxis::Row,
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
    col_lines: Vec<Pixels>,
    row_lines: Vec<Pixels>,
    merges: Vec<Bounds<Pixels>>,
    fills: Vec<(Bounds<Pixels>, Rgba)>,
    borders: Vec<BorderStroke>,
    comments: Vec<Bounds<Pixels>>,
    comment_color: Rgba,
    selection_rect: Option<Bounds<Pixels>>,
    fill_preview_rect: Option<Bounds<Pixels>>,
}

struct CellText {
    element: AnyElement,
    spill_bounds: Option<Bounds<Pixels>>,
}

impl GridFrame {
    fn cell_link_enabled(&self, row: u32, column: u32) -> bool {
        self.selection_handles && self.inline_input.is_none() && self.references.is_empty()
            && self.border_draw_mode.is_none() && !self.format_painter
            && self.book.hyperlink_destination(self.sheet, row, column).is_some()
    }

    fn render(&self, bounds: Bounds<Pixels>, window: &Window, cx: &mut App) -> Div {
        let sheet_bg = rgb(SHEET_BACKGROUND);
        let grid_color = rgb(0xd4d4d4);
        let colors = self.colors;
        let accent = selection_accent(colors);
        let header_selection = sheet_selection_colors(colors);
        let sheet_fg = rgb(SHEET_FOREGROUND);
        let heading = if self.headings { px(COLUMN_HEADER_HEIGHT) } else { px(0.) };
        let scroll = &self.grid.scroll;
        scroll.headings.set(self.headings);
        scroll.frame_width.set(bounds.size.width);
        let scale = f64::from(self.zoom) / 100.;
        scroll.scale.set(scale);
        let approx_span_h = (bounds.size.height - heading).max(px(0.));
        let max_vis_row = {
            let rows = scroll.row_axis.borrow();
            let view_end = scroll.y.get() + f64::from(f32::from(approx_span_h)) / scale;
            rows.index_at(view_end)
        };
        let gutter = if self.headings { px(row_header_width(max_vis_row)) } else { px(0.) };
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

        let col_axis = scroll.col_axis.borrow().clone();
        let row_axis = scroll.row_axis.borrow().clone();
        let columns = scroll.pane(GridAxis::Column, &col_axis);
        let rows = scroll.pane(GridAxis::Row, &row_axis);
        let (fixed_rows, fixed_cols) = scroll.frozen.get();
        let panes_frozen = fixed_rows > 0 || fixed_cols > 0;
        let rect_of = |r1: u32, c1: u32, r2: u32, c2: u32| -> Bounds<Pixels> {
            let (x1, x2) = columns.range(c1, c2 + 1);
            let (y1, y2) = rows.range(r1, r2 + 1);
            Bounds::from_corners(point(x1, y1), point(x2, y2))
        };
        let viewport = Bounds::new(Point::default(), span);
        let formula_arrows = (!self.formula_arrows.is_empty()).then(|| {
            let lines: Vec<_> = self.formula_arrows.iter().filter_map(|&(from, to)| {
                let start = rect_of(from.0, from.1, from.0, from.1);
                let end = rect_of(to.0, to.1, to.0, to.1);
                if start.is_empty() || end.is_empty() { return None; }
                Some((start.center(), end.center()))
            }).collect();
            div().absolute().inset_0().debug_selector(|| "sheet-formula-arrows".into()).child(canvas(|_, _, _| (), move |bounds, _, w, _| {
                for (start, end) in &lines {
                    paint_formula_arrow(*start + bounds.origin, *end + bounds.origin, accent, w);
                }
            }).absolute().inset_0())
        });
        let shift = (!panes_frozen)
            .then(|| scroll.shift_frame(self.sheet, self.revision, viewport, &rect_of, window, cx))
            .flatten();
        let movement = (!panes_frozen)
            .then(|| scroll.move_frame(self.sheet, self.revision, viewport, &rect_of, window, cx))
            .flatten();
        let shift_offset = shift.map_or(Point::default(), |shift| shift.offset);
        let padding = movement.as_ref().map_or(point(shift_offset.x.abs(), shift_offset.y.abs()), MoveFrame::padding);
        // Restore the outline as the cells settle so it doesn't cut through moving text.
        let selection_ink = accent.opacity(movement.as_ref().map_or_else(
            || shift.map_or(1., |shift| shift.selection_opacity), |motion| motion.selection_opacity,
        ));
        // A border on a cell just outside the viewport can reach into the viewport.
        let border_cols = columns.visible(px(2.) + padding.x);
        let border_rows = rows.visible(px(2.) + padding.y);
        let columns_in_view = slots_in_view(&border_cols, span.width);
        let rows_in_view = slots_in_view(&border_rows, span.height);
        let visible_cols = &border_cols[columns_in_view.clone()];
        let visible_rows = &border_rows[rows_in_view.clone()];
        let layout = self.book.sheet_layout(self.sheet);

        let focused_range = self.selection.and_then(|target| {
            let Target::Cell(_, r, c) = target else {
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
        let active_range = self.range.or(focused_range);

        let selection_flush_top = active_range
            .is_some_and(|r| rows.range(r.first.0, r.last.0 + 1).0.abs() < px(0.5));
        let selection_flush_left = active_range
            .is_some_and(|r| columns.range(r.first.1, r.last.1 + 1).0.abs() < px(0.5));

        let col_header = self.render_column_headers(
            visible_cols,
            gutter,
            heading,
            span.width,
            header_selection,
            active_range,
            !selection_flush_top,
            &col_axis,
        );
        let row_header = self.render_row_headers(
            visible_rows,
            gutter,
            heading,
            span.height,
            header_selection,
            active_range,
            !selection_flush_left,
            &row_axis,
        );

        let first_vis_row = visible_rows.first().map_or(0, |s| s.index);
        let last_vis_row = visible_rows.last().map_or(0, |s| s.index);
        let first_vis_col = visible_cols.first().map_or(0, |s| s.index);
        let first_body_col = visible_cols.iter().find(|slot| slot.index >= fixed_cols)
            .map_or(first_vis_col, |slot| slot.index);
        let last_vis_col = visible_cols.last().map_or(0, |s| s.index);

        // Collect merges intersecting the visible viewport.
        let mut visible_merges: Vec<CellMerge> = Vec::new();
        if let Some(layout) = layout {
            for &m in &layout.merges {
                if (m.last_row >= first_vis_row
                    && m.first_row <= last_vis_row
                    && m.last_col >= first_vis_col
                    && m.first_col <= last_vis_col
                    && !rect_of(m.first_row, m.first_col, m.last_row, m.last_col).intersect(&viewport).is_empty())
                    || shift.is_some_and(|shift| shift.shows(
                        (m.first_row, m.first_col),
                        rect_of(m.first_row, m.first_col, m.last_row, m.last_col),
                    ))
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

        let comment_card = self.comment.as_ref().and_then(|card| {
            let Target::Cell(sheet, row, column) = card.target() else { return None; };
            let comment = self.book.cell_comment_thread(sheet, row, column);
            let cell = layout.and_then(|layout| layout.merge_at(row, column)).map_or_else(
                || rect_of(row, column, row, column),
                |m| rect_of(m.first_row, m.first_col, m.last_row, m.last_col),
            );
            if panes_frozen && cell.intersect(&viewport).is_empty() {
                return None;
            }
            let offset = point(gutter, heading);
            card.render(
                comment, Bounds::new(cell.origin + offset, cell.size),
                Bounds::new(offset, span),
                self.book.can_reply_to_comment(sheet, row, column),
                self.busy, colors, &self.editor, cx,
            )
        });

        let range_rect = |r: CellRange| rect_of(r.first.0, r.first.1, r.last.0, r.last.1);
        let focused_rect = focused_range.map(range_rect);
        let raw_selection_rect = self.range.map(range_rect).or(focused_rect);
        let reference_rects = self
            .references
            .iter()
            .map(|reference| {
                let range = reference.range;
                rect_of(range.first.0, range.first.1, range.last.0, range.last.1)
            })
            .collect::<Vec<_>>();
        let reference_borders = self
            .references
            .iter()
            .zip(&reference_rects)
            .filter_map(|(reference, &rect)| {
                Some((
                    rect,
                    clamp_to_viewport(rect)?,
                    reference_color(reference.color_index),
                    reference.animation_started,
                ))
            })
            .collect::<Vec<_>>();
        let raw_fill_preview = scroll
            .pointer
            .get()
            .fill_target()
            .and_then(|target| fill_drag_range(active_range?, target))
            .filter(|(expanded, _)| !expanded.intersects_merge(layout))
            .map(|(expanded, _)| rect_of(expanded.first.0, expanded.first.1, expanded.last.0, expanded.last.1));
        let selection_drag = scroll.pointer.get().transfer();
        let destination = selection_drag.and_then(|drag| drag.preview.destination());
        let selection_preview = destination
            .map(|range| rect_of(range.first.0, range.first.1, range.last.0, range.last.1))
            .and_then(clamp_to_viewport);
        let (copy, insert_axis) = selection_drag
            .map(|drag| drag.operation(window.mouse_position(), window.modifiers()).parts())
            .unwrap_or_default();
        let insert_preview = insert_axis.zip(selection_preview);
        let copying = insert_axis.is_none() && copy;
        let copy_preview = destination.zip(selection_preview).filter(|_| copying);
        let table_preview = scroll.pointer.get().table().and_then(|drag| drag.preview)
            .map(|range| rect_of(range.first.0, range.first.1, range.last.0, range.last.1))
            .and_then(clamp_to_viewport);
        let solid_preview = raw_fill_preview.and_then(clamp_to_viewport)
            .or(selection_preview.filter(|_| insert_axis.is_none()));

        let mut overlay = PaintOverlay {
            gridlines: self.gridlines,
            grid_color,
            default_border_color: rgb(0x000000),
            col_lines: (if padding.x > px(0.) { border_cols.as_slice() } else { visible_cols })
                .iter().map(|s| s.pos + s.size).collect(),
            row_lines: (if padding.y > px(0.) { border_rows.as_slice() } else { visible_rows })
                .iter().map(|s| s.pos + s.size).collect(),
            merges: visible_merges
                .iter()
                .map(|m| rect_of(m.first_row, m.first_col, m.last_row, m.last_col))
                .collect(),
            fills: Vec::new(),
            borders: Vec::new(),
            comments: Vec::new(),
            comment_color: colors.comment_ink(sheet_bg),
            selection_rect: raw_selection_rect.and_then(clamp_to_viewport),
            fill_preview_rect: table_preview,
        };

        let mut hit_cells: Vec<AnyElement> = Vec::new();
        let mut pointer_exclusions = Vec::new();
        let mut text_elements: Vec<AnyElement> = Vec::new();
        let mut clipped_text: [Vec<AnyElement>; 4] = std::array::from_fn(|_| Vec::new());
        let pane_clip = |row_fixed: bool, col_fixed: bool| {
            let (top, bottom) = rows.clip(row_fixed);
            let (left, right) = columns.clip(col_fixed);
            Bounds::from_corners(point(left, top), point(right, bottom))
        };
        let mut spill_bounds = Vec::new();
        let mut moving_text = Vec::new();
        let mut moving_spill = Vec::new();
        let mut transfer_text = movement.as_ref().map_or_else(Vec::new, |motion| {
            (0..motion.bands.len()).map(|_| MoveText::default()).collect()
        });
        let mut workbook_borders = WorkbookBorders::default();
        let mut add_cell_text = |row, column, merge| {
            let moving = shift.is_some_and(|shift| shift.moves((row, column)));
            let transfer = movement.as_ref().and_then(|motion| motion.band_for((row, column)).map(|band| {
                (band, motion.bands[band].offset.x.abs())
            }));
            if let Some(text) = self.build_cell_text(
                row,
                column,
                merge,
                &col_axis,
                &row_axis,
                columns.offset_for(column),
                rows.offset_for(row),
                scale,
                span.width,
                transfer.map_or_else(|| if moving { shift_offset.x.abs() } else { px(0.) }, |(_, pad)| pad),
                layout,
                window,
            ) {
                if let Some((band, _)) = transfer {
                    transfer_text[band].cells.push(text.element);
                    transfer_text[band].spill.extend(text.spill_bounds);
                } else if moving {
                    moving_text.push(text.element);
                    moving_spill.extend(text.spill_bounds);
                } else if panes_frozen {
                    let row_fixed = row < fixed_rows;
                    let col_fixed = column < fixed_cols;
                    let clip = pane_clip(row_fixed, col_fixed);
                    let pane = usize::from(row_fixed) * 2 + usize::from(col_fixed);
                    clipped_text[pane].push(text.element);
                    spill_bounds.extend(text.spill_bounds
                        .map(|bounds| bounds.intersect(&clip))
                        .filter(|bounds| !bounds.is_empty()));
                } else {
                    text_elements.push(text.element);
                    spill_bounds.extend(text.spill_bounds);
                }
            }
        };

        // Populate fills, borders, comments, interactive hit targets, and text for visible cells.
        for (row_slot_index, r_slot) in border_rows.iter().enumerate() {
            let r = r_slot.index;
            let row_in_view = rows_in_view.contains(&row_slot_index);
            if row_in_view {
                // Check up to 8 columns to the left for text overflowing rightward.
                let left_probe_start = first_body_col.saturating_sub(8).max(fixed_cols);
                if left_probe_start > 0
                    && let Some(anchor) = self.center_across_anchor(r, first_body_col, layout)
                    && anchor < left_probe_start && anchor >= fixed_cols
                {
                    add_cell_text(r, anchor, None);
                }
                for probe_col in left_probe_start..first_body_col {
                    if layout.and_then(|l| l.merge_at(r, probe_col)).is_none() {
                        add_cell_text(r, probe_col, None);
                    }
                }
            }

            for (col_slot_index, c_slot) in border_cols.iter().enumerate() {
                let col_idx = c_slot.index;
                let merge = layout.and_then(|l| l.merge_at(r, col_idx));

                let style = if merge.is_some() {
                    self.book.cell_style(self.sheet, r, col_idx)
                } else {
                    self.book.resolved_cell_style(self.sheet, r, col_idx)
                };
                let cell_borders = style.map_or_else(CellBorders::default, |s| s.borders);
                let borders = if let Some(m) = merge {
                    let anchor_borders = self
                        .book
                        .resolved_cell_style(self.sheet, m.first_row, m.first_col)
                        .map_or_else(CellBorders::default, |s| s.borders);
                    merged_cell_borders(m, r, col_idx, cell_borders, anchor_borders)
                } else {
                    cell_borders
                };
                if !borders.is_empty() {
                    workbook_borders.add_cell(row_slot_index, col_slot_index, borders);
                }

                // A merge has one text element and one hit target, built below.
                if merge.is_some() {
                    continue;
                }

                let cell_bounds = Bounds::new(
                    point(c_slot.pos, r_slot.pos),
                    size(c_slot.size, r_slot.size),
                );
                let in_view = row_in_view && columns_in_view.contains(&col_slot_index);
                if !in_view && !shift.is_some_and(|shift| shift.shows((r, col_idx), cell_bounds))
                    && !movement.as_ref().is_some_and(|motion| motion.shows((r, col_idx), cell_bounds)) {
                    continue;
                }
                if let Some(fill) = style.and_then(|s| s.fill) {
                    overlay.fills.push((cell_bounds, rgb(fill)));
                }
                if self.book.cell_comment(self.sheet, r, col_idx).is_some() {
                    overlay.comments.push(cell_bounds);
                    if in_view {
                        pointer_exclusions.push(comment_marker_bounds(cell_bounds));
                    }
                }
                if in_view {
                    if self.cell_link_enabled(r, col_idx) && self.held_link != Some(Target::Cell(self.sheet, r, col_idx)) {
                        pointer_exclusions.push(cell_bounds);
                    }
                    hit_cells.push(self.hit_cell(r, col_idx, cell_bounds));
                }

                add_cell_text(r, col_idx, None);
            }
        }
        overlay.borders = workbook_borders.strokes(&border_rows, &border_cols);

        // Render visible merged cells as single unified boxes.
        for &m in &visible_merges {
            let m_bounds = rect_of(m.first_row, m.first_col, m.last_row, m.last_col);
            if let Some(style) = self.book.resolved_cell_style(self.sheet, m.first_row, m.first_col)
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
                pointer_exclusions.push(comment_marker_bounds(m_bounds));
            }
            if self.cell_link_enabled(m.first_row, m.first_col) && self.held_link != Some(Target::Cell(self.sheet, m.first_row, m.first_col)) {
                pointer_exclusions.push(m_bounds);
            }
            if !m_bounds.intersect(&viewport).is_empty() {
                hit_cells.push(self.hit_cell(m.first_row, m.first_col, m_bounds));
            }
            add_cell_text(m.first_row, m.first_col, Some(m));
        }

        let mut inline_spills_right = false;
        // Inline editor positioned directly over the active cell/merge.
        let inline_editor = self.inline_input.as_ref().and_then(|_| {
            let Target::Cell(_, row, column) = self.selection? else {
                return None;
            };
            let cell_bounds = focused_rect?;
            let clip = pane_clip(row < fixed_rows, column < fixed_cols);
            let edit_span = if panes_frozen {
                size(clip.right(), clip.bottom())
            } else {
                span
            };
            let (edit_bounds, field) =
                self.inline_editor((row, column), cell_bounds, edit_span, accent, window, cx)?;
            inline_spills_right = edit_bounds.right() > cell_bounds.right();
            let outline = Bounds::new(
                cell_bounds.origin,
                size(cell_bounds.size.width, edit_bounds.size.height),
            );
            overlay.selection_rect = clamp_to_viewport(outline);
            if panes_frozen {
                Some(frozen::pane_text(clip, vec![field.into_any_element()]).into_any_element())
            } else {
                Some(field.into_any_element())
            }
        });

        // Keep the selection corner visible during horizontal overflow. Dragging to fill is
        // only available after editing ends.
        let can_fill = self.inline_input.is_none() && !self.format_painter;
        let handle_bounds = if can_fill {
            raw_selection_rect
        } else {
            overlay.selection_rect
        };
        let fill_handle_pos =
            (!self.busy
                && self.border_draw_mode.is_none()
                && ((can_fill && active_range.is_some_and(|range| range.can_drag() && !range.intersects_merge(layout)))
                    || inline_spills_right)
                && self.references.is_empty())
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
            let editor = self.editor.clone();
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
                    handle.cursor(CursorStyle::Crosshair)
                        .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                            if event.click_count >= 2 {
                                let _ = editor.update(cx, |view, cx| {
                                    view.fill_to_adjacent_data(copy_modifier(event.modifiers), w, cx);
                                });
                                cx.stop_propagation();
                                return;
                            }
                            grid.scroll.pointer.set(GridPointer::Fill {
                                origin: event.position,
                                target: None,
                            });
                            w.refresh();
                            cx.stop_propagation();
                        })
                })
                .child(div().relative().size(px(5.)).squircle(px(1.), selection_ink))
        });
        let fill_options = (!scroll.pointer.get().filling() && self.drag_cursor.is_none())
            .then_some(self.fill_options)
            .flatten()
            .filter(|options| self.range == Some(options.range()))
            .zip(fill_handle_pos)
            .and_then(|(options, corner)| {
                let button = px(24.);
                let margin = px(10.);
                let right = span.width - button - margin;
                let bottom = span.height - button - margin;
                if right <= px(0.) || bottom <= px(0.) {
                    return None;
                }
                let x = (corner.x + px(5.)).clamp(px(0.), right);
                let y = (corner.y + px(5.)).clamp(px(0.), bottom);
                Some(div().absolute()
                    .left(gutter + x).top(heading + y)
                    .w(button).h(button)
                    .block_mouse_except_scroll()
                    .child(options.button(self.editor.clone())))
            });
        let offset = point(gutter, heading);
        let copy_address = copy_preview.and_then(|(range, rect)| {
            copy_drag_address(range, rect, viewport, offset, window)
        });
        let table_handles = self.table_handles(active_range, viewport, offset, &rect_of);
        let modifiers = window.modifiers();
        let selection_edges = active_range
            .filter(|range| range.can_move_by_drag() && self.selection_handles && can_fill
                && self.border_draw_mode.is_none() && self.references.is_empty())
            .zip(raw_selection_rect)
            .into_iter()
            .flat_map(|(range, rect)| {
                outline_edges(rect).into_iter().filter_map(move |edge| {
                    let bounds = edge.intersect(&viewport);
                    (bounds.size.width > px(0.) && bounds.size.height > px(0.)).then(|| {
                        self.selection_edge(range, bounds, offset, modifiers)
                    })
                })
            })
            .collect::<Vec<_>>();
        let reference_handles = self.references.iter().zip(reference_rects).filter(|(reference, _)| !reference.passive)
            .flat_map(|(reference, rect)| self.reference_edges(reference, rect, viewport, offset))
            .collect::<Vec<_>>();

        let corner_editor = self.editor.clone();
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
            .bg(colors.bg)
            .border_b_1()
            .border_r_1()
            .border_color(colors.line)
            .when(!self.busy, |corner| {
                activate_grid_header(corner.cursor_pointer(), colors.ring, move |_, w, cx| {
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
                            window.paint_path(built, colors.muted);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );

        let sel_overlay_rect = overlay.selection_rect;
        let range_tint_rect = self.range.and(sel_overlay_rect).filter(|_| inline_editor.is_none());
        let sel_overlay_preview = overlay.fill_preview_rect;
        let copy_outline = self.copy_outline.map(|(range, started)| {
            (
                rect_of(range.first.0, range.first.1, range.last.0, range.last.1),
                started,
            )
        });
        let border_draw_layer = self.border_draw_mode.map(|mode| {
            let preview = scroll
                .border
                .get()
                .hover()
                .filter(|hit| hit.sheet == self.sheet)
                .and_then(|_| scroll.border_hit(self.sheet, layout, window.mouse_position()))
                .and_then(|hit| {
                    let start = scroll.border.get().start().unwrap_or(hit);
                    let (range, side) = start.stroke(hit, mode, layout);
                    let rect = rect_of(range.first.0, range.first.1, range.last.0, range.last.1);
                    clamp_to_viewport(rect).map(|rect| (rect, side))
                });
            let color = if mode == BorderDrawMode::Erase {
                Colors::new(false).danger
            } else {
                accent
            };
            self.border_draw_layer(gutter, heading, span, mode, preview, color)
        });
        let (worksheet_cursors, worksheet_cursor_badges) = {
            use desktop_shell::cursor::WorksheetPointer as Pointer;

            let viewport = Bounds::new(offset, span);
            let mut regions = Vec::new();
            if !self.busy && self.border_draw_mode.is_none() {
                if self.inline_input.is_none() && scroll.pointer.get().axis().is_none() {
                    #[cfg(not(target_os = "macos"))]
                    let moving_pointer = if copy_modifier(modifiers) { Pointer::Copy } else { Pointer::Move };
                    if self.drag_cursor.is_none() {
                        let pointer = if scroll.pointer.get().filling() {
                            if copy_modifier(modifiers) { Pointer::AlternateFill } else { Pointer::Fill }
                        } else {
                            Pointer::Select
                        };
                        regions.push((viewport, Some(pointer)));
                    }
                    #[cfg(not(target_os = "macos"))]
                    if scroll.pointer.get().transfer().is_some() {
                        regions.push((viewport, Some(moving_pointer)));
                    }
                    if let Some(rect) = raw_selection_rect.filter(|_| !selection_edges.is_empty() && scroll.pointer.get().transfer().is_none()) {
                        #[cfg(target_os = "macos")]
                        let pointer = None;
                        #[cfg(not(target_os = "macos"))]
                        let pointer = Some(moving_pointer);
                        regions.extend(outline_edges(rect).into_iter().map(|edge| {
                            (Bounds::new(edge.origin + offset, edge.size).intersect(&viewport), pointer)
                        }));
                    }
                    if self.drag_cursor.is_none() && !scroll.pointer.get().filling() {
                        regions.extend(pointer_exclusions.into_iter().map(|bounds| {
                            (Bounds::new(bounds.origin + offset, bounds.size).intersect(&viewport), None)
                        }));
                    }
                }
                let column_headers = Bounds::new(point(gutter, px(0.)), size(span.width, heading));
                let row_headers = Bounds::new(point(px(0.), heading), size(gutter, span.height));
                for column in visible_cols {
                    let bounds = Bounds::new(point(gutter + column.pos + px(3.), px(0.)),
                        size((column.size - px(6.)).max(px(0.)), heading)).intersect(&column_headers);
                    regions.push((bounds, Some(Pointer::SelectColumn)));
                }
                for row in visible_rows {
                    let bounds = Bounds::new(point(px(0.), heading + row.pos + px(2.)),
                        size(gutter, (row.size - px(5.)).max(px(0.)))).intersect(&row_headers);
                    regions.push((bounds, Some(Pointer::SelectRow)));
                }
                for (_, seam, hidden) in col_axis.resize_boundaries(visible_cols) {
                    if hidden {
                        let bounds = Bounds::new(point(gutter + seam - px(3.), px(0.)), size(px(6.), heading))
                            .intersect(&column_headers);
                        regions.push((bounds, Some(Pointer::UnhideColumn)));
                    }
                }
                for (_, seam, hidden) in row_axis.resize_boundaries(visible_rows) {
                    if hidden {
                        let bounds = Bounds::new(point(px(0.), heading + seam - px(3.)), size(gutter, px(5.)))
                            .intersect(&row_headers);
                        regions.push((bounds, Some(Pointer::UnhideRow)));
                    }
                }
                if can_fill && let Some(center) = fill_handle_pos {
                    let pointer = if copy_modifier(modifiers) { Pointer::AlternateFill } else { Pointer::Fill };
                    regions.push((Bounds::new(offset + center - point(px(4.), px(4.)), size(px(8.), px(8.))), Some(pointer)));
                }
            }
            if self.border_draw_mode.is_none() && !self.format_painter {
                let (hitboxes, badges) = desktop_shell::cursor::worksheet_layers(scroll.cursor.clone(), regions);
                (Some(hitboxes), badges)
            } else {
                (None, None)
            }
        };
        let paint_cursor = self.format_painter.then(|| {
            let targets = vec![Bounds::new(offset, span)];
            let tool = desktop_shell::cursor::TableTool::FormatPainter;
            #[cfg(target_os = "macos")]
            return desktop_shell::cursor::table_layer(tool, targets, scroll.cursor.clone());
            #[cfg(not(target_os = "macos"))]
            desktop_shell::cursor::table_layer(tool, targets)
        });
        let overlay = Rc::new(overlay);
        let background = overlay.clone();
        let worksheet_background = self.book.worksheet_background(self.sheet).map(|picture| {
            GridBackground {
                picture: picture.bytes.clone(),
                format: match picture.format {
                    skaf_sheets_engine::PictureFormat::Png => ImageFormat::Png,
                    skaf_sheets_engine::PictureFormat::Jpeg => ImageFormat::Jpeg,
                },
                size: (picture.size.0 as f32, picture.size.1 as f32),
                offset: (scroll.x.get() as f32, scroll.y.get() as f32),
                span,
                scale: scale as f32,
            }
        });
        let shift_layer = shift.map(|shift| shift.layer(overlay.clone(), moving_text, moving_spill, sheet_bg));
        let move_layer = movement.map(|motion| motion.layer(overlay.clone(), transfer_text, sheet_bg));
        let drawing_position = |(r, column), (x, y), (width, height)| {
            let origin = point(
                px(((col_axis.offset_of(column) - columns.offset_for(column)) * scale) as f32 + x * self.zoom / 100.),
                px(((row_axis.offset_of(r) - rows.offset_for(r)) * scale) as f32 + y * self.zoom / 100.),
            );
            let rect = Bounds::new(origin, size(px(width * self.zoom / 100.), px(height * self.zoom / 100.)));
            let clip = pane_clip(r < fixed_rows, column < fixed_cols);
            (clip, rect)
        };
        let worksheet_drawings = self.worksheet_drawings(&col_axis, &row_axis, drawing_position, sheet_fg.into());
        let worksheet_sparklines = self.book.worksheet_sparklines(self.sheet).iter().filter_map(|graph| {
            let (r, c) = graph.cell;
            let rect = rect_of(r, c, r, c);
            if rect.is_empty() || rect.intersect(&viewport).is_empty() { return None; }
            let data = self.book.sparkline_values(graph);
            let element = super::sheets::sparkline_tools::sparkline_element(graph.cell, graph.kind, graph.color(), data, rect);
            Some(element)
        });

        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(colors.bg)
            .text_xs()
            .text_color(colors.muted)
            .children(worksheet_cursors)
            .when(self.headings, |grid| grid.child(corner).child(col_header).child(row_header))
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
                    .children(worksheet_background)
                    // Layer 1: Gridlines, gaps for merges and text overflow, and cell fills
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, window, _| paint_grid_background(b, &background, &spill_bounds, sheet_bg, window),
                        )
                        .absolute()
                        .inset_0(),
                    )
                    // Layer 2: Interactive cell hit boxes
                    .children(hit_cells)
                    // Layer 3: Styled text & spillover layer
                    .children(text_elements)
                    .children(clipped_text.into_iter().enumerate().filter(|(_, text)| !text.is_empty())
                        .map(|(pane, text)| frozen::pane_text(pane_clip(pane >= 2, pane % 2 == 1), text)))
                    // Layer 4: Crisp workbook borders (including double accounting borders)
                    // and comment markers
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, window, _| paint_overlay(b, &overlay, window),
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .children(shift_layer)
                    .children(move_layer)
                    .children(formula_arrows),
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
                            move |b, _, window, cx| {
                                let cell_origin = b.origin + point(px(2.), px(2.));
                                let preview_ink = accent.opacity(DRAG_PREVIEW_OPACITY);
                                if let Some(rect) = solid_preview {
                                    paint_selection_overlay(
                                        cell_origin, Some(rect), true, None,
                                        preview_ink, window,
                                    );
                                }
                                if let Some((axis, rect)) = insert_preview {
                                    let rect = Bounds::new(cell_origin + rect.origin, rect.size);
                                    paint_insert_marker(rect, axis, preview_ink, window);
                                }
                                if let Some(rect) = range_tint_rect {
                                    paint_range_tint(cell_origin, rect, focused_rect, selection_ink, window);
                                }
                                paint_selection_overlay(
                                    cell_origin,
                                    sel_overlay_rect,
                                    !inline_spills_right,
                                    sel_overlay_preview,
                                    selection_ink,
                                    window,
                                );
                                let animate = !cx.reduce_motion();
                                let phase = |started| {
                                    let elapsed = cx.background_executor().now().saturating_duration_since(started);
                                    (elapsed.as_secs_f32() * 24.).rem_euclid(COPY_OUTLINE_PERIOD)
                                };
                                let mut needs_frame = false;
                                for &(rect, visible, color, started) in &reference_borders {
                                    let tint = Bounds::new(cell_origin + visible.origin, visible.size);
                                    window.paint_quad(gpui::fill(tint, color.opacity(RANGE_TINT_OPACITY)));
                                    if let Some(started) = started {
                                        let outline = Bounds::new(cell_origin + rect.origin, rect.size);
                                        let phase = if animate { phase(started) } else { 0. };
                                        needs_frame |= paint_marching_outline(outline, phase, color, window) && animate;
                                    } else {
                                        paint_selection_overlay(cell_origin, Some(visible), true, None, color, window);
                                    }
                                }
                                if let Some((rect, started)) = copy_outline {
                                    let rect = Bounds::new(cell_origin + rect.origin, rect.size);
                                    let phase = if animate { phase(started) } else { 0. };
                                    needs_frame |= paint_marching_outline(rect, phase, accent, window) && animate;
                                }
                                if needs_frame {
                                    window.request_animation_frame();
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .when(columns.divider() > px(0.) && columns.divider() < span.width, |frame| {
                frame.child(div().absolute().left(gutter + columns.divider() - px(1.))
                    .top_0().bottom_0().w(px(1.)).bg(colors.muted))
            })
            .when(rows.divider() > px(0.) && rows.divider() < span.height, |frame| {
                frame.child(div().absolute().top(heading + rows.divider() - px(1.))
                    .left_0().right_0().h(px(1.)).bg(colors.muted))
            })
            .children(selection_edges)
            .children(fill_handle)
            .children(copy_address)
            .children(fill_options)
            .children(table_handles)
            .child(
                div().absolute().left(gutter).top(heading).w(span.width).h(span.height)
                    .overflow_hidden()
                    .text_color(sheet_fg)
                    .children(worksheet_drawings)
                    .children(worksheet_sparklines)
                    .children(inline_editor),
            )
            .children(reference_handles)
            .children(border_draw_layer)
            .children(paint_cursor)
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
            .children(comment_card)
            .children(worksheet_cursor_badges)
    }

    fn selection_edge(
        &self,
        range: CellRange,
        bounds: Bounds<Pixels>,
        offset: Point<Pixels>,
        modifiers: Modifiers,
    ) -> impl IntoElement {
        let editor = self.editor.clone();
        let cursor = if copy_modifier(modifiers) {
            CursorStyle::DragCopy
        } else if self.grid.scroll.pointer.get().transfer().is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };
        div().absolute()
            .left(offset.x + bounds.left()).top(offset.y + bounds.top())
            .w(bounds.size.width).h(bounds.size.height)
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    let scroll = &view.sheets.grid.scroll;
                    if scroll.pointer.get().selecting_cells() || !view.allow_navigation(cx) {
                        return;
                    }
                    let scroll = &view.sheets.grid.scroll;
                    if let Some(cell) = scroll.cell_at(event.position) {
                        let anchor = (
                            cell.0.clamp(range.first.0, range.last.0),
                            cell.1.clamp(range.first.1, range.last.1),
                        );
                        scroll.pointer.set(GridPointer::Transfer(SelectionDrag {
                            source: range,
                            anchor,
                            pointer: event.position,
                            preview: TransferPreview::Captured,
                        }));
                        view.sheets.grid.focus(w, cx);
                        w.prevent_default();
                        cx.notify();
                    }
                });
                cx.stop_propagation();
            })
    }

    fn reference_edges(
        &self,
        reference: &ReferenceOverlay,
        rect: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        offset: Point<Pixels>,
    ) -> Vec<AnyElement> {
        let range = reference.range;
        let mut corners = [
            (rect.origin, range.first, range.last, CursorStyle::ResizeUpLeftDownRight),
            (rect.top_right(), (range.first.0, range.last.1), (range.last.0, range.first.1), CursorStyle::ResizeUpRightDownLeft),
            (rect.bottom_left(), (range.last.0, range.first.1), (range.first.0, range.last.1), CursorStyle::ResizeUpRightDownLeft),
            (rect.bottom_right(), range.last, range.first, CursorStyle::ResizeUpLeftDownRight),
        ];
        let count = match reference.kind {
            FormulaReferenceKind::Cells => 4,
            FormulaReferenceKind::Rows => {
                let x = viewport.right() - px(REFERENCE_HANDLE_SIZE / 2.);
                corners[0] = (point(x, rect.top()), range.first, range.last, CursorStyle::ResizeUpDown);
                corners[1] = (point(x, rect.bottom()), range.last, range.first, CursorStyle::ResizeUpDown);
                2
            }
            FormulaReferenceKind::Columns => {
                let y = viewport.top() + px(REFERENCE_HANDLE_SIZE / 2.);
                corners[0] = (point(rect.left(), y), range.first, range.last, CursorStyle::ResizeLeftRight);
                corners[1] = (point(rect.right(), y), range.last, range.first, CursorStyle::ResizeLeftRight);
                2
            }
        };
        let targets = outline_edges(rect).into_iter().enumerate()
            .filter(|(edge, _)| match reference.kind {
                FormulaReferenceKind::Cells => true,
                FormulaReferenceKind::Rows => *edge < 2,
                FormulaReferenceKind::Columns => *edge >= 2,
            })
            .map(|(edge, bounds)| (edge + 4, bounds.intersect(&viewport), CursorStyle::OpenHand, None))
            .chain(corners.into_iter().take(count).enumerate().filter_map(|(corner, (point, start, opposite, cursor))| {
                let bounds = reference_corner_bounds(point, viewport)?;
                Some((corner, bounds, cursor, Some((corner, start, opposite))))
            }));
        let color = reference_color(reference.color_index);
        let color_index = reference.color_index;
        targets.filter_map(|(target_index, bounds, cursor, corner)| {
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                return None;
            }
            let editor = self.editor.clone();
            let span = reference.span.clone().filter(|_| !self.busy && !self.reference_dragging);
            let selector = corner.map(|(index, _, _)| format!("sheet-reference-{color_index}-corner-{index}"));
            Some(div().id(("sheet-reference-target", color_index * 8 + target_index)).absolute()
                .left(offset.x + bounds.left()).top(offset.y + bounds.top())
                .w(bounds.size.width).h(bounds.size.height)
                .when_some(selector, |el, selector| el.debug_selector(move || selector.clone())
                    .squircle_frame(px(1.5), white(), color))
                .when_some(span, |el, span| el.block_mouse_except_scroll().cursor(cursor).on_mouse_down(MouseButton::Left, move |event, w, cx| {
                    let _ = editor.update(cx, |view, cx| {
                        let target = corner.map(|(_, start, opposite)| (start, opposite)).or_else(|| {
                            let pointer = view.sheets.grid.scroll.cell_at(event.position)?;
                            Some(((pointer.0.clamp(range.first.0, range.last.0),
                                pointer.1.clamp(range.first.1, range.last.1)), (0, 0)))
                        });
                        if let Some((start, opposite)) = target {
                            let active_cursor = if corner.is_some() { cursor } else { CursorStyle::ClosedHand };
                            view.drag_formula_reference(span.clone(), start, corner.map(|_| opposite), active_cursor, w, cx);
                        }
                    });
                    cx.stop_propagation();
                })).into_any_element())
        }).collect()
    }

    fn border_draw_layer(
        &self,
        gutter: Pixels,
        heading: Pixels,
        span: Size<Pixels>,
        mode: BorderDrawMode,
        preview: Option<(Bounds<Pixels>, Option<BorderSide>)>,
        color: Rgba,
    ) -> impl IntoElement {
        let sheet = self.sheet;
        let start_editor = self.editor.clone();
        let hover_editor = self.editor.clone();
        let finish_editor = self.editor.clone();
        let cancel_editor = self.editor.clone();
        let exit_editor = self.editor.clone();
        let tool = match mode {
            BorderDrawMode::Outline | BorderDrawMode::Grid => desktop_shell::cursor::TableTool::Draw,
            BorderDrawMode::Erase => desktop_shell::cursor::TableTool::Erase,
        };
        let targets = vec![Bounds::new(point(px(0.), px(0.)), span)];
        #[cfg(target_os = "macos")]
        let cursor = desktop_shell::cursor::table_layer(tool, targets, self.grid.scroll.cursor.clone());
        #[cfg(not(target_os = "macos"))]
        let cursor = desktop_shell::cursor::table_layer(tool, targets);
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
                        let border = &view.sheets.grid.scroll.border;
                        border.set(border.get().press(hit));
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
                    let border = &view.sheets.grid.scroll.border;
                    let previous = border.get();
                    if previous.hover() != hit {
                        border.set(previous.with_hover(hit));
                        cx.notify();
                    }
                });
            })
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(move |hovered, _, cx| {
                if !*hovered {
                    let _ = exit_editor.update(cx, |view, cx| {
                        let border = &view.sheets.grid.scroll.border;
                        let previous = border.get();
                        if previous.hover().is_some() {
                            border.set(previous.with_hover(None));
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
            .child(cursor)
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
        accent: Rgba,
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
                selection: accent.opacity(0.24).into(),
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
        (active_bg, active_fg): (Rgba, Rgba),
        active_range: Option<CellRange>,
        show_accent_bar: bool,
        col_axis: &AxisMetrics,
    ) -> Div {
        let colors = self.colors;
        let accent_bar = active_range
            .filter(|_| show_accent_bar)
            .and_then(|r| header_accent_span(visible_cols, r.first.1..=r.last.1));
        div()
            .debug_selector(|| "sheet-column-headers".into())
            .absolute()
            .left(gutter)
            .top_0()
            .w(width)
            .h(heading)
            .overflow_hidden()
            .bg(colors.bg)
            .children(visible_cols.iter().map(|slot| {
                let col_idx = slot.index;
                let selected =
                    active_range.is_some_and(|r| (r.first.1..=r.last.1).contains(&col_idx));
                let selected_column = selected
                    && active_range.is_some_and(|r| r.first.0 == 0 && r.last.0 + 1 == GRID_ROWS);
                let draw_bar = selected && show_accent_bar;
                let click_editor = self.editor.clone();
                let label = column_label(col_idx);
                let header = div()
                    .id(("sheet-col-header", col_idx as usize))
                    .debug_selector(move || format!("sheet-col-header-{col_idx}"))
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
                    .border_color(colors.line)
                    .text_size(px(11.))
                    .text_color(if selected { active_fg } else { colors.muted })
                    .when(selected, |el| el.bg(active_bg))
                    .when(!self.busy, |el| {
                        activate_grid_header(el, colors.ring, move |mouse_press, w, cx| {
                            let _ = click_editor.update(cx, |view, cx| {
                                view.select_grid_header(
                                    GridAxis::Column, col_idx, mouse_press, w, cx,
                                );
                            });
                        })
                    })
                    .child(
                        div()
                            .when(selected, |label| label.font_weight(FontWeight::SEMIBOLD))
                            .child(label),
                    );
                self.with_header_menu(header, GridAxis::Column, col_idx)
            }))
            .children(accent_bar.map(|(left, width)| {
                div()
                    .absolute()
                    .left(left)
                    .bottom_0()
                    .w(width)
                    .h(px(2.))
                    .bg(active_fg)
            }))
            .children(col_axis.resize_boundaries(visible_cols).map(|(index, seam, hidden)| {
                let bounds = Bounds::new(point(seam - px(3.), px(0.)), size(px(6.), heading));
                self.resize_header(GridAxis::Column, index, bounds, hidden, col_axis.size_of(index))
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row_headers(
        &self,
        visible_rows: &[VisibleSlot],
        gutter: Pixels,
        heading: Pixels,
        height: Pixels,
        (active_bg, active_fg): (Rgba, Rgba),
        active_range: Option<CellRange>,
        show_accent_bar: bool,
        row_axis: &AxisMetrics,
    ) -> Div {
        let colors = self.colors;
        let accent_bar = active_range
            .filter(|_| show_accent_bar)
            .and_then(|r| header_accent_span(visible_rows, r.first.0..=r.last.0));
        div()
            .debug_selector(|| "sheet-row-headers".into())
            .absolute()
            .left_0()
            .top(heading)
            .w(gutter)
            .h(height)
            .overflow_hidden()
            .bg(colors.bg)
            .children(visible_rows.iter().map(|slot| {
                let row_idx = slot.index;
                let selected =
                    active_range.is_some_and(|r| (r.first.0..=r.last.0).contains(&row_idx));
                let selected_row = selected
                    && active_range.is_some_and(|r| r.first.1 == 0 && r.last.1 + 1 == GRID_COLUMNS);
                let draw_bar = selected && show_accent_bar;
                let click_editor = self.editor.clone();
                let header = div()
                    .id(("sheet-row-header", row_idx as usize))
                    .debug_selector(move || format!("sheet-row-header-{row_idx}"))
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
                    .border_color(colors.line)
                    .text_size(px(11.))
                    .text_color(if selected { active_fg } else { colors.muted })
                    .when(selected, |el| el.bg(active_bg))
                    .when(!self.busy, |el| {
                        activate_grid_header(el, colors.ring, move |mouse_press, w, cx| {
                            let _ = click_editor.update(cx, |view, cx| {
                                view.select_grid_header(GridAxis::Row, row_idx, mouse_press, w, cx);
                            });
                        })
                    })
                    .child(
                        div()
                            .when(selected, |label| label.font_weight(FontWeight::SEMIBOLD))
                            .child((row_idx + 1).to_string()),
                    );
                self.with_header_menu(header, GridAxis::Row, row_idx)
            }))
            .children(accent_bar.map(|(top, height)| {
                div()
                    .absolute()
                    .top(top)
                    .right_0()
                    .w(px(2.))
                    .h(height)
                    .bg(active_fg)
            }))
            // A resize handle straddles a border and needs to sit above both headers.
            .children(row_axis.resize_boundaries(visible_rows).map(|(index, seam, hidden)| {
                let bounds = Bounds::new(point(px(0.), seam - px(3.)), size(gutter, px(5.)));
                self.resize_header(GridAxis::Row, index, bounds, hidden, row_axis.size_of(index))
            }))
    }

    fn resize_header(
        &self,
        axis: GridAxis,
        index: u32,
        bounds: Bounds<Pixels>,
        hidden: bool,
        start_size: f64,
    ) -> impl IntoElement {
        let resize_editor = self.editor.clone();
        let fit_editor = self.editor.clone();
        let sheet = self.sheet;
        let (id, cursor) = match (axis, hidden) {
            (GridAxis::Column, false) => ("sheet-col-resize", CursorStyle::ResizeLeftRight),
            (GridAxis::Column, true) => ("sheet-col-resize", CursorStyle::ResizeColumn),
            (GridAxis::Row, false) => ("sheet-row-resize", CursorStyle::ResizeUpDown),
            (GridAxis::Row, true) => ("sheet-row-resize", CursorStyle::ResizeRow),
        };
        div().id((id, index as usize))
            .absolute().left(bounds.left()).top(bounds.top()).w(bounds.size.width).h(bounds.size.height)
            .when(!self.busy, |handle| handle
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                    let position = match axis {
                        GridAxis::Column => event.position.x,
                        GridAxis::Row => event.position.y,
                    };
                    let drag = ResizeDrag::new(sheet, axis, index, position, start_size);
                    let _ = resize_editor.update(cx, |view, cx| view.start_grid_resize(drag, w, cx));
                    cx.stop_propagation();
                })
                .on_click(move |event, w, cx| {
                    if event.click_count() >= 2 {
                        let _ = fit_editor.update(cx, |view, cx| {
                            let pointer = &view.sheets.grid.scroll.pointer;
                            if pointer.get().axis().is_some() {
                                pointer.set(GridPointer::Idle);
                            }
                            match axis {
                                GridAxis::Column => view.auto_fit_column(sheet, index, cx),
                                GridAxis::Row => view.auto_fit_row(sheet, index, w, cx),
                            }
                        });
                        cx.stop_propagation();
                    }
                }))
    }

    fn display_cell(&self, row: u32, column: u32) -> Option<FormattedCell> {
        if self.show_formulas
            && let Some(formula) = self.book.cell(self.sheet, row, column).ok()?.formula
        {
            return Some(FormattedCell {
                text: format!("={}", formula.trim_start_matches('=')),
                kind: CellKind::Text,
                format_color: None,
                blank_fill_at: None,
            });
        }
        self.book.formatted_cell(self.sheet, row, column).ok().flatten()
    }

    fn hit_cell(
        &self,
        row: u32,
        column: u32,
        bounds: Bounds<Pixels>,
    ) -> AnyElement {
        let target = Target::Cell(self.sheet, row, column);
        let active = self.selection == Some(target);
        let range = self.range.filter(|range| range.contains((row, column)));
        let address = format!("{}{}", column_label(column), row + 1);
        let cell = self.display_cell(row, column);
        let label = match cell {
            Some(c) if !c.text.is_empty() => format!("{address}, {}", short_text(&c.text, 120)),
            _ => address.clone(),
        };
        let editor = self.editor.clone();
        let click_editor = self.editor.clone();
        let input_active = self.inline_input.is_some() && active;
        let link = self.cell_link_enabled(row, column);
        let has_comment = self.book.cell_comment(self.sheet, row, column).is_some();
        let marker_label = (!self.busy && !input_active && has_comment)
            .then(|| format!("Show comment on {address}"));
        let cursor = if self.drag_cursor.is_some() {
            self.drag_cursor
        } else if link && self.held_link != Some(target) && !self.grid.scroll.pointer.get().filling() {
            Some(CursorStyle::PointingHand)
        } else if !self.busy && !input_active {
            Some(CursorStyle::Crosshair)
        } else {
            None
        };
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
            .when(link && !has_comment, |cell| cell.aria_description("Contains a hyperlink"))
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .when_some(cursor, |cell, cursor| cell.cursor(cursor))
            .when(!self.busy && !input_active, |cell| {
                cell.on_mouse_down(MouseButton::Left, move |event, w, cx| {
                    let _ = editor.update(cx, |view, cx| {
                        if view.begin_formula_reference(target, event.modifiers.shift, w, cx) {
                            return;
                        }
                        view.dismiss_sheet_comment(w, cx);
                        let started = view.select_grid_cell(target, event.modifiers.shift, w, cx);
                        view.sheets.grid.scroll.pointer.set(if started {
                            GridPointer::SelectCells { link: None }
                        } else {
                            GridPointer::Idle
                        });
                        if started && link && !event.modifiers.shift && !copy_modifier(event.modifiers)
                            && event.click_count == 1
                        {
                            view.start_hyperlink_press(target, w, cx);
                        }
                    });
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

        let hover_editor = self.editor.clone();
        let marker_editor = self.editor.clone();
        cell.on_hover(move |hovered, w, cx| {
            let _ = hover_editor.update(cx, |view, cx| {
                view.hover_sheet_comment_cell(target, *hovered, w, cx);
            });
        })
        .child(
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
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    let _ =
                        marker_editor.update(cx, |view, cx| view.show_cell_comment(target, w, cx));
                }),
        )
        .into_any_element()
    }

    fn is_center_across_cell(&self, row: u32, column: u32, layout: Option<&SheetLayout>) -> bool {
        layout
            .and_then(|layout| layout.merge_at(row, column))
            .is_none()
            && self
                .book
                .resolved_cell_style(self.sheet, row, column)
                .is_some_and(|style| {
                    style.alignment.horizontal == HorizontalAlign::CenterContinuous
                })
    }

    fn is_empty_center_across_cell(&self, row: u32, column: u32, layout: Option<&SheetLayout>) -> bool {
        self.is_center_across_cell(row, column, layout)
            && self
                .book
                .cell(self.sheet, row, column)
                .is_ok_and(|cell| cell.value.is_none() && cell.formula.is_none())
    }

    // The label can still be visible when its cell is left of the normal overflow probe.
    fn center_across_anchor(
        &self,
        row: u32,
        column: u32,
        layout: Option<&SheetLayout>,
    ) -> Option<u32> {
        if !self.is_empty_center_across_cell(row, column, layout) {
            return None;
        }
        let anchor = self
            .book
            .occupied_cell_positions(self.sheet, row, row)
            .map(|(_, col)| col)
            .filter(|&col| col < column)
            .max()?;
        (anchor..column)
            .rev()
            .all(|col| self.is_center_across_cell(row, col, layout))
            .then_some(anchor)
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
        motion_padding: Pixels,
        layout: Option<&SheetLayout>,
        window: &Window,
    ) -> Option<CellText> {
        if self.inline_input.is_some() && self.selection == Some(Target::Cell(self.sheet, row, column))
        {
            return None;
        }
        let formatted = self.display_cell(row, column)?;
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

        if merge.is_none() && align == HorizontalAlign::CenterContinuous {
            let mut next = column + 1;
            while next < GRID_COLUMNS
                && self.is_empty_center_across_cell(row, next, layout)
            {
                end_col = next;
                next += 1;
            }
        }
        let center_continuous_span = merge.is_none() && end_col > start_col;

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
        if box_right <= -f64::from(f32::from(motion_padding))
            || box_left >= f64::from(f32::from(viewport_width + motion_padding))
        {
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
        #[cfg(test)]
        if center_continuous_span {
            container = container.debug_selector(move || format!("sheet-centered-text-{row}-{column}"));
        }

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

fn paint_gridlines(
    bounds: Bounds<Pixels>,
    overlay: &PaintOverlay,
    spill_bounds: &[Bounds<Pixels>],
    sheet_bg: Rgba,
    window: &mut Window,
) {
    if !overlay.gridlines {
        return;
    }
    for &x in &overlay.col_lines {
        let line = Bounds::new(
            point(bounds.origin.x + x - px(1.), bounds.origin.y),
            size(px(1.), bounds.size.height),
        );
        window.paint_quad(fill(line, overlay.grid_color));
    }
    paint_gridline_gaps(bounds.origin, &overlay.col_lines, spill_bounds, sheet_bg, window);
    for &y in &overlay.row_lines {
        let line = Bounds::new(
            point(bounds.origin.x, bounds.origin.y + y - px(1.)),
            size(bounds.size.width, px(1.)),
        );
        window.paint_quad(fill(line, overlay.grid_color));
    }
}

fn paint_grid_background(
    bounds: Bounds<Pixels>,
    overlay: &PaintOverlay,
    spill_bounds: &[Bounds<Pixels>],
    sheet_bg: Rgba,
    window: &mut Window,
) {
    paint_gridlines(bounds, overlay, spill_bounds, sheet_bg, window);
    paint_grid_formatting(bounds.origin, overlay, sheet_bg, window);
}

fn paint_grid_formatting(
    origin: Point<Pixels>,
    overlay: &PaintOverlay,
    sheet_bg: Rgba,
    window: &mut Window,
) {
    if overlay.gridlines {
        for gap in overlay.borders.iter().filter_map(|stroke| stroke.gridline_gap()) {
            window.paint_quad(fill(gap + origin, sheet_bg));
        }
    }
    // Erase gridlines inside merged cells before painting workbook fills.
    for &merge in &overlay.merges {
        let rect = Bounds::new(
            origin + merge.origin,
            size((merge.size.width - px(1.)).max(px(0.)), (merge.size.height - px(1.)).max(px(0.))),
        );
        window.paint_quad(fill(rect, sheet_bg));
    }
    for &(rect, color) in &overlay.fills {
        window.paint_quad(fill(rect + origin, color));
    }
}

fn paint_overlay(origin_bounds: Bounds<Pixels>, overlay: &PaintOverlay, window: &mut Window) {
    let ox = origin_bounds.origin.x;
    let oy = origin_bounds.origin.y;

    // 1. Workbook borders (drawn crisp over gridlines and fills).
    for &stroke in &overlay.borders {
        stroke.paint(origin_bounds.origin, overlay.default_border_color, window);
    }

    // 2. Top-right comment indicators.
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
            window.paint_path(built, overlay.comment_color);
        }
    }
}

fn paint_range_tint(
    origin: Point<Pixels>,
    range: Bounds<Pixels>,
    focused: Option<Bounds<Pixels>>,
    accent: Rgba,
    window: &mut Window,
) {
    let tint = accent.opacity(RANGE_TINT_OPACITY);
    let mut paint = |rect: Bounds<Pixels>| {
        if rect.size.width > px(0.) && rect.size.height > px(0.) {
            window.paint_quad(gpui::fill(
                Bounds::new(origin + rect.origin, rect.size),
                tint,
            ));
        }
    };
    // Leave the focused cell's existing fill visible, including any workbook formatting.
    let Some(focused) = focused
        .map(|cell| range.intersect(&cell))
        .filter(|cell| cell.size.width > px(0.) && cell.size.height > px(0.))
    else {
        paint(range);
        return;
    };
    for (start, end) in [
        (range.origin, point(range.right(), focused.top())),
        (point(range.left(), focused.bottom()), range.bottom_right()),
        (point(range.left(), focused.top()), focused.bottom_left()),
        (focused.top_right(), point(range.right(), focused.bottom())),
    ] {
        paint(Bounds::from_corners(start, end));
    }
}

/// Paint the selection border centered on the 1 px gridline / header seams
/// (`[x1 - 1.5 .. x2 + 0.5, y1 - 1.5 .. y2 + 0.5]`) so surrounding gridlines
/// align dead center with all four sides of the focus box.
fn paint_selection_overlay(
    cell_origin: Point<Pixels>,
    selection_rect: Option<Bounds<Pixels>>,
    paint_right_edge: bool,
    fill_preview_rect: Option<Bounds<Pixels>>,
    accent: Rgba,
    window: &mut Window,
) {
    let ox = cell_origin.x;
    let oy = cell_origin.y;
    if let Some(sel) = selection_rect {
        // Gridlines occupy [edge - 1 .. edge] (2 Retina px wide); center a 2 px (4 Retina px)
        // border symmetrically at [edge - 1.5 .. edge + 0.5] on all four sides.
        let left = ox + sel.left() - px(1.5);
        let top = oy + sel.top() - px(1.5);
        let right = ox + sel.right() + px(0.5);
        let bottom = oy + sel.bottom() + px(0.5);
        let width = (right - left).max(px(0.));
        let height = (bottom - top).max(px(0.));
        let stroke = px(2.).min(width / 2.).min(height / 2.);
        let side_height = height - 2. * stroke;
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
            Bounds::new(point(left, top + stroke), size(stroke, side_height)),
            accent,
        ));
        // Leave the right edge open where the draft continues into neighboring cells.
        if paint_right_edge {
            window.paint_quad(gpui::fill(
                Bounds::new(point(right - stroke, top + stroke), size(stroke, side_height)),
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

fn insert_marker_parts(rect: Bounds<Pixels>, axis: InsertAxis) -> [Bounds<Pixels>; 3] {
    let horizontal = matches!(axis, InsertAxis::Down);
    let length = if horizontal { rect.size.width } else { rect.size.height };
    let stroke = px(2.).min(length / 2.);
    let cap = px(10.);
    let part = |along, across, span, depth| {
        let (origin, size) = if horizontal {
            (point(along, across), size(span, depth))
        } else {
            (point(across, along), size(depth, span))
        };
        Bounds::new(rect.origin + origin, size)
    };
    [
        part(stroke, -stroke / 2., length - 2. * stroke, stroke),
        part(px(0.), -cap / 2., stroke, cap),
        part(length - stroke, -cap / 2., stroke, cap),
    ]
}

fn paint_insert_marker(rect: Bounds<Pixels>, axis: InsertAxis, accent: Rgba, window: &mut Window) {
    for part in insert_marker_parts(rect, axis) {
        window.paint_quad(gpui::fill(part, accent));
    }
}

fn paint_marching_outline(rect: Bounds<Pixels>, phase: f32, accent: Rgba, window: &mut Window) -> bool {
    let clip = window.content_mask().bounds;
    let outline = Bounds::from_corners(
        rect.origin - point(px(2.), px(2.)),
        rect.bottom_right() + point(px(1.), px(1.)),
    );
    let inner = outline.inset(px(1.));
    let stroke = px(3.)
        .min(outline.size.height / 2.)
        .min(outline.size.width / 2.);
    let left = outline.left();
    let top = outline.top();
    let right = outline.right();
    let bottom = outline.bottom();
    let mut painted = false;
    let horizontal = size(outline.size.width, stroke);
    let vertical = size(stroke, (outline.size.height - stroke * 2.).max(px(0.)));
    // The horizontal sides own the corners so the gaps stay inside the solid outer rim.
    for (edge, horizontal, phase) in [
        (Bounds::new(point(left, top), horizontal), true, phase),
        (
            Bounds::new(point(right - stroke, top + stroke), vertical),
            false,
            phase,
        ),
        (
            Bounds::new(point(left, bottom - stroke), horizontal),
            true,
            -phase,
        ),
        (
            Bounds::new(point(left, top + stroke), vertical),
            false,
            -phase,
        ),
    ] {
        if !edge.intersects(&clip) {
            continue;
        }
        let clipped_edge = edge.intersect(&clip);
        window.paint_quad(gpui::fill(clipped_edge, accent));
        let visible = clipped_edge.intersect(&inner);
        if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
            continue;
        }
        painted = true;
        window.paint_quad(gpui::fill(visible, rgb(SHEET_BACKGROUND)));
        let (origin, start, end) = if horizontal {
            (edge.left(), visible.left(), visible.right())
        } else {
            (edge.top(), visible.top(), visible.bottom())
        };
        // Start at the first visible dash while keeping the pattern anchored to the source range.
        let offset = f32::from(start - origin).rem_euclid(COPY_OUTLINE_PERIOD);
        let mut dash = start - px((offset - phase).rem_euclid(COPY_OUTLINE_PERIOD));
        while dash < end {
            let from = dash.max(start);
            let to = (dash + px(COPY_OUTLINE_DASH)).min(end);
            if from < to {
                let bounds = if horizontal {
                    Bounds::new(
                        point(from, visible.top()),
                        size(to - from, visible.size.height),
                    )
                } else {
                    Bounds::new(
                        point(visible.left(), from),
                        size(visible.size.width, to - from),
                    )
                };
                window.paint_quad(gpui::fill(bounds, accent));
            }
            dash += px(COPY_OUTLINE_PERIOD);
        }
    }
    painted
}

pub(super) fn border_dash_pattern(style: BorderStyle) -> &'static [f32] {
    match style {
        BorderStyle::Hair => &[1.0, 1.0],
        BorderStyle::Dotted => &[2.0, 2.0],
        BorderStyle::Dashed => &[3.0, 1.0],
        BorderStyle::MediumDashed => &[9.0, 3.0],
        BorderStyle::DashDot | BorderStyle::MediumDashDot => &[9.0, 3.0, 3.0, 3.0],
        BorderStyle::DashDotDot | BorderStyle::MediumDashDotDot => &[9.0, 3.0, 3.0, 3.0, 3.0, 3.0],
        BorderStyle::SlantDashDot => &[5.0, 1.0, 1.0, 1.0],
        BorderStyle::Thin | BorderStyle::Medium | BorderStyle::Thick | BorderStyle::Double => &[],
    }
}

pub(super) fn border_thickness(style: BorderStyle) -> f32 {
    match style {
        BorderStyle::Medium
        | BorderStyle::MediumDashed
        | BorderStyle::MediumDashDot
        | BorderStyle::MediumDashDotDot
        | BorderStyle::SlantDashDot => 2.,
        BorderStyle::Thick => 3.,
        _ => 1.,
    }
}

fn paint_border_preview(
    rect: Bounds<Pixels>,
    side: Option<BorderSide>,
    color: Rgba,
    window: &mut Window,
) {
    let Some(side) = side else {
        paint_dashed_rect(rect, color, window);
        return;
    };
    let width = px(border_thickness(BorderStyle::Medium));
    let (origin, size) = match side {
        BorderSide::Top => (rect.origin, size(rect.size.width, width)),
        BorderSide::Bottom => (
            point(rect.left(), rect.bottom() - width),
            size(rect.size.width, width),
        ),
        BorderSide::Left => (rect.origin, size(width, rect.size.height)),
        BorderSide::Right => (
            point(rect.right() - width, rect.top()),
            size(width, rect.size.height),
        ),
    };
    window.paint_quad(gpui::fill(Bounds::new(origin, size), color));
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
    use gpui::{Bounds, point, px, rgb, size};
    use skaf_sheets_engine::{BorderEdge, BorderStyle, CellBorders, CellMerge};
    use ui::theme::{ThemeValues, contrast_ratio};

    use super::{
        AxisEntry, AxisMetrics, BorderDrawMode, BorderSide, GridScroll, RANGE_TINT_OPACITY,
        SHEET_BACKGROUND, merged_cell_borders, selection_accent,
    };

    #[test]
    fn padded_view_keeps_the_neighbors_of_a_collapsed_boundary() {
        let axis = AxisMetrics {
            default_size: 20.,
            count: 6,
            entries: [0, 2, 3, 4]
                .into_iter()
                .enumerate()
                .map(|(i, index)| AxisEntry {
                    index,
                    size: 0.,
                    cum_delta: -20. * (i + 1) as f64,
                })
                .collect(),
        };

        assert_eq!(axis.index_at(0.), 1);
        let slots = axis.visible(20., 1., px(20.), px(2.));
        let indices: Vec<_> = slots.iter().map(|slot| (slot.index, slot.pos)).collect();
        assert_eq!(indices, [(1, px(-20.)), (5, px(0.))]);
    }

    #[test]
    fn selection_accent_keeps_the_theme_hue_visible_on_paper() {
        let light = ThemeValues {
            accent: 0x494d64,
            ..ThemeValues::base(false)
        };
        assert_eq!(selection_accent(light.colors(false)), rgb(light.accent));

        let dark = ThemeValues {
            accent: 0xcba6f7,
            ..ThemeValues::base(true)
        };
        let ink = selection_accent(dark.colors(true));
        assert!(ink.g < ink.r && ink.r < ink.b && ink.b < rgb(dark.accent).b);
        let tinted_paper = rgb(SHEET_BACKGROUND).blend(ink.alpha(RANGE_TINT_OPACITY));
        assert!(contrast_ratio(ink, tinted_paper) >= 3.);
    }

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
            start.stroke(start, BorderDrawMode::Outline, None).1,
            Some(BorderSide::Right),
        );
        assert_eq!(
            start.stroke(start, BorderDrawMode::Erase, None).1,
            Some(BorderSide::Right),
        );
        assert_eq!(start.stroke(start, BorderDrawMode::Grid, None).1, None);

        let end = scroll
            .border_hit(4, None, point(px(156.), px(136.)))
            .unwrap();
        let (range, side) = end.stroke(start, BorderDrawMode::Outline, None);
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

fn paint_formula_arrow(start: Point<Pixels>, end: Point<Pixels>, color: Rgba, w: &mut Window) {
    let delta = end - start;
    let (x, y) = (f32::from(delta.x), f32::from(delta.y));
    let length = x.hypot(y);
    if length < 2. { return; }
    let direction = point(px(x / length), px(y / length));
    let head = length.min(10.);
    let base = end - direction * head;
    let corner = point(-direction.y, direction.x) * (head * 0.44);
    let mut line = PathBuilder::stroke(px(1.6));
    line.move_to(start);
    line.line_to(base);
    if let Ok(path) = line.build() { w.paint_path(path, color); }
    let mut tip = PathBuilder::fill();
    tip.move_to(end);
    tip.line_to(base + corner);
    tip.line_to(base - corner);
    tip.close();
    if let Ok(path) = tip.build() { w.paint_path(path, color); }
}

#[derive(IntoElement)]
struct GridPicture {
    index: usize,
    format: ImageFormat,
    bytes: Arc<Vec<u8>>,
    rect: Bounds<Pixels>,
    angle: f32,
    linked: Option<linked_picture::Source>,
}

impl RenderOnce for GridPicture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (format, bytes) = self.linked
            .and_then(|source| linked_picture::preview(source, self.index, &self.bytes, window, cx))
            .map_or((self.format, self.bytes), |bytes| (ImageFormat::Png, bytes));
        if self.angle != 0. {
            use base64::{Engine as _, engine::general_purpose::STANDARD};
            use std::fmt::Write as _;
            use super::sheets::drawing_artwork::RotatedArtwork;
            let mime = match format {
                ImageFormat::Png => "image/png",
                _ => "image/jpeg",
            };
            return div().absolute().left(self.rect.left()).top(self.rect.top())
                .w(self.rect.size.width).h(self.rect.size.height)
                .debug_selector(move || format!("sheet-picture-{}", self.index))
                .child(RotatedArtwork {
                id: ("sheet-picture-rotation", self.index),
                rect: Bounds::new(Point::default(), self.rect.size),
                angle: self.angle,
                content_key: Arc::as_ptr(&bytes) as usize as u64,
                content: Box::new(move |svg, width, height| {
                    let _ = write!(svg, r#"<image width="{width}" height="{height}" preserveAspectRatio="none" xlink:href="data:{mime};base64,{}"/>"#, STANDARD.encode(bytes.as_slice()));
                }),
            }).into_any_element();
        }
        let key = Arc::as_ptr(&bytes) as usize as u64;
        let state = window.with_element_namespace(("sheet-picture", self.index), |window| {
            window.use_keyed_state(key, cx, |_, cx| {
                let image = Arc::new(Image::from_bytes(format, bytes.as_ref().clone()));
                image.claim_asset(cx);
                cx.on_release(|(_, image): &mut (Arc<Vec<u8>>, Arc<Image>), cx| image.clone().release_asset(cx)).detach();
                (bytes, image)
            })
        });
        img(state.read(cx).1.clone())
            .debug_selector(move || format!("sheet-picture-{}", self.index))
            .absolute().left(self.rect.left()).top(self.rect.top())
            .w(self.rect.size.width).h(self.rect.size.height).object_fit(ObjectFit::Fill).into_any_element()
    }
}

#[derive(IntoElement)]
struct GridBackground {
    picture: Arc<Vec<u8>>,
    format: ImageFormat,
    size: (f32, f32),
    offset: (f32, f32),
    span: Size<Pixels>,
    scale: f32,
}

impl RenderOnce for GridBackground {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = Arc::as_ptr(&self.picture) as usize as u64;
        let image = window.with_element_namespace("sheet-background", |window| {
            window.use_keyed_state(key, cx, |_, cx| {
                let image = Arc::new(Image::from_bytes(self.format, self.picture.as_ref().clone()));
                image.claim_asset(cx);
                cx.on_release(|(_, image): &mut (Arc<Vec<u8>>, Arc<Image>), cx| image.clone().release_asset(cx)).detach();
                (self.picture, image)
            })
        });
        let image = image.read(cx).1.clone();
        let scale = self.scale.max(36. / self.size.0.min(self.size.1));
        let (width, height) = (self.size.0 * scale, self.size.1 * scale);
        let (x, y) = (-(self.offset.0 * self.scale).rem_euclid(width), -(self.offset.1 * self.scale).rem_euclid(height));
        let columns = (((f32::from(self.span.width) - x) / width).ceil() as usize).min(96);
        let rows = (((f32::from(self.span.height) - y) / height).ceil() as usize).min(64);
        div().absolute().inset_0().overflow_hidden().debug_selector(|| "sheet-background-image".into())
            .children((0..rows).flat_map(|row| {
                let image = image.clone();
                (0..columns).map(move |column| img(image.clone()).absolute()
                    .left(px(x + width * column as f32)).top(px(y + height * row as f32))
                    .w(px(width)).h(px(height)).object_fit(ObjectFit::Fill))
            }))
    }
}
