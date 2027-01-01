mod target;
mod view;
use super::*;
use skaf_pdf_engine::ComponentTarget;
use target::{MovedComponent, bounded_offset, enclosing_rect, translated};

const HANDLE_SIZE: f32 = 20.;

#[derive(Default)]
pub(super) struct Selection {
    key: Option<InventoryKey>,
    items: Vec<(ComponentTarget, Rect)>,
    pending: Vec<([f64; 2], bool)>,
    pointer: Pointer,
    reselect: Vec<MovedComponent>,
}

#[derive(Clone, Copy)]
struct ComponentPress {
    start: Point<Pixels>,
    bounds: Rect,
    collapse_to: Option<ComponentTarget>,
}

#[derive(Clone, Copy, Default)]
enum Pointer {
    #[default]
    Idle,
    AwaitingInventory(Point<Pixels>),
    Pressed(ComponentPress),
    Dragging { press: ComponentPress, offset: [f64; 2] },
}

impl Pointer {
    fn press(self) -> Option<ComponentPress> {
        match self {
            Self::Pressed(press) | Self::Dragging { press, .. } => Some(press),
            _ => None,
        }
    }

    fn offset(self) -> Option<[f64; 2]> {
        match self {
            Self::Dragging { offset, .. } => Some(offset),
            _ => None,
        }
    }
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
                || self.content.image_load.active()
                || self
                    .content
                    .draft
                    .as_ref()
                    .is_some_and(|draft| match draft {
                        Draft::Text(text) => text.index.is_none() || text.changed(cx),
                        Draft::Image(image) => {
                            matches!(image.source, ImageSource::New { .. })
                                || self.draft_edit().is_some()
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
        self.content.components.pointer = if shift {
            Pointer::Idle
        } else {
            Pointer::AwaitingInventory(ev.position)
        };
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
            Some(Draft::Image(image)) => self
                .doc()
                .and_then(|d| d.info.pages.get(self.page()))
                .and_then(|page| {
                    image.pick(at, self.scale, [page.width.into(), page.height.into()])
                })
                .is_some_and(|drag| !drag.moving()),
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
                Some((target, original.area.bounds()))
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
        let (target, bounds) =
            inventory.component_at(doc, info, at, self.scale, self.text_at(at, info))?;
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
            let start = if clicks.peek().is_none() && !shift
                && let Pointer::AwaitingInventory(at) = self.content.components.pointer
            {
                self.content.components.pointer = Pointer::Idle;
                Some(at)
            } else {
                None
            };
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
                self.content.components.pointer = Pointer::Pressed(ComponentPress {
                    start,
                    bounds,
                    collapse_to: hit.map(|(target, _)| target),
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
        let pointer = &mut self.content.components.pointer;
        let press = pointer.press()?;
        let travel = position - press.start;
        let [x, y] = [f64::from(travel.x), f64::from(travel.y)];
        if matches!(pointer, Pointer::Pressed(_)) && x.hypot(y) < 3. {
            return Some([0.; 2]);
        }
        let scale = f64::from(self.scale);
        let snap = self.prefs.alignment.snap(size, self.scale);
        let delta = snap.movement(press.bounds, [x / scale, y / scale], shift && snap.enabled());
        let offset = bounded_offset(press.bounds, delta, size);
        *pointer = Pointer::Dragging { press, offset };
        Some(offset)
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
        self.update_component_drag(ev.position, ev.modifiers.shift);
        match std::mem::take(&mut self.content.components.pointer) {
            Pointer::Dragging { offset, .. } => {
                self.move_component_selection(offset, w, cx);
                cx.notify();
            }
            Pointer::Pressed(press) => {
                if let Some(target) = press.collapse_to {
                    self.content.components.items.retain(|(current, _)| *current == target);
                    self.prepare_component_pictures(cx);
                }
                cx.notify();
            }
            Pointer::Idle | Pointer::AwaitingInventory(_) => {}
        }
        true
    }

    pub(crate) fn cancel_component_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let selection = &mut self.content.components;
        let old = std::mem::take(&mut selection.pointer);
        if matches!(old, Pointer::AwaitingInventory(_)) {
            selection.pending.pop();
        }
        let canceled = !matches!(old, Pointer::Idle);
        if canceled {
            cx.notify();
        }
        canceled
    }

    pub(crate) fn component_dragging(&self) -> bool {
        let selection = &self.content.components;
        selection.key == self.inventory_key() && !matches!(selection.pointer, Pointer::Idle)
    }

    pub(crate) fn moving_component_bounds(&self) -> Option<Rect> {
        let Pointer::Dragging { press, offset } = self.content.components.pointer else {
            return None;
        };
        (self.content.components.key == self.inventory_key())
            .then(|| translated(press.bounds, offset))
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
        if self.content.components.pointer.press().is_some()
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
        _w: &mut Window,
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
            self.workspace
                .primary
                .session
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
            Err(error) => self.notice_error(error, cx),
        }
        cx.notify();
    }

    fn find_moved_component(&self, item: MovedComponent) -> Option<(ComponentTarget, Rect)> {
        let inventory = self.inventory()?;
        let doc = self.doc()?;
        let page = self.page();
        let info = doc.info.pages.get(page)?;
        item.resolve(
            info,
            &inventory.blocks,
            &inventory.images,
            &inventory.vectors,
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
        _w: &mut Window,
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
            self.notice_error(error, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests;
