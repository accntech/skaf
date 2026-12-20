//! Picture adjustments and appearance presets.
use super::*;
use gpui_component::slider::Slider;

type Choice = (String, Value, bool);

fn presets(values: &[(&str, Value)]) -> Vec<Choice> {
    values
        .iter()
        .map(|(label, value)| (label.to_string(), value.clone(), false))
        .collect()
}

fn property(label: &'static str, control: impl IntoElement, c: Colors) -> Div {
    col()
        .gap(px(3.))
        .child(div().text_size(px(12.)).text_color(c.muted).child(label))
        .child(control)
}

pub(super) fn adjustments(editor: &Editor, tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    let choice = |id, label, current: String, command, items| {
        property(
            label,
            editor.word_choice(id, label, current, command, items, cx),
            c,
        )
    };
    let mut effect = None;
    if let Some((_, InlineObject::Image { media, .. })) = skaf_docs::object_selection(&tab.session)
        && let Some(look) = tab.session.picture_looks.get(media)
        && tab
            .session
            .doc
            .media
            .get(media)
            .is_some_and(|m| Arc::ptr_eq(m, &look.drawn))
    {
        effect = look.effect.as_deref();
    }
    let effects = [
        ("None", "none"),
        ("Soften (blur)", "blur"),
        ("Sharpen", "sharpen"),
        ("Invert", "invert"),
        ("Posterize", "posterize"),
        ("Pixelate", "pixelate"),
    ];
    let current_effect = effect
        .and_then(|mode| effects.iter().find(|(_, value)| *value == mode))
        .map_or("Choose effect", |(label, _)| *label);

    col()
        .gap(px(8.))
        .when_some(tab.picture.inputs.as_ref(), |s, form| {
            s.children(
                ["Brightness", "Contrast", "Transparency"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        let slider = &form.sliders[i];
                        let percent = slider.read(cx).value().end();
                        row()
                            .gap(px(10.))
                            .h(px(28.))
                            .text_size(px(12.))
                            .child(
                                div()
                                    .w(px(84.))
                                    .flex_none()
                                    .text_color(c.muted)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(move || format!("word-picture-slider-{i}"))
                                    .child(
                                        Slider::new(slider)
                                            .bg(c.muted)
                                            .accessibility_label(label)
                                            .disabled(!tab.command_enabled("picture.adjust")),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(34.))
                                    .flex_none()
                                    .text_right()
                                    .child(format!("{percent:.0}%")),
                            )
                    }),
            )
        })
        .child(choice(
            "word-picture-color",
            "Color",
            "Choose color treatment".into(),
            "picture.color",
            presets(&[
                (
                    "Original color",
                    json!({"mode":"saturation","saturation":100}),
                ),
                ("Muted color", json!({"mode":"saturation","saturation":50})),
                ("Vivid color", json!({"mode":"saturation","saturation":150})),
                ("Grayscale", json!({"mode":"grayscale"})),
                ("Sepia", json!({"mode":"sepia"})),
                ("Washout", json!({"mode":"washout"})),
                ("Black and white", json!({"mode":"blackAndWhite"})),
                ("Blue tint", json!({"mode":"tint"})),
            ]),
        ))
        .child(choice(
            "word-picture-artistic-effects",
            "Artistic effects",
            current_effect.into(),
            "picture.effects",
            effects
                .into_iter()
                .map(|(label, mode)| (label.into(), json!({"effect":mode}), effect == Some(mode)))
                .collect(),
        ))
}

pub(super) fn tools(editor: &Editor, _tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    let choice = |id, label, current: String, command, items| {
        property(
            label,
            editor.word_choice(id, label, current, command, items, cx),
            c,
        )
    };
    col()
        .gap(px(8.))
        .child(choice(
            "word-picture-background",
            "Remove background",
            "Choose tolerance".into(),
            "picture.removeBackground",
            presets(&[
                ("Low tolerance", json!({"tolerance":15})),
                ("Medium tolerance", json!({"tolerance":30})),
                ("High tolerance", json!({"tolerance":60})),
            ]),
        ))
        .child(choice(
            "word-picture-compress",
            "Compress picture",
            "Choose maximum size".into(),
            "picture.compress",
            [800, 1200, 1600, 2400, 3200, 4800]
                .into_iter()
                .map(|max_pixels| {
                    (
                        format!("{max_pixels} px on longest edge"),
                        json!({"maxPixels":max_pixels}),
                        false,
                    )
                })
                .collect(),
        ))
        .child(
            row().border_t_1().border_color(c.line).pt(px(4.)).child(
                editor
                    .word_tool("Reset picture", "picture.reset", json!({}), cx)
                    .debug_selector(|| "word-picture-reset".into())
                    .tip("Restore original picture appearance and clear the crop"),
            ),
        )
}

