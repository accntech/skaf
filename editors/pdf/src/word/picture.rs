//! Select pictures by their document position. The page bitmap is only a preview.
mod canvas;

use super::*;
use crate::content::handles::{BoxFrame, Control};
use serde_json::{Value, json};
use skaf_docs::{
    Selection,
    doc::{
        StoryRef,
        para::{InlineObject, OBJ},
    },
    layout::{DocLayout, hit::ObjectHit},
};

#[derive(Default)]
pub(super) struct State {
    selected: Option<Pos>,
    previous: Option<(DocsPanel, bool, ScrollHandle)>,
    pub(super) view: inspector::PictureView,
    pub(super) toggled: BTreeSet<&'static str>,
    pub(super) inputs: Option<inspector::PictureInputs>,
    pub(super) crop: Option<super::crop::CropSession>,
    pub(super) drag: Option<Drag>,
    pub(super) crop_drag: Option<canvas::CropDrag>,
    pub(super) crop_canvas_revealed: bool,
}

pub(super) struct Drag {
    hit: ObjectHit,
    control: Control,
    start: [f64; 2],
    grab: Point<Pixels>,
    scale: f32,
    revision: u64,
    selection: Selection,
    params: Option<Value>,
    preview: Option<Rc<WordPreview>>,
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
    selection.focus.off += OBJ.len_utf8();
    selection
}

impl WordTab {
    pub(super) fn select_inserted_picture(&mut self) {
        let mut pos = self.session.sel.focus.clone();
        let Some(off) = pos.off.checked_sub(OBJ.len_utf8()) else {
            return;
        };
        pos.off = off;
        if self.is_picture(&pos) {
            self.session.set_selection(picture_selection(pos));
        }
    }

    fn is_picture(&self, pos: &Pos) -> bool {
        matches!(
            self.session
                .doc
                .para_at(pos)
                .and_then(|p| p.object_at(pos.off)),
            Some(InlineObject::Image { .. } | InlineObject::Group { .. })
        )
    }

    pub(super) fn restore_picture_panel(&mut self) {
        self.cancel_crop();
        if let Some((panel, open, scroll)) = self.picture.previous.take() {
            self.panel = panel;
            self.inspector = open;
            self.inspector_scroll = scroll;
            self.picture.inputs = None;
            self.picture.view = Default::default();
        }
    }

