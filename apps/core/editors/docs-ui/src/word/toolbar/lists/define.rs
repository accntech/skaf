//! Keep drafts in the popover. Only Apply commits a document edit.
use super::*;
use gpui_component::Sizable as _;

pub(super) const STYLE_TITLE: &str = "New list style";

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

fn input<Editor: crate::Host>(
    value: &str,
    id: WordId,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Entity<InputState> {
    let field = cx.new(|cx| InputState::new(w, cx).default_value(value.to_owned()));
    cx.subscribe_in(&field, w, move |editor, _, event, w, cx| {
        if editor.active_word() != Some(id) {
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
    pub(super) fn new<Editor: crate::Host>(
        kind: Gallery,
        named: bool,
        id: WordId,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let name = named.then(|| {
            let name = input("", id, w, cx);
            name.update(cx, |state, cx| state.set_placeholder("Style name", w, cx));
            name
        });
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

    fn preview(&self, kind: Gallery, cx: &App) -> [String; 3] {
        let levels = self
            .levels
            .iter()
            .map(|draft| {
                let value = draft.text.read(cx).value();
                let text: String = value.chars().take(64).collect();
                Level {
                    format: draft.format,
                    text: if kind == Gallery::Numbers {
                        text.replace('#', "%1")
                    } else {
                        text
                    },
                    start: draft
                        .start
                        .as_ref()
                        .and_then(|field| field.read(cx).value().parse().ok())
                        .filter(|&n| n <= 32767)
                        .unwrap_or(1),
                    ..Default::default()
                }
            })
            .collect();
        let mut numbering = skaf_docs::doc::numbering::Numbering::default();
        let mut counters = Counters::default();
        let Ok(num) = numbering.try_add_levels(None, levels) else {
            return Default::default();
        };
        let index = NumberingIndex::new(&numbering);
        let first = self.active.saturating_sub(2);
        std::array::from_fn(|i| {
            let level = if kind == Gallery::Multi {
                (first + i) as u8
            } else {
                0
            };
            counters
                .next_label_indexed(&index, num, level)
                .map(|(label, _)| label)
                .unwrap_or_default()
        })
    }

    fn choices<Editor: crate::Host>(
        &self,
        id: WordId,
        kind: Gallery,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let target = MenuTarget {
            tab: id,
            editor: cx.weak_entity(),
        };
        let chooser = |key, label, value| {
            ::ui::chrome::toolbar_dropdown(key, label, value, px(126.), true)
                .w_full()
                .h(px(28.))
        };
        let mut controls = col().flex_1().gap(px(6.));
        if kind == Gallery::Multi {
            let active = self.active;
            let target = target.clone();
            controls = controls.child(
                chooser(
                    "word-list-level",
                    "List level",
                    format!("Level {}", active + 1),
                )
                .choice_menu(move |menu, _, _| {
                    let mut menu = menu
                        .accessibility_label("List level")
                        .max_h(px(280.))
                        .scrollable(true);
                    for index in 0..9 {
                        let select = target.apply(move |e, w, cx| {
                            if let Some(draft) = e
                                .word_mut()
                                .and_then(|t| t.lists.picker.as_mut()?.definition.as_mut())
                            {
                                draft.active = index;
                                focus(&draft.levels[index].text, w, cx);
                                cx.notify();
                            }
                        });
                        menu = menu.item(
                            PopupMenuItem::new(format!("Level {}", index + 1))
                                .checked(index == active)
                                .on_click(move |_, w, cx| select(w, cx)),
                        );
                    }
                    menu
                }),
            );
        }
        use NumFormat::*;
        let formats = [
            Decimal,
            DecimalZero,
            UpperLetter,
            LowerLetter,
            UpperRoman,
            LowerRoman,
        ];
        let sample = |format: NumFormat| [1, 2, 3].map(|n| format.format(n)).join(", ");
        let selected = self.levels[self.active].format;
        controls = controls.child(
            chooser("word-list-format", "Number style", sample(selected)).choice_menu(
                move |menu, _, _| {
                    let mut menu = menu.accessibility_label("Number style");
                    for format in formats {
                        let select = target.apply(move |e, _, cx| {
                            if let Some(draft) = e
                                .word_mut()
                                .and_then(|t| t.lists.picker.as_mut()?.definition.as_mut())
                            {
                                draft.levels[draft.active].format = format;
                                cx.notify();
                            }
                        });
                        menu = menu.item(
                            PopupMenuItem::new(sample(format))
                                .checked(format == selected)
                                .on_click(move |_, w, cx| select(w, cx)),
                        );
                    }
                    menu
                },
            ),
        );
        row()
            .px(px(6.))
            .gap(px(12.))
            .child(
                div()
                    .relative()
                    .w(px(94.))
                    .h(px(62.))
                    .flex_none()
                    .squircle_frame(surface::CONTROL, c.soft, c.line)
                    .child(
                        paper_sample(&self.preview(kind, cx), kind == Gallery::Multi, false, c)
                            .px(px(10.)),
                    ),
            )
            .child(controls)
    }

    pub(super) fn view<Editor: crate::Host>(
        &self,
        id: WordId,
        kind: Gallery,
        doc: &WordDocument,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let title = if self.name.is_some() {
            STYLE_TITLE
        } else {
            kind.define_title()
        };
        let back = action_button(
            "word-list-back",
            "Back to list gallery",
            cx.listener(move |editor, _, w, cx| {
                if editor.active_word() == Some(id)
                    && let Some(p) = editor.word_mut().and_then(|t| t.lists.picker.as_mut())
                {
                    p.definition = None;
                    w.focus(&p.focus, cx);
                    cx.notify();
                }
            }),
        )
        .h(px(28.))
        .w_full()
        .justify_start()
        .gap(px(6.))
        .child(icon("chevron-left", 15.))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title);
        let caption = |label: &'static str| {
            div()
                .pl(px(6.))
                .text_color(c.muted)
                .text_size(px(12.))
                .line_height(px(16.))
                .child(label)
        };
        let labeled = |label: &'static str, state: &Entity<InputState>| {
            col()
                .min_w_0()
                .child(caption(label))
                .child(field(state, false, |i| i.small().aria_label(label)))
        };
        let mut body = col().flex_none().gap(px(6.)).child(back);
        if let Some(name) = &self.name {
            body = body.child(field(name, false, |i| i.small().aria_label("Style name")));
        }
        let draft = &self.levels[self.active];
        if let Some(start) = &draft.start {
            body = body.child(self.choices(id, kind, c, cx)).child(
                row()
                    .child(labeled("Number format", &draft.text).flex_1())
                    .child(
                        col().w(px(94.)).child(caption("Start at")).child(
                            ::ui::NumberControl::new(start, "Start at", "")
                                .height(px(28.))
                                .range(0., 32767., 1.)
                                .fallback(1.)
                                .build()
                                .debug_selector(|| "word-list-start-at".into()),
                        ),
                    ),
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
        let empty_name = self
            .name
            .as_ref()
            .is_some_and(|name| name.read(cx).value().is_empty());
        let hint = match kind {
            Gallery::Multi if self.active > 0 => {
                format!("%{} for this level, %1 for level 1.", self.active + 1)
            }
            Gallery::Multi => "Use %1 for level 1.".into(),
            Gallery::Numbers => "Use # for the number.".into(),
            Gallery::Bullets => "One character".into(),
        };
        let message = div()
            .pl(px(6.))
            .flex_1()
            .min_w_0()
            .text_size(px(12.))
            .line_height(px(16.));
        let message = match &command {
            Err(error) if !empty_name => message.text_color(c.danger).child(error.clone()),
            _ => message.text_color(c.muted).child(hint),
        };
        let valid = command.is_ok();
        body.child(div().mx(px(6.)).h(px(1.)).bg(c.line)).child(
            row()
                .gap(px(6.))
                .pr(px(6.))
                .pb(px(2.))
                .child(message)
                .child(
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
                    .h(px(30.))
                    .w(px(68.))
                    .child("Apply"),
                ),
        )
    }
}
