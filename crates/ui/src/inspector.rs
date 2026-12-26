//! Layout and controls for editor side panels.
use super::*;
use std::rc::Rc;

pub fn panel() -> Div {
    col().w_full().gap(px(8.)).px(px(8.)).pb(px(12.))
}

pub fn strip(c: Colors) -> Div {
    let inset = px(3.);
    row()
        .w_full()
        .p(inset)
        .gap(inset)
        .squircle(surface::CONTROL + inset, c.hover)
}

pub fn color_picker<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: u32,
    open: bool,
    c: Colors,
    cx: &Context<V>,
    toggle: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Control {
    panel_control(id, label, open, c, cx, toggle)
        .without_pressed_fill()
        .flex_1()
        .min_w_0()
        .h(px(31.))
        .px(px(6.))
        .gap(px(4.))
        .justify_between()
        .aria_expanded(open)
        .surface(if open { c.hover } else { c.bg }, Some(c.line))
        .child(color_swatch(value, c).flex_1().h(px(15.)).min_w(px(20.)))
        .child(icon("chevron-down", 12.).text_color(c.muted))
}

pub fn color_swatch(value: u32, _c: Colors) -> Div {
    palette_swatch(rgb(value), px(13.), false)
}

/// The swatch owns the selection mark. Its button owns keyboard focus and hover.
pub fn palette_swatch(color: Rgba, size: Pixels, selected: bool) -> Div {
    row()
        .flex_none()
        .justify_center()
        .size(size)
        .squircle_frame(size * 0.2, color, rgba(0x80808055))
        .when(selected, |sample| {
            let mark = if theme::contrast_ratio(color, rgb(0)) >= 4.5 {
                rgb(0)
            } else {
                rgb(0xffffff)
            };
            sample.child(icon("check", f32::from(size) * 0.8).text_color(mark))
        })
}

pub fn hex_prefix(color: Option<Rgba>, c: Colors) -> Div {
    row()
        .gap(px(7.))
        .text_size(px(12.))
        .text_color(c.muted)
        .child(palette_swatch(
            color.unwrap_or_else(|| rgba(0)),
            px(16.),
            false,
        ))
        .child("Hex")
}

pub fn checkbox<V: 'static>(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    c: Colors,
    cx: &Context<V>,
    change: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Control {
    panel_control(id, label, false, c, cx, change)
        .without_pressed_fill()
        .role(Role::CheckBox)
        .aria_toggled(enabled.into())
        .w_full()
        .h(px(27.))
        .px(px(3.))
        .gap(px(8.))
        .child(toggle_mark(enabled, c))
        .child(label)
}

pub fn toggle_mark(active: bool, c: Colors) -> Div {
    div()
        .size(px(13.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if active { c.primary } else { c.muted })
        .rounded_sm()
        .when(active, |marker| {
            marker
                .bg(c.primary)
                .child(icon("check", 10.).text_color(c.bg))
        })
}

pub fn panel_control<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    c: Colors,
    cx: &Context<V>,
    on_press: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Control {
    let on_press = Rc::new(on_press);
    let key_press = on_press.clone();
    let label = label.into();
    control(id, label.clone(), c)
        .h(px(30.))
        .px(px(8.))
        .text_size(px(12.))
        .tooltip(move |_, cx| tooltip(label.clone(), cx))
        .surface(if selected { c.tint } else { rgba(0) }, None)
        .on_click(cx.listener(move |this, _, w, cx| on_press(this, w, cx)))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                key_press(this, w, cx);
                w.prevent_default();
                cx.stop_propagation();
            }
        }))
}
