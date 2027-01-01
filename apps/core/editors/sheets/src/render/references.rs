use std::{ops::Range, time::Instant};

use gpui::{
    App, Context, CursorStyle, Focusable, HighlightStyle, Pixels, Point, Rgba, SharedString,
    Window, rgb,
};
use gpui_component::input::TextDecoration;
use skaf_sheets_engine::{
    FormulaReference, FormulaReferenceKind, FormulaReferenceSyntax, formula_reference_spans,
};

use super::{OfficeView, ranges::CellRange};
use crate::document::{GRID_COLUMNS, GRID_ROWS, Target, column_label};

type Cell = (u32, u32);

pub(super) fn reference_color(index: usize) -> Rgba {
    const COLORS: [u32; 8] = [
        0x2476cf, 0xc43844, 0x23804d, 0x7752ba, 0xb44226, 0x007f8a, 0xa33c94, 0x3c6490,
    ];
    rgb(COLORS[index % COLORS.len()])
}

pub(super) fn reference_text_color(index: usize, dark: bool) -> Rgba {
    let color = reference_color(index);
    if dark {
        color.blend(rgb(0xffffff).opacity(0.34))
    } else {
        color
    }
}

#[derive(Default)]
pub(crate) struct FormulaReferences {
    parsed: Option<(SharedString, Vec<FormulaReference>)>,
    viewport: ReferenceViewport,
    interaction: ReferenceInteraction,
}

#[derive(Default)]
enum ReferenceViewport {
    #[default]
    EditingSheet,
    Browsing {
        sheet: usize,
    },
}

#[derive(Default)]
enum ReferenceInteraction {
    #[default]
    Idle,
    Picked(PickedReference),
    Dragging {
        drag: ReferenceDrag,
        previous: Option<PickedReference>,
    },
}

impl ReferenceInteraction {
    fn picked(&self) -> Option<&PickedReference> {
        match self {
            Self::Idle => None,
            Self::Picked(picked) => Some(picked),
            Self::Dragging { previous, .. } => previous.as_ref(),
        }
    }

    fn drag(&self) -> Option<&ReferenceDrag> {
        match self {
            Self::Dragging { drag, .. } => Some(drag),
            _ => None,
        }
    }

    fn drag_mut(&mut self) -> Option<&mut ReferenceDrag> {
        match self {
            Self::Dragging { drag, .. } => Some(drag),
            _ => None,
        }
    }

    fn start_drag(&mut self, drag: ReferenceDrag) {
        let previous = match std::mem::take(self) {
            Self::Idle => None,
            Self::Picked(picked) => Some(picked),
            Self::Dragging { previous, .. } => previous,
        };
        *self = Self::Dragging { drag, previous };
    }

    fn finish_drag(&mut self) -> Option<ReferenceDrag> {
        match std::mem::take(self) {
            Self::Dragging { drag, previous } => {
                *self = previous.map_or(Self::Idle, Self::Picked);
                Some(drag)
            }
            phase => {
                *self = phase;
                None
            }
        }
    }
}

struct ReferenceDrag {
    started: Instant,
    sheet: usize,
    anchor: Cell,
    end: Cell,
    pointer_start: Point<Pixels>,
    initial_end: Cell,
    replace: Range<usize>,
    operation: ReferenceOperation,
    color_index: usize,
    kind: FormulaReferenceKind,
}

struct ExistingReference {
    syntax: FormulaReferenceSyntax,
    text: String,
    range: CellRange,
    cursor: CursorStyle,
}

enum ReferenceOperation {
    Pick,
    Resize(ExistingReference),
    Move {
        reference: ExistingReference,
        grabbed: Cell,
    },
}

impl ReferenceOperation {
    fn existing(&self) -> Option<&ExistingReference> {
        match self {
            Self::Pick => None,
            Self::Resize(reference) | Self::Move { reference, .. } => Some(reference),
        }
    }
}

impl ReferenceDrag {
    fn range(&self) -> CellRange {
        let range = CellRange::new(self.anchor, self.end);
        match self.kind {
            FormulaReferenceKind::Cells => range,
            FormulaReferenceKind::Rows => {
                CellRange::new((range.first.0, 0), (range.last.0, GRID_COLUMNS - 1))
            }
            FormulaReferenceKind::Columns => {
                CellRange::new((0, range.first.1), (GRID_ROWS - 1, range.last.1))
            }
        }
    }
}

