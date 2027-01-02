use std::{
    cell::Cell,
    collections::BTreeSet,
    ops::{Range, RangeInclusive},
    rc::Rc,
};

use gpui::{
    Anchor, App, Context, IntoElement, KeyDownEvent, Keystroke, Window, anchored, deferred,
    prelude::*, px,
};
use gpui_base::{Radio, RadioGroup};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{
    FormulaReferenceKind, FunctionHelp, formula_reference_spans, function_library,
};
use ui::surface::SurfaceExt as _;

use super::{GridAxis, OfficeView, Position, Target};
use crate::document::{CellKind, DraftValue, GRID_COLUMNS, GRID_ROWS};
use crate::render::{
    SheetRepeat, SheetTool,
    ranges::{CellRange, InsertAxis},
    sheet_format::SheetFormatShortcut,
    sheets::document_properties::completion_options,
};

#[derive(Clone, Copy)]
enum ShortcutChoiceLayout {
    List,
    Radio,
}

#[derive(Clone, Copy)]
enum RegionEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl RegionEdge {
    fn is_row(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

fn expand_region(
    anchor: Position,
    within_limit: impl Fn(CellRange) -> bool,
    mut occupied: impl FnMut(RegionEdge, u32, RangeInclusive<u32>) -> bool,
) -> Option<CellRange> {
    let mut region = CellRange::new(anchor, anchor);
    loop {
        let previous = region;
        if region.first.0 > 0
            && occupied(
                RegionEdge::Top,
                region.first.0 - 1,
                region.first.1..=region.last.1,
            )
        {
            region.first.0 -= 1;
        }
        if region.last.0 < GRID_ROWS - 1
            && occupied(
                RegionEdge::Bottom,
                region.last.0 + 1,
                region.first.1..=region.last.1,
            )
        {
            region.last.0 += 1;
        }
        if region.first.1 > 0
            && occupied(
                RegionEdge::Left,
                region.first.1 - 1,
                region.first.0..=region.last.0,
            )
        {
            region.first.1 -= 1;
        }
        if region.last.1 < GRID_COLUMNS - 1
            && occupied(
                RegionEdge::Right,
                region.last.1 + 1,
                region.first.0..=region.last.0,
            )
        {
            region.last.1 += 1;
        }
        if !within_limit(region) {
            return None;
        }
        if region == previous {
            return Some(region);
        }
    }
}

enum FormulaSuggestion {
    Function(&'static FunctionHelp),
    NamedRange(String),
}

impl FormulaSuggestion {
    fn name(&self) -> &str {
        match self {
            Self::Function(function) => &function.name,
            Self::NamedRange(name) => name,
        }
    }

    fn insertion(&self) -> String {
        match self {
            Self::Function(function) => format!("{}(", function.name),
            Self::NamedRange(name) => name.clone(),
        }
    }
}

impl OfficeView {
    pub(super) fn grid_shortcut(
        &mut self,
        event: &KeyDownEvent,
        anchor: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let m = event.keystroke.modifiers;
        let primary = m.secondary(cx);
        let plain = !m.control && !m.platform && !m.alt && !m.shift;
        match key {
            "g" if primary && !m.alt && !m.shift => self.focus_sheet_address(w, cx),
            "f5" if plain => self.focus_sheet_address(w, cx),
            "f3" if !m.alt && !m.control && !m.platform && m.shift => {
                SheetTool::Functions.invoke(self, w, cx);
            }
            "f2" if m.shift && !m.alt && (!m.control || !m.platform) => {
                self.open_sheet_comment_from_keyboard(
                    Target::Cell(self.index, anchor.0, anchor.1),
                    m.control || m.platform,
                    w,
                    cx,
                );
            }
            "u" if m.control && m.shift && !m.alt && !m.platform => self.toggle_formula_bar(cx),
            "u" if cx.platform_info().is_mac()
                && m.control
                && !m.shift
                && !m.alt
                && !m.platform =>
            {
                self.focus_cell_editor(w, cx);
            }
            "=" if m.alt && !m.control && !m.platform && !m.shift => {
                SheetTool::AutoSum.invoke(self, w, cx);
            }
            "t" if cx.platform_info().is_mac() && m.platform && m.shift && !m.alt && !m.control => {
                SheetTool::AutoSum.invoke(self, w, cx);
            }
            "`" if m.control && !m.platform && !m.alt && !m.shift => {
                self.sheets.show_formulas = !self.sheets.show_formulas;
                cx.notify();
            }
            "a" if primary && !m.alt && !m.shift => self.select_current_region(anchor, w, cx),
            "space" if m.shift && !m.alt && !m.control && !m.platform => {
                self.select_axis_shortcut(GridAxis::Row, anchor, w, cx);
            }
            "space" if m.control && !m.alt && !m.shift && !m.platform => {
                self.select_axis_shortcut(GridAxis::Column, anchor, w, cx);
            }
            "end" if (m.control || primary) && !m.alt => {
                let last = self.last_used_cell();
                self.move_grid_shortcut(anchor, last, m.shift, w, cx);
            }
            "pageup" | "pagedown" if m.alt && !m.control && !m.platform => {
                let scroll = &self.sheets.grid.scroll;
                let default_col = scroll.col_axis.borrow().default_size.max(1.0);
                let page = (f64::from(f32::from(scroll.bounds.get().size.width))
                    / scroll.scale()
                    / default_col)
                    .floor()
                    .max(1.) as i32;
                let delta = if key == "pageup" { -page } else { page };
                let from = if m.shift {
                    self.sheets.grid.selection_end().unwrap_or(anchor)
                } else {
                    anchor
                };
                let to = self.step_grid_position(from, 0, delta);
                self.move_grid_shortcut(anchor, to, m.shift, w, cx);
            }
            "down" if m.alt && !m.control && !m.platform && !m.shift => {
                if !self.open_sheet_filter(anchor, w, cx) {
                    self.open_cell_value_list(anchor, w, cx);
                }
            }
            "l" if m.control && m.shift && !m.alt && !m.platform => {
                self.toggle_sheet_filter(anchor, w, cx);
            }
            "f" if cx.platform_info().is_mac() && m.platform && m.shift && !m.alt && !m.control => {
                self.toggle_sheet_filter(anchor, w, cx);
            }
            "f9" if !m.platform
                && (!m.alt && !m.control || cx.platform_info().is_mac() && m.alt && m.control) =>
            {
                if m.shift {
                    self.recalculate_current_sheet(w, cx);
                } else {
                    self.recalculate_open_workbooks(w, cx);
                }
            }
            "enter" if m.alt && !m.shift => {
                if self.can_edit_cell_formula() {
                    self.focus_cell_editor(w, cx);
                    self.input
                        .update(cx, |input, cx| input.replace("\n", w, cx));
                }
            }
            "0" if m.platform && m.alt && !m.control && !m.shift => {
                self.format_sheet_shortcut(SheetFormatShortcut::OutsideBorder, w, cx);
            }
            "-" if m.platform && m.alt && !m.control && !m.shift => {
                self.format_sheet_shortcut(SheetFormatShortcut::ClearBorders, w, cx);
            }
            "f4" if plain => self.repeat_last_sheet_action(anchor, w, cx),
            "e" if m.control && !m.shift && !m.alt && !m.platform => self.flash_fill(w, cx),
            // macOS can report the resulting plus without a Shift modifier.
            "+" | "=" if (m.control || primary) && !m.alt
                && (key == "+" || m.shift || m.platform && primary) => {
                self.show_cell_shift(true, w, cx);
            }
            "-" if (m.control || primary) && !m.shift && !m.alt => {
                self.show_cell_shift(false, w, cx);
            }
            "x" if primary && !m.alt && !m.shift => self.cut_cells(w, cx),
            "v" if !m.shift && m.control && (m.alt || m.platform) => {
                self.show_paste_special(w, cx);
            }
            "'" | "\"" if m.control && !m.platform && !m.alt => {
                self.copy_cell_above(m.shift || key == "\"", w, cx);
            }
            ";" | ":" if !m.alt && (m.control || (cx.platform_info().is_mac() && m.platform)) => {
                let time = m.shift || key == ":" || m.platform;
                self.insert_current_date_or_time(time, w, cx);
            }
            _ => {
                let Some(format) = formatting_shortcut(&event.keystroke, primary) else {
                    return false;
                };
                self.format_sheet_shortcut(format, w, cx);
            }
        }
        true
    }

    pub(in crate::render) fn cell_edit_shortcut(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = event.keystroke.modifiers;
        if !m.alt
            && !m.control
            && !m.platform
            && !m.shift
            && self.function_suggestion_key(event.keystroke.key.as_str(), w, cx)
        {
            return true;
        }
        match event.keystroke.key.as_str() {
            "u" if m.control && m.shift && !m.alt && !m.platform => self.toggle_formula_bar(cx),
            "enter" if m.alt && !m.shift => self
                .input
                .update(cx, |input, cx| input.replace("\n", w, cx)),
            "enter"
                if !m.alt
                    && m.shift
                    && (m.control || (m.platform && cx.platform_info().is_mac())) =>
            {
                self.commit_legacy_array(w, cx);
            }
            "enter"
                if !m.alt
                    && !m.shift
                    && (m.control || (m.platform && cx.platform_info().is_mac())) =>
            {
                self.commit_entry_to_selection(w, cx);
            }
            "enter" if !m.alt && !m.control && !m.platform => {
                self.commit_and_step(if m.shift { -1 } else { 1 }, 0, w, cx);
            }
            "'" | "\"" if m.control && !m.platform && !m.alt => {
                self.copy_cell_above_into_editor(m.shift || event.keystroke.key == "\"", w, cx);
            }
            ";" | ":" if !m.alt && (m.control || (cx.platform_info().is_mac() && m.platform)) => {
                let time = m.shift || event.keystroke.key == ":" || m.platform;
                self.insert_date_or_time_into_editor(time, w, cx);
            }
            "f4" if !m.alt && !m.control && !m.platform && !m.shift => {
                return self.cycle_formula_reference(w, cx);
            }
            "t" if cx.platform_info().is_mac()
                && m.platform
                && !m.alt
                && !m.control
                && !m.shift =>
            {
                return self.cycle_formula_reference(w, cx);
            }
            "f3" if !m.alt && !m.control && !m.platform && !m.shift => {
                return self.show_paste_name(w, cx);
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn show_cell_shift(&mut self, insert: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.selected_range() else {
            return;
        };
        if !self.allow_navigation(cx) {
            return;
        }
        let (rows, columns) = range.dimensions();
        if rows == GRID_ROWS || columns == GRID_COLUMNS {
            let axis = if columns == GRID_COLUMNS {
                InsertAxis::Down
            } else {
                InsertAxis::Right
            };
            self.shift_cells(range, axis, insert, w, cx);
            return;
        }
        let rows = CellRange::new((range.first.0, 0), (range.last.0, GRID_COLUMNS - 1));
        let columns = CellRange::new((0, range.first.1), (GRID_ROWS - 1, range.last.1));
        let choices = if insert {
            [
                "Shift cells right",
                "Shift cells down",
                "Entire row",
                "Entire column",
            ]
        } else {
            [
                "Shift cells left",
                "Shift cells up",
                "Entire row",
                "Entire column",
            ]
        };
        self.show_shortcut_choices(
            "sheets-shift-cells",
            (
                if insert { "Insert" } else { "Delete" },
                ShortcutChoiceLayout::Radio,
            ),
            choices.into_iter().map(String::from).collect(),
            w,
            cx,
            move |view, _, choice, w, cx| {
                let (range, axis) = match choice.as_str() {
                    "Entire row" => (rows, InsertAxis::Down),
                    "Entire column" => (columns, InsertAxis::Right),
                    "Shift cells down" | "Shift cells up" => (range, InsertAxis::Down),
                    _ => (range, InsertAxis::Right),
                };
                view.shift_cells(range, axis, insert, w, cx);
            },
        );
    }

    fn show_paste_name(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.editing_formula(w, cx) {
            return false;
        }
        self.pick_sheet_formula_name(w, cx)
    }

    pub(in crate::render) fn use_sheet_name_in_formula(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_use_sheet_name_in_formula(cx) {
            self.pick_sheet_formula_name(w, cx);
        }
    }

    pub(in crate::render) fn can_use_sheet_name_in_formula(&self, cx: &App) -> bool {
        self.can_edit_selected_cell()
            && !self.browsing_formula_sheet()
            && !self.selected_cell_uses_text_format()
            && (!self.draft_changed(cx) || self.input.read(cx).value().starts_with('='))
            && self.workbook_session().is_some_and(|book| {
                book.named_ranges().iter().any(|range| {
                    range.scope.is_none() || range.scope == Some(self.index)
                })
            })
    }

    fn pick_sheet_formula_name(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(book) = self.workbook_session() else {
            return false;
        };
        let mut names = book
            .named_ranges()
            .iter()
            .filter(|range| range.scope.is_none() || range.scope == Some(self.index))
            .map(|range| range.name.clone())
            .collect::<Vec<_>>();
        names.sort_unstable();
        names.dedup();
        if names.is_empty() {
            return false;
        }
        let target = self.selection;
        let selection = self.editing_formula(w, cx).then(|| self.input.read(cx).selected_range());
        self.show_shortcut_choices(
            "sheets-paste-name",
            ("Paste Name", ShortcutChoiceLayout::List),
            names,
            w,
            cx,
            move |view, _, name, w, cx| {
                if view.selection != target || !view.can_edit_cell_formula() {
                    return;
                }
                if let Some(selection) = selection.clone() {
                    view.input.update(cx, |input, cx| {
                        input.focus(w, cx);
                        input.set_selected_range(selection, cx);
                        input.replace(name, w, cx);
                    });
                } else if !view.draft_changed(cx) {
                    view.start_typed_cell_edit(&format!("={name}"), w, cx);
                }
            },
        );
        true
    }

    pub(super) fn open_cell_value_list(
        &mut self,
        anchor: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(book) = self.workbook_session() else {
            return false;
        };
        let options = book
            .validation_list(self.index, anchor.0, anchor.1)
            .unwrap_or_else(|| {
                book.occupied_cell_positions(self.index, 0, GRID_ROWS - 1)
                    .filter(|&(_, col)| col == anchor.1)
                    .filter_map(|(row, col)| book.grid_cell(self.index, row, col).ok().flatten())
                    .filter(|cell| cell.kind == CellKind::Text && !cell.text.is_empty())
                    .map(|cell| cell.text)
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .map(|text| skaf_sheets_engine::GridCell {
                        text,
                        kind: CellKind::Text,
                    })
                    .collect()
            });
        if options.is_empty() {
            return false;
        }
        let target = Target::Cell(self.index, anchor.0, anchor.1);
        self.show_shortcut_choices(
            "sheets-cell-values",
            ("Pick from Drop-down List", ShortcutChoiceLayout::List),
            options.iter().map(|cell| cell.text.clone()).collect(),
            w,
            cx,
            move |view, index, _, w, cx| {
                let cell = &options[index];
                match DraftValue::parse(cell.text.clone(), cell.kind) {
                    Ok(value) => view.stage(target, value, w, cx),
                    Err(error) => view.set_sheet_error(error, cx),
                }
            },
        );
        true
    }

    fn show_shortcut_choices(
        &mut self,
        id: &'static str,
        (title, layout): (&'static str, ShortcutChoiceLayout),
        choices: Vec<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut Self, usize, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let colors = ui::palette(cx);
        let selected = Rc::new(Cell::new(0));
        let choices = Rc::new(choices);
        let editor = cx.weak_entity();
        let apply = Rc::new(apply);
        let radio_focus = match layout {
            ShortcutChoiceLayout::List => Vec::new(),
            ShortcutChoiceLayout::Radio => choices.iter().map(|_| cx.focus_handle()).collect(),
        };
        let focus_on_open = Cell::new(true);
        w.open_dialog(cx, move |dialog, w, cx| {
            let (list, action_label, width) = match layout {
                ShortcutChoiceLayout::List => {
                    let list = ui::col()
                        .gap_1()
                        .children(choices.iter().enumerate().map(|(index, name)| {
                            let selected = selected.clone();
                            ui::action_button((id, index), name.to_owned(), {
                                let selected = selected.clone();
                                move |_, w, _| {
                                    selected.set(index);
                                    w.refresh();
                                }
                            })
                            .labeled("", name.to_owned())
                            .outline()
                            .selected(selected.get() == index)
                        }));
                    (list.into_any_element(), "Insert", px(340.))
                }
                ShortcutChoiceLayout::Radio => {
                    if focus_on_open.replace(false) && let Some(first) = radio_focus.first() {
                        first.focus(w, cx);
                    }
                    let group = RadioGroup::new(format!("{id}-choices"))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .aria_label("Shift cells")
                        .children(choices.iter().enumerate().map(|(index, name)| {
                            let checked = selected.get() == index;
                            let selected = selected.clone();
                            let focus = &radio_focus[index];
                            let focused = focus.is_focused(w) && w.last_input_was_keyboard();
                            let circle = ui::row()
                                .size(px(16.))
                                .flex_none()
                                .justify_center()
                                .rounded_full()
                                .bg(if checked {
                                    colors.button_primary
                                } else {
                                    colors.line
                                })
                                .when(checked, |circle| {
                                    circle.child(
                                        gpui::div()
                                            .size(px(5.))
                                            .rounded_full()
                                            .bg(colors.button_primary_fg),
                                    )
                                });
                            Radio::new((id, index))
                                .debug_selector(move || format!("{id}-{index}"))
                                .accessibility_label(name.clone())
                                .track_focus(focus)
                                .checked(checked)
                                .on_change(move |_, _, w, _| {
                                    selected.set(index);
                                    w.refresh();
                                })
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .w_full()
                                .h(px(23.))
                                .px(px(3.))
                                .rounded(px(4.))
                                .text_size(px(14.))
                                .cursor_pointer()
                                .border_1()
                                .border_color(if focused {
                                    colors.ring
                                } else {
                                    colors.ring.alpha(0.)
                                })
                                .child(circle)
                                .child(name.clone())
                        }));
                    (group.into_any_element(), "OK", px(240.))
                }
            };
            let confirm = {
                let apply = apply.clone();
                let editor = editor.clone();
                let selected = selected.clone();
                let choices = choices.clone();
                move |w: &mut Window, cx: &mut App| {
                    let _ = editor.update(cx, |view, cx| {
                        apply(view, selected.get(), choices[selected.get()].clone(), w, cx)
                    });
                }
            };
            let button = ui::action_button(format!("{id}-apply"), action_label, {
                let confirm = confirm.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    confirm(w, cx);
                }
            })
            .primary()
            .labeled("", action_label)
            .when(matches!(layout, ShortcutChoiceLayout::Radio), |button| {
                button.min_w(px(74.))
            });
            ui::dialog::form(dialog, id, title, list, button, colors)
                .width(width)
                .on_ok(move |_, w, cx| {
                    confirm(w, cx);
                    true
                })
        });
    }

    fn function_suggestions(
        &self,
        w: &Window,
        cx: &App,
    ) -> Option<(Range<usize>, String, Vec<FormulaSuggestion>)> {
        let options = completion_options(cx);
        if !options.enabled || !self.editing_formula(w, cx) {
            return None;
        }
        let input = self.input.read(cx);
        let selection = input.selected_range();
        if !selection.is_empty() {
            return None;
        }
        let text = input.value();
        let prefix_range = function_prefix(&text, selection.start)?;
        if prefix_range.len() < options.minimum_letters {
            return None;
        }
        let prefix = text[prefix_range.clone()].to_ascii_uppercase();
        let functions = function_library()
            .ok()
            .into_iter()
            .flat_map(|functions| functions.iter())
            .map(FormulaSuggestion::Function);
        let ranges = self
            .workbook_session()
            .into_iter()
            .flat_map(|book| book.named_ranges())
            .filter(|range| range.scope.is_none_or(|sheet| sheet == self.index))
            .map(|range| FormulaSuggestion::NamedRange(range.name.clone()));
        let mut matches = functions
            .chain(ranges)
            .filter(|item| item.name().to_ascii_uppercase().starts_with(&prefix))
            .collect::<Vec<_>>();
        matches.sort_by_cached_key(|item| item.name().to_ascii_uppercase());
        matches.dedup_by(|a, b| a.name().eq_ignore_ascii_case(b.name()));
        matches.truncate(7);
        (!matches.is_empty()).then_some((prefix_range, prefix, matches))
    }

    pub(in crate::render) fn function_suggestion_key(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(key, "tab" | "up" | "down") {
            return false;
        }
        let Some((range, prefix, functions)) = self.function_suggestions(w, cx) else {
            return false;
        };
        let index = self.suggestion_index(&prefix);
        match key {
            "tab" => self.insert_function_suggestion(
                range,
                functions[index.min(functions.len() - 1)].insertion(),
                w,
                cx,
            ),
            "down" => {
                self.sheets.formula_suggestion = Some((prefix, (index + 1) % functions.len()))
            }
            "up" => {
                self.sheets.formula_suggestion =
                    Some((prefix, (index + functions.len() - 1) % functions.len()))
            }
            _ => unreachable!(),
        }
        cx.notify();
        true
    }

    fn suggestion_index(&self, prefix: &str) -> usize {
        self.sheets
            .formula_suggestion
            .as_ref()
            .filter(|(stored, _)| stored == prefix)
            .map_or(0, |(_, index)| *index)
    }

    fn insert_function_suggestion(
        &mut self,
        range: Range<usize>,
        insertion: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheets.formula_suggestion = None;
        self.input.update(cx, |input, cx| {
            input.set_selected_range(range, cx);
            input.replace(insertion, w, cx);
            input.focus(w, cx);
        });
    }

    pub(in crate::render) fn render_formula_suggestions(
        &self,
        colors: ui::Colors,
        w: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (range, prefix, functions) = self.function_suggestions(w, cx)?;
        let selected = self.suggestion_index(&prefix);
        let input = self.input.read(cx);
        let bounds = input.input_bounds();
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        let popup = ui::col()
            .id("sheets-formula-suggestions")
            .debug_selector(|| "sheets-formula-suggestions".into())
            .aria_label("Formula suggestions")
            .w(px(245.))
            .p_1()
            .occlude()
            .squircle_frame(ui::surface::CONTROL, colors.bg, colors.line)
            .shadow_md()
            .children(functions.into_iter().enumerate().map(|(index, function)| {
                let range = range.clone();
                let name = function.name().to_owned();
                let insertion = function.insertion();
                ui::action_button(
                    ("sheet-function-suggestion", index),
                    name.clone(),
                    cx.listener(move |view, _, w, cx| {
                        view.insert_function_suggestion(range.clone(), insertion.clone(), w, cx)
                    }),
                )
                .labeled("", name)
                .selected(index == selected)
                .w_full()
            }));
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::TopLeft)
                    .attach(bounds, Anchor::BottomLeft)
                    .child(popup),
            )
            .with_priority(1),
        )
    }

    fn focus_sheet_address(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.allow_navigation(cx) {
            self.go_to.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
        }
    }

    fn last_used_cell(&self) -> Position {
        let Some(book) = self.workbook_session() else {
            return (0, 0);
        };
        let extents = book.row_extents(self.index).unwrap_or_default();
        let mut row = extents.keys().next_back().copied().unwrap_or(0);
        let mut col = extents.values().copied().max().unwrap_or(0);
        for (r, c) in book.styled_cell_positions(self.index) {
            row = row.max(r);
            col = col.max(c);
        }
        (row, col)
    }

    fn move_grid_shortcut(
        &mut self,
        anchor: Position,
        to: Position,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if extend {
            if self.allow_navigation(cx) {
                self.sheets
                    .grid
                    .set_selection_end((anchor != to).then_some(to));
                self.sheets.grid.scroll.reveal(to.0, to.1);
                cx.notify();
            }
        } else {
            let (row, col) = self.resolve_merge_anchor(to.0, to.1);
            self.go_to_range((self.index, row, col), (self.index, row, col), w, cx);
        }
    }

    fn select_current_region(&mut self, anchor: Position, w: &mut Window, cx: &mut Context<Self>) {
        let Some(region) = self.current_sheet_region(anchor) else {
            return;
        };
        if self.selected_range() == Some(region) {
            self.select_used_sheet(w, cx);
        } else if self.allow_navigation(cx) {
            self.select(
                Target::Cell(self.index, region.first.0, region.first.1),
                w,
                cx,
            );
            self.sheets.grid.set_selection_end(Some(region.last));
            self.sheets.grid.focus(w, cx);
            cx.notify();
        }
    }

    fn current_sheet_region(&self, anchor: Position) -> Option<CellRange> {
        let book = self.workbook_session()?;
        let by_row = book
            .occupied_cell_positions(self.index, 0, GRID_ROWS - 1)
            .collect::<BTreeSet<_>>();
        let by_col = by_row
            .iter()
            .map(|&(row, col)| (col, row))
            .collect::<BTreeSet<_>>();
        expand_region(anchor, |_| true, |edge, fixed, span| {
            let cells = if edge.is_row() { &by_row } else { &by_col };
            cells
                .range((fixed, *span.start())..=(fixed, *span.end()))
                .next()
                .is_some()
        })
    }

    pub(super) fn local_sheet_region(&self, anchor: Position) -> Option<CellRange> {
        let book = self.workbook_session()?;
        let mut empty_edges: [Option<(u32, RangeInclusive<u32>)>; 4] = Default::default();
        expand_region(anchor, CellRange::can_drag, |edge, fixed, span| {
            let present = |cell| {
                let (row, col) = if edge.is_row() {
                    (fixed, cell)
                } else {
                    (cell, fixed)
                };
                book.cell_is_occupied(self.index, row, col)
            };
            let previous = &mut empty_edges[edge as usize];
            // A border that did not move needs to check only its newly added cells.
            let occupied =
                if let Some((_, empty)) = previous.take().filter(|(prior, _)| *prior == fixed) {
                    (*span.start()..*empty.start()).any(present)
                        || (*empty.end() + 1..=*span.end()).any(present)
                } else {
                    span.clone().any(present)
                };
            if !occupied {
                *previous = Some((fixed, span));
            }
            occupied
        })
    }

    fn select_axis_shortcut(
        &mut self,
        axis: GridAxis,
        anchor: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self
            .selected_range()
            .unwrap_or(CellRange::new(anchor, anchor));
        let (first, last) = match axis {
            GridAxis::Row => ((range.first.0, 0), (range.last.0, GRID_COLUMNS - 1)),
            GridAxis::Column => ((0, range.first.1), (GRID_ROWS - 1, range.last.1)),
        };
        if self.allow_navigation(cx) {
            self.select(Target::Cell(self.index, first.0, first.1), w, cx);
            self.sheets.grid.set_selection_end(Some(last));
            self.sheets.grid.focus(w, cx);
            cx.notify();
        }
    }

    fn repeat_last_sheet_action(
        &mut self,
        position: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((revision, action)) = self.sheets.repeat_sheet_action.clone() else {
            return;
        };
        if revision != self.history.revision() {
            return;
        }
        match action {
            SheetRepeat::Tool(tool) => tool.invoke(self, w, cx),
            SheetRepeat::Format(change) => self.apply_sheet_style(change, true, w, cx),
            SheetRepeat::DateTime(time) => self.insert_current_date_or_time(time, w, cx),
            SheetRepeat::Fill(direction) => self.fill_cells(direction, w, cx),
            SheetRepeat::FlashFill => self.flash_fill(w, cx),
            SheetRepeat::Merge(mode) => self.edit_cell_merges(mode, w, cx),
            SheetRepeat::Shift(axis, insert) => {
                if let Some(range) = self.selected_range() {
                    self.shift_cells(range, axis, insert, w, cx);
                }
            }
            SheetRepeat::Paste(item, settings) => {
                if let Some(range) = self.selected_range() {
                    self.paste_clipboard_at(item, range, settings, w, cx);
                }
            }
            SheetRepeat::EnterCell { value, from } => {
                let value = match value {
                    DraftValue::Formula(formula) => {
                        match skaf_sheets_engine::translate_formula(&formula, from, position) {
                            Ok(formula) => DraftValue::Formula(formula),
                            Err(error) => {
                                self.set_sheet_error(error.into(), cx);
                                return;
                            }
                        }
                    }
                    value => value,
                };
                self.stage(
                    Target::Cell(self.index, position.0, position.1),
                    value,
                    w,
                    cx,
                );
            }
        }
    }

    fn cycle_formula_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.editing_formula(w, cx) {
            return false;
        }
        let input = self.input.read(cx);
        let source = input.value();
        let selection = input.selected_range();
        let Some(reference) = formula_reference_spans(&source)
            .into_iter()
            .find(|reference| {
                reference.span.start <= selection.start
                    && reference.span.end >= selection.end
                    && reference.syntax.direct().is_some()
            })
        else {
            return false;
        };
        let Some((_, _, _, kind)) = reference.syntax.direct() else {
            return false;
        };
        let replacement = cycle_reference(&source[reference.span.clone()], kind);
        self.input.update(cx, |input, cx| {
            input.set_selected_range(reference.span.clone(), cx);
            input.replace(replacement, w, cx);
        });
        true
    }
}

fn function_prefix(source: &str, cursor: usize) -> Option<Range<usize>> {
    let before = source.get(1..cursor)?;
    if !source.starts_with('=') || before.bytes().filter(|&byte| byte == b'"').count() % 2 != 0 {
        return None;
    }
    let token = before
        .bytes()
        .rev()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
        .count();
    let start = cursor - token;
    if token == 0 && !before.trim_end().ends_with(['=', '(', ',', ';', '+', '-', '*', '/', '^'])
        && !before.trim().is_empty()
    {
        return None;
    }
    if (token > 0 && !source.as_bytes()[start].is_ascii_alphabetic())
        || source.as_bytes().get(start - 1).is_some_and(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'!' | b'$' | b'[' | b'\'')
        })
    {
        return None;
    }
    if source.as_bytes().get(cursor).is_some_and(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'(' | b'!' | b'[')
    }) {
        return None;
    }
    Some(start..cursor)
}

