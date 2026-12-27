//! On-page selection frame, circular resize handles, move grip, and drag-to-move/resize for drop caps.
use super::*;
use crate::content::handles::resize_handle;
use skaf_docs::{
    doc::{Path, Pos, StoryRef, geom::Rect, resolve::MAX_DROP_CAP_DISTANCE},
    layout::{DocLayout, Placed},
};

const MOVE_THRESHOLD: f64 = 4.;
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
    page: usize,
    story: StoryRef,
    path: Path,
    rect: Rect,
    text_left: f32,
    line_height: f32,
    margin: bool,
    distance: f32,
}

pub(in crate::word) struct DropCapDrag {
    mode: DragMode,
    source: DropCapBox,
    revision: u64,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    moved: bool,
}

impl DropCapDrag {
    pub(in crate::word) fn cursor(&self) -> CursorStyle {
        match self.mode {
            DragMode::Move => CursorStyle::ClosedHand,
            DragMode::Resize(grip) => HANDLES
                .iter()
                .find(|&&(g, _, _)| g == grip)
                .map_or(CursorStyle::Arrow, |&(_, _, cursor)| cursor),
        }
    }

    fn delta_pt(&self, scale: f32) -> (f32, f32) {
        let delta = self.pointer - self.start;
        (f32::from(delta.x) / scale, f32::from(delta.y) / scale)
    }

    fn preview_rect(&self, scale: f32) -> Rect {
        let (dx, dy) = self.delta_pt(scale);
        let r = self.source.rect;
        match self.mode {
            DragMode::Move => Rect::new(r.x + dx, r.y + dy, r.w, r.h),
            DragMode::Resize([gx, gy]) => {
                let mut left = r.x;
                let mut right = r.x + r.w;
                let mut top = r.y;
                let mut bottom = r.y + r.h;
                let min_w = 12.;
                let min_h = self.source.line_height.max(12.);
                if gx < 0 {
                    left = (left + dx).min(right - min_w);
                } else if gx > 0 {
                    right = (right + dx).max(left + min_w);
                }
                if gy < 0 {
                    top = (top + dy).min(bottom - min_h);
                } else if gy > 0 {
                    bottom = (bottom + dy).max(top + min_h);
                }
                Rect::new(left, top, right - left, bottom - top)
            }
        }
    }

    fn target_paragraph(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        point: Point<Pixels>,
    ) -> Option<(usize, Pos, Rect)> {
        if self.mode != DragMode::Move
            || !self.moved
            || self.revision != tab.session.rev()
            || !tab.scroll.bounds().contains(&point)
        {
            return None;
        }
        let stack_point = point - tab.scroll.bounds().origin - tab.scroll.offset();
        let page = tab
            .stack
            .visible()
            .find(|&p| tab.stack.sheet(p).contains(&stack_point))?;
        let local = (stack_point - tab.stack.sheet(page).origin) / tab.stack.scale;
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
        let para_rect = para_first_line_rect(layout, page, hit.story, &hit.path)?;
        if x < para_rect.x - 12. || y < para_rect.y - 6. || y > para_rect.y + para_rect.h + 6. {
            return None;
        }
        Some((page, Pos::new(hit.story, hit.path.clone(), 0), para_rect))
    }
}

