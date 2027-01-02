//! Save and restore named worksheet view snapshots.

use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::CustomWorksheetView;

use super::OfficeView;
use crate::document::Edits;

impl OfficeView {
    pub(super) fn open_sheet_custom_views(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let (Some(book), Some(range)) = (self.workbook_session().cloned(), self.selected_range())
        else {
            return;
        };
        let snapshot = CustomWorksheetView {
            name: String::new(),
            sheet: self.index,
            range: range.merge(),
            scroll: self.sheets.grid.offset(),
            zoom: self.sheets.zoom,
            gridlines: self.sheets.gridlines,
            headings: self.sheets.headings,
            formula_bar: self.sheets.formula_bar_visible,
        };
        let revision = self.history.revision();
        self.run(
            w,
            cx,
            move || {
                Ok((
                    book.worksheet_custom_views()?,
                    book.can_edit_sheet_structure(),
                ))
            },
            move |_, (saved, editable), w, cx| {
                let editor = cx.weak_entity();
                let saved = Rc::new(saved);
                let selected = Rc::new(Cell::new((!saved.is_empty()).then_some(0)));
                let name = cx.new(|cx| InputState::new(w, cx).placeholder("View name"));
                w.open_dialog(cx, move |dialog, _, app| {
                    let colors = ui::palette(app);
                    let selection = selected.get();
                    let choices = saved.iter().enumerate().map(|(index, view)| {
                        let selected = selected.clone();
                        ui::action_button(
                            ("sheet-custom-view", index),
                            view.name.clone(),
                            move |_, w, _| {
                                selected.set(Some(index));
                                w.refresh();
                            },
                        )
                        .selected(selection == Some(index))
                        .labeled("", view.name.clone())
                        .justify_start()
                    });
                    let mut body = ui::col()
                        .gap_2()
                        .when(saved.is_empty(), |body| {
                            body.child(
                                gpui::div()
                                    .text_color(colors.muted)
                                    .child("No saved views."),
                            )
                        })
                        .children(choices);
                    if editable {
                        let can_save = !name.read(app).value().trim().is_empty();
                        let save =
                            ui::action_button("sheet-custom-view-save", "Save Current View", {
                                let (snapshot, editor, name) =
                                    (snapshot.clone(), editor.clone(), name.clone());
                                move |_, w, cx| {
                                    let mut snapshot = snapshot.clone();
                                    snapshot.name = name.read(cx).value().trim().to_owned();
                                    let _ = editor.update(cx, |view, cx| {
                                        view.change_custom_view(revision, w, cx, move |book| {
                                            book.add_worksheet_custom_view(&snapshot)?;
                                            Ok(true)
                                        });
                                    });
                                    w.close_dialog(cx);
                                }
                            })
                            .outline()
                            .enabled(can_save)
                            .labeled("", "Save Current View");
                        let delete =
                            ui::action_button("sheet-custom-view-delete", "Delete View", {
                                let (editor, saved, selected) =
                                    (editor.clone(), saved.clone(), selected.clone());
                                move |_, w, cx| {
                                    let Some(name) = selected
                                        .get()
                                        .and_then(|index| saved.get(index))
                                        .map(|view| view.name.clone())
                                    else {
                                        return;
                                    };
                                    let _ = editor.update(cx, |view, cx| {
                                        view.change_custom_view(revision, w, cx, move |book| {
                                            book.delete_worksheet_custom_view(&name)
                                        });
                                    });
                                    w.close_dialog(cx);
                                }
                            })
                            .outline()
                            .enabled(selection.is_some())
                            .labeled("", "Delete View");
                        body = body
                            .child(ui::field(&name, false, |field| {
                                field.aria_label("View name")
                            }))
                            .child(ui::row().gap_2().child(save).child(delete));
                    }
                    let apply = {
                        let (editor, saved, selected) =
                            (editor.clone(), saved.clone(), selected.clone());
                        move |w: &mut Window, cx: &mut App| {
                            let Some(snapshot) = selected.get().and_then(|index| saved.get(index))
                            else {
                                return false;
                            };
                            editor
                                .update(cx, |view, cx| {
                                    view.apply_custom_view(snapshot, revision, w, cx)
                                })
                                .unwrap_or(false)
                        }
                    };
                    let primary = ui::action_button("sheet-custom-view-apply", "Apply View", {
                        let apply = apply.clone();
                        move |_, w, cx| {
                            if apply(w, cx) {
                                w.close_dialog(cx);
                            }
                        }
                    })
                    .primary()
                    .enabled(selection.is_some())
                    .labeled("", "Apply View");
                    ui::dialog::form(
                        dialog,
                        "sheet-custom-views",
                        "Custom Views",
                        body,
                        primary,
                        colors,
                    )
                    .width(px(410.))
                    .on_ok(move |_, w, cx| apply(w, cx))
                });
            },
        );
    }

