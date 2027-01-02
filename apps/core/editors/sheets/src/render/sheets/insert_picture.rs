//! Insert pictures from a file, the clipboard, or copied worksheet cells.
use std::path::PathBuf;

use gpui::{ClipboardEntry, ClipboardItem, Context, ImageFormat, PathPromptOptions, Window};
use skaf_sheets_engine::{MAX_WORKSHEET_PICTURE_BYTES, PictureLink};

use super::OfficeView;
use crate::document::{Edits, Target, read_local};
use crate::render::workbooks::ClipboardOrigin;

mod range_snapshot;
pub(in crate::render) use range_snapshot::render_sheet_range_png;

impl OfficeView {
    pub(super) fn choose_sheet_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        let revision = self.history.revision();
        let sheet = self.index;
        let paths = desktop_shell::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Insert Picture".into()),
            },
            Some(("Pictures", vec!["png", "jpg", "jpeg"])),
        );
        cx.spawn_in(w, async move |editor, cx| {
            let paths = paths.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |view, cx| {
                    let path = match paths {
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
                    if view.index != sheet || view.history.revision() != revision || view.busy() {
                        return;
                    }
                    view.insert_sheet_picture_from_path(path, sheet, range.first, w, cx);
                })
            });
        })
        .detach();
    }

    fn insert_sheet_picture_from_path(
        &mut self,
        path: PathBuf,
        sheet: usize,
        anchor: (u32, u32),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert_sheet_raster(sheet, anchor, None, w, cx, move || {
            let name = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("Picture")
                .to_owned();
            Ok((name, read_local(&path, MAX_WORKSHEET_PICTURE_BYTES as u64)?))
        });
    }

    pub(super) fn paste_sheet_screenshot(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.paste_sheet_clipboard_picture("Screenshot", w, cx);
    }

    pub(in crate::render) fn paste_sheet_picture(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paste_sheet_range_picture(false, w, cx);
    }

    pub(in crate::render) fn paste_sheet_picture_link(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paste_sheet_range_picture(true, w, cx);
    }

    pub(in crate::render) fn copied_picture_source(
        &self,
        item: &ClipboardItem,
        linked: bool,
        cx: &Context<Self>,
    ) -> Option<ClipboardOrigin> {
        let origin = self.clipboard_origin(item, cx)?;
        if origin.cut
            || origin.copy_snapshot.is_none()
            || (linked
                && (origin.editor.entity_id() != cx.entity_id()
                    || origin.revision != self.history.revision()))
        {
            return None;
        }
        Some(origin)
    }

    fn paste_sheet_range_picture(&mut self, linked: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Target::Cell(sheet, row, column)) = self.selection else {
            return;
        };
        let source = cx
            .read_from_clipboard()
            .and_then(|item| self.copied_picture_source(&item, linked, cx));
        let Some(origin) = source else {
            if linked {
                self.set_sheet_error(
                    anyhow::anyhow!(
                        "Copy the source cells in this workbook again to create a linked picture."
                    ),
                    cx,
                );
            } else {
                self.paste_sheet_clipboard_picture("Picture", w, cx);
            }
            return;
        };
        let source = if linked {
            self.workbook_session().cloned()
        } else {
            origin.copy_snapshot
        };
        let Some(source) = source else { return };
        let Some(source_sheet) = source
            .sheet_names()
            .iter()
            .position(|name| *name == origin.sheet)
        else {
            return;
        };
        let range = origin.range.merge();
        let link = linked.then_some(PictureLink {
            sheet: origin.sheet,
            range,
        });
        self.insert_sheet_raster(sheet, (row, column), link, w, cx, move || {
            Ok((
                "Picture".into(),
                render_sheet_range_png(source, source_sheet, range)?,
            ))
        });
    }

    pub(in crate::render) fn is_sheet_clipboard_picture(entry: &ClipboardEntry) -> bool {
        matches!(
            entry,
            ClipboardEntry::Image(image)
                if matches!(image.format, ImageFormat::Png | ImageFormat::Jpeg)
                    && (1..=MAX_WORKSHEET_PICTURE_BYTES).contains(&image.bytes.len())
        )
    }

    fn paste_sheet_clipboard_picture(
        &mut self,
        name: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Target::Cell(sheet, row, col)) = self.selection else {
            return;
        };
        let picture = cx
            .read_from_clipboard()
            .and_then(|data| data.into_entries().find(Self::is_sheet_clipboard_picture));
        let Some(ClipboardEntry::Image(image)) = picture else {
            self.set_sheet_error(
                anyhow::anyhow!("Copy a PNG or JPEG up to 16 MB to the clipboard first."),
                cx,
            );
            return;
        };
        self.insert_sheet_raster(sheet, (row, col), None, w, cx, move || {
            Ok((name.into(), image.bytes))
        });
    }

    fn insert_sheet_raster(
        &mut self,
        sheet: usize,
        (row, column): (u32, u32),
        link: Option<PictureLink>,
        w: &mut Window,
        cx: &mut Context<Self>,
        load: impl FnOnce() -> anyhow::Result<(String, Vec<u8>)> + Send + 'static,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let (name, bytes) = load()?;
                if let Some(link) = link {
                    book.insert_linked_picture(sheet, row, column, &name, bytes, link)?;
                } else {
                    book.insert_picture(sheet, row, column, &name, bytes)?;
                }
                Ok(book)
            },
            |view, book, w, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.status = Some((false, "Picture inserted.".into()));
                    view.refresh_sheet_results(w, cx);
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

    use super::*;
    use crate::Root;

    const PICTURE: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 128, 0, 0, 0, 64, 8,
        2, 0, 0, 0, 93, 180, 232, 40, 0, 0, 0, 232, 73, 68, 65, 84, 120, 218, 237, 220, 209, 9,
        194, 80, 12, 64, 81, 27, 186, 135, 56, 134, 75, 56, 129, 91, 8, 130, 184, 129, 224, 22, 78,
        224, 18, 142, 225, 42, 174, 32, 138, 38, 175, 57, 247, 187, 95, 57, 47, 15, 177, 208, 105,
        125, 62, 173, 148, 87, 24, 1, 0, 0, 2, 0, 64, 0, 0, 8, 0, 0, 1, 0, 160, 255, 53, 191, 243,
        208, 253, 120, 48, 169, 15, 218, 93, 174, 54, 192, 21, 36, 0, 0, 4, 0, 128, 0, 0, 80, 19,
        128, 205, 99, 15, 32, 121, 250, 163, 24, 184, 130, 0, 252, 236, 242, 25, 98, 9, 22, 190, 1,
        245, 13, 98, 241, 227, 46, 110, 16, 14, 59, 128, 214, 54, 209, 100, 196, 101, 13, 26, 253,
        12, 173, 105, 16, 38, 11, 160, 53, 85, 116, 155, 105, 53, 131, 112, 162, 1, 180, 102, 139,
        158, 115, 172, 99, 208, 247, 223, 208, 34, 6, 97, 124, 0, 210, 166, 95, 65, 177, 251, 11,
        153, 116, 131, 48, 178, 92, 3, 175, 36, 93, 65, 5, 78, 107, 226, 18, 204, 99, 1, 60, 183,
        55, 27, 32, 0, 0, 4, 0, 128, 0, 0, 208, 183, 77, 190, 25, 103, 3, 0, 8, 0, 0, 1, 0, 32, 0,
        0, 4, 0, 128, 0, 180, 233, 5, 248, 211, 45, 93, 45, 12, 225, 38, 0, 0, 0, 0, 73, 69, 78,
        68, 174, 66, 96, 130,
    ];

    #[test]
    fn inserting_a_local_picture_displays_on_the_sheet_and_can_be_undone() -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_PRINT_CONTENT_CAPTURE").map(PathBuf::from);
        let directory = tempfile::tempdir()?;
        let image = directory.path().join("Logo.png");
        std::fs::write(&image, PICTURE)?;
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
            .open_window(size(px(1040.), px(650.)), |w, cx| {
                ui::theme::set_theme(
                    ui::Colors::new(true),
                    ui::theme::DEFAULT_FONT_FAMILY.into(),
                    w,
                    cx,
                );
                let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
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
                view.go_to_range((0, 2, 1), (0, 2, 1), w, cx);
                view.insert_sheet_picture_from_path(image, 0, (2, 1), w, cx);
            });
        })?;
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        draw(&mut cx)?;
        let mut visual = VisualTestContext::from_window(window, &app);
        cx.update(|cx| {
            let pictures = editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .worksheet_pictures(0);
            assert_eq!(pictures.len(), 1);
            assert_eq!(pictures[0].anchor, (2, 1));
            assert_eq!(pictures[0].name, "Logo");
        });
        assert!(visual.debug_bounds("sheet-picture-0").is_some());
        if let Some(output) = output {
            std::fs::create_dir_all(&output)?;
            cx.capture_screenshot(window)?
                .save(output.join("insert-picture.png"))?;
        }
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.step_history(false, w, cx));
        })?;
        draw(&mut cx)?;
        assert!(visual.debug_bounds("sheet-picture-0").is_none());
        Ok(())
    }
}
