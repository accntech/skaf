//! Worksheet page-break commands and print header and footer form.
use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Div, Entity, Window, prelude::*, px};
use gpui_component::{
    WindowExt as _,
    input::{Textarea, TextareaState},
};
use skaf_sheets_engine::{HeaderFooterPage, PageBreakChange, PrintHeaderFooter};
use ui::{Checkbox, action_button, col, row};

use super::OfficeView;

impl OfficeView {
    pub(super) fn insert_sheet_page_break(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_sheet_page_break(false, w, cx);
    }

    pub(super) fn remove_sheet_page_break(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_sheet_page_break(true, w, cx);
    }

    pub(super) fn reset_sheet_page_breaks(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let sheet = self.index;
        self.change_sheet_print_settings(
            "Manual page breaks cleared.",
            move |book| book.change_page_breaks(sheet, PageBreakChange::Reset),
            w,
            cx,
        );
    }

    fn edit_sheet_page_break(&mut self, remove: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.selected_range() else {
            return;
        };
        let (rows, columns) = range.dimensions();
        let row =
            (range.first.0 > 0 && rows != crate::document::GRID_ROWS).then_some(range.first.0);
        let column = (range.first.1 > 0 && columns != crate::document::GRID_COLUMNS)
            .then_some(range.first.1);
        if row.is_none() && column.is_none() {
            self.set_sheet_error(
                anyhow::anyhow!("Select a row below row 1 or a column after column A."),
                cx,
            );
            return;
        }
        let (change, message) = if remove {
            (
                PageBreakChange::Remove { row, column },
                "Page break removed.",
            )
        } else {
            (
                PageBreakChange::Insert { row, column },
                "Page break inserted.",
            )
        };
        let sheet = self.index;
        self.change_sheet_print_settings(
            message,
            move |book| book.change_page_breaks(sheet, change),
            w,
            cx,
        );
    }

