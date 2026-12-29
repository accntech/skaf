//! Text flow and object selection for the Picture Format inspector.
use super::*;
use crate::word::{inspector::formatting::word_choice_button, picture::AlignTarget};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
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

fn align_target<Editor: crate::Host>(
    editor: &Editor,
    target: AlignTarget,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let weak = cx.weak_entity();
    let tab_id = editor.active_word();
    word_choice_button(
        "word-picture-align-target",
        "Align to",
        match target {
            AlignTarget::Margins => "Page margins",
            AlignTarget::Selection => "Selection",
            AlignTarget::KeyObject => "Key object",
        },
    )
    .debug_selector(|| "word-picture-align-target".into())
    .choice_menu(move |menu, _, _| {
        let mut menu = menu.accessibility_label("Align to");
        for (option, label, id) in [
            (
                AlignTarget::Margins,
                "Align to page margins",
                "word-picture-align-to-margins",
            ),
            (
                AlignTarget::Selection,
                "Align to selection",
                "word-picture-align-to-selection",
            ),
            (
                AlignTarget::KeyObject,
                "Align to key object",
                "word-picture-align-to-key",
            ),
        ] {
            let weak = weak.clone();
            menu = menu.item(
                PopupMenuItem::element(move |_, _| {
                    div().debug_selector(move || id.into()).child(label)
                })
                .accessibility_label(label)
                .checked(option == target)
                .on_click(move |_, _, cx| {
                    _ = weak.update(cx, |editor, cx| {
                        if editor.active_word() == tab_id
                            && let Some(tab) = editor.word_mut()
                        {
                            tab.picture.align_target = option;
                            cx.notify();
                        }
                    });
                }),
            );
        }
        menu
    })
}

fn key_object_picker<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let key = tab.key_object().cloned();
    let choices: Vec<_> = skaf_docs::drawing::selection(&tab.session)
        .into_iter()
        .enumerate()
        .filter_map(|(index, pos)| {
            let drawing = tab.session.doc.para_at(&pos)?.object_at(pos.off)?;
            let kind = match drawing {
                InlineObject::Image { .. } => "Picture",
                InlineObject::Shape { .. } => "Shape",
                InlineObject::Group { .. } => "Group",
                _ => "Drawing",
            };
            let label = if drawing.alt_text().trim().is_empty() {
                format!("{kind} {}", index + 1)
            } else {
                drawing.alt_text().to_owned()
            };
            let enabled = skaf_docs::drawing::can_align_to_key(&tab.session, &pos);
            Some((pos, label, enabled))
        })
        .collect();
    let current = choices
        .iter()
        .find(|(pos, _, _)| key.as_ref() == Some(pos))
        .map_or("Choose key object", |(_, label, _)| label.as_str());
    let weak = cx.weak_entity();
    let tab_id = editor.active_word();
    let revision = tab.session.rev();
    word_choice_button("word-picture-key-picker", "Key object", current.to_owned())
        .debug_selector(|| "word-picture-key-picker".into())
        .enabled(choices.len() > 1)
        .tip("Click a selected drawing or choose it from this list")
        .choice_menu(move |menu, _, _| {
            let mut menu = menu.accessibility_label("Key object");
            for (index, (pos, label, enabled)) in choices.iter().enumerate() {
                let pos = pos.clone();
                let text = label.clone();
                let weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .debug_selector(move || format!("word-picture-key-choice-{index}"))
                            .min_w_0()
                            .truncate()
                            .child(text.clone())
                    })
                    .accessibility_label(label.clone())
                    .disabled(!enabled)
                    .checked(key.as_ref() == Some(&pos))
                    .on_click(move |_, _, cx| {
                        _ = weak.update(cx, |editor, cx| {
                            if editor.active_word() == tab_id
                                && let Some(tab) = editor.word_mut()
                                && tab.session.rev() == revision
                            {
                                tab.set_key_object(pos.clone());
                                cx.notify();
                            }
                        });
                    }),
                );
            }
            menu
        })
}

