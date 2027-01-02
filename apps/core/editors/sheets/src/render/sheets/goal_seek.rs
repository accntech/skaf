use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Entity, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use ui::{InputState, action_button, col, field};

use super::OfficeView;
use crate::document::{Edits, Target, address, column_label};

impl OfficeView {
    pub(super) fn open_sheet_goal_seek(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return;
        };
        if !self.workbook_session().is_some_and(|book| {
            book.cell(sheet, row, column)
                .is_ok_and(|cell| cell.formula.is_some())
        }) {
            self.set_sheet_error(
                anyhow::anyhow!("Select the formula whose result you want to reach."),
                cx,
            );
            return;
        }
        let revision = self.history.revision();
        let change = cx.new(|cx| InputState::new(w, cx).placeholder("A1"));
        let target = cx.new(|cx| InputState::new(w, cx).placeholder("100"));
        let lower = cx.new(|cx| InputState::new(w, cx).default_value("0"));
        let upper = cx.new(|cx| InputState::new(w, cx).default_value("1000"));
        let invalid = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let body =
                col()
                    .gap_2()
                    .child(format!("Formula cell {}{}", column_label(column), row + 1))
                    .child(entry("Change cell", &change))
                    .child(entry("Target result", &target))
                    .child(
                        ui::row()
                            .gap_2()
                            .child(entry("Minimum input", &lower))
                            .child(entry("Maximum input", &upper)),
                    )
                    .when(invalid.get(), |body| {
                        body.child(gpui::div().text_color(colors.danger).child(
                            "Enter a different cell, a numeric target, and an input interval.",
                        ))
                    });
            let apply = {
                let (change, target, lower, upper, invalid, editor) = (
                    change.clone(),
                    target.clone(),
                    lower.clone(),
                    upper.clone(),
                    invalid.clone(),
                    editor.clone(),
                );
                move |w: &mut Window, cx: &mut App| {
                    let input = address(change.read(cx).value().trim());
                    let number = |field: &Entity<InputState>| {
                        field
                            .read(cx)
                            .value()
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|value| value.is_finite())
                    };
                    let values = number(&target).zip(number(&lower).zip(number(&upper)));
                    let Some((input, (target, bounds))) =
                        input.zip(values).filter(|(input, (_, (lower, upper)))| {
                            *input != (row, column) && lower < upper
                        })
                    else {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    };
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet
                            || view.history.revision() != revision
                            || !view.allow_navigation(cx)
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!("The workbook changed. Open Goal Seek again."),
                                cx,
                            );
                            return;
                        }
                        let Some(mut book) = view.workbook_session().cloned() else {
                            return;
                        };
                        view.run(
                            w,
                            cx,
                            move || {
                                let value = book.seek_formula_result(
                                    sheet,
                                    (row, column),
                                    input,
                                    target,
                                    bounds,
                                )?;
                                Ok((book, value))
                            },
                            move |view, (book, value), w, cx| {
                                if let Some(opened) = &mut view.opened {
                                    let previous =
                                        std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                                    let weight = previous.snapshot_weight();
                                    view.history.apply(previous, weight);
                                    view.status = Some((
                                        false,
                                        format!(
                                            "Set {}{} to {value}.",
                                            column_label(input.1),
                                            input.0 + 1
                                        ),
                                    ));
                                    view.refresh_input(w, cx);
                                    view.refresh_sheet_results(w, cx);
                                }
                            },
                        );
                    });
                    true
                }
            };
            let primary = action_button("sheets-goal-seek-apply", "Find Value", {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", "Find Value");
            ui::dialog::form(
                dialog,
                "sheets-goal-seek",
                "Goal Seek",
                body,
                primary,
                colors,
            )
            .width(px(410.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

fn entry(label: &'static str, input: &Entity<InputState>) -> gpui::Div {
    col()
        .flex_1()
        .gap_1()
        .child(label)
        .child(field(input, false, |control| control.aria_label(label)))
}
