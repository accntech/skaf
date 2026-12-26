//! Shared single-value menu surfaces for pickers that own their input and scrolling.
use gpui::{prelude::*, *};
use gpui_component::{Icon, IconName, Sizable as _, menu::MenuSurfaces};

pub const INSET: Pixels = px(4.);
pub const GAP: Pixels = px(2.);
pub const ROW_HEIGHT: Pixels = px(26.);
pub const TRIGGER_PADDING: Pixels = px(8.);
pub const OFFSET: Pixels = px(4.);

pub fn panel(cx: &App) -> Div {
    crate::col()
        .relative()
        .p(INSET)
        .text_size(px(13.))
        .text_color(crate::palette(cx).fg)
        .child((cx.global::<MenuSurfaces>().panel)(cx, true))
}

/// The one-pixel border on buttons and controls makes the total label inset
/// 4 px of panel padding + 1 px of border + 4 px of row padding.
pub fn option<T: Styled + ParentElement + FluentBuilder>(row: T, selected: bool, cx: &App) -> T {
    row.w_full()
        .min_h(ROW_HEIGHT)
        .px(TRIGGER_PADDING - INSET)
        .gap(px(4.))
        .text_size(px(13.))
        .when(selected, |row| {
            row.child((cx.global::<MenuSurfaces>().current)(cx))
        })
}

pub fn check(selected: bool) -> Icon {
    Icon::new(IconName::Check)
        .xsmall()
        .flex_none()
        .when(!selected, |icon| icon.invisible())
}