    // Follow exact object selections, including keyboard selection and undo. A caret
    // next to an image or a passage containing it is still a text selection.
    pub(super) fn sync_picture(&mut self, compact: bool, w: &mut Window, cx: &mut Context<Editor>) {
        self.check_crop();
        let selected = skaf_docs::object_selection(&self.session).and_then(|(pos, o)| {
            matches!(o, InlineObject::Image { .. } | InlineObject::Group { .. }).then_some(pos)
        });
        if selected != self.picture.selected {
            self.picture.selected = selected;
            if self.picture.selected.is_none() {
                self.restore_picture_panel();
            } else {
                if self.picture.previous.is_none() {
                    self.picture.previous = Some((
                        self.panel,
                        self.inspector,
                        std::mem::take(&mut self.inspector_scroll),
                    ));
                }
                self.panel = DocsPanel::Picture;
                self.inspector = true;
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
        self.picture.selected.as_ref()?;
        layout.object(&sel.ordered().0, self.session.page_hint)
    }

    pub(super) fn pick_picture(
        &mut self,
        layout: &DocLayout,
        page: usize,
        at: Point<Pixels>,
        p: Point<Pixels>,
        extend: bool,
    ) -> Option<Selection> {
        let scale = self.stack.scale;
        let (x, y) = (f32::from(p.x) / scale, f32::from(p.y) / scale);
        let start = [x.into(), y.into()];
        let sheet = layout.pages.get(page)?;
        // Hit test the visible handles before text, even when Shift is held.
        let grip = self
            .picture_hit(layout, &self.session.sel)
            .filter(|hit| hit.page == page && !self.storage.read_only())
            .and_then(|hit| {
                let control = frame(&hit).pick(
                    start,
                    1. / f64::from(scale),
                    [sheet.w.into(), sheet.h.into()],
                )?;
                Some((hit, control))
            });
        let (hit, control) = match grip {
            Some(pair) => pair,
            None if extend => return None,
            None => (
                layout.object_at_in(page, x, y, 0., self.session.story())?,
                Control::Move,
            ),
        };
        let pos = hit.pos();
        if !self.is_picture(&pos) {
            return None;
        }
        if control == Control::Move && self.panel != DocsPanel::Picture {
            self.picture.selected = None;
        }
        let selection = picture_selection(pos);
        if !self.storage.read_only() && (control != Control::Move || hit.path.depth() == 0) {
            self.picture.drag = Some(Drag {
                hit,
                control,
                start,
                grab: at,
                scale,
                revision: self.session.rev(),
                selection: selection.clone(),
                params: None,
                preview: None,
            });
        }
        Some(selection)
    }

    pub(super) fn picture_overlay(&self, hit: &ObjectHit, layout: &DocLayout) -> Vec<AnyElement> {
        let page = &layout.pages[hit.page];
        let box_frame = frame(hit);
        let read_only = !self.command_enabled("arrange.bounds");
        let active = self.picture.drag.as_ref().map(|d| d.control);
        let mut result = vec![
            content::frame(box_frame.bounds(), self.stack.scale)
                .debug_selector(|| "picture-frame".into())
                .when(!read_only && hit.path.depth() == 0, |s| {
                    s.cursor(if active == Some(Control::Move) {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                })
                .into_any_element(),
        ];
        box_frame.draw(
            self.stack.scale,
            [page.w.into(), page.h.into()],
            rgb(0x1564d2),
            active,
            read_only,
            &mut result,
        );
        result
    }

    pub(super) fn picture_preview(&mut self) -> Option<Rc<WordPreview>> {
        let drag = self.picture.drag.as_mut()?;
        if drag.revision != self.session.rev() || self.session.sel != drag.selection {
            self.picture.drag = None;
            return None;
        }
        let params = drag.params.as_ref()?;
        if drag.preview.is_none() {
            let (doc, selection, layout) = self.session.preview_layout(drag.command(), params)?;
            drag.preview = Some(Rc::new(WordPreview {
                doc,
                selection,
                layout,
            }));
        }
        drag.preview.clone()
    }
}

impl Drag {
    fn command(&self) -> &'static str {
        if self.control == Control::Rotate {
            "arrange.rotation"
        } else {
            "arrange.bounds"
        }
    }

    fn change(&self, tab: &mut WordTab, at: Point<Pixels>, shift: bool) -> Option<Value> {
        let delta = at - self.grab;
        if self.revision != tab.session.rev()
            || self.selection != tab.session.sel
            || !tab.command_enabled(self.command())
            || delta.x.abs().max(delta.y.abs()) < px(2.)
        {
            return None;
        }
        let layout = tab.session.layout();
        let mut page = self.hit.page;
        let mut to = [
            self.start[0] + f64::from(f32::from(delta.x) / self.scale),
            self.start[1] + f64::from(f32::from(delta.y) / self.scale),
        ];
        if self.control == Control::Move {
            let p = at - tab.bounds.get().origin;
            let target = tab.stack.page_at(p.y);
            let local = (p - tab.stack.sheet(target).origin) / tab.stack.scale;
            let [x, y] = [local.x, local.y].map(f32::from);
            if !self.hit.floating() {
                // Dropping an inline picture changes its position in the text flow.
                let to = layout.hit(target, x, y, self.hit.story)?;
                return (to != self.selection.anchor && to != self.selection.focus)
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
        let changed = original.drag_with_minimum(
            self.control,
            self.start,
            to,
            shift,
            [sheet.w.into(), sheet.h.into()],
            [4., 4.],
        );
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
        if self.hit.floating() && self.hit.path.depth() == 0 {
            params["page"] = json!(page);
            params["x"] = json!(changed.center[0] - w / 2.);
            params["y"] = json!(changed.center[1] - h / 2.);
        }
        Some(params)
    }
}

pub(super) fn track(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::end_word_picture))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::end_word_picture))
        .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
            let Some(tab) = editor.word_mut() else { return };
            if tab.crop_active() {
                if tab.picture.crop_drag.is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        if tab.move_crop_drag(event.position) {
                            cx.notify();
                        }
                    } else {
                        tab.picture.crop_drag = None;
                        cx.notify();
                    }
                }
                return;
            }
            let Some(mut drag) = tab.picture.drag.take() else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                let params = drag.change(tab, event.position, event.modifiers.shift);
                if params != drag.params {
                    drag.params = params;
                    drag.preview = None;
                    cx.notify();
                }
                tab.picture.drag = Some(drag);
            } else {
                cx.notify();
            }
        }))
}

impl Editor {
    fn end_word_picture(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        if tab.crop_active() {
            if tab.picture.crop_drag.is_some() {
                tab.move_crop_drag(event.position);
                tab.picture.crop_drag = None;
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let Some(drag) = tab.picture.drag.take() else {
            return;
        };
        cx.notify();
        cx.stop_propagation();
        if let Some(params) = drag.change(tab, event.position, event.modifiers.shift) {
            self.run_word(drag.command(), params, w, cx);
        }
    }
}
