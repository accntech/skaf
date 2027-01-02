use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Div, Entity, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    IndexPath, WindowExt as _,
    select::{SearchableVec, Select, SelectState},
};
use skaf_sheets_engine::{CellKind, WorkbookSession};
use ui::{action_button, col, row};

use super::OfficeView;
use crate::document::Edits;

const SUMMARIES: [(&str, &str); 3] = [("Sum", "sum"), ("Count", "count"), ("Average", "average")];

type Choice = Entity<SelectState<SearchableVec<SharedString>>>;

impl OfficeView {
    pub(super) fn open_sheet_pivot_table(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let (Some(source), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let sheet = self.index;
        let source = source.merge();
        let headers = match book.pivot_source_headings(sheet, source) {
            Ok(headers) => headers,
            Err(error) => {
                self.set_sheet_error(error.into(), cx);
                return;
            }
        };
        let numeric = (source.first_col..=source.last_col).position(|column| {
            let mut values = (source.first_row + 1..=source.last_row.min(source.first_row + 100))
                .filter_map(|row| book.cell(sheet, row, column).ok()?.value)
                .peekable();
            values.peek().is_some() && values.all(|value| value.kind == CellKind::Number)
        });
        let value_column = numeric.unwrap_or(1);
        let row_column = usize::from(value_column == 0);
        let labels: Vec<SharedString> = headers.into_iter().map(Into::into).collect();
        let row_field = choice(labels.clone(), row_column, w, cx);
        let value_field = choice(labels, value_column, w, cx);
        let summary = choice(
            SUMMARIES.map(|(label, _)| label.into()).to_vec(),
            usize::from(numeric.is_none()),
            w,
            cx,
        );
        let invalid = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        let colors = ui::palette(cx);
        let revision = self.history.revision();

        w.open_dialog(cx, move |dialog, _, _| {
            let body = col()
                .gap_3()
                .child("The report opens on a new worksheet.")
                .child(
                    row()
                        .gap_2()
                        .child(picker("Rows", &row_field))
                        .child(picker("Values", &value_field)),
                )
                .child(picker("Summarize values by", &summary))
                .when(invalid.get(), |body| {
                    body.child(
                        div()
                            .text_color(colors.danger)
                            .child("Choose different fields for rows and values."),
                    )
                });
            let apply = {
                let row_field = row_field.clone();
                let value_field = value_field.clone();
                let summary = summary.clone();
                let invalid = invalid.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let picked = |choice: &Choice| choice.read(cx).selected_value().cloned();
                    let (Some(rows), Some(values)) = (picked(&row_field), picked(&value_field))
                    else {
                        return false;
                    };
                    if rows == values {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    }
                    let index = summary
                        .read(cx)
                        .selected_index(cx)
                        .map_or(0, |index| index.row);
                    let function = SUMMARIES[index].1;
                    let _ = editor.update(cx, |view, cx| {
                        view.commit_pivot(sheet, revision, w, cx, move |book| {
                            book.create_pivot_table(sheet, source, &rows, &values, function)
                        });
                    });
                    true
                }
            };
            let create = action_button("sheets-pivot-create", "Create PivotTable", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Create PivotTable");
            ui::dialog::form(
                dialog,
                "sheets-create-pivot",
                "PivotTable",
                body,
                create,
                colors,
            )
            .width(px(430.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
    pub(super) fn open_sheet_recommended_pivots(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let (Some(source), Some(book)) = (self.selected_range(), self.workbook_session().cloned())
        else {
            return;
        };
        let source = source.merge();
        let sheet = self.index;
        let revision = self.history.revision();
        self.run(
            w,
            cx,
            move || Ok(book.recommended_pivot_tables(sheet, source)?),
            move |view, suggestions, w, cx| {
                if suggestions.is_empty() {
                    view.set_sheet_error(
                        anyhow::anyhow!(
                            "Select a range with repeated categories or numeric values."
                        ),
                        cx,
                    );
                    return;
                }
                let suggestions =
                    choice(suggestions.into_iter().map(Into::into).collect(), 0, w, cx);
                let editor = cx.weak_entity();
                let colors = ui::palette(cx);
                w.open_dialog(cx, move |dialog, _, _| {
                    let body = picker("Suggested report", &suggestions);
                    let submit = {
                        let editor = editor.clone();
                        let suggestions = suggestions.clone();
                        move |w: &mut Window, cx: &mut App| {
                            let Some(index) = suggestions.read(cx).selected_index(cx) else {
                                return false;
                            };
                            let _ = editor.update(cx, |view, cx| {
                                view.commit_pivot(sheet, revision, w, cx, move |book| {
                                    book.create_recommended_pivot_table(sheet, source, index.row)
                                });
                            });
                            true
                        }
                    };
                    let create =
                        action_button("sheets-recommended-pivot-create", "Create PivotTable", {
                            let submit = submit.clone();
                            move |_, w, cx| {
                                if submit(w, cx) {
                                    w.close_dialog(cx);
                                }
                            }
                        })
                        .primary()
                        .labeled("", "Create PivotTable");
                    ui::dialog::form(
                        dialog,
                        "sheets-recommended-pivot",
                        "Recommended PivotTables",
                        body,
                        create,
                        colors,
                    )
                    .width(px(430.))
                    .on_ok(move |_, w, cx| submit(w, cx))
                });
            },
        );
    }

    fn commit_pivot(
        &mut self,
        sheet: usize,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
        create: impl FnOnce(&mut WorkbookSession) -> Result<usize, skaf_sheets_engine::Error>
        + Send
        + 'static,
    ) {
        if self.index != sheet || self.history.revision() != revision {
            self.set_sheet_error(
                anyhow::anyhow!("The workbook changed. Open PivotTable again."),
                cx,
            );
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok((create(&mut book)?, book)),
            move |view, (new_sheet, book), w, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.go_to_range((new_sheet, 2, 0), (new_sheet, 2, 0), w, cx);
                    view.refresh_sheet_results(w, cx);
                    cx.notify();
                }
            },
        );
    }
}

fn choice(labels: Vec<SharedString>, selected: usize, w: &mut Window, cx: &mut App) -> Choice {
    let searchable = labels.len() > 10;
    cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(labels),
            Some(IndexPath::new(selected)),
            w,
            cx,
        )
        .searchable(searchable)
    })
}

fn picker(label: &'static str, state: &Choice) -> Div {
    col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(label)
        .child(Select::new(state).accessibility_label(label).w_full())
}
