//! Select drawings by their document position. The page bitmap is only a preview.
pub(crate) mod canvas;
pub(crate) mod menu;
pub(super) use menu::context_menu;

use super::*;
use desktop_shell::handles::{BoxFrame, Control};
use serde_json::{Value, json};
use skaf_docs::{
    Selection,
    doc::{
        StoryRef,
        para::{InlineObject, OBJ},
    },
    drawing::{self, MOVE_SELECTION, MoveDrawing},
    layout::{DocLayout, hit::ObjectHit},
};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum AlignTarget {
    #[default]
    Margins,
    Selection,
    KeyObject,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PointerOwner {
    #[default]
    Text,
    Object,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) inspector: PictureInspector,
    pub(super) view: inspector::PictureView,
    pub(super) toggled: BTreeSet<&'static str>,
    pub(super) align_target: AlignTarget,
    pub(super) key_object: Option<(Pos, u64)>,
    pub(super) inputs: Option<inspector::PictureInputs>,
    pub(super) look: look::Work,
    pub(super) crop: super::crop::CropState,
    pub(super) drag: DragCapture,
    pub(super) pointer_owner: PointerOwner,
}

#[derive(Default)]
pub(super) struct PictureInspector {
    selection: InspectedObject,
    panel: PicturePanel,
}
#[derive(Default)]
enum InspectedObject {
    #[default]
    None,
    Frame(Pos),
    ShapeText(Option<Pos>),
}
#[derive(Default)]
enum PicturePanel {
    #[default]
    Unowned,
    Captured {
        panel: DocsPanel,
        open: bool,
        scroll: ScrollHandle,
    },
}
impl PictureInspector {
    pub(super) fn selected(&self) -> Option<&Pos> {
        match &self.selection {
            InspectedObject::None => None,
            InspectedObject::Frame(pos) => Some(pos),
            InspectedObject::ShapeText(pos) => pos.as_ref(),
        }
    }
    pub(super) fn forget_selection(&mut self) {
        self.selection = match self.selection {
            InspectedObject::ShapeText(_) => InspectedObject::ShapeText(None),
            _ => InspectedObject::None,
        };
    }
}
#[derive(Default)]
pub(super) enum DragCapture {
    #[default]
    Idle,
    Dragging(Drag),
}