pub(super) struct ReferenceOverlay {
    pub range: CellRange,
    pub span: Option<Range<usize>>,
    pub kind: FormulaReferenceKind,
    pub color_index: usize,
    pub passive: bool,
    pub animation_started: Option<Instant>,
}

struct PickedReference {
    sheet: usize,
    anchor: Cell,
    span: Range<usize>,
    text: String,
    kind: FormulaReferenceKind,
    animation_started: Option<Instant>,
}

impl PickedReference {
    fn can_replace(&self, text: &str, selection: &Range<usize>) -> bool {
        text.get(self.span.clone()) == Some(self.text.as_str())
            && (*selection == self.span
                || (selection.is_empty() && selection.start == self.span.end))
    }
}

impl OfficeView {
    pub(super) fn displayed_sheet(&self) -> usize {
        match self.formula_references.viewport {
            ReferenceViewport::EditingSheet => self.index,
            ReferenceViewport::Browsing { sheet } => sheet,
        }
    }

    pub(crate) fn browsing_formula_sheet(&self) -> bool {
        matches!(
            self.formula_references.viewport,
            ReferenceViewport::Browsing { .. }
        )
    }

    pub(super) fn editing_cell(&self, w: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(w)
            || self.sheets.grid.inline_active()
            || self.draft_changed(cx)
            || self.browsing_formula_sheet()
    }

    pub(super) fn editing_formula(&self, w: &Window, cx: &App) -> bool {
        self.can_edit_selected_cell()
            && self.editing_cell(w, cx)
            && self.input.read(cx).value().starts_with('=')
            && !self.selected_cell_uses_text_format()
    }

    pub(super) fn sync_formula_references(
        &mut self,
        dark: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_formula(w, cx) {
            let input = self.input.read(cx);
            let text = input.value();
            if let ReferenceInteraction::Picked(picked) = &self.formula_references.interaction
                && picked.animation_started.is_some()
                && !picked.can_replace(&text, &input.selected_range())
            {
                self.formula_references.interaction = ReferenceInteraction::Idle;
            }
            if self
                .formula_references
                .parsed
                .as_ref()
                .is_none_or(|(draft, _)| *draft != text)
            {
                let spans = formula_reference_spans(&text);
                self.formula_references.parsed = Some((text, spans));
            }
        } else {
            self.formula_references.parsed = None;
        }
        let dark_field = dark && !self.sheets.grid.inline_active();
        let decorations = self
            .formula_references
            .parsed
            .as_ref()
            .into_iter()
            .flat_map(|(_, spans)| spans)
            .enumerate()
            .map(|(index, reference)| {
                TextDecoration::new(
                    reference.span.clone(),
                    HighlightStyle {
                        color: Some(reference_text_color(index, dark_field).into()),
                        ..HighlightStyle::default()
                    },
                )
            })
            .collect::<Vec<_>>();
        if self.input.read(cx).decorations() != decorations {
            self.input
                .update(cx, |input, cx| input.set_decorations(decorations, cx));
        }
    }

    fn reference_slot(&self, w: &Window, cx: &App) -> Option<Range<usize>> {
        if !self.editing_formula(w, cx) {
            return None;
        }
        let input = self.input.read(cx);
        let text = input.value();
        let selection = input.selected_range();
        self.formula_references
            .interaction
            .picked()
            .filter(|picked| picked.can_replace(&text, &selection))
            .map(|picked| picked.span.clone())
            .or_else(|| insertion_slot(&text, selection))
    }

    pub(super) fn try_show_reference_sheet(
        &mut self,
        sheet: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if sheet == self.displayed_sheet()
            || (self.reference_slot(w, cx).is_none()
                && self.reference_overlays(sheet, w, cx).is_empty()
                && !self.browsing_formula_sheet())
            || !self
                .workbook_session()
                .is_some_and(|book| book.has_cell_grid(sheet))
        {
            return false;
        }
        if !self.browsing_formula_sheet() {
            self.origin = self.sheets.grid.origin();
            self.remember_sheet_view();
        }
        self.formula_references.viewport = if sheet == self.index {
            ReferenceViewport::EditingSheet
        } else {
            ReferenceViewport::Browsing { sheet }
        };
        self.show_sheet_grid(sheet, true, w, cx);
        // Keep the editor anchored on the original cell and show its draft in
        // the formula bar while another worksheet is in view.
        self.input.update(cx, |input, cx| input.focus(w, cx));
        cx.notify();
        true
    }

