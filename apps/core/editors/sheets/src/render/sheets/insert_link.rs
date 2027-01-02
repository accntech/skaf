use gpui::{Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::HyperlinkDestination;
use ui::{action_button, col};

use super::OfficeView;
use crate::document::{Edits, Target, address};

impl OfficeView {
    pub(super) fn open_sheet_insert_link(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.selection {
            self.open_sheet_insert_link_at(target, w, cx);
        }
    }

    pub(in crate::render) fn open_sheet_insert_link_at(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Target::Cell(sheet, row, column) = target else {
            return;
        };
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("https://example.com or #A1"));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let field = ui::field(&input, false, |input| input.aria_label("Link destination"));
            let apply = action_button("sheets-insert-link-submit", "Insert Link", {
                let editor = editor.clone();
                let input = input.clone();
                move |_, w, cx| {
                    let destination = input.read(cx).value().trim().to_owned();
                    if destination.is_empty() {
                        return;
                    }
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || !view.allow_navigation(cx) {
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else {
                            return;
                        };
                        w.close_dialog(cx);
                        view.run(
                            w,
                            cx,
                            move || {
                                let target = match destination.strip_prefix('#') {
                                    Some(cell) => {
                                        let (row, col) = address(cell).ok_or_else(|| {
                                            anyhow::anyhow!("Enter a cell address such as #A1.")
                                        })?;
                                        HyperlinkDestination::Cell(sheet, row, col)
                                    }
                                    None => HyperlinkDestination::External(&destination),
                                };
                                Ok(book
                                    .set_cell_hyperlink(sheet, row, column, target)?
                                    .then_some(book))
                            },
                            |view, book, w, cx| {
                                if let (Some(opened), Some(book)) = (&mut view.opened, book) {
                                    let previous =
                                        std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = previous.snapshot_weight();
                                    view.history.apply(previous, weight);
                                    view.refresh_input(w, cx);
                                    view.refresh_sheet_results(w, cx);
                                }
                            },
                        );
                    });
                }
            })
            .primary()
            .labeled("link-2", "Insert Link");
            ui::dialog::form(
                dialog,
                "sheets-insert-link",
                "Insert Link",
                col().child(field),
                apply,
                ui::palette(app),
            )
            .width(px(360.))
        });
    }
}