fn formatting_shortcut(key: &Keystroke, primary: bool) -> Option<SheetFormatShortcut> {
    use SheetFormatShortcut::*;
    let m = key.modifiers;
    if m.alt || !(primary || m.control) {
        return None;
    }
    let format = if m.shift {
        let symbol = key.key_char.as_deref().unwrap_or(&key.key);
        if m.platform && key.key == "x" {
            Strike
        } else {
            match symbol {
                "~" | "`" => Number(0),
                "!" | "1" => Number(4),
                "@" | "2" => Number(18),
                "#" | "3" => Number(15),
                "$" | "4" => Number(7),
                "%" | "5" => Number(9),
                "^" | "6" => Number(11),
                "&" | "7" => OutsideBorder,
                "_" | "-" => ClearBorders,
                _ => return None,
            }
        }
    } else {
        match key.key.as_str() {
            "b" | "2" => Bold,
            "i" | "3" => Italic,
            "u" | "4" => Underline,
            "5" => Strike,
            _ => return None,
        }
    };
    Some(format)
}

fn cycle_reference(source: &str, kind: FormulaReferenceKind) -> String {
    let (qualifier, address) = source
        .rsplit_once('!')
        .map_or(("", source), |(sheet, address)| {
            (&source[..sheet.len() + 1], address)
        });
    let mut result = String::from(qualifier);
    for (index, endpoint) in address.split(':').enumerate() {
        if index != 0 {
            result.push(':');
        }
        let endpoint = endpoint.trim();
        match kind {
            FormulaReferenceKind::Cells => {
                let column_fixed = endpoint.starts_with('$');
                let column_start = endpoint.trim_start_matches('$');
                let column_end = column_start
                    .find(|c: char| !c.is_ascii_alphabetic())
                    .unwrap_or(column_start.len());
                let (column, row_start) = column_start.split_at(column_end);
                let row_fixed = row_start.starts_with('$');
                if !column_fixed {
                    result.push('$');
                }
                result.push_str(column);
                if column_fixed == row_fixed {
                    result.push('$');
                }
                result.push_str(row_start.trim_start_matches('$'));
            }
            FormulaReferenceKind::Columns | FormulaReferenceKind::Rows => {
                if let Some(relative) = endpoint.strip_prefix('$') {
                    result.push_str(relative);
                } else {
                    result.push('$');
                    result.push_str(endpoint);
                }
            }
        }
    }
    result
}

