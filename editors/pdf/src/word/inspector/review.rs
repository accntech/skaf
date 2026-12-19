//! Tracked changes and local threaded comments in the Docs inspector.
use super::*;
use skaf_docs::doc::StoryRef;

impl Editor {
    pub(super) fn word_review_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let session = &tab.session;
        let tracking = session.doc.settings.track_changes;
        let has_comments = !session.doc.comments.is_empty();
        let simple = |label, id| self.word_tool(label, id, json!({}), cx);
        let c = self.colors();
        section("Review", c)
            .child(
                tool_row()
                    .child(simple("Track changes", "review.trackChanges").selected(tracking))
                    .child(simple("Markup", "review.markup").selected(session.view.show_markup)),
            )
            .child(
                tool_row()
                    .child(simple("Next change", "review.nextChange"))
                    .child(simple("Accept", "review.accept"))
                    .child(simple("Reject", "review.reject")),
            )
            .child(
                tool_row()
                    .child(simple("Accept all", "review.acceptAll"))
                    .child(simple("Reject all", "review.rejectAll")),
            )
            .child(field(&tab.inspector_comment, false, |input| {
                input_height(input.aria_label("Comment text"), px(32.))
            }))
            .child(
                tool_row()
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
                        .h(px(32.))
                        .px(px(7.))
                        .enabled(!tab.storage.read_only())
                        .child("Add comment"),
                    )
                    .child(simple("Next comment", "review.nextComment").enabled(has_comments)),
            )
            .children(session.doc.comments.iter().take(tab.visible_comments).map(
                |(&id, comment)| {
                    let body: String = session
                        .doc
                        .plain_text(StoryRef::Part(comment.part))
                        .chars()
                        .take(300)
                        .collect();
                    let key = (id, comment.part);
                    let parent = comment.parent.and_then(|id| session.doc.comments.get(&id));
                    let author = match parent {
                        Some(parent) => format!("{} → {}", comment.author, parent.author),
                        None => comment.author.clone(),
                    };
                    let item = col()
                        .id(("word-thread", id as usize))
                        .gap(px(3.))
                        .p(px(6.))
                        .border_b_1()
                        .border_color(c.line)
                        .when(parent.is_some(), |s| s.pl(px(16.)))
                        .child(div().font_weight(FontWeight::MEDIUM).child(author))
                        .child(div().child(body));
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
                                    .h(px(30.))
                                    .px(px(7.))
                                    .child("Reply"),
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
                                .h(px(30.))
                                .px(px(7.))
                                .child(if resolved {
                                    "Reopen"
                                } else {
                                    "Resolve"
                                }),
                            ),
                    )
                    .when_some(draft.filter(|_| !resolved), |s, input| {
                        s.child(field(input, false, |field| {
                            input_height(field.aria_label("Reply text"), px(32.))
                        }))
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
                                    .h(px(30.))
                                    .px(px(7.))
                                    .child("Add reply"),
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
                                    .h(px(30.))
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
                    .h(px(32.))
                    .child(format!(
                        "Show more ({} left)",
                        session.doc.comments.len() - tab.visible_comments
                    )),
                )
            })
    }
}
