//! Shared dialog surfaces and optional title-bar dragging.
use super::*;
use gpui_base::ElementExt as _;
use std::{cell::Cell, rc::Rc};

pub const WIDTH: Pixels = px(576.);

pub fn card(id: &'static str, label: impl Into<SharedString>, c: Colors) -> Stateful<Div> {
    col()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Dialog)
        .aria_label(label)
        .tab_stop(false)
        .occlude()
        .relative()
        .squircle_frame(surface::DIALOG, c.bg, c.line)
        .shadow_lg()
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(20.))
        .line_height(px(28.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn footer(c: Colors, padding: Pixels, short: bool) -> Div {
    row()
        .flex_none()
        .border_t_1()
        .border_color(c.line)
        .child(surface::footer(c.footer))
        .flex_wrap()
        .px(padding)
        .py(px(if short { 8. } else { 16. }))
        .gap(px(8.))
        .text_size(px(14.))
}

#[derive(Default)]
struct Drag {
    offset: Cell<Point<Pixels>>,
    pointer: Cell<Option<Point<Pixels>>>,
    size: Cell<Size<Pixels>>,
}

/// Optional interactions for a centered dialog. The host still owns its
/// backdrop, focus trap, transitions and command handling.
#[derive(Default)]
pub struct Draggable {
    scroll: ScrollHandle,
    drag: Rc<Drag>,
}

impl Draggable {
    pub fn scroll_handle(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// Also reveal programmatically focused fields, e.g. after clicking Add row.
    pub fn reveal_on_focus<E: ParentElement>(
        &self,
        element: E,
        key: impl Into<ElementId>,
        focus: FocusHandle,
    ) -> E {
        control::reveal_in_viewport(element, key, &self.scroll, focus, false)
    }

    pub fn body(&self, viewport: Stateful<Div>) -> ScrollArea {
        smooth_scroll_with(
            viewport
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll),
            &self.scroll,
        )
    }

    pub fn handle(&self, header: Div) -> Div {
        let drag = self.drag.clone();
        header
            .cursor(if drag.pointer.get().is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                drag.pointer.set(Some(event.position));
                window.prevent_default();
                window.refresh();
                cx.stop_propagation();
            })
    }

    pub fn place(
        &self,
        card: Stateful<Div>,
        viewport: Size<Pixels>,
        rise: Pixels,
    ) -> Stateful<Div> {
        let drag = self.drag.clone();
        let offset = drag.clamped(viewport);
        drag.offset.set(offset);
        card.left(offset.x)
            .top(offset.y + rise)
            .when(self.drag.pointer.get().is_some(), |dialog| {
                dialog.child(track_drag(self.drag.clone()))
            })
            .on_prepaint(move |bounds, window, _| {
                drag.size.set(bounds.size);
                if drag.clamped(viewport) != offset {
                    window.on_next_frame(|window, _| window.refresh());
                }
            })
    }
}

impl Drag {
    fn clamped(&self, viewport: Size<Pixels>) -> Point<Pixels> {
        let size = self.size.get();
        let limit = |space: Pixels| (space * 0.5 - px(8.)).max(px(0.));
        let x = limit(viewport.width - size.width);
        let y = limit(viewport.height - size.height);
        let offset = self.offset.get();
        point(offset.x.clamp(-x, x), offset.y.clamp(-y, y))
    }
}

// The pointer can leave the header (or the whole dialog) during a drag.
fn track_drag(drag: Rc<Drag>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let movement = drag.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if let Some(last) = movement.pointer.get() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        movement
                            .offset
                            .set(movement.offset.get() + (event.position - last));
                        movement.pointer.set(Some(event.position));
                        cx.stop_propagation();
                    } else {
                        movement.pointer.set(None);
                    }
                    window.refresh();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && drag.pointer.take().is_some()
                {
                    cx.stop_propagation();
                    window.refresh();
                }
            });
        },
    )
    .absolute()
}
