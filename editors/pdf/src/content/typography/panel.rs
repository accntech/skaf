use super::*;

impl Editor {
    pub(in crate::content) fn text_panel(
        &self,
        panel: Div,
        draft: &TextDraft,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let selection = draft.input.read(cx).selected_range();
        let actual = effective(draft, &selection);
        let inspector = &draft.inspector;
        let style = &draft.style;
        let active_face = actual.resource.as_ref().and_then(|font| {
            inspector
                .page_fonts
                .as_ref()?
                .iter()
                .find(|(name, _)| name == font)
                .map(|(_, display)| display.clone())
        });
        let title = active_face
            .or_else(|| {
                (style.family.is_some()
                    || style.ranges.iter().any(|range| {
                        range.range.contains(&selection.start) && range.family.is_some()
                    }))
                .then(|| actual.face.0.label().to_owned())
            })
            .unwrap_or_else(|| {
                skaf_pdf_engine::strip_subset_tag(&draft.source.base_font).to_owned()
            });
        let inset = px(3.);
        let icon_group = || row().flex_1().min_w_0().gap(inset);
        let formatting_icon = |id, label, symbol: &'static str, pressed, change: FormatChange| {
            panel_control(id, label, pressed, c, cx, move |s, w, cx| {
                s.change_format(change.clone(), None, w, cx)
            })
            .without_pressed_fill()
            .aria_toggled(pressed.into())
            .flex_1()
            .min_w_0()
            .px_0()
            .h(px(30.))
            .justify_center()
            .child(icon(symbol, 16.))
        };
        let stepper = |id, label, symbol, delta| {
            panel_control(id, label, false, c, cx, move |s, w, cx| {
                s.change_format(FormatChange::Step(delta), None, w, cx);
            })
            .capture_key_down(|event: &KeyDownEvent, w, cx| {
                if event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            })
            .w(px(22.))
            .px_0()
            .justify_center()
            .child(icon(symbol, 12.))
        };
        let hints = |value: String| div().text_size(px(12.)).text_color(c.muted).child(value);
        let warning = |value: String| div().text_size(px(12.)).text_color(c.danger).child(value);
        let number = color_number(actual.color);
        let color_label = format!("Text color {}", hex_value(actual.color));
        panel
            .child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .pb(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Format text"),
                    )
                    .child(hints(if selection.is_empty() {
                        if draft.angle().abs() < 0.05 {
                            "Text box".into()
                        } else {
                            format!("Text box · {:.1}°", draft.angle())
                        }
                    } else {
                        "Selected text".into()
                    })),
            )
            .child(self.font_picker(draft, title, cx))
            .when(inspector.loading_face, |p| {
                p.child(hints("Loading font…".into()))
            })
            .when_some(inspector.font_error.clone(), |p, error| {
                p.child(warning(error))
            })
            .child(
                row()
                    .id("text-size-and-color")
                    .debug_selector(|| "text-size-and-color".into())
                    .gap(px(8.))
                    .child(NumberControl {
                        label: "Font size in points",
                        style: NumberStyle::Measurement("pt"),
                        field: inspector.size.clone(),
                        invalid: inspector.size_error,
                        colors: c,
                        decrease: stepper(
                            "content-size-down",
                            "Decrease font size by 1 point",
                            "minus",
                            -1.,
                        ),
                        increase: stepper(
                            "content-size-up",
                            "Increase font size by 1 point",
                            "plus",
                            1.,
                        ),
                    })
                    .child(ui::inspector::color_picker(
                        "text-color-picker",
                        color_label,
                        number,
                        inspector.colors_open,
                        c,
                        cx,
                        Self::toggle_text_colors,
                    )),
            )
            .when(inspector.size_error, |p| {
                p.child(warning(format!(
                    "Enter a size from {SIZE_MIN:.0} to {SIZE_MAX:.0} pt."
                )))
            })
            .when(inspector.colors_open, |p| {
                p.child(self.text_colors(draft, number, cx))
            })
            .child(
                ui::inspector::strip(c)
                    .gap(px(7.))
                    .child(
                        icon_group()
                            .child(formatting_icon(
                                "content-bold",
                                "Bold",
                                "bold",
                                actual.face.1,
                                FormatChange::Bold,
                            ))
                            .child(formatting_icon(
                                "content-italic",
                                "Italic",
                                "italic",
                                actual.face.2,
                                FormatChange::Italic,
                            ))
                            .child(formatting_icon(
                                "content-underline",
                                "Underline",
                                "underline",
                                actual.underlined,
                                FormatChange::Underline,
                            )),
                    )
                    .child(div().flex_none().w(px(1.)).h(px(18.)).bg(c.line))
                    .child(
                        icon_group().children(
                            [
                                (
                                    "align-left",
                                    "Align left",
                                    "text-align-start",
                                    TextAlign::Left,
                                ),
                                (
                                    "align-center",
                                    "Align center",
                                    "text-align-center",
                                    TextAlign::Center,
                                ),
                                (
                                    "align-right",
                                    "Align right",
                                    "text-align-end",
                                    TextAlign::Right,
                                ),
                            ]
                            .map(|(id, label, symbol, align)| {
                                formatting_icon(
                                    id,
                                    label,
                                    symbol,
                                    style.align.unwrap_or(TextAlign::Left) == align,
                                    FormatChange::Align(align),
                                )
                            }),
                        ),
                    ),
            )
            .child(
                col()
                    .pt(px(2.))
                    .child(layout_option(
                        "wrap-to-margin",
                        "Wrap to page margin",
                        style.width.is_some(),
                        FormatChange::Wrap,
                        c,
                        cx,
                    ))
                    .when(draft.index.is_some(), |p| {
                        p.child(layout_option(
                            "auto-reflow",
                            "Automatic reflow",
                            draft.reflow,
                            FormatChange::Reflow,
                            c,
                            cx,
                        ))
                    }),
            )
            .child(hints(
                "Drag the border to move, a circle to resize, or the arrow above to rotate.".into(),
            ))
            .when(draft.show_validation && !draft.moved.is_empty(), |p| {
                let count = draft.moved.len();
                p.child(hints(if count == 1 {
                    "Reflows 1 following text block.".into()
                } else {
                    format!("Reflows {count} following text blocks.")
                }))
            })
            .children(self.text_draft_validation(draft, cx))
    }

    fn text_colors(&self, draft: &TextDraft, current: u32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let inspector = &draft.inspector;
        col()
            .w_full()
            .gap(px(6.))
            .p(px(6.))
            .border_1()
            .border_color(c.line)
            .rounded(ui::surface::CONTROL)
            .child(
                row()
                    .justify_between()
                    .children(PRESETS.map(|(color, name)| {
                        let selected = current == color;
                        panel_control(
                            ("content-swatch", color as usize),
                            name,
                            selected,
                            c,
                            cx,
                            move |s, w, cx| {
                                s.change_format(
                                    FormatChange::Color(color_channels(color)),
                                    None,
                                    w,
                                    cx,
                                );
                            },
                        )
                        .without_pressed_fill()
                        .aria_toggled(selected.into())
                        .px_0()
                        .size(px(29.))
                        .justify_center()
                        .child(color_swatch(color, c))
                    })),
            )
            .child(
                ui::field(&inspector.hex, inspector.hex_error, |input| {
                    input
                        .with_size(Size::Small)
                        .aria_label("Text color in hexadecimal")
                        .prefix(div().text_size(px(11.)).text_color(c.muted).child("Hex"))
                })
                .p_0(),
            )
            .when(inspector.hex_error, |p| {
                p.child(
                    div()
                        .text_size(px(11.))
                        .text_color(c.danger)
                        .child("Enter a color like #175AC7."),
                )
            })
    }
}

fn layout_option(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    change: FormatChange,
    c: Colors,
    cx: &Context<Editor>,
) -> ui::Control {
    checkbox(id, label, enabled, c, cx, move |s, w, cx| {
        s.change_format(change.clone(), None, w, cx);
    })
}
