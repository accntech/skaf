use super::*;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

impl Editor {
    pub fn inspector(&self, width: f32, height: f32, p: Panel, cx: &Context<Self>) -> Div {
        let c = self.colors();

        let Some(doc) = self.doc() else { return div() };
        let qr = self.tool == Tool::QrCode && p == Panel::Edit;
        let formatting = qr || self.markup.visible(p, self.tool);
        let lock = match p {
            Panel::Comments => self.selected_comment_lock(cx),
            Panel::Edit if !formatting => self.selected_content_lock(cx),
            _ => None,
        };
        let (back_label, back) = if p == Panel::Studio && self.studio_has_context() {
            ("Back to fields", Studio(forms::studio::Action::Cancel))
        } else if formatting && p == Panel::Edit {
            ("Edit PDF tools", Mode(Tool::EditText))
        } else if formatting {
            ("Back to comments", Mode(Tool::Select))
        } else {
            ("All tools", TogglePanel(Panel::Tools))
        };
        let short = p == Panel::Studio && height < 340.;
        let pin_fields_export = p == Panel::Fields && height >= 260.;
        let mut head = row()
            .flex_none()
            .h(px(if short { 40. } else { 53. }))
            .pl(px(if p == Panel::Tools { 19. } else { 7. }))
            .pr(px(10.))
            .gap(px(4.))
            .when(p != Panel::Tools, |s| {
                s.child(btn("back-tools", "chevron-left", back_label, back, cx))
            })
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .child(if p == Panel::Studio {
                        self.studio_title()
                    } else {
                        p.name()
                    }),
            );
        let mut inner = col()
            .id((
                if formatting {
                    "markup-inspector"
                } else {
                    "inspector"
                },
                p as usize,
            ))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(9.))
            .pb(px(16.));
        inner = match p {
            Panel::Tools => self.inspector_tools(inner, doc, c, cx),
            Panel::Edit if qr => inner.child(self.qr_panel(cx)),
            Panel::Edit | Panel::Comments if formatting => inner.child(self.markup_panel(cx)),
            Panel::Edit => self.inspector_edit(inner, c, cx),
            Panel::Pages => self.inspector_pages(inner, c, cx),
            Panel::Export => self.inspector_export(inner, c, cx),
            Panel::Comments => {
                let (list, count) = self.review_panel(cx);
                head = head.child(
                    div()
                        .ml(px(3.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(count.to_string()),
                );
                inner.child(list)
            }
            Panel::Search => self.inspector_search(inner, c, cx),
            Panel::Layers => self.inspector_layers(inner, doc, c, cx),
            Panel::Studio => self.studio_panel(inner, short, cx),
            Panel::Fields => self
                .inspector_fields(inner, c, cx)
                .when(!pin_fields_export, |s| {
                    s.child(self.fields_export(c, cx).mt(px(6.)))
                }),
            Panel::Files => self.inspector_files(inner, doc, c, cx),
            Panel::Properties => self.inspector_properties(inner, doc, c, cx),
        };
        let has_matches = !self.results.is_empty();
        let inner = if p == Panel::Tools {
            col()
                .relative()
                .flex_1()
                .min_h_0()
                .child(skaf_ui::smooth_scroll_with(
                    inner.track_scroll(&self.tools_scroll),
                    &self.tools_scroll,
                ))
                .child(
                    Scrollbar::vertical(&self.tools_scroll)
                        .viewport_from_layout()
                        .mode(ScrollbarMode::Always),
                )
                .into_any_element()
        } else if p == Panel::Search {
            self.animate_search_results(inner, has_matches)
        } else if p == Panel::Studio {
            skaf_ui::smooth_scroll_with(inner, &self.studio.scroll).into_any_element()
        } else {
            skaf_ui::smooth_scroll(inner).into_any_element()
        };
        col()
            .bg(c.bg)
            .w(px(width))
            .border_l_1()
            .border_color(c.line)
            .flex_none()
            .child(
                head.child(spacer())
                    .when_some(lock, |head, (command, locked, enabled)| {
                        let (symbol, label) = if locked {
                            ("lock", "Unlock")
                        } else {
                            ("lock-open", "Lock")
                        };
                        let tip = if enabled {
                            label
                        } else {
                            "Finish the current edit before locking"
                        };
                        head.child(
                            button("selection-lock", label, command, cx)
                                .size(px(30.))
                                .enabled(enabled)
                                .tip(tip)
                                .text_color(if locked { c.fg } else { c.muted })
                                .child(icon(symbol, 16.)),
                        )
                    })
                    .child(
                        btn("close-panel", "x", "Close panel", TogglePanel(p), cx)
                            .text_color(c.muted),
                    ),
            )
            .when(p == Panel::Comments && !formatting, |s| {
                s.child(self.review_controls(doc.allows_annotation(), cx))
            })
            // Scroll only the results, never the focused field or its controls.
            .when(p == Panel::Search, |s| {
                s.child(self.inspector_search_controls(has_matches, c, cx))
            })
            .when(p == Panel::Studio && self.reviewing_fields(), |s| {
                s.child(self.studio_review_header(short, cx).px(px(16.)))
            })
            .child(inner)
            .when(pin_fields_export, |s| {
                s.child(self.fields_export(c, cx).px(px(9.)))
            })
            .when(p == Panel::Studio, |s| {
                s.children(self.studio_footer(short, cx))
            })
    }
    fn inspector_tools(
        &self,
        mut inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        for (i, (label, color, items)) in tools().into_iter().enumerate() {
            let group = col()
                .flex_none()
                .when(i > 0, |s| {
                    s.mt(px(9.)).pt(px(11.)).border_t_1().border_color(c.line)
                })
                .child(heading(label, c))
                .children(items.into_iter().map(|mut item| {
                    if item.1 == "Protect PDF" && doc.security_summary().is_some() {
                        item = ("lock-open", "Remove protection", Unprotect);
                    }
                    if self.grid && item.1 == "Organize pages" {
                        item = ("book-open", "Return to reader", Grid);
                    }
                    let color = if self.prefs.dark {
                        rgb(color).blend(rgba(0xffffff55))
                    } else {
                        rgb(color)
                    };
                    let is_panel = matches!(item.2, TogglePanel(_));
                    self.entry(item, color, cx).when(is_panel, |e| {
                        e.child(spacer())
                            .child(icon("chevron-right", 14.).text_color(c.muted))
                    })
                }));
            inner = inner.child(group);
        }
        inner
    }

    fn inspector_edit(&self, inner: Stateful<Div>, c: Colors, cx: &Context<Self>) -> Stateful<Div> {
        let content = self
            .content_panel(cx)
            .debug_selector(|| "edit-page-content".into());
        inner.child(content).children(
            [
                studio_tool(),
                tool_item(Tool::Text, "Add text"),
                artwork_tool(),
                tool_item(Tool::Highlight, "Highlight"),
                tool_item(Tool::Underline, "Underline"),
                tool_item(Tool::Box, "Rectangle"),
                tool_item(Tool::Pen, "Draw"),
                tool_item(Tool::Note, "Add sticky note"),
                tool_item(Tool::Sign, "Draw signature"),
                qr_tool(),
                ("stamp", "Watermark", Ask(Form::Watermark)),
                ("list-ordered", "Add page numbers", Ask(Form::NumberPages)),
                ("layers-2", "Flatten PDF", Flatten),
                ("files", "Page tools", TogglePanel(Panel::Pages)),
            ]
            .into_iter()
            .map(|item| self.entry(item, c.accent, cx)),
        )
    }

    fn inspector_pages(
        &self,
        inner: Stateful<Div>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        inner.children(
            [
                ("rotate-ccw", "Rotate left", Rotate(-90)),
                ("rotate-cw", "Rotate right", Rotate(90)),
                tool_item(Tool::Text, "Add text"),
                tool_item(Tool::Highlight, "Highlight"),
                tool_item(Tool::Underline, "Underline"),
                tool_item(Tool::Pen, "Draw"),
                tool_item(Tool::Box, "Rectangle"),
                tool_item(Tool::Sign, "Draw signature · ink only"),
                tool_item(Tool::Note, "Add sticky note"),
                qr_tool(),
                ("stamp", "Watermark", Ask(Form::Watermark)),
                ("list-ordered", "Add page numbers", Ask(Form::NumberPages)),
                ("paperclip", "Attach file", Pick(crate::Pick::Attach)),
                ("layers-2", "Flatten PDF", Flatten),
                ("copy", "Duplicate page", Duplicate),
                ("file-plus", "Insert blank page", Blank),
                ("file-input", "Insert from file", Pick(crate::Pick::Insert)),
                ("trash", "Delete page", Delete),
            ]
            .into_iter()
            .map(|item| self.entry(item, c.accent, cx)),
        )
    }

    fn inspector_export(
        &self,
        inner: Stateful<Div>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        inner.children(
            [
                ("file-image", "Pages as images…", Images),
                ("file-text", "Plain text…", Text),
                ("copy-plus", "Extract pages…", Extract),
                ("layers-2", "Save flattened copy…", StaticCopy),
                ("shrink", "Compress PDF…", Compress),
                ("save-all", "Save as…", Save(true)),
                ("printer", "Print", Ask(Form::Print)),
                ("folder-open", "Show last output in Finder", RevealOutput),
            ]
            .into_iter()
            .map(|item| self.entry(item, c.accent, cx)),
        )
    }
}

