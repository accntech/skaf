use std::{cell::Cell, rc::Rc};

use gpui::{Context, Window, px};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::CellMerge;
use ui::{Checkbox, action_button};

use super::OfficeView;
use crate::document::Edits;

impl OfficeView {
    pub(super) fn open_insert_table(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(selection) = self.selected_range() else {
            return;
        };
        let sheet = self.index;
        let range = CellMerge {
            first_row: selection.first.0,
            first_col: selection.first.1,
            last_row: selection.last.0,
            last_col: selection.last.1,
        };
        let header = Rc::new(Cell::new(true));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, cx| {
            let check = Checkbox::new(
                "sheets-table-has-headers",
                "First row contains headers",
                header.get(),
                {
                    let header = header.clone();
                    move |checked, w, _| {
                        header.set(*checked);
                        w.refresh();
                    }
                },
            );
            let insert = action_button("sheets-insert-table-submit", "Insert Table", {
                let editor = editor.clone();
                let header = header.clone();
                move |_, w, cx| {
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || !view.allow_navigation(cx) {
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else {
                            return;
                        };
                        let first_row_is_header = header.get();
                        w.close_dialog(cx);
                        view.run(
                            w,
                            cx,
                            move || {
                                book.create_table(sheet, range, first_row_is_header)
                                    .map(|name| (book, name))
                                    .map_err(Into::into)
                            },
                            |view, (book, name), w, cx| {
                                if let Some(opened) = &mut view.opened {
                                    let previous =
                                        std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = previous.snapshot_weight();
                                    view.history.apply(previous, weight);
                                    view.status = Some((false, format!("Inserted {name}.")));
                                    view.refresh_input(w, cx);
                                    view.refresh_sheet_results(w, cx);
                                }
                            },
                        );
                    });
                }
            })
            .primary()
            .labeled("table", "Insert Table");
            ui::dialog::form(
                dialog,
                "sheets-insert-table",
                "Insert Table",
                check,
                insert,
                ui::palette(cx),
            )
            .width(px(365.))
        });
    }
}
