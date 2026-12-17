use super::*;
use baya_pdf_engine::ComponentTarget;

const HANDLE_SIZE: f32 = 20.;

#[derive(Default)]
pub(super) struct Selection {
    key: Option<InventoryKey>,
    items: Vec<(ComponentTarget, Rect)>,
    pending: Vec<([f64; 2], bool)>,
    pressed: Option<Point<Pixels>>,
    drag: Option<ComponentDrag>,
    reselect: Vec<MovedComponent>,
}

struct ComponentDrag {
    start: Point<Pixels>,
    bounds: Rect,
    collapse_to: Option<ComponentTarget>,
    started: bool,
    offset: [f64; 2],
}

struct MovedComponent {
    target: ComponentTarget,
    bounds: Rect,
    text: Option<String>,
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
        if self.tool != Tool::Move {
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
            self.dispatch(Command::Mode(Tool::Move), w, cx);
            if self.tool != Tool::Move {
                return true;
            }
            self.content.components.key = self.inventory_key();
            self.content.components.items.extend(seed);
        }
        w.prevent_default();
        w.focus(&self.focus, cx);
        self.gesture = None;
        let key = self.inventory_key();
        if self.content.components.key != key {
            self.content.components = Selection {
                key,
                ..Default::default()
            };
        }
        self.content.components.drag = None;
        self.content.components.pressed = (!shift).then_some(ev.position);
        self.content.components.pending.push((at, shift));
        self.prepare_content_targets(cx);
        self.finish_component_clicks(cx);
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
                let index = text.index?;
                let info = self.doc()?.info.pages.get(self.page())?;
                let block = self.inventory()?.blocks.get(index)?;
                Some((ComponentTarget::Text(index), user_to_view(info, block.rect)))
            }
            Some(Draft::Image(image)) => {
                let original = image.committed()?;
                let target = match original.target {
                    PictureTarget::Image(index) => ComponentTarget::Image(index),
                    PictureTarget::Vector(index) => ComponentTarget::Vector(index),
                    PictureTarget::Added(_) => return None,
                };
                Some((target, original.rect))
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
        let inventory = self.inventory()?;
        let user = info.view_to_user_f64(at[0], at[1]);
        // The image and path inventories are in paint order. Compare their foremost
        // hits with the text hit using operator positions shared across all three.
        let image = inventory
            .images_at(user)
            .find(|(_, image)| doc.image_shows_at(image, user))
            .map(|(index, image)| (ContentTarget::Image(index), image.rect, image.paint_order()));
        let vector = inventory.vectors_at(user, self.scale).next().map(|path| {
            (
                ContentTarget::Vector(path.index),
                path.rect,
                path.paint_order,
            )
        });
        let text = self
            .text_at(at, info)
            .map(|(index, block)| (ContentTarget::Text(index), block.rect, block.paint_order));
        let (target, rect, _) = [image, vector, text]
            .into_iter()
            .flatten()
            .max_by_key(|hit| hit.2)?;
        let bounds = user_to_view(info, rect);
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

    pub(super) fn finish_component_clicks(&mut self, cx: &mut Context<Self>) {
        if self.tool != Tool::Move
            || self.content.components.key != self.inventory_key()
            || self.inventory().is_none()
        {
            return;
        }
        for item in std::mem::take(&mut self.content.components.reselect) {
            if let Some(item) = self.find_moved_component(item) {
                let items = &mut self.content.components.items;
                if !items.iter().any(|(target, _)| *target == item.0) {
                    items.push(item);
                }
            }
        }
        if self.content.components.pending.is_empty() {
            return;
        }
        let mut clicks = std::mem::take(&mut self.content.components.pending)
            .into_iter()
            .peekable();
        while let Some((at, shift)) = clicks.next() {
            let start = (clicks.peek().is_none() && !shift)
                .then(|| self.content.components.pressed.take())
                .flatten();
            let grip = !shift
                && self
                    .component_handle()
                    .is_some_and(|handle| contains(handle, at, 0.));
            let hit = (!grip).then(|| self.component_at(at)).flatten();
            let items = &mut self.content.components.items;
            let selected =
                hit.and_then(|(hit, _)| items.iter().position(|(target, _)| *target == hit));
            if shift {
                if let Some(index) = selected {
                    items.remove(index);
                } else if let Some(item) = hit {
                    items.push(item);
                }
                continue;
            }
            if !grip && (selected.is_none() || start.is_none()) {
                items.clear();
                items.extend(hit);
            }
            if let Some(start) = start
                && let Some(bounds) = self.component_bounds()
            {
                self.content.components.drag = Some(ComponentDrag {
                    start,
                    bounds,
                    collapse_to: hit.map(|(target, _)| target),
                    started: false,
                    offset: [0.; 2],
                });
            }
        }
        self.prepare_component_pictures(cx);
    }

    fn prepare_component_pictures(&mut self, cx: &mut Context<Self>) {
        let pictures = self
            .component_items()
            .iter()
            .map(|(target, _)| match target {
                ComponentTarget::Image(i) => Some(PictureTarget::Image(*i)),
                _ => None,
            })
            .collect::<Option<Vec<_>>>();
        if let (Some(targets), Some(bounds)) = (pictures, self.component_bounds()) {
            self.prepare_picture_drag(targets, bounds, cx);
        } else {
            self.discard_picture_drag(cx);
        }
    }

    fn component_items(&self) -> &[(ComponentTarget, Rect)] {
        if self.tool == Tool::Move && self.content.components.key == self.inventory_key() {
            &self.content.components.items
        } else {
            &[]
        }
    }

    fn component_bounds(&self) -> Option<Rect> {
        self.component_items()
            .iter()
            .map(|&(_, bounds)| bounds)
            .reduce(enclosing_rect)
    }

    fn component_page_size(&self) -> Option<[f64; 2]> {
        let page = self.doc()?.info.pages.get(self.page())?;
        Some([page.width.into(), page.height.into()])
    }

    fn component_handle(&self) -> Option<Rect> {
        let [l, t, r, _] = self.component_bounds()?;
        let [w, h] = self.component_page_size()?;
        let half = f64::from(HANDLE_SIZE / (2. * self.scale));
        if w < 2. * half || h < 2. * half {
            return None;
        }
        let x = ((l + r) * 0.5).clamp(half, w - half);
        let y = (t - half).clamp(half, h - half);
        Some([x - half, y - half, x + half, y + half])
    }

    fn update_component_drag(&mut self, position: Point<Pixels>, shift: bool) -> Option<[f64; 2]> {
        let size = self.component_page_size()?;
        let selection = &mut self.content.components;
        let drag = selection.drag.as_mut()?;
        let travel = position - drag.start;
        let [x, y] = [f64::from(travel.x), f64::from(travel.y)];
        drag.started |= x.hypot(y) >= 3.;
        if drag.started {
            let scale = f64::from(self.scale);
            let snap = self.prefs.alignment.snap(size, self.scale);
            let delta = snap.movement(drag.bounds, [x / scale, y / scale], shift && snap.enabled());
            drag.offset = bounded_offset(drag.bounds, delta, size);
        }
        Some(drag.offset)
    }

    pub(crate) fn component_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool != Tool::Move || self.content.components.key != self.inventory_key() {
            return false;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.cancel_component_drag(cx);
            return true;
        }
        if self
            .update_component_drag(ev.position, ev.modifiers.shift)
            .is_some()
        {
            cx.notify();
        }
        true
    }

    pub(crate) fn component_mouse_up(
        &mut self,
        ev: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool != Tool::Move || self.content.components.key != self.inventory_key() {
            return false;
        }
        self.content.components.pressed = None;
        self.update_component_drag(ev.position, ev.modifiers.shift);
        if let Some(drag) = self.content.components.drag.take() {
            if drag.started {
                self.move_component_selection(drag.offset, w, cx);
            } else if let Some(target) = drag.collapse_to {
                self.content
                    .components
                    .items
                    .retain(|(current, _)| *current == target);
                self.prepare_component_pictures(cx);
            }
            cx.notify();
        }
        true
    }

    pub(crate) fn cancel_component_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let selection = &mut self.content.components;
        let pressed = selection.pressed.take().is_some();
        if pressed {
            selection.pending.pop();
        }
        let dragging = selection.drag.take().is_some();
        if dragging || pressed {
            cx.notify();
        }
        dragging || pressed
    }

    pub(crate) fn component_cursor(&self) -> CursorStyle {
        if self.component_dragging() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::Arrow
        }
    }

    pub(crate) fn component_dragging(&self) -> bool {
        let selection = &self.content.components;
        selection.key == self.inventory_key()
            && (selection.drag.is_some() || selection.pressed.is_some())
    }

    pub(crate) fn moving_component_bounds(&self) -> Option<Rect> {
        let drag = self.content.components.drag.as_ref()?;
        (drag.started && self.content.components.key == self.inventory_key())
            .then(|| translated(drag.bounds, drag.offset))
    }

    pub(crate) fn nudge_component_selection(
        &mut self,
        direction: [f64; 2],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool != Tool::Move {
            return false;
        }
        if self.content.components.drag.is_some()
            || !self.content.components.pending.is_empty()
            || !self.content.components.reselect.is_empty()
        {
            return true;
        }
        let Some(bounds) = self.component_bounds() else {
            return false;
        };
        let Some(size) = self.component_page_size() else {
            return false;
        };
        self.move_component_selection(bounded_offset(bounds, direction, size), w, cx);
        true
    }

    fn move_component_selection(
        &mut self,
        delta: [f64; 2],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if delta == [0.; 2] {
            return;
        }
        let Some(doc) = self.doc() else { return };
        let page = self.page();
        let id = doc.id;
        let drop_preview = self.inventory_key().zip(
            self.component_bounds()
                .map(|bounds| translated(bounds, delta)),
        );
        let moved: Vec<_> = self
            .component_items()
            .iter()
            .map(|&(target, bounds)| {
                let text = match target {
                    ComponentTarget::Text(index) => self
                        .inventory()
                        .and_then(|inventory| inventory.blocks.get(index))
                        .map(|block| block.text.clone()),
                    _ => None,
                };
                MovedComponent {
                    target,
                    bounds: translated(bounds, delta),
                    text,
                }
            })
            .collect();
        let edit = doc
            .object_move_offset(page, delta)
            .map(|offset| Edit::MoveComponents {
                page,
                targets: moved.iter().map(|item| item.target).collect(),
                offset,
            });
        match edit.and_then(|edit| {
            self.session
                .apply(id, edit)
                .map_err(|error| error.to_string())
        }) {
            Ok(()) => {
                if let Some((key, to)) = drop_preview {
                    self.hold_picture_drop(key, to);
                }
                self.preview.invalidate();
                self.refresh_after_change(cx);
                self.content.components = Selection {
                    key: self.inventory_key(),
                    reselect: moved,
                    ..Default::default()
                };
                self.prepare_content_targets(cx);
            }
            Err(error) => self.error(error, w, cx),
        }
        cx.notify();
    }

    fn find_moved_component(&self, item: MovedComponent) -> Option<(ComponentTarget, Rect)> {
        let inventory = self.inventory()?;
        let doc = self.doc()?;
        let page = self.page();
        let info = doc.info.pages.get(page)?;
        let matches = |rect: Rect| {
            rect.iter()
                .zip(item.bounds)
                .all(|(&actual, expected)| (actual - expected).abs() < 0.05)
        };
        let same = |rect| matches(user_to_view(info, rect));
        // Text reading order and clipped artwork can change after translation. Only retain an unambiguous match.
        let target = match item.target {
            ComponentTarget::Annotation(_) => item.target,
            ComponentTarget::Text(_) => {
                ComponentTarget::Text(unique(inventory.blocks.iter().enumerate().filter_map(
                    |(index, block)| {
                        (Some(&block.text) == item.text.as_ref() && same(block.rect))
                            .then_some(index)
                    },
                ))?)
            }
            ComponentTarget::Image(_) => ComponentTarget::Image(unique(
                inventory
                    .images
                    .iter()
                    .enumerate()
                    .filter_map(|(index, image)| same(image.rect).then_some(index)),
            )?),
            ComponentTarget::Vector(_) => ComponentTarget::Vector(unique(
                inventory
                    .vectors
                    .iter()
                    .filter_map(|vector| same(vector.rect).then_some(vector.index)),
            )?),
        };
        Some((target, item.bounds))
    }

    pub(super) fn component_overlays(&self) -> Vec<AnyElement> {
        let drag = self.content.components.drag.as_ref();
        let offset = drag.map_or([0.; 2], |drag| drag.offset);
        let blue = rgb(0x116cca);
        let cursor = if drag.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };
        let mut overlays: Vec<_> = self
            .component_bounds()
            .map(|bounds| translated(bounds, offset))
            .or_else(|| {
                let selection = &self.content.components;
                (selection.key == self.inventory_key())
                    .then(|| {
                        selection
                            .reselect
                            .iter()
                            .map(|item| item.bounds)
                            .reduce(enclosing_rect)
                    })
                    .flatten()
            })
            .into_iter()
            .map(|bounds| {
                frame(bounds, self.scale)
                    .border_1()
                    .border_color(blue)
                    .when(self.component_items().len() == 1, |frame| {
                        frame.cursor(cursor)
                    })
                    .into_any_element()
            })
            .collect();
        if let Some(handle) = self.component_handle() {
            overlays.push(
                frame(translated(handle, offset), self.scale)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(blue)
                    .text_color(white())
                    .cursor(cursor)
                    .child(icon("move", 14.))
                    .into_any_element(),
            );
        }
        overlays
    }

    pub(super) fn component_panel(&self, cx: &Context<Self>) -> Div {
        let count = self.component_items().len();
        let message = if count == 0 {
            "Click or drag a component. Shift-click to add or remove items.".to_owned()
        } else {
            format!("{count} selected. Drag the handle or use the arrow keys to move.")
        };
        ui::inspector::panel()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(self.colors().muted)
                    .child(message),
            )
            .when(!self.continuous() && self.inventory().is_none(), |p| {
                p.child(
                    div()
                        .text_size(px(12.))
                        .child("Finding selectable components…"),
                )
            })
            .when(count > 0, |p| {
                p.child(
                    ui::labeled(
                        "delete-selected-components",
                        "trash",
                        "Delete selected",
                        Command::DeleteSelectedComponents,
                        cx,
                    )
                    .danger()
                    .tip("Delete selected components · Delete or Backspace"),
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
        if self.component_items().is_empty()
            && self.content.components.pending.is_empty()
            && self.content.components.reselect.is_empty()
        {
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
        if self.tool == Tool::Move
            && self.content.components.key == self.inventory_key()
            && (!self.content.components.pending.is_empty()
                || !self.content.components.reselect.is_empty())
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

fn unique(mut matches: impl Iterator<Item = usize>) -> Option<usize> {
    let index = matches.next()?;
    matches.next().is_none().then_some(index)
}

fn translated([l, t, r, b]: Rect, [x, y]: [f64; 2]) -> Rect {
    [l + x, t + y, r + x, b + y]
}

fn enclosing_rect(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn bounded_offset(bounds: Rect, delta: [f64; 2], size: [f64; 2]) -> [f64; 2] {
    std::array::from_fn(|axis| {
        delta[axis].clamp(
            (-bounds[axis]).min(0.),
            (size[axis] - bounds[axis + 2]).max(0.),
        )
    })
}

#[cfg(test)]
mod tests {
    use crate::{Edit, Editor, Preferences, Root, Tool};
    use baya_pdf_engine::{AddedText, Shape};
    use gpui::{
        AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size,
    };
    use std::sync::Arc;

    #[gpui::test]
    fn move_tool_drags_and_deletes_a_mixed_selection(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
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
            assert_eq!(e.component_overlays().len(), 2);
            e.doc().unwrap().undo_depth()
        });

        let handle = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let [l, t, r, b] = e.component_handle().unwrap();
            e.page_bounds.get().origin
                + point(
                    px((l + r) as f32 * e.scale / 2.),
                    px((t + b) as f32 * e.scale / 2.),
                )
        });
        let offset = view.update(|_, cx| {
            let z = editor.read(cx).scale;
            point(px(24. * z), px(18. * z))
        });
        let target = handle + offset;
        let bounds = |view: &mut VisualTestContext| {
            view.update(|_, cx| {
                let doc = editor.read(cx).doc().unwrap();
                let annotation = doc
                    .info
                    .annotations
                    .iter()
                    .find(|a| a.contents.as_deref() == Some("Selected"))
                    .unwrap();
                [
                    annotation.rect.map(f64::from),
                    doc.page_images(0)[0].rect,
                    doc.text_blocks(0)[0].rect,
                ]
            })
        };
        let original = bounds(&mut view);
        view.simulate_mouse_down(handle, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
        view.simulate_keystrokes("escape");
        view.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        assert_eq!(bounds(&mut view), original);

        view.simulate_mouse_down(handle, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
        assert_eq!(bounds(&mut view), original);
        view.update(|_, cx| assert_eq!(editor.read(cx).component_overlays().len(), 2));
        view.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        view.run_until_parked();
        for (before, after) in original.into_iter().zip(bounds(&mut view)) {
            for ((before, after), expected) in
                before.into_iter().zip(after).zip([24., -18., 24., -18.])
            {
                assert!(
                    (after - before - expected).abs() < 0.01,
                    "expected {expected}, got {}",
                    after - before
                );
            }
        }
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.component_items().len(), 3);
            assert_eq!(e.component_overlays().len(), 2);
            assert_eq!(e.doc().unwrap().undo_depth(), undo_depth + 1);
        });

        let moved = bounds(&mut view);
        view.simulate_keystrokes("shift-right");
        view.run_until_parked();
        for (before, after) in moved.into_iter().zip(bounds(&mut view)) {
            for ((before, after), expected) in before.into_iter().zip(after).zip([10., 0., 10., 0.])
            {
                assert!((after - before - expected).abs() < 0.01);
            }
        }
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("delete-selected-components").is_some());
        view.simulate_keystrokes("delete");
        view.update(|_, cx| {
            let e = editor.read(cx);
            let doc = e.doc().unwrap();
            assert_eq!(doc.undo_depth(), undo_depth + 3);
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
            assert_eq!(doc.undo_depth(), undo_depth + 2);
            assert_eq!(doc.info.annotations.len(), 2);
            assert_eq!(doc.text_blocks(0).len(), 1);
            assert_eq!(doc.page_images(0).len(), 1);
        });
        view.dispatch_action(gpui_component::input::Undo);
        assert_eq!(bounds(&mut view), moved);
        view.dispatch_action(gpui_component::input::Undo);
        assert_eq!(bounds(&mut view), original);

        view.simulate_keystrokes("v");
        view.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Select));
        view.simulate_keystrokes("g");
        view.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Move));
    }
}