impl DragCapture {
    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Dragging(_))
    }

    fn drag(&self) -> Option<&Drag> {
        match self {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    fn drag_mut(&mut self) -> Option<&mut Drag> {
        match self {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    pub(super) fn finish(&mut self) -> Option<Drag> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }
}

#[derive(Default)]
enum DragPreview {
    #[default]
    Unchanged,
    NeedsLayout(Value),
    Rendered {
        params: Value,
        frame: Rc<WordPreview>,
    },
    Settling {
        params: Value,
        previous_frame: Option<Rc<WordPreview>>,
        _task: Task<()>,
    },
}

impl DragPreview {
    fn params(&self) -> Option<&Value> {
        match self {
            Self::Unchanged => None,
            Self::NeedsLayout(params)
            | Self::Rendered { params, .. }
            | Self::Settling { params, .. } => Some(params),
        }
    }

    fn frame(&self) -> Option<Rc<WordPreview>> {
        match self {
            Self::Rendered { frame, .. } => Some(frame.clone()),
            Self::Settling { previous_frame, .. } => previous_frame.clone(),
            _ => None,
        }
    }

    fn end_settle(&mut self) {
        if let Self::Settling { params, .. } = self {
            *self = Self::NeedsLayout(std::mem::take(params));
        }
    }
}

#[derive(PartialEq, Eq)]
enum DragTravel {
    WithinClick,
    PastThreshold,
}

pub(super) struct Drag {
    hit: ObjectHit,
    group: Option<Vec<ObjectHit>>,
    extras: Vec<Pos>,
    // For pictures, charts and shapes the inspector's aspect lock applies to
    // both side and corner grips. Other object types keep their own drag rules.
    drawing: Option<DrawingResize>,
    control: Control,
    start: [f64; 2],
    grab: Point<Pixels>,
    scale: f32,
    revision: u64,
    selection: Selection,
    preview: DragPreview,
    travel: DragTravel,
}

struct DrawingResize {
    picture: bool,
    lock_aspect: bool,
    minimum: f64,
}

fn frame(hit: &ObjectHit) -> BoxFrame {
    let r = hit.rect;
    BoxFrame {
        center: [r.x + r.w / 2., r.y + r.h / 2.].map(f64::from),
        size: [r.w, r.h].map(f64::from),
        angle: hit.spin.deg.into(),
    }
}

fn picture_selection(pos: Pos) -> Selection {
    let mut selection = Selection::caret(pos);
    selection.drag.end.off += OBJ.len_utf8();
    selection
}

pub(super) fn cursor_layer<Editor: crate::Host>(
    id: WordId,
    page: usize,
    layout: Arc<DocLayout>,
    cx: &Context<Editor>,
) -> AnyElement {
    let editor = cx.weak_entity();
    gpui::canvas(
        |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, w, cx| {
            let cursor_at = move |point: Point<Pixels>, cx: &App| {
                let editor = editor.upgrade()?;
                let editor = editor.read(cx);
                if editor.active_word() != Some(id) || editor.has_dialog() {
                    return None;
                }
                let tab = editor.word()?;
                let local = point - bounds.origin;
                if !tab.picture.drag.active() {
                    let page_point = local / tab.viewport.stack.scale;
                    if tab
                        .autofill_field_at(
                            &layout,
                            page,
                            f32::from(page_point.x),
                            f32::from(page_point.y),
                        )
                        .is_some()
                    {
                        return Some(CursorStyle::PointingHand);
                    }
                }
                tab.drawing_cursor(&layout, page, local)
            };
            let cursor = hitbox
                .is_hovered(w)
                .then(|| cursor_at(w.mouse_position(), cx))
                .flatten();
            if let Some(cursor) = cursor {
                w.set_cursor_style(cursor, &hitbox);
            }
            w.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
                if phase == DispatchPhase::Capture
                    && hitbox.is_hovered(w)
                    && cursor_at(event.position, cx) != cursor
                {
                    w.refresh();
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

impl WordTab {
    pub(super) fn key_object(&self) -> Option<&Pos> {
        let (pos, revision) = self.picture.key_object.as_ref()?;
        (*revision == self.session.rev()
            && !self.session.also_selected.is_empty()
            && drawing::contains(&self.session, pos))
        .then_some(pos)
    }

    pub(super) fn set_key_object(&mut self, pos: Pos) {
        if drawing::can_align_to_key(&self.session, &pos) {
            self.picture.key_object = Some((pos, self.session.rev()));
        }
    }

    pub(super) fn select_inserted_picture(&mut self) {
        let mut pos = self.session.sel.drag.end.clone();
        let Some(off) = pos.off.checked_sub(OBJ.len_utf8()) else {
            return;
        };
        pos.off = off;
        if self.is_drawing(&pos) {
            self.select_drawing(pos, false);
        }
    }

    fn is_drawing(&self, pos: &Pos) -> bool {
        self.session
            .doc
            .para_at(pos)
            .and_then(|p| p.object_at(pos.off))
            .is_some_and(InlineObject::is_drawing)
    }

    pub(super) fn select_drawing(&mut self, pos: Pos, toggle: bool) {
        self.session.member = None;
        if toggle
            && let Some((primary, _)) = skaf_docs::object_selection(&self.session)
            && primary.story == pos.story
        {
            let extras = &mut self.session.also_selected;
            if primary == pos {
                let selection = extras
                    .pop()
                    .map_or_else(|| Selection::caret(pos), picture_selection);
                self.session.set_selection(selection);
            } else if let Some(index) = extras.iter().position(|selected| *selected == pos) {
                extras.remove(index);
            } else {
                extras.push(pos);
            }
        } else {
            self.session.also_selected.clear();
            self.session.set_selection(picture_selection(pos));
        }
    }

    pub(super) fn restore_picture_panel(&mut self) {
        self.cancel_crop();
        if let PicturePanel::Captured {
            panel,
            open,
            scroll,
        } = std::mem::take(&mut self.picture.inspector.panel)
        {
            self.panel = panel;
            self.inspector = open;
            self.inspector_scroll = scroll;
            self.picture.inputs = None;
            self.picture.view = Default::default();
        }
    }

    // Follow exact object selections, including keyboard selection and undo. A caret
    // next to an image or a passage containing it is still a text selection.
    pub(super) fn sync_picture<Editor: crate::Host>(
        &mut self,
        compact: bool,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.check_crop();
        if self.key_object().is_none() {
            self.picture.key_object = None;
        }
        let selected = skaf_docs::object_selection(&self.session)
            .map(|(pos, _)| pos)
            .or_else(|| self.active_shape_anchor());
        if selected.is_none() {
            self.session.also_selected.clear();
        }
        // Typing can enter a shape without changing the selected frame.
        let editing_text = self.editing_shape_text();
        if editing_text
            && !matches!(
                self.picture.inspector.selection,
                InspectedObject::ShapeText(_)
            )
        {
            self.picture.view = inspector::PictureView::Properties;
            self.picture.toggled.remove("word-shape-editing-text");
            if self.panel == DocsPanel::Picture {
                self.inspector_scroll.set_offset(point(px(0.), px(0.)));
            }
        }
        let changed = selected.as_ref() != self.picture.inspector.selected();
        self.picture.inspector.selection = if editing_text {
            InspectedObject::ShapeText(selected)
        } else {
            selected.map_or(InspectedObject::None, InspectedObject::Frame)
        };
        if changed {
            if self.picture.inspector.selected().is_none() {
                self.restore_picture_panel();
            } else {
                if matches!(self.picture.inspector.panel, PicturePanel::Unowned) {
                    self.picture.inspector.panel = PicturePanel::Captured {
                        panel: self.panel,
                        open: self.inspector,
                        scroll: std::mem::take(&mut self.inspector_scroll),
                    };
                }
                if self.selected_word_chart().is_some() || self.selected_shape().is_some() {
                    self.picture.view = Default::default();
                    self.inspector_scroll = Default::default();
                }
                self.panel = DocsPanel::Picture;
                self.inspector = !compact || !self.editing_shape_text();
                if compact {
                    self.pages = false;
                }
            }
        }
        if self.panel == DocsPanel::Picture && self.inspector {
            inspector::PictureInputs::sync(self, w, cx);
        }
    }

    pub(super) fn picture_hit(&self, layout: &DocLayout, sel: &Selection) -> Option<ObjectHit> {
        if let Some(pos) = self.active_shape_anchor() {
            return layout.object(&pos, self.session.page_hint);
        }
        self.picture.inspector.selected()?;
        layout.object(&sel.ordered().0, self.session.page_hint)
    }

    fn drawing_at(&self, layout: &DocLayout, page: usize, x: f32, y: f32) -> Option<ObjectHit> {
        layout
            .object_at_in(
                page,
                x,
                y,
                3. / self.viewport.stack.scale,
                self.drawing_host(layout),
            )
            .filter(|hit| self.is_drawing(&hit.pos()))
    }

    fn drawing_cursor(
        &self,
        layout: &DocLayout,
        page: usize,
        point: Point<Pixels>,
    ) -> Option<CursorStyle> {
        if let Some(drag) = self.picture.drag.drag()
            && drag.control == Control::Move
            && drag.group.as_ref().is_none_or(|group| !group.is_empty())
        {
            return Some(CursorStyle::ClosedHand);
        }
        let local = point / self.viewport.stack.scale;
        let pos = self
            .drawing_at(layout, page, f32::from(local.x), f32::from(local.y))?
            .pos();
        let movable = !self.storage.read_only()
            && if !self.session.also_selected.is_empty() && drawing::contains(&self.session, &pos) {
                drawing::can_move(&self.session, &drawing::selection(&self.session))
            } else {
                drawing::can_move(&self.session, &[pos])
            };
        Some(if movable {
            CursorStyle::OpenHand
        } else {
            CursorStyle::Arrow
        })
    }

    pub(super) fn pick_picture(
        &mut self,
        layout: &DocLayout,
        page: usize,
        at: Point<Pixels>,
        p: Point<Pixels>,
        shift: bool,
        shortcut: bool,
    ) -> bool {
        let Some(sheet) = layout.pages.get(page) else {
            return false;
        };
        let scale = self.viewport.stack.scale;
        let (x, y) = (f32::from(p.x) / scale, f32::from(p.y) / scale);
        let start = [x.into(), y.into()];
        let mut toggle = shift || shortcut;
        // Keep Shift-modified resize and rotation gestures on their handles.
        let grip = if !shortcut
            && self.session.also_selected.is_empty()
            && self.command_enabled("arrange.bounds")
        {
            self.picture_hit(layout, &self.session.sel)
                .filter(|hit| hit.page == page)
                .and_then(|hit| {
                    let control = frame(&hit).pick_with_rotation(
                        start,
                        1. / f64::from(scale),
                        self.selected_word_chart()
                            .is_none()
                            .then_some([sheet.w.into(), sheet.h.into()]),
                    )?;
                    if control == Control::Move
                        && hit.text_box.is_some()
                        && hit.rect.expand(-3. / scale).contains(hit.unspin(x, y))
                    {
                        return None;
                    }
                    (!shift || control != Control::Move).then_some((hit, control))
                })
        } else {
            None
        };
        let (hit, control) = if let Some(grip) = grip {
            toggle = false;
            grip
        } else if let Some(hit) = self.drawing_at(layout, page, x, y) {
            (hit, Control::Move)
        } else {
            return false;
        };
        let pos = hit.pos();
        if !self.is_drawing(&pos) {
            return false;
        }
        if self.editing_shape_text()
            || (control == Control::Move && self.panel != DocsPanel::Picture)
        {
            self.picture.inspector.forget_selection();
        }
        let keep_set = !toggle
            && !self.session.also_selected.is_empty()
            && drawing::contains(&self.session, &pos);
        let group = if keep_set {
            let positions = drawing::selection(&self.session);
            if !self.storage.read_only() && drawing::can_move(&self.session, &positions) {
                Some(
                    positions
                        .iter()
                        .map(|pos| layout.object(pos, page))
                        .collect::<Option<Vec<_>>>()
                        .unwrap_or_default(),
                )
            } else {
                Some(Vec::new())
            }
        } else {
            self.select_drawing(pos, toggle);
            None
        };
        if group.is_some()
            || (!toggle
                && !keep_set
                && self.command_enabled("arrange.bounds")
                && (control != Control::Move || hit.path.depth() == 0))
        {
            let picture = matches!(
                skaf_docs::object_selection(&self.session),
                Some((_, InlineObject::Image { .. }))
            );
            let drawing =
                (picture || self.selected_word_chart().is_some() || self.only_shape_selected())
                    .then(|| DrawingResize {
                        picture,
                        lock_aspect: self
                            .picture
                            .inputs
                            .as_ref()
                            .filter(|form| form.pos == hit.pos())
                            .is_none_or(|form| form.lock),
                        minimum: self
                            .selected_shape()
                            .map_or(4., |obj| f64::from(drawing::min_size(obj))),
                    });
            self.picture.drag = DragCapture::Dragging(Drag {
                hit,
                group,
                extras: self.session.also_selected.clone(),
                drawing,
                control,
                start,
                grab: at,
                scale,
                revision: self.session.rev(),
                selection: self.session.sel.clone(),
                preview: DragPreview::Unchanged,
                travel: DragTravel::WithinClick,
            });
        }
        true
    }

    pub(super) fn drawing_outline(&self, hit: &ObjectHit, index: usize) -> AnyElement {
        let scale = self.viewport.stack.scale;
        let object = frame(hit).outline(1. / f64::from(scale));
        let bounds = object.bounds();
        let [left, top, ..] = bounds;
        let key = self.picture.align_target == AlignTarget::KeyObject
            && self.key_object().is_some_and(|pos| *pos == hit.pos());
        let accent = if key { rgb(0x16664f) } else { rgb(0x1564d2) };
        desktop_shell::handles::frame(bounds, scale)
            .debug_selector(move || format!("word-selected-object-{index}"))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let origin =
                            b.origin - point(px(left as f32 * scale), px(top as f32 * scale));
                        if let Ok(path) = object.outline_path(origin, scale).build() {
                            w.paint_path(path, accent);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(key, |outline| {
                outline.child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .left(px(2.))
                        .px(px(4.))
                        .rounded(px(3.))
                        .bg(accent)
                        .text_color(white())
                        .text_size(px(11.))
                        .debug_selector(|| "word-key-object".into())
                        .child("Key"),
                )
            })
            .into_any_element()
    }

    pub(super) fn picture_overlay(&self, hit: &ObjectHit, layout: &DocLayout) -> Vec<AnyElement> {
        let page = &layout.pages[hit.page];
        let box_frame = frame(hit);
        let read_only = !self.command_enabled("arrange.bounds");
        let active = self.picture.drag.drag().map(|d| d.control);
        let mut result = vec![
            desktop_shell::handles::frame(box_frame.bounds(), self.viewport.stack.scale)
                .debug_selector(|| "picture-frame".into())
                .into_any_element(),
        ];
        box_frame.draw_with_rotation(
            self.viewport.stack.scale,
            self.selected_word_chart()
                .is_none()
                .then_some([page.w.into(), page.h.into()]),
            rgb(0x1564d2),
            active,
            read_only,
            &mut result,
        );
        result
    }

    pub(super) fn picture_preview(&mut self) -> Option<Rc<WordPreview>> {
        if !self.picture.drag.drag()?.current(self) {
            self.picture.drag = DragCapture::Idle;
            return None;
        }
        let drag = self.picture.drag.drag_mut()?;
        if let DragPreview::NeedsLayout(params) = &drag.preview {
            let (doc, selection, layout) = self.session.preview_layout(drag.command(), params)?;
            drag.preview = DragPreview::Rendered {
                params: params.clone(),
                frame: Rc::new(WordPreview {
                    doc,
                    selection,
                    layout,
                }),
            };
        }
        drag.preview.frame()
    }

    // Keep the last exact bitmap while the pointer is moving. Only the handles
    // need to follow each sample. A pause or the drop resolves text wrapping.
    pub(super) fn drag_outline(&self, layout: &DocLayout) -> Option<ObjectHit> {
        let drag = self.picture.drag.drag()?;
        let DragPreview::Settling { params, .. } = &drag.preview else {
            return None;
        };
        let mut hit = drag.hit.clone();
        if let Some(to) = params.get("to") {
            let pos: Pos = serde_json::from_value(to.clone()).ok()?;
            let caret = layout.caret_on(&pos, hit.page)?;
            hit.page = caret.page;
            hit.rect.x = caret.x;
            hit.rect.y = caret.top + caret.height - hit.rect.h;
        }
        if let Some(page) = params["page"].as_u64() {
            hit.page = page as usize;
            layout.pages.get(hit.page)?;
            hit.rect.x = params["x"].as_f64()? as f32;
            hit.rect.y = params["y"].as_f64()? as f32;
        }
        if let Some(width) = params["width"].as_f64() {
            hit.rect.w = width as f32;
            hit.rect.h = params["height"].as_f64()? as f32;
        }
        if let Some(degrees) = params["degrees"].as_f64() {
            hit.spin.deg = degrees as f32;
        }
        Some(hit)
    }

    pub(super) fn moved_drawing_hits(&self) -> Option<Vec<ObjectHit>> {
        let drag = self.picture.drag.drag()?;
        let moves: Vec<MoveDrawing> =
            serde_json::from_value(drag.preview.params()?["moves"].clone()).ok()?;
        Some(
            drag.group
                .as_ref()?
                .iter()
                .cloned()
                .zip(moves)
                .map(|(mut hit, change)| {
                    hit.page = change.page;
                    hit.rect.x = change.x;
                    hit.rect.y = change.y;
                    hit
                })
                .collect(),
        )
    }
}

impl Drag {
    fn command(&self) -> &'static str {
        if self.group.is_some() {
            MOVE_SELECTION
        } else if self.control == Control::Rotate {
            "arrange.rotation"
        } else {
            "arrange.bounds"
        }
    }

    fn current(&self, tab: &WordTab) -> bool {
        self.revision == tab.session.rev()
            && self.selection == tab.session.sel
            && self.extras == tab.session.also_selected
    }

    fn group_moves(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        at: Point<Pixels>,
        shift: bool,
        alignment: crate::alignment::Settings,
    ) -> Option<Value> {
        let delta = at - self.grab;
        let horizontal = shift && delta.x.abs() >= delta.y.abs();
        let vertical = shift && !horizontal;
        let cursor = at - tab.bounds.get().origin;
        let page = if horizontal || self.hit.story != StoryRef::Body {
            self.hit.page
        } else {
            tab.viewport.stack.page_at(cursor.y)
        };
        let local = (cursor - tab.viewport.stack.sheet(page).origin) / tab.viewport.stack.scale;
        let mut dx = if vertical {
            0.
        } else {
            f32::from(local.x) - self.start[0] as f32
        };
        let mut dy = if horizontal {
            0.
        } else {
            f32::from(local.y) - self.start[1] as f32
        };
        let mut min = [f32::NEG_INFINITY; 2];
        let mut max = [f32::INFINITY; 2];
        let group = self.group.as_ref().filter(|group| !group.is_empty())?;
        if alignment.snap_grid {
            let sheet = layout.pages.get(page)?;
            let [x, y, ..] = frame(&self.hit).bounds();
            let snapped = alignment
                .grid_snap([sheet.w.into(), sheet.h.into()])
                .point([x + f64::from(dx), y + f64::from(dy)]);
            if !vertical {
                dx = (snapped[0] - x) as f32;
            }
            if !horizontal {
                dy = (snapped[1] - y) as f32;
            }
        }
        let mut moves = Vec::with_capacity(group.len());
        for hit in group {
            let page = if page >= self.hit.page {
                hit.page.checked_add(page - self.hit.page)?
            } else {
                hit.page.checked_sub(self.hit.page - page)?
            };
            let sheet = layout.pages.get(page)?;
            let r = hit.rect;
            // Apply the same limit to every drawing, keeping the set's spacing intact.
            min[0] = min[0].max(12. - r.right());
            min[1] = min[1].max(12. - r.bottom());
            max[0] = max[0].min(sheet.w - 12. - r.x);
            max[1] = max[1].min(sheet.h - 12. - r.y);
            moves.push(MoveDrawing {
                pos: hit.pos(),
                source_page: hit.page,
                page,
                x: r.x,
                y: r.y,
            });
        }
        if min[0] > max[0] || min[1] > max[1] {
            return None;
        }
        let dx = dx.clamp(min[0], max[0]);
        let dy = dy.clamp(min[1], max[1]);
        if dx == 0. && dy == 0. && page == self.hit.page {
            return None;
        }
        for change in &mut moves {
            change.x += dx;
            change.y += dy;
        }
        Some(json!({"moves":moves}))
    }

    fn change(
        &self,
        tab: &mut WordTab,
        at: Point<Pixels>,
        modifiers: Modifiers,
        alignment: crate::alignment::Settings,
    ) -> Option<Value> {
        let shift = modifiers.shift;
        let delta = at - self.grab;
        if !self.current(tab)
            || !tab.command_enabled(self.command())
            || delta.x.abs().max(delta.y.abs()) < px(2.)
        {
            return None;
        }
        let layout = tab.session.layout();
        if self.group.is_some() {
            return self.group_moves(tab, &layout, at, shift, alignment);
        }
        let mut page = self.hit.page;
        let mut to = [
            self.start[0] + f64::from(f32::from(delta.x) / self.scale),
            self.start[1] + f64::from(f32::from(delta.y) / self.scale),
        ];
        if self.control == Control::Move {
            let p = at - tab.bounds.get().origin;
            let target = tab.viewport.stack.page_at(p.y);
            let local = (p - tab.viewport.stack.sheet(target).origin) / tab.viewport.stack.scale;
            let [x, y] = [local.x, local.y].map(f32::from);
            // Alt/Option keeps an inline picture in the text flow when dropped.
            if !self.hit.floating()
                && self
                    .drawing
                    .as_ref()
                    .is_none_or(|d| d.picture && modifiers.alt)
            {
                let to = layout.hit(target, x, y, self.hit.story)?;
                return (to != self.selection.drag.start && to != self.selection.drag.end)
                    .then(|| json!({"to":to}));
            }
            // Only body pictures travel between sheets. Resolve Shift in screen
            // coordinates before subtracting the destination sheet's origin.
            if self.hit.story == StoryRef::Body && (!shift || delta.y.abs() > delta.x.abs()) {
                page = target;
                to = [if shift { self.start[0] } else { x.into() }, y.into()];
            }
        }
        let sheet = layout.pages.get(page)?;
        let original = frame(&self.hit);
        let page_size = [sheet.w.into(), sheet.h.into()];
        let snap = alignment.grid_snap(page_size);
        let changed = match self.control {
            Control::Resize(dir) => {
                let lock = self
                    .drawing
                    .as_ref()
                    .map_or(!dir.contains(&0) && !shift, |resize| {
                        // Shift temporarily reverses the picture's aspect lock.
                        if resize.picture {
                            resize.lock_aspect ^ shift
                        } else {
                            shift || resize.lock_aspect
                        }
                    });
                let delta = [to[0] - self.start[0], to[1] - self.start[1]];
                let delta = snap.frame_resize_delta(original, dir, delta, lock);
                let minimum = self.drawing.as_ref().map_or(4., |resize| resize.minimum);
                original.resize(dir, delta, lock, page_size, [minimum; 2])
            }
            control => {
                to = snap.frame_pointer(original, control, self.start, to, shift);
                let shift = shift && (control != Control::Move || !snap.enabled());
                original.drag_with_minimum(control, self.start, to, shift, page_size, [4., 4.])
            }
        };
        if page == self.hit.page && changed == original {
            return None;
        }
        if self.control == Control::Rotate {
            return Some(json!({"degrees": changed.angle}));
        }
        let [w, h] = changed.size;
        let mut params = json!({});
        if matches!(self.control, Control::Resize(_)) {
            params = json!({"width":w, "height":h});
        }
        if (self.hit.floating() || self.drawing.is_some() && self.control == Control::Move)
            && self.hit.path.depth() == 0
        {
            params["page"] = json!(page);
            params["x"] = json!(changed.center[0] - w / 2.);
            params["y"] = json!(changed.center[1] - h / 2.);
        }
        Some(params)
    }
}

pub(super) fn track<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::end_word_picture))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::end_word_picture))
        .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
            let alignment = editor.alignment_settings();
            let Some(tab) = editor.word_mut() else { return };
            if tab.crop_active() {
                if tab.picture.crop.drag().is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        if tab.move_crop_drag(event.position) {
                            cx.notify();
                        }
                    } else {
                        tab.picture.crop.end_drag();
                        cx.notify();
                    }
                }
                return;
            }
            let Some(mut drag) = tab.picture.drag.finish() else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                let delta = event.position - drag.grab;
                if delta.x.abs().max(delta.y.abs()) >= px(2.) {
                    drag.travel = DragTravel::PastThreshold;
                }
                let params = drag.change(tab, event.position, event.modifiers, alignment);
                if params.as_ref() != drag.preview.params() {
                    let previous_frame = drag.preview.frame();
                    drag.preview = match params {
                        None => DragPreview::Unchanged,
                        Some(params)
                            if previous_frame.is_some()
                                || drag.hit.floating()
                                || drag.group.is_some() =>
                        {
                            // Holding the task in the gesture cancels it on the next sample or dismissal.
                            let task = cx.spawn(async move |editor, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(55))
                                    .await;
                                let _ = editor.update(cx, |editor, cx| {
                                    if let Some(drag) =
                                        editor.word_mut().and_then(|t| t.picture.drag.drag_mut())
                                    {
                                        drag.preview.end_settle();
                                        cx.notify();
                                    }
                                });
                            });
                            DragPreview::Settling {
                                params,
                                previous_frame,
                                _task: task,
                            }
                        }
                        Some(params) => DragPreview::NeedsLayout(params),
                    };
                    cx.notify();
                }
                tab.picture.drag = DragCapture::Dragging(drag);
            } else {
                cx.notify();
            }
        }))
}

trait WordPictureExt: crate::Host {
    fn end_word_picture(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        let alignment = self.alignment_settings();
        let Some(tab) = self.word_mut() else { return };
        tab.picture.pointer_owner = PointerOwner::Text;
        if tab.crop_active() {
            if tab.picture.crop.drag().is_some() {
                tab.move_crop_drag(event.position);
                tab.picture.crop.end_drag();
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let Some(drag) = tab.picture.drag.finish() else {
            return;
        };
        cx.notify();
        cx.stop_propagation();
        if let Some(params) = drag.change(tab, event.position, event.modifiers, alignment) {
            self.run_word(drag.command(), params, w, cx);
        } else if drag.group.is_some()
            && drag.travel == DragTravel::WithinClick
            && drag.current(tab)
            && (event.position - drag.grab).magnitude() < 2.
        {
            if tab.picture.align_target == AlignTarget::KeyObject {
                tab.set_key_object(drag.hit.pos());
            } else {
                tab.select_drawing(drag.hit.pos(), false);
                w.notify_text_selection_changed(self.focus());
            }
        }
    }
}
impl<T: crate::Host> WordPictureExt for T {}
