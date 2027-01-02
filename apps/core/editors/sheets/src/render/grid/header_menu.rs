use std::ops::RangeInclusive;

use desktop_shell::controls::font_size::valid_draft;
use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt as _,
    input::{InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
};
use skaf_sheets_engine::{DimensionChange, WorksheetAxis};

#[cfg(test)]
mod tests;

use super::{GridAxis, GridFrame, MAX_COL_WIDTH, MAX_ROW_HEIGHT, MIN_COL_WIDTH, MIN_ROW_HEIGHT};
use crate::{
    OfficeView, Target,
    document::{Edits, GRID_COLUMNS, GRID_ROWS},
    render::ranges::{CellRange, InsertAxis, PasteMode},
};

actions!(
    sheet_headers,
    [
        Cut,
        Copy,
        Paste,
        FormatCells,
        HideRows,
        UnhideRows,
        HideColumns,
        UnhideColumns
    ]
);

struct HeaderMenuBindings;
impl Global for HeaderMenuBindings {}

impl GridAxis {
    fn indices(self, range: CellRange) -> RangeInclusive<u32> {
        match self {
            Self::Row => range.first.0..=range.last.0,
            Self::Column => range.first.1..=range.last.1,
        }
    }

    fn selected_header(self, range: CellRange, index: u32) -> bool {
        let (rows, columns) = range.dimensions();
        let whole_axis = match self {
            Self::Row => columns == GRID_COLUMNS,
            Self::Column => rows == GRID_ROWS,
        };
        whole_axis && self.indices(range).contains(&index)
    }

    fn worksheet_axis(self) -> WorksheetAxis {
        match self {
            Self::Row => WorksheetAxis::Row,
            Self::Column => WorksheetAxis::Column,
        }
    }

    fn shift_axis(self) -> InsertAxis {
        match self {
            Self::Row => InsertAxis::Down,
            Self::Column => InsertAxis::Right,
        }
    }

    fn dimension(self) -> (&'static str, &'static str, &'static str, f64, f64, f64) {
        match self {
            Self::Row => (
                "Row Height…",
                "Height",
                "pt",
                0.75,
                MIN_ROW_HEIGHT,
                MAX_ROW_HEIGHT,
            ),
            Self::Column => (
                "Column Width…",
                "Width",
                "characters",
                1. / 7.,
                MIN_COL_WIDTH,
                MAX_COL_WIDTH,
            ),
        }
    }
}

impl GridFrame {
    pub(super) fn with_header_menu(
        &self,
        header: Stateful<Div>,
        axis: GridAxis,
        index: u32,
    ) -> AnyElement {
        if self.busy {
            return header.into_any_element();
        }
        let editor = self.editor.clone();
        let menu_editor = editor.clone();
        let sheet = self.sheet;
        header
            .on_mouse_down(MouseButton::Right, move |_, w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    view.select_header_for_menu(sheet, axis, index, w, cx);
                });
            })
            .context_menu(move |menu, w, cx| {
                let state = menu_editor.update(cx, |view, cx| {
                    let range = view.select_header_for_menu(sheet, axis, index, w, cx)?;
                    let (can_paste, formatted_clipboard) = view.paste_special_modes(cx);
                    Some((
                        range,
                        can_paste,
                        formatted_clipboard,
                        view.sheets.grid.focus.clone(),
                    ))
                });
                let Ok(Some((range, can_paste, formatted_clipboard, focus))) = state else {
                    return menu;
                };
                build_menu(
                    menu,
                    &menu_editor,
                    axis,
                    index,
                    range,
                    can_paste,
                    formatted_clipboard,
                    w,
                    cx,
                )
                .action_context(focus)
            })
            .into_any_element()
    }
}

pub(super) fn menu_item(
    editor: &WeakEntity<OfficeView>,
    label: &'static str,
    apply: impl Fn(&mut OfficeView, &mut Window, &mut Context<OfficeView>) + Clone + 'static,
) -> PopupMenuItem {
    let editor = editor.clone();
    PopupMenuItem::new(label).on_click(move |_, w, cx| {
        let editor = editor.clone();
        let apply = apply.clone();
        // Run after the popup gives focus back, especially when opening a dialog.
        w.defer(cx, move |w, cx| {
            let _ = editor.update(cx, |view, cx| apply(view, w, cx));
        });
    })
}

