//! Bind shared controls to PDF commands.
use super::*;

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cmd: Command,
    cx: &Context<Editor>,
) -> Button {
    action_button(
        id,
        label,
        cx.listener(move |this, _, w, cx| {
            cx.stop_propagation();
            this.dispatch(cmd.clone(), w, cx)
        }),
    )
}

pub fn btn(
    id: &'static str,
    symbol: &'static str,
    tip: &'static str,
    cmd: Command,
    cx: &Context<Editor>,
) -> Button {
    button(id, tip, cmd, cx).tool_icon(symbol, tip)
}

pub fn labeled(
    id: &'static str,
    symbol: &str,
    label: &'static str,
    cmd: Command,
    cx: &Context<Editor>,
) -> Button {
    button(id, label, cmd, cx).labeled(symbol, label)
}

pub fn bind(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cmd: Command,
    cx: &Context<Editor>,
) -> Control {
    control(id, label, palette(cx)).on_click(cx.listener(move |this, _, w, cx| {
        cx.stop_propagation();
        this.dispatch(cmd.clone(), w, cx)
    }))
}

pub(crate) fn overlap_action(
    id: &'static str,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    ::ui::action_button(id, "Apply with overlap", listener)
        .primary()
        .tip("Apply even if nearby content is covered")
        .w_full()
        .h(px(32.))
        .px(px(10.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .gap(px(5.))
        .child(::ui::icon("check", 15.))
        .child("Apply with overlap")
}

#[cfg(all(test, debug_assertions))]
mod tests;
