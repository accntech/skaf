//! Range selection, spreadsheet clipboard exchange, and atomic edits.
use std::{cell::Cell, collections::BTreeMap, rc::Rc, time::Instant};

use anyhow::{Result, ensure};
use gpui::{
    App, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, PromptButton,
    PromptLevel, Styled, WeakEntity, Window, px,
};
use gpui_component::{WindowExt as _, menu::{DropdownMenu as _, PopupMenuItem}};
use serde::{Deserialize, Serialize};
use skaf_sheets_engine::{
    AutofillMode, AutofillValue, CellEdit, CellMerge, CellState, CellStyle, CellValue, ClipboardComment, ClipboardTable, MergeMode,
    SheetLayout, ValidationRule, WorkbookSession, translate_formula,
};

use crate::{
    OfficeView,
    document::{CellKind, DraftValue, Edits, GRID_COLUMNS, GRID_ROWS, Target, column_label},
    history::Entry,
    render::{SheetMotion, SheetRepeat, SheetShift, SheetTool, grid::SheetMove},
};

mod advanced_filter;
pub(super) mod cell_paste;
mod native_clipboard;
pub(super) mod data_tools;
mod flash_fill;
mod subtotal;
mod text_queries;
mod validation;
mod import_text;

pub(super) const MAX_CELLS: usize = 16_384;
const MAX_CLIPBOARD_BYTES: usize = 8 << 20;
const MAX_CLIPBOARD_METADATA_BYTES: usize = 24 << 20;
const SHEET_CLIPBOARD_FORMAT: &str = "skaf-sheet-clipboard-v1";

pub(super) type Position = (u32, u32);

pub(super) struct CopyOutline {
    pub(super) sheet: String,
    pub(super) range: CellRange,
    pub(super) started: Instant,
    cut: Option<(u64, ClipboardItem, CellRange)>,
}

#[derive(Serialize, Deserialize)]
struct CopiedCells {
    format: String,
    #[serde(default)]
    origin: Option<Position>,
    columns: u32,
    cells: Vec<CopiedCell>,
    #[serde(default)]
    widths: Vec<f64>,
}

