use gpui::{Context, Div, Window, div, prelude::*, px};
use skaf_sheets_engine::WorkbookSession;
use ui::{Colors, action_button, col, row};

use super::{OfficeView, SheetPanel};
use crate::document::{Target, column_label};

const MAX_WATCHES: usize = 128;

#[derive(Default)]
pub(in crate::render::sheets) struct WatchWindow {
    cells: Vec<Watch>,
}

#[derive(Clone, PartialEq, Eq)]
struct Watch {
    sheet: String,
    row: u32,
    column: u32,
}

impl Watch {
    fn from_selection(book: &WorkbookSession, selection: Option<Target>) -> Option<Self> {
        let Target::Cell(sheet, row, column) = selection? else {
            return None;
        };
        let sheet = book.sheet_names().get(sheet)?.clone();
        Some(Self { sheet, row, column })
    }

    fn position(&self, book: &WorkbookSession) -> Option<(usize, u32, u32)> {
        let sheet = book
            .sheet_names()
            .iter()
            .position(|name| name == &self.sheet)?;
        Some((sheet, self.row, self.column))
    }

    fn label(&self) -> String {
        format!(
            "{}!{}{}",
            self.sheet,
            column_label(self.column),
            self.row + 1
        )
    }

    fn value(&self, book: &WorkbookSession) -> String {
        let Some((sheet, row, column)) = self.position(book) else {
            return "Worksheet unavailable".to_owned();
        };
        book.formatted_cell(sheet, row, column)
            .ok()
            .flatten()
            .filter(|value| !value.text.is_empty())
            .map_or_else(|| "Blank".to_owned(), |value| value.text)
    }
}

impl OfficeView {
    pub(in crate::render::sheets) fn open_sheet_watch_window(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sheet_panel(SheetPanel::Watch, w, cx);
    }

    pub(in crate::render::sheets) fn sheet_watch_window(
        &self,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let Some(book) = self.workbook_session() else {
            return col();
        };
        let watches = &self.sheets.watch_window.cells;
        let selected = Watch::from_selection(book, self.selection);
        let unavailable = if let Some(selected) = &selected {
            if watches.contains(selected) {
                Some("This cell is already on the watch list.")
            } else if watches.len() >= MAX_WATCHES {
                Some("Remove a watch before adding another.")
            } else {
                None
            }
        } else {
            Some("Select a cell to watch.")
        };
        col()
            .gap_2()
            .child(
                action_button(
                    "sheets-watch-add",
                    "Add Selected Cell",
                    cx.listener(|view, _, _, cx| {
                        let selected = view
                            .workbook_session()
                            .and_then(|book| Watch::from_selection(book, view.selection));
                        let watches = &mut view.sheets.watch_window.cells;
                        if let Some(selected) = selected
                            .filter(|item| watches.len() < MAX_WATCHES && !watches.contains(item))
                        {
                            watches.push(selected);
                            cx.notify();
                        }
                    }),
                )
                .enabled(unavailable.is_none())
                .when_some(unavailable, |button, message| {
                    button.tip(message).description(message)
                })
                .labeled("plus", "Add Selected Cell")
                .justify_start(),
            )
            .when(watches.is_empty(), |panel| {
                panel.child(
                    div()
                        .px_2()
                        .text_color(c.muted)
                        .child("No cells are being watched."),
                )
            })
            .children(watches.iter().enumerate().map(|(index, watch)| {
                let label = watch.label();
                let position = watch.position(book);
                let value = watch.value(book);
                let description = format!("{label}: {value}");
                let open = action_button(
                    ("sheets-watch-open", index),
                    description.clone(),
                    cx.listener(move |view, _, w, cx| {
                        let position = view
                            .sheets
                            .watch_window
                            .cells
                            .get(index)
                            .and_then(|watch| watch.position(view.workbook_session()?));
                        if let Some(position) = position {
                            view.go_to_position(position, w, cx);
                        }
                    }),
                )
                .debug_selector(move || format!("sheets-watch-open-{index}"))
                .tip(description)
                .enabled(position.is_some_and(|(sheet, _, _)| self.worksheet_is_visible(sheet)))
                .justify_start()
                .min_w_0()
                .flex_1()
                .h(px(44.))
                .child(
                    col()
                        .min_w_0()
                        .child(div().truncate().child(label))
                        .child(div().text_xs().text_color(c.muted).truncate().child(value)),
                );
                let remove = action_button(
                    ("sheets-watch-remove", index),
                    "Remove Watch",
                    cx.listener(move |view, _, _, cx| {
                        let watches = &mut view.sheets.watch_window.cells;
                        if index < watches.len() {
                            watches.remove(index);
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(move || format!("sheets-watch-remove-{index}"))
                .tool_icon("x", "Remove Watch");
                row()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .child(open)
                    .child(remove)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, size};
    use skaf_sheets_engine::CellValue;

    use crate::{Root, document::Edits};

    #[gpui::test]
    fn watch_window_adds_resolves_live_values_and_navigates_across_sheets(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(680.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                let mut workbook = view.workbook_session().unwrap().clone();
                workbook.add_sheet().unwrap();
                workbook.set_cell(0, 0, 0, CellValue::Number(4.)).unwrap();
                workbook
                    .set_cell(0, 0, 1, CellValue::Formula("A1*2"))
                    .unwrap();
                view.opened.as_mut().unwrap().edits = Edits::Workbook(workbook);
                view.go_to_position((0, 0, 1), w, cx);
                view.open_sheet_watch_window(w, cx);
            });
            w.draw(cx).clear(cx);
        });
        let click = |visual: &mut VisualTestContext, id: &'static str| {
            let bounds = visual.debug_bounds(id).unwrap();
            visual.simulate_click(bounds.center(), Modifiers::default());
            visual.run_until_parked();
            visual.update(|w, cx| w.draw(cx).clear(cx));
        };
        click(&mut visual, "sheets-watch-add");
        click(&mut visual, "sheets-watch-add");
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(view.sheets.watch_window.cells.len(), 1);
                let mut book = view.workbook_session().unwrap().clone();
                assert_eq!(view.sheets.watch_window.cells[0].value(&book), "8");
                book.set_cell(0, 0, 0, CellValue::Number(5.)).unwrap();
                assert!(book.move_sheet(0, 1).unwrap());
                view.opened.as_mut().unwrap().edits = Edits::Workbook(book);
                view.go_to_position((0, 3, 2), w, cx);
                let watch = &view.sheets.watch_window.cells[0];
                assert_eq!(
                    watch.position(view.workbook_session().unwrap()),
                    Some((1, 0, 1))
                );
                assert_eq!(watch.value(view.workbook_session().unwrap()), "10");
            });
            w.draw(cx).clear(cx);
        });
        click(&mut visual, "sheets-watch-open-0");
        visual.update(|_, cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(1, 0, 1))));
        click(&mut visual, "sheets-watch-remove-0");
        assert!(visual.debug_bounds("sheets-watch-open-0").is_none());
    }
}
