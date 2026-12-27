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
        use crate::word::proofing::PROOF_ROW_HEIGHT;
        use gpui_component::{menu::MenuSurfaces, scroll::Scrollbar};
        use skaf_docs::proofing::ProofKind;

        let c = self.colors();
        let panel = &self.words.proof;
        let mut body = col()
            .px(px(12.))
            .py(px(12.))
            .gap(px(12.))
            .text_size(px(13.));
        let Some(request) = panel.request else {
            return body;
        };
        let next = if panel.can_continue() {
            "Continue review"
        } else {
            "Next issue"
        };
        let next_button = || {
            action_button(
                "word-proof-next",
                next,
                cx.listener(move |editor, _, w, cx| editor.next_proof_row(request, w, cx)),
            )
            .enabled(tab.command_enabled("review.spelling"))
            .reveal_on_focus(&tab.inspector_scroll)
            .outline()
            .h(px(30.))
            .px(px(7.))
            .gap(px(4.))
            .text_size(px(12.))
            .child(next)
            .child(::ui::icon("arrow-right", 13.))
        };
        let count = panel.report.as_ref().map(|report| report.issues.len());
        if let Some(report) = &panel.report
            && let Some(first) = report.issues.first()
        {
            let count = report.issues.len();
            let mixed = report.issues.iter().any(|issue| issue.kind != first.kind);
            let caption = if report.more {
                "Issues"
            } else {
                match (mixed, first.kind, count) {
                    (false, ProofKind::Spelling, 1) => "Spelling issue",
                    (false, ProofKind::Spelling, _) => "Spelling issues",
                    (false, ProofKind::Grammar, 1) => "Grammar issue",
                    (false, ProofKind::Grammar, _) => "Grammar issues",
                    _ => "Issues found",
                }
            };
            let total = if report.more {
                format!("{count}+")
            } else {
                count.to_string()
            };
            body = body.child(
                row()
                    .debug_selector(|| "word-proof-status".into())
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        col()
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .line_height(px(25.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(total),
                            )
                            .child(div().text_size(px(11.)).text_color(c.muted).child(caption)),
                    )
                    .child(next_button()),
            );
            let visible = count.min(5);
            let overflowing = count > visible;
            let height = PROOF_ROW_HEIGHT * (visible as f32 + if overflowing { 0.5 } else { 0. });
            let items = gpui::uniform_list(
                "word-proof-list",
                count,
                cx.processor(move |editor, range: std::ops::Range<usize>, _, cx| {
                    editor.proof_issue_rows(request, range, mixed, cx)
                }),
            )
            .track_scroll(&panel.scroll)
            .size_full();
            let scroll = &panel.scroll.0.borrow().base_handle;
            body = body.child(
                col()
                    .relative()
                    .overflow_hidden()
                    .h(height)
                    .when(overflowing, |list| list.pr(px(7.)))
                    .child(::ui::smooth_scroll_with(items, scroll))
                    .when(overflowing, |list| {
                        let scrollbar = (cx.global::<MenuSurfaces>().scrollbar)(
                            Scrollbar::vertical(scroll).mode(ScrollbarMode::Hover),
                            cx,
                        );
                        list.child(scrollbar)
                    }),
            );
            if report.more {
                body = body.child(
                    div()
                        .text_size(px(11.))
                        .text_color(c.muted)
                        .child(format!("Showing the first {count} issues")),
                );
            }
        } else {
            let checking = count.is_none();
            let (icon, status) = if checking {
                ("list-checks", "Checking…")
            } else {
                ("circle-check", "No issues found")
            };
            body = body.child(
                row()
                    .debug_selector(|| "word-proof-status".into())
                    .flex_wrap()
                    .justify_between()
                    .gap(px(8.))
                    .rounded(px(8.))
                    .bg(c.soft)
                    .p(px(9.))
                    .child(
                        row()
                            .gap(px(7.))
                            .child(::ui::icon(icon, 16.).text_color(c.muted))
                            .child(div().font_weight(FontWeight::MEDIUM).child(status)),
                    )
                    .when(panel.selected.is_some(), |status| {
                        status.child(next_button())
                    }),
            );
        }

        if let Some(selected) = &panel.selected {
            if let Some(issue) = &panel.detail {
                let progress = panel.selected_row().zip(count).map(|(row, count)| {
                    let suffix = if panel.report.as_ref().is_some_and(|report| report.more) {
                        "+"
                    } else {
                        ""
                    };
                    format!("{} of {count}{suffix}", row + 1)
                });
                body = body.child(self.word_proof_detail(tab, selected, issue, progress, cx));
            } else {
                body = body.child(
                    div()
                        .border_t_1()
                        .border_color(c.line)
                        .pt(px(10.))
                        .text_color(c.muted)
                        .child("Loading suggestions…"),
                );
            }
        }
        body
    }

    fn word_proof_detail(
        &self,
        tab: &WordTab,
        selected: &crate::word::proofing::DetailRequest,
        issue: &Value,
        progress: Option<String>,
        cx: &Context<Self>,
    ) -> Div {
        use crate::word::proofing::CommandTarget;
        let c = self.colors();
        let spelling = issue["kind"] == "spelling";
        let kind = if spelling { "Spelling" } else { "Grammar" };
        let mark = if spelling { c.danger } else { c.primary };
        let text = issue["text"].as_str().unwrap_or_default();
        let before = issue["context"]["before"].as_str().unwrap_or_default();
        let after = issue["context"]["after"].as_str().unwrap_or_default();
        let mut detail = col()
            .debug_selector(|| "word-proof-detail".into())
            .rounded(px(8.))
            .border_1()
            .border_color(c.line)
            .gap(px(10.))
            .p(px(10.))
            .child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(kind),
                    )
                    .when_some(progress, |row, progress| {
                        row.child(div().text_size(px(11.)).text_color(c.muted).child(progress))
                    }),
            );
        if !text.is_empty() {
            let highlight = HighlightStyle {
                color: Some(c.fg.into()),
                font_weight: Some(FontWeight::SEMIBOLD),
                underline: Some(UnderlineStyle {
                    thickness: px(1.5),
                    color: Some(mark.into()),
                    wavy: spelling,
                }),
                ..Default::default()
            };
            let range = before.len()..before.len() + text.len();
            detail = detail.child(
                div()
                    .rounded(px(5.))
                    .bg(c.soft)
                    .text_color(c.muted)
                    .p(px(8.))
                    .line_height(relative(1.5))
                    .child(
                        StyledText::new(format!("{before}{text}{after}"))
                            .with_highlights([(range, highlight)]),
                    ),
            );
        }
        if !spelling && let Some(message) = issue["message"].as_str() {
            detail = detail.child(
                div()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(message.to_owned()),
            );
        }
        let mut suggestions = issue["suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .enumerate()
            .peekable();
        if suggestions.peek().is_none() {
            detail = detail.child(
                div()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child("No suggestions available"),
            );
        } else {
            let choices = div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(suggestions.map(|(index, text)| {
                    let replacement = text.to_owned();
                    let selected = selected.clone();
                    let (label, accessible) = if text.is_empty() {
                        ("Delete selection".to_owned(), "Delete selection".to_owned())
                    } else {
                        (text.to_owned(), format!("Replace with {text}"))
                    };
                    let button = action_button(
                        ("word-suggestion", index),
                        accessible,
                        cx.listener(move |editor, _, w, cx| {
                            editor.run_proof_action(
                                CommandTarget::Replace(selected.clone(), replacement.clone()),
                                w,
                                cx,
                            );
                        }),
                    )
                    .enabled(tab.command_enabled("review.applySuggestion"))
                    .reveal_on_focus(&tab.inspector_scroll)
                    .h(px(30.))
                    .px(px(9.))
                    .max_w_full()
                    .child(div().min_w_0().truncate().child(label));
                    if index == 0 {
                        button.primary()
                    } else {
                        button.outline()
                    }
                }));
            detail = detail.child(
                col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Suggestions"),
                    )
                    .child(choices),
            );
        }
        if spelling && !text.is_empty() {
            let dictionary_button = |id, label, icon, save| {
                let selected = selected.clone();
                action_button(
                    id,
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        editor.run_proof_action(
                            CommandTarget::Dictionary(selected.clone(), save),
                            w,
                            cx,
                        );
                    }),
                )
                .enabled(tab.command_enabled(if save {
                    "review.addToDictionary"
                } else {
                    "review.ignoreAll"
                }))
                .reveal_on_focus(&tab.inspector_scroll)
                .h(px(28.))
                .px(px(4.))
                .gap(px(4.))
                .text_size(px(12.))
                .child(::ui::icon(icon, 13.))
                .child(label)
            };
            detail = detail.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(c.line)
                    .pt(px(4.))
                    .child(dictionary_button(
                        "word-proof-ignore",
                        "Ignore all",
                        "eye-off",
                        false,
                    ))
                    .when(
                        !text.trim().is_empty() && !text.contains(char::is_whitespace),
                        |actions| {
                            actions.child(dictionary_button(
                                "word-proof-add",
                                "Add to dictionary",
                                "bookmark-plus",
                                true,
                            ))
                        },
                    ),
            );
        }
        detail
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
