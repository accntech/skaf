use super::*;
use crate::ui::{action_button, labeled, spacer};
use ::ui::inspector::{self, panel_control};

impl Editor {
    pub(crate) fn underline_picker(
        &self,
        id: &'static str,
        selected: bool,
        cx: &Context<Self>,
    ) -> Div {
        underline::picker(
            underline::Trigger::Tool {
                id,
                action: || Command::Mode(Tool::Underline),
                selected,
                show_label: false,
            },
            self.markup.underline_style(),
            cx,
            |e, style, w, cx| {
                e.dispatch(Command::Mode(Tool::Underline), w, cx);
                if e.tool == Tool::Underline && e.dialog.is_none() {
                    e.change_markup(|a| a.underline = style, w, cx);
                }
            },
        )
    }

    pub(crate) fn markup_tool_strip(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let tool = self.tool;
        inspector::strip(c).children(TOOLS.into_iter().chain([(Tool::QrCode, "QR code")]).map(
            |(t, name)| {
                panel_control(
                    ("markup-tool", t as usize),
                    name,
                    tool == t,
                    c,
                    cx,
                    move |e, w, cx| e.dispatch(Command::Mode(t), w, cx),
                )
                .without_pressed_fill()
                .aria_toggled((tool == t).into())
                .flex_1()
                .min_w_0()
                .px_0()
                .h(px(32.))
                .justify_center()
                .child(icon(t.icon(), 16.))
            },
        ))
    }

    pub(crate) fn qr_panel(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let hint = "Click the page to add a QR code, or click a code to edit its text or URL. Press Enter to save or Escape to cancel.";
        let content = col().gap(px(6.)).child(
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(c.muted)
                .child(hint),
        );
        crate::ui::section_list()
            .text_size(px(13.))
            .child(div().px(px(6.)).child(self.markup_tool_strip(cx)))
            .child(self.pdf_group("pdf-qr-content", "QR code", content, cx))
            .when(self.content.is_editing(), |p| {
                p.child(self.content_panel(cx))
            })
            .when(self.comment.is_none(), |p| {
                p.child(
                    self.pdf_group(
                        "pdf-qr-actions",
                        "Quick actions",
                        col().child(
                            labeled(
                                "qr-png",
                                "download",
                                "Create PNG…",
                                Command::Ask(Form::QrCode),
                                cx,
                            )
                            .outline(),
                        ),
                        cx,
                    ),
                )
            })
    }

