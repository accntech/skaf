//! Picture adjustments and appearance presets.
use super::*;
use gpui_component::{menu::PopupMenuItem, slider::Slider};

pub(crate) mod effects;

type Choice = (String, Value, bool);

fn presets(values: &[(&str, Value)]) -> Vec<Choice> {
    values
        .iter()
        .map(|(label, value)| (label.to_string(), value.clone(), false))
        .collect()
}

fn property(label: &'static str, control: impl IntoElement, c: Colors) -> Div {
    row()
        .gap(px(6.))
        .child(
            div()
                .w(px(78.))
                .flex_none()
                .text_size(px(12.))
                .text_color(c.muted)
                .child(label),
        )
        .child(div().min_w_0().flex_1().child(control))
}

pub(super) fn adjustments<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    controls: [(&'static str, Div); 3],
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let choice = |id, label, current: String, command, items| {
        property(
            label,
            editor.word_choice(id, label, current, command, items, cx),
            c,
        )
    };
    col()
        .gap(px(4.))
        .when_some(tab.picture.inputs.as_ref(), |s, form| {
            s.children(controls.into_iter().enumerate().map(|(i, (label, input))| {
                row()
                    .gap(px(6.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                            .child(
                                div()
                                    .mx(px(6.))
                                    .h(px(20.))
                                    .flex()
                                    .items_center()
                                    .debug_selector(move || format!("word-picture-slider-{i}"))
                                    .child(
                                        Slider::new(&form.sliders[i])
                                            .bg(c.muted)
                                            .accessibility_label(label)
                                            .disabled(!tab.command_enabled("picture.adjust")),
                                    ),
                            ),
                    )
                    .child(input.w(px(108.)).flex_none())
            }))
        })
        .child(choice(
            "word-picture-color",
            "Color",
            "Apply preset…".into(),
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
        .child(property("Effect", effects::menu(editor, tab, c, cx), c))
}

pub(super) fn quick_actions<Editor: crate::Host>(editor: &Editor, cx: &Context<Editor>) -> Div {
    let action = |id, label, symbol, command, items: Vec<Choice>| {
        let trigger = picture_choice(id, label, symbol, label);
        editor.word_choice_menu(
            trigger,
            label,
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
        .child(
            row()
                .gap(px(6.))
                .child(
                    action_button(
                        "word-picture-crop",
                        "Crop picture",
                        cx.listener(|editor, _, w, cx| editor.begin_crop(w, cx)),
                    )
                    .debug_selector(|| "word-picture-crop".into())
                    .enabled(editor.word_command_enabled("picture.crop"))
                    .outline()
                    .flex_1()
                    .labeled("crop", "Crop"),
                )
                .child(
                    action_button(
                        "word-picture-change",
                        "Replace picture",
                        cx.listener(|editor, _, w, cx| editor.pick_word_picture(true, w, cx)),
                    )
                    .debug_selector(|| "word-picture-change".into())
                    .enabled(editor.word_command_enabled("picture.change"))
                    .outline()
                    .flex_1()
                    .labeled("replace", "Replace…"),
                ),
        )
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
}