fn key_command_enabled(tab: &WordTab, command: &str) -> bool {
    tab.command_enabled(command)
        && tab
            .key_object()
            .is_some_and(|key| skaf_docs::drawing::can_align_to_key(&tab.session, key))
}

fn match_size<Editor: crate::Host>(tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    match_key_axes(
        tab,
        c,
        cx,
        skaf_docs::drawing::MATCH_SIZE,
        "Match size",
        "word-picture-match-size",
        [
            ("width", "Width", "Match the key object's width"),
            ("height", "Height", "Match the key object's height"),
            ("both", "Both", "Match the key object's width and height"),
        ],
    )
}

fn match_position<Editor: crate::Host>(tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    match_key_axes(
        tab,
        c,
        cx,
        skaf_docs::drawing::MATCH_POSITION,
        "Match position",
        "word-picture-match-position",
        [
            (
                "x",
                "X",
                "Match the key object's horizontal position on the page",
            ),
            (
                "y",
                "Y",
                "Match the key object's vertical position on the page",
            ),
            (
                "both",
                "Both",
                "Match both of the key object's positions on the page",
            ),
        ],
    )
}

fn match_flip<Editor: crate::Host>(tab: &WordTab, c: Colors, cx: &Context<Editor>) -> Div {
    match_key_axes(
        tab,
        c,
        cx,
        skaf_docs::drawing::MATCH_FLIP,
        "Match flip",
        "word-picture-match-flip",
        [
            (
                "horizontal",
                "Horizontal",
                "Match the key object's horizontal flip",
            ),
            (
                "vertical",
                "Vertical",
                "Match the key object's vertical flip",
            ),
            ("both", "Both", "Match both of the key object's flips"),
        ],
    )
}

