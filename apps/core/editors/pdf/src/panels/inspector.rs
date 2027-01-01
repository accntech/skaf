use super::*;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

pub(crate) struct MetadataInput {
    key: &'static str,
    pub(crate) field: Entity<InputState>,
}

impl Editor {
    pub fn inspector(
        &self,
        width: f32,
        height: f32,
        p: Panel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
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
            .h(px(if short {
                42.
            } else {
                desktop_shell::controls::INSPECTOR_HEADER_HEIGHT
            }))
            .pl(px(if p == Panel::Tools { 15. } else { 7. }))
            .pr(px(10.))
            .gap(px(4.))
            .when(p != Panel::Tools, |s| {
                s.child(btn("back-tools", "chevron-left", back_label, back, cx))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .line_height(relative(1.4))
                    .child(if p == Panel::Studio {
                        self.studio_title()
                    } else if formatting {
                        "Properties"
                    } else {
                        p.name()
                    }),
            );
        let mut inner = col()
            .text_size(px(13.))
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
        if matches!(
            p,
            Panel::Tools
                | Panel::Edit
                | Panel::Pages
                | Panel::Layers
                | Panel::Fields
                | Panel::Files
                | Panel::Properties
        ) {
            inner = inner.gap(px(crate::ui::SECTION_GAP));
        }
        inner = match p {
            Panel::Tools => self.inspector_tools(inner, doc, c, cx),
            Panel::Edit if qr => inner.child(self.qr_panel(cx)),
            Panel::Edit | Panel::Comments if formatting => inner.child(self.markup_panel(cx)),
            Panel::Edit => self.inspector_edit(inner, cx),
            Panel::Pages => self.inspector_pages(inner, c, cx),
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
                .when(!pin_fields_export, |s| s.child(self.fields_export(cx))),
            Panel::Files => self.inspector_files(inner, doc, c, cx),
            Panel::Properties => self.inspector_properties(inner, doc, c, window, cx),
        };
        let has_matches = !self.find_ui.results().is_empty();
        let inner = if p == Panel::Tools {
            col()
                .relative()
                .flex_1()
                .min_h_0()
                .child(::ui::smooth_scroll_with(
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
            ::ui::smooth_scroll_with(inner, &self.studio.scroll).into_any_element()
        } else {
            ::ui::smooth_scroll(inner).into_any_element()
        };
        col()
            .bg(c.bg)
            .w(px(width))
            .border_l_1()
            .border_color(c.line)
            .flex_none()
            .child(
                head.child(spacer())
                    .when(formatting && width >= 224., |s| {
                        s.child(
                            button(
                                "inspector-all-tools",
                                "All tools",
                                TogglePanel(Panel::Tools),
                                cx,
                            )
                            .h(px(28.))
                            .px(px(6.))
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("All tools"),
                        )
                    })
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
                s.child(self.review_controls(doc.allows_annotation(), window, cx))
            })
            // Scroll only the results, never the focused field or its controls.
            .when(p == Panel::Search, |s| {
                s.child(self.inspector_search_controls(has_matches, c, cx))
                    .child(
                        ::ui::Checkbox::new(
                            "pdf-find-fuzzy",
                            "Fuzzy search",
                            self.find_ui.fuzzy_search,
                            cx.listener(|editor, checked: &bool, _, cx| {
                                editor.find_ui.fuzzy_search = *checked;
                                let query = editor.find_ui.search.read(cx).value().to_string();
                                editor.find(query, true, cx);
                            }),
                        )
                        .mx(px(15.))
                        .h(px(32.))
                        .text_size(px(13.)),
                    )
            })
            .when(p == Panel::Studio && self.reviewing_fields(), |s| {
                s.child(self.studio_review_header(short, cx).px(px(16.)))
            })
            .child(inner)
            .when(pin_fields_export, |s| {
                s.child(self.fields_export(cx).px(px(9.)))
            })
            .when(p == Panel::Studio, |s| {
                s.children(self.studio_footer(short, cx))
            })
    }

    /// Keep disclosure state local to the document, even when a tool is shared by panels.
    pub(crate) fn pdf_group(
        &self,
        id: &'static str,
        title: &'static str,
        body: Div,
        cx: &Context<Self>,
    ) -> Div {
        let (header, expanded) = self.pdf_group_header(id, title, cx);
        crate::ui::property_section(header, title, expanded, body.px(px(6.))).text_size(px(13.))
    }

    fn pdf_group_header(
        &self,
        id: &'static str,
        title: &'static str,
        cx: &Context<Self>,
    ) -> (::ui::Button, bool) {
        let active = self.pdf_active();
        let expanded = !active
            .as_ref()
            .and_then(|doc| self.workspace.primary.tabs.get(doc))
            .is_some_and(|view| view.collapsed_groups.contains(id));
        let header = ::ui::action_button(
            id,
            title,
            cx.listener(move |editor, _, _, cx| {
                if let Some(doc) = active
                    && editor.pdf_active() == active
                    && let Some(view) = editor.workspace.primary.tabs.get_mut(&doc)
                {
                    if !view.collapsed_groups.remove(id) {
                        view.collapsed_groups.insert(id);
                        if id == "pdf-metadata" {
                            editor.metadata_input = None;
                        }
                    }
                    cx.notify();
                }
            }),
        )
        .when(self.panel == Some(Panel::Tools) && !self.grid(), |b| {
            b.reveal_on_focus(&self.tools_scroll)
        });
        (header, expanded)
    }

    fn inspector_tools(
        &self,
        mut inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        for (label, color, items) in tools() {
            let color = if self.colors().dark {
                rgb(color).blend(rgba(0xffffff55))
            } else {
                rgb(color)
            };
            let has_password = doc.security_summary().is_some();
            let mut entries = Vec::with_capacity(items.len() + usize::from(has_password));
            for mut item in items {
                let is_protect = matches!(item.2, Ask(Form::Protect));
                if is_protect && has_password {
                    item = ("lock-keyhole", "Change password", Ask(Form::Protect));
                }
                if self.grid() && item.1 == "Organize pages" {
                    item = ("book-open", "Return to reader", Grid);
                }
                entries.push(item);
                if is_protect && has_password {
                    entries.push(("lock-open", "Remove password", Unprotect));
                }
            }
            let body = col().children(entries.into_iter().map(|item| {
                let is_panel = matches!(item.2, TogglePanel(_));
                self.entry(item, color, cx)
                    .reveal_on_focus(&self.tools_scroll)
                    .when(is_panel, |e| {
                        e.child(spacer())
                            .child(icon("chevron-right", 14.).text_color(c.muted))
                    })
            }));
            inner = inner.child(self.pdf_group(label, label, body, cx));
        }
        inner
    }

    fn entries(&self, items: impl IntoIterator<Item = Item>, cx: &Context<Self>) -> Div {
        let c = self.colors();
        col().children(items.into_iter().map(|item| self.entry(item, c.accent, cx)))
    }

    fn annotations(&self, cx: &Context<Self>) -> Div {
        let tools = [
            tool_item(Tool::Highlight, "Highlight"),
            tool_item(Tool::Underline, "Underline"),
            tool_item(Tool::Box, "Rectangle"),
            tool_item(Tool::Pen, "Draw"),
            tool_item(Tool::Note, "Add sticky note"),
            tool_item(Tool::Sign, "Draw signature"),
        ];
        let body = row().children(tools.into_iter().map(|(symbol, title, cmd)| {
            let tip = match cmd {
                Mode(Tool::Box) => review::RECTANGLE_TOOLTIP,
                Mode(Tool::Sign) => "Draw signature · ink only",
                _ => title,
            };
            let selected = matches!(cmd, Mode(tool) if self.tool == tool);
            button(title, title, cmd, cx)
                .tip(tip)
                .selected(selected)
                .min_w_0()
                .flex_1()
                .h(px(32.))
                .child(icon(symbol, 16.))
        }));
        self.pdf_group("pdf-annotations", "Annotate", body, cx)
    }

    fn document_actions(&self, pages: bool, cx: &Context<Self>) -> Div {
        let actions = self.entries(
            [
                ("stamp", "Watermark", Ask(Form::Watermark)),
                ("list-ordered", "Add page numbers", Ask(Form::NumberPages)),
                if pages {
                    ("paperclip", "Attach file", Pick(crate::Pick::Attach))
                } else {
                    ("files", "Page tools", TogglePanel(Panel::Pages))
                },
                ("layers-2", "Flatten PDF", Flatten),
            ],
            cx,
        );
        self.pdf_group("pdf-document-actions", "Document", actions, cx)
    }

    fn inspector_edit(&self, inner: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let content = self
            .content_panel(cx)
            .debug_selector(|| "edit-page-content".into());
        let tool = |(symbol, title, command): Item| {
            let selected = matches!(command, Mode(tool) if self.tool == tool);
            btn(title, symbol, title, command, cx).selected(selected)
        };
        let tools = row()
            .justify_between()
            .child(tool(tool_item(Tool::Text, "Add text")))
            .child(
                Self::add_image_button("add-content-image", cx)
                    .enabled(!self.content.is_editing() || self.clean_picture_selection()),
            )
            .child(tool(artwork_tool()))
            .child(tool(qr_tool()))
            .child(tool(studio_tool()));
        inner
            .child(content)
            .child(self.pdf_group("pdf-edit-tools", "Content tools", tools, cx))
            .child(self.annotations(cx))
            .child(self.document_actions(false, cx))
    }

    fn inspector_pages(
        &self,
        inner: Stateful<Div>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let rotate = row().gap(px(6.)).children(
            [
                ("rotate-ccw", "Rotate left", -90),
                ("rotate-cw", "Rotate right", 90),
            ]
            .into_iter()
            .map(|(symbol, title, angle)| {
                button(title, title, Rotate(angle), cx)
                    .tip(title)
                    .outline()
                    .h(px(32.))
                    .flex_1()
                    .gap(px(5.))
                    .child(icon(symbol, 16.))
                    .child(if angle < 0 { "−90°" } else { "+90°" })
            }),
        );
        let page = col()
            .child(rotate.mb(px(4.)))
            .child(self.entries(
                [
                    ("copy", "Duplicate page", Duplicate),
                    ("file-plus", "Insert blank page", Blank),
                    ("file-input", "Insert from file", Pick(crate::Pick::Insert)),
                ],
                cx,
            ))
            .child(self.entry(("trash", "Delete page", Delete), c.danger, cx));
        let insert = self.entries([tool_item(Tool::Text, "Add text"), qr_tool()], cx);
        inner
            .child(self.pdf_group("pdf-current-page", "Current page", page, cx))
            .child(self.pdf_group("pdf-page-insert", "Insert", insert, cx))
            .child(self.annotations(cx))
            .child(self.document_actions(true, cx))
    }

    fn inspector_layers(
        &self,
        inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let layers = &doc.info.layers;
        if layers.is_empty() {
            return inner.child(inspector_note(c, "This PDF has no optional layers."));
        }
        let body = col().children(layers.iter().enumerate().map(|(i, l)| {
            let label = format!("{} {}", if l.visible { "Hide" } else { "Show" }, l.name);
            button(("layer", i), label.clone(), Layer(i), cx)
                .tip(label)
                .w_full()
                .h(px(32.))
                .px(px(4.))
                .gap(px(8.))
                .justify_start()
                .text_color(if l.visible { c.fg } else { c.muted })
                .child(icon(if l.visible { "eye" } else { "eye-off" }, 16.))
                .child(div().min_w_0().truncate().child(l.name.clone()))
        }));
        inner
            .child(self.pdf_group("pdf-visibility", "Visibility", body, cx))
            .child(inspector_note(
                c,
                "Layer visibility only changes this view. Saving keeps the original settings.",
            ))
    }

    fn inspector_fields(
        &self,
        inner: Stateful<Div>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let ink = self.entries(
            [
                tool_item(Tool::Text, "Add text"),
                tool_item(Tool::Sign, "Draw signature"),
            ],
            cx,
        );
        let fields = col()
            .when_else(
                self.has_form_rows(),
                |panel| {
                    panel.child(self.form_rows(cx)).child(self.entry(
                        ("reset", "Reset fields", ResetForm),
                        c.muted,
                        cx,
                    ))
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
            ));
        inner
            .child(self.pdf_group("pdf-fill", "Write on page", ink, cx))
            .child(self.pdf_group("pdf-fields", "Form fields", fields, cx))
    }

    fn fields_export(&self, cx: &Context<Self>) -> Div {
        div().flex_none().py(px(8.)).child(
            button(
                "Save flattened copy…",
                "Save flattened copy…",
                StaticCopy,
                cx,
            )
            .primary()
            .w_full()
            .h(px(32.))
            .gap(px(6.))
            .child(icon("layers-2", 15.))
            .child("Save flattened copy…"),
        )
    }

    fn inspector_files(
        &self,
        inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let files = &doc.info.attachments;
        let body = col()
            .when(files.is_empty(), |s| {
                s.child(inspector_note(c, "No files attached to this PDF."))
            })
            .children(files.iter().enumerate().map(|(i, a)| {
                let kind = std::path::Path::new(&a.name)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or("File")
                    .to_uppercase();
                let size = a
                    .size
                    .map(document::size_label)
                    .unwrap_or_else(|| "Size unknown".into());
                let label = format!("Save {}", a.name);
                row()
                    .py(px(5.))
                    .gap(px(6.))
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(a.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(c.muted)
                                    .child(format!("{kind} · {size}")),
                            ),
                    )
                    .child(
                        button(("file", i), label.clone(), Attachment(i), cx)
                            .tip(label)
                            .size(px(32.))
                            .child(icon("download", 16.)),
                    )
            }));
        inner
            .child(self.pdf_group("pdf-attachments", "Embedded files", body, cx))
            .child(
                labeled(
                    "Attach file",
                    "paperclip",
                    "Attach file",
                    Pick(crate::Pick::Attach),
                    cx,
                )
                .outline()
                .w_full()
                .h(px(32.))
                .justify_center(),
            )
    }

    fn inspector_properties(
        &self,
        inner: Stateful<Div>,
        doc: &Document,
        c: Colors,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let info = &doc.info;
        let value_row = |key: &'static str, value: String| {
            row()
                .min_h(px(30.))
                .gap(px(8.))
                .child(div().flex_none().text_color(c.muted).child(key))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_right()
                        .truncate()
                        .child(value.clone())
                        .id(key)
                        .tooltip(move |_, cx| ::ui::tooltip(value.clone(), cx)),
                )
        };
        let file = col()
            .child(value_row("File", doc.display_name()))
            .child(value_row("Pages", self.count().to_string()))
            .child(value_row("Size", document::size_label(doc.bytes.len())))
            .child(value_row("PDF version", info.pdf_version.clone()));
        let metadata = col()
            .child(self.metadata_row(doc, "Title", "Enter a title", c, window, cx))
            .child(self.metadata_row(doc, "Author", "Enter a name", c, window, cx))
            .when(doc.allows_modification(), |s| {
                s.child(inspector_note(
                    c,
                    "Save the PDF to keep title and author changes.",
                ))
            });
        let security = col().child(value_row(
            "Protection",
            doc.security_summary()
                .map_or_else(|| "None".into(), |s| s.method),
        ));
        inner
            .child(self.pdf_group("pdf-file-info", "Document", file, cx))
            .child(self.pdf_group("pdf-metadata", "Metadata", metadata, cx))
            .child(self.pdf_group("pdf-security", "Security", security, cx))
    }

    fn metadata_row(
        &self,
        doc: &Document,
        key: &'static str,
        placeholder: &'static str,
        c: Colors,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let id = doc.id;
        let name = key.to_ascii_lowercase();
        let label = div().text_size(px(12.)).text_color(c.muted).child(key);
        let action_size = px(if window.last_input_was_touch() {
            32.
        } else {
            26.
        });
        let editable = doc.allows_modification();
        if editable && let Some(draft) = self.metadata_input.as_ref().filter(|d| d.key == key) {
            let button = |title: String, glyph, apply| {
                let field = draft.field.clone();
                ::ui::action_button(
                    title.clone(),
                    title.clone(),
                    cx.listener(move |editor, _, w, cx| {
                        if editor.pdf_active() == Some(id)
                            && editor
                                .metadata_input
                                .as_ref()
                                .is_some_and(|d| d.field == field)
                        {
                            editor.finish_metadata_edit(apply, w, cx);
                        }
                    }),
                )
                .size(action_size)
                .tip(title)
                .child(icon(glyph, 14.))
            };
            return col().min_w_0().gap(px(4.)).child(label).child(
                row()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        ::ui::compact_field(&draft.field, |i| {
                            ::ui::input_height(i.aria_label(key), px(32.))
                        })
                        .flex_1()
                        .p_0(),
                    )
                    .child(button(format!("Cancel {name} edit"), "x", false))
                    .child(button(format!("Apply {name}"), "check", true).outline()),
            );
        }
        let value = if key == "Title" {
            &doc.info.title
        } else {
            &doc.info.author
        };
        let value = value.clone().unwrap_or_default();
        let empty = value.is_empty();
        let edit = format!("Edit {name}");
        row()
            .min_h(px(30.))
            .gap(px(8.))
            .child(label.flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate()
                    .when(empty, |d| d.text_color(c.muted))
                    .child(if empty {
                        format!("No {name}")
                    } else {
                        value.clone()
                    })
                    .id(key)
                    .when(!empty, |d| {
                        d.tooltip(move |_, cx| ::ui::tooltip(value.clone(), cx))
                    }),
            )
            .when(editable, |row| {
                row.child(
                    ::ui::action_button(
                        edit.clone(),
                        edit.clone(),
                        cx.listener(move |editor, _, w, cx| {
                            if editor.pdf_active() == Some(id) {
                                editor.start_metadata_edit(key, placeholder, w, cx);
                            }
                        }),
                    )
                    .size(action_size)
                    .tip(edit)
                    .child(icon("pencil", 13.)),
                )
            })
    }

    fn start_metadata_edit(
        &mut self,
        key: &'static str,
        placeholder: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self
            .doc()
            .filter(|doc| self.panel == Some(Panel::Properties) && doc.allows_modification())
        else {
            return;
        };
        let value = doc.info_value(key).unwrap_or_default();
        let field = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(placeholder)
                .default_value(value)
        });
        cx.subscribe_in(&field, w, |editor, field, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && editor
                    .metadata_input
                    .as_ref()
                    .is_some_and(|d| &d.field == field)
            {
                editor.finish_metadata_edit(true, w, cx);
            }
        })
        .detach();
        w.focus(&field.focus_handle(cx), cx);
        field.update(cx, |state, cx| state.select_all(w, cx));
        self.metadata_input = Some(MetadataInput { key, field });
        cx.notify();
    }

    pub(crate) fn finish_metadata_edit(
        &mut self,
        apply: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = &self.metadata_input else {
            return;
        };
        let value = draft.field.read(cx).value();
        let value = value.trim();
        let key = draft.key;
        if apply
            && self.panel == Some(Panel::Properties)
            && self.doc().is_some_and(|doc| {
                doc.allows_modification() && doc.info_value(key).unwrap_or_default() != value
            })
            && let Err(error) = self.edit(
                Edit::SetInfo {
                    key: key.into(),
                    value: value.into(),
                },
                cx,
            )
        {
            if let Some(draft) = &self.metadata_input {
                w.focus(&draft.field.focus_handle(cx), cx);
            }
            self.notice_error(error, cx);
            return;
        }
        self.metadata_input = None;
        w.focus(&self.focus, cx);
        cx.notify();
    }
}
