use gpui::{Context, Div, Window, div, prelude::*, px};
use skaf_sheets_engine::WorkbookSession;
use ui::{Colors, action_button, col};

use super::{FormulaTraceDirection, OfficeView, SheetPanel};
use crate::document::{Target, column_label};

type Cell = (u32, u32);
type Arrow = (Cell, Cell);
const MAX_DRAWN_ARROWS: usize = 256;

#[derive(Default)]
pub(in crate::render::sheets) struct TraceState {
    arrows: Vec<(String, Arrow)>,
    other_sheets: Vec<TraceLink>,
}

struct TraceLink {
    sheet: String,
    cell: Cell,
}

impl TraceLink {
    fn position(&self, book: &WorkbookSession) -> Option<(usize, u32, u32)> {
        let sheet = book
            .sheet_names()
            .iter()
            .position(|name| name == &self.sheet)?;
        Some((sheet, self.cell.0, self.cell.1))
    }
}

impl OfficeView {
    pub(in crate::render::sheets) fn trace_sheet_formula(
        &mut self,
        direction: FormulaTraceDirection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return;
        };
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let targets = book.trace_formula(sheet, row, column, direction)?;
                Ok((book, targets))
            },
            move |view, (book, targets), w, cx| {
                let state = &mut view.sheets.formula_trace;
                state.other_sheets.clear();
                if targets.is_empty() {
                    let message = match direction {
                        FormulaTraceDirection::Precedents => {
                            "No direct precedents found for this cell."
                        }
                        FormulaTraceDirection::Dependents => {
                            "No direct dependents found for this cell."
                        }
                    };
                    view.status = Some((false, message.into()));
                    return;
                }
                let source_sheet = &book.sheet_names()[sheet];
                for (target_sheet, target_row, target_column) in targets {
                    let target = (target_row, target_column);
                    if target_sheet != sheet {
                        state.other_sheets.push(TraceLink {
                            sheet: book.sheet_names()[target_sheet].clone(),
                            cell: target,
                        });
                        continue;
                    }
                    let current = (row, column);
                    let endpoints = match direction {
                        FormulaTraceDirection::Precedents => (target, current),
                        FormulaTraceDirection::Dependents => (current, target),
                    };
                    let arrow = (source_sheet.clone(), endpoints);
                    if !state.arrows.contains(&arrow) {
                        state.arrows.push(arrow);
                    }
                }
                let excess = state.arrows.len().saturating_sub(MAX_DRAWN_ARROWS);
                state.arrows.drain(..excess);
                if !state.other_sheets.is_empty() {
                    view.open_sheet_panel(SheetPanel::Trace, w, cx);
                }
            },
        );
    }

    pub(in crate::render::sheets) fn has_sheet_formula_trace(&self) -> bool {
        let trace = &self.sheets.formula_trace;
        !trace.arrows.is_empty() || !trace.other_sheets.is_empty()
    }

    pub(in crate::render::sheets) fn clear_sheet_formula_trace(&mut self, cx: &mut Context<Self>) {
        self.sheets.formula_trace = TraceState::default();
        cx.notify();
    }

    pub(in crate::render) fn sheet_formula_arrows(&self, sheet: usize) -> Vec<Arrow> {
        let Some(name) = self
            .workbook_session()
            .and_then(|book| book.sheet_names().get(sheet))
        else {
            return Vec::new();
        };
        self.sheets
            .formula_trace
            .arrows
            .iter()
            .filter_map(|(sheet, arrow)| (sheet == name).then_some(*arrow))
            .collect()
    }

    pub(in crate::render::sheets) fn sheet_formula_trace_results(
        &self,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let Some(book) = self.workbook_session() else {
            return col();
        };
        let links = &self.sheets.formula_trace.other_sheets;
        col()
            .gap_1()
            .child(
                action_button(
                    "sheets-trace-clear",
                    "Remove Arrows",
                    cx.listener(|view, _, _, cx| {
                        view.clear_sheet_formula_trace(cx);
                    }),
                )
                .enabled(self.has_sheet_formula_trace())
                .labeled("trash", "Remove Arrows")
                .justify_start(),
            )
            .when(links.is_empty(), |list| {
                list.child(
                    div()
                        .px_2()
                        .text_color(c.muted)
                        .child("No links to other worksheets."),
                )
            })
            .children(links.iter().enumerate().map(|(index, link)| {
                let label = format!(
                    "{}!{}{}",
                    link.sheet,
                    column_label(link.cell.1),
                    link.cell.0 + 1
                );
                action_button(
                    ("sheets-trace-link", index),
                    label.clone(),
                    cx.listener(move |view, _, w, cx| {
                        if let Some(position) = view
                            .sheets
                            .formula_trace
                            .other_sheets
                            .get(index)
                            .and_then(|link| link.position(view.workbook_session()?))
                        {
                            view.go_to_position(position, w, cx);
                        }
                    }),
                )
                .enabled(
                    link.position(book)
                        .is_some_and(|(sheet, _, _)| self.worksheet_is_visible(sheet)),
                )
                .labeled("link-2", label)
                .justify_start()
                .h(px(32.))
            }))
    }
}
