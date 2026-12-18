use super::*;
use gpui_component::{Sizable as _, Size};
use ui::{
    NumberControl, NumberStyle,
    inspector::{color_swatch, panel_control},
};

const COLORS: [(u32, &str); 6] = [
    (0x171717, "Black"),
    (0xffd100, "Yellow"),
    (0x58df85, "Green"),
    (0x68c4ff, "Blue"),
    (0xff83b0, "Pink"),
    (0xb18aff, "Purple"),
];

#[derive(Clone, Copy)]
pub(super) enum Number<'a> {
    IconSize(&'a SizeFields),
    Style(Property),
}

impl Inspector {
    pub(super) fn number_control(
        &self,
        number: Number<'_>,
        c: Colors,
        cx: &Context<Editor>,
    ) -> NumberControl {
        let tool = self.tool;
        let (property, field, invalid, label, unit) = match number {
            Number::IconSize(size) => (
                None,
                size.inputs[0].clone(),
                size.requested(cx).is_none(),
                "Icon size in points",
                "pt",
            ),
            Number::Style(prop) => {
                let field = self.fields[&prop].clone();
                let invalid = prop
                    .parse(&field.read(cx).value(), &mut self.current.clone(), tool)
                    .is_none();
                let (label, unit) = match prop {
                    Property::Width => ("Stroke width", "pt"),
                    Property::Radius => ("Corner radius", "pt"),
                    Property::FillOpacity => ("Fill opacity", "%"),
                    _ if self.tool == Tool::Box => ("Stroke opacity", "%"),
                    _ => ("Opacity", "%"),
                };
                (Some(prop), field, invalid, label, unit)
            }
        };
        let step = |up: bool| {
            let (id, verb, symbol, sign) = if up {
                ("step-up", "Increase", "plus", 1.)
            } else {
                ("step-down", "Decrease", "minus", -1.)
            };
            let name = if property.is_none() {
                format!("{verb} icon size by 1 point")
            } else {
                format!("{verb} {}", label.to_lowercase())
            };
            panel_control(
                (id, property.map_or(0, |p| p as usize + 1)),
                name.clone(),
                false,
                c,
                cx,
                move |s, w, cx| {
                    if let Some(prop) = property {
                        s.change_markup(
                            |a| {
                                let (min, max, delta) = prop.bounds(tool);
                                let next = (prop.number(a) + sign * delta).clamp(min, max);
                                prop.parse(&next.to_string(), a, tool);
                            },
                            w,
                            cx,
                        );
                    } else {
                        s.finish_pending_markup(w, cx);
                        if let Some(size) = s.markup.size_fields() {
                            size.step_icon(sign, w, cx);
                            s.finish_markup_size(w, cx);
                        }
                    }
                },
            )
            .capture_key_down(|event: &KeyDownEvent, w, cx| {
                if event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            })
            .debug_selector(|| name)
            .w(px(22.))
            .px_0()
            .justify_center()
            .child(icon(symbol, 12.))
        };
        NumberControl {
            field,
            invalid,
            label,
            style: NumberStyle::Measurement(unit),
            colors: c,
            decrease: step(false),
            increase: step(true),
        }
    }

    pub(super) fn number_row(&self, prop: Property, c: Colors, cx: &Context<Editor>) -> Div {
        let control = self.number_control(Number::Style(prop), c, cx);
        let label = if prop == Property::Radius {
            "Radius"
        } else if self.tool == Tool::Box && prop == Property::Opacity {
            "Line opacity"
        } else {
            control.label
        };
        row()
            .w_full()
            .justify_between()
            .text_size(px(12.))
            .child(label)
            .child(control)
    }