    pub(super) fn begin_formula_reference(
        &mut self,
        target: Target,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Target::Cell(sheet, row, column) = target else {
            return false;
        };
        self.begin_reference_pick(
            sheet,
            (row, column),
            extend,
            FormulaReferenceKind::Cells,
            w,
            cx,
        )
    }

    pub(super) fn begin_reference_pick(
        &mut self,
        sheet: usize,
        end: Cell,
        extend: bool,
        kind: FormulaReferenceKind,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(replace) = self.reference_slot(w, cx) else {
            return false;
        };
        let color_index = formula_reference_spans(&self.input.read(cx).value())
            .iter()
            .take_while(|reference| reference.span.start < replace.start)
            .count();
        let anchor = self
            .formula_references
            .interaction
            .picked()
            .filter(|picked| {
                extend && picked.sheet == sheet && picked.span == replace && picked.kind == kind
            })
            .map_or(end, |picked| picked.anchor);
        self.formula_references
            .interaction
            .start_drag(ReferenceDrag {
                started: cx.background_executor().now(),
                sheet,
                anchor,
                end,
                pointer_start: w.mouse_position(),
                initial_end: end,
                replace,
                operation: ReferenceOperation::Pick,
                color_index,
                kind,
            });
        cx.notify();
        true
    }

    pub(super) fn drag_formula_reference(
        &mut self,
        span: Range<usize>,
        pointer: Cell,
        opposite_corner: Option<Cell>,
        cursor: CursorStyle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.editing_formula(w, cx) {
            return;
        }
        let text = self.input.read(cx).value();
        let Some((color_index, reference)) = formula_reference_spans(&text)
            .into_iter()
            .enumerate()
            .find(|(_, reference)| reference.span == span)
        else {
            return;
        };
        let Some((sheet, first, last, kind)) = reference.syntax.direct() else {
            return;
        };
        let Some(sheet) = self.resolve_reference_sheet(sheet) else {
            return;
        };
        if sheet != self.displayed_sheet() {
            return;
        }
        let range = CellRange::new(first, last);
        let end = if opposite_corner.is_some() {
            pointer
        } else {
            range.last
        };
        let existing = ExistingReference {
            syntax: reference.syntax,
            text: text[span.clone()].to_owned(),
            range,
            cursor,
        };
        self.formula_references
            .interaction
            .start_drag(ReferenceDrag {
                started: cx.background_executor().now(),
                sheet,
                anchor: opposite_corner.unwrap_or(range.first),
                end,
                pointer_start: w.mouse_position(),
                initial_end: end,
                replace: span.clone(),
                operation: if opposite_corner.is_some() {
                    ReferenceOperation::Resize(existing)
                } else {
                    ReferenceOperation::Move {
                        reference: existing,
                        grabbed: pointer,
                    }
                },
                color_index,
                kind,
            });
        w.prevent_default();
        cx.notify();
    }

    pub(super) fn update_formula_reference(&mut self, end: Cell, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.formula_references.interaction.drag_mut() else {
            return false;
        };
        if let ReferenceOperation::Move { reference, grabbed } = &drag.operation {
            let moved = reference.range.dragged_from(*grabbed, end);
            if (drag.anchor, drag.end) != (moved.first, moved.last) {
                drag.anchor = moved.first;
                drag.end = moved.last;
                cx.notify();
            }
        } else if drag.end != end {
            drag.end = end;
            cx.notify();
        }
        true
    }

    pub(super) fn cancel_formula_reference_drag(&mut self) -> bool {
        self.formula_references.interaction.finish_drag().is_some()
    }

    pub(super) fn formula_drag_endpoint(
        &self,
        pointer: Point<Pixels>,
        hit: Option<Cell>,
    ) -> Option<Cell> {
        let drag = self.formula_references.interaction.drag()?;
        if pointer == drag.pointer_start {
            return Some(match &drag.operation {
                ReferenceOperation::Move { grabbed, .. } => *grabbed,
                ReferenceOperation::Pick | ReferenceOperation::Resize(_) => drag.initial_end,
            });
        }
        hit
    }

