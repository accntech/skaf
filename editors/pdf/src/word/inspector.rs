use super::*;
use ::ui::{Button, action_button, field, input_height};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use serde_json::{Value, json};

mod actions;
mod formatting;
mod placement;
pub(super) use formatting::{property_section, word_choice_button};
pub(super) use placement::PageNumbers;
mod page_setup;
pub(super) use page_setup::PageSetup;
mod picture;
mod table_format;
pub(super) use picture::{PictureInputs, PictureView};
pub(super) use table_format::{BorderPen, Section as TableSection, layout::Fields as TableFields};
mod link;
pub(super) use link::LinkInputs;
mod notes;
pub(super) use notes::NoteSettings;
mod numbers;
pub(super) use numbers::ParagraphInputs;
mod styles;
pub(super) use styles::{Styles, paragraph_style, style_run};
mod review;
pub(super) use review::CommentFilter;

use DocsPanel::*;

impl WordTab {
    /// Match the formatting panels' section rhythm. Keep disclosure state per document.
    pub(in crate::word) fn property_group(
        &self,
        id: &'static str,
        title: &'static str,
        body: Div,
        cx: &Context<Editor>,
    ) -> Div {
        property_section(
            self.group_header(id, title, cx),
            title,
            !self.collapsed_groups.contains(id),
            body.px(px(6.)),
        )
        .text_size(px(13.))
    }

    fn group_header(&self, id: &'static str, title: &'static str, cx: &Context<Editor>) -> Button {
        action_button(
            id,
            title,
            cx.listener(move |editor, _, _, cx| {
                if let Some(tab) = editor.word_mut() {
                    if !tab.collapsed_groups.remove(id) {
                        tab.collapsed_groups.insert(id);
                    }
                    cx.notify();
                }
            }),
        )
        .reveal_on_focus(&self.inspector_scroll)
    }
}

