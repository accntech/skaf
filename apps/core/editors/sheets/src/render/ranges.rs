//! Range selection, spreadsheet clipboard exchange, and atomic edits.
use std::{collections::BTreeMap, time::Instant};

use anyhow::{Result, ensure};
use gpui::{
    App, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, PromptButton,
    PromptLevel, Styled, WeakEntity, Window, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use serde::{Deserialize, Serialize};
use skaf_sheets_engine::{
    AutofillMode, AutofillValue, CellEdit, CellMerge, CellState, CellStyle, CellValue, MergeMode,
    SheetLayout, WorkbookSession, translate_formula,
};

use crate::{
    OfficeView,
    document::{CellKind, DraftValue, Edits, GRID_COLUMNS, GRID_ROWS, Target, column_label},
    history::Entry,
};

const MAX_CELLS: usize = 16_384;
const MAX_CLIPBOARD_BYTES: usize = 8 << 20;
const MAX_CLIPBOARD_METADATA_BYTES: usize = 24 << 20;
const SHEET_CLIPBOARD_FORMAT: &str = "skaf-sheet-clipboard-v1";

pub(super) type Position = (u32, u32);

pub(super) struct CopyOutline {
    pub(super) sheet: String,
    pub(super) range: CellRange,
    pub(super) started: Instant,
}

#[derive(Serialize, Deserialize)]
struct CopiedCells {
    format: String,
    columns: u32,
    cells: Vec<CopiedCell>,
}

#[derive(Serialize, Deserialize)]
struct CopiedCell {
    value: DraftValue,
    style: CellStyle,
}

#[derive(Clone, Copy)]
pub(super) enum FillDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InsertAxis {
    Down,
    Right,
}

impl InsertAxis {
    // Use (distance along the shift, lane) so the same plan handles rows and columns.
    fn coordinates(self, (first, second): Position) -> Position {
        match self {
            Self::Down => (first, second),
            Self::Right => (second, first),
        }
    }

    fn shifted_cell(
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    fn overlaps_merge(self, merge: &CellMerge) -> bool {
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
            Ok((edits, selection)) => self.apply_cell_batch(edits, Vec::new(), selection, w, cx),
            Err(error) => self.set_sheet_error(error, cx),
        }
    }

    pub(super) fn validate_auto_sum(&self, range: CellRange) -> Result<()> {
        let book = self.workbook_session().ok_or_else(|| anyhow::anyhow!("Open a worksheet first."))?;
        grouped_auto_sum_edits(book, &self.grouped_worksheet_targets(), self.trim_full_axis_range(range, false)).map(|_| ())
    }

    pub(crate) fn copy_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.focused_input(w, cx) {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let clipboard_range = self.trim_full_axis_range(range, true);
        match copy_range(book, self.index, clipboard_range) {
            Ok(item) => {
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
                    sheet: book.sheet_names()[self.index].clone(),
                    range: outline_range,
                    started: cx.background_executor().now(),
                });
                cx.write_to_clipboard(item);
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
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let result = if let Some(copied) = CopiedCells::from_clipboard(&item) {
            copied.paste_at(range.first)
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
                self.apply_cell_batch(edits, styles, CellRange::new(range.first, last), w, cx);
            }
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
        self.apply_cell_batch(edits, Vec::new(), range, w, cx);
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
        self.apply_cell_batch(Vec::new(), styles, destination, w, cx);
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
        if !copy && insert.is_none() && range_positions(destination).any(|(row, column)| {
            !source.contains((row, column))
                && book.cell(sheet, row, column).is_ok_and(|cell| cell.state != CellState::Blank)
        }) {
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
        match transfer_edits(book, self.index, source, destination, copy, insert) {
            Ok((edits, styles, destination)) if !edits.is_empty() => {
                self.sheets.copy_outline = None;
                let movement = (!copy || insert.is_some()).then_some(DragMovement {
                    source, destination, copy, insert,
                });
                self.commit_cell_batch(
                    CellBatchOperation::Edits { changes: edits, styles, movement },
                    destination, w, cx,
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

    fn set_sheet_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status = Some((true, error.to_string()));
        cx.notify();
    }

    fn apply_cell_batch(
        &mut self,
        changes: CellBatch,
        styles: CellStyles,
        selection: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_batch(
            CellBatchOperation::Edits {
                changes,
                styles,
                movement: None,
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
        let sheet = self.index;
        let sheets = self.grouped_worksheet_targets();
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
                    } => (changes, styles, movement),
                    CellBatchOperation::Fill { options, .. } if sheets.len() > 1 => {
                        apply_grouped_fill(&mut book, &sheets, options)?;
                        return Ok(book);
                    }
                    CellBatchOperation::Fill { options, .. } => {
                        let (changes, styles) = fill_edits_with_pattern(
                            &book,
                            sheet,
                            options.source,
                            options.expanded,
                            options.direction,
                            options.pattern,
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
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    if let Some(before) = pre_fill {
                        view.history.step(previous, weight, false);
                        let weight = before.snapshot_weight();
                        view.history.apply(before, weight);
                    } else {
                        view.history.apply(previous, weight);
                    }
                    // Keep the active cell when it is a corner of the result.
                    // Refresh the previous cell first so change tracking never treats
                    // the batch's result as a pending toolbar or formula-bar edit.
                    view.refresh_input(w, cx);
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

fn fill_edits_with_pattern(
    book: &WorkbookSession,
    sheet: usize,
    source: CellRange,
    expanded: CellRange,
    direction: FillDirection,
    pattern: FillPattern,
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
        for destination in destinations.clone() {
            let offset = (i64::from(destination) - i64::from(source_first)).rem_euclid(period);
            let from = position(line, source_first + offset as u32);
            let to = position(line, destination);
            if let Some(seed) = values.get(offset as usize) {
                let value = match (seed, series.remove(&to)) {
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

fn copy_range(book: &WorkbookSession, sheet: usize, range: CellRange) -> Result<ClipboardItem> {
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
                style: style.clone(),
            });
        }
    }
    let metadata = serde_json::to_string(&CopiedCells {
        format: SHEET_CLIPBOARD_FORMAT.to_owned(),
        columns,
        cells,
    })?;
    ensure!(
        metadata.len() <= MAX_CLIPBOARD_METADATA_BYTES,
        "The copied cells contain too much clipboard data."
    );
    Ok(ClipboardItem::new_string_with_metadata(text, metadata))
}

impl CopiedCells {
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
            && copied.cells.len().is_multiple_of(columns))
            .then_some(copied)
    }

    fn paste_at(self, start: Position) -> Result<(CellBatch, Position, CellStyles)> {
        let height = self.cells.len() as u32 / self.columns;
        let last = paste_end(start, height, self.columns)?;
        let mut edits = Vec::with_capacity(self.cells.len());
        let mut styles = Vec::with_capacity(self.cells.len());
        for (index, CopiedCell { value, mut style }) in self.cells.into_iter().enumerate() {
            let row = start.0 + index as u32 / self.columns;
            let column = start.1 + index as u32 % self.columns;
            // Styles without a known number format display as General in the source workbook.
            if style.num_fmt.is_none() {
                style.set_builtin_number_format(0);
            }
            edits.push((row, column, value));
            styles.push((row, column, style));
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
                    None => anyhow::bail!("A quoted clipboard cell is incomplete."),
                }
            }
            ensure!(
                chars
                    .peek()
                    .is_none_or(|ch| matches!(ch, '\t' | '\r' | '\n')),
                "Unexpected text after a quoted clipboard cell."
            );
        } else {
            while let Some(ch) = chars.next_if(|ch| !matches!(ch, '\t' | '\r' | '\n')) {
                value.push(ch);
            }
        }
        count += 1;
        ensure!(
            count <= MAX_CELLS,
            "Paste at most {MAX_CELLS} cells at a time."
        );
        row.push(value);
        match chars.next() {
            Some('\t') => continue,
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
            _ => anyhow::bail!("Invalid worksheet clipboard data."),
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
            fill_edits_with_pattern(
                book,
                sheet,
                options.source,
                options.expanded,
                options.direction,
                options.pattern,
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
        height > 0 && width > 0 && height <= GRID_ROWS - start.0 && width <= GRID_COLUMNS - start.1,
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

        cx.update(ui::init);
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
