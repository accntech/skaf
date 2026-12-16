use super::*;
use baya_pdf_engine::ComponentTarget;

#[derive(Default)]
pub(super) struct Selection {
    key: Option<InventoryKey>,
    items: Vec<(ComponentTarget, Rect)>,
    pending: Vec<([f64; 2], bool)>,
}

impl Editor {
    pub(crate) fn component_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let at = self.position(ev.position).map(f64::from);
        let shift = ev.modifiers.shift;
        if self.tool != Tool::Components {
            if !shift
                || ev.modifiers.alt
                || !(matches!(self.tool, Tool::Select | Tool::EditImage) || self.text_drag_mode())
            {
                return false;
            }
            if self.component_transform_handle(at) {
                return false;
            }
            if self.markup.draft_changed(cx)
                || self.content.loading
                || self
                    .content
                    .draft
                    .as_ref()
                    .is_some_and(|draft| match draft {
                        Draft::Text(text) => text.index.is_none() || text.changed(cx),
                        Draft::Image(image) => {
                            matches!(image.source, ImageSource::New { .. })
                                || self.draft_edit(cx).is_some()
                        }
                    })
            {
                self.warn_draft(cx);
                return true;
            }
            let seed = self.single_component();
            self.content.clear();
            self.dispatch(Command::Mode(Tool::Components), w, cx);
            if self.tool != Tool::Components {
                return true;
            }
            self.content.components.key = self.inventory_key();
            self.content.components.items.extend(seed);
        }
        w.prevent_default();
        w.focus(&self.focus, cx);
        let key = self.inventory_key();
        if self.content.components.key != key {
            self.content.components = Selection {
                key,
                ..Default::default()
            };
        }
        self.content.components.pending.push((at, shift));
        self.prepare_content_targets(cx);
        self.finish_component_clicks();
        cx.notify();
        true
    }

    fn component_transform_handle(&self, at: [f64; 2]) -> bool {
        if self.tool == Tool::Select {
            return self.annotation_component_grip(at);
        }
        let scale = f64::from(self.scale.max(0.1));
        match self.content.draft.as_ref() {
            Some(Draft::Image(image)) => image.rect.is_some_and(|rect| {
                corners(rect)
                    .iter()
                    .any(|p| (at[0] - p[0]).hypot(at[1] - p[1]) < 9. / scale)
            }),
            Some(Draft::Text(text)) => self
                .doc()
                .and_then(|d| d.info.pages.get(self.page()))
                .is_some_and(|page| {
                    text.area
                        .pick(at, 1. / scale, [page.width.into(), page.height.into()])
                        .is_some()
                }),
            None => false,
        }
    }

    fn single_component(&self) -> Option<(ComponentTarget, Rect)> {
        match self.content.draft.as_ref() {
            Some(Draft::Text(text)) => {
                Some((ComponentTarget::Text(text.index?), text.area.bounds()))
            }
            Some(Draft::Image(image)) => {
                let ImageSource::Existing {
                    index,
                    vector,
                    original,
                } = image.source
                else {
                    return None;
                };
                Some((picture_target(index, vector), original))
            }
            None if self.tool == Tool::Select => {
                let doc = self.doc()?;
                let page = self.page();
                let index = self.markup.selected_component(Some(doc), page)?;
                let info = doc.info.pages.get(page)?;
                let annotation = doc
                    .info
                    .annotations
                    .iter()
                    .find(|a| a.page == page && a.index == index)?;
                let bounds = user_to_view(
                    info,
                    annotation.shown(annotation.rect.map(f64::from), info.rotation),
                );
                doc.annotation_deletable(page, index)
                    .then_some((ComponentTarget::Annotation(index), bounds))
            }
            None => None,
        }
    }

    fn component_at(&self, at: [f64; 2]) -> Option<(ComponentTarget, Rect)> {
        let doc = self.doc()?;
        let page = self.page();
        if let Some((index, bounds, locked)) = self.annotation_component_at(at) {
            return (!locked && doc.annotation_deletable(page, index))
                .then_some((ComponentTarget::Annotation(index), bounds));
        }
        if !doc.allows_modification() {
            return None;
        }
        let info = doc.info.pages.get(page)?;
        let text = self
            .text_at(at, info)
            .map(|(index, block)| (ContentTarget::Text(index), user_to_view(info, block.rect)));
        let picture = self.picture_at(at, info).map(|(index, bounds, vector)| {
            let target = if vector {
                ContentTarget::Vector(index)
            } else {
                ContentTarget::Image(index)
            };
            (target, bounds)
        });
        let (target, bounds) = text.into_iter().chain(picture).min_by(|a, b| {
            let area = |rect| dimensions(rect).into_iter().product::<f64>();
            area(a.1).total_cmp(&area(b.1))
        })?;
        if doc.content_locked(page, target) {
            return None;
        }
        let target = match target {
            ContentTarget::Text(index) => ComponentTarget::Text(index),
            ContentTarget::Image(index) => ComponentTarget::Image(index),
            ContentTarget::Vector(index) => ComponentTarget::Vector(index),
        };
        Some((target, bounds))
    }

    pub(super) fn finish_component_clicks(&mut self) {
        if self.tool != Tool::Components
            || self.content.components.key != self.inventory_key()
            || self.inventory().is_none()
        {
            return;
        }
        for (at, shift) in std::mem::take(&mut self.content.components.pending) {
            let hit = self.component_at(at);
            let items = &mut self.content.components.items;
            if !shift {
                items.clear();
            }
            if let Some(item) = hit {
                if let Some(index) = items.iter().position(|(target, _)| *target == item.0) {
                    items.remove(index);
                } else {
                    items.push(item);
                }
            }
        }
    }

    fn component_items(&self) -> &[(ComponentTarget, Rect)] {
        if self.tool == Tool::Components && self.content.components.key == self.inventory_key() {
            &self.content.components.items
        } else {
            &[]
        }
    }

    pub(super) fn component_overlays(&self) -> Vec<AnyElement> {
        self.component_items()
            .iter()
            .map(|&(_, bounds)| {
                frame(bounds, self.scale)
                    .border_1()
                    .border_color(rgb(0x116cca))
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn component_panel(&self, cx: &Context<Self>) -> Div {
        let count = self.component_items().len();
        let message = if count == 0 {
            "Click a component. Shift-click to add or remove items.".to_owned()
        } else {
            format!("{count} selected. Press Delete to remove the selection.")
        };
        ui::inspector::panel()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.colors().muted)
                    .child(message),
            )
            .when(self.inventory().is_none(), |p| {
                p.child(
                    div()
                        .text_size(px(12.))
                        .child("Finding selectable components…"),
                )
            })
            .child(
                ui::labeled(
                    "exit-component-selection",
                    "mouse-pointer-2",
                    "Back to Select",
                    Command::Mode(Tool::Select),
                    cx,
                )
                .outline(),
            )
    }

    pub(crate) fn clear_component_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if self.component_items().is_empty() && self.content.components.pending.is_empty() {
            return false;
        }
        self.content.components = Selection::default();
        cx.notify();
        true
    }

    pub(crate) fn delete_component_selection(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool == Tool::Components
            && self.content.components.key == self.inventory_key()
            && !self.content.components.pending.is_empty()
        {
            self.message("Finding selectable components…", cx);
            return true;
        }
        let targets: Vec<_> = self
            .component_items()
            .iter()
            .map(|&(target, _)| target)
            .collect();
        if targets.is_empty() {
            return false;
        }
        let edit = Edit::DeleteComponents {
            page: self.page(),
            targets,
        };
        if let Err(error) = self.apply_canvas_deletion(edit, "Selection deleted", cx) {
            self.error(error, w, cx);
        }
        true
    }
}

