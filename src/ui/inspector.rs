//! Controls shared by the text and annotation inspectors.
use super::*;
use gpui_component::{Sizable as _, Size};

pub(crate) fn panel() -> Div {
    col().w_full().gap(px(8.)).px(px(8.)).pb(px(12.))
}

pub(crate) fn strip(c: Colors) -> Div {
    let inset = px(3.);
    row()
        .w_full()
        .p(inset)
        .gap(inset)
        .squircle(ui::surface::CONTROL + inset, c.hover)
}

pub(crate) fn color_picker(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: u32,
    open: bool,
    c: Colors,
    cx: &Context<Editor>,
    toggle: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ui::Control {
    panel_control(id, label, open, c, cx, toggle)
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

#[derive(IntoElement)]
pub(crate) struct NumberControl {
    pub label: &'static str,
    pub unit: &'static str,
    pub field: Entity<InputState>,
    pub invalid: bool,
    pub colors: Colors,
    pub decrease: ui::Control,
    pub increase: ui::Control,
}

impl RenderOnce for NumberControl {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = self.colors;
        let focused = self.field.read(cx).has_selection_focus(w, cx);
        let edge = if self.invalid {
            c.danger
        } else if focused {
            c.ring
        } else {
            c.line
        };
        let width = if focused { px(2.) } else { px(1.) };
        let radius = ui::surface::CONTROL + (width - px(1.));
        row()
            .relative()
            .border_1()
            .h(px(31.))
            .child(self.decrease)
            .child(
                div().w(px(65.)).min_w_0().child(
                    Input::new(&self.field)
                        .appearance(false)
                        .with_size(Size::Small)
                        .aria_label(self.label)
                        .suffix(
                            div()
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(self.unit),
                        ),
                ),
            )
            .child(self.increase)
            .child(ui::surface::outline(radius, width, edge))
    }
}

pub(crate) fn color_swatch(value: u32, c: Colors) -> Div {
    div()
        .flex_none()
        .size(px(13.))
        .rounded_sm()
        .border_1()
        .border_color(c.ring)
        .bg(rgb(value))
}

pub(crate) fn checkbox(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
    change: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ui::Control {
    panel_control(id, label, false, c, cx, change)
        .role(Role::CheckBox)
        .aria_toggled(enabled.into())
        .w_full()
        .h(px(27.))
        .px(px(3.))
        .gap(px(8.))
        .child(toggle_mark(enabled, c))
        .child(label)
}

fn toggle_mark(active: bool, c: Colors) -> Div {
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

pub(crate) fn panel_control(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    c: Colors,
    cx: &Context<Editor>,
    on_press: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ui::Control {
    let on_press = Rc::new(on_press);
    let key_press = on_press.clone();
    let label = label.into();
    ui::control(id, label.clone(), c)
        .h(px(30.))
        .px(px(8.))
        .text_size(px(12.))
        .tooltip(move |_, cx| ui::tooltip(label.clone(), cx))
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

pub(crate) fn overlap_action(
    id: &'static str,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> button::Button {
    ui::action_button(id, "Apply with overlap", listener)
        .primary()
        .tip("Apply even if nearby content is covered")
        .w_full()
        .h(px(32.))
        .px(px(10.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .gap(px(5.))
        .child(ui::icon("check", 15.))
        .child("Apply with overlap")
}
