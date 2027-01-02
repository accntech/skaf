//! Choose a chart type for the selected PivotTable report.

use std::{cell::Cell, rc::Rc};

use gpui::{App, Context, Window, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::ChartKind;

use super::{OfficeView, chart_tools::chart_preview};
use crate::document::{Edits, Target};

impl OfficeView {
    pub(super) fn open_sheet_pivot_chart(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return;
        };
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        let cell = (row, column);
        let workbook_name = self
            .tab_path()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled.xlsx")
            .to_owned();
        let revision = self.history.revision();
        self.run(
            w,
            cx,
            move || Ok((book.pivot_chart_source(sheet, cell)?, book)),
            move |view, (source, book), w, cx| {
                if view.index != sheet || view.history.revision() != revision {
                    return;
                }
                let title = cx.new(|cx| InputState::new(w, cx).placeholder("Chart title"));
                let kind = Rc::new(Cell::new(ChartKind::Column));
                let editor = cx.weak_entity();
                w.open_dialog(cx, move |dialog, _, app| {
                    let colors = ui::palette(app);
                    let options = ui::row().flex_wrap().gap_1().children(
                        ChartKind::ALL
                            .into_iter()
                            .filter(|choice| *choice != ChartKind::Scatter)
                            .map(|choice| {
                                let kind = kind.clone();
                                let selected = kind.get() == choice;
                                ui::action_button(
                                    ("pivot-chart-kind", choice as usize),
                                    choice.label(),
                                    move |_, w, _| {
                                        kind.set(choice);
                                        w.refresh();
                                    },
                                )
                                .outline()
                                .selected(selected)
                                .labeled("", choice.label())
                            }),
                    );
                    let preview = book.chart_data(sheet, source.data, true, true, kind.get());
                    let enabled = preview.is_ok();
                    let body = ui::col()
                        .gap_3()
                        .child(source.name.clone())
                        .child(options)
                        .child(ui::field(&title, false, |field| {
                            field.aria_label("Chart title")
                        }))
                        .child(match preview {
                            Ok(data) => chart_preview(kind.get(), data, colors),
                            Err(error) => gpui::div()
                                .text_color(colors.muted)
                                .child(error.to_string()),
                        });
                    let apply = {
                        let (editor, kind, title, filename) = (
                            editor.clone(),
                            kind.clone(),
                            title.clone(),
                            workbook_name.clone(),
                        );
                        move |w: &mut Window, cx: &mut App| {
                            if !enabled {
                                return false;
                            }
                            let title = title.read(cx).value().trim().to_owned();
                            let (kind, filename) = (kind.get(), filename.clone());
                            let _ = editor.update(cx, |view, cx| {
                                if view.index != sheet
                                    || view.history.revision() != revision
                                    || !view.allow_navigation(cx)
                                {
                                    view.set_sheet_error(
                                        anyhow::anyhow!(
                                            "The workbook changed. Open PivotChart again."
                                        ),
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
                                        book.create_pivot_chart(
                                            sheet, cell, kind, &title, &filename,
                                        )?;
                                        Ok(book)
                                    },
                                    |view, book, w, cx| {
                                        if let Some(opened) = &mut view.opened {
                                            let previous = std::mem::replace(
                                                &mut opened.edits,
                                                Edits::Workbook(book),
                                            );
                                            let weight = previous.snapshot_weight();
                                            view.history.apply(previous, weight);
                                            view.status = Some((
                                                false,
                                                "PivotChart added to the worksheet.".into(),
                                            ));
                                            view.refresh_sheet_results(w, cx);
                                        }
                                    },
                                );
                            });
                            true
                        }
                    };
                    let primary =
                        ui::action_button("sheet-pivot-chart-apply", "Insert PivotChart", {
                            let apply = apply.clone();
                            move |_, w, cx| {
                                if apply(w, cx) {
                                    w.close_dialog(cx);
                                }
                            }
                        })
                        .primary()
                        .enabled(enabled)
                        .labeled("chart-column", "Insert PivotChart");
                    ui::dialog::form(
                        dialog,
                        "sheet-pivot-chart",
                        "PivotChart",
                        body,
                        primary,
                        colors,
                    )
                    .width(px(520.))
                    .on_ok(move |_, w, cx| apply(w, cx))
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{
        AnyWindowHandle, AppContext as _, HeadlessAppContext, TestAppContext, VisualTestContext,
        px, size,
    };
    use skaf_sheets_engine::{CellMerge, CellValue, WorkbookSession, new_workbook};

    use crate::{OfficeView, PreparedOffice, Root};

    #[test]
    fn pivot_chart_uses_the_report_clicked_in_the_native_grid() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("PivotChart example.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Text("Region"))?;
        book.set_cell(0, 0, 1, CellValue::Text("Sales"))?;
        for (i, (label, amount)) in [("East", 20.), ("West", 13.), ("East", 9.)]
            .into_iter()
            .enumerate()
        {
            book.set_cell(0, i as u32 + 1, 0, CellValue::Text(label))?;
            book.set_cell(0, i as u32 + 1, 1, CellValue::Number(amount))?;
        }
        let range = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 3,
            last_col: 1,
        };
        let report = book.create_pivot_table(0, range, "Region", "Sales", "sum")?;
        std::fs::write(&path, book.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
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
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = app
            .open_window(size(px(1060.), px(700.)), |w, cx| {
                let entity = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(entity.clone());
                cx.new(|cx| Root::new(entity, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let draw = |cx: &mut HeadlessAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
        };
        draw(&mut app)?;
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.go_to_range((report, 2, 0), (report, 2, 0), w, cx)
            });
        })?;
        draw(&mut app)?;
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.open_sheet_pivot_chart(w, cx));
        })?;
        draw(&mut app)?;
        let mut test = TestAppContext::single();
        test.app = app.app.clone();
        let mut visual = VisualTestContext::from_window(window, &test);
        let apply = visual
            .debug_bounds("sheet-pivot-chart-apply")
            .unwrap()
            .center();
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
            app.capture_screenshot(window)?
                .save(output.join("pivot-chart-dialog.png"))?;
        }
        visual.simulate_click(apply, gpui::Modifiers::default());
        draw(&mut app)?;
        assert!(visual.debug_bounds("sheet-chart-2-3").is_some());
        if let Some(output) = &output {
            app.capture_screenshot(window)?
                .save(output.join("pivot-chart-on-sheet.png"))?;
        }
        Ok(())
    }
}
