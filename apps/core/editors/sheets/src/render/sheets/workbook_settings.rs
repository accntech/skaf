use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::{CellMerge, WorkbookSession, WorksheetNameLabels};
use ui::{Checkbox, action_button, col};

use super::OfficeView;
use crate::document::Edits;

impl OfficeView {
    pub(super) fn open_create_names_from_selection(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let range = range.merge();
        let sheet = self.index;
        let revision = self.history.revision();
        let labels = Rc::new(Cell::new(WorksheetNameLabels {
            top: true,
            ..Default::default()
        }));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let selected = labels.get();
            let edges: [(_, _, _, fn(&mut WorksheetNameLabels, bool)); 4] = [
                (
                    "sheets-names-top",
                    "Top row",
                    selected.top,
                    |labels: &mut WorksheetNameLabels, value| labels.top = value,
                ),
                (
                    "sheets-names-left",
                    "Left column",
                    selected.left,
                    |labels: &mut WorksheetNameLabels, value| labels.left = value,
                ),
                (
                    "sheets-names-bottom",
                    "Bottom row",
                    selected.bottom,
                    |labels: &mut WorksheetNameLabels, value| labels.bottom = value,
                ),
                (
                    "sheets-names-right",
                    "Right column",
                    selected.right,
                    |labels: &mut WorksheetNameLabels, value| labels.right = value,
                ),
            ];
            let body = col()
                .gap_2()
                .child("Choose the edges that contain the labels.")
                .children(edges.into_iter().map(|(id, label, checked, set)| {
                    let labels = labels.clone();
                    Checkbox::new(id, label, checked, move |checked, w, _cx| {
                        let mut current = labels.get();
                        set(&mut current, *checked);
                        labels.set(current);
                        w.refresh();
                    })
                }));
            let apply = {
                let labels = labels.clone();
                let editor = editor.clone();
                move |w: &mut Window, app: &mut App| {
                    let current = labels.get();
                    if !(current.top || current.left || current.bottom || current.right) {
                        return false;
                    }
                    let _ = editor.update(app, |view, cx| {
                        if view.index == sheet && view.history.revision() == revision {
                            view.edit_workbook_settings(w, cx, move |book| {
                                book.define_names_from_selection(sheet, range, current)
                            });
                        }
                    });
                    true
                }
            };
            let primary = action_button("sheets-selection-names-apply", "Create Names", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .enabled(selected.top || selected.left || selected.bottom || selected.right)
            .labeled("", "Create Names")
            .primary();
            ui::dialog::form(
                dialog,
                "sheets-selection-names",
                "Create from Selection",
                body,
                primary,
                ui::palette(app),
            )
            .width(px(370.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    pub(in crate::render) fn open_define_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let sheet = self.index;
        let selection = CellMerge {
            first_row: range.first.0,
            first_col: range.first.1,
            last_row: range.last.0,
            last_col: range.last.1,
        };
        let name = cx.new(|cx| InputState::new(w, cx).placeholder("Range name"));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let body = ui::field(&name, false, |input| input.aria_label("Range name"));
            let submit = action_button("sheets-define-name-submit", "Define", {
                let editor = editor.clone();
                let name = name.clone();
                move |_, w, cx| {
                    let name = name.read(cx).value().trim().to_owned();
                    if name.is_empty() {
                        return;
                    }
                    w.close_dialog(cx);
                    let _ = editor.update(cx, |view, cx| {
                        view.edit_workbook_settings(w, cx, move |book| {
                            book.define_range(&name, sheet, selection)
                        });
                    });
                }
            })
            .enabled(!name.read(app).value().trim().is_empty())
            .primary()
            .labeled("", "Define");
            ui::dialog::form(
                dialog,
                "sheets-define-name",
                "Define Name",
                body,
                submit,
                ui::palette(app),
            )
        });
    }

    pub(super) fn open_name_manager(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = self.workbook_session() else {
            return;
        };
        let ranges = book.named_ranges().to_vec();
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let contents = col()
                .id("sheets-names")
                .max_h(px(320.))
                .overflow_y_scroll()
                .when(ranges.is_empty(), |body| body.child("No named ranges."))
                .children(ranges.iter().enumerate().map(|(index, range)| {
                    let editor = editor.clone();
                    let first = range.first_cell;
                    action_button(
                        ("sheets-managed-name", index),
                        range.name.clone(),
                        move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = editor.update(cx, |view, cx| view.go_to_position(first, w, cx));
                        },
                    )
                    .labeled("bookmark", range.name.clone())
                    .w_full()
                    .justify_start()
                }));
            let add = action_button("sheets-name-manager-add", "Define Name…", {
                let editor = editor.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    let editor = editor.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = editor.update(cx, |view, cx| view.open_define_name(w, cx));
                    });
                }
            })
            .labeled("plus", "Define Name…")
            .primary();
            ui::dialog::form(
                dialog,
                "sheets-name-manager",
                "Name Manager",
                contents,
                add,
                ui::palette(app),
            )
        });
    }

    pub(super) fn toggle_workbook_protection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = self.workbook_session() else {
            return;
        };
        let locked = !book.workbook_structure_locked();
        self.edit_workbook_settings(w, cx, move |book| {
            book.set_workbook_structure_locked(locked)
        });
    }

    pub(super) fn toggle_workbook_read_only_recommendation(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self.workbook_session() else {
            return;
        };
        let read_only = !book.read_only_recommended();
        self.edit_workbook_settings(w, cx, move |book| book.set_read_only_recommended(read_only));
    }

    pub(super) fn edit_workbook_settings(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut WorkbookSession) -> Result<bool, skaf_sheets_engine::Error>
        + Send
        + 'static,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(edit(&mut book)?.then_some(book)),
            |view, result, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, result) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.refresh_sheet_results(w, cx);
                    cx.notify();
                }
            },
        );
    }
}
