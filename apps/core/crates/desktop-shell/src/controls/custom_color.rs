//! Shared hexadecimal entry and color swatches for the More colors page.
use gpui::{prelude::*, *};
use gpui_component::Sizable as _;
use ui::{Button, InputState, col, color, icon, row};

pub fn back(button: Button, title: &'static str) -> Button {
    button.h(px(28.)).w_full().justify_start().gap(px(6.)).child(icon("chevron-left", 14.)).child(title)
}

pub struct CustomColor<'a> {
    pub input: &'a Entity<InputState>,
    pub label: &'static str,
    pub back: Button,
    pub apply: Button,
}

impl CustomColor<'_> {
    pub fn render(self, body: Div, allowed: impl Fn(u32) -> bool, swatch: impl FnMut(usize, u32) -> Button, cx: &App) -> Div {
        let c = ui::palette(cx);
        let value = color::parse_hex(&self.input.read(cx).value());
        let can_apply = value.is_some_and(allowed);
        let field = ui::field(self.input, !can_apply, |input| {
            ui::input_height(input.small().prefix(ui::inspector::hex_prefix(value.map(rgb), c)).aria_label(self.label), px(34.))
        });
        let apply = self.apply.enabled(can_apply).outline().h(px(34.)).px(px(16.)).child("Apply");
        body.child(back(self.back, "More colors"))
            .child(row().gap(px(4.)).child(field.flex_1()).child(apply))
            .when(!can_apply, |body| {
                body.child(div().text_color(c.danger).text_size(px(12.)).child(if value.is_none() {
                    "Enter a hex color like #175AC7."
                } else {
                    "Choose a color with at least 4.5:1 contrast."
                }))
            })
            .child(palette(swatch))
    }
}

/// Preview a swatch in the hex field without applying it to the document.
pub fn draft_palette(
    input: &Entity<InputState>,
    selected: Option<u32>,
    allowed: impl Fn(u32) -> bool,
) -> Div {
    palette(|index, value| {
        let label = format!("#{value:06X}");
        let hex = label.clone();
        let input = input.clone();
        ui::action_button(("custom-color-swatch", index), label.clone(), move |_, w, cx| {
            input.update(cx, |input, cx| input.set_value(hex.clone(), w, cx));
        })
        .debug_selector(move || format!("custom-color-swatch-{index}"))
        .tip(label)
        .enabled(allowed(value))
        .flex_1()
        .min_w_0()
        .h(px(28.))
        .color_option(rgb(value), px(21.), selected == Some(value))
    })
}

fn palette(mut swatch: impl FnMut(usize, u32) -> Button) -> Div {
    col().children((0..5).map(|shade| {
        row().children((0..10).map(|hue| {
            let color = Rgba::from(Hsla {
                h: hue as f32 / 10.,
                s: 0.82,
                l: 0.85 - shade as f32 * 0.175,
                a: 1.,
            });
            let value = color::color_number([color.r, color.g, color.b].map(f64::from));
            swatch(shade * 10 + hue, value)
        }))
    }))
}