    fn toggle_colors(prop: Property) -> impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) {
        move |s, w, cx| {
            w.focus(&s.focus, cx);
            if let Some(i) = s.markup.inspector.as_mut() {
                i.open_colors = (i.open_colors != Some(prop)).then_some(prop);
                cx.notify();
            }
        }
    }

    pub(super) fn ink_picker(&self, c: Colors, cx: &Context<Editor>) -> ui::Control {
        let color = self.current.style.color;
        let kind = match self.tool {
            Tool::Note => "Icon color",
            Tool::Highlight => "Highlight color",
            _ => "Stroke color",
        };
        ui::inspector::color_picker(
            "markup-color",
            format!("{kind} {}", hex_value(color)),
            color_number(color),
            self.open_colors == Some(Property::Color),
            c,
            cx,
            Self::toggle_colors(Property::Color),
        )
    }

    pub(super) fn fill_picker(&self, c: Colors, cx: &Context<Editor>) -> ui::Control {
        let open = self.open_colors == Some(Property::Fill);
        let fill = self.current.style.fill;
        let label = match (self.tool, fill) {
            (Tool::Box, Some(v)) => format!("Fill {}", hex_value(v)),
            (Tool::Box, None) => "No fill".into(),
            (_, Some(v)) => format!("Background {}", hex_value(v)),
            (_, None) if self.current.original_background => "Original background".into(),
            (_, None) => "No background".into(),
        };
        panel_control(
            "markup-fill",
            label.clone(),
            open,
            c,
            cx,
            Self::toggle_colors(Property::Fill),
        )
        .without_pressed_fill()
        .aria_expanded(open)
        .surface(if open { c.hover } else { c.bg }, Some(c.line))
        .w_full()
        .gap(px(7.))
        .when_some(fill, |r, v| r.child(color_swatch(color_number(v), c)))
        .when(fill.is_none() && !self.current.original_background, |r| {
            r.child(icon("ban", 14.).text_color(c.muted))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(19.))
                .truncate()
                .child(label),
        )
        .child(icon("chevron-down", 14.).text_color(c.muted))
    }

    pub(super) fn color_palette(&self, prop: Property, c: Colors, cx: &Context<Editor>) -> Div {
        let fill = prop == Property::Fill;
        let tool = self.tool;
        let clear_label = if tool == Tool::Box {
            "No fill"
        } else {
            "No background"
        };
        let colors = if tool == Tool::Note {
            COLORS
        } else {
            self.presets(fill)
        };
        let style = &self.current.style;
        let selected = if fill { style.fill } else { Some(style.color) }.map(color_number);
        let choose = move |value: Option<u32>| {
            move |s: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
                if let Some(i) = s.markup.inspector.as_mut() {
                    i.open_colors = None;
                }
                s.change_markup(
                    |a| {
                        if fill {
                            a.set_fill(tool, value.map(color_channels));
                        } else if let Some(color) = value {
                            a.style.color = color_channels(color);
                        }
                    },
                    w,
                    cx,
                );
            }
        };
        col()
            .w_full()
            .gap(px(6.))
            .p(px(6.))
            .border_1()
            .border_color(c.line)
            .rounded(ui::surface::CONTROL)
            .when(fill, |p| {
                let clear = selected.is_none() && !self.current.original_background;
                p.child(
                    panel_control("clear-fill", clear_label, clear, c, cx, choose(None))
                        .without_pressed_fill()
                        .aria_toggled(clear.into())
                        .gap(px(7.))
                        .w_full()
                        .child(icon("ban", 14.))
                        .child(clear_label),
                )
            })
            .child(
                row()
                    .justify_between()
                    .children(colors.map(|(color, name)| {
                        let active = Some(color) == selected;
                        panel_control(
                            (
                                if fill { "fill-preset" } else { "color-preset" },
                                color as usize,
                            ),
                            name,
                            active,
                            c,
                            cx,
                            choose(Some(color)),
                        )
                        .without_pressed_fill()
                        .aria_toggled(active.into())
                        .px_0()
                        .flex_1()
                        .min_w_0()
                        .h(px(29.))
                        .justify_center()
                        .child(color_swatch(color, c))
                    })),
            )
            .child(self.hex_field(prop, c, cx))
    }

    pub(super) fn hex_field(&self, prop: Property, c: Colors, cx: &Context<Editor>) -> Div {
        let tool = self.tool;
        let fill = prop == Property::Fill;
        let field = &self.fields[&prop];
        let invalid = prop
            .parse(
                &field.read(cx).value(),
                &mut self.current.clone(),
                self.tool,
            )
            .is_none();
        col()
            .w_full()
            .gap(px(6.))
            .child(
                ui::field(field, invalid, |input| {
                    input
                        .with_size(Size::Small)
                        .aria_label(match (tool, fill) {
                            (Tool::Box, true) => "Fill color in hexadecimal",
                            (_, true) => "Background color in hexadecimal",
                            (Tool::Note, false) => "Icon color in hexadecimal",
                            (Tool::Highlight, false) => "Highlight color in hexadecimal",
                            (_, false) => "Stroke color in hexadecimal",
                        })
                        .prefix(div().text_size(px(11.)).text_color(c.muted).child("Hex"))
                })
                .p_0(),
            )
            .when(invalid, |p| {
                p.child(
                    div()
                        .text_size(px(11.))
                        .text_color(c.danger)
                        .child("Enter a color like #175AC7."),
                )
            })
    }
}
