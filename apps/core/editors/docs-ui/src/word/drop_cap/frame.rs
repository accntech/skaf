//! On-page selection frame, circular resize handles, move grip, and live-preview drag for drop caps.
use super::*;
use desktop_shell::handles::resize_handle;
use serde_json::Value;
use skaf_docs::{
    Selection,
    doc::{Path, Pos, StoryRef, geom::Rect, resolve::MAX_DROP_CAP_DISTANCE},
    layout::{DocLayout, Placed},
};

const MOVE_THRESHOLD: f64 = 2.;
const FRAME_PAD: f32 = 3.;
const HANDLE_HIT: f32 = 14.;
const ACCENT: u32 = 0x1564d2;

const HANDLES: [([i8; 2], &str, CursorStyle); 8] = [
    (
        [-1, -1],
        "word-drop-cap-handle-tl",
        CursorStyle::ResizeUpLeftDownRight,
    ),
    ([0, -1], "word-drop-cap-handle-t", CursorStyle::ResizeUpDown),
    (
        [1, -1],
        "word-drop-cap-handle-tr",
        CursorStyle::ResizeUpRightDownLeft,
    ),
    (
        [1, 0],
        "word-drop-cap-handle-r",
        CursorStyle::ResizeLeftRight,
    ),
    (
        [1, 1],
        "word-drop-cap-handle-br",
        CursorStyle::ResizeUpLeftDownRight,
    ),
    ([0, 1], "word-drop-cap-handle-b", CursorStyle::ResizeUpDown),
    (
        [-1, 1],
        "word-drop-cap-handle-bl",
        CursorStyle::ResizeUpRightDownLeft,
    ),
    (
        [-1, 0],
        "word-drop-cap-handle-l",
        CursorStyle::ResizeLeftRight,
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Move,
    Resize([i8; 2]),
}

#[derive(Clone)]
struct DropCapBox {
    story: StoryRef,
    path: Path,
    rect: Rect,
    text_left: f32,
    line_height: f32,
    margin: bool,
    distance: f32,
}

#[derive(Clone, PartialEq)]
struct PendingEdit {
    command: &'static str,
    params: Value,
    page: Option<usize>,
}

pub(in crate::word) struct DropCapDrag {
    mode: DragMode,
    source: DropCapBox,
    revision: u64,
    selection: Selection,
    start: Point<Pixels>,
    phase: DragPhase,
}

enum DragPhase {
    Pressed,
    Dragging(Option<DropCapUpdate>),
}

struct DropCapUpdate {
    edit: PendingEdit,
    preview: Option<Rc<WordPreview>>,
}

impl DropCapDrag {
    fn moved(&self) -> bool {
        matches!(self.phase, DragPhase::Dragging(_))
    }

    pub(in crate::word) fn cursor(&self) -> CursorStyle {
        match self.mode {
            DragMode::Move => CursorStyle::ClosedHand,
            DragMode::Resize(grip) => HANDLES
                .iter()
                .find(|&&(g, _, _)| g == grip)
                .map_or(CursorStyle::Arrow, |&(_, _, cursor)| cursor),
        }
    }

    fn current(&self, tab: &WordTab) -> bool {
        self.revision == tab.session.rev() && self.selection == tab.session.sel
    }

    fn target_paragraph(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        point: Point<Pixels>,
        dx: f32,
        dy: f32,
    ) -> Option<(usize, Pos)> {
        if self.mode != DragMode::Move || !self.moved() || !self.current(tab) {
            return None;
        }
        let cursor = point - tab.bounds.get().origin;
        let page = tab.viewport.stack.page_at(cursor.y);
        let local = (cursor - tab.viewport.stack.sheet(page).origin) / tab.viewport.stack.scale;
        let (x, y): (f32, f32) = (local.x.into(), local.y.into());
        let hit = layout.hit(page, x, y, self.source.story)?;
        if hit.story == self.source.story && hit.path == self.source.path {
            return None;
        }
        if hit.path.cell().is_some() {
            return None;
        }
        let para = tab.session.doc.para(hit.story, &hit.path)?;
        let first = para.text.chars().next()?;
        if first.is_whitespace() {
            return None;
        }
        let para_rect = para_rect_on_page(layout, page, hit.story, &hit.path)?;
        if y < para_rect.y - 6. || y > para_rect.y + para_rect.h + 6. {
            return None;
        }
        // A mostly horizontal drag into the left margin adjusts Dropped/In margin
        // on the current paragraph instead of jumping to a nearby paragraph.
        if x < para_rect.x - 12. && dy.abs() <= dx.abs() * 0.5 && dy.abs() < 12. {
            return None;
        }
        Some((page, Pos::new(hit.story, hit.path.clone(), 0)))
    }

    fn compute_edit(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        at: Point<Pixels>,
    ) -> Option<PendingEdit> {
        if !self.moved() || !self.current(tab) {
            return None;
        }
        let scale = tab.viewport.stack.scale;
        let delta = at - self.start;
        let (dx, dy) = (f32::from(delta.x) / scale, f32::from(delta.y) / scale);

        match self.mode {
            DragMode::Move => {
                if let Some((target_page, target_pos)) =
                    self.target_paragraph(tab, layout, at, dx, dy)
                {
                    return Some(PendingEdit {
                        command: "dropCap.move",
                        params: json!({ "to": target_pos }),
                        page: Some(target_page),
                    });
                }
                let new_left = self.source.rect.x + dx;
                let into_margin = if self.source.margin {
                    new_left + self.source.rect.w <= self.source.text_left + 8.
                } else {
                    new_left < self.source.text_left - 8.
                };
                if into_margin {
                    let raw = (self.source.text_left - (new_left + self.source.rect.w)).max(0.);
                    let distance =
                        if raw < 3. { 0. } else { raw.round() }.clamp(0., MAX_DROP_CAP_DISTANCE);
                    Some(PendingEdit {
                        command: DROP_CAP,
                        params: json!({"position": "margin", "keep": true, "distance": distance}),
                        page: None,
                    })
                } else {
                    let distance = if self.source.margin {
                        0.
                    } else {
                        (self.source.distance + dx)
                            .clamp(0., MAX_DROP_CAP_DISTANCE)
                            .round()
                    };
                    Some(PendingEdit {
                        command: DROP_CAP,
                        params: json!({"position": "dropped", "keep": true, "distance": distance}),
                        page: None,
                    })
                }
            }
            DragMode::Resize([gx, gy]) => {
                let mut params = serde_json::Map::new();
                params.insert("keep".into(), json!(true));
                let mut position = if self.source.margin {
                    "margin"
                } else {
                    "dropped"
                };
                if gy != 0 {
                    let new_h =
                        (self.source.rect.h + dy * f32::from(gy)).max(self.source.line_height);
                    let lines = (new_h / self.source.line_height).round().clamp(1., 10.) as u8;
                    params.insert("lines".into(), json!(lines));
                }
                if gx != 0 {
                    let mut distance = self.source.distance;
                    if self.source.margin {
                        let next = distance - dx * f32::from(gx);
                        if gx > 0 && next < -self.source.rect.w * 0.4 {
                            position = "dropped";
                            distance = 0.;
                        } else {
                            distance = next.clamp(0., MAX_DROP_CAP_DISTANCE).round();
                        }
                    } else {
                        let next = distance + dx * f32::from(gx);
                        if gx < 0 && dx < -self.source.rect.w * 0.4 {
                            position = "margin";
                            distance = 0.;
                        } else {
                            distance = next.clamp(0., MAX_DROP_CAP_DISTANCE).round();
                        }
                    }
                    params.insert("distance".into(), json!(distance));
                }
                params.insert("position".into(), json!(position));
                Some(PendingEdit {
                    command: DROP_CAP,
                    params: Value::Object(params),
                    page: None,
                })
            }
        }
    }
}

fn find_drop_cap(items: &[Placed], story: StoryRef, path: &Path) -> Option<DropCapBox> {
    for item in items {
        match item {
            Placed::Lines {
                story: s,
                path: p,
                para,
                l0: 0,
                x,
                y,
                ..
            } if *s == story && p == path => {
                let (_, rows, _) = para.drop_cap?;
                let line0 = para.lines.first()?;
                let glyph0 = para.glyphs.first()?;
                let cap_x = x + line0.xs.first().copied().unwrap_or(0.) + glyph0.offset[0];
                let cap_w = para.drop_cap_w.max(12.);
                let rows = rows as usize;
                let cap_h = if para.lines.len() >= rows {
                    let last = &para.lines[rows - 1];
                    (last.top + last.height - line0.top).max(line0.height)
                } else {
                    line0.height * rows as f32
                };
                return Some(DropCapBox {
                    story,
                    path: path.clone(),
                    rect: Rect::new(cap_x, *y, cap_w, cap_h),
                    text_left: x + para.rp.indent_left,
                    line_height: line0.height.max(1.),
                    margin: para.rp.drop_cap_margin,
                    distance: para.rp.drop_cap_distance,
                });
            }
            Placed::Clip { items, .. } => {
                if let Some(found) = find_drop_cap(items, story, path) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn para_rect_on_page(
    layout: &DocLayout,
    page: usize,
    story: StoryRef,
    path: &Path,
) -> Option<Rect> {
    let sheet = layout.pages.get(page)?;
    for item in &sheet.items {
        if let Placed::Lines {
            story: s,
            path: p,
            para,
            l0: 0,
            x,
            y,
            ..
        } = item
            && *s == story
            && p == path
            && let Some(line0) = para.lines.first()
        {
            return Some(Rect::new(
                x + para.rp.indent_left,
                *y,
                (line0.right - line0.left).max(24.),
                para.height.max(line0.height).max(12.),
            ));
        }
    }
    None
}

impl WordTab {
    pub(in crate::word) fn drop_cap_preview(&mut self) -> Option<Rc<WordPreview>> {
        if !self.drags.drop_cap_drag.as_ref()?.current(self) {
            self.drags.drop_cap_drag = None;
            return None;
        }
        let drag = self.drags.drop_cap_drag.as_mut()?;
        let DragPhase::Dragging(Some(update)) = &mut drag.phase else {
            return None;
        };
        if update.preview.is_none() {
            let (doc, selection, layout) = self
                .session
                .preview_layout(update.edit.command, &update.edit.params)?;
            update.preview = Some(Rc::new(WordPreview {
                doc,
                selection,
                layout,
            }));
        }
        update.preview.clone()
    }

    pub(in crate::word) fn drop_cap_overlay<Editor: crate::Host>(
        &self,
        page: usize,
        layout: &DocLayout,
        selection: &Selection,
        cx: &mut Context<Editor>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if self.storage.read_only() {
            return overlays;
        }
        let sel = &selection.drag.end;
        let Some(sheet) = layout.pages.get(page) else {
            return overlays;
        };
        let Some(cap) = find_drop_cap(&sheet.items, sel.story, &sel.path) else {
            return overlays;
        };

        let scale = self.viewport.stack.scale;
        let accent = rgb(ACCENT);
        let left = cap.rect.x * scale - FRAME_PAD;
        let top = cap.rect.y * scale - FRAME_PAD;
        let width = (cap.rect.w * scale + FRAME_PAD * 2.).max(12.);
        let height = (cap.rect.h * scale + FRAME_PAD * 2.).max(12.);
        let rev = self.session.rev();
        let active_mode = self.drags.drop_cap_drag.as_ref().map(|drag| drag.mode);
        let moving = active_mode == Some(DragMode::Move);

        let move_cap = cap.clone();
        overlays.push(
            div()
                .id(("word-drop-cap-frame", page))
                .debug_selector(|| "word-drop-cap-frame".into())
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .border_1()
                .border_color(accent)
                .when(active_mode.is_some(), |frame| frame.bg(accent.alpha(0.06)))
                .cursor(if moving {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
                .tooltip(|_, cx| {
                    ::ui::tooltip("Drag to move drop cap, or drag handles to resize", cx)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                        editor.start_drop_cap_drag(
                            DragMode::Move,
                            move_cap.clone(),
                            rev,
                            event.position,
                            w,
                            cx,
                        );
                    }),
                )
                .into_any_element(),
        );

        // Native Skaf move grip matching tables and equations.
        let grip_cap = cap.clone();
        let grip_left = if left >= 20. {
            left - 20.
        } else {
            left + width + 2.
        };
        overlays.push(
            div()
                .id(("word-drop-cap-move", page))
                .debug_selector(|| "word-drop-cap-move".into())
                .absolute()
                .left(px(grip_left.max(0.)))
                .top(px((top - 18.).max(0.)))
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .cursor(if moving {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
                .tooltip(|_, cx| ::ui::tooltip("Drag to move drop cap", cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                        editor.start_drop_cap_drag(
                            DragMode::Move,
                            grip_cap.clone(),
                            rev,
                            event.position,
                            w,
                            cx,
                        );
                    }),
                )
                .child(::ui::move_handle(moving))
                .into_any_element(),
        );

        // 8 circular Skaf resize handles around the selection frame.
        for (grip, selector, cursor) in HANDLES {
            let hx = left + width * (grip[0] as f32 + 1.) * 0.5;
            let hy = top + height * (grip[1] as f32 + 1.) * 0.5;
            let active = active_mode == Some(DragMode::Resize(grip));
            let resize_cap = cap.clone();
            overlays.push(
                div()
                    .id((selector, page))
                    .debug_selector(move || selector.into())
                    .absolute()
                    .left(px(hx - HANDLE_HIT * 0.5))
                    .top(px(hy - HANDLE_HIT * 0.5))
                    .size(px(HANDLE_HIT))
                    .cursor(cursor)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                            w.prevent_default();
                            cx.stop_propagation();
                            editor.start_drop_cap_drag(
                                DragMode::Resize(grip),
                                resize_cap.clone(),
                                rev,
                                event.position,
                                w,
                                cx,
                            );
                        }),
                    )
                    .child(resize_handle(
                        point(px(HANDLE_HIT * 0.5), px(HANDLE_HIT * 0.5)),
                        accent,
                        active,
                    ))
                    .into_any_element(),
            );
        }

        overlays
    }
}

trait WordDropCapFrameExt: crate::Host {
    fn start_drop_cap_drag(
        &mut self,
        mode: DragMode,
        source: DropCapBox,
        revision: u64,
        start: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() || tab.session.rev() != revision {
            return;
        }
        tab.session.close_typing();
        tab.drags.drop_cap_drag = Some(DropCapDrag {
            mode,
            source,
            revision,
            selection: tab.session.sel.clone(),
            start,
            phase: DragPhase::Pressed,
        });
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn finish_drop_cap_drag(
        &mut self,
        event: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        let Some(drag) = tab.drags.drop_cap_drag.take() else {
            return;
        };
        cx.notify();
        cx.stop_propagation();
        if !drag.moved() || !drag.current(tab) {
            return;
        }
        let layout = tab.session.layout();
        let Some(pending) = drag
            .compute_edit(tab, &layout, event.position)
            .or_else(|| match drag.phase {
                DragPhase::Dragging(update) => update.map(|update| update.edit),
                DragPhase::Pressed => None,
            })
        else {
            return;
        };
        if let Some(page) = pending.page {
            tab.session.page_hint = page;
        }
        self.run_word(pending.command, pending.params, w, cx);
    }
}
impl<T: crate::Host> WordDropCapFrameExt for T {}

pub(in crate::word) fn track<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::finish_drop_cap_drag))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::finish_drop_cap_drag))
        .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
            let Some(tab) = editor.word_mut() else { return };
            let Some(mut drag) = tab.drags.drop_cap_drag.take() else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                let delta = event.position - drag.start;
                if !drag.moved() && delta.x.abs().max(delta.y.abs()) >= px(MOVE_THRESHOLD as f32) {
                    drag.phase = DragPhase::Dragging(None);
                }
                let layout = tab.session.layout();
                let next = drag.compute_edit(tab, &layout, event.position);
                if let DragPhase::Dragging(update) = &mut drag.phase
                    && next.as_ref() != update.as_ref().map(|update| &update.edit)
                {
                    *update = next.map(|edit| DropCapUpdate {
                        edit,
                        preview: None,
                    });
                    cx.notify();
                }
                tab.drags.drop_cap_drag = Some(drag);
                cx.stop_propagation();
            } else {
                cx.notify();
            }
        }))
}
