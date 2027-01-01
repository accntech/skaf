//! Shared dialog surfaces and optional title-bar dragging.
use super::*;
use gpui_base::ElementExt as _;
use gpui_component::{
    WindowExt as _,
    dialog::{Dialog, DialogEntrance},
};
use std::{cell::Cell, rc::Rc};

pub const WIDTH: Pixels = px(576.);
pub const PADDING: Pixels = px(16.);

pub fn card(id: &'static str, label: impl Into<SharedString>, c: Colors) -> Stateful<Div> {
    frame(id, c)
        .role(Role::Dialog)
        .aria_label(label)
        .tab_stop(false)
}

fn frame(id: &'static str, c: Colors) -> Stateful<Div> {
    col()
        .id(id)
        .debug_selector(move || id.to_owned())
        .occlude()
        .relative()
        .squircle_frame(surface::DIALOG, c.bg, c.line)
        .shadow_lg()
}

/// A centered form with the same frame, title and footer as workspace dialogs.
pub fn form(
    dialog: Dialog,
    id: &'static str,
    label: impl Into<SharedString>,
    body: impl IntoElement,
    primary: Button,
    c: Colors,
) -> Dialog {
    let label = label.into();
    let viewport = col()
        .id("body")
        .min_h_0()
        .px(PADDING)
        .pt(px(8.))
        .pb(PADDING)
        .overflow_y_scroll()
        .child(body);
    let actions = footer(c, PADDING, false)
        .relative()
        .justify_end()
        .child(
            action_button(format!("{id}-cancel"), "Cancel", |_, w, cx| {
                w.close_dialog(cx)
            })
            .outline()
            .labeled("", "Cancel"),
        )
        .child(primary);
    let card = frame(id, c)
        .child(title(label.clone()).flex_none().px(PADDING).pt(PADDING))
        .child(smooth_scroll(viewport))
        .child(actions);
    dialog
        .centered()
        .entrance(DialogEntrance::FadeSlide)
        .overlay_closable(false)
        .custom_surface(label, card)
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(16.))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}

pub fn footer(c: Colors, padding: Pixels, short: bool) -> Div {
    row()
        .flex_none()
        .border_t_1()
        .border_color(c.line)
        .flex_wrap()
        .px(padding)
        .py(if short { px(8.) } else { PADDING })
        .gap(px(8.))
        .text_size(px(14.))
}

#[derive(Default)]
struct Drag {
    offset: Cell<Point<Pixels>>,
    capture: Cell<DragCapture>,
    size: Cell<Size<Pixels>>,
}

#[derive(Clone, Copy, Default)]
enum DragCapture {
    #[default]
    Idle,
    Captured(Point<Pixels>),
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
            .cursor(if drag.is_captured() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                drag.capture.set(DragCapture::Captured(event.position));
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
            .when(self.drag.is_captured(), |dialog| {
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
    fn is_captured(&self) -> bool {
        matches!(self.capture.get(), DragCapture::Captured(_))
    }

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
                if let DragCapture::Captured(last) = movement.capture.get() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        movement
                            .offset
                            .set(movement.offset.get() + (event.position - last));
                        movement.capture.set(DragCapture::Captured(event.position));
                        cx.stop_propagation();
                    } else {
                        movement.capture.set(DragCapture::Idle);
                    }
                    window.refresh();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && matches!(drag.capture.take(), DragCapture::Captured(_))
                {
                    cx.stop_propagation();
                    window.refresh();
                }
            });
        },
    )
    .absolute()
}