#[allow(clippy::too_many_arguments)]
fn build_menu(
    menu: PopupMenu,
    editor: &WeakEntity<OfficeView>,
    axis: GridAxis,
    index: u32,
    range: CellRange,
    can_paste: bool,
    formatted_clipboard: bool,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (label, hide, unhide): (_, Box<dyn Action>, Box<dyn Action>) = match axis {
        GridAxis::Row => ("Row actions", Box::new(HideRows), Box::new(UnhideRows)),
        GridAxis::Column => (
            "Column actions",
            Box::new(HideColumns),
            Box::new(UnhideColumns),
        ),
    };
    let special_editor = editor.clone();
    menu.accessibility_label(label)
        .item(menu_item(editor, "Cut", OfficeView::cut_cells).action(Box::new(Cut)))
        .item(menu_item(editor, "Copy", OfficeView::copy_cells).action(Box::new(Copy)))
        .item(
            menu_item(editor, "Paste", OfficeView::paste_cells)
                .action(Box::new(Paste))
                .disabled(!can_paste),
        )
        .submenu("Paste Special", w, cx, move |menu, _, _| {
            let item = |label, mode, enabled: bool| {
                menu_item(&special_editor, label, move |view, w, cx| {
                    view.paste_special_mode(mode, w, cx);
                })
                .disabled(!enabled)
            };
            menu.item(item("Values", PasteMode::Values, can_paste))
                .item(item("Formulas", PasteMode::Formulas, formatted_clipboard))
                .item(item("Formats", PasteMode::Formats, formatted_clipboard))
                .separator()
                .item(
                    menu_item(
                        &special_editor,
                        "Paste Special…",
                        OfficeView::show_paste_special,
                    )
                    .disabled(!can_paste),
                )
        })
        .separator()
        .item(menu_item(editor, "Insert", move |view, w, cx| {
            view.shift_cells(range, axis.shift_axis(), true, w, cx);
        }))
        .item(menu_item(editor, "Delete", move |view, w, cx| {
            view.shift_cells(range, axis.shift_axis(), false, w, cx);
        }))
        .item(menu_item(editor, "Clear Contents", OfficeView::clear_cells))
        .separator()
        .item(
            menu_item(editor, "Format Cells…", OfficeView::show_format_cells)
                .action(Box::new(FormatCells)),
        )
        .item(menu_item(editor, axis.dimension().0, move |view, w, cx| {
            view.show_dimension_dialog(axis, index, range, w, cx);
        }))
        .item(
            menu_item(editor, "Hide", move |view, w, cx| {
                view.change_header_dimensions(axis, range, DimensionChange::Hide, w, cx);
            })
            .action(hide),
        )
        .item(
            menu_item(editor, "Unhide", move |view, w, cx| {
                view.change_header_dimensions(axis, range, DimensionChange::Unhide, w, cx);
            })
            .action(unhide),
        )
}

impl OfficeView {
    pub(crate) fn bind_header_menu_shortcuts(cx: &mut App) {
        const CONTEXT: &str = "SkafSheetGrid && !Input";
        if cx.try_global::<HeaderMenuBindings>().is_none() {
            let (cut, copy, paste, format) = if cx.platform_info().is_mac() {
                ("cmd-x", "cmd-c", "cmd-v", "cmd-1")
            } else {
                ("ctrl-x", "ctrl-c", "ctrl-v", "ctrl-1")
            };
            cx.bind_keys([
                KeyBinding::new(cut, Cut, Some(CONTEXT)),
                KeyBinding::new(copy, Copy, Some(CONTEXT)),
                KeyBinding::new(paste, Paste, Some(CONTEXT)),
                KeyBinding::new(format, FormatCells, Some(CONTEXT)),
                KeyBinding::new("ctrl-9", HideRows, Some(CONTEXT)),
                KeyBinding::new("ctrl-shift-9", UnhideRows, Some(CONTEXT)),
                KeyBinding::new("ctrl-0", HideColumns, Some(CONTEXT)),
                KeyBinding::new("ctrl-shift-0", UnhideColumns, Some(CONTEXT)),
            ]);
            cx.set_global(HeaderMenuBindings);
        }
    }

    pub(super) fn header_menu_shortcuts(
        &self,
        grid: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        grid.key_context("SkafSheetGrid")
            .on_action(cx.listener(|view, _: &Cut, w, cx| view.cut_cells(w, cx)))
            .on_action(cx.listener(|view, _: &Copy, w, cx| view.copy_cells(w, cx)))
            .on_action(cx.listener(|view, _: &Paste, w, cx| view.paste_cells(w, cx)))
            .on_action(cx.listener(|view, _: &FormatCells, w, cx| view.show_format_cells(w, cx)))
            .on_action(cx.listener(|view, _: &HideRows, w, cx| {
                view.change_selected_dimensions(GridAxis::Row, DimensionChange::Hide, w, cx)
            }))
            .on_action(cx.listener(|view, _: &UnhideRows, w, cx| {
                view.change_selected_dimensions(GridAxis::Row, DimensionChange::Unhide, w, cx)
            }))
            .on_action(cx.listener(|view, _: &HideColumns, w, cx| {
                view.change_selected_dimensions(GridAxis::Column, DimensionChange::Hide, w, cx)
            }))
            .on_action(cx.listener(|view, _: &UnhideColumns, w, cx| {
                view.change_selected_dimensions(GridAxis::Column, DimensionChange::Unhide, w, cx)
            }))
    }