impl Editor {
    fn inspector_layers(
        &self,
        mut inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let info = &doc.info;
        inner = inner.child(inspector_note(c, "Visibility changes affect this view only. Saving keeps the PDF’s original layer settings."));
        if info.layers.is_empty() {
            inner = inner.child(inspector_note(c, "This PDF has no optional layers."));
        }
        inner.children(info.layers.iter().enumerate().map(|(i, l)| {
            bind(("layer", i), l.name.clone(), Layer(i), cx)
                .without_pressed_fill()
                .w_full()
                .p(px(9.))
                .gap(px(8.))
                .child(icon(if l.visible { "eye" } else { "eye-off" }, 16.))
                .child(div().truncate().child(l.name.clone()))
        }))
    }

    fn inspector_fields(
        &self,
        inner: Stateful<Div>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        inner
            .child(self.entry(tool_item(Tool::Text, "Add text"), c.accent, cx))
            .child(self.entry(tool_item(Tool::Sign, "Draw signature"), c.accent, cx))
            .when_else(
                self.has_form_rows(),
                |panel| {
                    panel
                        .child(heading("Form fields", c).mt(px(12.)).text_color(c.fg))
                        .child(self.form_rows(cx))
                        .child(self.entry(("rotate-ccw", "Reset fields", ResetForm), c.muted, cx))
                },
                |panel| {
                    panel.child(inspector_note(
                        c,
                        "This PDF has no fillable fields. Use Add text to write on the page.",
                    ))
                },
            )
            .child(self.entry(
                (
                    STUDIO_ICON,
                    "Add or edit form fields",
                    TogglePanel(Panel::Studio),
                ),
                c.muted,
                cx,
            ))
    }