pub(super) fn styles(editor: &Editor, tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    let choices = [
        ("simpleFrame", "Simple frame"),
        ("thickFrame", "Thick frame"),
        ("rounded", "Rounded"),
        ("softEdge", "Soft edges"),
        ("shadow", "Shadow"),
    ];
    let mut active = None;
    let mut border = None;
    if let Some((_, InlineObject::Image { media, .. })) = skaf_docs::object_selection(&tab.session)
        && let Some(look) = tab.session.picture_looks.get(media)
        && tab
            .session
            .doc
            .media
            .get(media)
            .is_some_and(|m| Arc::ptr_eq(m, &look.drawn))
    {
        active = look.style.as_deref();
        border = look.border.map(|(color, width)| {
            (
                format!("{:02X}{:02X}{:02X}", color.0, color.1, color.2),
                width,
            )
        });
    }
    let selected_color = border
        .as_ref()
        .map_or("000000", |(color, _)| color.as_str());
    let selected_width = border.as_ref().map_or(4, |(_, width)| *width);
    let colors = [
        ("Black", "000000"),
        ("White", "FFFFFF"),
        ("Slate", "64748B"),
        ("Blue", "2563EB"),
        ("Green", "15803D"),
        ("Red", "B91C1C"),
        ("Gold", "B45309"),
    ];
    let current_color = border.as_ref().map_or_else(
        || "None".to_string(),
        |(selected_color, _)| {
            colors
                .iter()
                .find(|(_, hex)| *hex == selected_color.as_str())
                .map_or_else(
                    || format!("#{selected_color}"),
                    |(label, _)| label.to_string(),
                )
        },
    );
    let choice = |id, label, current, items| {
        property(
            label,
            editor.word_choice(id, label, current, "picture.border", items, cx),
            c,
        )
    };

    col()
        .gap(px(8.))
        .child(
            tool_row()
                .gap(px(5.))
                .children(choices.into_iter().map(|(style, label)| {
                    let sample = div()
                        .size(px(24.))
                        .bg(c.tint)
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_color(c.accent)
                        .when(style == "simpleFrame", |s| s.border_1().border_color(c.fg))
                        .when(style == "thickFrame", |s| s.border_2().border_color(c.fg))
                        .when(style == "rounded", |s| s.rounded_lg())
                        .when(style == "softEdge", |s| {
                            s.bg(c.tint.alpha(0.45)).text_color(c.muted)
                        })
                        .when(style == "shadow", |s| s.bg(c.soft).shadow_md())
                        .child(ui::icon("image", 14.));
                    let tab_id = editor.words.active;
                    action_button(
                        (ElementId::from("word-picture-style"), style),
                        label,
                        cx.listener(move |editor, _, w, cx| {
                            if editor.words.active == tab_id {
                                editor.run_word("picture.style", json!({"style":style}), w, cx);
                            }
                        }),
                    )
                    .outline()
                    .enabled(tab.command_enabled("picture.style"))
                    .selected(active == Some(style))
                    .tip(label)
                    .debug_selector(move || format!("word-picture-style-{style}"))
                    .size(px(32.))
                    .child(sample)
                })),
        )
        .child(
            row()
                .gap(px(6.))
                .child(
                    div().min_w_0().flex_1().child(choice(
                        "word-picture-border-color",
                        "Border color",
                        current_color,
                        colors
                            .into_iter()
                            .map(|(label, hex)| {
                                (
                                    label.into(),
                                    json!({"color":hex,"width":selected_width}),
                                    border.is_some() && hex == selected_color,
                                )
                            })
                            .collect(),
                    )),
                )
                .child(
                    div().min_w_0().flex_1().child(choice(
                        "word-picture-border-width",
                        "Border width",
                        border
                            .as_ref()
                            .map_or_else(|| "0 px".into(), |(_, width)| format!("{width} px")),
                        [1, 2, 4, 6, 8, 12, 16, 24]
                            .into_iter()
                            .map(|width| {
                                (
                                    format!("{width} px"),
                                    json!({"color":selected_color,"width":width}),
                                    border.is_some() && width == selected_width,
                                )
                            })
                            .collect(),
                    )),
                ),
        )
}
