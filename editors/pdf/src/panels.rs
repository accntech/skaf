mod inspector;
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
    Studio,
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
            Self::Studio => "Form Studio",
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
pub(super) const STUDIO_ICON: &str = "clipboard-list";

pub(super) fn tool_item(tool: Tool, label: &'static str) -> Item {
    (tool.icon(), label, Mode(tool))
}

pub(super) fn add_image_tool() -> Item {
    ("image-plus", "Add image…", Pick(crate::Pick::Image))
}

pub(super) fn artwork_tool() -> Item {
    tool_item(Tool::EditImage, "Move or resize artwork")
}

pub(super) fn studio_tool() -> Item {
    (STUDIO_ICON, "Form Studio", TogglePanel(Panel::Studio))
}

pub(super) fn qr_tool() -> Item {
    tool_item(Tool::QrCode, "QR code")
}

pub fn tools() -> Vec<(&'static str, u32, Vec<Item>)> {
    vec![
        (
            "Edit",
            0x3475df,
            vec![
                ("file-pen-line", "Edit PDF", TogglePanel(Panel::Edit)),
                studio_tool(),
                add_image_tool(),
                qr_tool(),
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
                ("file-plus", "New…", Ask(Form::NewFile)),
                ("printer", "Print", Ask(Form::Print)),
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

pub fn new_files() -> [Item; 4] {
    FileFormat::ALL.map(|format| (format.symbol(), format.new_label(), New(format)))
}

pub fn commands(has_doc: bool) -> Vec<Item> {
    let mut list = vec![("folder-open", "Open file", Pick(crate::Pick::Open))];
    list.extend(new_files());
    list.extend(FileFormat::ALL.map(|format| {
        let (label, _) = file_picker::open_format(format);
        (
            format.symbol(),
            label,
            Pick(crate::Pick::OpenFormat(format)),
        )
    }));
    list.extend([
        ("moon", "Switch theme", SwitchTheme),
        ("monitor", "Use system theme", SetTheme(ThemeMode::System)),
        (
            "settings",
            "Settings",
            Ask(Form::Settings(SettingsSection::General)),
        ),
        (
            "palette",
            "Appearance settings",
            Ask(Form::Settings(SettingsSection::Appearance)),
        ),
        ("maximize", "Full screen", Fullscreen),
    ]);
    if !has_doc {
        list.push(qr_tool());
    } else {
        list.extend([
            ("save", "Save", Save(false)),
            ("save-all", "Save as…", Save(true)),
            ("search", "Find text", Search),
            (
                "continuous-scroll",
                "Toggle continuous scrolling",
                Command::ToggleContinuous,
            ),
            ("focus", "Toggle focus mode", Command::ToggleFocusMode),
            ("fit-page", "Fit page", Fit),
            ("move-horizontal", "Fit width", Width),
            ("actual-size", "Actual size", Actual),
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
            ("layers-2", "Flatten PDF", Flatten),
            ("bookmark-plus", "Add bookmark", Ask(Form::Bookmark)),
            ("panel-left", "Toggle navigation", ToggleLeft),
            ("file-input", "Insert pages", Pick(crate::Pick::Insert)),
            ("file-image", "Export pages as images…", Images),
            ("layers-2", "Save flattened copy…", StaticCopy),
            ("folder-open", "Show last output in Finder", RevealOutput),
            ("lock-keyhole", "Remove protection", Unprotect),
            tool_item(Tool::EditText, "Edit existing text"),
            artwork_tool(),
            tool_item(Tool::Move, "Move components"),
            ("user", "Set comment author", Ask(Form::CommentAuthor)),
            ("file-text", "Export plain text…", Text),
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
        let gap = match cmd {
            TogglePanel(Panel::Studio) => 7.,
            _ => 11.,
        };
        let tip = match cmd {
            Mode(Tool::Box) => Some(review::RECTANGLE_TOOLTIP),
            Flatten => Some("Flatten PDF · Merge comments and form fields into each page."),
            ResetForm => Some("Reset fields · Restore the PDF’s default form values."),
            _ => None,
        };
        let mode = matches!(cmd, Mode(_));
        bind(title, tip.unwrap_or(title), cmd, cx)
            .when(mode, |entry| active(entry, selected, self.colors()))
            .when_some(tip, |entry, text| {
                entry.tooltip(move |_, cx| ui::tooltip(text, cx))
            })
            .w_full()
            .gap(px(gap))
            .px(px(10.))
            .h(px(36.))
            .child(icon(symbol, 17.).text_color(color))
            .child(title)
    }
}

fn outlines(
    items: &[skaf_pdf_engine::render::OutlineItem],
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
    pub fn navigation(
        &self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors();
        let tab = |id: &'static str, selected: bool| {
            let c1 = c;
            control(id, id, c)
                .without_pressed_fill()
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
                .px(px(10.))
                .when(list.is_empty(), |s| s.child(heading("No bookmarks yet", c)))
                .children(list.into_iter().enumerate().map(|(i, (label, n, depth))| {
                    active(
                        bind(("outline", i), label.clone(), ScrollToPage(n), cx),
                        n == self.page(),
                        c,
                    )
                    .debug_selector(move || format!("outline-{i}"))
                    .w_full()
                    .gap(px(7.))
                    .pl(px(8. + (depth.min(4) * 10) as f32))
                    .pr(px(6.))
                    .h(px(35.))
                    .child(icon("bookmark", 14.))
                    .child(div().min_w_0().flex_1().truncate().child(label))
                    .child(div().text_size(px(11.)).child((n + 1).to_string()))
                }));
            panel = panel
                .child(self.page_list(canvas::PageList::Bookmarks, content, cx))
                .child(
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
            let content = col()
                .child(div().flex_none().h(px(before)))
                .children(range.map(|n| self.page_thumbnail(n, false, None, window, cx)))
                .child(div().flex_none().h(px(after)));
            panel = panel
                .child(self.page_list(canvas::PageList::Pages, content, cx))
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

    fn inspector_search(
        &self,
        mut inner: Stateful<Div>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if self.no_text {
            inner = inner.child(inspector_note(c, "No searchable text in this PDF. For scanned pages, run OCR on a copy, then reopen it to find or select text."))
                .child(self.entry(tool_item(Tool::Text,"Add text"),c.accent,cx));
        }
        inner
            .track_scroll(&self.search_scroll)
            .children(self.results.iter().enumerate().map(|(i, (page, _, text))| {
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
            }))
    }

    fn animate_search_results(&self, inner: Stateful<Div>, has_matches: bool) -> AnyElement {
        if has_matches {
            // Keep the rows as direct children of the scroll container for scroll_to_item.
            let search_version = self.search_version.load(Ordering::Relaxed);
            col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(skaf_ui::smooth_scroll_with(
                    inner.debug_selector(|| "find-results".into()),
                    &self.search_scroll,
                ))
                .with_animation(
                    ("find-results-in", search_version),
                    motion::enter(180),
                    |list, progress| {
                        list.relative()
                            .top(px(10. * (1. - progress)))
                            .opacity(0.65 + 0.35 * progress)
                    },
                )
                .into_any_element()
        } else {
            skaf_ui::smooth_scroll_with(inner, &self.search_scroll).into_any_element()
        }
    }

    fn inspector_search_controls(&self, has_matches: bool, c: Colors, cx: &Context<Self>) -> Div {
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
                        btn("prev-find", "chevron-up", "Previous match", Match(true), cx)
                            .enabled(has_matches),
                    )
                    .child(
                        btn("next-find", "chevron-down", "Next match", Match(false), cx)
                            .enabled(has_matches),
                    ),
            )
    }
}

fn inspector_note(c: Colors, text: &str) -> Div {
    div()
        .p(px(10.))
        .text_color(c.muted)
        .text_size(px(13.))
        .child(text.to_string())
}
