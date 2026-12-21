//! Picture adjustments and appearance presets.
use super::*;
use gpui_component::{Side, menu::PopupMenuItem, slider::Slider};

mod effects;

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
        .child(property(
            "Artistic effects",
            effects::menu(editor, tab, c, cx),
            c,
        ))
}

pub(super) fn tools(editor: &Editor, _tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    let action = |id, label, symbol, command, items: Vec<Choice>| {
        let trigger = picture_choice(id, label, symbol, label);
        editor.word_choice_menu(
            trigger,
            (label, Side::Left),
            command,
            move |_, _| {
                items
                    .iter()
                    .map(|(label, params, _)| (PopupMenuItem::new(label.clone()), params.clone()))
                    .collect()
            },
            cx,
        )
    };
    col()
        .gap(px(6.))
        .child(action(
            "word-picture-background",
            "Remove background",
            "eraser",
            "picture.removeBackground",
            presets(&[
                ("Low tolerance", json!({"tolerance":15})),
                ("Medium tolerance", json!({"tolerance":30})),
                ("High tolerance", json!({"tolerance":60})),
            ]),
        ))
        .child(action(
            "word-picture-compress",
            "Compress picture",
            "shrink",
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