#[cfg(test)]
#[test]
fn cycles_excel_reference_anchors() {
    let cells = FormulaReferenceKind::Cells;
    assert_eq!(cycle_reference("A1", cells), "$A$1");
    assert_eq!(cycle_reference("$A$1", cells), "A$1");
    assert_eq!(cycle_reference("A$1", cells), "$A1");
    assert_eq!(cycle_reference("$A1", cells), "A1");
    assert_eq!(
        cycle_reference("'Sales !'!A1:$B$2", cells),
        "'Sales !'!$A$1:B$2"
    );
    assert_eq!(
        cycle_reference("A:$B", FormulaReferenceKind::Columns),
        "$A:B"
    );
}

#[cfg(test)]
#[test]
fn shift_arrows_extend_the_selection_without_scrolling_to_the_sheet_end() -> anyhow::Result<()> {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{AnyWindowHandle, HeadlessAppContext, size};

    use crate::{PreparedOffice, Root};

    let capture = std::env::var_os("SKAF_SHEETS_SHIFT_ARROW_CAPTURE").map(PathBuf::from);
    if let Some(folder) = &capture {
        std::fs::create_dir_all(folder)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Selection.xlsx");
    std::fs::write(&path, skaf_sheets_engine::new_workbook()?)?;
    let prepared = PreparedOffice::open(path)?;
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if capture.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    app.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = app
        .open_window(size(px(1000.), px(480.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();

    let draw = |app: &mut HeadlessAppContext| -> anyhow::Result<()> {
        app.run_until_parked();
        app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        Ok(())
    };
    let mut frame = 0;
    let mut key = |app: &mut HeadlessAppContext, stroke: &'static str, record: bool| -> anyhow::Result<()> {
        app.update_window(window, |_, w, cx| {
            w.dispatch_keystroke(Keystroke::parse(stroke).unwrap(), cx);
        })?;
        draw(app)?;
        if record && let Some(folder) = &capture {
            app.capture_screenshot(window)?
                .save(folder.join(format!("frame-{frame:03}.png")))?;
            frame += 1;
        }
        Ok(())
    };
    let state = |app: &mut HeadlessAppContext| {
        app.update(|cx| {
            let view = editor.read(cx);
            (view.selection, view.selected_range(), view.sheets.grid.offset())
        })
    };
    let select = |app: &mut HeadlessAppContext, row, column| -> anyhow::Result<()> {
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.go_to_range((0, row, column), (0, row, column), w, cx);
                view.sheets.grid.jump((row, 0));
                cx.notify();
            });
        })?;
        draw(app)
    };

    draw(&mut app)?;
    let anchor = (30, 2);
    select(&mut app, anchor.0, anchor.1)?;
    let (row_height, visible_rows) = app.update(|cx| {
        let scroll = &editor.read(cx).sheets.grid.scroll;
        let row_height = scroll.row_axis.borrow().size_of(anchor.0);
        let height = f64::from(f32::from(scroll.bounds.get().size.height)) / scroll.scale();
        (row_height, (height / row_height).floor() as u32)
    });
    assert!(visible_rows > 2);
    let (_, _, initial_offset) = state(&mut app);
    let active = Some(Target::Cell(0, anchor.0, anchor.1));
    for step in 1..=visible_rows + 1 {
        key(&mut app, "shift-down", step == 1 || step >= visible_rows - 2)?;
        let (selection, range, offset) = state(&mut app);
        assert_eq!(selection, active);
        assert_eq!(range, Some(CellRange::new(anchor, (anchor.0 + step, anchor.1))));
        assert_eq!(offset.0, initial_offset.0);
        let distance = offset.1 - initial_offset.1;
        if step < visible_rows {
            assert_eq!(distance, 0.);
        } else {
            assert!(distance > 0. && distance <= f64::from(step - visible_rows + 1) * row_height);
        }
    }
    for step in (0..=visible_rows).rev() {
        key(&mut app, "shift-up", step >= visible_rows - 1 || step <= 2)?;
        let (selection, range, _) = state(&mut app);
        assert_eq!(selection, active);
        assert_eq!(range, Some(CellRange::new(anchor, (anchor.0 + step, anchor.1))));
    }
    key(&mut app, "shift-up", true)?;
    let (_, range, offset) = state(&mut app);
    assert_eq!(range, Some(CellRange::new(anchor, (anchor.0 - 1, anchor.1))));
    assert_eq!(offset, (initial_offset.0, initial_offset.1 - row_height));

    key(&mut app, "ctrl-space", true)?;
    let full_column = state(&mut app);
    assert_eq!(full_column.1, Some(CellRange::new((0, 2), (GRID_ROWS - 1, 2))));
    for stroke in ["shift-down", "shift-up"] {
        key(&mut app, stroke, true)?;
        assert_eq!(state(&mut app), full_column, "{stroke} on a full column");
    }
    key(&mut app, "shift-right", true)?;
    let (_, range, offset) = state(&mut app);
    assert_eq!(range, Some(CellRange::new((0, 2), (GRID_ROWS - 1, 3))));
    assert_eq!(offset, full_column.2);

    select(&mut app, anchor.0, anchor.1)?;
    key(&mut app, "shift-space", true)?;
    key(&mut app, "shift-down", true)?;
    let (_, range, offset) = state(&mut app);
    assert_eq!(range, Some(CellRange::new((30, 0), (31, GRID_COLUMNS - 1))));
    assert_eq!(offset, initial_offset);
    key(&mut app, "shift-up", true)?;
    let (_, range, offset) = state(&mut app);
    assert_eq!(range, Some(CellRange::new((30, 0), (30, GRID_COLUMNS - 1))));
    assert_eq!(offset, initial_offset);
    Ok(())
}

