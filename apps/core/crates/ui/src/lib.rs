//! Shared GPUI controls and styling for Skaf desktop editors.
//!
//! Register [`SolarIcons`] with the application and call [`init`] once
//! before creating views. Use [`theme::set_theme`] to install the window palette.
//! Controls accept listeners so each editor owns its commands and state.
#![forbid(unsafe_code)]

mod backdrop;
mod button;
mod checkbox;
pub mod choice;
pub mod chrome;
mod collapsible;
pub mod color;
mod combo;
mod control;
pub mod dialog;
mod field;
pub mod home;
mod icons;
pub mod inspector;
pub mod motion;
mod number;
mod page_wheel;
mod raster;
mod scroll;
pub mod surface;
pub mod tabs;
pub mod theme;

use gpui::{prelude::*, *};
use std::sync::{Arc, LazyLock};
use surface::SurfaceExt as _;

pub use backdrop::dialog_backdrop;
pub use button::{Button, action_button, tooltip};
pub use checkbox::Checkbox;
pub use collapsible::{Collapsible, collapsible};
pub use combo::ComboControl;
pub use control::{Control, control, reveal_focused};
pub use field::{
    FIELD_GUTTER, SEARCH_TEXT_SIZE, compact_field, digits_only, field, grid_field, input_height,
    numeric_input,
};
pub use gpui_component::{
    Root,
    input::{Input, InputState},
};
pub use icons::{RECTANGLE_TOOL, SolarIcons};
pub use number::NumberControl;
pub use page_wheel::PageWheel;
pub use raster::{raster, raster_bgra};
pub use scroll::{ScrollArea, ScrollMotion, smooth_scroll, smooth_scroll_with};
pub use theme::{Colors, palette};

pub const TOOL_ICON_SIZE: f32 = 17.;
pub const TOUCH_TARGET: f32 = 44.;

pub fn init(cx: &mut App) {
    theme::register_fonts(cx);
    gpui_component::init(cx);
}

pub fn icon(name: &str, size: f32) -> gpui_component::Icon {
    gpui_component::Icon::default()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
}

// The Solar paths occupy different fractions of their 24-unit view boxes.
// Keep the visible marks around 12–13 points inside the same 32-point targets.
pub fn formatting_icon(symbol: &str) -> gpui_component::Icon {
    let size = match symbol {
        "text-align-start"
        | "text-align-center"
        | "text-align-end"
        | "text-align-justify"
        | "list"
        | "list-ordered"
        | "sheet-indent-increase"
        | "sheet-indent-decrease" => 20.,
        "bold" | "italic" | "underline" | "strikethrough" | "line-spacing" | "list-multilevel" => {
            15.
        }
        _ => TOOL_ICON_SIZE,
    };
    icon(symbol, size)
}

pub fn move_handle(moving: bool) -> gpui_component::Icon {
    let blue = Hsla::from(rgb(0x1564d2));
    let (fill, ink) = if moving {
        (blue, white())
    } else {
        (white(), blue)
    };
    icon("move", 14.).rounded_full().bg(fill).text_color(ink)
}

pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub fn col() -> Div {
    div().flex().flex_col()
}

pub fn spacer() -> Div {
    div().flex_1()
}

pub fn brand_icon(size: f32) -> Img {
    static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/skaf.png"
            ))
            .to_vec(),
        ))
    });
    img(Arc::clone(&ICON)).size(px(size)).flex_none()
}

pub fn rule(c: Colors) -> Div {
    div().w(px(1.)).h(px(19.)).flex_none().mx(px(6.)).bg(c.line)
}

pub fn active(btn: Control, selected: bool, c: Colors) -> Control {
    btn.without_pressed_fill().when(selected, |b| {
        b.surface(c.tint, None)
            .text_color(c.accent)
            .aria_selected(true)
    })
}
