use super::*;
use Command::*;
use gpui_component::{Sizable as _, live_region::LiveRegion, spinner::Spinner};
use ui::surface::SurfaceExt as _;
use ui::{active, bind, btn, button, control, labeled, spacer};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Tools,
    Comments,
    Search,
    Layers,
    Fields,
    Properties,
    Edit,
    Export,
    Files,
    Pages,
}

impl Panel {
    fn name(self) -> &'static str {
        match self {
            Self::Tools => "All tools",
            Self::Comments => "Comments",
            Self::Search => "Find",
            Self::Layers => "Layers",
            Self::Fields => "Fill & sign",
            Self::Properties => "Document info",
            Self::Edit => "Edit PDF",
            Self::Export => "Export PDF",
            Self::Files => "Attachments",
            Self::Pages => "Page tools",
        }
    }
}

pub type Item = (&'static str, &'static str, Command);
fn tool_item(tool: Tool, label: &'static str) -> Item {
    (tool.icon(), label, Mode(tool))
}

pub fn tools() -> Vec<(&'static str, u32, Vec<Item>)> {
    vec![
        (
            "Edit",
            0x3475df,
            vec![
                ("file-pen-line", "Edit PDF", TogglePanel(Panel::Edit)),
                (
                    "message-square-text",
                    "Comments",
                    TogglePanel(Panel::Comments),
                ),
                ("signature", "Fill & sign", TogglePanel(Panel::Fields)),
            ],
        ),
        (
            "Organize",
            0x8661d2,
            vec![
                ("layout-grid", "Organize pages", Grid),
                ("combine", "Combine files", Pick(crate::Pick::Combine)),
                ("scissors", "Split PDF", Split),
                ("copy-plus", "Extract pages", Extract),
            ],
        ),
        (
            "Convert",
            0x13866e,
            vec![
                ("file-plus", "Create PDF", New),
                ("file-output", "Export PDF", TogglePanel(Panel::Export)),
                ("shrink", "Compress PDF", Compress),
            ],
        ),
        (
            "Document",
            0xc56c27,
            vec![
                ("lock-keyhole", "Protect PDF", Ask(Form::Protect)),
                ("layers", "Layers", TogglePanel(Panel::Layers)),
                ("paperclip", "Attachments", TogglePanel(Panel::Files)),
                ("info", "Document info", TogglePanel(Panel::Properties)),
            ],
        ),
    ]
}

pub fn commands(has_doc: bool) -> Vec<Item> {
    let mut list = vec![
        ("folder-open", "Open file", Pick(crate::Pick::Open)),
        ("file-plus", "New PDF", New),
        ("book-open", "Open sample", Example),
        ("moon", "Switch theme", Theme),
        ("maximize", "Full screen", Fullscreen),
    ];
    if has_doc {
        list.extend([
            ("save", "Save", Save(false)),
            ("save-all", "Save as…", Save(true)),
            ("search", "Find text", Search),
            (
                "list-ordered",
                "Toggle continuous scrolling",
                Command::ToggleContinuous,
            ),
            ("focus", "Toggle focus mode", Command::ToggleFocusMode),
            ("scan", "Fit page", Fit),
            ("move-horizontal", "Fit width", Width),
            ("zoom-in", "Actual size", Actual),
            (
                "grid-3x3",
                "Show or hide grid",
                Alignment(alignment::Change::ShowGrid),
            ),
            (
                "magnet",
                "Toggle snap to grid",
                Alignment(alignment::Change::SnapGrid),
            ),
            (
                "scan",
                "Toggle snap to page",
                Alignment(alignment::Change::SnapPage),
            ),
            ("rotate-cw", "Rotate right", Rotate(90)),
            tool_item(Tool::Text, "Add text"),
            tool_item(Tool::Highlight, "Highlight"),
            tool_item(Tool::Underline, "Underline"),
            tool_item(Tool::Pen, "Draw"),
            tool_item(Tool::Box, review::RECTANGLE_TOOLTIP),
            tool_item(Tool::Sign, "Draw signature · ink only"),
            tool_item(Tool::Note, "Add sticky note"),
            ("stamp", "Watermark", Ask(Form::Watermark)),
            ("list-ordered", "Add page numbers", Ask(Form::NumberPages)),
            ("paperclip", "Attach file", Pick(crate::Pick::Attach)),
            ("layers-2", "Flatten PDF", Ask(Form::Flatten)),
            ("bookmark-plus", "Add bookmark", Ask(Form::Bookmark)),
            ("panel-left", "Toggle navigation", ToggleLeft),
            ("file-input", "Insert pages", Pick(crate::Pick::Insert)),
            ("image-plus", "Add image", Pick(crate::Pick::Image)),
            ("file-image", "Export PNG images…", Png),
            ("layers-2", "Save flattened copy…", StaticCopy),
            ("folder-open", "Show last output in Finder", RevealOutput),
            ("lock-keyhole", "Remove protection", Unprotect),
            tool_item(Tool::EditText, "Edit existing text"),
            tool_item(Tool::EditImage, "Edit images and artwork"),
            tool_item(Tool::Move, "Move components"),
            ("user", "Set comment author", Ask(Form::CommentAuthor)),
            ("file-text", "Export text", Text),
        ]);
        for (_, _, group) in tools() {
            list.extend(group);
        }
    }
    list
}