    pub(super) fn formula_reference_drag_cursor(&self) -> Option<CursorStyle> {
        Some(
            self.formula_references
                .interaction
                .drag()?
                .operation
                .existing()?
                .cursor,
        )
    }

    pub(super) fn dragging_formula_reference(&self) -> bool {
        self.formula_references.interaction.drag().is_some()
    }

    pub(super) fn insert_formula_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.formula_references.interaction.finish_drag() else {
            return;
        };
        let Some(name) = self
            .workbook_session()
            .and_then(|book| book.sheet_names().get(drag.sheet))
        else {
            return;
        };
        let range = drag.range();
        let text = if let Some(reference) = drag.operation.existing() {
            if self.input.read(cx).value().get(drag.replace.clone())
                != Some(reference.text.as_str())
            {
                cx.notify();
                return;
            }
            if range == reference.range {
                cx.notify();
                return;
            }
            let Some(text) = reference.syntax.relocate(range.first, range.last) else {
                return;
            };
            text
        } else {
            format_reference(
                (drag.sheet != self.index).then_some(name.as_str()),
                range,
                drag.kind,
            )
        };
        let span = drag.replace.start..drag.replace.start + text.len();
        self.input.update(cx, |input, cx| {
            input.set_selected_range(drag.replace, cx);
            input.replace(text.clone(), w, cx);
            input.focus(w, cx);
        });
        self.formula_references.interaction = ReferenceInteraction::Picked(PickedReference {
            sheet: drag.sheet,
            anchor: drag.anchor,
            span,
            text,
            kind: drag.kind,
            animation_started: matches!(drag.operation, ReferenceOperation::Pick)
                .then_some(drag.started),
        });
        cx.notify();
    }

    fn resolve_reference_sheet(&self, name: Option<&str>) -> Option<usize> {
        match name {
            None => Some(self.index),
            Some(name) => self
                .workbook_session()?
                .sheet_names()
                .iter()
                .position(|sheet| sheet.eq_ignore_ascii_case(name)),
        }
    }

    pub(super) fn reference_overlays(
        &self,
        sheet: usize,
        w: &Window,
        cx: &App,
    ) -> Vec<ReferenceOverlay> {
        if !self.editing_formula(w, cx) {
            return Vec::new();
        }
        let input = self.input.read(cx);
        let draft = input.value();
        let freshly_parsed;
        let references = match self.formula_references.parsed.as_ref() {
            Some((cached, references)) if *cached == draft => references,
            _ => {
                freshly_parsed = formula_reference_spans(&draft);
                &freshly_parsed
            }
        };
        let drag = self.formula_references.interaction.drag();
        let selection = input.selected_range();
        let active_pick = match &self.formula_references.interaction {
            ReferenceInteraction::Picked(picked)
                if picked.sheet == sheet && picked.can_replace(&draft, &selection) =>
            {
                picked
                    .animation_started
                    .map(|started| (&picked.span, started))
            }
            _ => None,
        };
        let mut overlays = references
            .iter()
            .enumerate()
            .filter_map(|(color_index, reference)| {
                if drag.is_some_and(|drag| drag.replace == reference.span) {
                    return None;
                }
                let (reference_sheet, first, last, kind, passive) =
                    if let Some((name, first, last, kind)) = reference.syntax.direct() {
                        (
                            self.resolve_reference_sheet(name)?,
                            first,
                            last,
                            kind,
                            false,
                        )
                    } else {
                        let ((sheet, r1, c1), (last_sheet, r2, c2)) =
                            self.named_range_target(reference.syntax.name()?)?;
                        if sheet != last_sheet {
                            return None;
                        }
                        (sheet, (r1, c1), (r2, c2), FormulaReferenceKind::Cells, true)
                    };
                (sheet == reference_sheet).then_some(ReferenceOverlay {
                    range: CellRange::new(first, last),
                    span: Some(reference.span.clone()),
                    kind,
                    color_index,
                    passive,
                    animation_started: active_pick
                        .filter(|(span, _)| **span == reference.span)
                        .map(|(_, started)| started),
                })
            })
            .collect::<Vec<_>>();
        // Put the reference under the formula caret on top when outlines overlap.
        overlays.sort_by_key(|overlay| {
            overlay
                .span
                .as_ref()
                .is_some_and(|span| span.start <= selection.start && selection.end <= span.end)
        });
        if let Some(drag) = drag.filter(|drag| drag.sheet == sheet) {
            overlays.push(ReferenceOverlay {
                range: drag.range(),
                span: None,
                kind: drag.kind,
                color_index: drag.color_index,
                passive: false,
                animation_started: Some(drag.started),
            });
        }
        overlays
    }

    pub(crate) fn finish_formula_references(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let refs = std::mem::take(&mut self.formula_references);
        if matches!(refs.viewport, ReferenceViewport::Browsing { .. }) {
            self.show_sheet_grid(self.index, true, w, cx);
        }
    }
}

