//! Text flow and object selection for the Picture Format inspector.
use super::*;
use skaf_docs::doc::{
    StoryRef,
    para::{Anchor, InlineObject, Wrap, WrapText},
};

const WRAP_MODES: [(Wrap, &str); 7] = [
    (Wrap::Inline, "In line with text"),
    (Wrap::Square, "Square"),
    (Wrap::Tight, "Tight"),
    (Wrap::Through, "Through"),
    (Wrap::TopAndBottom, "Top and bottom"),
    (Wrap::BehindText, "Behind text"),
    (Wrap::InFrontOfText, "In front of text"),
];

const POSITIONS: [(&str, &str); 9] = [
    ("topLeft", "Top left"),
    ("topCenter", "Top center"),
    ("topRight", "Top right"),
    ("middleLeft", "Middle left"),
    ("middleCenter", "Middle center"),
    ("middleRight", "Middle right"),
    ("bottomLeft", "Bottom left"),
    ("bottomCenter", "Bottom center"),
    ("bottomRight", "Bottom right"),
];

fn property(label: &'static str, control: impl IntoElement, c: Colors) -> Div {
    row()
        .gap(px(5.))
        .child(
            div()
                .w(px(68.))
                .flex_none()
                .text_size(px(12.))
                .text_color(c.muted)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
}

pub(super) fn arrange(editor: &Editor, tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    let Some((_, _, float)) =
        skaf_docs::object_selection(&tab.session).and_then(|(_, object)| object.frame())
    else {
        return div();
    };

    let wrap = WRAP_MODES
        .iter()
        .find(|(mode, _)| *mode == float.wrap)
        .map_or("In line with text", |(_, label)| *label);
    let choice = |id, label, current: &str, command, choices| {
        editor.word_choice(id, label, current.into(), command, choices, cx)
    };
    let anchored_to_page = matches!(
        float.v_rel,
        Anchor::Page
            | Anchor::Margin
            | Anchor::TopMargin
            | Anchor::BottomMargin
            | Anchor::InsideMargin
            | Anchor::OutsideMargin
    );
    let anchor_label = if anchored_to_page {
        "Fixed on page"
    } else {
        "Moves with text"
    };
    let sides = [
        (WrapText::BothSides, "Both sides"),
        (WrapText::Left, "Left only"),
        (WrapText::Right, "Right only"),
        (WrapText::Largest, "Largest side"),
    ];
    let side = sides
        .iter()
        .find(|(value, _)| *value == float.wrap_text)
        .map_or("Both sides", |(_, label)| *label);
    col()
        .gap(px(4.))
        .child(property(
            "Wrap",
            choice(
                "word-picture-wrap",
                "Wrap text",
                wrap,
                "arrange.wrap",
                WRAP_MODES
                    .into_iter()
                    .map(|(mode, label)| (label.into(), json!({"wrap":mode}), mode == float.wrap))
                    .collect(),
            ),
            c,
        ))
        .when(
            matches!(float.wrap, Wrap::Square | Wrap::Tight | Wrap::Through),
            |panel| {
                panel.child(property(
                    "Sides",
                    choice(
                        "word-picture-wrap-sides",
                        "Wrapped sides",
                        side,
                        "arrange.wrapText",
                        sides
                            .into_iter()
                            .map(|(mode, label)| {
                                (
                                    label.into(),
                                    json!({"side":mode.ooxml()}),
                                    mode == float.wrap_text,
                                )
                            })
                            .collect(),
                    ),
                    c,
                ))
            },
        )
        .child(property(
            "Position",
            choice(
                "word-picture-position",
                "Position within margins",
                "Choose position",
                "arrange.position",
                POSITIONS
                    .into_iter()
                    .map(|(preset, label)| (label.into(), json!({"preset":preset}), false))
                    .collect(),
            ),
            c,
        ))
        .child(property(
            "Align",
            choice(
                "word-picture-align",
                "Align horizontally to margins",
                "Choose alignment",
                "arrange.align",
                [("left", "Left"), ("center", "Center"), ("right", "Right")]
                    .into_iter()
                    .map(|(value, label)| (label.into(), json!({"value":value}), false))
                    .collect(),
            ),
            c,
        ))
        .when(float.wrap != Wrap::Inline, |panel| {
            panel.child(property(
                "Anchor",
                choice(
                    "word-picture-anchor",
                    "Vertical anchor",
                    anchor_label,
                    "arrange.moveWithText",
                    [(true, "Moves with text"), (false, "Fixed on page")]
                        .into_iter()
                        .map(|(value, label)| {
                            (
                                label.into(),
                                json!({"value":value}),
                                value != anchored_to_page,
                            )
                        })
                        .collect(),
                ),
                c,
            ))
        })
}

pub(super) fn layers(editor: &Editor, tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    let session = &tab.session;
    let revision = session.rev();
    let tab_id = editor.words.active;
    let selected = skaf_docs::object_selection(session);
    let primary = selected.as_ref().map(|(pos, _)| pos);
    let frame = selected
        .as_ref()
        .and_then(|(_, object)| object.frame())
        .map(|(_, _, float)| float);
    let wrap = frame.map(|float| float.wrap);
    let order_hint = if tab.command_enabled("picture.order") || tab.storage.read_only() {
        None
    } else if frame.is_none() || !session.also_selected.is_empty() {
        Some("Select one object to change its layer order.")
    } else if frame.is_some_and(|float| float.hidden) {
        Some("Show the selected object to change its layer order.")
    } else if wrap == Some(Wrap::Inline) {
        Some("This object is in line with text. Choose a text placement below to make it float.")
    } else {
        Some(
            "Layer order needs another floating object in the same paragraph and on the same side of the text.",
        )
    };
    let layer_rows = session
        .doc
        .para_paths(StoryRef::Body)
        .into_iter()
        .flat_map(|path| {
            session
                .doc
                .para(StoryRef::Body, &path)
                .into_iter()
                .flat_map(move |paragraph| {
                    let path = path.clone();
                    let offsets = paragraph.object_offsets();
                    offsets.into_iter().filter_map(move |off| {
                        let object = paragraph
                            .object_at(off)
                            .filter(|object| object.is_drawing())?;
                        Some((
                            Pos {
                                story: StoryRef::Body,
                                path: path.clone(),
                                off,
                            },
                            object,
                        ))
                    })
                })
        })
        .enumerate()
        .map(|(index, (pos, object))| {
            let picked = primary == Some(&pos) || session.also_selected.contains(&pos);
            let (symbol, kind) = match object {
                InlineObject::Image { .. } => ("image", "Picture"),
                InlineObject::Group { .. } => ("group", "Group"),
                _ => ("layers", "Object"),
            };
            let name = if object.alt_text().trim().is_empty() {
                format!("{kind} {}", index + 1)
            } else {
                object.alt_text().to_owned()
            };
            let hidden = object.frame().is_some_and(|(_, _, float)| float.hidden);
            action_button(
                ("word-picture-layer", index),
                name.clone(),
                cx.listener(move |editor, event: &ClickEvent, w, cx| {
                    cx.stop_propagation();
                    if editor.words.active != tab_id
                        || editor
                            .word()
                            .is_none_or(|tab| tab.session.rev() != revision)
                    {
                        return;
                    }
                    let command = if event.modifiers().shift {
                        "select.addObject"
                    } else {
                        if let Some(tab) = editor.word_mut() {
                            tab.session.also_selected.clear();
                        }
                        "select.objects"
                    };
                    editor.run_word(command, json!({"index":index}), w, cx);
                }),
            )
            .selected(picked)
            .debug_selector(move || format!("word-picture-layer-{index}"))
            .w_full()
            .h(px(29.))
            .px(px(6.))
            .gap(px(7.))
            .justify_start()
            .child(icon(symbol, 15.).text_color(c.muted))
            .child(div().min_w_0().flex_1().truncate().child(name))
            .when(hidden, |button| {
                button.child(icon("eye-off", 14.).text_color(c.muted))
            })
        });
    let has_group = selected
        .as_ref()
        .is_some_and(|(_, object)| matches!(object, InlineObject::Group { .. }));
    let can_group = primary.is_some_and(|primary| {
        std::iter::once(primary)
            .chain(&session.also_selected)
            .all(|pos| {
                pos.story == primary.story
                    && pos.path.depth() == 0
                    && session
                        .doc
                        .para_at(pos)
                        .and_then(|paragraph| paragraph.object_at(pos.off))
                        .is_some_and(|object| {
                            object.is_floating()
                                && !object.is_canvas()
                                && !matches!(object, InlineObject::Graphic { .. })
                        })
            })
    }) && tab.command_enabled("arrange.group");
    col()
        .gap(px(8.))
        .child(
            col()
                .debug_selector(|| "word-picture-selection-pane".into())
                .pb(px(6.))
                .border_b_1()
                .border_color(c.line)
                .children(layer_rows),
        )
        .child(
            editor.word_choice(
                "word-picture-order",
                "Layer order",
                "Layer order".into(),
                "picture.order",
                [
                    ("Bring forward", "forward"),
                    ("Bring to front", "front"),
                    ("Send backward", "backward"),
                    ("Send to back", "back"),
                ]
                .into_iter()
                .map(|(label, direction)| (label.into(), json!({"direction":direction}), false))
                .collect(),
                cx,
            ),
        )
        .when_some(order_hint, |s, hint| {
            s.child(div().text_color(c.muted).text_size(px(12.)).child(hint))
        })
        // Text placement is separate from order within a stack.
        .child(
            col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Text placement"),
                )
                .child(
                    tool_row()
                        .child(
                            editor
                                .word_tool(
                                    "In front of text",
                                    "arrange.bringForward",
                                    json!({}),
                                    cx,
                                )
                                .outline()
                                .selected(wrap == Some(Wrap::InFrontOfText)),
                        )
                        .child(
                            editor
                                .word_tool("Behind text", "arrange.sendBackward", json!({}), cx)
                                .outline()
                                .selected(wrap == Some(Wrap::BehindText)),
                        ),
                ),
        )
        .child(
            tool_row()
                .border_t_1()
                .border_color(c.line)
                .pt(px(4.))
                .child(
                    editor
                        .word_tool("Group", "arrange.group", json!({}), cx)
                        .enabled(can_group)
                        .tip("Shift-click floating objects on the same page to group them"),
                )
                .when(has_group, |row| {
                    row.child(editor.word_tool("Ungroup", "arrange.ungroup", json!({}), cx))
                }),
        )
}
