//! Text editing and point editing actions in the Shape Format inspector.
use super::*;
use skaf_docs::doc::props::{TextVert, VAlign};

impl WordTab {
    pub(in crate::word) fn shape_text_header<Editor: crate::Host>(
        &self,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        row()
            .flex_none()
            .mx(px(14.))
            .pb(px(6.))
            .gap(px(7.))
            .text_size(px(13.))
            .child(icon("text-cursor-input", 16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("Editing shape text"),
            )
            .child(
                action_button(
                    "word-select-shape",
                    "Done editing shape text",
                    cx.listener(|editor, _, w, cx| {
                        w.focus(editor.focus(), cx);
                        editor.finish_shape_text(w, cx);
                    }),
                )
                .outline()
                .h(px(32.))
                .px(px(12.))
                .debug_selector(|| "word-select-shape".into())
                .tip("Finish editing text and select the shape")
                .text_color(c.fg)
                .child("Done"),
            )
    }

    pub(in crate::word) fn shape_text_controls<Editor: crate::Host>(
        &self,
        editor: &Editor,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Option<Div> {
        let object @ InlineObject::Shape { story, .. } = self.selected_shape()? else {
            return None;
        };
        if !skaf_docs::placement::shape_has_interior(object) {
            return None;
        }
        let mut body = col().gap(px(6.)).text_size(px(12.));
        if let Some(part) = story.and_then(|id| self.session.doc.parts.get(&id)) {
            let direction = part.body.vert;
            let directions = [
                (TextVert::Horz, "Horizontal"),
                (TextVert::Vert, "Rotate 90°"),
                (TextVert::VertLeftToRight, "Vertical, left to right"),
                (TextVert::Vert270, "Rotate 270°"),
                (TextVert::Stacked, "Stacked"),
            ];
            let current = directions.iter().find(|(value, _)| *value == direction)?.1;
            let label = |text| div().w(px(80.)).flex_none().text_color(c.muted).child(text);
            body = body
                .child(
                    row().gap(px(4.)).child(label("Direction")).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| "word-shape-direction".into())
                            .child(
                                editor.word_choice(
                                    "word-shape-direction",
                                    "Text direction",
                                    current.into(),
                                    "shape.textDirection",
                                    directions
                                        .into_iter()
                                        .map(|(value, name)| {
                                            (
                                                name.into(),
                                                json!({"dir":value.ooxml()}),
                                                value == direction,
                                            )
                                        })
                                        .collect(),
                                    cx,
                                ),
                            ),
                    ),
                )
                .child(
                    row().gap(px(4.)).child(label("Vertical align")).children(
                        [
                            (VAlign::Top, "Top", "t", "object-align-left"),
                            (VAlign::Center, "Middle", "ctr", "object-align-center"),
                            (VAlign::Bottom, "Bottom", "b", "object-align-right"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (align, name, anchor, symbol))| {
                            let selected = part.body.anchor == align;
                            let help = format!("Align text to {}", name.to_lowercase());
                            action_button(
                                ("shape.alignText", i),
                                help.clone(),
                                cx.listener(move |editor, _, w, cx| {
                                    editor.run_word(
                                        "shape.alignText",
                                        json!({"anchor":anchor}),
                                        w,
                                        cx,
                                    );
                                }),
                            )
                            .debug_selector(move || format!("word-shape.alignText-{i}"))
                            .enabled(self.command_enabled("shape.alignText"))
                            .selected(selected)
                            .tip(help)
                            .min_w_0()
                            .flex_1()
                            .h(px(32.))
                            .child(
                                icon(symbol, ::ui::TOOL_ICON_SIZE)
                                    .rotate(gpui::radians(std::f32::consts::FRAC_PI_2)),
                            )
                            .when(selected, |button| {
                                button.child(::ui::surface::outline(
                                    ::ui::surface::CONTROL,
                                    px(1.),
                                    c.fg,
                                ))
                            })
                        }),
                    ),
                );
        }
        if !self.editing_shape_text() {
            let (label, command) = if story.is_some() {
                ("Edit text", "select.shapeText")
            } else {
                ("Add text", "shape.editText")
            };
            body = body.child(
                action_button(
                    "word-edit-shape-text",
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        editor.run_word(command, json!({}), w, cx);
                    }),
                )
                .enabled(self.command_enabled(command))
                .outline()
                .debug_selector(|| "word-edit-shape-text".into())
                .labeled("text-cursor-input", label),
            );
        }
        Some(body)
    }

    pub(in crate::word) fn shape_points_action<Editor: crate::Host>(
        &self,
        cx: &Context<Editor>,
    ) -> Option<::ui::Button> {
        if !self.command_enabled(skaf_docs::placement::points::MOVE) {
            return None;
        }
        let label = if matches!(self.shapes.mode, Mode::Points(_)) {
            "Done editing points"
        } else {
            "Edit points"
        };
        Some(
            action_button(
                "word-edit-freeform-points",
                label,
                cx.listener(|editor, _, w, cx| editor.toggle_shape_points(w, cx)),
            )
            .debug_selector(|| "word-edit-freeform-points".into())
            .outline()
            .h(px(32.))
            .child(label),
        )
    }
}
