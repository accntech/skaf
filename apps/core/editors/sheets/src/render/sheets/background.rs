//! Choose or remove a worksheet background image, with one undo checkpoint.

use std::path::PathBuf;

use gpui::{Context, PathPromptOptions, Window};
use skaf_sheets_engine::MAX_WORKSHEET_PICTURE_BYTES;

use super::OfficeView;
use crate::document::{Edits, read_local};

impl OfficeView {
    pub(super) fn choose_sheet_background(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let sheet = self.index;
        let revision = self.history.revision();
        let choice = desktop_shell::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose Worksheet Background".into()),
            },
            Some(("Pictures", vec!["png", "jpg", "jpeg"])),
        );
        cx.spawn_in(w, async move |editor, cx| {
            let choice = choice.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |view, cx| {
                    let paths = match choice {
                        Ok(Some(paths)) => paths,
                        Ok(None) => return,
                        Err(error) => {
                            view.set_sheet_error(error, cx);
                            return;
                        }
                    };
                    if view.index == sheet
                        && view.history.revision() == revision
                        && !view.busy()
                        && let Some(path) = paths.into_iter().next()
                    {
                        view.change_sheet_background(Some(path), w, cx);
                    }
                })
            });
        })
        .detach();
    }

    pub(super) fn clear_sheet_background(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.change_sheet_background(None, w, cx);
    }

    fn change_sheet_background(
        &mut self,
        path: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let sheet = self.index;
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let adding = path.is_some();
        self.run(
            w,
            cx,
            move || {
                let bytes = path
                    .as_deref()
                    .map(|path| read_local(path, MAX_WORKSHEET_PICTURE_BYTES as u64))
                    .transpose()?;
                Ok(book.set_worksheet_background(sheet, bytes)?.then_some(book))
            },
            move |view, updated, w, cx| {
                if let (Some(opened), Some(updated)) = (&mut view.opened, updated) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(updated));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.status = Some((
                        false,
                        if adding {
                            "Worksheet background added."
                        } else {
                            "Worksheet background removed."
                        }
                        .into(),
                    ));
                    view.refresh_sheet_results(w, cx);
                    cx.notify();
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, AppContext as _, HeadlessAppContext, TestAppContext, VisualTestContext,
        px, size,
    };
    use skaf_sheets_engine::{CellValue, WorkbookSession, new_workbook};

    use super::OfficeView;
    use crate::{PreparedOffice, Root};

    const TILE: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 32, 0, 0, 0, 16, 8,
        2, 0, 0, 0, 248, 98, 234, 14, 0, 0, 0, 39, 73, 68, 65, 84, 120, 156, 99, 228, 106, 187,
        205, 64, 75, 192, 68, 83, 211, 25, 70, 45, 32, 2, 140, 198, 1, 65, 48, 26, 68, 4, 193, 104,
        16, 17, 4, 67, 63, 136, 0, 252, 145, 1, 139, 186, 169, 213, 130, 0, 0, 0, 0, 73, 69, 78,
        68, 174, 66, 96, 130,
    ];

    #[test]
    fn opens_and_clears_a_saved_worksheet_background() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_PRINT_CONTENT_CAPTURE").map(PathBuf::from);
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Worksheet background.xlsx");
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 1, 1, CellValue::Text("Worksheet backdrop"))?;
        book.set_worksheet_background(0, Some(TILE.to_vec()))?;
        std::fs::write(&path, book.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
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
            .open_window(size(px(1040.), px(680.)), |w, cx| {
                let workbook = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(workbook.clone());
                cx.new(|cx| Root::new(workbook, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let draw = |app: &mut HeadlessAppContext| {
            app.run_until_parked();
            app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
        };
        draw(&mut app)?;
        let mut test = TestAppContext::single();
        test.app = app.app.clone();
        let mut visual = VisualTestContext::from_window(window, &test);
        assert!(visual.debug_bounds("sheet-background-image").is_some());
        if let Some(output) = output {
            std::fs::create_dir_all(&output)?;
            app.capture_screenshot(window)?
                .save(output.join("worksheet-background.png"))?;
        }
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.clear_sheet_background(w, cx))
        })?;
        draw(&mut app)?;
        assert!(visual.debug_bounds("sheet-background-image").is_none());
        app.update(|cx| {
            let view = editor.read(cx);
            let book = view.workbook_session().unwrap();
            assert_eq!(
                book.cell(0, 1, 1).unwrap().value.unwrap().text,
                "Worksheet backdrop"
            );
        });
        Ok(())
    }
}