#[cfg(test)]
#[test]
fn structure_shortcuts_insert_and_delete_cells_rows_and_columns() -> anyhow::Result<()> {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };
    use skaf_sheets_engine::{CellValue, WorkbookSession};

    use crate::{PreparedOffice, Root};

    let capture = std::env::var_os("SKAF_SHEETS_STRUCTURE_CAPTURE").map(PathBuf::from);
    if let Some(folder) = &capture {
        std::fs::create_dir_all(folder)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Insert and delete.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, column, value) in [(0, 0, "A1"), (0, 1, "B1"), (1, 0, "A2"), (1, 1, "B2")] {
        book.edit_cell(0, row, column, CellValue::Text(value))?;
    }
    std::fs::write(&path, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(path)?;
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if capture.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    app.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = app
        .open_window(size(px(1000.), px(500.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut selectors = TestAppContext::single();
    selectors.app = app.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selectors);
    let draw = |app: &mut HeadlessAppContext| -> anyhow::Result<()> {
        app.run_until_parked();
        app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        Ok(())
    };
    let screenshot = |app: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        if let Some(folder) = &capture {
            app.capture_screenshot(window)?.save(folder.join(name))?;
        }
        Ok(())
    };
    let key = |app: &mut HeadlessAppContext, stroke: &'static str| -> anyhow::Result<()> {
        app.update_window(window, |_, w, cx| {
            w.dispatch_keystroke(Keystroke::parse(stroke).unwrap(), cx);
        })?;
        draw(app)
    };
    let cell = |app: &mut HeadlessAppContext, row, column| {
        app.update(|cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            book.grid_cell(0, row, column).unwrap().map(|cell| cell.text)
        })
    };
    let (plus, minus) = if cfg!(target_os = "macos") {
        ("cmd-+", "cmd--")
    } else {
        ("ctrl-+", "ctrl--")
    };
    draw(&mut app)?;
    app.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| view.go_to_range((0, 0, 0), (0, 0, 0), w, cx));
    })?;
    draw(&mut app)?;

    key(&mut app, plus)?;
    let dialog = visual.debug_bounds("sheets-shift-cells").unwrap();
    assert!(dialog.size.width <= px(250.));
    let options = [
        "sheets-shift-cells-0",
        "sheets-shift-cells-1",
        "sheets-shift-cells-2",
        "sheets-shift-cells-3",
    ]
    .map(|id| visual.debug_bounds(id).unwrap());
    assert!(options.windows(2).all(|pair| {
        pair[0].left() == pair[1].left() && pair[0].bottom() <= pair[1].top()
    }));
    screenshot(&mut app, "01-insert-cells.png")?;
    key(&mut app, "enter")?;
    assert_eq!(cell(&mut app, 0, 0), None);
    assert_eq!(cell(&mut app, 0, 1).as_deref(), Some("A1"));
    assert_eq!(cell(&mut app, 1, 0).as_deref(), Some("A2"));
    screenshot(&mut app, "02-cell-inserted.png")?;
    key(&mut app, minus)?;
    assert!(visual.debug_bounds("sheets-shift-cells").is_some());
    screenshot(&mut app, "03-delete-cells.png")?;
    let delete = visual.debug_bounds("sheets-shift-cells-apply").unwrap();
    visual.simulate_click(delete.center(), Modifiers::default());
    draw(&mut app)?;
    assert_eq!(cell(&mut app, 0, 0).as_deref(), Some("A1"));
    screenshot(&mut app, "04-cell-deleted.png")?;

    key(&mut app, "ctrl-shift-=")?;
    assert!(visual.debug_bounds("sheets-shift-cells").is_some());
    key(&mut app, "down")?;
    screenshot(&mut app, "09-insert-cells-shift-down.png")?;
    key(&mut app, "enter")?;
    assert_eq!(cell(&mut app, 0, 0), None);
    assert_eq!(cell(&mut app, 1, 0).as_deref(), Some("A1"));
    assert_eq!(cell(&mut app, 0, 1).as_deref(), Some("B1"));
    key(&mut app, minus)?;
    let shift_up = visual.debug_bounds("sheets-shift-cells-1").unwrap();
    visual.simulate_click(shift_up.center(), Modifiers::default());
    draw(&mut app)?;
    screenshot(&mut app, "10-delete-cells-shift-up.png")?;
    let cancel = visual.debug_bounds("sheets-shift-cells-cancel").unwrap();
    visual.simulate_click(cancel.center(), Modifiers::default());
    draw(&mut app)?;
    assert_eq!(cell(&mut app, 1, 0).as_deref(), Some("A1"));
    key(&mut app, minus)?;
    key(&mut app, "down")?;
    key(&mut app, "enter")?;
    assert_eq!(cell(&mut app, 0, 0).as_deref(), Some("A1"));
    key(&mut app, "shift-space")?;
    key(&mut app, plus)?;
    assert!(visual.debug_bounds("sheets-shift-cells").is_none());
    assert_eq!(cell(&mut app, 0, 1), None);
    assert_eq!(cell(&mut app, 1, 1).as_deref(), Some("B1"));
    screenshot(&mut app, "05-row-inserted.png")?;
    key(&mut app, minus)?;
    assert_eq!(cell(&mut app, 0, 1).as_deref(), Some("B1"));
    assert_eq!(cell(&mut app, 1, 1).as_deref(), Some("B2"));
    screenshot(&mut app, "06-row-deleted.png")?;

    app.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| view.go_to_range((0, 0, 0), (0, 0, 0), w, cx));
    })?;
    draw(&mut app)?;
    key(&mut app, "ctrl-space")?;
    key(&mut app, plus)?;
    assert!(visual.debug_bounds("sheets-shift-cells").is_none());
    assert_eq!(cell(&mut app, 1, 0), None);
    assert_eq!(cell(&mut app, 1, 1).as_deref(), Some("A2"));
    screenshot(&mut app, "07-column-inserted.png")?;
    key(&mut app, minus)?;
    assert_eq!(cell(&mut app, 1, 0).as_deref(), Some("A2"));
    assert_eq!(cell(&mut app, 1, 1).as_deref(), Some("B2"));
    screenshot(&mut app, "08-column-deleted.png")?;
    Ok(())
}

