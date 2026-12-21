use super::*;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use serde_json::{Value, json};
use skaf_ui::{Button, action_button, field, input_height};

mod formatting;
mod picture;
mod table_format;
pub(super) use picture::{PictureInputs, PictureView};
pub(super) use table_format::{BorderPen, layout::Fields as TableFields};
mod link;
pub(super) use link::LinkInputs;
mod numbers;
pub(super) use numbers::ParagraphInputs;
mod review;

use DocsPanel::*;

type ToolGroup = (
    &'static str,
    u32,
    &'static [(DocsPanel, &'static str, &'static str)],
);

const TOOL_GROUPS: &[ToolGroup] = &[
    ("Write", 0x2a66dd, &[(Format, "word-panel-format", "type")]),
    (
        "Insert",
        0x8654de,
        &[
            (Table, "word-panel-table", "table"),
            (Link, "word-panel-link", "link-2"),
            (Notes, "word-panel-notes", "bookmark"),
            (Insert, "word-panel-insert", "type"),
        ],
    ),
    (
        "Layout",
        0x078666,
        &[
            (Layout, "word-panel-layout", "scale"),
            (Header, "word-panel-header", "panel-bottom"),
            (Numbers, "word-panel-numbers", "list-ordered"),
        ],
    ),
    (
        "Review",
        0xa65c22,
        &[
            (Review, "word-panel-review", "message-square"),
            (Proof, "word-panel-proof", "list-checks"),
        ],
    ),
    (
        "Document",
        0x546474,
        &[
            (Mail, "word-panel-mail", "user"),
            (Live, "word-panel-live", "user-round"),
            (Properties, "word-panel-properties", "info"),
        ],
    ),
];

fn panel_title(panel: DocsPanel) -> &'static str {
    match panel {
        Tools => "All tools",
        Format => "Text & paragraph",
        Picture => "Picture Format",
        Insert => "Equations & check boxes",
        Layout => "Page setup",
        Review => "Comments & changes",
        Proof => "Spelling & grammar",
        Mail => "Mail merge",
        Live => "Live editing",
        DocsPanel::Find => "Find in document",
        Properties => "Properties",
        Table => "Table",
        TableFormat => "Table properties",
        Link => "Link",
        Notes => "Footnotes & endnotes",
        Header => "Header & footer",
        Numbers => "Page numbers",
    }
}