fn match_key_axes<Editor: crate::Host>(
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
    command: &'static str,
    title: &'static str,
    id: &'static str,
    axes: [(&'static str, &'static str, &'static str); 3],
) -> Div {
    let enabled = key_command_enabled(tab, command);
    property(
        title,
        row()
            .gap(px(4.))
            .children(axes.into_iter().map(|(axis, label, help)| {
                action_button(
                    (ElementId::from(id), axis),
                    help,
                    cx.listener(move |editor, _, w, cx| {
                        if let Some(key) = editor.word().and_then(WordTab::key_object) {
                            editor.run_word(command, json!({"axis":axis,"key":key}), w, cx);
                        }
                    }),
                )
                .debug_selector(move || format!("{id}-{axis}"))
                .enabled(enabled)
                .outline()
                .h(px(32.))
                .flex_1()
                .min_w_0()
                .child(label)
                .tip(help)
            })),
        c,
    )
}

fn match_key_action<Editor: crate::Host>(
    id: &'static str,
    command: &'static str,
    label: &'static str,
    help: &'static str,
    enabled: bool,
    cx: &Context<Editor>,
) -> impl IntoElement {
    action_button(
        id,
        label,
        cx.listener(move |editor, _, w, cx| {
            if let Some(key) = editor.word().and_then(WordTab::key_object) {
                editor.run_word(command, json!({"key":key}), w, cx);
            }
        }),
    )
    .debug_selector(move || id.into())
    .enabled(enabled)
    .outline()
    .flex_1()
    .min_w_0()
    .h(px(32.))
    .child(label)
    .tip(help)
}

pub(super) fn wrap_choice<Editor: crate::Host>(
    editor: &Editor,
    current_wrap: Wrap,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let (_, wrap, symbol) = WRAP_MODES
        .into_iter()
        .find(|(mode, _, _)| *mode == current_wrap)
        .unwrap_or(WRAP_MODES[0]);
    let wrap_trigger = picture_choice(
        "word-picture-wrap",
        format!("Wrap text, {wrap}"),
        symbol,
        wrap,
    );
    property(
        "Wrap text",
        editor.word_choice_menu_at(
            wrap_trigger,
            (
                "Wrap text",
                if editor
                    .word()
                    .is_some_and(|tab| tab.session.also_selected.is_empty())
                {
                    // Near the bottom of the inspector, opening downward can put
                    // the first menu item directly under the pointer.
                    gpui::Anchor::BottomRight
                } else {
                    gpui::Anchor::TopRight
                },
            ),
            "arrange.wrap",
            move |_, _| {
                WRAP_MODES
                    .into_iter()
                    .map(|(mode, label, symbol)| {
                        (
                            PopupMenuItem::new(label)
                                .icon(icon(symbol, 18.).mr(px(3.)))
                                .checked(mode == current_wrap),
                            json!({"wrap":mode}),
                        )
                    })
                    .collect()
            },
            cx,
        ),
        c,
    )
}

pub(super) fn wrapping<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let Some((_, _, float)) =
        skaf_docs::object_selection(&tab.session).and_then(|(_, object)| object.frame())
    else {
        return div();
    };

    let choice = |id, label, current: &str, command, choices| {
        editor.word_choice(id, label, current.into(), command, choices, cx)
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
        .child(wrap_choice(editor, float.wrap, c, cx))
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
        .when(
            tab.session.also_selected.is_empty() && !tab.only_shape_selected(),
            |panel| panel.children(anchor(editor, tab, c, cx)),
        )
}

fn anchor<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
) -> Option<Div> {
    let (_, _, float) = skaf_docs::object_selection(&tab.session)?.1.frame()?;
    if float.wrap == Wrap::Inline {
        return None;
    }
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
    Some(property(
        "Anchor",
        editor.word_choice(
            "word-picture-anchor",
            "Vertical anchor",
            anchor_label.into(),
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
            cx,
        ),
        c,
    ))
}

pub(super) fn arrange<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
    include_wrap: bool,
) -> Div {
    let target = tab.picture.align_target;
    let align_enabled = match target {
        AlignTarget::Margins => tab.command_enabled("arrange.align"),
        AlignTarget::Selection => {
            tab.command_enabled("arrange.align")
                && skaf_docs::drawing::can_align_to_selection(&tab.session)
        }
        AlignTarget::KeyObject => key_command_enabled(tab, skaf_docs::drawing::ALIGN_TO_KEY),
    };
    let vertical_enabled = align_enabled
        && (target != AlignTarget::Margins
            || skaf_docs::drawing::can_align_vertically(&tab.session));
    let align_button = |value, margin_label, selection_label, symbol, vertical| {
        let label = if target == AlignTarget::Margins {
            margin_label
        } else {
            selection_label
        };
        let glyph = icon(symbol, ::ui::TOOL_ICON_SIZE);
        let glyph = if vertical {
            glyph.rotate(gpui::radians(std::f32::consts::FRAC_PI_2))
        } else {
            glyph
        };
        action_button(
            (ElementId::from("word-picture-align"), value),
            label,
            cx.listener(move |editor, _, w, cx| {
                if target == AlignTarget::KeyObject {
                    if let Some(key) = editor.word().and_then(WordTab::key_object) {
                        let params = json!({"value":value,"key":key});
                        editor.run_word(skaf_docs::drawing::ALIGN_TO_KEY, params, w, cx);
                    }
                } else {
                    let target = if target == AlignTarget::Selection {
                        "selection"
                    } else {
                        "margins"
                    };
                    editor.run_word(
                        "arrange.align",
                        json!({"value":value,"target":target}),
                        w,
                        cx,
                    );
                }
            }),
        )
        .debug_selector(move || format!("word-picture-align-{value}"))
        .enabled(if vertical {
            vertical_enabled
        } else {
            align_enabled
        })
        .outline()
        .size(px(32.))
        .child(glyph)
        .tip(label)
        .flex_1()
    };
    let panel = if include_wrap {
        wrapping(editor, tab, c, cx)
    } else {
        col().gap(px(4.))
    };
    panel
        .child(property(
            "Position",
            editor.word_choice_menu(
                picture_choice(
                    "word-picture-position",
                    "Position within margins",
                    "position",
                    "Choose position",
                ),
                "Position within margins",
                "arrange.position",
                |_, _| {
                    POSITIONS
                        .into_iter()
                        .map(|(preset, label, symbol)| {
                            (
                                PopupMenuItem::new(label).icon(icon(symbol, 18.).mr(px(3.))),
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
            col()
                .gap(px(4.))
                .child(align_target(editor, target, cx))
                .when(target == AlignTarget::KeyObject, |controls| {
                    controls.child(key_object_picker(editor, tab, cx))
                })
                .child(row().gap(px(4.)).children([
                    align_button(
                        "left",
                        "Align left to the margin",
                        "Align the selection's left edges",
                        "object-align-left",
                        false,
                    ),
                    align_button(
                        "center",
                        "Center between the side margins",
                        "Align the selection's horizontal centers",
                        "object-align-center",
                        false,
                    ),
                    align_button(
                        "right",
                        "Align right to the margin",
                        "Align the selection's right edges",
                        "object-align-right",
                        false,
                    ),
                ]))
                .child(row().gap(px(4.)).children([
                    align_button(
                        "top",
                        "Align top to the margin",
                        "Align the selection's top edges",
                        "object-align-left",
                        true,
                    ),
                    align_button(
                        "middle",
                        "Center between the top and bottom margins",
                        "Align the selection's vertical centers",
                        "object-align-center",
                        true,
                    ),
                    align_button(
                        "bottom",
                        "Align bottom to the margin",
                        "Align the selection's bottom edges",
                        "object-align-right",
                        true,
                    ),
                ])),
            c,
        ))
        .when(target == AlignTarget::KeyObject, |panel| {
            let rotation = skaf_docs::drawing::MATCH_ROTATION;
            let style = skaf_docs::drawing::MATCH_STYLE;
            let style_enabled = tab.command_enabled(style)
                && tab
                    .key_object()
                    .is_some_and(|key| skaf_docs::drawing::can_match_style(&tab.session, key));
            panel.child(match_size(tab, c, cx)).child(match_position(tab, c, cx)).child(
                row()
                    .gap(px(4.))
                    .child(match_key_action(
                        "word-picture-match-rotation",
                        rotation,
                        "Match rotation",
                        "Match the key object's rotation",
                        key_command_enabled(tab, rotation),
                        cx,
                    ))
                    .child(match_key_action(
                        "word-picture-match-style",
                        style,
                        "Match style",
                        if style_enabled {
                            "Match the key object's fill, border, and effects"
                        } else {
                            "Choose a key object from pictures, shapes, or canvases of the same type"
                        },
                        style_enabled,
                        cx,
                    )),
            ).child(match_flip(tab, c, cx))
        })
        .when(!tab.session.also_selected.is_empty() || tab.only_shape_selected(), |panel| panel.child(property(
            "Distribute",
            row().gap(px(4.)).children(
                [
                    (
                        "horizontal",
                        "Horizontal",
                        "Space drawings evenly from left to right",
                    ),
                    (
                        "vertical",
                        "Vertical",
                        "Space drawings evenly from top to bottom",
                    ),
                ]
                .into_iter()
                .map(|(axis, label, help)| {
                    let command = skaf_docs::drawing::DISTRIBUTE_SELECTION;
                    editor
                        .word_tool(label, command, json!({"axis":axis}), cx)
                        .debug_selector(move || format!("word-picture-distribute-{axis}"))
                        .outline()
                        .tip(if tab.command_enabled(command) {
                            help
                        } else {
                            "Select at least three movable drawings on the same page"
                        })
                        .flex_1()
                }),
            ),
            c,
        )))
        .when(include_wrap || tab.only_shape_selected(), |panel| panel.children(anchor(editor, tab, c, cx)))
}

pub(super) fn layers<Editor: crate::Host>(
    editor: &Editor,
    tab: &WordTab,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let session = &tab.session;
    let revision = session.rev();
    let tab_id = editor.active_word();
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
                        Some((Pos::new(StoryRef::Body, path.clone(), off), object))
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
                    if editor.active_word() != tab_id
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
                        w.focus(editor.focus(), cx);
                        w.notify_text_selection_changed(editor.focus());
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
