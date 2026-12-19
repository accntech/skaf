use super::*;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use serde_json::{Value, json};
use skaf_docs::doc::props::Underline;

mod review;
use skaf_ui::{Button, action_button, field, input_height};

impl Editor {
    pub(crate) fn word_inspector(&self, _window: &mut Window, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else {
            return div();
        };
        let c = self.colors();
        let session = &tab.session;
        let props = session.caret_props();
        let button = |label, id, params| self.word_tool(label, id, params, cx);
        let simple = |label, id| button(label, id, json!({}));
        let size = props
            .size
            .map_or_else(|| "Font size".into(), |pt| format!("{pt} pt"));
        let search = &session.find;
        let find_text: &str = &tab.inspector_find.read(cx).value();
        let match_count = (search.results_revision
            == Some((session.rev(), session.sel.focus.story))
            && search.query == find_text)
            .then_some(search.results.len());
        let find_button = |label: &'static str, id, symbol: &'static str| {
            action_button(
                (ElementId::from("word-find"), label),
                label,
                cx.listener(move |this, _, w, cx| {
                    let Some(tab) = this.word() else { return };
                    let text: String = tab.inspector_find.read(cx).value().to_string();
                    if !text.is_empty() {
                        this.run_word(id, json!({"text": text, "special": false}), w, cx);
                    }
                }),
            )
            .tool_icon(symbol, label)
        };

        let formatting = section("Formatting", c)
            .child(
                tool_row()
                    .child(simple("Bold", "format.bold").selected(props.bold == Some(true)))
                    .child(simple("Italic", "format.italic").selected(props.italic == Some(true)))
                    .child(
                        simple("Underline", "format.underline").selected(
                            props
                                .underline
                                .is_some_and(|value| value != Underline::None),
                        ),
                    ),
            )
            .child(
                tool_row()
                    .items_center()
                    .child(simple("Smaller", "format.shrinkFont"))
                    .child(div().px(px(5.)).text_size(px(12.)).child(size))
                    .child(simple("Larger", "format.growFont")),
            )
            .child(
                tool_row()
                    .child(button("10 pt", "format.size", json!({"size": 10})))
                    .child(button("12 pt", "format.size", json!({"size": 12})))
                    .child(button("14 pt", "format.size", json!({"size": 14})))
                    .child(button("18 pt", "format.size", json!({"size": 18}))),
            )
            .child(
                tool_row()
                    .child(button("Arial", "format.font", json!({"name": "Arial"})))
                    .child(button(
                        "Times New Roman",
                        "format.font",
                        json!({"name": "Times New Roman"}),
                    )),
            )
            .child(
                tool_row()
                    .child(button("Normal", "para.style", json!({"style": "Normal"})))
                    .child(button(
                        "Heading 1",
                        "para.style",
                        json!({"style": "Heading 1"}),
                    ))
                    .child(simple("Clear", "format.clear")),
            );
        let paragraph = section("Paragraph", c)
            .child(
                tool_row()
                    .child(simple("Left", "para.alignLeft"))
                    .child(simple("Center", "para.alignCenter"))
                    .child(simple("Right", "para.alignRight"))
                    .child(simple("Justify", "para.justify")),
            )
            .child(
                tool_row()
                    .child(simple("Bullets", "para.bullets"))
                    .child(simple("Numbering", "para.numbering")),
            );
        let insert = section("Insert", c)
            .child(
                tool_row()
                    .child(button(
                        "2 × 2 table",
                        "insert.table",
                        json!({"rows": 2, "cols": 2}),
                    ))
                    .child(
                        action_button(
                            "word-insert-picture",
                            "Insert picture",
                            cx.listener(|this, _, w, cx| this.pick_word_picture(w, cx)),
                        )
                        .h(px(32.))
                        .px(px(7.))
                        .child("Picture…"),
                    )
                    .child(simple("Page break", "insert.pageBreak")),
            )
            .when(
                session
                    .registry
                    .get("picture.size")
                    .is_some_and(|spec| (spec.enabled)(session).is_none()),
                |s| {
                    s.child(
                        tool_row()
                            .child(button(
                                "1 in square",
                                "picture.size",
                                json!({"width":72, "height":72, "lockAspect":false}),
                            ))
                            .child(button(
                                "2 in wide",
                                "picture.size",
                                json!({"width":144, "lockAspect":true}),
                            )),
                    )
                },
            )
            .child(
                tool_row()
                    .child(button(
                        "Page number",
                        "insert.pageNumber",
                        json!({"position": "bottom", "align": "center"}),
                    ))
                    .child(simple("Edit header", "insert.editHeader"))
                    .child(simple("Edit footer", "insert.editFooter"))
                    .child(simple("Close header and footer", "insert.closeHeader")),
            );
        let insert = insert
            .child(
                tool_row()
                    .child(simple("Check box", "developer.checkBox"))
                    .child(simple("Toggle check box", "developer.toggleCheckBox")),
            )
            .child(field(&tab.inspector_insert, false, |input| {
                input_height(
                    input.aria_label("Text for note, equation or web link"),
                    px(32.),
                )
            }))
            .child(
                tool_row().children(
                    [
                        ("Footnote", "references.footnote"),
                        ("Endnote", "references.endnote"),
                        ("Equation", "insert.equation"),
                        ("Web link", "insert.link"),
                    ]
                    .into_iter()
                    .map(|(label, id)| {
                        action_button(
                            (ElementId::from("word-insert"), label),
                            label,
                            cx.listener(move |this, _, w, cx| this.insert_word_value(id, w, cx)),
                        )
                        .enabled(!tab.storage.read_only())
                        .h(px(32.))
                        .px(px(7.))
                        .child(label)
                    }),
                ),
            );
        let layout = section("Page setup", c)
            .child(
                tool_row()
                    .child(button(
                        "Portrait",
                        "layout.orientation",
                        json!({"value": "portrait"}),
                    ))
                    .child(button(
                        "Landscape",
                        "layout.orientation",
                        json!({"value": "landscape"}),
                    )),
            )
            .child(
                tool_row()
                    .child(button("Letter", "layout.size", json!({"name": "Letter"})))
                    .child(button("Legal", "layout.size", json!({"name": "Legal"})))
                    .child(button("A4", "layout.size", json!({"name": "A4"}))),
            )
            .child(
                tool_row()
                    .child(button(
                        "1 in margins",
                        "layout.margins",
                        json!({"preset": "normal"}),
                    ))
                    .child(button(
                        "½ in margins",
                        "layout.margins",
                        json!({"preset": "narrow"}),
                    )),
            );
        let review = self.word_review_panel(tab, cx);
        let proof = section("Proofing", c)
            .child(tool_row().child(simple("Check spelling and grammar", "review.spelling")))
            .when_some(
                tab.proof
                    .as_ref()
                    .filter(|(rev, sel, _)| *rev == session.rev() && sel == &session.sel),
                |panel, (_, _, issue)| {
                    if issue["done"] == true {
                        return panel.child("No issues found.");
                    }
                    panel
                        .child(
                            div().child(
                                issue["message"]
                                    .as_str()
                                    .unwrap_or("Check the selection")
                                    .to_string(),
                            ),
                        )
                        .child(
                            tool_row().children(
                                issue["suggestions"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .enumerate()
                                    .map(|(index, text)| {
                                        let replacement = text.to_owned();
                                        let rev = session.rev();
                                        let sel = session.sel.clone();
                                        let id = self.words.active;
                                        action_button(
                                            ("word-suggestion", index),
                                            "Apply suggestion",
                                            cx.listener(move |this, _, w, cx| {
                                                if this.words.active == id
                                                    && this.word().is_some_and(|t| {
                                                        t.session.rev() == rev
                                                            && t.session.sel == sel
                                                    })
                                                {
                                                    this.run_word(
                                                        "review.applySuggestion",
                                                        json!({"text":replacement}),
                                                        w,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        )
                                        .enabled(!tab.storage.read_only())
                                        .h(px(32.))
                                        .px(px(7.))
                                        .child(text.to_owned())
                                    }),
                            ),
                        )
                },
            );
        let mail = section("Mail merge", c)
            .child(
                tool_row().child(
                    action_button(
                        "word-recipients",
                        "Choose recipient list",
                        cx.listener(|this, _, w, cx| this.pick_recipients(w, cx)),
                    )
                    .enabled(!tab.storage.read_only())
                    .h(px(32.))
                    .px(px(7.))
                    .child("Open CSV…"),
                ),
            )
            .when(!session.merge.rows.is_empty(), |panel| {
                panel
                    .child(format!(
                        "{} recipients · Insert a field",
                        session.merge.rows.len()
                    ))
                    .child(
                        tool_row().children(session.merge.headers.iter().enumerate().map(
                            |(index, name)| {
                                let field = name.clone();
                                action_button(
                                    ("word-merge-field", index),
                                    "Insert merge field",
                                    cx.listener(move |this, _, w, cx| {
                                        this.run_word(
                                            "mailings.insertField",
                                            json!({"field":field}),
                                            w,
                                            cx,
                                        );
                                    }),
                                )
                                .h(px(32.))
                                .px(px(7.))
                                .child(name.clone())
                            },
                        )),
                    )
                    .child(
                        tool_row().child(
                            action_button(
                                "word-merge",
                                "Create letters in a new tab",
                                cx.listener(|this, _, w, cx| this.create_letters(w, cx)),
                            )
                            .h(px(32.))
                            .px(px(7.))
                            .child("Create letters"),
                        ),
                    )
            });
        let scroll = &tab.inspector_scroll;
        col()
            .w(px(242.))
            .flex_none()
            .min_h_0()
            .border_l_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.fg)
            .child(
                col()
                    .flex_none()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(c.line)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Document tools"),
                    )
                    .child(field(&tab.inspector_find, false, |input| {
                        input_height(input.aria_label("Find in document"), px(32.))
                    }))
                    .child(
                        tool_row()
                            .items_center()
                            .child(find_button("Find", "edit.find", "search"))
                            .child(find_button(
                                "Previous match",
                                "edit.findPrevious",
                                "chevron-left",
                            ))
                            .child(find_button("Next match", "edit.findNext", "chevron-right"))
                            .when_some(match_count, |row, count| {
                                let status = if count == 0 {
                                    "No matches".into()
                                } else {
                                    format!("{} of {count}", search.current + 1)
                                };
                                row.child(
                                    div().text_size(px(12.)).text_color(c.muted).child(status),
                                )
                            }),
                    ),
            )
            .child(
                col()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        col()
                            .id("word-inspector-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .px(px(12.))
                            .pb(px(12.))
                            .child(formatting)
                            .child(paragraph)
                            .child(insert)
                            .child(layout)
                            .child(review)
                            .child(proof)
                            .child(mail)
                            .child(self.live_panel(tab, cx)),
                    )
                    .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always)),
            )
    }

    fn live_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let panel = section("Live editing", c);
        if let Some(live) = &tab.live {
            return panel
                .child(document::name(&live.folder))
                .child(div().text_color(c.muted).child(
                    "Changes sync to Working.docx. Saving a separate copy ends live editing.",
                ))
                .child(
                    action_button(
                        "word-live-leave",
                        "Leave live editing",
                        cx.listener(|this, _, _, cx| {
                            if let Some(tab) = this.word_mut() {
                                tab.live = None;
                                tab.session.dirty = true;
                                cx.notify();
                            }
                        }),
                    )
                    .h(px(32.))
                    .child("Leave live editing"),
                );
        }
        panel.child(div().text_color(c.muted).child("Create a copy in a shared folder or join one. Everyone with folder access can read the copy."))
            .child(tool_row()
                .child(action_button("word-live-create", "Start live copy", cx.listener(|this,_,w,cx| this.choose_live(true,w,cx)))
                    .enabled(!tab.storage.read_only()).h(px(32.)).px(px(7.)).child("Start copy…"))
                .child(action_button("word-live-join", "Join live folder", cx.listener(|this,_,w,cx| this.choose_live(false,w,cx)))
                    .h(px(32.)).px(px(7.)).child("Join…")))
    }