impl Editor {
    pub(crate) fn word_inspector(
        &mut self,
        width: f32,
        layout: &skaf_docs::layout::DocLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.sync_table_layout_fields(window, cx);
        if let Some(tab) = self.word_mut()
            && tab.panel == Link
            && let Some(inputs) = &mut tab.link_inputs
        {
            inputs.sync_selection(&tab.session, window, cx);
        }
        let Some(tab) = self.word() else { return div() };
        let c = self.colors();
        let panel = tab.panel;
        let scroll = &tab.inspector_scroll;
        let compact = f32::from(window.viewport_size().width) < toolbar::FULL_WIDTH;
        let cropping = panel == Picture && tab.crop_active();
        let contents = match panel {
            Tools => self.word_tools(c, cx),
            Picture => self.word_picture_controls(tab, c, cx),
            Format => self.word_format_controls(tab, layout, compact, c, window, cx),
            Table => tab.table.panel(tab, width, c, window, cx),
            TableFormat if tab.table.layout => self.table_layout_controls(tab, c, window, cx),
            TableFormat => self.word_table_format(tab, c, cx),
            Link => tab.link_inputs.as_ref().map_or_else(div, |inputs| {
                inputs.panel(tab.command_enabled("insert.link"), c, cx)
            }),
            Insert | Notes | Header | Numbers => self.word_insert_controls(tab, panel, c, cx),
            Layout => self.word_layout_controls(tab, layout, c, cx),
            Review => self.word_review_panel(tab, cx),
            Proof => self.word_proof_panel(tab, cx),
            Mail => self.word_mail_panel(tab, cx),
            Live => self.live_panel(tab, cx),
            Properties => self.word_properties(tab, layout, c),
            DocsPanel::Find => div(),
        };
        let document = self.words.active.map_or(0, |id| id.0);
        let (tabs, active_tab) = match panel {
            TableFormat => (
                Some(tab.table.tabs(document, c, window, cx)),
                Some(if tab.table.layout {
                    "Layout"
                } else {
                    "Appearance"
                }),
            ),
            Picture if !cropping => (
                Some(self.picture_tabs(document, tab, c, window, cx)),
                Some(tab.picture.view.label()),
            ),
            _ => (None, None),
        };
        let contents = if let Some(label) = active_tab {
            ui::tabs::reveal((label, document), contents).into_any_element()
        } else {
            contents.into_any_element()
        };
        col()
            .w(px(width))
            .flex_none()
            .min_h_0()
            .border_l_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.fg)
            .when(!cropping, |root| {
                root.child(
                    row()
                        .h(px(match panel {
                            Picture => 42.,
                            TableFormat => 48.,
                            _ => 53.,
                        }))
                        .flex_none()
                        .pl(px(if panel == Tools { 19. } else { 7. }))
                        .pr(px(10.))
                        .gap(px(4.))
                        .when(panel != Tools, |row| {
                            row.child(ui::btn(
                                "word-panel-back",
                                "chevron-left",
                                "All tools",
                                Command::Word(Action::Panel(Tools)),
                                cx,
                            ))
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(15.))
                                .min_w_0()
                                .truncate()
                                .child(panel_title(panel)),
                        )
                        .child(ui::spacer())
                        .child(
                            ui::btn(
                                "word-panel-close",
                                "x",
                                "Close panel",
                                Command::Word(Action::ClosePanel),
                                cx,
                            )
                            .text_color(c.muted),
                        ),
                )
            })
            .when(
                cropping && !ui::compact_workspace(f32::from(window.viewport_size().width)),
                |root| {
                    root.child(
                        div()
                            .flex_none()
                            .px(px(15.))
                            .py(px(12.))
                            .border_b_1()
                            .border_color(c.line)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Crop picture")
                            .child(
                                div()
                                    .pt(px(4.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(c.muted)
                                    .child(
                                        "Drag a handle to trim. Drag inside the frame to move it.",
                                    ),
                            ),
                    )
                },
            )
            .children(tabs)
            .when(panel == DocsPanel::Find, |root| {
                root.child(self.word_find_panel(tab, cx))
            })
            .child(
                col()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(skaf_ui::smooth_scroll_with(
                        col()
                            .id(("word-inspector-scroll", panel as usize))
                            .debug_selector(|| "word-inspector-scroll".into())
                            .when_some(active_tab, |body, label| {
                                body.role(Role::TabPanel).aria_label(label)
                            })
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(scroll)
                            .px(px(if panel == TableFormat { 8. } else { 9. }))
                            .pb(px(16.))
                            .child(contents),
                        scroll,
                    ))
                    .child(
                        Scrollbar::vertical(scroll)
                            .viewport_from_layout()
                            .mode(ScrollbarMode::Always),
                    ),
            )
            .when(cropping, |root| root.child(self.crop_footer(c, cx)))
    }

    fn word_tools(&self, c: ui::Colors, cx: &Context<Self>) -> Div {
        col().children(
            TOOL_GROUPS
                .iter()
                .enumerate()
                .map(|(index, &(label, tint, entries))| {
                    let color = if self.prefs.dark {
                        rgb(tint).blend(rgba(0xffffff55))
                    } else {
                        rgb(tint)
                    };
                    let page_action = |id: &'static str, label: &'static str, symbol, command| {
                        ui::button(id, label, Command::Word(Action::Run(command)), cx)
                            .enabled(self.word_command_enabled(command))
                            .w_full()
                            .h(px(36.))
                            .gap(px(11.))
                            .px(px(10.))
                            .justify_start()
                            .child(ui::icon(symbol, 17.).text_color(color))
                            .child(label)
                            .into_any_element()
                    };
                    col()
                        .flex_none()
                        .when(index > 0, |s| {
                            s.mt(px(9.)).pt(px(11.)).border_t_1().border_color(c.line)
                        })
                        .child(
                            div()
                                .px(px(10.))
                                .pb(px(3.))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.muted)
                                .child(label.to_owned()),
                        )
                        .children(entries.iter().flat_map(|&(panel, id, symbol)| {
                            let entry = ui::bind(
                                id,
                                panel_title(panel),
                                Command::Word(Action::Panel(panel)),
                                cx,
                            )
                            .debug_selector(move || id.into())
                            .w_full()
                            .gap(px(11.))
                            .px(px(10.))
                            .h(px(36.))
                            .child(ui::icon(symbol, 17.).text_color(color))
                            .child(panel_title(panel))
                            .child(ui::spacer())
                            .child(ui::icon("chevron-right", 14.).text_color(c.muted));
                            let blank_page = (panel == Table).then(|| {
                                page_action(
                                    "word-insert-blank-page",
                                    "Blank Page",
                                    "file-plus",
                                    "insert.blankPage",
                                )
                            });
                            let page_break = (panel == Table).then(|| {
                                page_action(
                                    "word-insert-page-break",
                                    "Page break",
                                    "files",
                                    "insert.pageBreak",
                                )
                            });
                            let picture = (panel == Table)
                                .then(|| self.word_picture_action(color, cx).into_any_element());
                            blank_page
                                .into_iter()
                                .chain(page_break)
                                .chain([entry.into_any_element()])
                                .chain(picture)
                        }))
                }),
        )
    }