    fn apply_custom_view(
        &mut self,
        snapshot: &CustomWorksheetView,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.history.revision() != revision || !self.allow_navigation(cx) {
            self.set_sheet_error(
                anyhow::anyhow!("The workbook changed. Open Custom Views again."),
                cx,
            );
            return false;
        }
        if !self.worksheet_is_visible(snapshot.sheet) {
            self.set_sheet_error(
                anyhow::anyhow!("Unhide the saved view's worksheet before opening it."),
                cx,
            );
            return false;
        }
        let range = snapshot.range;
        self.go_to_range(
            (snapshot.sheet, range.first_row, range.first_col),
            (snapshot.sheet, range.last_row, range.last_col),
            w,
            cx,
        );
        self.set_sheet_zoom(snapshot.zoom, w, cx);
        self.sheets.gridlines = snapshot.gridlines;
        self.sheets.headings = snapshot.headings;
        self.sheets.formula_bar_visible = snapshot.formula_bar;
        self.sheets.grid.restore_offset(snapshot.scroll);
        self.origin = self.sheets.grid.origin();
        cx.notify();
        true
    }

    fn change_custom_view(
        &mut self,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(
            &mut skaf_sheets_engine::WorkbookSession,
        ) -> Result<bool, skaf_sheets_engine::Error>
        + Send
        + 'static,
    ) {
        if self.history.revision() != revision || self.busy() {
            self.set_sheet_error(
                anyhow::anyhow!("The workbook changed. Open Custom Views again."),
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
            move || Ok(change(&mut book)?.then_some(book)),
            |view, next, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, next) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{
        AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, TestAppContext,
        VisualTestContext, px, size,
    };
    use skaf_sheets_engine::{CellMerge, CustomWorksheetView, WorkbookSession, new_workbook};

    use crate::{OfficeView, PreparedOffice, Root, document::Target};

    #[test]
    fn applying_a_custom_view_restores_range_zoom_and_visible_controls() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Saved custom view.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.add_worksheet_custom_view(&CustomWorksheetView {
            name: "Review".into(),
            sheet: 0,
            range: CellMerge {
                first_row: 3,
                first_col: 2,
                last_row: 5,
                last_col: 3,
            },
            scroll: (120., 48.),
            zoom: 125.,
            gridlines: false,
            headings: false,
            formula_bar: false,
        })?;
        std::fs::write(&file, book.save_bytes()?)?;
        let prepared = PreparedOffice::open(file)?;
        let output = std::env::var_os("SKAF_PIVOT_CONTROLS_CAPTURE").map(std::path::PathBuf::from);
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        app.update(|cx| {
            ui::init(cx);
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = app
            .open_window(size(px(1040.), px(680.)), |w, cx| {
                let entity = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(entity.clone());
                cx.new(|cx| Root::new(entity, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let draw = |app: &mut HeadlessAppContext| {
            app.run_until_parked();
            app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
        };
        draw(&mut app)?;
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.open_sheet_custom_views(w, cx))
        })?;
        draw(&mut app)?;
        let mut test = TestAppContext::single();
        test.app = app.app.clone();
        let mut visual = VisualTestContext::from_window(window, &test);
        let apply = visual
            .debug_bounds("sheet-custom-view-apply")
            .unwrap()
            .center();
        visual.simulate_click(apply, Modifiers::default());
        draw(&mut app)?;
        app.update(|cx| {
            let view = editor.read(cx);
            assert_eq!(view.selection, Some(Target::Cell(0, 3, 2)));
            assert_eq!(view.selected_range().unwrap().last, (5, 3));
            assert_eq!(view.sheets.zoom, 125.);
            assert!(!view.sheets.gridlines && !view.sheets.headings);
            assert!(!view.sheets.formula_bar_visible);
            assert_eq!(view.sheets.grid.offset(), (120., 48.));
        });
        if let Some(output) = output {
            std::fs::create_dir_all(&output)?;
            app.capture_screenshot(window)?
                .save(output.join("restored-custom-view.png"))?;
        }
        Ok(())
    }
}
