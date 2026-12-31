//! Tool navigation, search and document workflows.
use super::*;

pub(in crate::word) trait WordInspectorActionsExt: crate::Host {
    fn word_tools(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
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
        let can_manage_password = tab.check_can_manage_password().is_ok();
        let has_password = tab.storage.is_encrypted();
        let password_label = if has_password {
            "Change password"
        } else {
            "Set password"
        };
        let password_action = |id, label, symbol, action| {
            crate::ui::button(id, label, Command::Word(action), cx)
                .enabled(can_manage_password)
                .reveal_on_focus(&tab.inspector_scroll)
                .w_full()
                .h(px(32.))
                .px(px(4.))
                .gap(px(5.))
                .justify_start()
                .child(::ui::icon(symbol, 16.).text_color(tint(0x546474)))
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        let picture = action_button(
            "word-insert-picture",
            "Picture",
            cx.listener(|editor, _, w, cx| editor.pick_word_picture(false, w, cx)),
        )
        .enabled(tab.command_enabled("insert.picture"));
        let gallery = div()
            .grid()
            .grid_cols(2)
            .gap_x(px(4.))
            .child(run(
                "word-insert-blank-page",
                "Blank page",
                "file-plus",
                Action::Run("insert.blankPage"),
                "insert.blankPage",
            ))
            .child(insert(picture, "image-plus", "Picture"))
            .child(run(
                "word-insert-qr-code",
                "QR code",
                "qr-code",
                Action::InsertQrCode,
                "insert.qrCode",
            ))
            .child(run(
                "word-insert-page-break",
                "Page break",
                "files",
                Action::Run("insert.pageBreak"),
                "insert.pageBreak",
            ))
            .child(open(Shapes, "word-panel-shapes", "grid-2x2"))
            .child(open(Table, "word-panel-table", "table"))
            .child(open(Chart, "word-panel-chart", "chart-column"))
            .child(open(TextBox, "word-panel-text-box", "text-cursor-input"))
            .child(open(Link, "word-panel-link", "link-2"))
            .child(open(Notes, "word-panel-notes", "bookmark"))
            .child(run(
                "word-tools-equation",
                "Equation",
                "equation",
                Action::InsertEquation,
                "insert.equation",
            ))
            .child(run(
                "word-tools-check-box",
                "Check box",
                "square-check",
                Action::InsertCheckBox,
                "developer.checkBox",
            ));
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
                    .child(entry(Mail, "word-panel-mail", "autofill", 0x546474))
                    .child(entry(Live, "word-panel-live", "monitor-pen", 0x546474))
                    .child(entry(Properties, "word-panel-properties", "info", 0x546474)),
            ))
            .child(group(
                "word-tools-security",
                "Security",
                col()
                    .child(password_action(
                        "word-set-password",
                        password_label,
                        "lock-keyhole",
                        Action::Protect,
                    ))
                    .when(has_password, |group| {
                        group.child(password_action(
                            "word-remove-password",
                            "Remove password",
                            "lock-open",
                            Action::RemovePassword,
                        ))
                    }),
            ))
    }

    fn word_find_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let search = &tab.session.find;
        let searching = tab.find_ui.pending_inspector_find.is_some();
        let matches = tab.sidebar_find_matches(cx).map(<[_]>::len);
        let status = match matches {
            Some(0) => "No matches".to_string(),
            Some(n) => format!("{} of {n}", search.current + 1),
            None if searching => "Searching…".to_string(),
            None => String::new(),
        };
        let can_step = matches.is_some_and(|n| n > 0);
        let replacing = tab.find_ui.fuzzy_before_replace.is_some();
        let step = |label: &'static str, command, symbol: &'static str| {
            action_button(
                (ElementId::from("word-find"), label),
                label,
                cx.listener(move |editor, _, w, cx| {
                    let Some(tab) = editor.word() else { return };
                    let query = tab.find_ui.inspector_find.read(cx).value();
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
            .enabled(can_step)
        };
        crate::ui::find_sidebar_controls(
            &tab.find_ui.inspector_find,
            status,
            searching,
            step("Previous match", "edit.findPrevious", "chevron-up"),
            step("Next match", "edit.findNext", "chevron-down"),
            c,
        )
        .when(replacing, |panel| {
            let replace = |id, label, command, enabled| {
                action_button(
                    id,
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        let Some(tab) = editor.word().filter(|tab| {
                            tab.inspector
                                && tab.panel == DocsPanel::Find
                                && tab.find_ui.fuzzy_before_replace.is_some()
                                && tab.find_ui.pending_inspector_find.is_none()
                        }) else {
                            return;
                        };
                        let query = tab.find_ui.inspector_find.read(cx).value();
                        if query.is_empty() {
                            return;
                        }
                        let replacement = tab.find_ui.replacement.read(cx).value();
                        let params = json!({
                            "text": query.as_str(),
                            "with": replacement.as_str(),
                            "special": false,
                        });
                        editor.apply_word(command, params, false, w, cx);
                    }),
                )
                .outline()
                .enabled(enabled)
                .h(px(28.))
                .px(px(8.))
                .text_size(px(12.))
                .child(label)
            };
            panel
                .child(
                    ::ui::field(&tab.find_ui.replacement, false, |input| {
                        ::ui::input_height(
                            input
                                .aria_label("Replace with")
                                .text_size(::ui::SEARCH_TEXT_SIZE),
                            px(32.),
                        )
                    })
                    .debug_selector(|| "word-replacement-field".into()),
                )
                .child(
                    row()
                        .gap(px(6.))
                        .on_action(
                            cx.listener(|editor, _: &gpui_component::input::Undo, w, cx| {
                                editor.dispatch(Command::Undo, w, cx);
                            }),
                        )
                        .child(replace(
                            "word-replace-match",
                            "Replace",
                            "edit.replace",
                            can_step && tab.command_enabled("edit.replace"),
                        ))
                        .child(
                            replace(
                                "word-replace-all",
                                "Replace all",
                                "edit.replaceAll",
                                !searching
                                    && !tab.find_ui.inspector_find.read(cx).value().is_empty()
                                    && tab.command_enabled("edit.replaceAll"),
                            )
                            .tip("Replace all matches across the document"),
                        ),
                )
        })
    }

    fn word_find_options(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let option = |id, label, key: &'static str, checked| {
            ::ui::Checkbox::new(
                id,
                label,
                checked,
                cx.listener(move |editor, checked: &bool, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    tab.find_ui.pending_inspector_find = None;
                    let query = tab.find_ui.inspector_find.read(cx).value();
                    if query.is_empty() {
                        match key {
                            "matchCase" => tab.session.find.match_case = *checked,
                            "wholeWord" => tab.session.find.whole_word = *checked,
                            _ => tab.session.find.fuzzy = *checked,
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
                ))
                .when(tab.find_ui.fuzzy_before_replace.is_none(), |options| {
                    options.child(option(
                        "word-find-fuzzy",
                        "Fuzzy search",
                        "fuzzy",
                        tab.session.find.fuzzy,
                    ))
                }),
            cx,
        )
    }

    fn word_proof_panel(&self, tab: &WordTab, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use crate::word::proofing::ProofFilter;
        use ::ui::surface::{self, SurfaceExt as _};
        use gpui_component::{menu::MenuSurfaces, scroll::Scrollbar};
        use skaf_docs::proofing::ProofKind;

        let c = self.colors();
        let panel = &self.words().proof;
        let mut body = col()
            .flex_1()
            .min_h_0()
            .pt(px(4.))
            .pb(px(8.))
            .gap(px(10.))
            .text_size(px(13.));
        let Some(request) = panel.request else {
            return body;
        };
        let (next_label, next_tip) = if panel.can_continue() {
            ("Continue", "Continue review")
        } else {
            ("Next", "Next issue")
        };
        let updating = panel
            .report
            .as_ref()
            .is_some_and(|report| report.request != request);
        let can_review =
            tab.command_enabled("review.spelling") && (!updating || panel.can_continue());
        let total_count = panel
            .report
            .as_ref()
            .map_or(0, |report| report.issues.len());
        let filtered_count = panel
            .report
            .as_ref()
            .map_or(0, |report| report.count_for(panel.filter));
        let has_review = filtered_count > 0 || panel.selected.is_some();
        let status = if updating {
            "Updating…".into()
        } else if panel.report.is_none() {
            "Checking…".into()
        } else if panel.report.as_ref().is_some_and(|report| report.more) {
            format!("{filtered_count}+ issues left")
        } else {
            match filtered_count {
                0 => "No issues found".into(),
                1 => "1 issue left".into(),
                _ => format!("{filtered_count} issues left"),
            }
        };
        let can_next = panel.can_continue() || panel.adjacent(true).is_some();

        // Top status & stepping bar.
        body = body.child(
            row()
                .debug_selector(|| "word-proof-status".into())
                .flex_none()
                .h(px(26.))
                .items_center()
                .justify_between()
                .px(px(12.))
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(status),
                )
                .when(has_review, |status| {
                    status.child(
                        row()
                            .flex_none()
                            .gap(px(4.))
                            .child(
                                action_button(
                                    "word-proof-previous",
                                    "Previous issue",
                                    cx.listener(move |editor, _, w, cx| {
                                        editor.previous_proof_row(request, w, cx)
                                    }),
                                )
                                .size(px(26.))
                                .outline()
                                .child(::ui::icon("chevron-left", 13.))
                                .tip("Previous issue")
                                .enabled(can_review && panel.adjacent(false).is_some()),
                            )
                            .child(
                                action_button(
                                    "word-proof-next",
                                    next_tip,
                                    cx.listener(move |editor, _, w, cx| {
                                        editor.next_proof_row(request, w, cx)
                                    }),
                                )
                                .enabled(can_review && can_next)
                                .outline()
                                .h(px(26.))
                                .px(px(7.))
                                .gap(px(3.))
                                .text_size(px(12.))
                                .tip(next_tip)
                                .child(next_label)
                                .child(::ui::icon("chevron-right", 13.)),
                            ),
                    )
                }),
        );

        // Segmented category filter (All / Spelling / Grammar).
        if let Some(report) = panel.report.as_ref().filter(|_| total_count > 0) {
            let doc_id = self.active_word().map_or(0, |id| id.0);
            let weights = [0.74, 1.14, 1.12];
            let triggers: [_; ProofFilter::ALL.len()] = std::array::from_fn(|index| {
                let target = ProofFilter::ALL[index];
                let count = report.count_for(target);
                let label = target.label();
                let trigger = action_button(
                    ("word-proof-filter", index),
                    format!("{label}, {count}"),
                    cx.listener(move |editor, _, w, cx| editor.set_proof_filter(target, w, cx)),
                )
                .child(
                    row().gap(px(3.)).text_size(px(11.)).child(label).child(
                        div()
                            .text_size(px(10.5))
                            .text_color(c.muted)
                            .child(count.to_string()),
                    ),
                );
                (trigger, weights[index])
            });
            body = body.child(
                div().flex_none().px(px(12.)).child(
                    ::ui::tabs::weighted_segmented(
                        ("word-proof-filter", doc_id),
                        "Filter issues",
                        panel.filter.index(),
                        triggers,
                        c,
                        window,
                        cx,
                    )
                    .w_full(),
                ),
            );
        }

        // Framed active-issue review card.
        if let Some(selected) = &panel.selected {
            let row_index = panel.selected_row();
            let detail = if let Some(issue) = &panel.detail {
                let occurrence = row_index.and_then(|row| panel.report.as_ref()?.occurrence(row));
                let group_count = row_index.map_or(1, |row| {
                    panel.report.as_ref().map_or(1, |r| r.group_count(row))
                });
                self.word_proof_detail(tab, selected, issue, occurrence, group_count, cx)
            } else {
                col()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child("Loading suggestions…")
            };
            let scroll = &tab.inspector_scroll;
            body = body.child(
                col()
                    .debug_selector(|| "word-proof-detail".into())
                    .relative()
                    .flex_none()
                    .mx(px(12.))
                    .h(relative(0.34))
                    .max_h(px(216.))
                    .squircle_frame(surface::CONTROL + px(3.), c.soft, c.line)
                    .overflow_hidden()
                    .child(::ui::smooth_scroll_with(
                        col()
                            .id("word-proof-detail-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .p(px(10.))
                            .child(detail),
                        scroll,
                    ))
                    .child(
                        Scrollbar::vertical(scroll)
                            .viewport_from_layout()
                            .mode(ScrollbarMode::Hover),
                    ),
            );
        }

        // Inline undo bar after ignoring a finding.
        if let Some(summary) = skaf_docs::proofing::last_ignore_summary(&tab.session) {
            body = body.child(
                row()
                    .debug_selector(|| "word-proof-undo-bar".into())
                    .relative()
                    .flex_none()
                    .mx(px(12.))
                    .px(px(8.))
                    .h(px(28.))
                    .justify_between()
                    .gap(px(6.))
                    .squircle(surface::CONTROL, c.footer)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(c.muted)
                            .child(summary),
                    )
                    .child(
                        action_button(
                            "word-proof-undo-ignore",
                            "Undo ignore",
                            cx.listener(|editor, _, _, cx| editor.undo_proof_ignore(cx)),
                        )
                        .h(px(22.))
                        .px(px(6.))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.accent)
                        .child("Undo"),
                    ),
            );
        }

        // Grouped queue list or filtered empty state.
        if let Some(report) = panel.report.as_ref().filter(|_| total_count > 0) {
            let visible_count = report.visible_groups(panel.filter).len();
            if visible_count > 0 {
                let displayed_request = report.request;
                let show_kind = report
                    .issues
                    .iter()
                    .any(|issue| issue.kind == ProofKind::Grammar);
                let items = gpui::uniform_list(
                    "word-proof-list",
                    visible_count,
                    cx.processor(move |editor, range, _, cx| {
                        editor.proof_issue_rows(displayed_request, range, show_kind, cx)
                    }),
                )
                .track_scroll(&panel.scroll)
                .size_full();
                let scroll = &panel.scroll.0.borrow().base_handle;
                let scrollbar = (cx.global::<MenuSurfaces>().scrollbar)(
                    Scrollbar::vertical(scroll).mode(ScrollbarMode::Hover),
                    cx,
                );
                body = body.child(
                    col()
                        .flex_1()
                        .min_h_0()
                        .pt(px(2.))
                        .gap(px(4.))
                        .child(
                            div()
                                .flex_none()
                                .px(px(12.))
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if show_kind {
                                    "Flagged text"
                                } else {
                                    "Flagged words"
                                }),
                        )
                        .child(
                            col()
                                .debug_selector(|| "word-proof-list".into())
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .px(px(4.))
                                .child(::ui::smooth_scroll_with(items, scroll))
                                .child(scrollbar),
                        ),
                );
            } else {
                body = body.child(
                    col()
                        .debug_selector(|| "word-proof-empty".into())
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .px(px(16.))
                        .gap(px(5.))
                        .text_color(c.muted)
                        .child(::ui::icon("circle-check", 20.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.fg)
                                .child("All clear"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_center()
                                .child("No remaining issues in this view."),
                        ),
                );
            }
        }
        body
    }

    fn live_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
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
                        .child(div().truncate().min_w_0().child(Self::name(&live.folder))),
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
                .enabled(tab.storage.can_start_live_editing())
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
impl<T: crate::Host> WordInspectorActionsExt for T {}