    pub(super) fn open_sheet_header_footer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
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
                anyhow::anyhow!("Unprotect the worksheet before changing its header and footer."),
                cx,
            );
            return;
        }
        let settings = match book.print_header_footer(sheet) {
            Ok(settings) => settings,
            Err(error) => {
                self.set_sheet_error(error.into(), cx);
                return;
            }
        };
        let form = HeaderFooterForm::new(settings, w, cx);
        let invalid = Rc::new(Cell::new(false));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let body = form.render().when(invalid.get(), |body| {
                body.child(
                    gpui::div()
                        .text_color(colors.danger)
                        .child("Keep each header and footer within 255 characters."),
                )
            });
            let apply = {
                let form = form.clone();
                let invalid = invalid.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let settings = form.settings(cx);
                    if form.text_changed_and_invalid(cx) {
                        invalid.set(true);
                        w.refresh();
                        return false;
                    }
                    let _ = editor.update(cx, |view, cx| {
                        if view.index != sheet || view.history.revision() != revision || view.busy()
                        {
                            view.set_sheet_error(
                                anyhow::anyhow!(
                                    "The workbook changed. Open Header & Footer again."
                                ),
                                cx,
                            );
                            return;
                        }
                        view.change_sheet_print_settings(
                            "Header and footer updated.",
                            move |book| book.set_print_header_footer(sheet, settings),
                            w,
                            cx,
                        );
                    });
                    true
                }
            };
            let primary = action_button("sheets-header-footer-apply", "Apply", {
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
                "sheets-header-footer",
                "Header & Footer",
                body,
                primary,
                colors,
            )
            .width(px(485.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }
}

#[derive(Clone)]
struct HeaderFooterForm {
    fields: [Entity<TextareaState>; 6],
    originals: Rc<[String; 6]>,
    flags: [Rc<Cell<bool>>; 4],
}

impl HeaderFooterForm {
    fn new(settings: PrintHeaderFooter, w: &mut Window, cx: &mut App) -> Self {
        let originals = Rc::new([
            settings.standard.header,
            settings.standard.footer,
            settings.even.header,
            settings.even.footer,
            settings.first.header,
            settings.first.footer,
        ]);
        let fields = std::array::from_fn(|index| {
            cx.new(|cx| TextareaState::new(w, cx).default_value(originals[index].clone()))
        });
        let flags = [
            settings.different_even_pages,
            settings.different_first_page,
            settings.scale_with_document,
            settings.align_with_margins,
        ]
        .map(|checked| Rc::new(Cell::new(checked)));
        Self {
            fields,
            originals,
            flags,
        }
    }

    fn render(&self) -> Div {
        col()
            .gap_3()
            .child("Use &L, &C, or &R to position text and &P to insert the page number.")
            .child(self.fields(0, "Header", "Footer"))
            .child(self.checkbox(0, "Different even pages"))
            .when(self.flags[0].get(), |body| {
                body.child(self.fields(2, "Even-page header", "Even-page footer"))
            })
            .child(self.checkbox(1, "Different first page"))
            .when(self.flags[1].get(), |body| {
                body.child(self.fields(4, "First-page header", "First-page footer"))
            })
            .child(self.checkbox(2, "Scale with the worksheet"))
            .child(self.checkbox(3, "Align with page margins"))
    }

    fn fields(&self, index: usize, header: &'static str, footer: &'static str) -> Div {
        let field = |label, index: usize| {
            col().gap_1().flex_1().min_w_0().child(label).child(
                Textarea::new(&self.fields[index])
                    .aria_label(label)
                    .h(px(54.)),
            )
        };
        row()
            .items_start()
            .gap_2()
            .child(field(header, index))
            .child(field(footer, index + 1))
    }

    fn checkbox(&self, index: usize, label: &'static str) -> Checkbox {
        let flag = self.flags[index].clone();
        Checkbox::named(
            ("sheets-header-footer-option", index),
            label,
            flag.get(),
            move |checked, w, _| {
                flag.set(*checked);
                w.refresh();
            },
        )
    }

    fn text_changed_and_invalid(&self, cx: &App) -> bool {
        self.fields
            .iter()
            .zip(self.originals.iter())
            .any(|(input, original)| {
                let value = input.read(cx).value();
                value.as_str() != original.as_str() && value.encode_utf16().count() > 255
            })
    }

    fn settings(&self, cx: &App) -> PrintHeaderFooter {
        let page = |index: usize| HeaderFooterPage {
            header: self.fields[index].read(cx).value().to_string(),
            footer: self.fields[index + 1].read(cx).value().to_string(),
        };
        PrintHeaderFooter {
            standard: page(0),
            even: page(2),
            first: page(4),
            different_even_pages: self.flags[0].get(),
            different_first_page: self.flags[1].get(),
            scale_with_document: self.flags[2].get(),
            align_with_margins: self.flags[3].get(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };
    use skaf_sheets_engine::{ManualPageBreaks, WorkbookSession, new_workbook};

    use super::*;
    use crate::{PreparedOffice, Root};

    #[test]
    fn header_footer_uses_shared_dialog_and_page_breaks_apply_to_selection() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_PRINT_CONTENT_CAPTURE").map(PathBuf::from);
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let header_footer = PrintHeaderFooter {
            standard: HeaderFooterPage {
                header: "&CWeekly report".into(),
                footer: "&RPage &P".into(),
            },
            different_first_page: true,
            first: HeaderFooterPage {
                header: "&CExecutive summary".into(),
                footer: String::new(),
            },
            ..Default::default()
        };
        book.set_print_header_footer(0, header_footer.clone())?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Page settings.xlsx");
        std::fs::write(&path, book.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1040.), px(800.)), |w, cx| {
                ui::theme::set_theme(
                    ui::Colors::new(true),
                    ui::theme::DEFAULT_FONT_FAMILY.into(),
                    w,
                    cx,
                );
                let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(view.clone());
                cx.new(|cx| Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let draw = |cx: &mut HeadlessAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
        };
        draw(&mut cx)?;
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.go_to_range((0, 3, 2), (0, 3, 2), w, cx);
                view.insert_sheet_page_break(w, cx);
            });
        })?;
        draw(&mut cx)?;
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(
                    view.workbook_session()
                        .unwrap()
                        .manual_page_breaks(0)
                        .unwrap(),
                    ManualPageBreaks {
                        rows: vec![3],
                        columns: vec![2]
                    }
                );
                view.open_sheet_header_footer(w, cx);
            });
        })?;
        draw(&mut cx)?;
        if let Some(output) = output {
            std::fs::create_dir_all(&output)?;
            cx.capture_screenshot(window)?
                .save(output.join("header-footer.png"))?;
        }
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        let mut visual = VisualTestContext::from_window(window, &app);
        assert!(visual.debug_bounds("sheets-header-footer").is_some());
        let apply = visual.debug_bounds("sheets-header-footer-apply").unwrap();
        visual.simulate_click(apply.center(), Modifiers::default());
        draw(&mut cx)?;
        assert!(visual.debug_bounds("sheets-header-footer").is_none());
        visual.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.print_header_footer(0).unwrap(), header_footer);
        });
        Ok(())
    }
}
