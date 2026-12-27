//! Tool navigation, search and document workflows.
use super::*;

impl Editor {
    pub(super) fn word_tools(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let group = |id, title, body| tab.property_group(id, title, body, cx);
        let tint = |base| {
            if c.dark {
                rgb(base).blend(rgba(0xffffff55))
            } else {
                rgb(base)
            }
        };
        let entry = |panel, id: &'static str, symbol: &'static str, color| {
            let title = panel_title(panel);
            crate::ui::button(id, title, Command::Word(Action::Panel(panel)), cx)
                .reveal_on_focus(&tab.inspector_scroll)
                .w_full()
                .h(px(32.))
                .px(px(4.))
                .gap(px(5.))
                .justify_start()
                .child(::ui::icon(symbol, 16.).text_color(tint(color)))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(::ui::icon("chevron-right", 13.).text_color(c.muted))
        };
        let insert = |button: Button, symbol: &str, label: &'static str| {
            button
                .reveal_on_focus(&tab.inspector_scroll)
                .h(px(32.))
                .min_w_0()
                .flex_1()
                .px(px(4.))
                .gap(px(5.))
                .justify_start()
                .text_size(px(12.))
                .child(::ui::icon(symbol, 15.).text_color(tint(0x8654de)))
                .child(div().truncate().min_w_0().child(label))
        };
        let open = |panel, id: &'static str, symbol| {
            let title = panel_title(panel);
            insert(
                crate::ui::button(id, title, Command::Word(Action::Panel(panel)), cx),
                symbol,
                title,
            )
        };
        let run = |id: &'static str, label, symbol, action, command| {
            insert(
                crate::ui::button(id, label, Command::Word(action), cx)
                    .enabled(tab.command_enabled(command)),
                symbol,
                label,
            )
        };
        let pair = |a: Button, b: Button| row().gap(px(4.)).child(a).child(b);
        let picture = action_button(
            "word-insert-picture",
            "Picture",
            cx.listener(|editor, _, w, cx| editor.pick_word_picture(false, w, cx)),
        )
        .enabled(tab.command_enabled("insert.picture"));
        let gallery = col()
            .child(pair(
                run(
                    "word-insert-blank-page",
                    "Blank page",
                    "file-plus",
                    Action::Run("insert.blankPage"),
                    "insert.blankPage",
                ),
                insert(picture, "image-plus", "Picture"),
            ))
            .child(pair(
                run(
                    "word-insert-page-break",
                    "Page break",
                    "files",
                    Action::Run("insert.pageBreak"),
                    "insert.pageBreak",
                ),
                open(Shapes, "word-panel-shapes", "grid-2x2"),
            ))
            .child(pair(
                open(Table, "word-panel-table", "table"),
                open(Chart, "word-panel-chart", "chart-column"),
            ))
            .child(pair(
                open(TextBox, "word-panel-text-box", "text-cursor-input"),
                open(Link, "word-panel-link", "link-2"),
            ))
            .child(pair(
                open(Notes, "word-panel-notes", "bookmark"),
                run(
                    "word-tools-equation",
                    "Equation",
                    "superscript",
                    Action::InsertEquation,
                    "insert.equation",
                ),
            ))
            .child(row().child(run(
                "word-tools-check-box",
                "Check box",
                "square-check",
                Action::InsertCheckBox,
                "developer.checkBox",
            )));
        crate::ui::section_list()
            .child(group(
                "word-tools-write",
                "Write",
                col()
                    .child(entry(Format, "word-panel-format", "type", 0x2a66dd))
                    .child(entry(DropCap, "word-panel-drop-cap", "drop-cap", 0x2a66dd)),
            ))
            .child(group("word-tools-insert", "Insert", gallery))
            .child(group(
                "word-tools-layout",
                "Layout",
                col()
                    .child(entry(Layout, "word-panel-layout", "scale", 0x078666))
                    .child(entry(Header, "word-panel-header", "panel-bottom", 0x078666))
                    .child(entry(
                        Numbers,
                        "word-panel-numbers",
                        "list-ordered",
                        0x078666,
                    )),
            ))
            .child(group(
                "word-tools-review",
                "Review",
                col()
                    .child(entry(
                        Review,
                        "word-panel-review",
                        "message-square",
                        0xa65c22,
                    ))
                    .child(entry(Proof, "word-panel-proof", "list-checks", 0xa65c22)),
            ))
            .child(group(
                "word-tools-document",
                "Document",
                col()
                    .child(entry(Mail, "word-panel-mail", "user", 0x546474))
                    .child(entry(Live, "word-panel-live", "user-round", 0x546474))
                    .child(entry(Properties, "word-panel-properties", "info", 0x546474)),
            ))
    }

    pub(super) fn word_find_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let session = &tab.session;
        let search = &session.find;
        let text = tab.inspector_find.read(cx).value();
        let matches = (!text.is_empty()
            && search.results_revision == Some((session.rev(), session.sel.drag.end.story))
            && search.query == text.as_str())
        .then_some(search.results.len());
        let status = match matches {
            Some(0) => "No matches".to_string(),
            Some(n) => format!("{} of {n}", search.current + 1),
            None => String::new(),
        };
        let step = |label: &'static str, command, symbol: &'static str, enabled| {
            action_button(
                (ElementId::from("word-find"), label),
                label,
                cx.listener(move |editor, _, w, cx| {
                    let Some(tab) = editor.word() else { return };
                    let query = tab.inspector_find.read(cx).value();
                    if !query.is_empty() {
                        editor.run_word(
                            command,
                            json!({"text":query.as_str(),"special":false}),
                            w,
                            cx,
                        );
                    }
                }),
            )
            .tool_icon(symbol, label)
            .enabled(enabled)
        };
        let can_step = matches.is_some_and(|n| n > 0);
        col()
            .flex_none()
            .px(px(9.))
            .pb(px(6.))
            .child(
                row()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .debug_selector(|| "word-find-input".into())
                            .child(field(&tab.inspector_find, false, |input| {
                                input_height(
                                    input.aria_label("Find in document").cleanable(true),
                                    px(32.),
                                )
                            })),
                    )
                    .child(step("Find", "edit.find", "search", !text.is_empty()))
                    .pr(px(6.)),
            )
            .child(
                row()
                    .px(px(6.))
                    .gap(px(3.))
                    .child(
                        div()
                            .debug_selector(|| "word-find-count".into())
                            .text_color(c.muted)
                            .text_size(px(12.))
                            .flex_1()
                            .child(status),
                    )
                    .child(step(
                        "Previous match",
                        "edit.findPrevious",
                        "chevron-up",
                        can_step,
                    ))
                    .child(step(
                        "Next match",
                        "edit.findNext",
                        "chevron-down",
                        can_step,
                    )),
            )
    }

    pub(super) fn word_find_options(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let option = |id, label, key: &'static str, checked| {
            ::ui::Checkbox::new(
                id,
                label,
                checked,
                cx.listener(move |editor, checked: &bool, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let query = tab.inspector_find.read(cx).value();
                    if query.is_empty() {
                        if key == "matchCase" {
                            tab.session.find.match_case = *checked;
                        } else {
                            tab.session.find.whole_word = *checked;
                        }
                        tab.session.find.results_revision = None;
                        cx.notify();
                    } else {
                        editor.run_word(
                            "edit.find",
                            json!({"text":query.as_str(),"special":false,(key):*checked}),
                            w,
                            cx,
                        );
                    }
                }),
            )
            .h(px(32.))
            .text_size(px(13.))
        };
        tab.property_group(
            "word-find-options",
            "Search options",
            col()
                .child(option(
                    "word-find-case",
                    "Match case",
                    "matchCase",
                    tab.session.find.match_case,
                ))
                .child(option(
                    "word-find-whole",
                    "Whole words only",
                    "wholeWord",
                    tab.session.find.whole_word,
                )),
            cx,
        )
    }

    pub(super) fn word_proof_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let session = &tab.session;
        let current = tab
            .proof
            .as_ref()
            .filter(|(rev, sel, _)| *rev == session.rev() && sel == &session.sel);
        let has_issue = current.is_some_and(|(_, _, issue)| issue["done"] != true);
        let check = crate::ui::button(
            "word-proof-check",
            if has_issue {
                "Next issue"
            } else {
                "Check spelling and grammar"
            },
            Command::Word(Action::Run("review.spelling")),
            cx,
        )
        .enabled(tab.command_enabled("review.spelling"))
        .primary()
        .h(px(32.))
        .px(px(10.))
        .gap(px(7.))
        .font_weight(FontWeight::MEDIUM)
        .w_full();
        let check = if has_issue {
            check
                .child("Next issue")
                .child(::ui::icon("arrow-right", 14.))
        } else {
            check
                .child(::ui::icon("list-checks", 15.))
                .child("Check document")
        };
        let mut body = col().px(px(10.)).py(px(8.)).gap(px(12.)).text_size(px(13.));
        if let Some((_, _, issue)) = current {
            if issue["done"] == true {
                body = body.child(
                    row()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(c.line)
                        .bg(c.soft)
                        .px(px(10.))
                        .py(px(10.))
                        .gap(px(8.))
                        .child(::ui::icon("circle-check", 16.).text_color(c.primary))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child("No issues found"),
                        ),
                );
            } else {
                let is_spelling = issue["kind"] == "spelling";
                let kind = if is_spelling { "Spelling" } else { "Grammar" };
                let issue_color = if is_spelling { c.danger } else { rgb(0x2563eb) };
                let selection = issue["text"].as_str().unwrap_or_default().to_string();
                let message = issue["message"]
                    .as_str()
                    .unwrap_or("Check the selection")
                    .to_string();
                let progress = issue["index"]
                    .as_u64()
                    .zip(issue["total"].as_u64())
                    .filter(|&(_, total)| total > 0)
                    .map(|(index, total)| {
                        if issue["more"] == true {
                            format!("{index} of {total}+")
                        } else {
                            format!("{index} of {total}")
                        }
                    });
                let before = issue["context"]["before"].as_str().unwrap_or_default();
                let after = issue["context"]["after"].as_str().unwrap_or_default();
                let has_context = !before.trim().is_empty() || !after.trim().is_empty();

                let header = row()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(7.))
                                    .rounded(px(999.))
                                    .bg(issue_color),
                            )
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(kind)),
                    )
                    .when_some(progress, |r, badge| {
                        r.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded(px(999.))
                                .bg(c.tint)
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(badge),
                        )
                    });

                let mut card = col()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.soft)
                    .px(px(10.))
                    .py(px(8.))
                    .gap(px(6.));
                if !selection.is_empty() {
                    card = card.child(
                        div().flex().child(
                            div()
                                .max_w_full()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(14.))
                                .pb(px(1.))
                                .border_b_2()
                                .border_color(issue_color)
                                .child(selection.clone()),
                        ),
                    );
                }
                if has_context && !selection.is_empty() {
                    let snippet = format!("{before}{selection}{after}");
                    let highlight = HighlightStyle {
                        color: Some(c.fg.into()),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.5),
                            color: Some(issue_color.into()),
                            wavy: false,
                        }),
                        ..Default::default()
                    };
                    let range = before.len()..before.len() + selection.len();
                    card = card.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(StyledText::new(snippet).with_highlights([(range, highlight)])),
                    );
                }
                card = card.child(div().text_size(px(12.)).text_color(c.muted).child(message));
                body = body.child(col().gap(px(6.)).child(header).child(card));

                let mut chips = div().flex().flex_wrap().gap(px(6.));
                let replacements = issue["suggestions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str);
                let mut empty = true;
                for (index, text) in replacements.enumerate() {
                    empty = false;
                    let replacement = text.to_owned();
                    let rev = session.rev();
                    let sel = session.sel.clone();
                    let id = self.words.active;
                    let label = if text.is_empty() {
                        "Delete selection".to_owned()
                    } else {
                        text.to_owned()
                    };
                    let accessible = if text.is_empty() {
                        label.clone()
                    } else {
                        format!("Replace with {text}")
                    };
                    chips = chips.child(
                        action_button(
                            ("word-suggestion", index),
                            accessible,
                            cx.listener(move |editor, _, w, cx| {
                                if editor.words.active == id
                                    && editor.word().is_some_and(|t| {
                                        t.session.rev() == rev && t.session.sel == sel
                                    })
                                {
                                    editor.run_word(
                                        "review.applySuggestion",
                                        json!({"text":replacement}),
                                        w,
                                        cx,
                                    );
                                    editor.run_word("review.spelling", json!({}), w, cx);
                                }
                            }),
                        )
                        .enabled(tab.command_enabled("review.applySuggestion"))
                        .reveal_on_focus(&tab.inspector_scroll)
                        .h(px(30.))
                        .px(px(10.))
                        .max_w_full()
                        .outline()
                        .child(div().min_w_0().truncate().child(label)),
                    );
                }
                let suggestions = col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.muted)
                            .child("Suggestions"),
                    )
                    .child(if empty {
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("No suggestions available.")
                            .into_any_element()
                    } else {
                        chips.into_any_element()
                    });
                body = body.child(suggestions);

                if is_spelling && !selection.is_empty() {
                    let rev = session.rev();
                    let sel = session.sel.clone();
                    let id = self.words.active;
                    let ignore_word = selection.clone();
                    let ignore = action_button(
                        "word-proof-ignore",
                        "Ignore all occurrences",
                        cx.listener(move |editor, _, w, cx| {
                            if editor.words.active == id
                                && editor
                                    .word()
                                    .is_some_and(|t| t.session.rev() == rev && t.session.sel == sel)
                            {
                                editor.run_word(
                                    "review.ignoreAll",
                                    json!({"word": ignore_word}),
                                    w,
                                    cx,
                                );
                                editor.run_word("review.spelling", json!({}), w, cx);
                            }
                        }),
                    )
                    .enabled(tab.command_enabled("review.ignoreAll"))
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .h(px(30.))
                    .px(px(9.))
                    .gap(px(6.))
                    .text_size(px(12.))
                    .child(::ui::icon("eye-off", 14.))
                    .child("Ignore all");

                    let mut actions = div().flex().flex_wrap().gap(px(6.)).child(ignore);
                    if !selection.trim().is_empty() && !selection.contains(char::is_whitespace) {
                        let rev = session.rev();
                        let sel = session.sel.clone();
                        let id = self.words.active;
                        let dict_word = selection.clone();
                        let add = action_button(
                            "word-proof-add",
                            "Add to dictionary",
                            cx.listener(move |editor, _, w, cx| {
                                if editor.words.active == id
                                    && editor.word().is_some_and(|t| {
                                        t.session.rev() == rev && t.session.sel == sel
                                    })
                                {
                                    editor.run_word(
                                        "review.addToDictionary",
                                        json!({"word": dict_word}),
                                        w,
                                        cx,
                                    );
                                    editor.run_word("review.spelling", json!({}), w, cx);
                                }
                            }),
                        )
                        .enabled(tab.command_enabled("review.addToDictionary"))
                        .reveal_on_focus(&tab.inspector_scroll)
                        .outline()
                        .h(px(30.))
                        .px(px(9.))
                        .gap(px(6.))
                        .text_size(px(12.))
                        .child(::ui::icon("bookmark-plus", 14.))
                        .child("Add to dictionary");
                        actions = actions.child(add);
                    }
                    body = body.child(actions);
                }
            }
        }
        body.child(check.reveal_on_focus(&tab.inspector_scroll))
    }

    pub(super) fn word_mail_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let list = &tab.session.merge;
        let count = list.rows.len();
        let recipients = col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(match count {
                        0 => "Choose a CSV file with one row per recipient.".into(),
                        1 => "1 recipient".into(),
                        n => format!("{n} recipients"),
                    }),
            )
            .child(
                action_button(
                    "word-recipients",
                    "Choose recipient list",
                    cx.listener(|editor, _, w, cx| editor.pick_recipients(w, cx)),
                )
                .enabled(!tab.storage.read_only())
                .outline()
                .labeled(
                    "folder-open",
                    if count == 0 {
                        "Open CSV…"
                    } else {
                        "Change list…"
                    },
                ),
            );
        crate::ui::section_list()
            .child(tab.property_group("word-merge-recipients", "Recipients", recipients, cx))
            .when(count > 0, |panel| {
                let fields =
                    col().children(list.headers.iter().enumerate().map(|(index, name)| {
                        let field = name.clone();
                        let tip = format!("Insert {name}");
                        action_button(
                            ("word-merge-field", index),
                            tip.clone(),
                            cx.listener(move |editor, _, w, cx| {
                                editor.run_word(
                                    "mailings.insertField",
                                    json!({"field":field}),
                                    w,
                                    cx,
                                );
                            }),
                        )
                        .enabled(tab.command_enabled("mailings.insertField"))
                        .reveal_on_focus(&tab.inspector_scroll)
                        .tip(tip)
                        .h(px(32.))
                        .px(px(6.))
                        .gap(px(6.))
                        .justify_start()
                        .child(::ui::icon("plus", 15.))
                        .child(div().min_w_0().truncate().child(name.clone()))
                    }));
                panel.child(tab.property_group("word-merge-fields", "Insert field", fields, cx))
            })
    }

    pub(super) fn merge_footer(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        col().flex_none().px(px(15.)).py(px(10.)).child(
            action_button(
                "word-merge",
                "Create letters in a new tab",
                cx.listener(|editor, _, w, cx| editor.create_letters(w, cx)),
            )
            .primary()
            .enabled(!tab.storage.read_only())
            .tip("Create letters in a new tab")
            .labeled("files", "Create letters"),
        )
    }

    pub(super) fn live_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let description =
            |text: &'static str| div().text_size(px(12.)).text_color(c.muted).child(text);
        let body = col().gap(px(7.));
        if let Some(live) = &tab.live {
            let shared = body
                .child(
                    row()
                        .gap(px(6.))
                        .child(::ui::icon("folder-open", 16.))
                        .child(
                            div()
                                .truncate()
                                .min_w_0()
                                .child(document::name(&live.folder)),
                        ),
                )
                .child(description(
                    "Changes sync to Working.docx. Saving a separate copy ends live editing.",
                ))
                .child(
                    action_button(
                        "word-live-leave",
                        "Leave live editing",
                        cx.listener(|editor, _, _, cx| {
                            if let Some(tab) = editor.word_mut() {
                                tab.live = None;
                                tab.session.dirty = true;
                                cx.notify();
                            }
                        }),
                    )
                    .outline()
                    .labeled("x", "Leave live editing"),
                );
            return tab.property_group("word-live-active", "Shared folder", shared, cx);
        }
        let shared = body
            .child(description(
                "Everyone with access to the shared folder can read the copy.",
            ))
            .child(
                action_button(
                    "word-live-create",
                    "Start live copy",
                    cx.listener(|editor, _, w, cx| editor.choose_live(true, w, cx)),
                )
                .enabled(!tab.storage.read_only())
                .primary()
                .labeled("copy-plus", "Start live copy…"),
            )
            .child(
                action_button(
                    "word-live-join",
                    "Join live folder",
                    cx.listener(|editor, _, w, cx| editor.choose_live(false, w, cx)),
                )
                .outline()
                .labeled("folder-open", "Join live folder…"),
            );
        tab.property_group("word-live-shared", "Shared folder", shared, cx)
    }
}
