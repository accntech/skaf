use gpui::*;
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{SheetVisibility, WorkbookSession};
use ui::{action_button, col};

use super::OfficeView;
use crate::{Activity, PreparedOffice, open_office_window};

impl OfficeView {
    pub(super) fn confirm_delete_sheet(
        &mut self,
        sheet: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .workbook_session()
            .filter(|book| book.can_delete_sheet(sheet))
            .and_then(|book| book.sheet_names().get(sheet))
            .cloned()
        else {
            return;
        };
        let editor = cx.weak_entity();
        w.defer(cx, move |w, cx| {
            let title = format!("Delete {name}?");
            w.open_dialog(cx, move |dialog, _, cx| {
                let (editor, name) = (editor.clone(), name.clone());
                let body = col()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child("Formulas that refer to this sheet may show #REF!.");
                let delete = action_button("delete-worksheet", "Delete", move |_, w, cx| {
                    w.close_dialog(cx);
                    let _ = editor.update(cx, |view, cx| view.delete_worksheet(&name, w, cx));
                })
                .debug_selector(|| "worksheet-delete-button".into())
                .danger()
                .labeled("", "Delete");
                ui::dialog::form(
                    dialog,
                    "worksheet-delete",
                    title.clone(),
                    body,
                    delete,
                    ui::palette(cx),
                )
                .width(px(360.))
                .overlay_closable(true)
            });
        });
    }

    fn delete_worksheet(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let Some(sheet) = book
            .sheet_names()
            .iter()
            .position(|candidate| candidate == name)
        else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(book.delete_sheet(sheet)?.then_some(book)),
            |view, book, w, cx| {
                if let Some(book) = book {
                    view.publish_worksheet_structure(book, None, w, cx);
                }
            },
        );
    }

    pub(super) fn copy_worksheet(
        &mut self,
        sheet: usize,
        before: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let copy = book.copy_sheet(sheet, before)?;
                Ok((book, copy))
            },
            |view, (book, copy), w, cx| view.publish_worksheet_structure(book, Some(copy), w, cx),
        );
    }

    pub(super) fn transfer_worksheet_to_new_book(
        &mut self,
        sheet: usize,
        copy: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let source_path = self.tab_path().map(ToOwned::to_owned);
        self.run(
            w,
            cx,
            move || {
                let bytes = book.copy_sheet_to_new_book(sheet, source_path.as_deref())?;
                let destination = PreparedOffice::unsaved_workbook(bytes)?;
                let source = if copy {
                    None
                } else {
                    book.delete_sheet(sheet)?.then_some(book)
                };
                Ok((destination, source))
            },
            |view, (destination, source), w, cx| {
                view.activity = Activity::OpeningTransferDestination;
                if let Some(open) = view.open_workbook_tab.clone() {
                    let editor = cx.weak_entity();
                    w.defer(cx, move |w, cx| {
                        let result = open(destination, w, cx);
                        let _ = editor.update(cx, |view, cx| {
                            view.finish_worksheet_transfer(result, source, w, cx);
                        });
                    });
                } else {
                    let loaded = destination.0;
                    let opening = open_office_window(loaded.source.clone(), Some(loaded), cx);
                    cx.spawn_in(w, async move |editor, cx| {
                        let result = opening.await;
                        if let Ok(handle) = &result {
                            let _ = handle.update(cx, |_, w, _| w.activate_window());
                        }
                        let _ = cx.update(|w, cx| {
                            editor.update(cx, |view, cx| {
                                view.finish_worksheet_transfer(result.map(drop), source, w, cx);
                            })
                        });
                    })
                    .detach();
                }
            },
        );
    }

    fn finish_worksheet_transfer(
        &mut self,
        opened: anyhow::Result<()>,
        source: Option<WorkbookSession>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activity = Activity::Idle;
        match opened {
            Ok(()) => {
                if let Some(source) = source {
                    let focused = w.focused(cx);
                    self.publish_worksheet_structure(source, None, w, cx);
                    if let Some(focused) = focused {
                        w.focus(&focused, cx);
                    }
                }
            }
            Err(error) => self.status = Some((true, error.to_string())),
        }
        cx.notify();
    }

    pub(super) fn set_worksheet_visibility(
        &mut self,
        sheet: usize,
        visibility: SheetVisibility,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        match book.set_sheet_visibility(sheet, visibility) {
            Ok(true) => self.publish_worksheet_structure(
                book,
                (visibility == SheetVisibility::Visible).then_some(sheet),
                w,
                cx,
            ),
            Ok(false) => {}
            Err(error) => {
                self.status = Some((true, error.to_string()));
                cx.notify();
            }
        }
    }

    fn publish_worksheet_structure(
        &mut self,
        book: WorkbookSession,
        show: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.workbook_session() else {
            return;
        };
        let same_order = current.same_sheet_order(&book);
        let active = if same_order {
            self.remember_sheet_view();
            self.index
        } else {
            let old_names = current.sheet_names().to_vec();
            self.remap_sheet_views(&old_names, book.sheet_names())
        };
        self.publish_sheet_tabs(book);
        self.set_worksheet_grouped(false);
        self.restore_sheet_view(show.unwrap_or(active), w, cx);
        self.sheets.grid.focus(w, cx);
        self.refresh_sheet_results(w, cx);
        cx.notify();
    }

    pub(super) fn group_worksheets(
        &mut self,
        sheet: usize,
        grouped: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        self.select_sheet(sheet, w, cx);
        self.set_worksheet_grouped(grouped);
        self.sheets.grid.focus(w, cx);
        cx.notify();
    }

    pub(in crate::render::sheets) fn change_worksheet_protection(
        &mut self,
        sheet: usize,
        protect: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        if !protect {
            self.apply_worksheet_protection(sheet, false, w, cx);
            return;
        }
        let editor = cx.weak_entity();
        w.defer(cx, move |w, cx| {
            w.open_dialog(cx, move |dialog, _, cx| {
                let editor = editor.clone();
                let body = col().text_size(px(14.)).line_height(px(20.)).child(
                    "Lock cell edits and formatting. You can turn protection off from this tab’s menu.",
                );
                let protect = action_button("protect-worksheet", "Protect", move |_, w, cx| {
                    w.close_dialog(cx);
                    let _ = editor.update(cx, |view, cx| {
                        view.apply_worksheet_protection(sheet, true, w, cx)
                    });
                })
                .debug_selector(|| "worksheet-protect-button".into())
                .primary()
                .labeled("", "Protect");
                ui::dialog::form(
                    dialog,
                    "worksheet-protect",
                    "Protect Sheet",
                    body,
                    protect,
                    ui::palette(cx),
                )
                .width(px(380.))
                .overlay_closable(true)
            });
        });
    }

    fn apply_worksheet_protection(
        &mut self,
        sheet: usize,
        protect: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(book.set_sheet_protected(sheet, protect)?.then_some(book)),
            |view, book, w, cx| {
                if let Some(book) = book {
                    view.publish_worksheet_structure(book, None, w, cx);
                }
            },
        );
    }
}
