use gpui::{Context, Styled, Window, div, prelude::*, px};
use gpui_component::WindowExt as _;
use ui::{InputState, action_button, col, row};

use super::OfficeView;
use crate::document::column_label;

impl OfficeView {
    pub(super) fn open_sheet_scenarios(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let Some(book) = self.workbook_session() else {
            return;
        };
        let scenarios = match book.worksheet_scenarios(sheet) {
            Ok(scenarios) => scenarios,
            Err(error) => {
                self.set_sheet_error(error.into(), cx);
                return;
            }
        };
        let protected = book.sheet_protected(sheet);
        let selection = self.selected_range();
        let name = cx.new(|cx| InputState::new(w, cx).placeholder("Budget forecast"));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let list = col()
                .id("sheets-scenarios-list")
                .max_h(px(235.))
                .overflow_y_scroll()
                .gap_2()
                .when(scenarios.is_empty(), |list| {
                    list.child(div().text_color(colors.muted).child("No saved scenarios."))
                })
                .children(scenarios.iter().enumerate().map(|(index, scenario)| {
                    let show_name = scenario.name.clone();
                    let delete_name = scenario.name.clone();
                    let show_editor = editor.clone();
                    let delete_editor = editor.clone();
                    row()
                        .gap_2()
                        .items_center()
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(scenario.name.clone()))
                                .when(!scenario.can_show, |entry| {
                                    entry.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(colors.muted)
                                            .child("Unsupported inputs"),
                                    )
                                }),
                        )
                        .child(
                            action_button(
                                ("sheets-scenario-show", index),
                                "Show",
                                move |_, w, app| {
                                    w.close_dialog(app);
                                    let _ = show_editor.update(app, |view, cx| {
                                        if view.can_change_scenario(sheet, revision, cx) {
                                            let name = show_name.clone();
                                            view.change_sheet_print_settings(
                                                "Scenario applied.",
                                                move |book| {
                                                    book.show_worksheet_scenario(sheet, &name)
                                                },
                                                w,
                                                cx,
                                            );
                                        }
                                    });
                                },
                            )
                            .outline()
                            .enabled(!protected && scenario.can_show)
                            .labeled("", "Show"),
                        )
                        .child(
                            action_button(
                                ("sheets-scenario-delete", index),
                                "Delete",
                                move |_, w, app| {
                                    w.close_dialog(app);
                                    let _ = delete_editor.update(app, |view, cx| {
                                        if view.can_change_scenario(sheet, revision, cx) {
                                            let name = delete_name.clone();
                                            view.change_sheet_print_settings(
                                                "Scenario deleted.",
                                                move |book| {
                                                    book.delete_worksheet_scenario(sheet, &name)
                                                },
                                                w,
                                                cx,
                                            );
                                        }
                                    });
                                },
                            )
                            .outline()
                            .enabled(!protected && scenario.can_delete)
                            .labeled("", "Delete"),
                        )
                }));
            let body = col()
                .gap_3()
                .child(list)
                .when(protected, |body| {
                    body.child("Unprotect the worksheet to make changes.")
                })
                .when_some(selection.filter(|_| !protected), |body, range| {
                    let first = format!("{}{}", column_label(range.first.1), range.first.0 + 1);
                    let last = format!("{}{}", column_label(range.last.1), range.last.0 + 1);
                    let cells = if first == last {
                        first
                    } else {
                        format!("{first}:{last}")
                    };
                    body.child(format!("Changing cells {cells}"))
                        .child("Select up to 32 cells containing numbers.")
                        .child(col().gap_1().child("Scenario name").child(ui::field(
                            &name,
                            false,
                            |field| field.aria_label("Scenario name"),
                        )))
                });
            let save = {
                let name = name.clone();
                let editor = editor.clone();
                move |w: &mut Window, app: &mut gpui::App| {
                    let Some(range) = selection.filter(|_| !protected) else {
                        return false;
                    };
                    let name = name.read(app).value().trim().to_owned();
                    if name.is_empty() {
                        return false;
                    }
                    let _ = editor.update(app, |view, cx| {
                        if view.can_change_scenario(sheet, revision, cx) {
                            view.change_sheet_print_settings(
                                "Scenario saved.",
                                move |book| {
                                    book.capture_worksheet_scenario(
                                        sheet,
                                        &name,
                                        range.first,
                                        range.last,
                                    )
                                },
                                w,
                                cx,
                            );
                        }
                    });
                    true
                }
            };
            let primary = action_button("sheets-scenario-add", "Save Scenario", {
                let save = save.clone();
                move |_, w, app| {
                    if save(w, app) {
                        w.close_dialog(app);
                    }
                }
            })
            .primary()
            .enabled(!protected && selection.is_some())
            .labeled("", "Save Scenario");
            ui::dialog::form(
                dialog,
                "sheets-scenarios",
                "Scenario Manager",
                body,
                primary,
                colors,
            )
            .width(px(440.))
            .on_ok(move |_, w, app| save(w, app))
        });
    }

    fn can_change_scenario(&mut self, sheet: usize, revision: u64, cx: &mut Context<Self>) -> bool {
        if self.index == sheet && self.history.revision() == revision && !self.busy() {
            return true;
        }
        self.set_sheet_error(
            anyhow::anyhow!("The workbook changed. Open Scenario Manager again."),
            cx,
        );
        false
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };
    use skaf_sheets_engine::{CellValue, WorkbookSession, new_workbook};

    use super::*;
    use crate::{PreparedOffice, Root};

    #[test]
    fn scenario_manager_shows_a_saved_scenario_from_the_shared_dialog() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_SHEET_SCENARIO_CAPTURE").map(PathBuf::from);
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Number(8.))?;
        book.set_cell(0, 0, 1, CellValue::Formula("=A1*2"))?;
        book.capture_worksheet_scenario(0, "Base forecast", (0, 0), (0, 0))?;
        book.set_cell(0, 0, 0, CellValue::Number(10.))?;
        book.capture_worksheet_scenario(0, "Higher demand", (0, 0), (0, 0))?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Forecast scenarios.xlsx");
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
                view.go_to_range((0, 0, 0), (0, 0, 0), w, cx);
                view.open_sheet_scenarios(w, cx);
            });
        })?;
        draw(&mut cx)?;
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
            cx.capture_screenshot(window)?
                .save(output.join("scenario-manager.png"))?;
        }
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        let mut visual = VisualTestContext::from_window(window, &app);
        assert!(visual.debug_bounds("sheets-scenarios").is_some());
        let show = visual
            .debug_bounds("sheets-scenario-show-0")
            .expect("Show action");
        visual.simulate_click(show.center(), Modifiers::default());
        draw(&mut cx)?;
        assert!(visual.debug_bounds("sheets-scenarios").is_none());
        visual.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.cell(0, 0, 0).unwrap().value.unwrap().text, "8");
            assert_eq!(book.cell(0, 0, 1).unwrap().value.unwrap().text, "16");
        });
        if let Some(output) = output {
            cx.capture_screenshot(window)?
                .save(output.join("scenario-applied.png"))?;
        }
        Ok(())
    }
}