fn insertion_slot(text: &str, selection: Range<usize>) -> Option<Range<usize>> {
    let before = text.get(..selection.start)?;
    let after = text.get(selection.end..)?;
    if !before.starts_with('=') {
        return None;
    }
    let mut quoted = None;
    let mut chars = before.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(quote) = quoted {
            if ch == quote && chars.next_if_eq(&quote).is_none() {
                quoted = None;
            }
        } else if matches!(ch, '"' | '\'') {
            quoted = Some(ch);
        }
    }
    let operand_separator = |ch| {
        matches!(
            ch,
            '=' | '+' | '-' | '*' | '/' | '^' | '&' | '<' | '>' | '(' | ',' | ';' | ':'
        )
    };
    (quoted.is_none()
        && before.trim_end().ends_with(operand_separator)
        && after
            .trim_start()
            .chars()
            .next()
            .is_none_or(|ch| ch == ')' || ch == '%' || (ch != '(' && operand_separator(ch))))
    .then_some(selection)
}

fn format_reference(sheet: Option<&str>, range: CellRange, kind: FormulaReferenceKind) -> String {
    let mut reference = String::new();
    if let Some(sheet) = sheet {
        let plain = sheet.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
            && sheet
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.'));
        if plain {
            reference.push_str(sheet);
        } else {
            reference.push('\'');
            reference.push_str(&sheet.replace('\'', "''"));
            reference.push('\'');
        }
        reference.push('!');
    }
    let address = |(row, column): Cell| match kind {
        FormulaReferenceKind::Cells => format!("{}{}", column_label(column), row + 1),
        FormulaReferenceKind::Rows => (row + 1).to_string(),
        FormulaReferenceKind::Columns => column_label(column),
    };
    reference.push_str(&address(range.first));
    if kind != FormulaReferenceKind::Cells || range.last != range.first {
        reference.push(':');
        reference.push_str(&address(range.last));
    }
    reference
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PreparedOffice, Root};
    use gpui::{
        AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size,
    };
    use gpui_component::input::Position;
    use skaf_sheets_engine::{CellValue, WorkbookSession};

    #[test]
    fn picking_requires_an_operand_position_and_quotes_sheet_names() {
        assert_eq!(insertion_slot("=SUM()", 5..5), Some(5..5));
        assert_eq!(insertion_slot("=A1+B2", 4..6), Some(4..6));
        assert_eq!(insertion_slot("=A1+B2", 6..6), None);
        assert_eq!(insertion_slot("=\"a+b\"", 4..4), None);
        assert_eq!(insertion_slot("='a+b'!C1", 4..4), None);
        assert_eq!(
            format_reference(
                Some("Year's data"),
                CellRange::new((2, 3), (0, 1)),
                FormulaReferenceKind::Cells
            ),
            "'Year''s data'!B1:D3",
        );
    }

    #[gpui::test]
    fn clicks_and_drags_pick_references_without_leaving_the_formula_cell(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("formula-references.xlsx");
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        let second_sheet = book.add_sheet().unwrap();
        book.set_cell(0, 0, 0, CellValue::Number(3.)).unwrap();
        book.set_cell(0, 1, 0, CellValue::Number(4.)).unwrap();
        book.set_cell(second_sheet, 0, 1, CellValue::Number(12.))
            .unwrap();
        let second_name = book.sheet_names()[second_sheet].clone();
        std::fs::write(&path, book.save_bytes().unwrap()).unwrap();
        let prepared = PreparedOffice::open(path).unwrap();

        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let workbook = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(workbook.clone());
            Root::new(workbook, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        draw(&mut view);

        let d1 = view.debug_bounds("sheet-cell-D1").unwrap().center();
        view.simulate_click(d1, Modifiers::default());
        view.simulate_keystrokes("f2");
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.input.update(cx, |input, cx| {
                    input.set_value("=SUM()", w, cx);
                    input.set_cursor_position(Position::new(0, 5), w, cx);
                });
            });
        });
        draw(&mut view);
        let a1 = view.debug_bounds("sheet-cell-A1").unwrap().center();
        let a2 = view.debug_bounds("sheet-cell-A2").unwrap().center();
        view.simulate_click(a1, Modifiers::default());
        draw(&mut view);
        view.update(|w, cx| {
            let book = editor.read(cx);
            assert_eq!(book.input.read(cx).value().as_str(), "=SUM(A1)");
            let overlays = book.reference_overlays(0, w, cx);
            assert_eq!(overlays.len(), 1);
            assert!(overlays[0].animation_started.is_some());
        });
        view.simulate_mouse_down(a1, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_move(a2, MouseButton::Left, Modifiers::default());
        draw(&mut view);
        let drag_started = view.update(|w, cx| {
            let overlays = editor.read(cx).reference_overlays(0, w, cx);
            assert_eq!(overlays.len(), 1);
            assert!(overlays[0].range == CellRange::new((0, 0), (1, 0)));
            overlays[0].animation_started.unwrap()
        });
        view.simulate_mouse_up(a2, MouseButton::Left, Modifiers::default());
        draw(&mut view);
        view.update(|w, cx| {
            let book = editor.read(cx);
            assert_eq!(book.selection, Some(Target::Cell(0, 0, 3)));
            assert_eq!(book.input.read(cx).value().as_str(), "=SUM(A1:A2)");
            let overlays = book.reference_overlays(0, w, cx);
            assert_eq!(overlays.len(), 1);
            assert!(overlays[0].range == CellRange::new((0, 0), (1, 0)));
            assert_eq!(overlays[0].animation_started, Some(drag_started));
        });
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|_, cx| {
            assert_eq!(
                editor.read(cx).value(Target::Cell(0, 0, 3)).unwrap().text,
                "7"
            );
        });

        view.simulate_keystrokes("f2");
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.input.update(cx, |input, cx| {
                    input.set_value("=", w, cx);
                    input.set_cursor_position(Position::new(0, 1), w, cx);
                });
            });
        });
        draw(&mut view);
        let tab = view.debug_bounds("worksheet-tab-1").unwrap().center();
        view.simulate_click(tab, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.displayed_sheet(), second_sheet);
            assert_eq!(book.selection, Some(Target::Cell(0, 1, 3)));
        });
        let b1 = view.debug_bounds("sheet-cell-B1").unwrap().center();
        view.simulate_click(b1, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            assert_eq!(
                editor.read(cx).input.read(cx).value().as_str(),
                format!("={second_name}!B1")
            );
        });
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.displayed_sheet(), 0);
            assert_eq!(book.value(Target::Cell(0, 1, 3)).unwrap().text, "12");
            assert_eq!(book.selection, Some(Target::Cell(0, 2, 3)));
        });

        view.simulate_keystrokes("f2");
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.input.update(cx, |input, cx| {
                    input.set_value("=", w, cx);
                    input.set_cursor_position(Position::new(0, 1), w, cx);
                });
            });
        });
        draw(&mut view);
        let tab = view.debug_bounds("worksheet-tab-1").unwrap().center();
        view.simulate_click(tab, Modifiers::default());
        draw(&mut view);
        let b1 = view.debug_bounds("sheet-cell-B1").unwrap().center();
        view.simulate_click(b1, Modifiers::default());
        view.simulate_keystrokes("escape");
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.displayed_sheet(), 0);
            assert_eq!(book.selection, Some(Target::Cell(0, 2, 3)));
            assert!(book.value(Target::Cell(0, 2, 3)).is_none());
            assert!(!book.draft_changed(cx));
        });
    }
}