fn find_drop_cap(
    items: &[Placed],
    page: usize,
    story: StoryRef,
    path: &Path,
) -> Option<DropCapBox> {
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
                    page,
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
                if let Some(found) = find_drop_cap(items, page, story, path) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn para_first_line_rect(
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
    pub(in crate::word) fn drop_cap_overlay(
        &self,
        page: usize,
        layout: &DocLayout,
        cx: &mut Context<Editor>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if self.storage.read_only() {
            return overlays;
        }
        let scale = self.stack.scale;
        let accent = rgb(ACCENT);

        if let Some(drag) = self.drop_cap_drag.as_ref().filter(|d| d.moved) {
            if let Some((target_page, _, target_rect)) =
                drag.target_paragraph(self, layout, drag.pointer)
                && target_page == page
            {
                overlays.push(
                    div()
                        .absolute()
                        .debug_selector(|| "word-drop-cap-drop-target".into())
                        .left(px(target_rect.x * scale - 2.))
                        .top(px(target_rect.y * scale))
                        .w(px(3.))
                        .h(px(target_rect.h * scale))
                        .rounded(px(1.5))
                        .bg(accent)
                        .into_any_element(),
                );
            }
            if drag.source.page == page {
                let preview = drag.preview_rect(scale);
                let left = preview.x * scale - FRAME_PAD;
                let top = preview.y * scale - FRAME_PAD;
                let width = (preview.w * scale + FRAME_PAD * 2.).max(12.);
                let height = (preview.h * scale + FRAME_PAD * 2.).max(12.);
                let active_grip = match drag.mode {
                    DragMode::Resize(grip) => Some(grip),
                    DragMode::Move => None,
                };
                overlays.push(
                    div()
                        .debug_selector(|| "word-drop-cap-drag-preview".into())
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .h(px(height))
                        .border_1()
                        .border_color(accent)
                        .bg(accent.alpha(0.06))
                        .into_any_element(),
                );
                for (grip, _, _) in HANDLES {
                    let center = point(
                        px(left + width * (grip[0] as f32 + 1.) * 0.5),
                        px(top + height * (grip[1] as f32 + 1.) * 0.5),
                    );
                    overlays.push(
                        resize_handle(center, accent, active_grip == Some(grip)).into_any_element(),
                    );
                }
            }
            return overlays;
        }

        let sel = &self.session.sel.drag.end;
        let Some(sheet) = layout.pages.get(page) else {
            return overlays;
        };
        let Some(cap) = find_drop_cap(&sheet.items, page, sel.story, &sel.path) else {
            return overlays;
        };

        let left = cap.rect.x * scale - FRAME_PAD;
        let top = cap.rect.y * scale - FRAME_PAD;
        let width = (cap.rect.w * scale + FRAME_PAD * 2.).max(12.);
        let height = (cap.rect.h * scale + FRAME_PAD * 2.).max(12.);
        let rev = self.session.rev();
        let active_mode = self.drop_cap_drag.as_ref().map(|drag| drag.mode);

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
                .cursor(CursorStyle::OpenHand)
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
        let moving = active_mode == Some(DragMode::Move);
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

impl Editor {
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
        tab.drop_cap_drag = Some(DropCapDrag {
            mode,
            source,
            revision,
            start,
            pointer: start,
            moved: false,
        });
        w.focus(&self.focus, cx);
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
        let Some(mut drag) = tab.drop_cap_drag.take() else {
            return;
        };
        drag.pointer = event.position;
        cx.notify();
        cx.stop_propagation();
        if !drag.moved || drag.revision != tab.session.rev() {
            return;
        }
        let scale = tab.stack.scale;
        let layout = tab.session.layout();
        let (dx, dy) = drag.delta_pt(scale);

        match drag.mode {
            DragMode::Move => {
                if let Some((target_page, target_pos, _)) =
                    drag.target_paragraph(tab, &layout, event.position)
                {
                    tab.session.page_hint = target_page;
                    self.run_word("dropCap.move", json!({ "to": target_pos }), w, cx);
                    return;
                }
                let new_left = drag.source.rect.x + dx;
                let into_margin = if drag.source.margin {
                    new_left + drag.source.rect.w <= drag.source.text_left + 8.
                } else {
                    new_left < drag.source.text_left - 8.
                };
                if into_margin {
                    let raw = (drag.source.text_left - (new_left + drag.source.rect.w)).max(0.);
                    let distance =
                        if raw < 3. { 0. } else { raw.round() }.clamp(0., MAX_DROP_CAP_DISTANCE);
                    self.run_word(
                        DROP_CAP,
                        json!({"position": "margin", "keep": true, "distance": distance}),
                        w,
                        cx,
                    );
                } else {
                    let distance = if drag.source.margin {
                        0.
                    } else {
                        (drag.source.distance + dx)
                            .clamp(0., MAX_DROP_CAP_DISTANCE)
                            .round()
                    };
                    self.run_word(
                        DROP_CAP,
                        json!({"position": "dropped", "keep": true, "distance": distance}),
                        w,
                        cx,
                    );
                }
            }
            DragMode::Resize([gx, gy]) => {
                let mut params = serde_json::Map::new();
                params.insert("keep".into(), json!(true));
                let mut position = if drag.source.margin {
                    "margin"
                } else {
                    "dropped"
                };
                if gy != 0 {
                    let new_h =
                        (drag.source.rect.h + dy * f32::from(gy)).max(drag.source.line_height);
                    let lines = (new_h / drag.source.line_height).round().clamp(1., 10.) as u8;
                    params.insert("lines".into(), json!(lines));
                }
                if gx != 0 {
                    let mut distance = drag.source.distance;
                    if drag.source.margin {
                        let next = distance - dx * f32::from(gx);
                        if gx > 0 && next < -drag.source.rect.w * 0.4 {
                            position = "dropped";
                            distance = 0.;
                        } else {
                            distance = next.clamp(0., MAX_DROP_CAP_DISTANCE).round();
                        }
                    } else {
                        let next = distance + dx * f32::from(gx);
                        if gx < 0 && dx < -drag.source.rect.w * 0.4 {
                            position = "margin";
                            distance = 0.;
                        } else {
                            distance = next.clamp(0., MAX_DROP_CAP_DISTANCE).round();
                        }
                    }
                    params.insert("distance".into(), json!(distance));
                }
                params.insert("position".into(), json!(position));
                self.run_word(DROP_CAP, serde_json::Value::Object(params), w, cx);
            }
        }
    }
}

pub(in crate::word) fn track(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::finish_drop_cap_drag))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::finish_drop_cap_drag))
        .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
            let Some(tab) = editor.word_mut() else { return };
            let Some(mut drag) = tab.drop_cap_drag.take() else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                drag.pointer = event.position;
                drag.moved |= (event.position - drag.start).magnitude() >= MOVE_THRESHOLD;
                tab.drop_cap_drag = Some(drag);
                cx.stop_propagation();
            }
            cx.notify();
        }))
}