fn panel_title(panel: DocsPanel) -> &'static str {
    match panel {
        Tools => "All tools",
        Format => "Text Format",
        Picture => "Picture Format",
        Shapes => "Shapes",
        Chart => "Chart",
        TextBox => "Text Box",
        DropCap => "Drop Cap",
        Equation => "Equation",
        Layout => "Page Setup",
        Watermark => "Watermark",
        PageColor => "Page Color",
        PageBorders => "Page Borders",
        Review => "Comments & changes",
        Proof => "Spelling & grammar",
        Mail => "Mail merge",
        Live => "Live editing",
        DocsPanel::Find => "Find in document",
        Properties => "Properties",
        Table => "Table",
        TableFormat => "Table Format",
        Link => "Link",
        Notes => "Notes",
        Header => "Header & footer",
        Numbers => "Page numbers",
        DocsPanel::Styles => "Styles",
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
        self.sync_page_setup(layout, window, cx);
        self.sync_page_numbers(layout, window, cx);
        self.sync_table_layout_fields(window, cx);
        self.sync_word_chart_inputs(window, cx);
        self.sync_drop_cap_inputs(window, cx);
        self.sync_watermark_inputs(window, cx);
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
        let cropping = panel == Picture && tab.crop_active();
        let contents = match panel {
            Tools => self.word_tools(tab, c, cx),
            Shapes | TextBox => tab.shape_gallery(panel, c, cx),
            Chart => self.word_chart_panel(cx),
            Picture => self.word_picture_controls(tab, c, cx),
            Format => self.word_format_controls(tab, layout, c, window, cx),
            DocsPanel::Styles => self.word_styles_panel(tab, c, window, cx),
            Table => tab.table.panel(tab, width, c, window, cx),
            TableFormat if tab.table.layout => self.table_layout_controls(tab, c, window, cx),
            TableFormat => self.word_table_format(tab, c, cx),
            Link => tab
                .link_inputs
                .as_ref()
                .map_or_else(div, |inputs| inputs.panel(tab, c, cx)),
            Notes => self.word_notes_panel(tab, layout, c, cx),
            DropCap => self.word_drop_cap_panel(cx),
            Equation => tab.equation_tools(c, cx),
            Header => self.header_panel(tab, layout, cx),
            Numbers => self.page_numbers_panel(tab, layout, c, window, cx),
            Layout => self.word_layout_controls(tab, layout, c, window, cx),
            Watermark => self.word_watermark_panel(cx),
            PageColor => self.word_page_color_panel(cx),
            PageBorders => self.word_page_borders_panel(window, cx),
            Review => self.word_review_panel(tab, layout, window, cx),
            Proof => self.word_proof_panel(tab, window, cx),
            Mail => self.word_mail_panel(tab, cx),
            Live => self.live_panel(tab, cx),
            Properties => self.word_properties(tab, layout, c, cx),
            DocsPanel::Find => self.word_find_options(tab, cx),
        };
        let document = self.words.active.map_or(0, |id| id.0);
        let (tabs, active_tab) = match panel {
            Watermark => (
                Some(tab.watermark.tabs(document, c, window, cx)),
                Some(tab.watermark.mode().label()),
            ),
            TableFormat => (
                Some(tab.table.tabs(document, c, window, cx)),
                Some(if tab.table.layout {
                    "Layout"
                } else {
                    "Appearance"
                }),
            ),
            Picture if !cropping && !tab.editing_shape_text() => (
                Some(self.picture_tabs(document, tab, c, window, cx)),
                Some(tab.picture.view.label()),
            ),
            _ => (None, None),
        };
        let contents = if let Some(label) = active_tab {
            ::ui::tabs::reveal((label, document), contents).into_any_element()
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
                let long_title = matches!(panel, Review | Proof) && width < 264.;
                root.child(
                    // Keep the All tools close button aligned when switching to a PDF.
                    row()
                        .h(px(if panel == Tools { 53. } else { 42. }))
                        .flex_none()
                        .pl(px(if panel == Tools { 15. } else { 7. }))
                        .pr(px(if long_title { 6. } else { 10. }))
                        .gap(px(if long_title { 2. } else { 4. }))
                        .when(panel == DocsPanel::Styles, |header| {
                            header.border_b_1().border_color(c.line)
                        })
                        .when(panel != Tools, |row| {
                            if panel == Table && tab.table.custom() {
                                return row.child(
                                    action_button(
                                        "word-panel-back",
                                        "Insert table",
                                        cx.listener(|editor, _, w, cx| {
                                            editor.word_escape(w, cx);
                                        }),
                                    )
                                    .tool_icon("chevron-left", "Insert table"),
                                );
                            }
                            row.child(crate::ui::btn(
                                "word-panel-back",
                                "chevron-left",
                                if matches!(panel, Watermark | PageColor | PageBorders) {
                                    "Page Setup"
                                } else {
                                    "All tools"
                                },
                                Command::Word(Action::Panel(
                                    if matches!(panel, Watermark | PageColor | PageBorders) {
                                        Layout
                                    } else {
                                        Tools
                                    },
                                )),
                                cx,
                            ))
                        })
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(if long_title && width < 240. {
                                    13.
                                } else if long_title {
                                    14.
                                } else {
                                    15.
                                }))
                                .line_height(relative(1.4))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(match panel {
                                    Picture => tab.drawing_title(),
                                    Table => tab.table.title(),
                                    Chart => "Insert chart",
                                    _ => panel_title(panel),
                                }),
                        )
                        .child(
                            crate::ui::btn(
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
                cropping && !crate::ui::compact_workspace(f32::from(window.viewport_size().width)),
                |root| {
                    root.child(
                        div()
                            .flex_none()
                            .px(px(15.))
                            .py(px(12.))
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
            .when(panel == Picture && tab.editing_shape_text(), |root| {
                root.child(tab.shape_text_header(c, cx))
            })
            .when(panel == Header && tab.session.in_header_footer(), |root| {
                root.child(self.header_edit_bar(tab, layout, c, cx))
            })
            .children(tabs)
            .when(panel == DocsPanel::Find, |root| {
                root.child(self.word_find_panel(tab, cx))
            })
            .child(if matches!(panel, DocsPanel::Styles | Proof) {
                col().flex_1().min_h_0().child(contents)
            } else {
                col()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(::ui::smooth_scroll_with(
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
                            .px(px(9.))
                            .pb(px(16.))
                            .child(contents),
                        scroll,
                    ))
                    .child(
                        Scrollbar::vertical(scroll)
                            .viewport_from_layout()
                            .mode(ScrollbarMode::Always),
                    )
            })
            .when(panel == Table && tab.table.custom(), |root| {
                root.child(self.word_custom_table_footer(cx))
            })
            .when(panel == PageBorders, |root| {
                root.child(self.word_page_borders_footer(window, cx))
            })
            .when(panel == Equation, |root| {
                root.children(tab.fraction_footer(c, cx))
            })
            .when(panel == Link, |root| {
                root.children(
                    tab.link_inputs
                        .as_ref()
                        .map(|inputs| inputs.footer(tab.command_enabled("insert.link"), cx)),
                )
            })
            .when(
                panel == Mail && !tab.session.merge.rows.is_empty(),
                |root| root.child(self.merge_footer(tab, cx)),
            )
            .when(panel == Watermark, |root| {
                root.child(self.watermark_footer(cx))
            })
            .when(cropping, |root| root.child(self.crop_footer(cx)))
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

fn tool_row() -> Div {
    row().flex_wrap().gap(px(3.))
}
