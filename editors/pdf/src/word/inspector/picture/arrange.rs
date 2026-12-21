//! Text flow and object selection for the Picture Format inspector.
use super::*;
use gpui_component::{Side, menu::PopupMenuItem};
use skaf_docs::doc::{
    StoryRef,
    para::{Anchor, InlineObject, Wrap, WrapText},
};

const WRAP_MODES: [(Wrap, &str, &str); 7] = [
    (Wrap::Inline, "In line with text", "wrap-inline"),
    (Wrap::Square, "Square", "wrap-square"),
    (Wrap::Tight, "Tight", "wrap-tight"),
    (Wrap::Through, "Through", "wrap-through"),
    (Wrap::TopAndBottom, "Top and bottom", "wrap-top-bottom"),
    (Wrap::BehindText, "Behind text", "wrap-behind"),
    (Wrap::InFrontOfText, "In front of text", "wrap-front"),
];

const POSITIONS: [(&str, &str, &str); 9] = [
    ("topLeft", "Top left", "position-top-left"),
    ("topCenter", "Top center", "position-top-center"),
    ("topRight", "Top right", "position-top-right"),
    ("middleLeft", "Middle left", "position-middle-left"),
    ("middleCenter", "Middle center", "position-middle-center"),
    ("middleRight", "Middle right", "position-middle-right"),
    ("bottomLeft", "Bottom left", "position-bottom-left"),
    ("bottomCenter", "Bottom center", "position-bottom-center"),
    ("bottomRight", "Bottom right", "position-bottom-right"),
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

    let (_, wrap, symbol) = WRAP_MODES
        .into_iter()
        .find(|(mode, _, _)| *mode == float.wrap)
        .unwrap_or(WRAP_MODES[0]);
    let current_wrap = float.wrap;
    let wrap_trigger = picture_choice(
        "word-picture-wrap",
        format!("Wrap text, {wrap}"),
        symbol,
        wrap,
    );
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
            "Wrap text",
            editor.word_choice_menu(
                wrap_trigger,
                ("Wrap text", Side::Right),
                "arrange.wrap",
                move |_, _| {
                    WRAP_MODES
                        .into_iter()
                        .map(|(mode, label, symbol)| {
                            (
                                PopupMenuItem::new(label)
                                    .icon(icon(symbol, 20.))
                                    .checked(mode == current_wrap),
                                json!({"wrap":mode}),
                            )
                        })
                        .collect()
                },
                cx,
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
            editor.word_choice_menu(
                picture_choice(
                    "word-picture-position",
                    "Position within margins",
                    "position",
                    "Choose position",
                ),
                ("Position within margins", Side::Left),
                "arrange.position",
                |_, _| {
                    POSITIONS
                        .into_iter()
                        .map(|(preset, label, symbol)| {
                            (
                                PopupMenuItem::new(label).icon(icon(symbol, 20.)),
                                json!({"preset":preset}),
                            )
                        })
                        .collect()
                },
                cx,
            ),
            c,
        ))
        .child(property(
            "Align",
            row().gap(px(4.)).children(
                [
                    ("left", "Align left to the margin", "object-align-left"),
                    (
                        "center",
                        "Center between the margins",
                        "object-align-center",
                    ),
                    ("right", "Align right to the margin", "object-align-right"),
                ]
                .into_iter()
                .map(|(value, label, symbol)| {
                    action_button(
                        (ElementId::from("word-picture-align"), value),
                        label,
                        cx.listener(move |editor, _, w, cx| {
                            editor.run_word("arrange.align", json!({"value": value}), w, cx);
                        }),
                    )
                    .enabled(tab.command_enabled("arrange.align"))
                    .outline()
                    .tool_icon(symbol, label)
                    .flex_1()
                }),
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
        Some("Choose a text placement below to make this object float.")
    } else {
        Some(
            "Requires two floating objects in the same paragraph and on the same side of the text.",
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
            let locked = skaf_docs::drawing::is_locked(session, &pos);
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
                    if event.modifiers().shift || event.modifiers().secondary(cx) {
                        editor.end_word_input();
                        if let Some(tab) = editor.word_mut() {
                            tab.select_drawing(pos.clone(), true);
                            tab.session.close_typing();
                        }
                        w.focus(&editor.focus, cx);
                        w.notify_text_selection_changed(&editor.focus);
                        cx.notify();
                    } else {
                        if let Some(tab) = editor.word_mut() {
                            tab.session.also_selected.clear();
                        }
                        editor.run_word("select.objects", json!({"index":index}), w, cx);
                    }
                }),
            )
            .selected(picked)
            .debug_selector(move || format!("word-picture-layer-{index}"))
            .w_full()
            .h(px(29.))
            .px(px(6.))
            .gap(px(7.))
            .justify_start()
            .child(
                div()
                    .flex_none()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .bg(c.soft)
                    .child(icon(symbol, 15.).text_color(c.muted)),
            )
            .child(div().min_w_0().flex_1().truncate().child(name))
            .when(locked, |button| {
                button.child(icon("lock", 14.).text_color(c.muted))
            })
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
                                .gap(px(5.))
                                .child(icon("wrap-front", 17.))
                                .selected(wrap == Some(Wrap::InFrontOfText)),
                        )
                        .child(
                            editor
                                .word_tool("Behind text", "arrange.sendBackward", json!({}), cx)
                                .outline()
                                .gap(px(5.))
                                .child(icon("wrap-behind", 17.))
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