    fn fields_export(&self, c: Colors, cx: &Context<Self>) -> Div {
        div()
            .flex_none()
            .border_t_1()
            .border_color(c.line)
            .py(px(6.))
            .child(self.entry(
                ("layers-2", "Save flattened copy…", StaticCopy),
                c.accent,
                cx,
            ))
    }

    fn inspector_files(
        &self,
        mut inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let info = &doc.info;
        inner = inner.child(self.entry(
            ("paperclip", "Attach file", Pick(crate::Pick::Attach)),
            c.accent,
            cx,
        ));
        if info.attachments.is_empty() {
            inner = inner.child(inspector_note(c, "No files attached to this PDF."));
        }
        inner.children(info.attachments.iter().enumerate().map(|(i, a)| {
            let kind = std::path::Path::new(&a.name)
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("File")
                .to_uppercase();
            let size = a
                .size
                .map(document::size_label)
                .unwrap_or_else(|| "Size unknown".into());
            col()
                .flex_none()
                .p(px(10.))
                .gap(px(4.))
                .border_t_1()
                .border_color(c.line)
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(a.name.clone()),
                )
                .child(div().text_color(c.muted).child(format!("{kind} · {size}")))
                .child(
                    button(("file", i), format!("Save {}", a.name), Attachment(i), cx)
                        .outline()
                        .gap(px(6.))
                        .h(px(30.))
                        .child(icon("download", 14.))
                        .child("Save attachment…"),
                )
        }))
    }

    fn inspector_properties(
        &self,
        mut inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let info = &doc.info;
        inner = inner.child(inspector_note(
            c,
            "Save the PDF to write title and author changes to the file.",
        ));
        for (key, value) in [
            ("File", doc.display_name()),
            ("Title", info.title.clone().unwrap_or_default()),
            ("Author", info.author.clone().unwrap_or_default()),
            ("Pages", self.count().to_string()),
            ("Size", format!("{:.1} KB", doc.bytes.len() as f64 / 1024.)),
            ("PDF version", info.pdf_version.clone()),
            (
                "Security",
                doc.security_summary()
                    .map_or_else(|| "None".into(), |s| s.method),
            ),
        ] {
            inner = inner
                .child(heading(key, c))
                .child(div().px(px(10.)).pb(px(14.)).child(if value.is_empty() {
                    "—".into()
                } else {
                    value
                }));
        }
        inner
            .child(self.entry(
                ("pencil", "Edit title", Ask(Form::Info("Title"))),
                c.accent,
                cx,
            ))
            .child(self.entry(
                ("user", "Edit author", Ask(Form::Info("Author"))),
                c.accent,
                cx,
            ))
    }
}
