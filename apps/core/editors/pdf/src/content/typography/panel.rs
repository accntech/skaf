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
                .page_catalog
                .fonts()
                .iter()
                .find(|(name, _)| name == font)
                .map(|(_, display)| display.clone())
        });
        let standard = style.family.is_some()
            || (!selection.is_empty()
                && style
                    .ranges
                    .iter()
                    .any(|range| range.range.contains(&selection.start) && range.family.is_some()));
        let current = if let Some(resource) = &actual.resource {
            FontChoice::Resource(resource.clone())
        } else if standard {
            FontChoice::Standard(actual.face.0)
        } else {
            FontChoice::Original
        };
        let title = active_face
            .or_else(|| standard.then(|| actual.face.0.label().to_owned()))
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
            .h(px(32.))
            .justify_center()
            .child(icon(symbol, 16.))
        };
        let size_field = inspector.size.clone();
        let hints = |value: String| div().text_size(px(12.)).text_color(c.muted).child(value);
        let warning = |value: String| div().text_size(px(12.)).text_color(c.danger).child(value);
        let number = color_number(actual.color);
        let color_label = format!("Text color {}", hex_value(actual.color));
        let status = if selection.is_empty() {
            if draft.angle().abs() < 0.05 {
                "Text box".into()
            } else {
                format!("Text box · {:.1}°", draft.angle())
            }
        } else {
            "Selected text".into()
        };
        // Keep a dismissal gap between the menu trigger and the disclosure button.
        let character = col()
            .pt(px(5.))
            .gap(px(6.))
            .child(self.font_picker(draft, title, &current, cx))
            .when(inspector.face_load.loading(), |p| {
                p.child(hints("Loading font…".into()))
            })
            .when_some(inspector.face_load.error().cloned(), |p, error| {
                p.child(warning(error))
            })
            .child(
                row()
                    .id("text-size-and-color")
                    .debug_selector(|| "text-size-and-color".into())
                    .gap(px(8.))
                    .child(
                        NumberControl::new(&inspector.size, "Font size", "pt")
                            .invalid(inspector.size_error)
                            .selectors("content-size-up", "content-size-down")
                            .button_labels(
                                "Increase font size by 1 point",
                                "Decrease font size by 1 point",
                            )
                            .on_step(cx.listener(move |s, delta: &f64, w, cx| {
                                // While typing, step the draft and preserve the normal
                                // Enter/blur commit boundary and text undo history.
                                if size_field.read(cx).has_selection_focus(w, cx) {
                                    size_field.update(cx, |field, cx| {
                                        let size = field
                                            .value()
                                            .trim()
                                            .parse::<f64>()
                                            .ok()
                                            .filter(|n| (SIZE_MIN..=SIZE_MAX).contains(n))
                                            .unwrap_or(actual.size);
                                        let next = (size + delta).clamp(SIZE_MIN, SIZE_MAX);
                                        field.replace_all(size_value(next), w, cx);
                                    });
                                } else {
                                    s.change_format(FormatChange::Step(*delta), None, w, cx);
                                }
                            }))
                            .build()
                            .p_0()
                            .w(px(110.)),
                    )
                    .child(::ui::inspector::color_picker(
                        "text-color-picker",
                        color_label,
                        number,
                        inspector.open_panel == InspectorPanel::Colors,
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
            .when(inspector.open_panel == InspectorPanel::Colors, |p| {
                p.child(self.text_colors(draft, number, cx))
            })
            .child(
                ::ui::inspector::strip(c).child(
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
                ),
            );
        let paragraph = col()
            .gap(px(6.))
            .child(
                ::ui::inspector::strip(c).child(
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
            .when(
                draft.show_validation && !draft.preview.moved().is_empty(),
                |p| {
                    let count = draft.preview.moved().len();
                    p.child(hints(if count == 1 {
                        "Reflows 1 following text block.".into()
                    } else {
                        format!("Reflows {count} following text blocks.")
                    }))
                },
            );
        panel
            .child(hints(status).px(px(6.)).pb(px(4.)))
            .child(self.pdf_group("pdf-text-character", "Character", character, cx))
            .child(self.pdf_group("pdf-text-paragraph", "Paragraph", paragraph, cx))
            .child(
                col()
                    .px(px(6.))
                    .pt(px(6.))
                    .children(self.text_draft_validation(draft, cx)),
            )
    }

    fn text_colors(&self, draft: &TextDraft, current: u32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let inspector = &draft.inspector;
        let preview = ::ui::color::parse_hex(&inspector.hex.read(cx).value()).map(rgb);
        col()
            .w_full()
            .border_1()
            .border_color(c.line)
            .rounded(::ui::surface::CONTROL)
            .child(
                col()
                    .gap(px(4.))
                    .p(px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.))
                            .child("Text color"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("Preset colors"),
                    )
                    .child(row().children(PRESETS.map(|(color, name)| {
                        let selected = current == color;
                        panel_control(
                            ("content-swatch", color as usize),
                            name,
                            false,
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
                        .flex_1()
                        .min_w_0()
                        .h(px(32.))
                        .justify_center()
                        .child(palette_swatch(
                            rgb(color),
                            px(22.),
                            selected,
                        ))
                    }))),
            )
            .child(
                col()
                    .gap(px(4.))
                    .p(px(8.))
                    .child(
                        ::ui::field(&inspector.hex, inspector.hex_error, |input| {
                            input
                                .with_size(Size::Small)
                                .aria_label("Text color in hexadecimal")
                                .prefix(hex_prefix(preview, c))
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
                    }),
            )
    }
}

fn layout_option(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    change: FormatChange,
    c: Colors,
    cx: &Context<Editor>,
) -> ::ui::Checkbox {
    checkbox(id, label, enabled, c, cx, move |s, w, cx| {
        s.change_format(change.clone(), None, w, cx);
    })
    .h(px(32.))
}
