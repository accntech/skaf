//! Page content has no annotation flags. Keep locked selections out of the
//! editable draft path, including the text input and image keyboard handlers.
use super::*;
use handles::BoxFrame;

#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub(super) target: ContentTarget,
    pub(super) area: BoxFrame,
}

fn picture(index: usize, vector: bool) -> ContentTarget {
    if vector {
        ContentTarget::Vector(index)
    } else {
        ContentTarget::Image(index)
    }
}

impl Content {
    fn lock_target(&self, cx: &App) -> Option<(Selection, bool)> {
        if let Some(item) = self.locked {
            return Some((item, true));
        }
        match self.draft.as_ref()? {
            Draft::Text(d) => {
                let (index, area) = d.committed_target()?;
                Some((
                    Selection {
                        target: ContentTarget::Text(index),
                        area,
                    },
                    !d.changed(cx) && !d.preview.checking(),
                ))
            }
            Draft::Image(d) => {
                let original = d.committed()?;
                let target = match original.target {
                    PictureTarget::Image(index) => ContentTarget::Image(index),
                    PictureTarget::Vector(index) => ContentTarget::Vector(index),
                    PictureTarget::Added(_) => return None,
                };
                Some((
                    Selection {
                        target,
                        area: original.area,
                    },
                    d.clean(),
                ))
            }
        }
    }
}

impl Editor {
    pub(crate) fn selected_content_lock(&self, cx: &App) -> Option<(Command, bool, bool)> {
        if !self.doc()?.allows_modification() {
            return None;
        }
        let (_, enabled) = self.content.lock_target(cx)?;
        let locked = self.content.locked.is_some();
        Some((Command::SetContentLock(!locked), locked, enabled))
    }

    pub(super) fn select_if_locked(
        &mut self,
        target: ContentTarget,
        area: BoxFrame,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .doc()
            .is_some_and(|doc| doc.content_locked(self.page(), target))
        {
            return false;
        }
        self.content.locked = Some(Selection { target, area });
        w.focus(&self.focus, cx);
        cx.notify();
        true
    }

    pub(super) fn select_picture(
        &mut self,
        index: usize,
        original: Rect,
        vector: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_notice();
        let target = picture(index, vector);
        let area = if !vector
            && let Some(image) = self.inventory().and_then(|i| i.images.get(index))
            && let Some(doc) = self.doc()
        {
            picture::image_frame(image, &doc.info.pages[self.page()], original)
        } else {
            BoxFrame::from_rect(original)
        };
        if !self.select_if_locked(target, area, w, cx) {
            self.content.replace_draft(
                PicturePlacement::from_target(target, area, false).map(PicturePlacement::draft),
            );
        }
    }

    pub(crate) fn set_content_lock(
        &mut self,
        locked: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some((selection, enabled)) = self.content.lock_target(cx) else {
            return Ok(());
        };
        if self.content.locked.is_some() == locked {
            return Ok(());
        }
        if !enabled {
            self.warn_draft(cx);
            return Ok(());
        }
        let id = self.id()?;
        let page = self.page();
        let key = self.inventory_key();
        let target = selection.target;
        self.workspace.primary.session.apply(
            id,
            Edit::LockContent {
                page,
                target,
                locked,
            },
        )?;
        self.content.clear();
        w.focus(&self.focus, cx);
        // Updating a lock never changes content or the order of page objects.
        if let Some(next) = self.inventory_key()
            && let Some(items) = self.content.inventory.cached_mut()
            && Some(items.key) == key
        {
            items.key = next;
        }
        if locked {
            self.content.locked = Some(selection);
        } else {
            match target {
                ContentTarget::Text(index) => {
                    if let Some(block) = self.inventory().and_then(|i| i.blocks.get(index)).cloned()
                        && let Some(info) = self.doc().and_then(|d| d.info.pages.get(page)).cloned()
                    {
                        self.make_draft(Some(index), block, &info, w, cx);
                    }
                }
                ContentTarget::Image(index) | ContentTarget::Vector(index) => {
                    self.select_picture(
                        index,
                        selection.area.bounds(),
                        matches!(target, ContentTarget::Vector(_)),
                        w,
                        cx,
                    );
                }
            }
        }
        cx.notify();
        Ok(())
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{BoxFrame, ContentTarget, user_to_view};
    use crate::{Command, Edit, Editor, Preferences, Root, Tool};
    use gpui::{
        AppContext as _, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, point, px,
        size,
    };
    use std::sync::Arc;

    #[gpui::test]
    fn lock_commands_for_page_content_keep_the_selection_read_only(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(960.), px(720.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e
                    .workspace
                    .primary
                    .session
                    .create_blank(400., 450., 1)
                    .unwrap();
                let id = e
                    .workspace
                    .primary
                    .session
                    .open_new("Objects.pdf", bytes)
                    .unwrap();
                e.switch(Some(id), cx);
                e.edit(
                    Edit::AddText {
                        page: 0,
                        text: skaf_pdf_engine::AddedText {
                            rect: [50., 290., 220., 330.],
                            text: "Schedule".into(),
                            size: 16.,
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
                let mut buffer = std::io::Cursor::new(Vec::new());
                image::RgbImage::new(40, 30)
                    .write_to(&mut buffer, image::ImageFormat::Png)
                    .unwrap();
                e.edit(
                    Edit::AddImage {
                        page: 0,
                        rect: Some([50., 120., 150., 195.]),
                        name: "Picture.png".into(),
                        bytes: Arc::new(buffer.into_inner()),
                    },
                    cx,
                )
                .unwrap();
            })
        });
        let button = |view: &mut VisualTestContext, id| {
            let bounds = view.debug_bounds(id).expect("lock action");
            view.simulate_click(bounds.center(), Modifiers::default());
            view.run_until_parked();
        };
        for (tool, target) in [
            (Tool::EditImage, ContentTarget::Image(0)),
            (Tool::Text, ContentTarget::Text(0)),
        ] {
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    e.dispatch(Command::Mode(tool), w, cx);
                    e.prepare_content_targets(cx);
                })
            });
            view.run_until_parked();
            let point = view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                let items = e.inventory().unwrap();
                let rect = match target {
                    ContentTarget::Image(i) => items.images[i].rect,
                    ContentTarget::Text(i) => items.blocks[i].rect,
                    _ => panic!("Expected image or text content"),
                };
                let page = &e.doc().unwrap().info.pages[0];
                let [x, y] = BoxFrame::from_rect(user_to_view(page, rect)).center;
                e.page_bounds.get().origin + point_px(x, y, e.scale)
            });
            view.simulate_click(point, Modifiers::default());
            view.run_until_parked();
            button(&mut view, "selection-lock");
            view.update(|_, cx| {
                let e = editor.read(cx);
                assert!(e.doc().unwrap().content_locked(0, target));
                assert!(!e.content.is_editing());
                assert_eq!(e.content.locked.unwrap().target, target);
            });
            view.simulate_click(point, Modifiers::default());
            view.run_until_parked();
            view.update(|_, cx| assert!(!editor.read(cx).content.is_editing()));
            button(&mut view, "unlock-content");
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    assert!(!e.doc().unwrap().content_locked(0, target));
                    assert!(e.content.is_editing());
                    e.cancel_draft(w, cx);
                })
            });
        }
    }

    fn point_px(x: f64, y: f64, scale: f32) -> Point<Pixels> {
        point(px(x as f32 * scale), px(y as f32 * scale))
    }
}