fn heading(title: &str, c: Colors) -> Div {
    div()
        .text_color(c.muted)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .px(px(10.))
        .pb(px(3.))
        .child(title.to_owned())
}

impl Editor {
    fn entry(&self, (symbol, title, cmd): Item, color: Rgba, cx: &Context<Editor>) -> ui::Control {
        let selected = matches!(cmd, Mode(tool) if self.tool == tool && !self.grid);
        let rectangle = matches!(cmd, Mode(Tool::Box));
        active(
            bind(
                title,
                if rectangle {
                    review::RECTANGLE_TOOLTIP
                } else {
                    title
                },
                cmd,
                cx,
            ),
            selected,
            self.colors(),
        )
        .when(rectangle, |entry| {
            entry.tooltip(|_, cx| ui::tooltip(review::RECTANGLE_TOOLTIP, cx))
        })
        .w_full()
        .gap(px(11.))
        .px(px(10.))
        .h(px(36.))
        .child(icon(symbol, 17.).text_color(color))
        .child(title)
    }
}

fn outlines(
    items: &[baya_pdf_engine::render::OutlineItem],
    depth: usize,
    list: &mut Vec<(String, usize, usize)>,
) {
    for item in items {
        if let Some(page) = item.page {
            list.push((item.title.clone(), page, depth));
        }
        outlines(&item.children, depth + 1, list);
    }
}