#[derive(Serialize, Deserialize)]
struct CopiedCell {
    value: DraftValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    formula: Option<String>,
    style: CellStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comment: Option<ClipboardComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    validation: Option<ValidationRule>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PasteMode {
    #[default]
    All,
    Values,
    Formulas,
    Formats,
    WithoutBorders,
    ValuesAndSourceFormatting,
    ValuesAndNumberFormats,
    FormulasAndNumberFormats,
    Comments,
    Validation,
    ColumnWidths,
    KeepSourceColumnWidths,
    Links,
}

impl PasteMode {
    const OPTIONS: [(Self, &'static str); 11] = [
        (Self::All, "All"),
        (Self::Values, "Values"),
        (Self::Formulas, "Formulas"),
        (Self::Formats, "Formats"),
        (Self::WithoutBorders, "All except borders"),
        (Self::ValuesAndNumberFormats, "Values and number formats"),
        (Self::FormulasAndNumberFormats, "Formulas and number formats"),
        (Self::Comments, "Comments and notes"),
        (Self::Validation, "Validation"),
        (Self::ColumnWidths, "Column widths"),
        (Self::Links, "Paste link"),
    ];

    fn writes_formulas(self) -> bool {
        matches!(self, Self::All | Self::Formulas | Self::WithoutBorders | Self::FormulasAndNumberFormats)
    }

    fn metadata_only(self) -> bool {
        matches!(
            self,
            Self::Comments | Self::Validation | Self::ColumnWidths | Self::KeepSourceColumnWidths | Self::Links
        )
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PasteOperation {
    #[default]
    None,
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl PasteOperation {
    const OPTIONS: [(Self, &'static str); 5] = [
        (Self::None, "None"),
        (Self::Add, "Add"),
        (Self::Subtract, "Subtract"),
        (Self::Multiply, "Multiply"),
        (Self::Divide, "Divide"),
    ];

    fn combine(self, destination: DraftValue, source: DraftValue) -> DraftValue {
        let right = match &source {
            DraftValue::Blank => 0.,
            DraftValue::Number(value) => *value,
            _ => return source,
        };
        let left = match &destination {
            DraftValue::Blank => 0.,
            DraftValue::Number(value) => *value,
            DraftValue::Text(text) => match text.trim().parse::<f64>() {
                Ok(value) if value.is_finite() => value,
                _ => return destination,
            },
            DraftValue::Formula(formula) => {
                let operator = match self {
                    Self::Add => '+',
                    Self::Subtract => '-',
                    Self::Multiply => '*',
                    Self::Divide => '/',
                    Self::None => return source,
                };
                return DraftValue::Formula(format!("({}){operator}({right})", formula.trim_start_matches('=')));
            }
            _ => return destination,
        };
        let value = match self {
            Self::None => return source,
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide if right == 0. => return DraftValue::Formula("1/0".into()),
            Self::Divide => left / right,
        };
        if value.is_finite() {
            DraftValue::Number(value)
        } else {
            DraftValue::Formula("#NUM!".into())
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PasteSettings {
    mode: PasteMode,
    operation: PasteOperation,
    transpose: bool,
    skip_blanks: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum FillDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InsertAxis {
    Down,
    Right,
}

impl InsertAxis {
    // Use (distance along the shift, lane) so the same plan handles rows and columns.
    pub(super) fn coordinates(self, (first, second): Position) -> Position {
        match self {
            Self::Down => (first, second),
            Self::Right => (second, first),
        }
    }

    pub(super) fn shifted_cell(
        self,
        source: CellRange,
        destination: CellRange,
        copy: bool,
        position: Position,
    ) -> Position {
        let (source_start, source_first_lane) = self.coordinates(source.first);
        let (source_end, source_last_lane) = self.coordinates(source.last);
        let (insert_at, target_first_lane) = self.coordinates(destination.first);
        let (_, target_last_lane) = self.coordinates(destination.last);
        let (mut offset, lane) = self.coordinates(position);
        let length = source_end - source_start + 1;
        if !copy && (source_first_lane..=source_last_lane).contains(&lane) && offset > source_end {
            offset -= length;
        }
        if (target_first_lane..=target_last_lane).contains(&lane) && offset >= insert_at {
            offset += length;
        }
        self.coordinates((offset, lane))
    }
}

impl FillDirection {
    pub(super) fn fits(self, range: CellRange) -> bool {
        match self {
            Self::Up | Self::Down => range.first.0 < range.last.0,
            Self::Left | Self::Right => range.first.1 < range.last.1,
        }
    }

    fn source_band(self, range: CellRange) -> CellRange {
        match self {
            Self::Up => CellRange::new((range.last.0, range.first.1), range.last),
            Self::Down => CellRange::new(range.first, (range.first.0, range.last.1)),
            Self::Left => CellRange::new((range.first.0, range.last.1), range.last),
            Self::Right => CellRange::new(range.first, (range.last.0, range.first.1)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CellRange {
    pub(crate) first: Position,
    pub(crate) last: Position,
}

impl CellRange {
    pub(super) fn new(anchor: Position, end: Position) -> Self {
        Self {
            first: (anchor.0.min(end.0), anchor.1.min(end.1)),
            last: (anchor.0.max(end.0), anchor.1.max(end.1)),
        }
    }

    pub(super) fn dimensions(self) -> (u32, u32) {
        (
            self.last.0 - self.first.0 + 1,
            self.last.1 - self.first.1 + 1,
        )
    }

    pub(super) fn whole_columns(self) -> bool {
        let (rows, columns) = self.dimensions();
        rows == GRID_ROWS && columns < GRID_COLUMNS
    }

    pub(super) fn whole_rows(self) -> bool {
        let (rows, columns) = self.dimensions();
        columns == GRID_COLUMNS && rows < GRID_ROWS
    }

    fn bounded(self) -> Result<()> {
        let (rows, columns) = self.dimensions();
        ensure!(
            u64::from(rows) * u64::from(columns) <= MAX_CELLS as u64,
            "Choose a range with at most {MAX_CELLS} cells.",
        );
        Ok(())
    }

    pub(super) fn can_drag(self) -> bool {
        self.bounded().is_ok()
    }

    pub(super) fn can_move_by_drag(self) -> bool {
        self.can_drag() || self.whole_rows() || self.whole_columns()
    }

    fn expand_full_axes(self, selection: Self) -> Self {
        if selection.whole_columns() {
            Self::new((0, self.first.1), (GRID_ROWS - 1, self.last.1))
        } else if selection.whole_rows() {
            Self::new((self.first.0, 0), (self.last.0, GRID_COLUMNS - 1))
        } else {
            self
        }
    }

    pub(super) fn dragged_from(self, anchor: Position, pointer: Position) -> Self {
        let (rows, columns) = self.dimensions();
        let start = |first: u32, anchor: u32, pointer: u32, limit: u32| {
            (i64::from(first) + i64::from(pointer) - i64::from(anchor))
                .clamp(0, i64::from(limit)) as u32
        };
        let row = start(self.first.0, anchor.0, pointer.0, GRID_ROWS - rows);
        let column = start(self.first.1, anchor.1, pointer.1, GRID_COLUMNS - columns);
        Self::new((row, column), (row + rows - 1, column + columns - 1))
    }

    pub(super) fn contains(self, (row, column): Position) -> bool {
        (self.first.0..=self.last.0).contains(&row)
            && (self.first.1..=self.last.1).contains(&column)
    }

    pub(super) fn merge(self) -> CellMerge {
        CellMerge {
            first_row: self.first.0,
            first_col: self.first.1,
            last_row: self.last.0,
            last_col: self.last.1,
        }
    }

    pub(super) fn overlaps_merge(self, merge: &CellMerge) -> bool {
        self.first.0 <= merge.last_row && merge.first_row <= self.last.0
            && self.first.1 <= merge.last_col && merge.first_col <= self.last.1
    }

    pub(super) fn intersects_merge(self, layout: Option<&SheetLayout>) -> bool {
        layout.is_some_and(|layout| layout.merges.iter().any(|merge| self.overlaps_merge(merge)))
    }

    pub(super) fn including_merges(mut self, layout: Option<&SheetLayout>) -> Self {
        let Some(layout) = layout else { return self };
        loop {
            let previous = self;
            for merge in &layout.merges {
                if self.overlaps_merge(merge) {
                    self.first.0 = self.first.0.min(merge.first_row);
                    self.first.1 = self.first.1.min(merge.first_col);
                    self.last.0 = self.last.0.max(merge.last_row);
                    self.last.1 = self.last.1.max(merge.last_col);
                }
            }
            if self == previous {
                return self;
            }
        }
    }
}

impl OfficeView {
    pub(crate) fn selected_range(&self) -> Option<CellRange> {
        if self.has_selected_drawing() {
            return None;
        }
        let Target::Cell(_, row, column) = self.selection? else {
            return None;
        };
        let anchor = (row, column);
        Some(CellRange::new(
            anchor,
            self.sheets.grid.selection_end().unwrap_or(anchor),
        ))
    }

    pub(super) fn selected_merge(&self) -> Option<CellMerge> {
        let range = self.selected_range()?;
        let layout = self.workbook_session()?.sheet_layout(self.index)?;
        let merge = layout.merge_at(range.first.0, range.first.1)?;
        (range.first == (merge.first_row, merge.first_col)
            && (range.first == range.last || range.last == (merge.last_row, merge.last_col)))
            .then_some(merge)
    }

    pub(super) fn edit_cell_merges(&mut self, mode: Option<MergeMode>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        let (Some(range), Some(mut book)) = (self.selected_range(), self.workbook_session().cloned()) else {
            return;
        };
        let sheet = self.index;
        let sheets = self.grouped_worksheet_targets();
        self.sheets.grid.focus(w, cx);
        self.run(w, cx, move || {
            for sheet in sheets {
                match mode {
                    Some(mode) => book.merge_cells(sheet, range.merge(), mode)?,
                    None => book.unmerge_selection(sheet, range.merge())?,
                }
            }
            Ok(book)
        }, move |view, book, w, cx| {
            if let Some(opened) = &mut view.opened {
                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                let weight = previous.snapshot_weight();
                view.history.apply(previous, weight);
                view.record_sheet_repeat_for_range(SheetRepeat::Merge(mode), range);
                view.select(Target::Cell(sheet, range.first.0, range.first.1), w, cx);
                if mode == Some(MergeMode::Across) || mode.is_none() && range.first != range.last {
                    view.sheets.grid.set_selection_end(Some(range.last));
                }
                view.refresh_sheet_results(w, cx);
            }
        });
    }

    pub(super) fn auto_sum(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let range = self.trim_full_axis_range(range, false);
        match grouped_auto_sum_edits(book, &self.grouped_worksheet_targets(), range) {
            Ok((edits, selection)) => self.apply_cell_batch(
                edits, Vec::new(), selection, Some(SheetRepeat::Tool(SheetTool::AutoSum)), w, cx,
            ),
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(super) fn validate_auto_sum(&self, range: CellRange) -> Result<()> {
        let book = self.workbook_session().ok_or_else(|| anyhow::anyhow!("Open a worksheet first."))?;
        grouped_auto_sum_edits(book, &self.grouped_worksheet_targets(), self.trim_full_axis_range(range, false)).map(|_| ())
    }

    pub(crate) fn copy_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.copy_grid_cells(false, w, cx);
    }

    pub(super) fn cut_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        if self.grouped_worksheet_targets().len() != 1 {
            self.set_sheet_error(anyhow::anyhow!("Ungroup the sheets before cutting cells."), cx);
            return;
        }
        self.copy_grid_cells(true, w, cx);
    }

    fn copy_grid_cells(&mut self, cut: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let clipboard_range = self.trim_full_axis_range(range, true);
        let widths = |column| self.sheets.grid.copied_column_width(self.index, column);
        match copy_range_with_widths(book, self.index, clipboard_range, widths) {
            Ok(item) => {
                let html = if native_clipboard::supports_html(cx) {
                    book.clipboard_html(self.index, clipboard_range.merge(), widths)
                } else {
                    None
                };
                let name = book.sheet_names()[self.index].clone();
                let outline_range = if range.first == range.last {
                    book.sheet_layout(self.index)
                        .and_then(|layout| layout.merge_at(range.first.0, range.first.1))
                        .map_or(range, |merge| {
                            CellRange::new(
                                (merge.first_row, merge.first_col),
                                (merge.last_row, merge.last_col),
                            )
                        })
                } else {
                    range
                };
                self.sheets.copy_outline = Some(CopyOutline {
                    sheet: name.clone(),
                    range: outline_range,
                    started: cx.background_executor().now(),
                    cut: cut.then(|| (self.history.revision(), item.clone(), clipboard_range)),
                });
                self.record_clipboard_origin(item.clone(), name, clipboard_range, cut, w, cx);
                native_clipboard::write(cx, item, html.as_deref());
                cx.notify();
            }
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(crate) fn paste_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) || !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let Some(item) = native_clipboard::read(cx) else {
            return;
        };
        if let Some(outline) = &self.sheets.copy_outline
            && let Some((revision, cut_item, source)) = &outline.cut
            && *revision == self.history.revision()
            && item == *cut_item
        {
            let source = *source;
            let source_sheet = self.workbook_session().and_then(|book| {
                book.sheet_names().iter().position(|name| *name == outline.sheet)
            });
            let Some(source_sheet) = source_sheet else { return };
            let (height, width) = source.dimensions();
            match paste_end(range.first, height, width) {
                Ok(last) if source_sheet != self.index => {
                    let destination = CellRange::new(range.first, last);
                    self.paste_cut_between_sheets(source_sheet, source, destination, w, cx);
                }
                Ok(last) if source.first != range.first => {
                    self.apply_selection_transfer(source, CellRange::new(range.first, last), false, None, w, cx);
                }
                Ok(_) => {
                    self.sheets.copy_outline = None;
                    cx.notify();
                }
                Err(error) => self.set_sheet_error(error, cx),
            }
            return;
        }
        if let Some(origin) = self.clipboard_origin(&item, cx)
            && origin.cut && origin.editor.entity_id() != cx.entity_id()
            && self.paste_cut_between_workbooks(origin, &item, range.first, w, cx)
        {
            return;
        }
        self.paste_clipboard_at(item, range, None, w, cx);
    }

    fn paste_cut_between_workbooks(
        &mut self,
        origin: super::workbooks::ClipboardOrigin,
        item: &ClipboardItem,
        start: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = origin.editor.upgrade() else { return false; };
        let source = editor.read(cx);
        let item = item.clone();
        let valid = move |view: &Self, cx: &App| {
            !view.busy() && !view.draft_changed(cx)
                && view.sheets.copy_outline.as_ref().and_then(|outline| outline.cut.as_ref())
                    .is_some_and(|(revision, clipboard, _)| {
                        *revision == origin.revision && *revision == view.history.revision() && *clipboard == item
                    })
        };
        if !valid(source, cx) {
            return false;
        }
        if self.grouped_worksheet_targets().len() != 1 {
            self.set_sheet_error(anyhow::anyhow!("Ungroup the sheets before pasting cut cells."), cx);
            return true;
        }
        let (Some(mut from), Some(mut to)) = (source.workbook_session().cloned(), self.workbook_session().cloned()) else {
            return false;
        };
        let Some(source_sheet) = from.sheet_names().iter().position(|name| *name == origin.sheet) else {
            return false;
        };
        let target_sheet = self.index;
        let (height, width) = origin.range.dimensions();
        let destination = match paste_end(start, height, width) {
            Ok(end) => CellRange::new(start, end),
            Err(error) => {
                self.set_sheet_error(error, cx);
                return true;
            }
        };
        let source_range = origin.range;
        let source_path = origin.path;
        let target_path = self.tab_path().map(ToOwned::to_owned);
        self.run(w, cx, move || {
            from.move_cells_to_workbook(source_sheet, source_range.merge(), source_path.as_deref(), &mut to, target_sheet, destination.first, target_path.as_deref())?;
            Ok((from, to))
        }, move |destination_view, (from, to), w, cx| {
            let apply_source = |source: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
                if !valid(source, cx) {
                    return false;
                }
                let Some(opened) = &mut source.opened else { return false; };
                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(from));
                let weight = previous.snapshot_weight();
                source.history.apply(previous, weight);
                source.sheets.copy_outline = None;
                source.refresh_input(w, cx);
                source.refresh_sheet_results(w, cx);
                cx.notify();
                true
            };
            let applied = if origin.window.window_id() == w.window_handle().window_id() {
                editor.update(cx, |source, cx| apply_source(source, w, cx))
            } else {
                origin.window.update(cx, |_, source_window, cx| {
                    editor.update(cx, |source, cx| apply_source(source, source_window, cx))
                }).unwrap_or(false)
            };
            if applied {
                destination_view.install_clipboard_result(to, target_sheet, destination, w, cx);
            } else {
                destination_view.set_sheet_error(anyhow::anyhow!("The cut cells changed before Paste completed."), cx);
            }
        });
        true
    }

    fn paste_cut_between_sheets(
        &mut self,
        source_sheet: usize,
        source: CellRange,
        destination: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination_sheet = self.index;
        let Some(mut book) = self.workbook_session().cloned() else { return };
        self.run(w, cx, move || {
            apply_cross_sheet_cut(&mut book, source_sheet, destination_sheet, source, destination)?;
            Ok(book)
        }, move |view, book, w, cx| {
            if let Some(opened) = &mut view.opened {
                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                let weight = previous.snapshot_weight();
                view.history.apply(previous, weight);
                view.sheets.copy_outline = None;
                view.refresh_input(w, cx);
                view.go_to_range(
                    (destination_sheet, destination.first.0, destination.first.1),
                    (destination_sheet, destination.last.0, destination.last.1),
                    w,
                    cx,
                );
                view.refresh_sheet_results(w, cx);
            }
        });
    }

    pub(super) fn paste_clipboard_at(
        &mut self,
        item: ClipboardItem,
        range: CellRange,
        settings: Option<PasteSettings>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(settings) = settings.filter(|settings| settings.mode.metadata_only()) {
            if let Some(copied) = CopiedCells::from_clipboard(&item) {
                self.paste_metadata(item, copied, settings, range.first, w, cx);
            }
            return;
        }
        let Some(book) = self.workbook_session() else { return };
        let result = if let Some(settings) = settings {
            let has_destination_settings = settings.operation != PasteOperation::None
                || matches!(settings.mode, PasteMode::WithoutBorders | PasteMode::ValuesAndNumberFormats | PasteMode::FormulasAndNumberFormats);
            if has_destination_settings && self.grouped_worksheet_targets().len() != 1 {
                self.set_sheet_error(anyhow::anyhow!("Ungroup the sheets before applying these paste options."), cx);
                return;
            }
            if let Some(copied) = CopiedCells::from_clipboard(&item) {
                copied.paste_with_options(range.first, settings, book, self.index)
            } else if let Some(text) = item.text() {
                paste_text_with_options(range.first, &text, settings, book, self.index)
                    .map(|(edits, last)| (edits, last, Vec::new()))
            } else {
                return;
            }
        } else if let Some(copied) = CopiedCells::from_clipboard(&item) {
            copied.paste_at(range.first)
        } else if let Some((html, rtf)) = native_clipboard::table_formats(&item) {
            self.paste_rich_table(item, range, html, rtf, w, cx);
            return;
        } else if let Some(text) = item.text() {
            parse_tsv(&text)
                .and_then(|rows| paste_edits(range.first, rows))
                .map(|(edits, last)| (edits, last, Vec::new()))
        } else {
            return;
        };
        match result {
            Ok((edits, last, styles)) => {
                self.sheets.copy_outline = None;
                self.apply_cell_batch(edits, styles, CellRange::new(range.first, last), Some(SheetRepeat::Paste(item, settings)), w, cx);
            }
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    fn paste_rich_table(
        &mut self,
        item: ClipboardItem,
        range: CellRange,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else { return; };
        let sheet = self.index;
        let sheets = self.grouped_worksheet_targets();
        let start = range.first;
        let resize_sheets = sheets.clone();
        self.run(w, cx, move || {
            let Some(table) = ClipboardTable::read(html.as_deref(), rtf.as_deref()) else {
                return Ok(None);
            };
            let (rows, columns) = table.dimensions();
            let last = paste_end(start, rows, columns)?;
            book.paste_clipboard_table(&sheets, start, &table)?;
            Ok(Some((book, CellRange::new(start, last))))
        }, move |view, result, w, cx| {
            let Some((book, destination)) = result else {
                if let Some(text) = item.text().filter(|text| !text.is_empty()) {
                    view.paste_clipboard_at(ClipboardItem::new_string(text), range, None, w, cx);
                }
                return;
            };
            for sheet in resize_sheets {
                view.sheets.grid.clear_column_width_overrides(sheet, destination.first.1..=destination.last.1);
                view.sheets.grid.clear_row_height_overrides(sheet, destination.first.0..=destination.last.0);
            }
            view.install_clipboard_result(book, sheet, destination, w, cx);
            view.record_sheet_repeat(SheetRepeat::Paste(item, None));
        });
    }

    fn paste_metadata(
        &mut self,
        item: ClipboardItem,
        copied: CopiedCells,
        settings: PasteSettings,
        start: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else { return };
        let writes_widths = matches!(settings.mode, PasteMode::ColumnWidths | PasteMode::KeepSourceColumnWidths);
        let (rows, cols) = copied.paste_dimensions(settings.transpose && !writes_widths);
        let last = match paste_end(start, rows, cols) {
            Ok(last) => last,
            Err(error) => {
                self.set_sheet_error(error, cx);
                return;
            }
        };
        let sheets = self.grouped_worksheet_targets();
        let width_targets = writes_widths.then(|| sheets.clone());
        let active_sheet = self.index;
        let origin = self.clipboard_origin(&item, cx);
        let local = origin.as_ref().is_some_and(|origin| origin.editor.entity_id() == cx.entity_id());
        let origin_name = origin.as_ref().map(|origin| origin.sheet.clone());
        let origin_path = origin.and_then(|origin| origin.path);
        self.run(w, cx, move || {
            match settings.mode {
                PasteMode::Comments => {
                    let entries = copied.cells.iter().enumerate().filter_map(|(i, cell)| {
                        let (row, col) = copied.destination(i, start, settings.transpose);
                        Some((row, col, cell.comment.clone()?))
                    }).collect::<Vec<_>>();
                    for sheet in sheets {
                        book.paste_cell_comments(sheet, &entries)?;
                    }
                }
                PasteMode::Validation => {
                    let entries = copied.cells.iter().enumerate().filter_map(|(i, cell)| {
                        if settings.skip_blanks && cell.validation.is_none() {
                            return None;
                        }
                        let (row, col) = copied.destination(i, start, settings.transpose);
                        Some((row, col, cell.validation.clone()))
                    }).collect::<Vec<_>>();
                    for sheet in sheets {
                        book.paste_validation_rules(sheet, &entries)?;
                    }
                }
                PasteMode::ColumnWidths | PasteMode::KeepSourceColumnWidths => {
                    let widths = copied.widths.iter().enumerate().map(|(i, &width)| (start.1 + i as u32, width)).collect::<Vec<_>>();
                    if settings.mode == PasteMode::KeepSourceColumnWidths {
                        ensure!(
                            copied.cells.len().saturating_mul(sheets.len()) <= MAX_CELLS,
                            "Choose at most {MAX_CELLS} cells across the selected sheets.",
                        );
                        let (changes, _, styles) = copied.paste_with_options(
                            start,
                            PasteSettings::default(),
                            &book,
                            active_sheet,
                        )?;
                        let edits = sheets
                            .iter()
                            .flat_map(|&sheet| cell_batch_edits(sheet, &changes))
                            .collect::<Result<Vec<_>>>()?;
                        book.edit_cells(&edits)?;
                        for &sheet in sheets.iter().skip(1) {
                            book.set_cell_styles(sheet, styles.clone())?;
                        }
                        book.set_cell_styles(active_sheet, styles)?;
                    }
                    for sheet in sheets {
                        book.paste_column_widths(sheet, &widths)?;
                    }
                }
                PasteMode::Links => {
                    let origin = copied.origin.ok_or_else(|| anyhow::anyhow!("The original cell position is unavailable."))?;
                    let name = origin_name.ok_or_else(|| anyhow::anyhow!("Copy the source cells again to create links."))?;
                    if local {
                        let formulas = copied.cells.iter().enumerate().map(|(i, _)| {
                            let (row, col) = copied.destination(i, start, settings.transpose);
                            let (from_row, from_col) = copied.destination(i, origin, false);
                            let name = name.replace('\'', "''");
                            let reference = format!("'{name}'!${}${}", column_label(from_col), from_row + 1);
                            (row, col, DraftValue::Formula(reference))
                        }).collect::<Vec<_>>();
                        let edits = sheets.iter().flat_map(|&sheet| cell_batch_edits(sheet, &formulas)).collect::<Result<Vec<_>>>()?;
                        book.edit_cells(&edits)?;
                    } else {
                        let path = origin_path.ok_or_else(|| anyhow::anyhow!("Save the source workbook before creating an external link."))?;
                        let cells = copied.cells.iter().enumerate().map(|(i, cell)| {
                            let dest = copied.destination(i, start, settings.transpose);
                            let from = copied.destination(i, origin, false);
                            Ok((dest, from, cell.value.cell_value()?))
                        }).collect::<Result<Vec<_>>>()?;
                        book.paste_external_links(&sheets, &path, &name, &cells)?;
                    }
                }
                _ => anyhow::bail!("This paste option is unavailable."),
            }
            Ok(book)
        }, move |view, book, w, cx| {
            if let Some(sheets) = width_targets {
                for sheet in sheets {
                    view.sheets.grid.clear_column_width_overrides(sheet, start.1..=last.1);
                }
            }
            view.install_clipboard_result(book, active_sheet, CellRange::new(start, last), w, cx);
            view.record_sheet_repeat(SheetRepeat::Paste(item, Some(settings)));
        });
    }

    fn install_clipboard_result(&mut self, book: WorkbookSession, sheet: usize, range: CellRange, w: &mut Window, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.opened else { return; };
        let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
        let weight = previous.snapshot_weight();
        self.history.apply(previous, weight);
        self.sheets.copy_outline = None;
        self.refresh_input(w, cx);
        self.go_to_range((sheet, range.first.0, range.first.1), (sheet, range.last.0, range.last.1), w, cx);
        self.refresh_sheet_results(w, cx);
    }

    fn paste_special_item(&mut self, cx: &mut Context<Self>) -> Option<ClipboardItem> {
        let item = cx.read_from_clipboard()?;
        if !self.allow_navigation(cx) {
            return None;
        }
        if self.has_pending_clipboard_cut(&item, cx) {
            self.set_sheet_error(anyhow::anyhow!("Paste the cut cells directly with the Paste command."), cx);
            return None;
        }
        Some(item)
    }

    fn has_pending_clipboard_cut(&self, item: &ClipboardItem, cx: &Context<Self>) -> bool {
        let has_cut = |view: &Self| {
            view.sheets.copy_outline.as_ref().and_then(|outline| outline.cut.as_ref())
                .is_some_and(|(revision, cut_item, _)| *revision == view.history.revision() && item == cut_item)
        };
        has_cut(self)
            || self.clipboard_origin(item, cx).filter(|origin| origin.cut && origin.editor.entity_id() != cx.entity_id())
                .and_then(|origin| origin.editor.upgrade())
                .is_some_and(|source| has_cut(source.read(cx)))
    }

    pub(super) fn paste_special_modes(&self, cx: &App) -> (bool, bool) {
        let Some(item) = cx.read_from_clipboard() else { return (false, false) };
        let formatted = CopiedCells::from_clipboard(&item).is_some();
        (formatted || item.text().is_some(), formatted)
    }

    pub(super) fn paste_special_mode(&mut self, mode: PasteMode, w: &mut Window, cx: &mut Context<Self>) {
        self.paste_special_with_settings(PasteSettings { mode, ..Default::default() }, w, cx);
    }

    fn paste_special_with_settings(
        &mut self,
        settings: PasteSettings,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(item), Some(range)) = (self.paste_special_item(cx), self.selected_range()) {
            self.paste_clipboard_at(item, range, Some(settings), w, cx);
        }
    }

    pub(super) fn show_paste_special(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(item), Some(range)) = (self.paste_special_item(cx), self.selected_range()) else {
            return;
        };
        let editor = cx.weak_entity();
        let settings = Rc::new(Cell::new(PasteSettings::default()));
        let formatted = CopiedCells::from_clipboard(&item).is_some();
        let can_link = self.clipboard_origin(&item, cx).is_some();
        let colors = ui::palette(cx);
        w.open_dialog(cx, move |dialog, _, _| {
            let modes = ui::col().flex_1().gap_1().child("Paste").child(
                ui::row().items_start().gap_2().children(PasteMode::OPTIONS.chunks(6).map(|column| {
                    ui::col().flex_1().gap_1().children(column.iter().map(|&(mode, label)| {
                        let selected = settings.get().mode == mode;
                        let settings = settings.clone();
                        let available = match mode {
                            PasteMode::Links => can_link,
                            PasteMode::All | PasteMode::Values => true,
                            _ => formatted,
                        };
                        ui::action_button(label, label, move |_, w, _| {
                            let mut next = PasteSettings { mode, ..settings.get() };
                            if mode.metadata_only() { next.operation = PasteOperation::None; }
                            if matches!(mode, PasteMode::ColumnWidths | PasteMode::Links) { next.skip_blanks = false; }
                            if mode == PasteMode::ColumnWidths { next.transpose = false; }
                            settings.set(next);
                            w.refresh();
                        })
                        .debug_selector(move || format!("sheet-paste-mode-{label}"))
                        .labeled("", label)
                        .text_size(px(12.))
                        .outline()
                        .selected(selected)
                        .enabled(available)
                    }))
                })),
            );
            let mut operations = ui::col().gap_1().child("Operation");
            for (operation, label) in PasteOperation::OPTIONS {
                let settings = settings.clone();
                operations = operations.child(
                    ui::action_button(label, label, {
                        let settings = settings.clone();
                        move |_, w, _| {
                            settings.set(PasteSettings { operation, ..settings.get() });
                            w.refresh();
                        }
                    })
                    .labeled("", label)
                    .outline()
                    .selected(settings.get().operation == operation)
                    .enabled(settings.get().mode != PasteMode::Formats && !settings.get().mode.metadata_only()),
                );
            }
            let active_mode = settings.get().mode;
            let options = ui::row().gap_3()
                .child(ui::Checkbox::new("sheets-paste-skip-blanks", "Skip blanks", settings.get().skip_blanks, {
                    let settings = settings.clone();
                    move |skip_blanks, w, _| {
                        settings.set(PasteSettings { skip_blanks: *skip_blanks, ..settings.get() });
                        w.refresh();
                    }
                }).enabled(!matches!(active_mode, PasteMode::Links | PasteMode::ColumnWidths)))
                .child(ui::Checkbox::new("sheets-paste-transpose", "Transpose", settings.get().transpose, {
                    let settings = settings.clone();
                    move |transpose, w, _| {
                        settings.set(PasteSettings { transpose: *transpose, ..settings.get() });
                        w.refresh();
                    }
                }).enabled(active_mode != PasteMode::ColumnWidths));
            let body = ui::col().gap_2().child(ui::row().items_start().gap_3().child(modes).child(operations)).child(options);
            let apply = {
                let settings = settings.clone();
                let item = item.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let _ = editor.update(cx, |view, cx| {
                        view.sheets.grid.focus(w, cx);
                        view.paste_clipboard_at(item.clone(), range, Some(settings.get()), w, cx);
                    });
                }
            };
            let button = ui::action_button("sheets-paste-special-apply", "Paste", {
                let apply = apply.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    apply(w, cx);
                }
            }).debug_selector(|| "sheet-paste-special-apply".into()).primary().labeled("", "Paste");
            ui::dialog::form(dialog, "sheets-paste-special", "Paste Special", body, button, colors)
                .width(px(580.))
                .on_ok(move |_, w, cx| {
                    apply(w, cx);
                    true
                })
        });
    }

    pub(super) fn copy_cell_above(&mut self, values_only: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Target::Cell(sheet, row, column)) = self.selection else { return };
        let Some(source_row) = row.checked_sub(1) else { return };
        let Some(book) = self.workbook_session() else { return };
        let read = || {
            if values_only {
                let cell = book.cell(sheet, source_row, column)?;
                ensure!(!matches!(cell.state, CellState::Error | CellState::Stale | CellState::Unavailable), "The cell above does not have a usable value.");
                return cell.value.map_or(Ok(DraftValue::Blank), |cell| DraftValue::parse(cell.text, cell.kind));
            }
            workbook_value(book, sheet, (source_row, column))
        };
        match read() {
            Ok(value) => self.stage(Target::Cell(sheet, row, column), value, w, cx),
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(super) fn copy_cell_above_into_editor(
        &mut self,
        values_only: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Target::Cell(sheet, row, column)) = self.selection else { return };
        let Some(row) = row.checked_sub(1) else { return };
        let Some(book) = self.workbook_session() else { return };
        let Ok(cell) = book.cell(sheet, row, column) else { return };
        let text = if !values_only && let Some(formula) = cell.formula {
            format!("={}", formula.trim_start_matches('='))
        } else if let Some(value) = cell.value {
            value.text
        } else {
            return;
        };
        self.input.update(cx, |input, cx| input.replace(text, w, cx));
    }

    pub(super) fn insert_date_or_time_into_editor(
        &mut self,
        time: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self.workbook_session() else { return };
        let (today, now) = book.current_date_time();
        let formatted = book.preview_number_value(
            if time { now } else { today },
            if time { "h:mm:ss" } else { "m/d/yy" },
        );
        self.input.update(cx, |input, cx| input.replace(formatted.text, w, cx));
    }

    pub(super) fn insert_current_date_or_time(&mut self, time: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Target::Cell(sheet, row, column)) = self.selection else { return };
        let Some(book) = self.workbook_session() else { return };
        let (today, now) = book.current_date_time();
        let mut style = book.resolved_cell_style(sheet, row, column).cloned().unwrap_or_default();
        style.set_builtin_number_format(if time { 21 } else { 14 });
        self.apply_cell_batch(
            vec![(row, column, DraftValue::Number(if time { now } else { today }))],
            vec![(row, column, style)],
            CellRange::new((row, column), (row, column)),
            Some(SheetRepeat::DateTime(time)),
            w,
            cx,
        );
    }

    pub(super) fn commit_entry_to_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.finish_formula_references(w, cx);
        let Some(range) = self.selected_range() else { return };
        let Some(Target::Cell(_, row, col)) = self.selection else { return };
        let text = self.input.read(cx).value().to_string();
        let value = if self.selected_cell_uses_text_format() {
            let text = text.strip_prefix('\'').unwrap_or(&text);
            Ok(if text.is_empty() { DraftValue::Blank } else { DraftValue::Text(text.to_owned()) })
        } else {
            DraftValue::parse_cell_editor(text, self.draft.kind)
        };
        let edits = (|| {
            let value = value?;
            range.bounded()?;
            range_positions(range).map(|(r, c)| {
                let value = match &value {
                    DraftValue::Formula(formula) => DraftValue::Formula(translate_formula(formula, (row, col), (r, c))?),
                    value => value.clone(),
                };
                Ok((r, c, value))
            }).collect::<Result<Vec<_>>>()
        })();
        match edits {
            Ok(edits) => self.apply_cell_batch(edits, Vec::new(), range, None, w, cx),
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(crate) fn clear_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) || !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let range = self.trim_full_axis_range(range, false);
        if let Err(error) = range.bounded() {
            self.set_sheet_error(error, cx);
            return;
        }
        let edits = (range.first.0..=range.last.0)
            .flat_map(|row| {
                (range.first.1..=range.last.1).map(move |column| (row, column, DraftValue::Blank))
            })
            .collect();
        self.apply_cell_batch(edits, Vec::new(), range, Some(SheetRepeat::Tool(SheetTool::Clear)), w, cx);
    }

    pub(super) fn commit_legacy_array(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_formula(w, cx) {
            return;
        }
        self.finish_formula_references(w, cx);
        let (Some(range), Some(mut book)) = (self.selected_range(), self.workbook_session().cloned()) else { return };
        let source = self.input.read(cx).value().to_string();
        let sheet = self.index;
        let sheets = self.grouped_worksheet_targets();
        self.run(w, cx, move || {
            for sheet in sheets {
                book.edit_legacy_array(sheet, range.merge(), &source)?;
            }
            Ok(book)
        }, move |view, book, w, cx| {
            if let Some(opened) = &mut view.opened {
                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                let weight = previous.snapshot_weight();
                view.history.apply(previous, weight);
                view.refresh_input(w, cx);
                view.go_to_range(
                    (sheet, range.first.0, range.first.1),
                    (sheet, range.last.0, range.last.1),
                    w,
                    cx,
                );
                view.refresh_sheet_results(w, cx);
            }
        });
    }

    pub(super) fn shift_cells(
        &mut self,
        range: CellRange,
        axis: InsertAxis,
        insert: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else { return };
        let sheet = self.index;
        let shift = SheetShift { sheets: self.grouped_worksheet_targets(), range, axis, insert };
        let sheets = shift.sheets.clone();
        self.run(w, cx, move || {
            for sheet in sheets {
                apply_cell_shift(&mut book, sheet, range, axis, insert)?;
            }
            Ok(book)
        }, move |view, book, w, cx| {
            let before = view.sheets.grid.offset();
            let animation = shift.prepare_animation(view, true, cx);
            if let Some(opened) = &mut view.opened {
                let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                let weight = previous.snapshot_weight();
                view.history.apply_with_metadata(previous, weight, Some(SheetMotion::Shift(shift)));
                view.record_sheet_repeat(SheetRepeat::Shift(axis, insert));
                view.refresh_input(w, cx);
                view.go_to_range(
                    (sheet, range.first.0, range.first.1),
                    (sheet, range.last.0, range.last.1),
                    w,
                    cx,
                );
                let (rows, columns) = range.dimensions();
                let after = view.sheets.grid.offset();
                let offset = (
                    if columns == GRID_COLUMNS { before.0 } else { after.0 },
                    if rows == GRID_ROWS { before.1 } else { after.1 },
                );
                if offset != after {
                    view.sheets.grid.restore_offset(offset);
                    view.origin = view.sheets.grid.origin();
                }
                if let Some(animation) = animation {
                    animation.play(view, cx);
                }
                view.refresh_sheet_results(w, cx);
            }
        });
    }

    pub(super) fn fill_cells(
        &mut self,
        direction: FillDirection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = self.selected_range() else {
            return;
        };
        if !direction.fits(range) {
            return;
        }
        self.fill_from_selection(direction.source_band(range), range, direction, FillPattern::Repeat, w, cx);
    }

    pub(super) fn fill_from_selection(
        &mut self,
        source: CellRange,
        expanded: CellRange,
        direction: FillDirection,
        pattern: FillPattern,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source == expanded || !self.allow_navigation(cx) {
            return;
        }
        let options = AutofillOptions {
            sheet: self.index,
            source,
            expanded,
            direction,
            pattern,
            revision: self.history.revision(),
        };
        self.commit_cell_batch(
            CellBatchOperation::Fill {
                options,
                replace: false,
            },
            expanded,
            w,
            cx,
        );
    }

    pub(super) fn recent_autofill_options(&self, cx: &App) -> Option<AutofillOptions> {
        let options = self.sheets.grid.autofill_options()?;
        (!self.busy()
            && !self.draft_changed(cx)
            && !self.browsing_formula_sheet()
            && !self.sheets.grid.inline_active()
            && self.history.revision() == options.revision
            && self.index == options.sheet
            && self.selected_range() == Some(options.expanded)
            && matches!(self.history.peek(false), Some(Entry::Document(_))))
        .then_some(options)
    }

    fn change_autofill(
        &mut self,
        options: AutofillOptions,
        pattern: FillPattern,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.recent_autofill_options(cx) else {
            return;
        };
        if current.revision != options.revision || current.pattern == pattern {
            return;
        }
        let options = AutofillOptions { pattern, ..current };
        self.commit_cell_batch(
            CellBatchOperation::Fill {
                options,
                replace: true,
            },
            options.expanded,
            w,
            cx,
        );
    }

    pub(super) fn fill_to_adjacent_data(
        &mut self,
        alternate: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(source), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let end = adjacent_fill_end(book, self.index, source);
        if let Some(row) = end {
            let expanded = CellRange::new(source.first, (row, source.last.1));
            self.fill_from_selection(source, expanded, FillDirection::Down, FillPattern::from_handle(alternate), w, cx);
        }
    }

    pub(super) fn toggle_format_painter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.sheets.grid.format_painter_active() {
            self.sheets.grid.set_format_painter(None);
        } else if self.allow_navigation(cx)
            && let Some(source) = self.selected_range().filter(|range| range.can_drag())
        {
            self.sheets.grid.clear_border_draw_mode();
            self.sheets.grid.set_format_painter(Some((self.index, source)));
            self.sheets.grid.focus(w, cx);
        }
        cx.notify();
    }

    pub(super) fn paint_cell_format(
        &mut self,
        source_sheet: usize,
        source: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(mut destination), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let (height, width) = source.dimensions();
        if destination.first == destination.last {
            match paste_end(destination.first, height, width) {
                Ok(last) => destination.last = last,
                Err(error) => {
                    self.set_sheet_error(error, cx);
                    return;
                }
            }
        }
        if let Err(error) = destination.bounded() {
            self.set_sheet_error(error, cx);
            return;
        }
        let styles = range_positions(destination).map(|(row, column)| {
            let from_row = source.first.0 + (row - destination.first.0) % height;
            let from_col = source.first.1 + (column - destination.first.1) % width;
            let mut style = book.resolved_cell_style(source_sheet, from_row, from_col).cloned().unwrap_or_default();
            if style.num_fmt.is_none() {
                style.set_builtin_number_format(0);
            }
            (row, column, style)
        }).collect();
        self.apply_cell_batch(Vec::new(), styles, destination, None, w, cx);
    }

    pub(super) fn transfer_selection(
        &mut self,
        source: CellRange,
        destination: CellRange,
        copy: bool,
        insert: Option<InsertAxis>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source == destination || !self.allow_navigation(cx) {
            return;
        }
        if self.grouped_worksheet_targets().len() > 1 {
            self.set_sheet_error(
                anyhow::anyhow!("Ungroup the sheets before dragging a cell range."),
                cx,
            );
            return;
        }
        let Some(book) = self.workbook_session() else {
            return;
        };
        let sheet = self.index;
        if !copy && insert.is_none() && book.occupied_cell_positions(sheet, destination.first.0, destination.last.0)
            .any(|cell| destination.contains(cell) && !source.contains(cell)) {
            let prompt = w.prompt(
                PromptLevel::Warning,
                "Replace the destination cells?",
                Some("Moving this selection will replace existing cell contents."),
                &[PromptButton::Cancel("Cancel".into()), PromptButton::Ok("Replace".into())],
                cx,
            );
            cx.spawn_in(w, async move |view, cx| {
                if prompt.await.is_ok_and(|choice| choice == 1 || (cfg!(target_os = "macos") && choice == 1001)) {
                    let _ = cx.update(|w, cx| view.update(cx, |view, cx| {
                        if view.index == sheet && view.selected_range() == Some(source) && view.allow_navigation(cx) {
                            view.apply_selection_transfer(source, destination, copy, None, w, cx);
                        }
                    }));
                }
            }).detach();
        } else {
            self.apply_selection_transfer(source, destination, copy, insert, w, cx);
        }
    }

    fn apply_selection_transfer(
        &mut self,
        source: CellRange,
        destination: CellRange,
        copy: bool,
        insert: Option<InsertAxis>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self.workbook_session() else {
            return;
        };
        let selection = source;
        let (source, destination) = match narrow_axis_transfer(book, self.index, source, destination, insert) {
            Ok(ranges) => ranges,
            Err(error) => {
                self.set_sheet_error(error, cx);
                return;
            }
        };
        match transfer_edits(book, self.index, source, destination, copy, insert) {
            Ok((edits, styles, destination)) if !edits.is_empty() => {
                self.sheets.copy_outline = None;
                let movement = (!copy || insert.is_some()).then_some(DragMovement {
                    source, destination, copy, insert,
                });
                self.commit_cell_batch(
                    CellBatchOperation::Edits { changes: edits, styles, movement, repeat: None },
                    destination.expand_full_axes(selection), w, cx,
                );
            }
            Ok(_) => {}
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    fn trim_full_axis_range(&self, range: CellRange, include_styles: bool) -> CellRange {
        let full_row = range.first.1 == 0 && range.last.1 == GRID_COLUMNS - 1;
        let full_col = range.first.0 == 0 && range.last.0 == GRID_ROWS - 1;
        if !full_row && !full_col {
            return range;
        }
        let Some(book) = self.workbook_session() else {
            return range;
        };
        let sheets = if include_styles {
            vec![self.index]
        } else {
            self.grouped_worksheet_targets()
        };
        let (mut max_row, mut max_col) = (0, 0);
        for sheet in sheets {
            let Ok(extents) = book.row_extents(sheet) else {
                return range;
            };
            max_row = max_row.max(extents.keys().next_back().copied().unwrap_or(0));
            max_col = max_col.max(extents.values().copied().max().unwrap_or(0));
        }
        if include_styles {
            for (row, column) in book
                .styled_cell_positions(self.index)
                .filter(|&pos| range.contains(pos))
            {
                max_row = max_row.max(row);
                max_col = max_col.max(column);
            }
        }
        let last_row = if full_col {
            max_row.max(range.first.0)
        } else {
            range.last.0
        };
        let last_col = if full_row {
            max_col.max(range.first.1)
        } else {
            range.last.1
        };
        CellRange::new(range.first, (last_row, last_col))
    }

    pub(crate) fn set_sheet_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status = Some((true, error.to_string()));
        cx.notify();
    }

    fn apply_cell_batch(
        &mut self,
        changes: CellBatch,
        styles: CellStyles,
        selection: CellRange,
        repeat: Option<SheetRepeat>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_batch(
            CellBatchOperation::Edits {
                changes,
                styles,
                movement: None,
                repeat,
            },
            selection,
            w,
            cx,
        );
    }

    fn commit_cell_batch(
        &mut self,
        operation: CellBatchOperation,
        selection: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replacement = matches!(operation, CellBatchOperation::Fill { replace: true, .. });
        let base = if replacement {
            match self.history.peek(false) {
                Some(Entry::Document(Edits::Workbook(book))) => Some(book),
                _ => None,
            }
        } else {
            self.workbook_session().cloned()
        };
        let Some(book) = base else {
            return;
        };
        let pre_fill = replacement.then(|| Edits::Workbook(book.clone()));
        let fill_options = match &operation {
            CellBatchOperation::Fill { options, .. } if options.pattern != FillPattern::Repeat => {
                Some(*options)
            }
            _ => None,
        };
        let repeat = match &operation {
            CellBatchOperation::Edits { repeat, .. } => repeat.clone(),
            CellBatchOperation::Fill { options, .. } if options.pattern == FillPattern::Repeat => {
                Some(SheetRepeat::Fill(options.direction))
            }
            CellBatchOperation::Fill { .. } => None,
        };
        let custom_lists = if matches!(&operation, CellBatchOperation::Fill { .. }) {
            super::sheets::document_properties::custom_lists(cx).to_vec()
        } else {
            Vec::new()
        };
        let sheet = self.index;
        let sheets = self.grouped_worksheet_targets();
        let motion = match &operation {
            CellBatchOperation::Edits { movement: Some(DragMovement {
                source, destination, copy: false, insert,
            }), .. } => Some(SheetMotion::Move(SheetMove {
                sheet, source: source.expand_full_axes(selection),
                destination: destination.expand_full_axes(selection), insert: *insert,
            })),
            _ => None,
        };
        self.run(
            w,
            cx,
            move || {
                let mut book = book;
                let (mut changes, styles, movement) = match operation {
                    CellBatchOperation::Edits {
                        changes,
                        styles,
                        movement,
                        ..
                    } => (changes, styles, movement),
                    CellBatchOperation::Fill { options, .. } if sheets.len() > 1 => {
                        apply_grouped_fill(&mut book, &sheets, options, &custom_lists)?;
                        return Ok(book);
                    }
                    CellBatchOperation::Fill { options, .. } => {
                        let (changes, styles) = fill_edits_with_lists(
                            &book,
                            sheet,
                            options.source,
                            options.expanded,
                            options.direction,
                            options.pattern,
                            &custom_lists,
                        )?;
                        (changes, styles, None)
                    }
                };
                let mut references = Vec::new();
                if let Some(movement) = movement {
                    let DragMovement { source, destination, copy, insert } = movement;
                    let writes = changes
                        .iter()
                        .enumerate()
                        .map(|(index, (row, col, _))| ((*row, *col), index))
                        .collect::<BTreeMap<_, _>>();
                    let formulas: Box<dyn Iterator<Item = _>> = match insert {
                        Some(axis) => Box::new(book.inserted_formula_references(
                            sheet, (!copy).then(|| source.merge()), destination.merge(), axis == InsertAxis::Down,
                        )),
                        None => Box::new(book.moved_formula_references(sheet, source.merge(), destination.first)),
                    };
                    for (host, row, column, formula) in formulas {
                        let position = (row, column);
                        if host == sheet {
                            let to = if !copy && source.contains(position) {
                                (
                                    destination.first.0 + row - source.first.0,
                                    destination.first.1 + column - source.first.1,
                                )
                            } else if let Some(axis) = insert {
                                axis.shifted_cell(source, destination, copy, position)
                            } else if destination.contains(position) {
                                continue;
                            } else {
                                position
                            };
                            if let Some(&index) = writes.get(&to) {
                                changes[index].2 = DraftValue::Formula(formula);
                                continue;
                            }
                        }
                        references.push((host, row, column, formula));
                        ensure!(
                            references.len() + changes.len() <= MAX_CELLS,
                            "Too many formulas refer to the moved cells."
                        );
                    }
                }
                ensure!(
                    sheets.len() == 1
                        || changes.len().max(styles.len()).saturating_mul(sheets.len()) <= MAX_CELLS,
                    "Choose at most {MAX_CELLS} cells across the selected sheets.",
                );
                let mut edits = sheets
                    .iter()
                    .flat_map(|&sheet| cell_batch_edits(sheet, &changes))
                    .collect::<Result<Vec<_>>>()?;
                edits.extend(references.iter().map(|(sheet, row, column, formula)| {
                    CellEdit {
                        sheet: *sheet,
                        row: *row,
                        column: *column,
                        value: CellValue::Formula(formula),
                    }
                }));
                book.edit_cells(&edits)?;
                if !styles.is_empty() {
                    for &other in sheets.iter().skip(1) {
                        book.set_cell_styles(other, styles.clone())?;
                    }
                    book.set_cell_styles(sheet, styles)?;
                }
                Ok(book)
            },
            move |view, book, w, cx| {
                let animation = motion.as_ref().and_then(|motion| motion.prepare_animation(view, true, cx));
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    if let Some(before) = pre_fill {
                        view.history.step(previous, weight, false);
                        let weight = before.snapshot_weight();
                        view.history.apply(before, weight);
                    } else {
                        view.history.apply_with_metadata(previous, weight, motion);
                    }
                    if let Some(repeat) = repeat {
                        view.record_sheet_repeat_for_range(repeat, selection);
                    }
                    // Keep the active cell when it is a corner of the result.
                    // Refresh the previous cell first so change tracking never treats
                    // the batch's result as a pending toolbar or formula-bar edit.
                    let was_editing = view.editing_cell(w, cx);
                    view.refresh_input(w, cx);
                    if was_editing {
                        view.sheets.grid.focus(w, cx);
                    }
                    if !view.selection.is_some_and(|target| {
                        matches!(target, Target::Cell(_, row, column)
                    if (row == selection.first.0 || row == selection.last.0)
                    && (column == selection.first.1 || column == selection.last.1))
                    }) {
                        view.select(
                            Target::Cell(sheet, selection.first.0, selection.first.1),
                            w,
                            cx,
                        );
                    }
                    if let Some(Target::Cell(_, row, column)) = view.selection {
                        let opposite = (
                            if row == selection.first.0 {
                                selection.last.0
                            } else {
                                selection.first.0
                            },
                            if column == selection.first.1 {
                                selection.last.1
                            } else {
                                selection.first.1
                            },
                        );
                        view.sheets.grid.set_selection_end(Some(opposite));
                    }
                    view.sheets
                        .grid
                        .set_autofill_options(fill_options.map(|options| AutofillOptions {
                            revision: view.history.revision(),
                            ..options
                        }));
                    if let Some(animation) = animation {
                        animation.play(view, cx);
                    }
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}

type RangeEdits = Vec<(u32, u32, DraftValue)>;

fn grouped_auto_sum_edits(
    book: &WorkbookSession,
    sheets: &[usize],
    range: CellRange,
) -> Result<(RangeEdits, CellRange)> {
    let Some((&active, others)) = sheets.split_first() else {
        anyhow::bail!("Open a worksheet first.");
    };
    let plan = auto_sum_edits(book, active, range)?;
    ensure!(
        plan.0.len().saturating_mul(sheets.len()) <= MAX_CELLS,
        "Choose at most {MAX_CELLS} cells across the selected sheets.",
    );
    for &sheet in others {
        for &(row, column, _) in &plan.0 {
            ensure!(
                book.can_edit_cell(sheet, row, column)
                    && book.cell(sheet, row, column)?.state == CellState::Blank,
                "AutoSum needs {}!{}{} to be empty and editable.",
                book.sheet_names()[sheet],
                column_label(column),
                row + 1,
            );
        }
    }
    Ok(plan)
}

fn auto_sum_edits(book: &WorkbookSession, sheet: usize, range: CellRange) -> Result<(RangeEdits, CellRange)> {
    range.bounded()?;
    let blank = |(row, column)| Ok::<_, anyhow::Error>(book.cell(sheet, row, column)?.state == CellState::Blank);
    let numeric = |(row, column)| Ok::<_, anyhow::Error>(book.cell(sheet, row, column)?.value
        .is_some_and(|value| value.kind == CellKind::Number));
    let mut edits = Vec::new();
    let address = |(row, column): Position| format!("{}{}", column_label(column), row + 1);
    let mut append = |destination: Position, first, last| -> Result<()> {
        ensure!(destination.0 < GRID_ROWS && destination.1 < GRID_COLUMNS, "There is no room for a total in this direction.");
        ensure!(book.can_edit_cell(sheet, destination.0, destination.1) && blank(destination)?,
            "AutoSum needs {} to be empty and editable.", address(destination));
        let formula = format!("SUM({}:{})", address(first), address(last));
        edits.push((destination.0, destination.1, DraftValue::Formula(formula)));
        Ok(())
    };
    let ((r1, c1), (r2, c2)) = (range.first, range.last);
    if range.first == range.last {
        ensure!(blank(range.first)?, "{} already has a value. Select an empty cell for the total or select a range to sum.", address(range.first));
        for vertical in [true, false] {
            let end = if vertical { r1 } else { c1 };
            let position = |index| if vertical { (index, c1) } else { (r1, index) };
            let mut start = end;
            while start > 0 && numeric(position(start - 1))? {
                start -= 1;
                ensure!(end - start <= MAX_CELLS as u32, "Select a smaller range to sum.");
            }
            if start < end {
                append(range.first, position(start), position(end - 1))?;
                break;
            }
        }
    } else if r1 == r2 {
        let destination = if blank((r1, c2))? { c2 } else { c2 + 1 };
        for column in c1..destination {
            if numeric((r1, column))? {
                append((r1, destination), range.first, (r1, destination - 1))?;
                break;
            }
        }
    } else {
        let mut destination = r2;
        for column in c1..=c2 {
            if !blank((r2, column))? {
                destination += 1;
                break;
            }
        }
        for column in c1..=c2 {
            for row in r1..destination {
                if numeric((row, column))? {
                    append((destination, column), (r1, column), (destination - 1, column))?;
                    break;
                }
            }
        }
    }
    let (Some(&(first_row, first_column, _)), Some(&(last_row, last_column, _))) = (edits.first(), edits.last()) else {
        anyhow::bail!("Select numeric cells or an empty cell directly below or to their right.");
    };
    Ok((edits, CellRange::new((first_row, first_column), (last_row, last_column))))
}

#[test]
fn autosum_uses_adjacent_numbers_or_a_selected_range_without_overwriting() -> Result<()> {
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, column, value) in [(0, 0, 4.), (1, 0, 9.), (0, 1, 12.), (1, 1, 6.)] {
        book.edit_cell(0, row, column, CellValue::Number(value))?;
    }
    let planned = |first, last| auto_sum_edits(&book, 0, CellRange::new(first, last));
    assert!(matches!(&planned((2, 0), (2, 0))?.0[..], [(2, 0, DraftValue::Formula(s))] if s == "SUM(A1:A2)"));
    assert!(matches!(&planned((0, 2), (0, 2))?.0[..], [(0, 2, DraftValue::Formula(s))] if s == "SUM(A1:B1)"));
    assert!(matches!(&planned((0, 0), (0, 1))?.0[..], [(0, 2, DraftValue::Formula(s))] if s == "SUM(A1:B1)"));
    assert!(matches!(&planned((0, 0), (2, 1))?.0[..],
        [(2, 0, DraftValue::Formula(a)), (2, 1, DraftValue::Formula(b))]
            if a == "SUM(A1:A2)" && b == "SUM(B1:B2)"));
    book.edit_cell(0, 2, 1, CellValue::Text("Occupied"))?;
    assert!(auto_sum_edits(&book, 0, CellRange::new((0, 0), (1, 1))).is_err());
    assert_eq!(book.cell(0, 2, 1)?.value.unwrap().text, "Occupied");
    let second = book.add_sheet()?;
    let range = CellRange::new((2, 0), (2, 0));
    assert!(grouped_auto_sum_edits(&book, &[0, second], range).is_ok());
    book.edit_cell(second, 2, 0, CellValue::Text("Keep this"))?;
    assert!(grouped_auto_sum_edits(&book, &[0, second], range).is_err());
    assert_eq!(book.cell(second, 2, 0)?.value.unwrap().text, "Keep this");
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum FillPattern {
    Repeat,
    Automatic,
    Alternate,
    CopyCells,
    FormatOnly,
    WithoutFormatting,
    Series(AutofillMode),
}

struct DragMovement {
    source: CellRange,
    destination: CellRange,
    copy: bool,
    insert: Option<InsertAxis>,
}

enum CellBatchOperation {
    Edits {
        changes: CellBatch,
        styles: CellStyles,
        movement: Option<DragMovement>,
        repeat: Option<SheetRepeat>,
    },
    Fill {
        options: AutofillOptions,
        replace: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct AutofillOptions {
    sheet: usize,
    source: CellRange,
    expanded: CellRange,
    direction: FillDirection,
    pattern: FillPattern,
    revision: u64,
}

impl AutofillOptions {
    pub(super) fn range(self) -> CellRange {
        self.expanded
    }

    pub(super) fn button(self, editor: WeakEntity<OfficeView>) -> impl IntoElement {
        use AutofillMode::*;
        use FillPattern::*;

        ui::Button::new("sheet-autofill-options", "AutoFill Options")
            .debug_selector(|| "sheet-autofill-options".into())
            .size(px(24.))
            .child(ui::icon("clipboard", 14.))
            .tip("AutoFill Options")
            .dropdown_menu(move |menu, _, cx| {
                let mut menu = menu.accessibility_label("AutoFill Options");
                let (dates, numbers, growth) = editor
                    .upgrade()
                    .and_then(|editor| {
                        editor
                            .read(cx)
                            .workbook_session()
                            .map(|book| self.extra_modes(book))
                    })
                    .unwrap_or_default();
                let groups: [&[(&str, FillPattern)]; 3] = [
                    &[
                        ("Copy Cells", CopyCells),
                        ("Fill Series", Series(Extend)),
                        ("Fill Formatting Only", FormatOnly),
                        ("Fill Without Formatting", WithoutFormatting),
                    ],
                    if dates {
                        &[
                            ("Fill Days", Series(CalendarDays)),
                            ("Fill Weekdays", Series(Weekdays)),
                            ("Fill Months", Series(Months)),
                            ("Fill Years", Series(Years)),
                        ]
                    } else {
                        &[]
                    },
                    if numbers && growth {
                        &[
                            ("Linear Trend", Series(LinearTrend)),
                            ("Growth Trend", Series(GrowthTrend)),
                        ]
                    } else if numbers {
                        &[("Linear Trend", Series(LinearTrend))]
                    } else {
                        &[]
                    },
                ];
                for (index, group) in groups.into_iter().enumerate() {
                    if index != 0 && !group.is_empty() {
                        menu = menu.separator();
                    }
                    for &(label, pattern) in group {
                        let editor = editor.clone();
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                ui::row()
                                    .debug_selector(move || {
                                        format!("sheet-autofill-choice-{label}")
                                    })
                                    .child(label)
                            })
                            .accessibility_label(label)
                            .checked(self.pattern == pattern)
                            .on_click(move |_, w, cx| {
                                let _ = editor.update(cx, |view, cx| {
                                    view.change_autofill(self, pattern, w, cx)
                                });
                            }),
                        );
                    }
                }
                menu
            })
    }

    fn extra_modes(self, book: &WorkbookSession) -> (bool, bool, bool) {
        let mut dates = true;
        let mut growth = true;
        let mut signs = BTreeMap::new();
        let vertical = matches!(self.direction, FillDirection::Up | FillDirection::Down);
        for (row, column) in range_positions(self.source) {
            let Ok(DraftValue::Number(number)) = workbook_value(book, self.sheet, (row, column))
            else {
                return (false, false, false);
            };
            dates &= book
                .resolved_cell_style(self.sheet, row, column)
                .is_some_and(|style| style.displays_calendar_date(number));
            let sign = number.is_sign_positive();
            let line = if vertical { column } else { row };
            growth &= number != 0. && *signs.entry(line).or_insert(sign) == sign;
        }
        (dates, true, growth)
    }
}

impl FillPattern {
    pub(super) fn from_handle(alternate: bool) -> Self {
        if alternate {
            Self::Alternate
        } else {
            Self::Automatic
        }
    }

    fn series(self) -> Option<AutofillMode> {
        match self {
            Self::Automatic | Self::WithoutFormatting => Some(AutofillMode::Automatic),
            Self::Alternate => Some(AutofillMode::Alternate),
            Self::Series(mode) => Some(mode),
            Self::Repeat | Self::CopyCells | Self::FormatOnly => None,
        }
    }

    fn copies_formats(self) -> bool {
        !matches!(self, Self::Repeat | Self::WithoutFormatting)
    }
}

fn range_positions(range: CellRange) -> impl Iterator<Item = Position> {
    (range.first.0..=range.last.0)
        .flat_map(move |row| (range.first.1..=range.last.1).map(move |column| (row, column)))
}

fn workbook_value(book: &WorkbookSession, sheet: usize, (row, column): Position) -> Result<DraftValue> {
    let info = book.cell(sheet, row, column)?;
    if let Some(formula) = info.formula {
        return Ok(DraftValue::Formula(formula));
    }
    ensure!(info.state != CellState::Error, "The selection contains a saved cell error.");
    info.value.map_or(Ok(DraftValue::Blank), |cell| {
        if cell.kind == CellKind::Text {
            Ok(DraftValue::Text(cell.text))
        } else {
            DraftValue::parse(cell.text, cell.kind)
        }
    })
}

fn apply_cross_sheet_cut(
    book: &mut WorkbookSession,
    source_sheet: usize,
    destination_sheet: usize,
    source: CellRange,
    destination: CellRange,
) -> Result<()> {
    source.bounded()?;
    let (rows, columns) = source.dimensions();
    ensure!(u64::from(rows) * u64::from(columns) * 2 <= MAX_CELLS as u64, "Cut a smaller range between worksheets.");
    for (sheet, range) in [(source_sheet, source), (destination_sheet, destination)] {
        ensure!(
            !range.intersects_merge(book.sheet_layout(sheet))
                && !book.has_cell_hyperlinks_in(sheet, range.merge())
                && !book.sheet_tables(sheet).any(|(_, table)| range.overlaps_merge(&table.range)),
            "Cutting between sheets requires cells without merges, hyperlinks, or tables."
        );
        ensure!(
            range_positions(range).all(|(row, column)| book.cell_comment_thread(sheet, row, column).is_none()),
            "Cutting between sheets requires cells without comments or notes."
        );
    }
    let target = |row, column| (
        destination.first.0 + row - source.first.0,
        destination.first.1 + column - source.first.1,
    );
    let mut changes = BTreeMap::new();
    let mut source_styles = Vec::new();
    let mut destination_styles = Vec::new();
    for (row, column) in range_positions(source) {
        let (to_row, to_col) = target(row, column);
        changes.insert((destination_sheet, to_row, to_col), workbook_value(book, source_sheet, (row, column))?);
        changes.insert((source_sheet, row, column), DraftValue::Blank);
        let style = book.resolved_cell_style(source_sheet, row, column).cloned().unwrap_or_default();
        let inherited = book.inherited_cell_style(source_sheet, column).cloned().unwrap_or_default();
        source_styles.push((row, column, inherited));
        destination_styles.push((to_row, to_col, style));
    }
    for (host, row, col, formula) in book.moved_between_sheets_formula_references(
        source_sheet, destination_sheet, source.merge(), destination.first,
    ) {
        let key = if host == source_sheet && source.contains((row, col)) {
            let (row, col) = target(row, col);
            (destination_sheet, row, col)
        } else if host == destination_sheet && destination.contains((row, col)) {
            continue;
        } else {
            (host, row, col)
        };
        changes.insert(key, DraftValue::Formula(formula));
        ensure!(changes.len() <= MAX_CELLS, "Too many formulas refer to the moved cells.");
    }
    let edits = changes.iter().map(|(&(sheet, row, column), value)| {
        Ok(CellEdit { sheet, row, column, value: value.cell_value()? })
    }).collect::<Result<Vec<_>>>()?;
    book.edit_cells(&edits)?;
    book.set_cell_styles(source_sheet, source_styles)?;
    book.set_cell_styles(destination_sheet, destination_styles)?;
    Ok(())
}

fn apply_cell_shift(
    book: &mut WorkbookSession,
    sheet: usize,
    selection: CellRange,
    axis: InsertAxis,
    insert: bool,
) -> Result<()> {
    book.shift_cells_with_metadata(sheet, selection.merge(), axis == InsertAxis::Down, insert)?;
    Ok(())
}

#[test]
fn insert_and_delete_cells_rewrite_dependent_formulas() -> Result<()> {
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    book.edit_cell(0, 0, 0, CellValue::Number(11.))?;
    book.edit_cell(0, 1, 0, CellValue::Number(22.))?;
    book.edit_cell(0, 0, 1, CellValue::Formula("A2"))?;
    let selection = CellRange::new((0, 0), (0, 0));
    apply_cell_shift(&mut book, 0, selection, InsertAxis::Down, true)?;
    assert_eq!(book.cell(0, 0, 1)?.formula.as_deref(), Some("A3"));
    assert_eq!(book.grid_cell(0, 2, 0)?.unwrap().text, "22");
    apply_cell_shift(&mut book, 0, selection, InsertAxis::Down, false)?;
    assert_eq!(book.cell(0, 0, 1)?.formula.as_deref(), Some("A2"));
    assert_eq!(book.grid_cell(0, 1, 0)?.unwrap().text, "22");
    Ok(())
}

#[cfg(test)]
#[test]
fn cross_sheet_cut_preserves_carried_and_incoming_formula_references() -> Result<()> {
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    let destination_sheet = book.add_sheet()?;
    book.edit_cell(0, 0, 0, CellValue::Number(11.))?;
    book.edit_cell(0, 0, 1, CellValue::Formula("A1+C1"))?;
    book.edit_cell(0, 0, 2, CellValue::Number(10.))?;
    book.edit_cell(0, 0, 3, CellValue::Formula("B1"))?;
    apply_cross_sheet_cut(
        &mut book,
        0,
        destination_sheet,
        CellRange::new((0, 0), (0, 1)),
        CellRange::new((2, 1), (2, 2)),
    )?;
    assert!(book.grid_cell(0, 0, 0)?.is_none());
    assert!(book.grid_cell(0, 0, 1)?.is_none());
    assert_eq!(book.grid_cell(destination_sheet, 2, 2)?.unwrap().text, "21");
    assert_eq!(book.grid_cell(0, 0, 3)?.unwrap().text, "21");
    Ok(())
}

fn narrow_axis_transfer(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    destination: CellRange,
    insert: Option<InsertAxis>,
) -> Result<(CellRange, CellRange)> {
    if !source.whole_rows() && !source.whole_columns() {
        return Ok((source, destination));
    }
    let band = CellRange::new(
        (source.first.0.min(destination.first.0), source.first.1.min(destination.first.1)),
        (source.last.0.max(destination.last.0), source.last.1.max(destination.last.1)),
    );
    let affected = if insert.is_some() { vec![band] } else { vec![source, destination] };
    ensure!(
        affected.iter().all(|&range| {
            book.sheet_layout(sheet).is_none_or(|layout| {
                !layout.merges.iter().any(|merge| range.overlaps_merge(merge))
                    && !layout.comments.keys().any(|&cell| range.contains(cell))
            }) && !book.has_cell_hyperlinks_in(sheet, range.merge())
                && (insert.is_none() || !book.sheet_tables(sheet).any(|(_, table)| range.overlaps_merge(&table.range)))
        }),
        "Dragging cells requires editable cells without merges, comments, or hyperlinks."
    );
    // The header selection remains full-sized; only materialize the lanes with cell data or styles.
    let used = book.occupied_cell_positions(sheet, band.first.0, band.last.0)
        .chain(book.styled_cell_positions(sheet))
        .filter(|&cell| affected.iter().any(|range| range.contains(cell)))
        .fold(band.first, |last, cell| (last.0.max(cell.0), last.1.max(cell.1)));
    let narrow = |mut range: CellRange| {
        if source.whole_columns() {
            range.last.0 = used.0;
        } else {
            range.last.1 = used.1;
        }
        range
    };
    Ok((narrow(source), narrow(destination)))
}

fn transfer_edits(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    destination: CellRange,
    copy: bool,
    insert: Option<InsertAxis>,
) -> Result<(CellBatch, CellStyles, CellRange)> {
    source.bounded()?;
    destination.bounded()?;
    let (destinations, destination) = if let Some(axis) = insert {
        insert_destinations(book, sheet, source, destination, copy, axis)?
    } else {
        let mut positions: BTreeMap<_, _> = range_positions(source).zip(range_positions(destination))
            .map(|(from, to)| (to, Some((from, copy)))).collect();
        if !copy {
            for from in range_positions(source) {
                positions.entry(from).or_insert(None);
            }
        }
        (positions, destination)
    };
    let layout = book.sheet_layout(sheet);
    for (row, column) in destinations.iter().flat_map(|(&to, from)| {
        std::iter::once(to).chain(from.map(|(from, _)| from))
    }) {
        ensure!(
            layout.and_then(|layout| layout.merge_at(row, column)).is_none()
                && book.cell_comment(sheet, row, column).is_none()
                && book.cell_hyperlink(sheet, row, column).is_none()
                && book.can_edit_cell(sheet, row, column)
                && book.can_format_cell(sheet, row, column),
            "Dragging cells requires editable cells without merges, comments, or hyperlinks."
        );
    }

    let mut default_style = CellStyle::default();
    default_style.set_builtin_number_format(0);
    let mut edits = Vec::new();
    let mut styles = Vec::new();
    let mut remaining = MAX_CLIPBOARD_BYTES;
    for (to, from) in destinations {
        let (value, mut style) = match from {
            Some((from, translate)) => {
                let value = match workbook_value(book, sheet, from)? {
                    DraftValue::Formula(formula) if translate => DraftValue::Formula(translate_formula(&formula, from, to)?),
                    value => value,
                };
                let style = book.resolved_cell_style(sheet, from.0, from.1).cloned()
                    .unwrap_or_else(|| default_style.clone());
                (value, style)
            }
            None => (
                DraftValue::Blank,
                book.inherited_cell_style(sheet, to.1).cloned().unwrap_or_else(|| default_style.clone()),
            ),
        };
        remaining = remaining
            .checked_sub(value.weight() + style.font.family.as_ref().map_or(0, String::len)
                + style.num_fmt.as_ref().map_or(0, String::len))
            .ok_or_else(|| anyhow::anyhow!("Select a smaller range to drag."))?;
        if style.num_fmt.is_none() {
            style.set_builtin_number_format(0);
        }
        edits.push((to.0, to.1, value));
        styles.push((to.0, to.1, style));
    }
    Ok((edits, styles, destination))
}

type CellTransfers = BTreeMap<Position, Option<(Position, bool)>>;

fn insert_destinations(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    destination: CellRange,
    copy: bool,
    axis: InsertAxis,
) -> Result<(CellTransfers, CellRange)> {
    let (source_start, source_lane_first) = axis.coordinates(source.first);
    let (source_end, source_lane_last) = axis.coordinates(source.last);
    let (drop_at, target_lane_first) = axis.coordinates(destination.first);
    let (_, target_lane_last) = axis.coordinates(destination.last);
    let (axis_count, _) = axis.coordinates((GRID_ROWS, GRID_COLUMNS));
    let length = source_end - source_start + 1;
    let source_lanes = source_lane_first..=source_lane_last;
    let target_lanes = target_lane_first..=target_lane_last;

    // The marker is against the original sheet. Where the stripes share lanes,
    // the cut moves that boundary back. Use one insertion point for the rectangle.
    let insert_at = if !copy
        && source_lane_first <= target_lane_last
        && target_lane_first <= source_lane_last
    {
        drop_at - drop_at.saturating_sub(source_start).min(length)
    } else {
        drop_at
    };
    let rectangle = |start, end, first_lane, last_lane| {
        CellRange::new(
            axis.coordinates((start, first_lane)),
            axis.coordinates((end, last_lane)),
        )
    };
    let target_end = insert_at + length - 1;
    let destination = rectangle(insert_at, target_end, target_lane_first, target_lane_last);
    if !copy && source == destination {
        return Ok((BTreeMap::new(), destination));
    }

    let mut affected = Vec::with_capacity(2);
    if !copy && source_lanes == target_lanes {
        // In one stripe, cells beyond both blocks keep their original coordinates.
        affected.push(rectangle(
            source_start.min(insert_at),
            source_end.max(target_end),
            source_lane_first,
            source_lane_last,
        ));
    } else {
        if !copy {
            affected.push(rectangle(
                source_start,
                axis_count - 1,
                source_lane_first,
                source_lane_last,
            ));
        }
        affected.push(rectangle(
            insert_at,
            axis_count - 1,
            target_lane_first,
            target_lane_last,
        ));
    }
    let intersects = |merge: CellMerge| {
        affected.iter().any(|range| {
            merge.first_row <= range.last.0
                && merge.last_row >= range.first.0
                && merge.first_col <= range.last.1
                && merge.last_col >= range.first.1
        })
    };
    ensure!(
        book.sheet_layout(sheet).is_none_or(|layout| {
            !layout.merges.iter().copied().any(intersects)
                && !layout
                    .comments
                    .keys()
                    .any(|&cell| affected.iter().any(|range| range.contains(cell)))
        }) && !book
            .sheet_tables(sheet)
            .any(|(_, table)| intersects(table.range))
            && !affected
                .iter()
                .any(|range| book.has_cell_hyperlinks_in(sheet, range.merge())),
        "Inserting by dragging requires space without merges, comments, hyperlinks, or tables."
    );
    let mut positions = BTreeMap::new();
    let first_row = affected
        .iter()
        .map(|range| range.first.0)
        .min()
        .unwrap_or(0);
    let last_row = affected.iter().map(|range| range.last.0).max().unwrap_or(0);
    for from in book
        .occupied_cell_positions(sheet, first_row, last_row)
        .chain(book.styled_cell_positions(sheet))
        .filter(|&cell| {
            affected.iter().any(|range| range.contains(cell)) && (copy || !source.contains(cell))
        })
    {
        let to = axis.shifted_cell(source, destination, copy, from);
        if to == from {
            continue;
        }
        ensure!(
            axis.coordinates(to).0 < axis_count,
            "The shifted cells do not fit on this worksheet."
        );
        positions.insert(to, Some((from, false)));
        positions.entry(from).or_insert(None);
        ensure!(
            positions.len() <= MAX_CELLS,
            "Select a smaller range to insert."
        );
    }
    for (from, to) in range_positions(source).zip(range_positions(destination)) {
        positions.insert(to, Some((from, copy)));
        if !copy {
            positions.entry(from).or_insert(None);
        }
    }
    ensure!(
        positions.len() <= MAX_CELLS,
        "Select a smaller range to insert."
    );
    Ok((positions, destination))
}

fn adjacent_fill_end(book: &WorkbookSession, sheet: usize, source: CellRange) -> Option<u32> {
    if !source.can_drag() || source.last.0 == GRID_ROWS - 1 {
        return None;
    }
    let (_, width) = source.dimensions();
    let limit = (source.first.0 + MAX_CELLS as u32 / width).min(GRID_ROWS);
    let left = source.first.1.checked_sub(1);
    let right = (source.last.1 + 1 < GRID_COLUMNS).then_some(source.last.1 + 1);
    [left, right].into_iter().flatten().filter_map(|column| {
        (source.last.0 + 1..limit).take_while(|&row| {
            book.cell(sheet, row, column).is_ok_and(|cell| cell.state != CellState::Blank)
                && (source.first.1..=source.last.1).all(|to| {
                    book.cell(sheet, row, to).is_ok_and(|cell| cell.state == CellState::Blank)
                })
        }).last()
    }).max()
}

#[cfg(test)]
fn fill_edits(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    expanded: CellRange,
    direction: FillDirection,
) -> Result<CellBatch> {
    fill_edits_with_pattern(book, sheet, source, expanded, direction, FillPattern::Repeat)
        .map(|(edits, _)| edits)
}

#[cfg(test)]
fn fill_edits_with_pattern(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    expanded: CellRange,
    direction: FillDirection,
    pattern: FillPattern,
) -> Result<(CellBatch, CellStyles)> {
    fill_edits_with_lists(book, sheet, source, expanded, direction, pattern, &[])
}

fn fill_edits_with_lists(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    expanded: CellRange,
    direction: FillDirection,
    pattern: FillPattern,
    custom_lists: &[Vec<String>],
) -> Result<(CellBatch, CellStyles)> {
    expanded.bounded()?;
    ensure!(
        !expanded.intersects_merge(book.sheet_layout(sheet)),
        "Fill requires cells without merges."
    );
    let mut series = pattern
        .series()
        .map(|mode| book.autofill_series(sheet, source.merge(), expanded.merge(), mode))
        .transpose()?
        .unwrap_or_default();
    let vertical = matches!(direction, FillDirection::Up | FillDirection::Down);
    let (source_first, source_last, lines) = if vertical {
        (
            source.first.0,
            source.last.0,
            source.first.1..=source.last.1,
        )
    } else {
        (
            source.first.1,
            source.last.1,
            source.first.0..=source.last.0,
        )
    };
    let destinations = match direction {
        FillDirection::Up => expanded.first.0..source_first,
        FillDirection::Down => source_last + 1..expanded.last.0 + 1,
        FillDirection::Left => expanded.first.1..source_first,
        FillDirection::Right => source_last + 1..expanded.last.1 + 1,
    };
    let position = |line, offset| {
        if vertical {
            (offset, line)
        } else {
            (line, offset)
        }
    };
    let period = i64::from(source_last - source_first + 1);
    let mut edits = Vec::new();
    let mut styles = Vec::new();
    let mut remaining = MAX_CLIPBOARD_BYTES;
    for line in lines {
        let values = if matches!(pattern, FillPattern::FormatOnly) {
            Vec::new()
        } else {
            (source_first..=source_last)
                .map(|offset| workbook_value(book, sheet, position(line, offset)))
                .collect::<Result<Vec<_>>>()?
        };
        let custom = matches!(pattern, FillPattern::Automatic | FillPattern::WithoutFormatting)
            .then(|| custom_list_series(&values, custom_lists))
            .flatten();
        for destination in destinations.clone() {
            let offset = (i64::from(destination) - i64::from(source_first)).rem_euclid(period);
            let from = position(line, source_first + offset as u32);
            let to = position(line, destination);
            if let Some(seed) = values.get(offset as usize) {
                let custom_value = custom.map(|(list, start, step)| {
                    let distance = i64::from(destination) - i64::from(source_first);
                    let index = (start + step * distance).rem_euclid(list.len() as i64);
                    AutofillValue::Text(list[index as usize].clone())
                });
                let value = match (seed, custom_value.or_else(|| series.remove(&to))) {
                    (DraftValue::Formula(formula), _) => {
                        DraftValue::Formula(translate_formula(formula, from, to)?)
                    }
                    (_, Some(AutofillValue::Number(number))) => DraftValue::Number(number),
                    (_, Some(AutofillValue::Text(text))) => DraftValue::Text(text),
                    (value, None) => value.clone(),
                };
                remaining = remaining
                    .checked_sub(value.weight())
                    .ok_or_else(|| anyhow::anyhow!("Select a smaller range to fill."))?;
                edits.push((to.0, to.1, value));
            }
            if pattern.copies_formats() {
                let mut style = book
                    .resolved_cell_style(sheet, from.0, from.1)
                    .cloned()
                    .unwrap_or_default();
                remaining = remaining
                    .checked_sub(
                        style.font.family.as_ref().map_or(0, String::len)
                            + style.num_fmt.as_ref().map_or(0, String::len),
                    )
                    .ok_or_else(|| anyhow::anyhow!("Select a smaller range to fill."))?;
                if style.num_fmt.is_none() {
                    style.set_builtin_number_format(0);
                }
                styles.push((to.0, to.1, style));
            }
        }
    }
    Ok((edits, styles))
}

fn custom_list_series<'a>(
    seeds: &[DraftValue],
    lists: &'a [Vec<String>],
) -> Option<(&'a [String], i64, i64)> {
    let Some(DraftValue::Text(first)) = seeds.first() else {
        return None;
    };
    for list in lists {
        for (start, _) in list.iter().enumerate().filter(|(_, item)| item.eq_ignore_ascii_case(first)) {
            for step in [1, -1] {
                if seeds.iter().enumerate().all(|(offset, seed)| {
                    let index = (start as i64 + step * offset as i64).rem_euclid(list.len() as i64);
                    matches!(seed, DraftValue::Text(text) if list[index as usize].eq_ignore_ascii_case(text))
                }) {
                    return Some((list, start as i64, step));
                }
            }
        }
    }
    None
}

fn copy_range_with_widths(book: &WorkbookSession, sheet: usize, range: CellRange, override_width: impl Fn(u32) -> Option<f64>) -> Result<ClipboardItem> {
    range.bounded()?;
    let (rows, columns) = range.dimensions();
    let mut cells = Vec::with_capacity((rows * columns) as usize);
    let mut text = String::new();
    let mut style_bytes = 0;
    let default_style = CellStyle::default();
    for row in range.first.0..=range.last.0 {
        if row > range.first.0 {
            text.push('\n');
        }
        for column in range.first.1..=range.last.1 {
            if column > range.first.1 {
                text.push('\t');
            }
            let cell = book.grid_cell(sheet, row, column)?;
            write_field(
                &mut text,
                cell.as_ref().map_or("", |cell| &cell.text),
                range.first == range.last,
            );
            ensure!(
                text.len() <= MAX_CLIPBOARD_BYTES,
                "The copied cells contain too much text."
            );

            let style = book
                .resolved_cell_style(sheet, row, column)
                .unwrap_or(&default_style);
            style_bytes += style.font.family.as_ref().map_or(0, String::len)
                + style.num_fmt.as_ref().map_or(0, String::len);
            ensure!(
                style_bytes <= MAX_CLIPBOARD_BYTES,
                "The copied cells contain too much formatting data."
            );
            let value = cell.map_or(DraftValue::Blank, |cell| {
                DraftValue::parse(cell.text.clone(), cell.kind).unwrap_or(DraftValue::Text(cell.text))
            });
            cells.push(CopiedCell {
                value,
                formula: book.cell(sheet, row, column)?.formula,
                style: style.clone(),
                comment: book.clipboard_comment(sheet, row, column),
                validation: book.validation_rule(sheet, row, column),
            });
        }
    }
    let metadata = serde_json::to_string(&CopiedCells {
        format: SHEET_CLIPBOARD_FORMAT.to_owned(),
        origin: Some(range.first),
        columns,
        cells,
        widths: (range.first.1..=range.last.1).map(|column| {
            override_width(column).unwrap_or_else(|| {
                book.sheet_layout(sheet).map_or(skaf_sheets_engine::DEFAULT_COL_WIDTH_PX, |layout| layout.col_width_px(column))
            })
        }).collect(),
    })?;
    ensure!(
        metadata.len() <= MAX_CLIPBOARD_METADATA_BYTES,
        "The copied cells contain too much clipboard data."
    );
    Ok(ClipboardItem::new_string_with_metadata(text, metadata))
}

impl CopiedCells {
    fn paste_dimensions(&self, transpose: bool) -> (u32, u32) {
        let height = self.cells.len() as u32 / self.columns;
        if transpose { (self.columns, height) } else { (height, self.columns) }
    }

    fn destination(&self, index: usize, start: Position, transpose: bool) -> Position {
        let (row, col) = (index as u32 / self.columns, index as u32 % self.columns);
        let (row, col) = if transpose { (col, row) } else { (row, col) };
        (start.0 + row, start.1 + col)
    }
    fn from_clipboard(item: &ClipboardItem) -> Option<Self> {
        let metadata = item
            .metadata()
            .filter(|metadata| metadata.len() <= MAX_CLIPBOARD_METADATA_BYTES)?;
        let copied: Self = serde_json::from_str(metadata).ok()?;
        let columns = copied.columns as usize;
        (copied.format == SHEET_CLIPBOARD_FORMAT
            && columns > 0
            && !copied.cells.is_empty()
            && copied.cells.len() <= MAX_CELLS
            && copied.cells.len().is_multiple_of(columns)
            && (copied.widths.is_empty() || copied.widths.len() == columns)
            && copied.origin.is_none_or(|start| paste_end(
                start, (copied.cells.len() / columns) as u32, copied.columns
            ).is_ok()))
            .then_some(copied)
    }

    fn paste_at(self, start: Position) -> Result<(CellBatch, Position, CellStyles)> {
        self.paste(start, None)
    }

    fn paste_with_options(
        self,
        start: Position,
        settings: PasteSettings,
        book: &WorkbookSession,
        sheet: usize,
    ) -> Result<(CellBatch, Position, CellStyles)> {
        self.paste(start, Some((settings, book, sheet)))
    }

    fn paste(
        self,
        start: Position,
        options: Option<(PasteSettings, &WorkbookSession, usize)>,
    ) -> Result<(CellBatch, Position, CellStyles)> {
        let settings = options.map_or_else(PasteSettings::default, |(settings, _, _)| settings);
        let destination_style = |row, column| {
            options.and_then(|(_, book, sheet)| book.resolved_cell_style(sheet, row, column))
                .cloned()
                .unwrap_or_default()
        };
        let mode = settings.mode;
        let height = self.cells.len() as u32 / self.columns;
        let (rows, cols) = if settings.transpose { (self.columns, height) } else { (height, self.columns) };
        let last = paste_end(start, rows, cols)?;
        let mut edits = Vec::with_capacity(self.cells.len());
        let mut styles = Vec::with_capacity(self.cells.len());
        for (index, CopiedCell { value, formula, mut style, .. }) in self.cells.into_iter().enumerate() {
            let source_offset = (index as u32 / self.columns, index as u32 % self.columns);
            let offset = if settings.transpose { (source_offset.1, source_offset.0) } else { source_offset };
            let (row, column) = (start.0 + offset.0, start.1 + offset.1);
            if settings.skip_blanks && matches!(value, DraftValue::Blank) && formula.is_none() {
                continue;
            }
            if mode != PasteMode::Formats {
                let mut value = if options.is_some() && mode.writes_formulas() {
                    match (formula, self.origin) {
                        (Some(formula), Some((source_row, source_col))) => {
                            DraftValue::Formula(translate_formula(
                                &formula,
                                (source_row + source_offset.0, source_col + source_offset.1),
                                (row, column),
                            )?)
                        }
                        (Some(formula), None) => DraftValue::Formula(formula),
                        (None, _) => value,
                    }
                } else {
                    value
                };
                if settings.operation != PasteOperation::None && let Some((_, book, sheet)) = options {
                    value = settings.operation.combine(workbook_value(book, sheet, (row, column))?, value);
                }
                edits.push((row, column, value));
            }
            match mode {
                PasteMode::All | PasteMode::Formats | PasteMode::WithoutBorders | PasteMode::ValuesAndSourceFormatting => {
                    // Styles without a known number format display as General in the source workbook.
                    if style.num_fmt.is_none() {
                        style.set_builtin_number_format(0);
                    }
                    if mode == PasteMode::WithoutBorders {
                        style.borders = destination_style(row, column).borders;
                    }
                    styles.push((row, column, style));
                }
                PasteMode::FormulasAndNumberFormats | PasteMode::ValuesAndNumberFormats => {
                    let mut target = destination_style(row, column);
                    target.set_number_format(style.number_format_code());
                    styles.push((row, column, target));
                }
                PasteMode::Values | PasteMode::Formulas => {}
                _ => anyhow::bail!("This paste option requires workbook metadata."),
            }
        }
        Ok((edits, last, styles))
    }

}

fn write_field(text: &mut String, value: &str, single: bool) {
    if value.contains(['\t', '\r', '\n', '"']) || (single && value.is_empty()) {
        text.push('"');
        for ch in value.chars() {
            text.push(ch);
            if ch == '"' {
                text.push(ch);
            }
        }
        text.push('"');
    } else {
        text.push_str(value);
    }
}

/// Parse the tab-separated records used by spreadsheet clipboards. Quotes at
/// the start of a field enclose tabs, newlines and doubled quotes.
fn parse_tsv(text: &str) -> Result<Vec<Vec<String>>> {
    ensure!(
        text.len() <= MAX_CLIPBOARD_BYTES,
        "The clipboard contains too much text."
    );
    parse_delimited_records(text, '\t')
}

fn parse_delimited_records(text: &str, delimiter: char) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut chars = text.chars().peekable();
    let mut count = 0;
    loop {
        let mut value = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next() {
                    Some('"') if chars.next_if_eq(&'"').is_none() => break,
                    Some(ch) => value.push(ch),
                    None => anyhow::bail!("A quoted cell is incomplete."),
                }
            }
            ensure!(
                chars
                    .peek()
                    .is_none_or(|&ch| ch == delimiter || matches!(ch, '\r' | '\n')),
                "Unexpected text after a quoted cell."
            );
        } else {
            while let Some(ch) = chars.next_if(|&ch| ch != delimiter && !matches!(ch, '\r' | '\n')) {
                value.push(ch);
            }
        }
        count += 1;
        ensure!(
            count <= MAX_CELLS,
            "Use at most {MAX_CELLS} cells at a time."
        );
        row.push(value);
        match chars.next() {
            Some(separator) if separator == delimiter => continue,
            Some(separator @ ('\r' | '\n')) => {
                if separator == '\r' {
                    chars.next_if_eq(&'\n');
                }
                rows.push(std::mem::take(&mut row));
                if chars.peek().is_none() {
                    break;
                }
            }
            None => {
                rows.push(row);
                break;
            }
            _ => anyhow::bail!("Invalid delimited cell data."),
        }
    }
    Ok(rows)
}

type CellBatch = Vec<(u32, u32, DraftValue)>;
type CellStyles = Vec<(u32, u32, CellStyle)>;

fn cell_batch_edits(sheet: usize, changes: &CellBatch) -> impl Iterator<Item = Result<CellEdit<'_>>> {
    changes.iter().map(move |(row, column, value)| {
        Ok(CellEdit {
            sheet,
            row: *row,
            column: *column,
            value: value.cell_value()?,
        })
    })
}

fn apply_grouped_fill(
    book: &mut WorkbookSession,
    sheets: &[usize],
    options: AutofillOptions,
    custom_lists: &[Vec<String>],
) -> Result<()> {
    let (rows, columns) = options.expanded.dimensions();
    let (seed_rows, seed_columns) = options.source.dimensions();
    let destinations = (u64::from(rows) * u64::from(columns))
        .saturating_sub(u64::from(seed_rows) * u64::from(seed_columns));
    ensure!(
        destinations.saturating_mul(sheets.len() as u64) <= MAX_CELLS as u64,
        "Choose at most {MAX_CELLS} cells across the selected sheets.",
    );
    // Read every sheet's source before writing any destination formulas.
    let batches = sheets
        .iter()
        .map(|&sheet| {
            fill_edits_with_lists(
                book,
                sheet,
                options.source,
                options.expanded,
                options.direction,
                options.pattern,
                custom_lists,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let edits = sheets
        .iter()
        .zip(&batches)
        .flat_map(|(&sheet, (changes, _))| cell_batch_edits(sheet, changes))
        .collect::<Result<Vec<_>>>()?;
    book.edit_cells(&edits)?;
    for (&sheet, (_, styles)) in sheets.iter().zip(batches) {
        if !styles.is_empty() {
            book.set_cell_styles(sheet, styles)?;
        }
    }
    Ok(())
}

fn paste_text_with_options(
    start: Position,
    text: &str,
    settings: PasteSettings,
    book: &WorkbookSession,
    sheet: usize,
) -> Result<(CellBatch, Position)> {
    let rows = parse_tsv(text)?;
    let height = rows.len() as u32;
    let width = rows.iter().map(Vec::len).max().unwrap_or_default() as u32;
    let (height, width) = if settings.transpose { (width, height) } else { (height, width) };
    let last = paste_end(start, height, width)?;
    let mut edits = Vec::new();
    for (row, source_row) in rows.into_iter().enumerate() {
        for (column, text) in source_row.into_iter().enumerate() {
            let offset = if settings.transpose { (column, row) } else { (row, column) };
            let (row, column) = (start.0 + offset.0 as u32, start.1 + offset.1 as u32);
            let mut value = DraftValue::from_cell(clipboard_value(&text));
            if settings.skip_blanks && matches!(value, DraftValue::Blank) {
                continue;
            }
            if settings.operation != PasteOperation::None {
                value = settings.operation.combine(workbook_value(book, sheet, (row, column))?, value);
            }
            edits.push((row, column, value));
        }
    }
    Ok((edits, last))
}

fn paste_edits(start: Position, rows: Vec<Vec<String>>) -> Result<(CellBatch, Position)> {
    let height = rows.len() as u32;
    let width = rows.iter().map(Vec::len).max().unwrap_or_default() as u32;
    let last = paste_end(start, height, width)?;
    let mut edits = Vec::new();
    for (r, row) in rows.into_iter().enumerate() {
        for (c, value) in row.into_iter().enumerate() {
            edits.push((
                start.0 + r as u32,
                start.1 + c as u32,
                DraftValue::from_cell(clipboard_value(&value)),
            ));
        }
    }
    Ok((edits, last))
}

fn paste_end(start: Position, height: u32, width: u32) -> Result<Position> {
    ensure!(
        height > 0 && width > 0 && start.0 < GRID_ROWS && start.1 < GRID_COLUMNS
            && height <= GRID_ROWS - start.0 && width <= GRID_COLUMNS - start.1,
        "The pasted cells do not fit on this worksheet."
    );
    Ok((start.0 + height - 1, start.1 + width - 1))
}

fn clipboard_value(text: &str) -> CellValue<'_> {
    match text {
        "" => CellValue::Blank,
        "TRUE" => CellValue::Boolean(true),
        "FALSE" => CellValue::Boolean(false),
        _ => {
            // Do not turn identifiers such as 001234 or long account numbers
            // into lossy floating-point values on paste.
            let digits = text.trim_start_matches(['+', '-']);
            let leading_zeros =
                digits.starts_with('0') && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
            let digit_count = digits
                .bytes()
                .take_while(|ch| !matches!(ch, b'e' | b'E'))
                .filter(u8::is_ascii_digit)
                .count();
            if !leading_zeros
                && digit_count <= 15
                && let Ok(number) = text.parse::<f64>()
                && number.is_finite()
            {
                CellValue::Number(number)
            } else {
                CellValue::Text(text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_special_transposes_skips_blanks_and_combines_numbers() -> Result<()> {
        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        book.edit_cell(0, 3, 2, CellValue::Number(5.))?;
        book.edit_cell(0, 4, 2, CellValue::Number(99.))?;
        let settings = PasteSettings {
            mode: PasteMode::Values,
            operation: PasteOperation::Add,
            transpose: true,
            skip_blanks: true,
        };
        let (edits, end) = paste_text_with_options((3, 2), "2\t\n3\t4", settings, &book, 0)?;
        assert_eq!(end, (4, 3));
        assert!(matches!(
            edits.as_slice(),
            [(3, 2, DraftValue::Number(7.)), (3, 3, DraftValue::Number(3.)), (4, 3, DraftValue::Number(4.))]
        ));
        Ok(())
    }

    #[test]
    fn fill_handle_extends_a_matching_custom_list_only() -> Result<()> {
        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        book.edit_cell(0, 1, 0, CellValue::Text("review"))?;
        book.edit_cell(0, 2, 0, CellValue::Text("Publish"))?;
        book.edit_cell(0, 1, 1, CellValue::Text("Unknown"))?;
        book.edit_cell(0, 2, 1, CellValue::Text("Draft"))?;
        let lists = vec![vec!["Draft".into(), "Review".into(), "Publish".into()]];
        let source = CellRange::new((1, 0), (2, 1));
        let (down, _) = fill_edits_with_lists(
            &book, 0, source, CellRange::new((1, 0), (4, 1)),
            FillDirection::Down, FillPattern::Automatic, &lists,
        )?;
        let text = |edits: &CellBatch, row, column| {
            edits.iter().find_map(|(r, c, value)| match value {
                DraftValue::Text(text) if (*r, *c) == (row, column) => Some(text.clone()),
                _ => None,
            })
        };
        assert_eq!(text(&down, 3, 0).as_deref(), Some("Draft"));
        assert_eq!(text(&down, 4, 0).as_deref(), Some("Review"));
        assert_eq!(text(&down, 3, 1).as_deref(), Some("Unknown"));
        let (up, _) = fill_edits_with_lists(
            &book, 0, source, CellRange::new((0, 0), (2, 1)),
            FillDirection::Up, FillPattern::Automatic, &lists,
        )?;
        assert_eq!(text(&up, 0, 0).as_deref(), Some("Draft"));
        Ok(())
    }

    #[test]
    fn fill_handle_alternates_numbers_and_dates_and_carries_format() {
        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        book.set_cell(0, 0, 0, CellValue::Number(50_000.)).unwrap();
        book.set_cell(0, 0, 1, CellValue::Number(3.)).unwrap();
        book.format_cells(0, (0, 0), (0, 0), |style| style.set_builtin_number_format(14)).unwrap();
        let source = CellRange::new((0, 0), (0, 1));
        let destination = CellRange::new((0, 0), (1, 1));
        let fill = |pattern| fill_edits_with_pattern(&book, 0, source, destination, FillDirection::Down, pattern).unwrap();
        let (values, styles) = fill(FillPattern::Automatic);
        assert!(matches!(values[0].2, DraftValue::Number(50_001.)));
        assert!(matches!(values[1].2, DraftValue::Number(3.)));
        assert_eq!(styles[0].2.num_fmt_id, 14);
        let (values, _) = fill(FillPattern::Alternate);
        assert!(matches!(values[0].2, DraftValue::Number(50_000.)));
        assert!(matches!(values[1].2, DraftValue::Number(4.)));
    }

    #[test]
    fn fill_handle_extends_builtin_lists_and_padded_text_in_both_directions() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        for (row, column, text) in [
            (1, 0, "FRI"),
            (1, 1, "Feb"),
            (1, 2, "Item 007"),
            (2, 0, "Sat"),
            (2, 1, "Mar"),
            (2, 2, "Item 009"),
        ] {
            book.set_cell(0, row, column, CellValue::Text(text))
                .unwrap();
        }
        let source = CellRange::new((1, 0), (2, 2));
        let plan = |direction, target, pattern| {
            fill_edits_with_pattern(&book, 0, source, target, direction, pattern)
                .unwrap()
                .0
                .into_iter()
                .map(|(_, _, value)| match value {
                    DraftValue::Text(text) => text,
                    _ => panic!("AutoFill returned a non-text result."),
                })
                .collect::<Vec<_>>()
        };
        let down = CellRange::new((1, 0), (3, 2));
        let up = CellRange::new((0, 0), (2, 2));
        assert_eq!(
            plan(FillDirection::Down, down, FillPattern::Automatic),
            ["SUN", "Apr", "Item 011"]
        );
        assert_eq!(
            plan(FillDirection::Up, up, FillPattern::Automatic),
            ["THU", "Jan", "Item 005"]
        );
        assert_eq!(
            plan(FillDirection::Down, down, FillPattern::Alternate),
            ["FRI", "Feb", "Item 007"]
        );
    }

    #[test]
    fn fill_handle_continues_numeric_trends_from_more_than_two_seeds() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        for (column, number) in [1., 3., 8.].into_iter().enumerate() {
            book.set_cell(0, 0, column as u32 + 1, CellValue::Number(number))
                .unwrap();
        }
        for (column, number) in [2., 4., 8.].into_iter().enumerate() {
            book.set_cell(0, 1, column as u32 + 1, CellValue::Number(number))
                .unwrap();
        }
        let first = CellRange::new((0, 1), (0, 3));
        let (values, _) = fill_edits_with_pattern(
            &book,
            0,
            first,
            CellRange::new((0, 0), (0, 3)),
            FillDirection::Left,
            FillPattern::Automatic,
        )
        .unwrap();
        assert!(matches!(values[0].2, DraftValue::Number(-3.)));
        let second = CellRange::new((1, 1), (1, 3));
        let (values, _) = fill_edits_with_pattern(
            &book,
            0,
            second,
            CellRange::new((1, 1), (1, 4)),
            FillDirection::Right,
            FillPattern::Series(AutofillMode::GrowthTrend),
        )
        .unwrap();
        assert!(matches!(values[0].2, DraftValue::Number(number) if (number - 16.).abs() < 1e-10));
    }

    #[test]
    fn fill_handle_infers_month_ends_and_offers_calendar_units() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        for (row, column, serial) in [
            (0, 0, 45_322.),
            (1, 0, 45_351.),
            (0, 1, 45_415.),
            (0, 2, 45_337.),
        ] {
            book.set_cell(0, row, column, CellValue::Number(serial))
                .unwrap();
            book.format_cells(0, (row, column), (row, column), |style| {
                style.set_builtin_number_format(14)
            })
            .unwrap();
        }
        let plan = |column, last_seed_row, mode| {
            let source = CellRange::new((0, column), (last_seed_row, column));
            let range = CellRange::new((0, column), (2, column));
            let (values, _) =
                fill_edits_with_pattern(&book, 0, source, range, FillDirection::Down, mode)
                    .unwrap();
            values
                .into_iter()
                .map(|(_, _, value)| match value {
                    DraftValue::Number(number) => number,
                    _ => panic!("AutoFill returned a nonnumeric date."),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(plan(0, 1, FillPattern::Automatic), [45_382.]);
        assert_eq!(
            plan(1, 0, FillPattern::Series(AutofillMode::Weekdays)),
            [45_418., 45_419.]
        );
        assert_eq!(
            plan(2, 0, FillPattern::Series(AutofillMode::Months)),
            [45_366., 45_397.]
        );
        assert_eq!(
            plan(2, 0, FillPattern::Series(AutofillMode::Years)),
            [45_703., 46_068.]
        );
    }

    #[gpui::test]
    fn autofill_options_replace_the_previous_fill_in_one_undo(cx: &mut gpui::TestAppContext) {
        use crate::{PreparedOffice, Root};
        use gpui::{AppContext as _, Modifiers, VisualTestContext, size};

        let temporary = tempfile::tempdir().unwrap();
        let file = temporary.path().join("autofill.xlsx");
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        book.set_cell(0, 0, 0, CellValue::Text("Item 001")).unwrap();
        book.set_cell(0, 1, 0, CellValue::Text("Existing")).unwrap();
        book.format_cells(0, (0, 0), (0, 0), |style| style.fill = Some(0xffdd00))
            .unwrap();
        book.format_cells(0, (1, 0), (1, 0), |style| style.fill = Some(0x00883a))
            .unwrap();
        std::fs::write(&file, book.save_bytes().unwrap()).unwrap();
        let prepared = PreparedOffice::open(file).unwrap();

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(880.), px(520.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.select(Target::Cell(0, 0, 0), w, cx);
                view.fill_from_selection(
                    CellRange::new((0, 0), (0, 0)),
                    CellRange::new((0, 0), (1, 0)),
                    FillDirection::Down,
                    FillPattern::Automatic,
                    w,
                    cx,
                );
            })
        });
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("sheet-autofill-options").is_some());
        let assert_destination = |view: &mut VisualTestContext, value, fill| {
            view.update(|_, cx| {
                let editor = editor.read(cx);
                let book = editor.workbook_session().unwrap();
                assert_eq!(
                    book.cell(0, 1, 0).unwrap().value.as_ref().unwrap().text,
                    value
                );
                assert_eq!(book.resolved_cell_style(0, 1, 0).unwrap().fill, Some(fill));
            });
        };
        let choose = |view: &mut VisualTestContext, selector| {
            view.update(|w, cx| w.draw(cx).clear(cx));
            let trigger = view
                .debug_bounds("sheet-autofill-options")
                .unwrap()
                .center();
            view.simulate_click(trigger, Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
            let choice = view.debug_bounds(selector).unwrap().center();
            view.simulate_click(choice, Modifiers::default());
            view.run_until_parked();
        };
        assert_destination(&mut view, "Item 002", 0xffdd00);
        choose(&mut view, "sheet-autofill-choice-Fill Formatting Only");
        assert_destination(&mut view, "Existing", 0xffdd00);
        choose(&mut view, "sheet-autofill-choice-Fill Without Formatting");
        assert_destination(&mut view, "Item 002", 0x00883a);
        view.update(|w, cx| editor.update(cx, |view, cx| view.step_history(false, w, cx)));
        view.run_until_parked();
        assert_destination(&mut view, "Existing", 0x00883a);
        view.update(|_, cx| assert!(!editor.read(cx).history.can_step(false)));
    }

    #[test]
    fn inserting_into_another_stripe_closes_the_source_and_opens_the_destination() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        for (row, col, value) in [
            (0, 0, 1.),
            (1, 0, 2.),
            (2, 0, 3.),
            (4, 0, 4.),
            (0, 3, 7.),
            (1, 3, 8.),
            (3, 3, 9.),
        ] {
            book.set_cell(0, row, col, CellValue::Number(value))
                .unwrap();
        }
        book.format_cells(0, (3, 0), (3, 0), |style| style.fill = Some(0x449966))
            .unwrap();
        let source = CellRange::new((0, 0), (1, 0));
        let destination = CellRange::new((0, 3), (1, 3));
        let final_range =
            apply_test_insert(&mut book, source, destination, false, InsertAxis::Down);
        assert!(final_range == destination);
        assert_eq!(
            stripe_values(&book, InsertAxis::Down, 0, 5),
            [Some(3), None, Some(4), None, None]
        );
        assert_eq!(
            stripe_values(&book, InsertAxis::Down, 3, 6),
            [Some(1), Some(2), Some(7), Some(8), None, Some(9)]
        );
        assert_eq!(
            book.resolved_cell_style(0, 1, 0).unwrap().fill,
            Some(0x449966)
        );
        assert_eq!(
            book.resolved_cell_style(0, 3, 0)
                .and_then(|style| style.fill),
            None
        );
    }

    #[test]
    fn shift_insert_reorders_both_axes_and_shift_copy_keeps_the_source() {
        let cases: [(u32, u32, u32, bool, u32, &[u32]); 4] = [
            (1, 2, 5, false, 3, &[1, 4, 5, 2, 3, 6, 7]),
            (4, 5, 1, false, 1, &[1, 5, 6, 2, 3, 4, 7]),
            (1, 2, 2, false, 1, &[1, 2, 3, 4, 5, 6, 7]),
            (1, 2, 4, true, 4, &[1, 2, 3, 4, 2, 3, 5, 6, 7]),
        ];
        for axis in [InsertAxis::Down, InsertAxis::Right] {
            for (first, last, drop_at, copy, final_start, expected) in cases {
                let mut book =
                    WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into())
                        .unwrap();
                for index in 0..7 {
                    let (row, col) = axis.coordinates((index, 0));
                    book.set_cell(0, row, col, CellValue::Number(f64::from(index + 1)))
                        .unwrap();
                }
                let range = |start, end| {
                    CellRange::new(axis.coordinates((start, 0)), axis.coordinates((end, 0)))
                };
                let destination = apply_test_insert(
                    &mut book,
                    range(first, last),
                    range(drop_at, drop_at + last - first),
                    copy,
                    axis,
                );
                assert_eq!(destination.first, axis.coordinates((final_start, 0)));
                assert_eq!(
                    stripe_values(&book, axis, 0, expected.len() as u32 + 1),
                    expected
                        .iter()
                        .copied()
                        .map(Some)
                        .chain([None])
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    #[test]
    fn shift_insert_keeps_partially_overlapping_stripes_rectangular() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        for row in 0..5 {
            for col in 0..3 {
                book.set_cell(
                    0,
                    row,
                    col,
                    CellValue::Number(f64::from(10 * col + row + 1)),
                )
                .unwrap();
            }
        }
        let destination = apply_test_insert(
            &mut book,
            CellRange::new((1, 0), (2, 1)),
            CellRange::new((4, 1), (5, 2)),
            false,
            InsertAxis::Down,
        );
        assert_eq!((destination.first, destination.last), ((2, 1), (3, 2)));
        assert_eq!(
            stripe_values(&book, InsertAxis::Down, 0, 5),
            [Some(1), Some(4), Some(5), None, None]
        );
        assert_eq!(
            stripe_values(&book, InsertAxis::Down, 1, 5),
            [Some(11), Some(14), Some(2), Some(3), Some(15)]
        );
        assert_eq!(
            stripe_values(&book, InsertAxis::Down, 2, 7),
            [
                Some(21),
                Some(22),
                Some(12),
                Some(13),
                Some(23),
                Some(24),
                Some(25)
            ]
        );
    }

    fn apply_test_insert(
        book: &mut WorkbookSession,
        source: CellRange,
        destination: CellRange,
        copy: bool,
        axis: InsertAxis,
    ) -> CellRange {
        let (edits, styles, destination) =
            transfer_edits(book, 0, source, destination, copy, Some(axis)).unwrap();
        let edits = edits
            .iter()
            .map(|(row, column, value)| skaf_sheets_engine::CellEdit {
                sheet: 0,
                row: *row,
                column: *column,
                value: value.cell_value().unwrap(),
            })
            .collect::<Vec<_>>();
        book.edit_cells(&edits).unwrap();
        book.set_cell_styles(0, styles).unwrap();
        destination
    }

    fn stripe_values(
        book: &WorkbookSession,
        axis: InsertAxis,
        lane: u32,
        count: u32,
    ) -> Vec<Option<u32>> {
        (0..count)
            .map(|index| {
                let (row, col) = axis.coordinates((index, lane));
                book.grid_cell(0, row, col)
                    .unwrap()
                    .map(|cell| cell.text.parse().unwrap())
            })
            .collect()
    }

    fn fill_from_first_band(
        book: &WorkbookSession,
        range: CellRange,
        direction: FillDirection,
    ) -> Vec<(u32, u32, DraftValue)> {
        fill_edits(book, 0, direction.source_band(range), range, direction).unwrap()
    }

    #[test]
    fn clipboard_preserves_quoted_cells_empty_columns_and_crlf() {
        let rows = parse_tsv("a\t\"b\nline\"\t\r\n\"a\"\"b\"\t001\t100\r\n").unwrap();
        assert_eq!(rows, [["a", "b\nline", ""], ["a\"b", "001", "100"]]);
        let (edits, end) = paste_edits((3, 2), rows).unwrap();
        assert_eq!(end, (4, 4));
        assert!(matches!(&edits[4].2, DraftValue::Text(value) if value == "001"));
        assert!(matches!(edits[5].2, DraftValue::Number(100.)));
        assert!(
            paste_edits(
                (GRID_ROWS - 1, GRID_COLUMNS - 1),
                vec![vec!["x".into(), "y".into()]]
            )
            .is_err()
        );
    }

    #[test]
    fn fill_uses_typed_values_from_the_first_row_or_column() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        book.set_cell(0, 0, 0, CellValue::Number(12.)).unwrap();
        book.set_cell(0, 0, 1, CellValue::Text("001")).unwrap();
        book.set_cell(0, 1, 0, CellValue::Boolean(true)).unwrap();
        let range = CellRange::new((0, 0), (1, 1));
        let down = fill_from_first_band(&book, range, FillDirection::Down);
        assert!(
            matches!(down.as_slice(), [(1, 0, DraftValue::Number(12.)), (1, 1, DraftValue::Text(value))] if value == "001")
        );
        let right = fill_from_first_band(&book, range, FillDirection::Right);
        assert!(matches!(
            right.as_slice(),
            [
                (0, 1, DraftValue::Number(12.)),
                (1, 1, DraftValue::Boolean(true))
            ]
        ));
    }

    #[test]
    fn fill_down_and_right_translate_formulas_and_recalculate_the_destination() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        let other = book.add_sheet().unwrap();
        let other_name = book.sheet_names()[other].clone();
        for (sheet, row, column, value) in [
            (0, 0, 0, 10.),
            (0, 1, 0, 2.),
            (0, 2, 0, 3.),
            (0, 0, 1, 20.),
            (other, 1, 0, 4.),
            (other, 2, 0, 5.),
            (other, 1, 1, 6.),
        ] {
            book.set_cell(sheet, row, column, CellValue::Number(value))
                .unwrap();
        }
        let source = format!("A2+$A2+A$1+$A$1+'{other_name}'!A2+SUM(A1:A2)");
        book.edit_cell(0, 1, 1, CellValue::Formula(&source))
            .unwrap();

        let down = fill_from_first_band(&book, CellRange::new((1, 1), (2, 1)), FillDirection::Down);
        let right =
            fill_from_first_band(&book, CellRange::new((1, 1), (1, 2)), FillDirection::Right);
        for (row, column, draft) in down.into_iter().chain(right) {
            book.edit_cell(0, row, column, draft.cell_value().unwrap())
                .unwrap();
        }
        let book = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
        for (row, column, expected, result) in [
            (
                2,
                1,
                format!("A3+$A3+A$1+$A$1+'{other_name}'!A3+SUM(A2:A3)"),
                "36",
            ),
            (
                1,
                2,
                format!("B2+$A2+B$1+$A$1+'{other_name}'!B2+SUM(B1:B2)"),
                "138",
            ),
        ] {
            let cell = book.cell(0, row, column).unwrap();
            assert_eq!(cell.formula.as_deref(), Some(expected.as_str()));
            assert_eq!(cell.value.unwrap().text, result);
        }
    }

    #[test]
    fn fill_writes_reference_errors_when_the_copy_crosses_the_grid_edge() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        let other = book.add_sheet().unwrap();
        let other_name = book.sheet_names()[other].clone();
        for (row, source, expected, result) in [
            (0, "XFD1".to_owned(), "#REF!".to_owned(), "#REF!"),
            (
                1,
                format!("SUM('{other_name}'!XFC1:XFD1)"),
                format!("SUM('{other_name}'!XFD1:#REF!)"),
                "#REF!",
            ),
            (
                2,
                "SUM(XFD1:XFC1)".to_owned(),
                "SUM(#REF!:XFD1)".to_owned(),
                "#REF!",
            ),
        ] {
            book.edit_cell(0, row, 0, CellValue::Formula(&source))
                .unwrap();
            let edits = fill_from_first_band(
                &book,
                CellRange::new((row, 0), (row, 1)),
                FillDirection::Right,
            );
            let [(r, col, draft)] = edits.as_slice() else {
                panic!("Expected one filled cell");
            };
            book.edit_cell(0, *r, *col, draft.cell_value().unwrap())
                .unwrap();
            let cell = book.cell(0, row, 1).unwrap();
            assert_eq!(cell.formula.as_deref(), Some(expected.as_str()));
            assert_eq!(
                cell.value.map(|cell| cell.text).as_deref(),
                Some(result),
                "{expected}"
            );
        }
    }

    #[test]
    fn fill_handle_repeats_the_source_band_without_overwriting_it() {
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        book.edit_cell(0, 2, 2, CellValue::Formula("B3+1")).unwrap();
        book.edit_cell(0, 3, 2, CellValue::Formula("B4+2")).unwrap();
        let vertical = CellRange::new((2, 2), (3, 2));
        let down = fill_edits(
            &book,
            0,
            vertical,
            CellRange::new((2, 2), (5, 2)),
            FillDirection::Down,
        )
        .unwrap();
        assert!(matches!(
            &down[..],
            [(4, 2, DraftValue::Formula(first)), (5, 2, DraftValue::Formula(second))]
                if first == "B5+1" && second == "B6+2"
        ));
        let up = fill_edits(
            &book,
            0,
            vertical,
            CellRange::new((1, 2), (3, 2)),
            FillDirection::Up,
        )
        .unwrap();
        assert!(matches!(
            &up[..],
            [(1, 2, DraftValue::Formula(formula))] if formula == "B2+2"
        ));

        book.edit_cell(0, 2, 3, CellValue::Formula("D2+3")).unwrap();
        let left = fill_edits(
            &book,
            0,
            CellRange::new((2, 2), (2, 3)),
            CellRange::new((2, 1), (2, 3)),
            FillDirection::Left,
        )
        .unwrap();
        assert!(matches!(
            &left[..],
            [(2, 1, DraftValue::Formula(formula))] if formula == "B2+3"
        ));
    }

    #[gpui::test]
    fn worksheet_grouped_edits_and_fill_are_atomic_and_undo_together(cx: &mut gpui::TestAppContext) {
        use crate::{PreparedOffice, Root};
        use gpui::{AppContext as _, VisualTestContext, size};

        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("Group.xlsx");
        let mut workbook =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        workbook.add_sheet().unwrap();
        workbook.set_cell(0, 0, 0, CellValue::Number(11.)).unwrap();
        workbook.set_cell(1, 0, 0, CellValue::Number(24.)).unwrap();
        workbook
            .set_cell(0, 0, 3, CellValue::Text("Original"))
            .unwrap();
        workbook
            .merge_cells(1, CellRange::new((0, 2), (0, 3)).merge(), MergeMode::Cells)
            .unwrap();
        std::fs::write(&path, workbook.save_bytes().unwrap()).unwrap();
        let prepared = PreparedOffice::open(path).unwrap();

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(800.), px(460.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let cell = |view: &OfficeView, sheet, row, column| {
            view.workbook_session()
                .unwrap()
                .grid_cell(sheet, row, column)
                .unwrap()
                .map(|cell| cell.text)
        };
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.set_worksheet_grouped(true);
                book.stage(Target::Cell(0, 0, 1), DraftValue::Text("Grouped".into()), w, cx);
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                for sheet in [0, 1] {
                    assert_eq!(cell(book, sheet, 0, 1).as_deref(), Some("Grouped"));
                }
                book.stage(Target::Cell(0, 0, 3), DraftValue::Text("Invalid".into()), w, cx);
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                assert_eq!(cell(book, 0, 0, 3).as_deref(), Some("Original"));
                assert!(book.status.as_ref().is_some_and(|(error, _)| *error));
                book.fill_from_selection(
                    CellRange::new((0, 0), (0, 0)),
                    CellRange::new((0, 0), (1, 0)),
                    FillDirection::Down,
                    FillPattern::Repeat,
                    w,
                    cx,
                );
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                assert_eq!(cell(book, 0, 1, 0).as_deref(), Some("11"));
                assert_eq!(cell(book, 1, 1, 0).as_deref(), Some("24"));
                book.step_history(false, w, cx);
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                for sheet in [0, 1] {
                    assert!(cell(book, sheet, 1, 0).is_none());
                    assert_eq!(cell(book, sheet, 0, 1).as_deref(), Some("Grouped"));
                }
                book.step_history(false, w, cx);
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                for sheet in [0, 1] {
                    assert!(cell(book, sheet, 0, 1).is_none());
                }
                book.select_tab(1, w, cx);
                assert_eq!(book.grouped_worksheet_targets(), [1]);
            });
        });
    }

    #[gpui::test]
    fn worksheet_pastes_copies_and_undoes_a_rectangle(cx: &mut gpui::TestAppContext) {
        use crate::Root;
        use gpui::{AppContext as _, Modifiers, MouseButton, VisualTestContext, px, size};

        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(None, w, cx);
                view.show_inspector = true;
                view
            });
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(
                "1\tTRUE\r\nhello\t001".to_owned(),
            ));
            editor.update(cx, |book, cx| {
                book.select(Target::Cell(0, 1, 1), w, cx);
            });
            w.draw(cx).clear(cx);
        });
        let edit = view.debug_bounds("sheets-tools-edit").unwrap();
        view.simulate_click(edit.center(), Modifiers::default());
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let paste = view.debug_bounds("sheets-tools-edit-clipboard").unwrap();
        view.simulate_click(paste.center(), Modifiers::default());
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                assert_eq!(book.selected_range().unwrap().dimensions(), (2, 2));
                assert_eq!(
                    book.value(Target::Cell(0, 1, 1)).unwrap().kind,
                    crate::DraftCellKind::Number
                );
                assert_eq!(book.value(Target::Cell(0, 2, 2)).unwrap().text, "001");
                book.sheets.grid.set_selection_end(None);
                cx.notify();
            });
            w.draw(cx).clear(cx);
        });
        let first = view.debug_bounds("sheet-cell-B2").unwrap().center();
        let last = view.debug_bounds("sheet-cell-C3").unwrap().center();
        view.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        view.simulate_event(gpui::MouseMoveEvent {
            position: last,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        view.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        let copy = view.debug_bounds("sheets-tools-edit-copy").unwrap();
        view.simulate_click(copy.center(), Modifiers::default());
        view.update(|w, cx| {
            assert_eq!(
                editor.read(cx).selected_range().unwrap().dimensions(),
                (2, 2)
            );
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("1\tTRUE\nhello\t001")
            );
            editor.update(cx, |book, cx| book.step_history(false, w, cx));
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let book = editor.read(cx);
            for (row, column) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
                assert!(book.value(Target::Cell(0, row, column)).is_none());
            }
        });
    }

    #[test]
    fn word_clipboard_pastes_as_one_undoable_table() -> Result<()> {
        use gpui::{AnyWindowHandle, AppContext as _, HeadlessAppContext};
        use std::sync::Arc;

        let folder = tempfile::tempdir()?;
        let path = folder.path().join("Word table paste.xlsx");
        std::fs::write(&path, skaf_sheets_engine::new_workbook()?)?;
        let prepared = crate::PreparedOffice::open(path)?;
        let output = std::env::var_os("SKAF_WORD_SHEETS_CAPTURE").map(std::path::PathBuf::from);
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() { gpui_platform::current_headless_renderer } else { || Ok(None) },
        );
        cx.update(ui::init);
        let mut editor = None;
        let window: AnyWindowHandle = cx.open_window(gpui::size(px(920.), px(460.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            cx.new(|cx| crate::Root::new(view, w, cx))
        })?.into();
        let editor = editor.ok_or_else(|| anyhow::anyhow!("Missing Sheets test editor"))?;
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
            cx.run_until_parked();
            cx.capture_screenshot(window)?.save(output.join("before-paste.png"))?;
        }
        let metadata = if let Some(rtf) = std::env::var_os("SKAF_WORD_SHEETS_RTF") {
            use base64::{Engine as _, engine::general_purpose::STANDARD};
            serde_json::json!({
                "format": "skaf-external-table-v1",
                "data": {"rtf": STANDARD.encode(std::fs::read(rtf)?)},
            })
        } else {
            serde_json::json!({
                "format": "skaf-word-clipboard-v1",
                "data": {"html": concat!(
                    "<table><colgroup><col width='160'><col width='80'></colgroup>",
                    "<tr style='height:30pt'><td colspan='2' style='background-color:#dbeafe'><b>Sales</b></td></tr>",
                    "<tr><td>Retail</td><td>$1,234.50</td></tr></table>",
                )},
            })
        };
        let item = ClipboardItem::new_string_with_json_metadata(
            "Plain-text fallback".into(),
            metadata,
        );
        cx.update_window(window, |_, w, cx| {
            w.activate_window();
            cx.write_to_clipboard(item);
            editor.update(cx, |view, cx| view.paste_cells(w, cx));
        })?;
        cx.run_until_parked();
        cx.update(|cx| -> Result<()> {
            let book = editor.read(cx).workbook_session().ok_or_else(|| anyhow::anyhow!("Missing workbook"))?;
            let layout = book.sheet_layout(0).ok_or_else(|| anyhow::anyhow!("Missing worksheet layout"))?;
            assert!(book.grid_cell(0, 0, 0)?.is_some_and(|value| value.text.starts_with("Sales")));
            assert!(layout.merge_at(0, 1).is_some());
            assert!((layout.col_width_px(0) - 160.).abs() < 1.);
            assert_eq!(layout.row_height_px(0), 40.);
            assert_eq!(book.cell_style(0, 0, 0).and_then(|style| style.fill), Some(0xdbeafe));
            let amount = book.grid_cell(0, 1, 1)?.ok_or_else(|| anyhow::anyhow!("Missing pasted amount"))?;
            assert_eq!(amount.kind, skaf_sheets_engine::CellKind::Number);
            assert_eq!(amount.text.parse::<f64>()?, 1234.5);
            assert_eq!(book.formatted_cell(0, 1, 1)?.map(|cell| cell.text).as_deref(), Some("$1,234.50"));
            if let Some(output) = &output {
                std::fs::write(output.join("Word table pasted into Sheets.xlsx"), book.save_bytes()?)?;
            }
            Ok(())
        })?;
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join("word-table-in-sheets.png"))?;
        }
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.step_history(false, w, cx));
        })?;
        cx.run_until_parked();
        cx.update(|cx| -> Result<()> {
            let book = editor.read(cx).workbook_session().ok_or_else(|| anyhow::anyhow!("Missing workbook after undo"))?;
            let layout = book.sheet_layout(0).ok_or_else(|| anyhow::anyhow!("Missing layout after undo"))?;
            assert!(layout.merges.is_empty());
            assert!((layout.col_width_px(0) - layout.default_col_width_px).abs() < 1.);
            assert!(book.grid_cell(0, 0, 0)?.is_none());
            Ok(())
        })?;
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join("after-undo.png"))?;
        }
        Ok(())
    }

    #[test]
    fn worksheet_copy_outline_and_formatted_paste() -> Result<()> {
        use std::{path::PathBuf, sync::Arc, time::Duration};

        use gpui::{
            AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton,
            ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
        };
        use skaf_sheets_engine::{BorderEdge, BorderStyle, HorizontalAlign};

        let output = std::env::var_os("SKAF_SHEET_COPY_CAPTURE").map(PathBuf::from);
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
        }
        let fixture = tempfile::tempdir()?;
        let source = fixture.path().join("Copy cells.xlsx");
        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        book.edit_cell(0, 1, 1, CellValue::Number(1240.5))?;
        book.edit_cell(0, 2, 1, CellValue::Text("Plain"))?;
        book.edit_cell(0, 2, 2, CellValue::Text("TRUE"))?;
        book.edit_cell(0, 4, 6, CellValue::Text("Replace me"))?;
        book.format_cells(0, (1, 1), (1, 1), |style| {
            style.font.bold = true;
            style.font.color = Some(0x123c76);
            style.fill = Some(0xc5e2ff);
            style.borders.bottom = Some(BorderEdge {
                style: BorderStyle::Double,
                color: Some(0x123c76),
            });
            style.alignment.horizontal = HorizontalAlign::Center;
            style.set_number_format("#,##0.00");
        })?;
        book.format_cells(0, (1, 2), (1, 2), |style| style.fill = Some(0xfbe39d))?;
        book.format_cells(0, (5, 5), (5, 5), |style| {
            style.fill = Some(0xffafaf);
            style.set_number_format("0.0000");
        })?;
        std::fs::write(&source, book.save_bytes()?)?;
        let prepared = crate::PreparedOffice::open(source)?;

        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(false);
        });
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(760.), px(420.)), |w, cx| {
                use ui::theme::{DEFAULT_FONT_FAMILY, ThemeValues, set_theme};

                let theme = ThemeValues {
                    accent: 0x7039cf,
                    ..ThemeValues::base(false)
                };
                set_theme(theme.colors(false), DEFAULT_FONT_FAMILY.into(), w, cx);
                let view = cx.new(|cx| {
                    let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                    view.show_inspector = false;
                    view.show_navigation = false;
                    view
                });
                editor = Some(view.clone());
                cx.new(|cx| crate::Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut selector_app = TestAppContext::single();
        selector_app.app = cx.app.clone();
        let mut view = VisualTestContext::from_window(window, &selector_app);
        let mut index = 0;
        let mut frame = |cx: &mut HeadlessAppContext| -> Result<usize> {
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(50));
            let callbacks = cx.update_window(window, |_, w, cx| {
                let callbacks = w.simulate_next_frame(cx);
                w.draw(cx).clear(cx);
                callbacks
            })?;
            if let Some(output) = &output {
                cx.capture_screenshot(window)?
                    .save(output.join(format!("frame-{index:03}.png")))?;
            }
            index += 1;
            Ok(callbacks)
        };

        frame(&mut cx)?;
        let first = view.debug_bounds("sheet-cell-B2").unwrap().center();
        let last = view.debug_bounds("sheet-cell-C3").unwrap().center();
        let modifiers = Modifiers::default();
        view.simulate_mouse_down(first, MouseButton::Left, modifiers);
        view.simulate_mouse_move(last, MouseButton::Left, modifiers);
        view.simulate_mouse_up(last, MouseButton::Left, modifiers);
        frame(&mut cx)?;
        let (copy, paste) = if cfg!(target_os = "macos") {
            ("cmd-c", "cmd-v")
        } else {
            ("ctrl-c", "ctrl-v")
        };
        view.simulate_keystrokes(copy);
        frame(&mut cx)?;
        cx.update(|cx| {
            let outline = editor.read(cx).sheets.copy_outline.as_ref().unwrap();
            assert!(outline.range == CellRange::new((1, 1), (2, 2)));
            let item = cx.read_from_clipboard().unwrap();
            assert_eq!(item.text().as_deref(), Some("1240.5\t\nPlain\tTRUE"));
            assert!(CopiedCells::from_clipboard(&item).is_some());
        });
        assert!(frame(&mut cx)? > 0);
        if output.is_some() {
            for _ in 0..12 {
                frame(&mut cx)?;
            }
        }
        let destination = view.debug_bounds("sheet-cell-F5").unwrap().center();
        view.simulate_click(destination, modifiers);
        frame(&mut cx)?;
        assert!(cx.update(|cx| editor.read(cx).sheets.copy_outline.is_some()));
        if output.is_some() {
            for _ in 0..10 {
                frame(&mut cx)?;
            }
        }
        view.simulate_keystrokes(paste);
        frame(&mut cx)?;

        let saved = cx.update(|cx| -> Result<_> {
            let view = editor.read(cx);
            assert!(view.sheets.copy_outline.is_none());
            assert!(view.selected_range().unwrap() == CellRange::new((4, 5), (5, 6)));
            Ok(view.workbook_session().unwrap().save_bytes()?)
        })?;
        let reopened = WorkbookSession::open(saved.into())?;
        for ((source_row, source_col), (row, col)) in [
            ((1, 1), (4, 5)),
            ((1, 2), (4, 6)),
            ((2, 1), (5, 5)),
            ((2, 2), (5, 6)),
        ] {
            assert_eq!(
                reopened.resolved_cell_style(0, row, col),
                reopened.resolved_cell_style(0, source_row, source_col)
            );
            assert_eq!(
                reopened.grid_cell(0, row, col)?,
                reopened.grid_cell(0, source_row, source_col)?
            );
        }
        assert_eq!(reopened.formatted_cell(0, 4, 5)?.unwrap().text, "1,240.50");
        if output.is_some() {
            for _ in 0..22 {
                frame(&mut cx)?;
            }
        }
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.step_history(false, w, cx))
        })?;
        cx.run_until_parked();
        cx.update(|cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert!(book.grid_cell(0, 4, 5).unwrap().is_none());
            assert!(book.cell_style(0, 4, 5).is_none());
            assert_eq!(book.grid_cell(0, 4, 6).unwrap().unwrap().text, "Replace me");
            assert_eq!(book.cell_style(0, 5, 5).unwrap().fill, Some(0xffafaf));
            assert_eq!(
                book.cell_style(0, 5, 5).unwrap().number_format_code(),
                "0.0000"
            );
        });
        view.simulate_keystrokes(copy);
        frame(&mut cx)?;
        view.simulate_keystrokes("escape");
        frame(&mut cx)?;
        assert!(cx.update(|cx| editor.read(cx).sheets.copy_outline.is_none()));

        let column_header = view.debug_bounds("sheet-column-headers").unwrap().center();
        view.simulate_click(point(first.x, column_header.y), modifiers);
        frame(&mut cx)?;
        view.simulate_keystrokes(copy);
        frame(&mut cx)?;
        cx.update(|cx| {
            let outline = editor.read(cx).sheets.copy_outline.as_ref().unwrap();
            assert!(outline.range == CellRange::new((0, 1), (GRID_ROWS - 1, 1)));
            let item = cx.read_from_clipboard().unwrap();
            let copied = CopiedCells::from_clipboard(&item).unwrap();
            assert_eq!(copied.columns, 1);
            assert_eq!(copied.cells.len(), 5);
        });
        if output.is_some() {
            for _ in 0..14 {
                frame(&mut cx)?;
            }
        }
        view.simulate_event(ScrollEvent {
            position: first,
            delta: ScrollDelta::Pixels(point(px(0.), px(-440.))),
            ..Default::default()
        });
        frame(&mut cx)?;
        assert!(cx.update(|cx| editor.read(cx).sheets.grid.origin().0 > 5));
        assert!(frame(&mut cx)? > 0);
        if output.is_some() {
            for _ in 0..27 {
                frame(&mut cx)?;
            }
        }

        cx.update(|cx| editor.read(cx).sheets.grid.restore_offset((0., 0.)));
        frame(&mut cx)?;
        let row_header = view.debug_bounds("sheet-row-headers").unwrap().center();
        view.simulate_click(point(row_header.x, first.y), modifiers);
        frame(&mut cx)?;
        view.simulate_keystrokes(copy);
        frame(&mut cx)?;
        cx.update(|cx| {
            let outline = editor.read(cx).sheets.copy_outline.as_ref().unwrap();
            assert!(outline.range == CellRange::new((1, 0), (1, GRID_COLUMNS - 1)));
        });
        Ok(())
    }
}
