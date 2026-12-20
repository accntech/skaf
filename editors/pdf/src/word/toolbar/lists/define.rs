//! Keep drafts in the popover. Only Apply commits a document edit.
use super::*;
use gpui_component::Sizable as _;

pub(super) struct Definition {
    name: Option<Entity<InputState>>,
    levels: Vec<Draft>,
    active: usize,
}

struct Draft {
    format: NumFormat,
    text: Entity<InputState>,
    start: Option<Entity<InputState>>,
}

fn input(value: &str, id: WordId, w: &mut Window, cx: &mut Context<Editor>) -> Entity<InputState> {
    let field = cx.new(|cx| InputState::new(w, cx).default_value(value.to_owned()));
    cx.subscribe_in(&field, w, move |editor, _, event, w, cx| {
        if editor.words.active != Some(id) {
            return;
        }
        if matches!(event, InputEvent::PressEnter { .. })
            && let Some(tab) = editor.word()
            && let Some(picker) = &tab.lists.picker
            && let Some(draft) = &picker.definition
            && let Ok((command, params)) = draft.command(picker.kind, &tab.session.doc, cx)
        {
            editor.apply_list(id, command, params, w, cx);
        }
        cx.notify();
    })
    .detach();
    field
}

fn focus(field: &Entity<InputState>, w: &mut Window, cx: &mut App) {
    field.update(cx, |state, cx| {
        state.focus(w, cx);
        state.select_all(w, cx);
    });
}

impl Definition {
    pub(super) fn new(
        kind: Gallery,
        named: bool,
        id: WordId,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let name = named.then(|| input("", id, w, cx));
        let levels: Vec<_> = match kind {
            Gallery::Bullets => vec![Draft {
                format: NumFormat::Bullet,
                text: input("★", id, w, cx),
                start: None,
            }],
            Gallery::Numbers => vec![Draft {
                format: NumFormat::Decimal,
                text: input("#.", id, w, cx),
                start: Some(input("1", id, w, cx)),
            }],
            Gallery::Multi => levels_for(ListKind::Legal)
                .into_iter()
                .map(|level| Draft {
                    format: level.format,
                    text: input(&level.text, id, w, cx),
                    start: Some(input("1", id, w, cx)),
                })
                .collect(),
        };
        focus(name.as_ref().unwrap_or(&levels[0].text), w, cx);
        Self {
            name,
            levels,
            active: 0,
        }
    }