    fn word_tool(
        &self,
        label: &'static str,
        id: &'static str,
        params: Value,
        cx: &Context<Self>,
    ) -> Button {
        let enabled = self.word().is_some_and(|tab| {
            tab.session.registry.get(id).is_some_and(|spec| {
                (!spec.mutates || !tab.storage.read_only())
                    && (spec.enabled)(&tab.session).is_none()
            })
        });
        action_button(
            (ElementId::from("word-tool"), label),
            label,
            cx.listener(move |this, _, w, cx| {
                cx.stop_propagation();
                this.run_word(id, params.clone(), w, cx);
            }),
        )
        .enabled(enabled)
        .h(px(32.))
        .px(px(7.))
        .child(label)
    }

    fn insert_word_value(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        let field = tab.inspector_insert.clone();
        let value = field.read(cx).value().to_string();
        let text = value.trim();
        if text.is_empty() {
            self.message("Enter text in the field above first.", cx);
            return;
        }
        let params = match id {
            "insert.equation" => json!({"linear":text}),
            "insert.link" => {
                if !(text.starts_with("https://") || text.starts_with("http://")) {
                    self.message("Use a web address starting with https:// or http://.", cx);
                    return;
                }
                json!({"url": text})
            }
            _ => json!({"text":text}),
        };
        let rev = tab.session.rev();
        self.run_word(id, params, w, cx);
        if self.word().is_some_and(|t| t.session.rev() != rev) {
            field.update(cx, |state, cx| state.set_value("", w, cx));
        }
    }