#[cfg(test)]
#[test]
fn sheet_shortcuts_commit_ranges_and_edit_formulas() -> anyhow::Result<()> {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, Focusable as _, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext,
        size,
    };
    use skaf_sheets_engine::CellValue;

    use crate::{PreparedOffice, Root};

    let capture = std::env::var_os("SKAF_SHEETS_SHORTCUT_CAPTURE").map(PathBuf::from);
    if let Some(folder) = &capture {
        std::fs::create_dir_all(folder)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Keyboard shortcuts.xlsx");
    let mut book =
        skaf_sheets_engine::WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    book.edit_cell(0, 3, 2, CellValue::Text("Fixture"))?;
    std::fs::write(&path, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(path)?;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if capture.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    cx.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(1150.), px(510.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();

    fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> anyhow::Result<()> {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        Ok(())
    }

    let frame_index = Cell::new(0);
    let draw_frame = |cx: &mut HeadlessAppContext| -> anyhow::Result<()> {
        draw(cx, window)?;
        if let Some(folder) = &capture {
            let index = frame_index.get();
            cx.capture_screenshot(window)?
                .save(folder.join(format!("frame-{index:03}.png")))?;
            frame_index.set(index + 1);
        }
        Ok(())
    };
    let key = |cx: &mut HeadlessAppContext, stroke: &'static str| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| {
            w.dispatch_keystroke(Keystroke::parse(stroke).unwrap(), cx);
        })?;
        draw_frame(cx)
    };
    let select =
        |cx: &mut HeadlessAppContext, first: Position, last: Position| -> anyhow::Result<()> {
            cx.update_window(window, |_, w, cx| {
                editor.update(cx, |view, cx| {
                    view.go_to_range((0, first.0, first.1), (0, last.0, last.1), w, cx);
                });
            })?;
            draw_frame(cx)
        };
    let input = |cx: &mut HeadlessAppContext, text: &str| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.input
                    .update(cx, |input, cx| input.replace(text.to_owned(), w, cx));
            });
        })?;
        draw_frame(cx)
    };
    draw_frame(&mut cx)?;
    select(&mut cx, (0, 0), (1, 1))?;
    key(&mut cx, "7->7")?;
    key(&mut cx, "ctrl-enter")?;
    cx.update(|cx| {
        let view = editor.read(cx);
        let book = view.workbook_session().unwrap();
        for row in 0..2 {
            for col in 0..2 {
                assert_eq!(book.grid_cell(0, row, col).unwrap().unwrap().text, "7");
            }
        }
    });
    key(&mut cx, "ctrl-shift-l")?;
    assert!(cx.update(|cx| editor.read(cx).workbook_session().unwrap().auto_filter(0, 0, 0).is_some()));
    key(&mut cx, "ctrl-shift-l")?;
    assert!(cx.update(|cx| editor.read(cx).workbook_session().unwrap().auto_filter(0, 0, 0).is_none()));

    select(&mut cx, (2, 1), (2, 1))?;
    key(&mut cx, "f2")?;
    input(&mut cx, "=A1")?;
    key(&mut cx, "f4")?;
    assert_eq!(
        cx.update(|cx| editor.read(cx).input.read(cx).value()),
        "=$A$1"
    );
    key(&mut cx, "shift-enter")?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(view.selection, Some(Target::Cell(0, 1, 1)));
        assert_eq!(
            view.workbook_session()
                .unwrap()
                .grid_cell(0, 2, 1)
                .unwrap()
                .unwrap()
                .text,
            "7"
        );
    });

    select(&mut cx, (3, 1), (3, 1))?;
    key(&mut cx, "f2")?;
    input(&mut cx, "=SUM")?;
    let mut selectors = TestAppContext::single();
    selectors.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selectors);
    assert!(visual.debug_bounds("sheets-formula-suggestions").is_some());
    if let Some(folder) = &capture {
        cx.capture_screenshot(window)?
            .save(folder.join("formula-suggestions.png"))?;
    }
    key(&mut cx, "tab")?;
    assert_eq!(
        cx.update(|cx| editor.read(cx).input.read(cx).value()),
        "=SUM("
    );
    key(&mut cx, "escape")?;

    select(&mut cx, (4, 3), (5, 4))?;
    key(&mut cx, "f2")?;
    input(&mut cx, "=SEQUENCE(2,2)")?;
    key(&mut cx, "ctrl-shift-enter")?;
    assert_eq!(
        cx.update(|cx| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .grid_cell(0, 5, 4)
                .unwrap()
                .unwrap()
                .text
        }),
        "4"
    );
    key(&mut cx, "f2")?;
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.input
                .update(cx, |input, cx| input.set_value("=SEQUENCE(2,2,5)", w, cx));
        });
    })?;
    draw_frame(&mut cx)?;
    key(&mut cx, "ctrl-shift-enter")?;
    assert_eq!(
        cx.update(|cx| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .grid_cell(0, 5, 4)
                .unwrap()
                .unwrap()
                .text
        }),
        "8"
    );

    select(&mut cx, (4, 1), (4, 1))?;
    key(&mut cx, "shift-f2")?;
    assert!(visual.debug_bounds("sheet-comment-input").is_some());
    key(&mut cx, "n->n")?;
    key(&mut cx, "o->o")?;
    key(&mut cx, "t->t")?;
    key(&mut cx, "e->e")?;
    key(&mut cx, "enter")?;
    assert_eq!(
        cx.update(|cx| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .cell_comment(0, 4, 1)
                .map(str::to_owned)
        })
        .as_deref(),
        Some("note")
    );

    key(&mut cx, "f5")?;
    assert!(cx.update_window(window, |_, w, cx| {
        editor
            .read(cx)
            .go_to
            .read(cx)
            .focus_handle(cx)
            .is_focused(w)
    })?);
    key(&mut cx, "escape")?;

    select(&mut cx, (0, 0), (0, 0))?;
    key(
        &mut cx,
        if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        },
    )?;
    select(&mut cx, (3, 0), (3, 0))?;
    key(&mut cx, "ctrl-alt-v")?;
    assert!(visual.debug_bounds("sheets-paste-special").is_some());
    if let Some(folder) = &capture {
        cx.capture_screenshot(window)?
            .save(folder.join("paste-special.png"))?;
    }
    let link = visual.debug_bounds("sheet-paste-mode-Paste link").unwrap();
    visual.simulate_click(link.center(), Modifiers::default());
    draw_frame(&mut cx)?;
    let apply = visual.debug_bounds("sheet-paste-special-apply").unwrap();
    visual.simulate_click(apply.center(), Modifiers::default());
    draw_frame(&mut cx)?;
    cx.update(|cx| {
        let cell = editor.read(cx).workbook_session().unwrap().cell(0, 3, 0).unwrap();
        assert_eq!(cell.value.unwrap().text, "7");
        assert!(cell.formula.unwrap().ends_with("!$A$1"));
    });

    select(&mut cx, (4, 1), (4, 1))?;
    key(&mut cx, if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" })?;
    select(&mut cx, (1, 5), (1, 5))?;
    key(&mut cx, "ctrl-alt-v")?;
    let notes = visual.debug_bounds("sheet-paste-mode-Comments and notes").unwrap();
    visual.simulate_click(notes.center(), Modifiers::default());
    draw_frame(&mut cx)?;
    let apply = visual.debug_bounds("sheet-paste-special-apply").unwrap();
    visual.simulate_click(apply.center(), Modifiers::default());
    draw_frame(&mut cx)?;
    select(&mut cx, (2, 5), (2, 5))?;
    key(&mut cx, "f4")?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell_comment(0, 1, 5), Some("note"));
        assert_eq!(book.cell_comment(0, 2, 5), Some("note"));
    });
    Ok(())
}