    fn select_header_for_menu(
        &mut self,
        sheet: usize,
        axis: GridAxis,
        index: u32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<CellRange> {
        if sheet != self.index || !self.allow_navigation(cx) {
            return None;
        }
        self.dismiss_sheet_comment(w, cx);
        if !self
            .selected_range()
            .is_some_and(|range| axis.selected_header(range, index))
        {
            let (row, column) = match axis {
                GridAxis::Row => (index, 0),
                GridAxis::Column => (0, index),
            };
            self.select(Target::Cell(sheet, row, column), w, cx);
            self.sheets
                .grid
                .set_selection_end(Some(axis.selection_end(index)));
        }
        self.sheets.grid.focus(w, cx);
        cx.notify();
        self.selected_range()
    }

    fn show_dimension_dialog(
        &mut self,
        axis: GridAxis,
        index: u32,
        range: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, label, unit, scale, min, max) = axis.dimension();
        let pixels = match axis {
            GridAxis::Row => self.sheets.grid.scroll.row_axis.borrow().size_of(index),
            GridAxis::Column => self.sheets.grid.scroll.col_axis.borrow().size_of(index),
        };
        let initial = (pixels * scale * 100.).round() / 100.;
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(initial.to_string())
                .validate(|text, _| valid_draft(text))
        });
        let min_value = (min * scale * 100.).floor() / 100.;
        let max_value = (max * scale * 100.).ceil() / 100.;
        let window = w.window_handle();
        cx.subscribe(&input, move |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let _ = window.update(cx, |_, w, _| w.refresh());
            }
        })
        .detach();
        let editor = cx.weak_entity();
        let colors = ui::palette(cx);
        let title = title.trim_end_matches('…');
        let field = input.clone();
        w.open_dialog(cx, move |dialog, _, cx| {
            let size = field
                .read(cx)
                .value()
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|size| (min_value..=max_value).contains(size))
                .map(|size| (size / scale).clamp(min, max));
            let editor = editor.clone();
            let apply = move |w: &mut Window, cx: &mut App| {
                let Some(size) = size else { return false };
                let _ = editor.update(cx, |view, cx| {
                    view.change_header_dimensions(
                        axis,
                        range,
                        DimensionChange::Resize(size),
                        w,
                        cx,
                    );
                });
                true
            };
            let number = ui::NumberControl::new(&field, label, unit)
                .range(min_value, max_value, 1.)
                .fallback(initial)
                .invalid(size.is_none())
                .configure(|input| {
                    input.on_paste(|item, _, _| item.text().is_some_and(|text| !valid_draft(&text)))
                })
                .build();
            let body = ui::col().gap_2().child(label).child(number);
            let button = ui::action_button("sheet-dimension-apply", "Apply", {
                let apply = apply.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    apply(w, cx);
                }
            })
            .debug_selector(|| "sheet-dimension-apply".into())
            .enabled(size.is_some())
            .primary()
            .labeled("", "Apply");
            ui::dialog::form(dialog, "sheet-dimension", title, body, button, colors)
                .width(px(300.))
                .on_ok(move |_, w, cx| apply(w, cx))
        });
        input.focus_handle(cx).focus(w, cx);
    }

    fn change_selected_dimensions(
        &mut self,
        axis: GridAxis,
        change: DimensionChange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(range) = self.selected_range() {
            self.change_header_dimensions(axis, range, change, w, cx);
        }
    }

    fn change_header_dimensions(
        &mut self,
        axis: GridAxis,
        range: CellRange,
        change: DimensionChange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let sheets = self.grouped_worksheet_targets();
        let indices = axis.indices(range);
        let job_sheets = sheets.clone();
        let job_indices = indices.clone();
        self.run(
            w,
            cx,
            move || {
                Ok(book
                    .change_dimensions(&job_sheets, axis.worksheet_axis(), job_indices, change)?
                    .then_some(book))
            },
            move |view, result, w, cx| {
                if let (Some(book), Some(opened)) = (result, &mut view.opened) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    if change != DimensionChange::Unhide {
                        view.sheets
                            .grid
                            .clear_size_overrides(axis, &sheets, indices);
                    }
                    view.refresh_input(w, cx);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}