    fn pick_recipients(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.words.active else { return };
        let answer = crate::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open recipient list".into()),
            },
            Some(crate::file_picker::FileTypes::Recipients),
        );
        cx.spawn_in(w, async move |this, cx| {
            let result = match answer.await {
                Ok(Some(paths)) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    cx.background_spawn(async move { skaf_docs::mail::read_recipients(&path) })
                        .await
                }
                Ok(None) => return,
                Err(error) => Err(error),
            };
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    if this.words.active != Some(id) {
                        return;
                    }
                    match result {
                        Ok(list) => {
                            if let Some(t) = this.word_mut() {
                                t.session.merge = list;
                                cx.notify();
                            }
                        }
                        Err(error) => this.error(error, w, cx),
                    }
                })
            });
        })
        .detach();
    }

    fn create_letters(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.storage.read_only() || tab.session.merge.rows.is_empty() {
            return;
        }
        match skaf_docs::mail::merge_letters(&tab.session) {
            Ok(document) => {
                self.add_word(Storage::default(), document, w, cx);
                if let Some(tab) = self.word_mut() {
                    tab.session.dirty = true;
                }
            }
            Err(error) => self.error(error, w, cx),
        }
    }

    fn pick_word_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        let input = tab.inspector_find.entity_id();
        let revision = tab.session.rev();
        let selection = tab.session.sel.clone();
        let answer = crate::file_picker::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Insert picture".into()),
            },
            Some(crate::file_picker::FileTypes::Images),
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = answer.await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    if !this.word().is_some_and(|tab| {
                        tab.inspector_find.entity_id() == input
                            && tab.session.rev() == revision
                            && tab.session.sel == selection
                    }) {
                        return;
                    }
                    match result {
                        Ok(Some(paths)) => {
                            if let Some(path) = paths.first() {
                                if let Some(path) = path.to_str() {
                                    this.run_word(
                                        "insert.picture",
                                        json!({"path": path}),
                                        window,
                                        cx,
                                    );
                                } else {
                                    this.error(
                                        "The picture path contains text Skaf cannot read.",
                                        window,
                                        cx,
                                    );
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(error) => this.error(error, window, cx),
                    }
                })
            });
        })
        .detach();
    }
}

fn section(label: &'static str, c: skaf_ui::Colors) -> Div {
    col()
        .py(px(10.))
        .gap(px(5.))
        .border_b_1()
        .border_color(c.line)
        .text_size(px(13.))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
}

fn tool_row() -> Div {
    row().flex_wrap().gap(px(3.))
}
