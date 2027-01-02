use std::{cell::Cell, rc::Rc};

use gpui::{prelude::*, *};
use gpui_base::actions::Confirm;
use gpui_component::{
    IndexPath, Sizable as _, WindowExt as _,
    list::{List, ListDelegate, ListItem, ListState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use ui::{Checkbox, action_button, col};

use super::OfficeView;

const NEW_BOOK: &str = "(new book)";
const DESTINATION_ROW_HEIGHT: Pixels = px(32.);

struct Destinations(Vec<(usize, SharedString)>);

impl ListDelegate for Destinations {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.0.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (_, name) = self.0.get(index.row)?;
        Some(
            ListItem::new(index.row)
                .h(DESTINATION_ROW_HEIGHT)
                .text_size(px(14.))
                .debug_selector(move || format!("worksheet-move-copy-row-{}", index.row))
                .child(div().min_w_0().truncate().child(name.clone())),
        )
    }

    fn item_accessibility_label(&self, index: IndexPath, _: &App) -> Option<SharedString> {
        self.0.get(index.row).map(|(_, name)| name.clone())
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        w: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        w.refresh();
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Move(usize),
    Copy(usize),
    NewBook { copy: bool },
}

fn operation(sheet: usize, before: usize, copy: bool) -> Option<Operation> {
    if copy {
        return Some(Operation::Copy(before));
    }
    let to = before - usize::from(sheet < before);
    (to != sheet).then_some(Operation::Move(to))
}

impl OfficeView {
    pub(in crate::render::sheets) fn open_move_or_copy(&self, sheet: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = self
            .workbook_session()
            .filter(|book| book.can_edit_sheet_structure())
        else {
            return;
        };
        let names = book.sheet_names();
        let Some(source) = names.get(sheet).cloned() else {
            return;
        };
        let destinations = self
            .visible_worksheet_indices()
            .map(|index| (index, SharedString::from(names[index].clone())))
            .chain(std::iter::once((names.len(), "(move to end)".into())))
            .collect();
        let can_copy = book.can_copy_sheet(sheet);
        let can_move_to_new_book = can_copy && book.can_delete_sheet(sheet);
        let has_other_sheets = names.len() > 1;
        let has_source_path = self.tab_path().is_some();
        let workbook = self.tab_name();
        let editor = cx.weak_entity();
        w.defer(cx, move |w, cx| {
            let workbook = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(vec![SharedString::from(workbook), NEW_BOOK.into()]),
                    Some(IndexPath::new(0)),
                    w,
                    cx,
                )
                .searchable(false)
            });
            let window = w.window_handle();
            let refresh = cx.subscribe(&workbook, move |_, _: &SelectEvent<_>, cx| {
                let _ = window.update(cx, |_, w, _| w.refresh());
            });
            let destinations = cx.new(|cx| {
                let mut list = ListState::new(Destinations(destinations), w, cx);
                list.set_selected_index(Some(IndexPath::new(0)), w, cx);
                list
            });
            let list_focus = destinations.focus_handle(cx).tab_stop(true);
            let copy = Rc::new(Cell::new(false));
            let new_book = {
                let workbook = workbook.clone();
                move |cx: &App| {
                    workbook.read(cx).selected_value().is_some_and(|value| value.as_str() == NEW_BOOK)
                }
            };
            let selection = {
                let destinations = destinations.clone();
                let copy = copy.clone();
                let new_book = new_book.clone();
                move |cx: &App| {
                    if new_book(cx) {
                        return (if copy.get() { can_copy } else { can_move_to_new_book })
                            .then_some(Operation::NewBook { copy: copy.get() });
                    }
                    let list = destinations.read(cx);
                    let index = list.selected_index()?.row;
                    let (boundary, _) = list.delegate().0.get(index)?;
                    operation(sheet, *boundary, copy.get())
                }
            };
            let submit = {
                let selection = selection.clone();
                move |w: &mut Window, cx: &mut App| {
                    let Some(operation) = selection(cx) else {
                        return;
                    };
                    w.close_dialog(cx);
                    let _ = editor.update(cx, |view, cx| {
                        if !view.can_edit_sheet_tabs(cx)
                            || view
                                .workbook_session()
                                .and_then(|book| book.sheet_names().get(sheet))
                                != Some(&source)
                        {
                            return;
                        }
                        match operation {
                            Operation::Copy(before) => view.copy_worksheet(sheet, before, w, cx),
                            Operation::Move(to) => {
                                if view.move_sheet_tab(sheet, to, w, cx) {
                                    view.reveal_worksheet_tab(to);
                                    cx.notify();
                                }
                            }
                            Operation::NewBook { copy } => {
                                view.transfer_worksheet_to_new_book(sheet, copy, w, cx);
                            }
                        }
                    });
                }
            };
            w.open_dialog(cx, move |dialog, w, cx| {
                let _ = &refresh;
                let colors = ui::palette(cx);
                let rows = destinations.read(cx).delegate().0.len().clamp(4, 7);
                // Leave room for the larger controls and the shared dialog footer in short windows.
                let list_height = (DESTINATION_ROW_HEIGHT * rows as f32 + px(2.))
                    .min((w.viewport_size().height - px(298.)).max(px(74.)));
                let toggle = copy.clone();
                let enter = submit.clone();
                let ok = submit.clone();
                let to_new_book = new_book(cx);
                let field_label = |text: &'static str| {
                    div()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(text)
                };
                let body = col()
                    .flex_none()
                    .gap(px(12.))
                    .text_size(px(14.))
                    .child(
                        col()
                            .gap_2()
                            .child(field_label("To book"))
                            .child(
                                div()
                                    .debug_selector(|| "worksheet-move-copy-book".into())
                                    .w_full()
                                    .child(
                                        Select::new(&workbook)
                                            .small()
                                            .id("worksheet-move-copy-book")
                                            .accessibility_label("To book")
                                            .h(px(36.))
                                            .w_full(),
                                    ),
                            ),
                    )
                    .when(!to_new_book, |body| body.child(
                        col().gap_2().child(field_label("Before sheet")).child(
                            div()
                                .h(list_height)
                                .flex_none()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(colors.line)
                                .overflow_hidden()
                                .capture_action(move |_: &Confirm, w, cx| {
                                    cx.stop_propagation();
                                    enter(w, cx);
                                })
                                .child(List::new(&destinations).small().size_full()),
                        ),
                    ))
                    .when(to_new_book && has_other_sheets && !has_source_path, |body| {
                        body.child("Save this workbook first if the sheet uses formulas that refer to other sheets.")
                    })
                    .when(to_new_book && can_move_to_new_book && !copy.get(), |body| {
                        body.child("Formulas in this workbook that refer to the moved sheet may show #REF!.")
                    })
                    .when(to_new_book && can_copy && !can_move_to_new_book && !copy.get(), |body| {
                        body.child("Copy this sheet to keep one visible sheet in the current workbook.")
                    })
                    .child(
                        div()
                            .self_start()
                            .debug_selector(|| "worksheet-move-copy-checkbox".into())
                            .child(
                                Checkbox::new(
                                    "worksheet-create-copy",
                                    "Create a copy",
                                    copy.get(),
                                    move |checked, w, _| {
                                        toggle.set(*checked);
                                        w.refresh();
                                    },
                                )
                                .enabled(can_copy)
                                .text_size(px(14.))
                                .line_height(px(22.)),
                            ),
                    );
                let primary =
                    action_button("worksheet-move-copy-ok", "OK", move |_, w, cx| ok(w, cx))
                        .enabled(selection(cx).is_some())
                        .primary()
                        .min_w(px(80.))
                        .labeled("", "OK");
                ui::dialog::form(
                    dialog,
                    "worksheet-move-copy",
                    "Move or Copy",
                    body,
                    primary,
                    colors,
                )
                .width(px(442.))
            });
            w.on_next_frame(move |w, cx| list_focus.focus(w, cx));
        });
    }
}