impl Editor {
    pub fn navigation(&self, width: f32, height: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let tab = |id: &'static str, selected: bool| {
            let c1 = c;
            control(id, id, c)
                .debug_selector(move || id.into())
                .h(px(29.))
                .justify_center()
                .flex_1()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected { c.fg } else { c.muted })
                .child(id)
                .when(selected, move |s| s.surface(c1.bg, None).shadow_sm())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bookmarks = id == "Bookmarks";
                    this.reveal_page(this.page());
                    cx.notify();
                }))
        };
        let top = row()
            .mx(px(12.))
            .my(px(13.))
            .p(px(3.))
            .h(px(35.))
            .squircle(px(10.), c.hover)
            .flex_none()
            .child(tab("Pages", !self.bookmarks))
            .child(tab("Bookmarks", self.bookmarks));
        let mut panel = col()
            .w(px(width))
            .flex_none()
            .border_r_1()
            .border_color(c.line)
            .bg(c.soft)
            .child(top);
        if self.bookmarks {
            let mut list = vec![];
            if let Some(doc) = self.doc() {
                outlines(&doc.info.outline, 0, &mut list);
            }
            let content = col()
                .id("outline")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(10.))
                .when(list.is_empty(), |s| s.child(heading("No bookmarks yet", c)))
                .children(list.into_iter().enumerate().map(|(i, (label, n, depth))| {
                    active(
                        bind(("outline", i), label.clone(), Jump(n), cx),
                        n == self.page(),
                        c,
                    )
                    .w_full()
                    .gap(px(7.))
                    .pl(px(8. + (depth.min(4) * 10) as f32))
                    .pr(px(6.))
                    .h(px(35.))
                    .child(icon("bookmark", 14.))
                    .child(div().min_w_0().flex_1().truncate().child(label))
                    .child(div().text_size(px(11.)).child((n + 1).to_string()))
                }));
            panel = panel.child(content).child(
                row().p(px(10.)).border_t_1().border_color(c.line).child(
                    labeled(
                        "add-bm",
                        "bookmark-plus",
                        "Add bookmark",
                        Ask(Form::Bookmark),
                        cx,
                    )
                    .w_full()
                    .justify_center()
                    .outline(),
                ),
            );
        } else {
            let range = self.visible_thumbs(width, height, false);
            let count = self.count();
            let before = range.start as f32 * canvas::THUMB;
            let after = count.saturating_sub(range.end) as f32 * canvas::THUMB;
            panel = panel
                .child(
                    col()
                        .id("thumbs")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.nav_scroll)
                        .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                        .child(div().flex_none().h(px(before)))
                        .children(range.map(|n| self.thumbnail(n, false, cx)))
                        .child(div().flex_none().h(px(after))),
                )
                .child(
                    row()
                        .flex_none()
                        .justify_between()
                        .px(px(15.))
                        .h(px(47.))
                        .border_t_1()
                        .border_color(c.line)
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(format!("{count} page{}", if count == 1 { "" } else { "s" }))
                        .child(btn(
                            "nav-grid",
                            "layout-grid",
                            "Organize pages  ⇧⌘O",
                            Grid,
                            cx,
                        )),
                );
        }
        panel
    }

    pub fn inspector(&self, width: f32, p: Panel, cx: &Context<Self>) -> Div {
        let c = self.colors();

        let Some(doc) = self.doc() else { return div() };
        let formatting = self.markup.visible(p, self.tool);
        let lock = match p {
            Panel::Comments => self.selected_comment_lock(cx),
            Panel::Edit if !formatting => self.selected_content_lock(cx),
            _ => None,
        };
        let (back_label, back) = if formatting && p == Panel::Edit {
            ("Edit PDF tools", Mode(Tool::EditText))
        } else if formatting {
            ("Back to comments", Mode(Tool::Select))
        } else {
            ("All tools", TogglePanel(Panel::Tools))
        };
        let mut head = row()
            .flex_none()
            .h(px(53.))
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
                    .child(p.name()),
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
        let info = &doc.info;
        let plain = |text: &str| {
            div()
                .p(px(10.))
                .text_color(c.muted)
                .text_size(px(13.))
                .child(text.to_string())
        };
        match p {
            Panel::Tools => {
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
            }
            Panel::Edit | Panel::Comments if formatting => {
                inner = inner.child(self.markup_panel(cx));
            }
            Panel::Edit => {
                inner = inner.child(self.content_panel(cx)).children(
                    [
                        tool_item(Tool::Text, "Add text"),
                        tool_item(Tool::Highlight, "Highlight"),
                        tool_item(Tool::Underline, "Underline"),
                        tool_item(Tool::Box, "Rectangle"),
                        tool_item(Tool::Pen, "Draw"),
                        tool_item(Tool::Note, "Add sticky note"),
                        tool_item(Tool::Sign, "Draw signature"),
                        ("stamp", "Watermark", Ask(Form::Watermark)),
                        ("list-ordered", "Add page numbers", Ask(Form::NumberPages)),
                        ("layers-2", "Flatten PDF", Ask(Form::Flatten)),
                        ("files", "Page tools", TogglePanel(Panel::Pages)),
                    ]
                    .into_iter()
                    .map(|item| self.entry(item, c.accent, cx)),
                );
            }
            Panel::Pages => {
                inner = inner.children(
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
                        ("stamp", "Watermark", Ask(Form::Watermark)),
                        ("list-ordered", "Add page numbers", Ask(Form::NumberPages)),
                        ("paperclip", "Attach file", Pick(crate::Pick::Attach)),
                        ("layers-2", "Flatten PDF", Ask(Form::Flatten)),
                        ("copy", "Duplicate page", Duplicate),
                        ("file-plus", "Insert blank page", Blank),
                        ("file-input", "Insert from file", Pick(crate::Pick::Insert)),
                        ("trash", "Delete page", Delete),
                    ]
                    .into_iter()
                    .map(|item| self.entry(item, c.accent, cx)),
                )
            }
            Panel::Export => {
                inner = inner.children(
                    [
                        ("file-image", "PNG images…", Png),
                        ("file-text", "Text as TXT…", Text),
                        ("copy-plus", "Extract pages…", Extract),
                        ("layers-2", "Save flattened copy…", StaticCopy),
                        ("shrink", "Compress PDF…", Compress),
                        ("save-all", "Save PDF as…", Save(true)),
                        ("folder-open", "Show last output in Finder", RevealOutput),
                    ]
                    .into_iter()
                    .map(|item| self.entry(item, c.accent, cx)),
                )
            }
            Panel::Comments => {
                let (list, count) = self.review_panel(cx);
                head = head.child(
                    div()
                        .ml(px(3.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(count.to_string()),
                );
                inner = inner.child(list);
            }
            Panel::Search => {
                if self.no_text {
                    inner = inner.child(plain("No searchable text in this PDF. For scanned pages, run OCR on a copy, then reopen it to find or select text."))
                        .child(self.entry(tool_item(Tool::Text,"Add text"),c.accent,cx));
                }
                inner = inner.track_scroll(&self.search_scroll).children(
                    self.results.iter().enumerate().map(|(i, (page, _, text))| {
                        let page = *page;
                        active(control(("result", i), text.clone(), c), i == self.result, c)
                            .w_full()
                            .p(px(9.))
                            .child(
                                col()
                                    .w_full()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("Page {}", page + 1)),
                                    )
                                    .child(div().child(text.clone())),
                            )
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.dispatch(SelectSearchResult { page, index: i }, w, cx);
                            }))
                    }),
                );
            }
            Panel::Layers => {
                inner = inner.child(plain("Visibility changes affect this view only. Saving keeps the PDF’s original layer settings."));
                if info.layers.is_empty() {
                    inner = inner.child(plain("This PDF has no optional layers."));
                }
                inner = inner.children(info.layers.iter().enumerate().map(|(i, l)| {
                    bind(("layer", i), l.name.clone(), Layer(i), cx)
                        .w_full()
                        .p(px(9.))
                        .gap(px(8.))
                        .child(icon(if l.visible { "eye" } else { "eye-off" }, 16.))
                        .child(div().truncate().child(l.name.clone()))
                }));
            }
            Panel::Fields => {
                inner = inner
                    .child(self.entry(tool_item(Tool::Sign, "Draw signature · ink only"), c.accent, cx))
                    .child(plain("Drawn signatures are editable ink. They don’t certify identity. Flatten a copy to make marks and form answers part of the page."))
                    .child(self.entry(("layers-2","Save flattened copy…",StaticCopy),c.accent,cx))
                    .child(self.entry(tool_item(Tool::Text, "Add text"), c.accent, cx));
                if !self.has_form_rows() {
                    inner = inner.child(plain(
                        "No form fields. Select Add text to write on the page.",
                    ));
                }
                inner = inner.child(self.form_rows(cx));
                if self.has_form_rows() {
                    inner = inner.child(self.entry(
                        ("rotate-ccw", "Reset fields", ResetForm),
                        c.muted,
                        cx,
                    ));
                }
            }
            Panel::Files => {
                inner = inner.child(self.entry(
                    ("paperclip", "Attach file", Pick(crate::Pick::Attach)),
                    c.accent,
                    cx,
                ));
                if info.attachments.is_empty() {
                    inner = inner.child(plain("No files attached to this PDF."));
                }
                inner = inner.children(info.attachments.iter().enumerate().map(|(i, a)| {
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
                }));
            }
            Panel::Properties => {
                inner = inner.child(plain(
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
                    inner =
                        inner
                            .child(heading(key, c))
                            .child(div().px(px(10.)).pb(px(14.)).child(if value.is_empty() {
                                "—".into()
                            } else {
                                value
                            }));
                }
                inner = inner
                    .child(self.entry(
                        ("pencil", "Edit title", Ask(Form::Info("Title"))),
                        c.accent,
                        cx,
                    ))
                    .child(self.entry(
                        ("user", "Edit author", Ask(Form::Info("Author"))),
                        c.accent,
                        cx,
                    ));
            }
        }
        let has_matches = !self.results.is_empty();
        let inner = if p == Panel::Search && has_matches {
            // Keep the rows as direct children of the scroll container for scroll_to_item.
            let search_version = self.search_version.load(Ordering::Relaxed);
            col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    inner
                        .debug_selector(|| "find-results".into())
                        .with_animation(
                            ("find-results-in", search_version),
                            motion::enter(180),
                            |list, progress| {
                                list.relative()
                                    .top(px(10. * (1. - progress)))
                                    .opacity(0.65 + 0.35 * progress)
                            },
                        ),
                )
                .into_any_element()
        } else {
            inner.into_any_element()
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
                let status = if self.searching {
                    "Searching…".into()
                } else if has_matches {
                    format!(
                        "{} of {}{}",
                        self.result + 1,
                        self.results.len(),
                        if self.results.len() >= 1000 { "+" } else { "" }
                    )
                } else if self.no_text {
                    "No text layer".into()
                } else if self.query.is_empty() {
                    String::new()
                } else {
                    "No matches".into()
                };
                s.child(
                    col()
                        .flex_none()
                        .px(px(9.))
                        .child(ui::field(&self.search, false, |input| {
                            input.aria_label("Find in document").cleanable(true)
                        }))
                        .child(
                            row()
                                .pl(px(7.))
                                .pb(px(8.))
                                .text_color(c.muted)
                                .when(self.searching, |row| {
                                    row.child(
                                        div()
                                            .debug_selector(|| "find-spinner".into())
                                            .flex_none()
                                            .mr(px(6.))
                                            .child(
                                                Spinner::new()
                                                    .with_size(px(14.))
                                                    .color(c.muted.into())
                                                    .ease(gpui::linear),
                                            ),
                                    )
                                })
                                .child(LiveRegion::new("find-status", status))
                                .child(spacer())
                                .child(
                                    btn(
                                        "prev-find",
                                        "chevron-up",
                                        "Previous match",
                                        Match(true),
                                        cx,
                                    )
                                    .enabled(has_matches),
                                )
                                .child(
                                    btn(
                                        "next-find",
                                        "chevron-down",
                                        "Next match",
                                        Match(false),
                                        cx,
                                    )
                                    .enabled(has_matches),
                                ),
                        ),
                )
            })
            .child(inner)
    }
}