fn picture_target(index: usize, vector: bool) -> ComponentTarget {
    if vector {
        ComponentTarget::Vector(index)
    } else {
        ComponentTarget::Image(index)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Edit, Editor, Preferences, Root};
    use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use baya_pdf_engine::{AddedText, Shape};
    use std::sync::Arc;

    #[gpui::test]
    fn shift_click_deletes_mixed_components_with_one_undo(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let blank = e.session.create_blank(500., 580., 1).unwrap();
                let id = e.session.open_new("Components.pdf", blank).unwrap();
                e.switch(Some(id), cx);
                for (contents, rect) in [
                    ("Selected", [60., 410., 230., 495.]),
                    ("Neighbor", [290., 405., 400., 480.]),
                ] {
                    e.annotate(Shape::Rectangle { rect }, contents.into(), None, cx)
                        .unwrap();
                }
                let mut png = std::io::Cursor::new(Vec::new());
                image::RgbImage::new(40, 30)
                    .write_to(&mut png, image::ImageFormat::Png)
                    .unwrap();
                e.edit(
                    Edit::AddImage {
                        page: 0,
                        rect: Some([60., 260., 150., 330.]),
                        name: "Image.png".into(),
                        bytes: Arc::new(png.into_inner()),
                    },
                    cx,
                )
                .unwrap();
                e.edit(
                    Edit::AddText {
                        page: 0,
                        text: AddedText {
                            rect: [70., 150., 200., 185.],
                            text: "Selected text".into(),
                            size: 20.,
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
            })
        });
        let pos = |view: &mut VisualTestContext, x, y| {
            view.run_until_parked();
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                let [x, y] = e.doc().unwrap().info.pages[0].user_to_view_f64(x, y);
                e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
            })
        };
        let hit = pos(&mut view, 60., 450.);
        view.simulate_click(hit, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.markup.selected_component(e.doc(), 0), Some(0));
        });
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let image_at = pos(&mut view, 105., 295.);
        view.simulate_click(image_at, shift);
        let text_at = view.update(|_, cx| {
            let e = editor.read(cx);
            let rect = e.doc().unwrap().text_blocks(0)[0].rect;
            [(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5]
        });
        let hit = pos(&mut view, text_at[0], text_at[1]);
        view.simulate_click(hit, shift);
        let image_at = pos(&mut view, 105., 295.);
        view.simulate_click(image_at, shift);
        view.update(|_, cx| assert_eq!(editor.read(cx).component_items().len(), 2));
        view.simulate_click(image_at, shift);
        let undo_depth = view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.component_items().len(), 3);
            e.doc().unwrap().undo_depth()
        });

        view.simulate_keystrokes("delete");
        view.update(|_, cx| {
            let e = editor.read(cx);
            let doc = e.doc().unwrap();
            assert_eq!(doc.undo_depth(), undo_depth + 1);
            assert_eq!(doc.info.annotations.len(), 1);
            assert_eq!(
                doc.info.annotations[0].contents.as_deref(),
                Some("Neighbor")
            );
            assert!(doc.text_blocks(0).is_empty() && doc.page_images(0).is_empty());
            assert!(e.component_items().is_empty() && e.dialog.is_none());
        });
        view.dispatch_action(gpui_component::input::Undo);
        view.update(|_, cx| {
            let doc = editor.read(cx).doc().unwrap();
            assert_eq!(doc.undo_depth(), undo_depth);
            assert_eq!(doc.info.annotations.len(), 2);
            assert_eq!(doc.text_blocks(0).len(), 1);
            assert_eq!(doc.page_images(0).len(), 1);
        });
    }
}