    fn command(
        &self,
        kind: Gallery,
        doc: &WordDocument,
        cx: &App,
    ) -> Result<(&'static str, Value), String> {
        let name = self
            .name
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned());
        if name
            .as_ref()
            .is_some_and(|n| n.is_empty() || n.chars().count() > 64)
        {
            return Err("Enter a style name of 1–64 characters.".into());
        }
        if name
            .as_deref()
            .is_some_and(|name| doc.styles.find(name).is_some())
        {
            return Err("A style with this name already exists.".into());
        }
        let mut levels = Vec::new();
        for (i, draft) in self.levels.iter().enumerate() {
            let n = i + 1;
            let text = draft.text.read(cx).value();
            if kind == Gallery::Bullets {
                if text.chars().count() != 1
                    || text.trim().is_empty()
                    || text.contains(char::is_control)
                {
                    return Err("Enter one visible character.".into());
                }
                return Ok(("para.defineBullet", json!({"char":text.as_str()})));
            }
            let start = draft
                .start
                .as_ref()
                .and_then(|s| s.read(cx).value().parse::<u32>().ok())
                .filter(|&start| start <= 32767)
                .ok_or_else(|| format!("Level {n} must start between 0 and 32767."))?;
            if kind == Gallery::Numbers {
                if text.matches('#').count() != 1 || text.contains('%') || text.chars().count() > 63
                {
                    return Err("Use one # and up to 62 other characters.".into());
                }
                return Ok((
                    "list.define",
                    json!({"levels":library::number_levels(draft.format, &text, start)}),
                ));
            }
            let valid_levels = text.split('%').skip(1).all(|part| {
                let digit = part.chars().next().and_then(|c| c.to_digit(10));
                matches!(digit, Some(k) if k > 0 && k <= n as u32)
            });
            if !valid_levels || !text.contains(&format!("%{n}")) || text.chars().count() > 64 {
                return Err(format!(
                    "Include %{n} for level {n}. Only this and earlier levels are allowed. Limit 64 characters."
                ));
            }
            levels.push(json!({"format":draft.format.ooxml(),"text":text.as_str(),"start":start}));
        }
        let command = if name.is_some() {
            "list.defineStyle"
        } else {
            "list.define"
        };
        Ok((command, json!({"name":name,"levels":levels})))
    }

    pub(super) fn view(
        &self,
        id: WordId,
        kind: Gallery,
        doc: &WordDocument,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let title = if self.name.is_some() {
            "Define New List Style"
        } else {
            kind.define_title()
        };
        let back = action_button(
            "word-list-back",
            "Back to list gallery",
            cx.listener(move |editor, _, w, cx| {
                if editor.words.active == Some(id)
                    && let Some(p) = editor.word_mut().and_then(|t| t.lists.picker.as_mut())
                {
                    p.definition = None;
                    w.focus(&p.focus, cx);
                    cx.notify();
                }
            }),
        )
        .h(px(32.))
        .w_full()
        .justify_start()
        .gap(px(6.))
        .child(icon("chevron-left", 15.))
        .child(title);
        let labeled = |label: &'static str, state: &Entity<InputState>| {
            col()
                .min_w_0()
                .child(div().pl(px(6.)).child(label))
                .child(field(state, false, |i| i.small().aria_label(label)))
        };
        let mut body = col().flex_none().pr(px(6.)).gap(px(6.)).child(back);
        if let Some(name) = &self.name {
            body = body.child(labeled("Style name", name));
        }
        if kind == Gallery::Multi {
            body = body
                .child(div().pl(px(6.)).child("Level"))
                .child(row().children((0..9).map(|index| {
                    let label = (index + 1).to_string();
                    action_button(
                        ("word-list-level", index),
                        format!("Level {label}"),
                        cx.listener(move |editor, _, w, cx| {
                            if editor.words.active == Some(id)
                                && let Some(draft) = editor
                                    .word_mut()
                                    .and_then(|t| t.lists.picker.as_mut()?.definition.as_mut())
                            {
                                draft.active = index;
                                focus(&draft.levels[index].text, w, cx);
                                cx.notify();
                            }
                        }),
                    )
                    .selected(self.active == index)
                    .h(px(30.))
                    .flex_1()
                    .child(label)
                })));
        }
        let draft = &self.levels[self.active];
        if let Some(start) = &draft.start {
            use NumFormat::*;
            let formats = [
                Decimal,
                DecimalZero,
                UpperLetter,
                LowerLetter,
                UpperRoman,
                LowerRoman,
            ];
            body = body
                .child(div().pl(px(6.)).child("Number style"))
                .child(
                    row()
                        .gap(px(2.))
                        .children(formats.into_iter().enumerate().map(|(index, format)| {
                            let sample = format.format(1);
                            action_button(
                                ("word-list-format", index),
                                format.ooxml(),
                                cx.listener(move |editor, _, _, cx| {
                                    if editor.words.active == Some(id)
                                        && let Some(draft) = editor.word_mut().and_then(|t| {
                                            t.lists.picker.as_mut()?.definition.as_mut()
                                        })
                                    {
                                        draft.levels[draft.active].format = format;
                                        cx.notify();
                                    }
                                }),
                            )
                            .outline()
                            .selected(draft.format == format)
                            .flex_1()
                            .h(px(30.))
                            .child(sample)
                        })),
                )
                .child(
                    row()
                        .child(labeled("Number format", &draft.text).flex_1())
                        .child(labeled("Start at", start).w(px(86.))),
                )
                .child(
                    div()
                        .px(px(6.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(if kind == Gallery::Multi && self.active == 0 {
                            "Use %1 for the first level number.".into()
                        } else if kind == Gallery::Multi {
                            format!(
                                "Use %{} for this level and %1 for level 1.",
                                self.active + 1
                            )
                        } else {
                            "Use # for the number, as in (#).".into()
                        }),
                );
        } else {
            body = body.child(labeled("Bullet character", &draft.text)).child(
                row().children(['★', '✓', '◆', '➢', '–', '→'].into_iter().enumerate().map(
                    |(i, ch)| {
                        let field = draft.text.clone();
                        action_button(
                            ("word-bullet-symbol", i),
                            ch.to_string(),
                            cx.listener(move |_, _, w, cx| {
                                field
                                    .update(cx, |input, cx| input.set_value(ch.to_string(), w, cx));
                                cx.notify();
                            }),
                        )
                        .h(px(32.))
                        .flex_1()
                        .text_size(px(18.))
                        .child(ch.to_string())
                    },
                )),
            );
        }
        let command = self.command(kind, doc, cx);
        if let Err(error) = &command {
            body = body.child(
                div()
                    .px(px(6.))
                    .text_size(px(12.))
                    .text_color(c.danger)
                    .child(error.clone()),
            );
        }
        let valid = command.is_ok();
        body.child(
            action_button(
                "word-list-apply",
                "Apply list format",
                cx.listener(move |editor, _, w, cx| {
                    if let Ok((command, params)) = &command {
                        editor.apply_list(id, command, params.clone(), w, cx);
                    }
                }),
            )
            .enabled(valid)
            .primary()
            .h(px(32.))
            .w_full()
            .child("Apply"),
        )
    }
}
