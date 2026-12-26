//! Tracked changes and local threaded comments in the Docs inspector.
use super::*;
use skaf_docs::doc::StoryRef;

impl Editor {
    pub(super) fn word_review_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let session = &tab.session;
        let tracking = session.doc.settings.track_changes;
        let has_comments = !session.doc.comments.is_empty();
        let simple = |label, id| {
            self.word_tool(label, id, json!({}), cx)
                .reveal_on_focus(&tab.inspector_scroll)
        };
        let c = self.colors();
        let tracked_changes = col()
            .gap(px(6.))
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        simple("Track changes", "review.trackChanges")
                            .outline()
                            .selected(tracking)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        simple("Markup", "review.markup")
                            .outline()
                            .selected(session.view.show_markup),
                    ),
            )
            .child(
                simple("Next change", "review.nextChange")
                    .outline()
                    .w_full()
                    .justify_between()
                    .child(::ui::icon("chevron-right", 14.)),
            )
            .child(
                row().gap(px(6.)).children(
                    [
                        simple("Accept", "review.accept"),
                        simple("Reject", "review.reject"),
                    ]
                    .map(|button| button.outline().flex_1().min_w_0()),
                ),
            )
            .child(
                row().gap(px(6.)).children(
                    [
                        simple("Accept all", "review.acceptAll"),
                        simple("Reject all", "review.rejectAll"),
                    ]
                    .map(|button| button.outline().flex_1().min_w_0()),
                ),
            );
        let comments = col()
            .gap(px(6.))
            .child(
                field(&tab.inspector_comment, false, |input| {
                    input_height(
                        input
                            .aria_label("Comment text")
                            .disabled(tab.storage.read_only()),
                        px(32.),
                    )
                })
                .m(px(-::ui::FIELD_GUTTER)),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        action_button(
                            "word-new-comment",
                            "Add comment",
                            cx.listener(|this, _, w, cx| {
                                let Some(tab) = this.word() else { return };
                                let input = tab.inspector_comment.clone();
                                let count = tab.session.doc.comments.len();
                                let text = input.read(cx).value().to_string();
                                if text.trim().is_empty() {
                                    return;
                                }
                                this.run_word("review.newComment", json!({"text": text}), w, cx);
                                if this
                                    .word()
                                    .is_some_and(|tab| tab.session.doc.comments.len() > count)
                                {
                                    input.update(cx, |state, cx| state.set_value("", w, cx));
                                }
                            }),
                        )
                        .reveal_on_focus(&tab.inspector_scroll)
                        .primary()
                        .h(px(32.))
                        .flex_1()
                        .min_w_0()
                        .enabled(!tab.storage.read_only())
                        .child("Add comment"),
                    )
                    .child(
                        action_button(
                            (ElementId::from("word-tool"), "Next comment"),
                            "Next comment",
                            cx.listener(|this, _, w, cx| {
                                this.run_word("review.nextComment", json!({}), w, cx);
                            }),
                        )
                        .enabled(has_comments)
                        .reveal_on_focus(&tab.inspector_scroll)
                        .outline()
                        .tool_icon("chevron-right", "Next comment"),
                    ),
            )
            .when(!has_comments, |s| {
                s.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("No comments yet"),
                )
            })
            .children(session.doc.comments.iter().take(tab.visible_comments).map(
                |(&id, comment)| {
                    let body: String = session
                        .doc
                        .plain_text(StoryRef::part(comment.part))
                        .chars()
                        .take(300)
                        .collect();
                    let key = (id, comment.part);
                    let parent = comment.parent.and_then(|id| session.doc.comments.get(&id));
                    let item = col()
                        .id(("word-thread", id as usize))
                        .min_w_0()
                        .gap(px(4.))
                        .py(px(6.))
                        .when(parent.is_some(), |item| item.pl(px(12.)))
                        .child(
                            row()
                                .justify_between()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(comment.author.clone()),
                                )
                                .when(comment.resolved, |header| {
                                    header.child(
                                        div()
                                            .flex_none()
                                            .text_size(px(12.))
                                            .text_color(c.muted)
                                            .child("Resolved"),
                                    )
                                }),
                        )
                        .when_some(parent, |item, parent| {
                            item.child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(format!("Reply to {}", parent.author)),
                            )
                        })
                        .child(div().min_w_0().child(body));
                    if parent.is_some() || tab.storage.read_only() {
                        return item;
                    }
                    let resolved = comment.resolved;
                    let draft = tab.reply_drafts.get(&key);
                    let active = self.words.active;
                    item.child(
                        tool_row()
                            .when(!resolved && draft.is_none(), |row| {
                                row.child(
                                    action_button(
                                        ("word-reply", id as usize),
                                        "Reply",
                                        cx.listener(move |this, _, w, cx| {
                                            if this.words.active != active {
                                                return;
                                            }
                                            let Some(tab) = this.word_mut() else { return };
                                            let input =
                                                tab.reply_drafts.entry(key).or_insert_with(|| {
                                                    cx.new(|cx| {
                                                        InputState::new(w, cx)
                                                            .placeholder("Write a reply")
                                                    })
                                                });
                                            w.focus(&input.focus_handle(cx), cx);
                                            cx.notify();
                                        }),
                                    )
                                    .reveal_on_focus(&tab.inspector_scroll)
                                    .outline()
                                    .labeled("", "Reply"),
                                )
                            })
                            .child(
                                action_button(
                                    ("word-resolve", id as usize),
                                    if resolved { "Reopen" } else { "Resolve" },
                                    cx.listener(move |this, _, w, cx| {
                                        if this.words.active == active {
                                            this.run_word(
                                                "review.resolveComment",
                                                json!({"id":id,"value":!resolved}),
                                                w,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .h(px(32.))
                                .px(px(7.))
                                .child(if resolved {
                                    "Reopen"
                                } else {
                                    "Resolve"
                                }),
                            ),
                    )
                    .when_some(draft.filter(|_| !resolved), |s, input| {
                        s.child(
                            field(input, false, |field| {
                                input_height(field.aria_label("Reply text"), px(32.))
                            })
                            .m(px(-::ui::FIELD_GUTTER)),
                        )
                        .child(
                            tool_row()
                                .child(
                                    action_button(
                                        ("word-post", id as usize),
                                        "Add reply",
                                        cx.listener(move |this, _, w, cx| {
                                            if this.words.active != active {
                                                return;
                                            }
                                            let Some(tab) = this.word() else { return };
                                            let Some(input) = tab.reply_drafts.get(&key) else {
                                                return;
                                            };
                                            let text = input.read(cx).value().to_string();
                                            if text.trim().is_empty() {
                                                w.focus(&input.focus_handle(cx), cx);
                                                return;
                                            }
                                            let count = tab.session.doc.comments.len();
                                            this.run_word(
                                                "review.reply",
                                                json!({"id":id,"text":text}),
                                                w,
                                                cx,
                                            );
                                            if let Some(tab) = this.word_mut()
                                                && tab.session.doc.comments.len() > count
                                            {
                                                tab.reply_drafts.remove(&key);
                                            }
                                        }),
                                    )
                                    .reveal_on_focus(&tab.inspector_scroll)
                                    .primary()
                                    .labeled("", "Add reply"),
                                )
                                .child(
                                    action_button(
                                        ("word-cancel-reply", id as usize),
                                        "Cancel reply",
                                        cx.listener(move |this, _, w, cx| {
                                            if this.words.active == active
                                                && let Some(tab) = this.word_mut()
                                            {
                                                tab.reply_drafts.remove(&key);
                                                w.focus(&this.focus, cx);
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .reveal_on_focus(&tab.inspector_scroll)
                                    .h(px(32.))
                                    .px(px(7.))
                                    .child("Cancel"),
                                ),
                        )
                    })
                },
            ))
            .when(session.doc.comments.len() > tab.visible_comments, |s| {
                s.child(
                    action_button(
                        "word-more-comments",
                        "Show more comments",
                        cx.listener(|this, _, _, cx| {
                            if let Some(tab) = this.word_mut() {
                                tab.visible_comments = tab.visible_comments.saturating_add(30);
                                cx.notify();
                            }
                        }),
                    )
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .h(px(32.))
                    .child(format!(
                        "Show more ({} left)",
                        session.doc.comments.len() - tab.visible_comments
                    )),
                )
            });
        crate::ui::section_list()
            .text_size(px(13.))
            .child(tab.property_group(
                "word-review-changes",
                "Tracked changes",
                tracked_changes,
                cx,
            ))
            .child(tab.property_group("word-review-comments", "Comments", comments, cx))
    }
}
