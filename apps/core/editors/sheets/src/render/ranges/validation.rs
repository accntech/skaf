use gpui::{Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::CellMerge;
use ui::{action_button, col};

use super::{CellRange, OfficeView};

impl OfficeView {
    pub(in crate::render) fn open_sheet_data_validation(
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
        if let Err(error) = range.bounded() {
            self.set_sheet_error(error, cx);
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let current = self
            .workbook_session()
            .and_then(|book| book.literal_validation_items(sheet, range.first.0, range.first.1));
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Pending, Approved, Rejected")
                .default_value(current.unwrap_or("").to_owned())
        });
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let editor = editor.clone();
            let field = ui::field(&input, false, |input| input.aria_label("List items"));
            let apply = action_button("sheets-validation-apply", "Apply", {
                let input = input.clone();
                let editor = editor.clone();
                move |_, w, cx| {
                    let text = input.read(cx).value().trim().to_owned();
                    if text.is_empty() {
                        return;
                    }
                    let _ = editor.update(cx, |view, cx| {
                        view.apply_sheet_data_validation(sheet, range, revision, Some(text), w, cx);
                    });
                }
            })
            .primary()
            .labeled("", "Apply");
            let clear = action_button("sheets-validation-clear", "Clear rules", move |_, w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    view.apply_sheet_data_validation(sheet, range, revision, None, w, cx);
                });
            })
            .labeled("", "Clear rules");
            let contents = col()
                .gap_2()
                .child("Enter the list items separated by commas.")
                .child(field)
                .child(clear);
            ui::dialog::form(
                dialog,
                "sheets-validation",
                "Data Validation",
                contents,
                apply,
                ui::palette(app),
            )
            .width(px(390.))
        });
    }

    fn apply_sheet_data_validation(
        &mut self,
        sheet: usize,
        range: CellRange,
        revision: u64,
        text: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.index != sheet || self.history.revision() != revision {
            self.set_sheet_error(
                anyhow::anyhow!("The workbook changed. Open Data Validation again."),
                cx,
            );
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        w.close_dialog(cx);
        self.run(
            w,
            cx,
            move || {
                let selected = CellMerge {
                    first_row: range.first.0,
                    first_col: range.first.1,
                    last_row: range.last.0,
                    last_col: range.last.1,
                };
                let items = text
                    .as_ref()
                    .map(|text| text.split(',').map(str::trim).collect::<Vec<_>>());
                Ok(book
                    .set_validation_list(sheet, selected, items.as_deref())?
                    .then_some(book))
            },
            move |view, book, w, cx| {
                if let Some(book) = book {
                    view.install_clipboard_result(book, sheet, range, w, cx);
                }
            },
        );
    }
}
