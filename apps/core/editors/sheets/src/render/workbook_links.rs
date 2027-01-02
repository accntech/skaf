//! Explicit refresh of embedded external workbook data.
use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{App, Context, PathPromptOptions, Window, div, prelude::*, px};
use gpui_component::WindowExt;
use skaf_sheets_engine::ExternalWorkbookLink;
use ui::{action_button, col};

use crate::{OfficeView, document::Edits};

impl OfficeView {
    pub(super) fn show_workbook_links(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(book) = self.workbook_session() else {
            return;
        };
        let links = book.external_workbooks();
        if links.is_empty() {
            return;
        }
        let selected = Rc::new(Cell::new(0));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, cx| {
            let rows = links.iter().enumerate().map(|(n, link)| {
                let selected = selected.clone();
                let active = n == selected.get();
                action_button(
                    ("sheets-linked-source", n),
                    link.target.clone(),
                    move |_, w, _| {
                        selected.set(n);
                        w.refresh();
                    },
                )
                .child(div().min_w_0().flex_1().truncate().child(format!("[{}] {}", link.index, link.file_name())))
                .selected(active)
                .tip(link.target.clone())
            });
            let choose = {
                let links = links.clone();
                let selected = selected.clone();
                let editor = editor.clone();
                move |w: &mut Window, cx: &mut App| {
                    let link = links[selected.get()].clone();
                    let _ =
                        editor.update(cx, |view, cx| view.choose_workbook_link_source(link, w, cx));
                }
            };
            let click = choose.clone();
            ui::dialog::form(
                dialog,
                "sheets-workbook-links-dialog",
                "Workbook links",
                col().gap_2()
                    .child("Choose the link to refresh. Values from the selected file, including hidden sheets, will be saved in this workbook.")
                    .children(rows),
                action_button(
                    "sheets-refresh-link",
                    "Choose source file",
                    move |_, w, cx| {
                        w.close_dialog(cx);
                        click(w, cx);
                    },
                )
                .primary()
                .debug_selector(|| "sheets-refresh-link".into())
                .labeled("", "Choose source file"),
                ui::palette(cx),
            )
            .width(px(460.))
            .on_ok(move |_, w, cx| {
                choose(w, cx);
                true
            })
        });
    }

    fn choose_workbook_link_source(
        &mut self,
        link: ExternalWorkbookLink,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revision = self.history.revision();
        let answer = desktop_shell::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Refresh workbook link from file".into()),
            },
            Some(("Excel workbooks", vec!["xlsx", "xlsm"])),
        );
        cx.spawn_in(w, async move |editor, cx| {
            let result = answer.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |view, cx| {
                    let path = match result {
                        Ok(Some(paths)) => paths.into_iter().next(),
                        Ok(None) => return,
                        Err(error) => {
                            view.set_sheet_error(error, cx);
                            return;
                        }
                    };
                    let Some(path) = path else {
                        return;
                    };
                    if view.history.revision() != revision || view.busy() {
                        return;
                    }
                    view.refresh_link_from_file(link, path, w, cx);
                })
            });
        })
        .detach();
    }

    fn refresh_link_from_file(
        &mut self,
        link: ExternalWorkbookLink,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        if !book.external_workbooks().contains(&link) {
            return;
        }
        self.run(
            w,
            cx,
            move || {
                let changed = book.refresh_external_workbook(link.index, &path)?;
                Ok(changed.then_some(book))
            },
            |view, book, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, book) {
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
    use super::*;
    use crate::{PreparedOffice, Root};
    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };
    use skaf_sheets_engine::{CellValue, WorkbookSession, new_workbook};
    use std::{path::Path, sync::Arc};

    fn prepare(folder: &Path) -> anyhow::Result<(PreparedOffice, PathBuf)> {
        let source = folder.join("Forecast.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_cell(0, 0, 0, CellValue::Number(97.))?;
        std::fs::write(&source, book.save_bytes()?)?;
        let mut dest = WorkbookSession::open(new_workbook()?.into())?;
        dest.paste_external_links(
            &[0],
            &source,
            "Sheet1",
            &[((0, 0), (0, 0), CellValue::Number(38.))],
        )?;
        let path = folder.join("Summary.xlsx");
        std::fs::write(&path, dest.save_bytes()?)?;
        Ok((PreparedOffice::open(path)?, source))
    }

    #[gpui::test]
    fn choosing_a_workbook_link_source_refreshes_and_can_be_undone(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let (prepared, source) = prepare(folder.path()).unwrap();
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1200.), px(680.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_navigation = true;
                view
            });
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for selector in ["sheets-workbook-links", "sheets-refresh-link"] {
            visual.run_until_parked();
            visual.update(|w, cx| w.draw(cx).clear(cx));
            let point = visual.debug_bounds(selector).unwrap().center();
            visual.simulate_click(point, Modifiers::default());
        }
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![source]));
        visual.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert_eq!(
                    view.workbook_session()
                        .unwrap()
                        .cell(0, 0, 0)
                        .unwrap()
                        .value
                        .unwrap()
                        .text,
                    "97"
                );
                assert!(view.history.can_step(false));
                view.step_history(false, w, cx);
            });
        });
        visual.run_until_parked();
        visual.update(|_, cx| {
            let view = editor.read(cx);
            assert_eq!(
                view.workbook_session()
                    .unwrap()
                    .cell(0, 0, 0)
                    .unwrap()
                    .value
                    .unwrap()
                    .text,
                "38"
            );
        });
    }

    #[test]
    #[ignore = "captures the native workbook links dialog and refreshed grid"]
    fn capture_workbook_link_refresh() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let (prepared, source) = prepare(folder.path())?;
        let dest = PathBuf::from(std::env::var_os("SKAF_SHEETS_INTEROP_CAPTURE").unwrap());
        std::fs::create_dir_all(&dest)?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1040.), px(620.)), |w, cx| {
                ui::theme::set_theme(
                    ui::Colors::new(false),
                    ui::theme::DEFAULT_FONT_FAMILY.into(),
                    w,
                    cx,
                );
                let view = cx.new(|cx| {
                    let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                    view.show_navigation = true;
                    view.show_inspector = false;
                    view
                });
                editor = Some(view.clone());
                cx.new(|cx| Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let frame = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            cx.capture_screenshot(window)?.save(dest.join(name))?;
            Ok(())
        };
        frame(&mut cx, "links-01.png")?;
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.show_workbook_links(w, cx))
        })?;
        frame(&mut cx, "links-02.png")?;
        let mut selectors = TestAppContext::single();
        selectors.app = cx.app.clone();
        let mut visual = VisualTestContext::from_window(window, &selectors);
        assert!(
            visual
                .debug_bounds("sheets-workbook-links-dialog")
                .is_some()
        );
        cx.update_window(window, |_, w, cx| {
            w.close_dialog(cx);
            editor.update(cx, |view, cx| {
                let link = view
                    .workbook_session()
                    .unwrap()
                    .external_workbooks()
                    .remove(0);
                view.refresh_link_from_file(link, source, w, cx);
            });
        })?;
        frame(&mut cx, "links-03.png")?;
        cx.update(|cx| {
            assert_eq!(
                editor
                    .read(cx)
                    .workbook_session()
                    .unwrap()
                    .cell(0, 0, 0)
                    .unwrap()
                    .value
                    .unwrap()
                    .text,
                "97"
            )
        });
        Ok(())
    }
}