trait WordInspectorActionsLocal: crate::Host {
    fn word_proof_detail(
        &self,
        tab: &WordTab,
        selected: &crate::word::proofing::DetailRequest,
        issue: &Value,
        progress: Option<String>,
        group_count: usize,
        cx: &Context<Self>,
    ) -> Div {
        use crate::word::proofing::CommandTarget;
        let c = self.colors();
        let can_act = self.current_proof_detail(selected);
        let spelling = issue["kind"] == "spelling";
        let kind = if spelling { "Spelling" } else { "Grammar" };
        let grammar_color = if c.dark { rgb(0x60a5fa) } else { rgb(0x2563eb) };
        let mark = if spelling { c.danger } else { grammar_color };
        let text = issue["text"].as_str().unwrap_or_default();
        let before = issue["context"]["before"].as_str().unwrap_or_default();
        let after = issue["context"]["after"].as_str().unwrap_or_default();
        let mut detail = col().flex_none().gap(px(7.)).child(
            row()
                .justify_between()
                .gap(px(8.))
                .child(
                    row()
                        .gap(px(6.))
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(mark))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(kind),
                        ),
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
                    thickness: px(if spelling { 0.75 } else { 1.25 }),
                    color: Some(mark.into()),
                    wavy: spelling,
                }),
                ..Default::default()
            };
            let display = if !spelling && text.trim().is_empty() {
                "··"
            } else {
                text
            };
            let range = before.len()..before.len() + display.len();
            detail = detail.child(
                div().text_color(c.muted).line_height(relative(1.45)).child(
                    StyledText::new(format!("{before}{display}{after}"))
                        .with_highlights([(range, highlight)]),
                ),
            );
        }
        if !spelling && let Some(message) = issue["message"].as_str() {
            detail = detail.child(
                div()
                    .text_size(px(11.5))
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
        let has_suggestions = suggestions.peek().is_some();
        if !has_suggestions {
            detail = detail.child(
                div()
                    .text_size(px(11.5))
                    .text_color(c.muted)
                    .child("No suggested correction"),
            );
        } else {
            let choices = div()
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(suggestions.map(|(index, text)| {
                    let replacement = text.to_owned();
                    let selected = selected.clone();
                    let (label, accessible) = if text.is_empty() {
                        ("Delete selection".to_owned(), "Delete selection".to_owned())
                    } else if text == " " {
                        (
                            "Use single space".to_owned(),
                            "Replace with single space".to_owned(),
                        )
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
                    .enabled(can_act && tab.command_enabled("review.applySuggestion"))
                    .reveal_on_focus(&tab.inspector_scroll)
                    .h(px(28.))
                    .px(px(9.))
                    .max_w_full()
                    .text_size(px(12.))
                    .child(div().min_w_0().truncate().child(label));
                    if index == 0 {
                        button.primary()
                    } else {
                        button.outline()
                    }
                }));
            detail = detail.child(choices);
        }
        if spelling && !text.is_empty() {
            let can_dict = !text.trim().is_empty() && !text.contains(char::is_whitespace);
            let ignore_button = |id, label: String, tip: &'static str, all| {
                let selected = selected.clone();
                action_button(
                    id,
                    tip,
                    cx.listener(move |editor, _, _, cx| editor.ignore_proof(&selected, all, cx)),
                )
                .enabled(can_act)
                .reveal_on_focus(&tab.inspector_scroll)
                .flex_1()
                .min_w_0()
                .h(px(26.))
                .px(px(6.))
                .text_size(px(12.))
                .tip(tip)
                .child(div().min_w_0().truncate().child(label))
            };
            if group_count > 1 {
                let ignore_all = ignore_button(
                    "word-proof-ignore",
                    format!("Ignore all ({group_count})"),
                    "Ignore all occurrences in this document",
                    true,
                );
                let mut actions = col().pt(px(2.)).gap(px(4.)).child(
                    row()
                        .gap(px(5.))
                        .child(
                            ignore_button(
                                "word-proof-ignore-once",
                                "Ignore once".into(),
                                "Ignore this occurrence",
                                false,
                            )
                            .outline(),
                        )
                        .child(if has_suggestions {
                            ignore_all.outline()
                        } else {
                            ignore_all.primary()
                        }),
                );
                if can_dict {
                    let selected = selected.clone();
                    actions = actions.child(
                        action_button(
                            "word-proof-add",
                            "Add to dictionary",
                            cx.listener(move |editor, _, w, cx| {
                                editor.run_proof_action(
                                    CommandTarget::Dictionary(selected.clone()),
                                    w,
                                    cx,
                                );
                            }),
                        )
                        .enabled(can_act && tab.command_enabled("review.addToDictionary"))
                        .reveal_on_focus(&tab.inspector_scroll)
                        .self_start()
                        .h(px(24.))
                        .px(px(6.))
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .tip("Save to personal dictionary for future documents")
                        .child(::ui::icon("book-open", 13.))
                        .child("Add to dictionary"),
                    );
                }
                detail = detail.child(actions);
            } else {
                let ignore_single = ignore_button(
                    "word-proof-ignore-once",
                    "Ignore".into(),
                    "Ignore this occurrence",
                    false,
                );
                let mut action_row = row().pt(px(2.)).gap(px(5.)).child(if has_suggestions {
                    ignore_single.outline()
                } else {
                    ignore_single.primary()
                });
                if can_dict {
                    let selected = selected.clone();
                    action_row = action_row.child(
                        action_button(
                            "word-proof-add",
                            "Add to dictionary",
                            cx.listener(move |editor, _, w, cx| {
                                editor.run_proof_action(
                                    CommandTarget::Dictionary(selected.clone()),
                                    w,
                                    cx,
                                );
                            }),
                        )
                        .enabled(can_act && tab.command_enabled("review.addToDictionary"))
                        .reveal_on_focus(&tab.inspector_scroll)
                        .flex_1()
                        .min_w_0()
                        .outline()
                        .h(px(26.))
                        .px(px(6.))
                        .text_size(px(12.))
                        .tip("Save to personal dictionary for future documents")
                        .child(div().min_w_0().truncate().child("Add word")),
                    );
                }
                detail = detail.child(action_row);
            }
        }
        detail
    }
}
impl<T: crate::Host> WordInspectorActionsLocal for T {}
