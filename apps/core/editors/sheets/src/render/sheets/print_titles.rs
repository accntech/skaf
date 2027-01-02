use std::{cell::RefCell, rc::Rc};

use gpui::{App, Context, Div, Entity, Window, div, prelude::*, px};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::PrintTitles;
use ui::{InputState, action_button, col};

use super::OfficeView;

impl OfficeView {
    pub(super) fn open_sheet_print_titles(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let Some(book) = self.workbook_session() else {
            return;
        };
        if book.sheet_protected(sheet) {
            self.set_sheet_error(
                anyhow::anyhow!("Unprotect the worksheet before changing its print titles."),
                cx,
            );
            return;
        }
        let titles = match book.print_titles(sheet) {
            Ok(titles) => titles,
            Err(error) => {
                self.set_sheet_error(error.into(), cx);
                return;
            }
        };
        let rows = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("1:3")
                .default_value(titles.row_range())
        });
        let columns = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("A:B")
                .default_value(titles.column_range())
        });
        let error = Rc::new(RefCell::<Option<String>>::new(None));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, cx| {
            let colors = ui::palette(cx);
            let body = col()
                .gap_3()
                .child(titles_field("Rows to repeat at top", &rows))
                .child(titles_field("Columns to repeat at left", &columns))
                .child(
                    div()
                        .text_color(colors.muted)
                        .text_size(px(12.))
                        .child("Use one range per field. Leave a field blank to clear it."),
                )
                .when_some(error.borrow().clone(), |body, message| {
                    body.child(div().text_color(colors.danger).child(message))
                });
            let apply = {
                let rows = rows.clone();
                let columns = columns.clone();
                let error = error.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let titles = match PrintTitles::from_ranges(
                        &rows.read(cx).value(),
                        &columns.read(cx).value(),
                    ) {
                        Ok(titles) => titles,
                        Err(invalid) => {
                            *error.borrow_mut() = Some(invalid.to_string());
                            w.refresh();
                            return false;
                        }
                    };
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || view.history.revision() != revision || view.busy()
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!("The workbook changed. Open Print Titles again."),
                                cx,
                            );
                            return;
                        }
                        view.change_sheet_print_settings(
                            "Print titles updated.",
                            move |book| book.set_print_titles(sheet, titles),
                            w,
                            cx,
                        );
                    });
                    true
                }
            };
            let primary = action_button("sheets-print-titles-apply", "Apply", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Apply");
            ui::dialog::form(
                dialog,
                "sheets-print-titles",
                "Print Titles",
                body,
                primary,
                colors,
            )
            .width(px(400.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

fn titles_field(label: &'static str, input: &Entity<InputState>) -> Div {
    col()
        .gap_1()
        .child(label)
        .child(ui::field(input, false, |field| field.aria_label(label)))
}
