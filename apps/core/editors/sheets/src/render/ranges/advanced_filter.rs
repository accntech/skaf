//! Filter a selected data range using criteria stored on the same worksheet.
use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::WorkbookSession;

use super::{CellRange, OfficeView};
use crate::document::{Edits, address, column_label};

impl OfficeView {
    pub(in crate::render) fn has_sheet_advanced_filter(&self) -> bool {
        self.workbook_session()
            .is_some_and(|book| book.has_advanced_filter(self.index))
    }

    pub(in crate::render) fn open_sheet_advanced_filter(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.selected_range() else {
            return;
        };
        self.open_advanced_filter_for_range(data, w, cx);
    }

    pub(in crate::render) fn open_advanced_filter_for_range(
        &mut self,
        data: CellRange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        if let Err(error) = data.bounded() {
            self.set_sheet_error(error, cx);
            return;
        }
        if data.first.0 == data.last.0 || self.grouped_worksheet_targets().len() != 1 {
            self.set_sheet_error(
                anyhow::anyhow!("Select the headers and data rows on one worksheet."),
                cx,
            );
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let selected = format!(
            "{}{}:{}{}",
            column_label(data.first.1),
            data.first.0 + 1,
            column_label(data.last.1),
            data.last.0 + 1
        );
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("F1:G3"));
        let error = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        let colors = ui::palette(cx);
        w.open_dialog(cx, move |dialog, _, _| {
            let body = ui::col().gap_2()
                .child(format!("Data range {selected}"))
                .child("Criteria range")
                .child(ui::field(&input, false, |field| field.aria_label("Criteria range")))
                .child("Use matching headers and enter values or comparisons such as >10. Conditions in a row must all match. Any matching row of criteria keeps the data row visible.")
                .when(error.get(), |body| {
                    body.child(gpui::div().text_color(colors.danger).child("Enter a criteria range with headers and at least one criteria row."))
                });
            let apply = {
                let input = input.clone();
                let editor = editor.clone();
                let error = error.clone();
                move |w: &mut Window, cx: &mut App| {
                    let Some(criteria) = read_range(input.read(cx).value().as_ref()) else {
                        error.set(true);
                        w.refresh();
                        return false;
                    };
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet
                            || view.history.revision() != revision
                            || view.grouped_worksheet_targets().len() != 1
                        {
                            view.set_sheet_error(anyhow::anyhow!("The workbook changed. Open Advanced Filter again."), cx);
                            return;
                        }
                        view.apply_advanced_filter(
                            move |book, sheet| book.set_advanced_filter(sheet, data.merge(), criteria.merge()),
                            "Advanced filter applied.",
                            w,
                            cx,
                        );
                    });
                    true
                }
            };
            let primary = ui::action_button("sheets-criteria-filter-apply", "Apply Filter", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            }).primary().labeled("", "Apply Filter");
            ui::dialog::form(dialog, "sheets-criteria-filter", "Advanced Filter", body, primary, colors)
                .width(px(410.))
                .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    pub(in crate::render) fn clear_sheet_advanced_filter(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_advanced_filter(
            WorkbookSession::clear_advanced_filter,
            "Advanced filter cleared.",
            w,
            cx,
        );
    }

    pub(in crate::render) fn reapply_sheet_advanced_filter(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_advanced_filter(
            WorkbookSession::reapply_advanced_filter,
            "Advanced filter reapplied.",
            w,
            cx,
        );
    }

    fn apply_advanced_filter(
        &mut self,
        edit: impl FnOnce(&mut WorkbookSession, usize) -> Result<bool, skaf_sheets_engine::Error>
        + Send
        + 'static,
        success: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) || self.sheets.grid.inline_active() {
            return;
        }
        let sheet = self.index;
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(edit(&mut book, sheet)?.then_some(book)),
            move |view, book, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, book) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.refresh_sheet_results(w, cx);
                }
                view.status = Some((false, success.into()));
            },
        );
    }
}

fn read_range(value: &str) -> Option<CellRange> {
    let (first, last) = value.split_once(':')?;
    let range = CellRange::new(address(first)?, address(last)?);
    (range.first.0 < range.last.0).then_some(range)
}