    fn word_picture_action(&self, color: Rgba, cx: &Context<Self>) -> Button {
        action_button(
            "word-insert-picture",
            "Insert picture",
            cx.listener(|this, _, w, cx| this.pick_word_picture(false, w, cx)),
        )
        .enabled(self.word_command_enabled("insert.picture"))
        .w_full()
        .h(px(36.))
        .gap(px(11.))
        .px(px(10.))
        .justify_start()
        .child(ui::icon("image-plus", 17.).text_color(color))
        .child("Picture…")
    }

    fn word_find_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let session = &tab.session;
        let search = &session.find;
        let find_text: &str = &tab.inspector_find.read(cx).value();
        let match_count = (search.results_revision
            == Some((session.rev(), session.sel.focus.story))
            && search.query == find_text)
            .then_some(search.results.len());
        let find_button = |label: &'static str, id, symbol: &'static str, enabled| {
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
            .enabled(enabled)
        };

        col()
            .flex_none()
            .px(px(9.))
            .pb(px(8.))
            .border_b_1()
            .border_color(c.line)
            .child(field(&tab.inspector_find, false, |input| {
                input_height(input.aria_label("Find in document"), px(32.))
            }))
            .child(
                tool_row()
                    .items_center()
                    .child(find_button(
                        "Find",
                        "edit.find",
                        "search",
                        !find_text.is_empty(),
                    ))
                    .child(find_button(
                        "Previous match",
                        "edit.findPrevious",
                        "chevron-left",
                        match_count.is_some_and(|count| count > 0),
                    ))
                    .child(find_button(
                        "Next match",
                        "edit.findNext",
                        "chevron-right",
                        match_count.is_some_and(|count| count > 0),
                    ))
                    .when_some(match_count, |row, count| {
                        let status = if count == 0 {
                            "No matches".into()
                        } else {
                            format!("{} of {count}", search.current + 1)
                        };
                        row.child(div().text_size(px(12.)).text_color(c.muted).child(status))
                    }),
            )
    }

    fn word_proof_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let session = &tab.session;
        let simple = |label, id| self.word_tool(label, id, json!({}), cx);
        section("Proofing", c)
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
            )
    }

    fn word_mail_panel(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let session = &tab.session;
        section("Mail merge", c)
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
            })
    }

    fn word_insert_controls(
        &self,
        tab: &WordTab,
        panel: DocsPanel,
        c: ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        let simple = |label, id| self.word_tool(label, id, json!({}), cx);
        let tool = |label, id, params| self.word_tool(label, id, params, cx);
        let editor_field = |label| {
            col()
                .child(
                    div()
                        .px(px(6.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(label),
                )
                .child(field(&tab.inspector_insert, false, |input| {
                    input_height(input.aria_label(label), px(32.))
                }))
        };
        let insert = |label: &'static str, id: &'static str| {
            action_button(
                (ElementId::from("word-insert"), label),
                label,
                cx.listener(move |this, _, w, cx| this.insert_word_value(id, w, cx)),
            )
            .enabled(self.word_command_enabled(id))
            .outline()
            .h(px(32.))
            .px(px(7.))
            .child(label)
        };
        match panel {
            Notes => section("Insert a reference", c)
                .child(editor_field("Note text"))
                .child(
                    tool_row()
                        .child(insert("Footnote", "references.footnote"))
                        .child(insert("Endnote", "references.endnote")),
                ),
            Header => section("Header and footer", c).child(
                tool_row()
                    .child(simple("Edit header", "insert.editHeader"))
                    .child(simple("Edit footer", "insert.editFooter"))
                    .when(tab.session.in_header_footer(), |row| {
                        row.child(simple("Close header and footer", "insert.closeHeader"))
                    }),
            ),
            Numbers => section("Insert a page number", c).child(
                tool_row()
                    .child(tool(
                        "Top of page",
                        "insert.pageNumber",
                        json!({"position":"top","align":"center"}),
                    ))
                    .child(tool(
                        "Bottom of page",
                        "insert.pageNumber",
                        json!({"position":"bottom","align":"center"}),
                    )),
            ),
            _ => col()
                .child(
                    section("Check box", c).child(
                        tool_row()
                            .child(simple("Check box", "developer.checkBox"))
                            .child(simple("Toggle check box", "developer.toggleCheckBox")),
                    ),
                )
                .child(
                    section("Equation", c)
                        .child(editor_field("Linear equation"))
                        .child(tool_row().child(insert("Equation", "insert.equation"))),
                ),
        }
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
        let enabled = self.word_command_enabled(id);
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

    pub(super) fn pick_word_picture(
        &mut self,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                prompt: Some(
                    if replace {
                        "Change picture"
                    } else {
                        "Insert picture"
                    }
                    .into(),
                ),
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
                                        if replace {
                                            "picture.change"
                                        } else {
                                            "insert.picture"
                                        },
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