    pub(crate) fn markup_panel(&self, cx: &Context<Self>) -> Div {
        let Some(i) = &self.markup.inspector else {
            return div();
        };
        let c = self.colors();
        let tool = i.tool;
        let existing = i.target.is_some();
        let title = TOOLS
            .iter()
            .find(|(t, _)| *t == tool)
            .map_or("Markup", |(_, s)| *s);
        let hint = match tool {
            Tool::Highlight => "Drag across text to highlight it.",
            Tool::Underline => "Drag across text to underline it.",
            Tool::Pen => "Drag to draw. Use Select (V) to move, resize or rotate a stroke.",
            Tool::Box => {
                "Drag to draw. Use Select (V) to round corners, resize or rotate. Rectangles don’t redact text."
            }
            Tool::Sign => {
                "Draw your signature on the page. It’s an editable mark and doesn’t verify your identity."
            }
            _ => "Click the page and type. Press Enter to add the note or Escape to cancel.",
        };
        let mut panel = crate::ui::section_list().text_size(px(13.));
        if !existing {
            panel = panel.child(div().px(px(6.)).child(self.markup_tool_strip(cx)));
        }
        panel = panel.child(
            row()
                .gap(px(7.))
                .px(px(6.))
                .h(px(38.))
                .child(i.mark_preview())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(spacer())
                .when_some(i.target.as_ref(), |r, t| {
                    r.child(
                        div()
                            .text_color(c.muted)
                            .text_size(px(12.))
                            .child(format!("Page {}", t.page + 1)),
                    )
                })
                .when(!existing, |r| {
                    r.child(
                        action_button(
                            "reset-mark",
                            "Reset tool settings",
                            cx.listener(move |s, _, w, cx| {
                                s.change_markup(|a| *a = Appearance::initial(tool), w, cx);
                            }),
                        )
                        .tip("Reset tool settings")
                        .size(px(32.))
                        .child(icon("rotate-ccw", 15.)),
                    )
                }),
        );
        if tool == Tool::Note {
            panel = panel
                .child(self.pdf_group(
                    "pdf-note-appearance",
                    "Icon and appearance",
                    i.note_controls(c, cx),
                    cx,
                ))
                .child(self.pdf_group("pdf-note-printing", "Printing", i.note_printing(c, cx), cx));
        } else {
            let mut appearance = col().gap(px(6.));
            if tool == Tool::Underline {
                appearance =
                    appearance.child(row().justify_between().gap(px(6.)).child("Style").child(
                        underline::picker(
                            underline::Trigger::Inspector,
                            i.current.underline,
                            cx,
                            |e, style, w, cx| {
                                if e.markup
                                    .inspector
                                    .as_ref()
                                    .is_some_and(|i| i.tool == Tool::Underline)
                                {
                                    e.change_markup(|a| a.underline = style, w, cx);
                                    w.focus(&e.focus, cx);
                                }
                            },
                        ),
                    ));
            }
            appearance = appearance.child(
                row()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(c.muted).child("Color"))
                    .child(i.ink_picker(c, cx)),
            );
            if tool == Tool::Highlight {
                appearance = appearance
                    .child(i.highlight_colors(c, cx))
                    .when(i.open_colors == Some(Property::Color), |p| {
                        p.child(i.hex_field(Property::Color, c, cx))
                    });
            } else if i.open_colors == Some(Property::Color) {
                appearance = appearance.child(i.color_palette(Property::Color, c, cx));
            }
            appearance = appearance
                .when(tool.has_stroke(), |p| {
                    p.child(i.number_row(Property::Width, cx))
                })
                .child(i.number_row(Property::Opacity, cx));
            let section_id = match tool {
                Tool::Highlight => "pdf-highlight-appearance",
                Tool::Underline => "pdf-underline-appearance",
                Tool::Box => "pdf-rectangle-stroke",
                Tool::Sign => "pdf-signature-stroke",
                _ => "pdf-ink-stroke",
            };
            panel = panel.child(self.pdf_group(
                section_id,
                if tool.has_stroke() {
                    "Stroke"
                } else {
                    "Appearance"
                },
                appearance,
                cx,
            ));
            if tool == Tool::Box {
                let fill = col()
                    .gap(px(6.))
                    .child(i.fill_picker(c, cx))
                    .when(i.open_colors == Some(Property::Fill), |p| {
                        p.child(i.color_palette(Property::Fill, c, cx))
                    })
                    .when(i.current.style.fill.is_some(), |p| {
                        p.child(i.number_row(Property::FillOpacity, cx))
                    });
                panel = panel.child(self.pdf_group("pdf-rectangle-fill", "Fill", fill, cx));
                if !existing
                    || self
                        .markup
                        .size_fields()
                        .is_some_and(|s| s.frame.rectangle.is_some())
                {
                    panel = panel.child(self.pdf_group(
                        "pdf-rectangle-corners",
                        "Corners",
                        i.corner_controls(c, cx),
                        cx,
                    ));
                }
            }
            if let Some(size) = self.markup.size_fields() {
                panel = panel.child(self.pdf_group(
                    "pdf-markup-size",
                    "Size",
                    size.controls(c, cx),
                    cx,
                ));
            }
        }
        if !existing {
            let actions = col()
                .gap(px(6.))
                .when(tool == Tool::Sign, |p| {
                    p.child(
                        labeled(
                            "markup-flat",
                            "layers-2",
                            "Save flattened copy…",
                            Command::StaticCopy,
                            cx,
                        )
                        .outline()
                        .text_size(px(12.)),
                    )
                })
                .child(
                    labeled(
                        "markup-comments",
                        "message-square",
                        "Edit comments",
                        Command::TogglePanel(Panel::Comments),
                        cx,
                    )
                    .outline(),
                );
            panel = panel
                .child(
                    div()
                        .px(px(6.))
                        .py(px(8.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .child(hint),
                )
                .child(self.pdf_group("pdf-markup-actions", "Quick actions", actions, cx));
        }
        panel
    }
}

impl Inspector {
    fn mark_preview(&self) -> Div {
        if self.tool == Tool::Note {
            return self.note_preview();
        }
        let style = &self.current.style;
        let ink = rgb(color_number(style.color)).alpha(style.opacity as f32);
        let paper = row()
            .flex_none()
            .w(px(30.))
            .h(px(22.))
            .justify_center()
            .rounded(px(4.))
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000014));
        match self.tool {
            Tool::Box => {
                let mut style = style.clone();
                style.width = style.width.clamp(1., 4.);
                let mut corners = self.current.corners;
                if self.target.is_some() {
                    let fraction = corners.radius / self.radius_limit().max(f64::EPSILON);
                    corners.radius = fraction.min(1.) * (16. - style.width) * 0.5;
                }
                paper.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |b, _, w, _| {
                            let half = style.width / 2.;
                            let shape = BoxFrame::from_rect([half, half, 23. - half, 16. - half]);
                            corners.paint(shape, &style, b.origin, 1., w);
                        },
                    )
                    .w(px(23.))
                    .h(px(16.)),
                )
            }
            Tool::Underline => paper.child(
                col()
                    .items_center()
                    .text_color(ink)
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(13.))
                            .text_color(rgb(0x171717))
                            .child("Aa"),
                    )
                    .child(underline::sample(
                        self.current.underline,
                        20.,
                        style.width.clamp(0.75, 2.) as f32,
                    )),
            ),
            Tool::Highlight => self.highlight_preview(),
            _ => paper.child(
                div()
                    .bg(ink)
                    .w(px(22.))
                    .h(px(style.width.clamp(0.5, 14.) as f32))
                    .rounded_full(),
            ),
        }
    }

    fn highlight_preview(&self) -> Div {
        // Composite on white paper so the preview stays the same in both themes.
        let style = &self.current.style;
        let paper = style
            .color
            .map(|channel| 1. - (1. - channel) * style.opacity);
        let [r, g, b] = paper;
        let text = if 0.299 * r + 0.587 * g + 0.114 * b > 0.55 {
            0x171717
        } else {
            0xffffff
        };
        row()
            .flex_none()
            .w(px(30.))
            .h(px(22.))
            .justify_center()
            .rounded(px(4.))
            .bg(rgb(color_number(paper)))
            .border_1()
            .border_color(rgba(0x00000014))
            .text_color(rgb(text))
            .text_size(px(13.))
            .line_height(px(18.))
            .font_weight(FontWeight::MEDIUM)
            .child("Aa")
    }

    pub(super) fn presets(&self, fill: bool) -> [(u32, &'static str); 6] {
        let bright = fill || self.tool == Tool::Highlight;
        let first = 0xfff000;
        if bright {
            [
                (first, "Yellow"),
                (0x80e7a3, "Green"),
                (0x75d8ff, "Blue"),
                (0xffa8cf, "Pink"),
                (0xffb65c, "Orange"),
                (0xc6a4ff, "Purple"),
            ]
        } else {
            [
                (0x171717, "Black"),
                (
                    if self.tool == Tool::Underline {
                        0x0078d6
                    } else {
                        0x1a40cc
                    },
                    "Blue",
                ),
                (0xd73a49, "Red"),
                (0x198754, "Green"),
                (0xe57816, "Orange"),
                (0x8544c9, "Purple"),
            ]
        }
    }

    fn highlight_colors(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let current = color_number(self.current.style.color);
        inspector::strip(c).children(self.presets(false).map(|(color, name)| {
            let selected = color == current;
            panel_control(
                ("color-preset", color as usize),
                name,
                false,
                c,
                cx,
                move |s, w, cx| {
                    s.change_markup(|a| a.style.color = color_channels(color), w, cx);
                },
            )
            .without_pressed_fill()
            .aria_toggled(selected.into())
            .flex_1()
            .min_w_0()
            .px_0()
            .h(px(32.))
            .justify_center()
            .child(inspector::palette_swatch(rgb(color), px(22.), selected))
        }))
    }
}
