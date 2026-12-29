mod inspector;

use super::*;
use crate::ui::{active, bind, btn, button, control, labeled, spacer};
use Command::*;
pub(super) use inspector::MetadataInput;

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
    ("image-plus", "Add image", Pick(crate::Pick::Image))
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
                ("file-image", "Pages as images", Images),
                ("file-text", "Plain text", Text),
            ],
        ),
        (
            "Document",
            0xc56c27,
            vec![
                ("compress-pdf", "Compress PDF", Compress),
                ("layers", "Layers", TogglePanel(Panel::Layers)),
                ("paperclip", "Attachments", TogglePanel(Panel::Files)),
                ("info", "Document info", TogglePanel(Panel::Properties)),
            ],
        ),
        (
            "Security",
            0x546474,
            vec![("lock-keyhole", "Set password", Ask(Form::Protect))],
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
            ("layers-2", "Save flattened copy…", StaticCopy),
            ("folder-open", "Reveal last output", RevealOutput),
            ("lock-open", "Remove password", Unprotect),
            tool_item(Tool::EditText, "Edit existing text"),
            artwork_tool(),
            tool_item(Tool::Move, "Move components"),
            ("user", "Set comment author", Ask(Form::CommentAuthor)),
            ("file-plus", "New…", Ask(Form::NewFile)),
            ("printer", "Print", Ask(Form::Print)),
            (
                "scan",
                "Recognize text on this PDF page",
                Command::RecognizePage,
            ),
            (
                "file-text",
                "Save accessibility report",
                AccessibilityReport,
            ),
            (
                "file-text",
                "Save PDF/A-2b report",
                PdfaReport(skaf_pdf_engine::pdfa::Level::A2b),
            ),
            (
                "file-text",
                "Save PDF/A-3b report",
                PdfaReport(skaf_pdf_engine::pdfa::Level::A3b),
            ),
            ("combine", "Compare with PDF", Command::ComparePdf),
            (
                "signature",
                "Create digitally signed copy",
                ChooseSigningIdentity,
            ),
            (
                "signature",
                "Save signature validation report",
                SignatureReport,
            ),
            (
                "rectangle",
                "Mark selected text for redaction",
                MarkRedaction,
            ),
            (
                "file-plus",
                "Create redacted copy",
                Command::CreateRedactedCopy,
            ),
            ("file-text", "Save redaction audit", AuditRedactions),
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
    fn entry(&self, (symbol, title, cmd): Item, color: Rgba, cx: &Context<Editor>) -> ::ui::Button {
        let selected = matches!(cmd, Mode(tool) if self.tool == tool && !self.grid);
        let tip = match cmd {
            Mode(Tool::Box) => review::RECTANGLE_TOOLTIP,
            Mode(Tool::Sign) => "Draw signature · ink only",
            Flatten => "Flatten PDF · Merge comments and form fields into each page.",
            ResetForm => "Reset fields · Restore the PDF’s default form values.",
            _ => title,
        };
        let mode = matches!(cmd, Mode(_));
        button(title, title, cmd, cx)
            .when(mode, |entry| entry.selected(selected))
            .tip(tip)
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .justify_start()
            .px(px(4.))
            .h(px(32.))
            .child(icon(symbol, 16.).text_color(color))
            .child(div().min_w_0().truncate().child(title))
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
        let document = self.pdf_active().map_or(0, |id| id.0 as usize);
        let triggers =
            [("Pages", false, 0.8), ("Bookmarks", true, 1.2)].map(|(label, bookmarks, weight)| {
                (
                    ::ui::action_button(
                        label,
                        label,
                        cx.listener(move |this, _, _, cx| {
                            this.bookmarks = bookmarks;
                            this.reveal_page(this.page());
                            cx.notify();
                        }),
                    )
                    .child(label),
                    weight,
                )
            });
        let top = ::ui::tabs::weighted_segmented_static(
            ("pdf-navigator-tabs", document),
            "PDF navigation",
            usize::from(self.bookmarks),
            triggers,
            c,
            window,
            cx,
        )
        .mx(px(10.))
        .mt(px(10.))
        .mb(px(8.));
        let mut panel = col()
            .w(px(width))
            .flex_none()
            .border_r_1()
            .border_color(c.line)
            .bg(c.bg)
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
                    .h(px(32.))
                    .text_size(px(13.))
                    .child(icon("bookmark", 14.))
                    .child(div().min_w_0().flex_1().truncate().child(label))
                    .child(div().text_size(px(11.)).child((n + 1).to_string()))
                }));
            panel = panel
                .child(self.page_list(canvas::PageList::Bookmarks, content, cx))
                .child(
                    row().px(px(10.)).h(px(49.)).flex_none().child(
                        labeled(
                            "add-bm",
                            "bookmark-plus",
                            "Add bookmark",
                            Ask(Form::Bookmark),
                            cx,
                        )
                        .w_full()
                        .justify_center()
                        .h(px(32.))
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
                        .px(px(10.))
                        .h(px(49.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(format!("{count} page{}", if count == 1 { "" } else { "s" }))
                        .child(
                            button("nav-grid", "Organize pages", Grid, cx)
                                .tip("Organize pages  ⇧⌘O")
                                .h(px(32.))
                                .px(px(6.))
                                .gap(px(5.))
                                .outline()
                                .child(icon("layout-grid", 15.))
                                .child("Organize"),
                        ),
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
        if self.find_ui.no_text {
            inner = inner.child(inspector_note(c, "No searchable text in this PDF. For scanned pages, run OCR on a copy, then reopen it to find or select text."))
                .child(self.entry(tool_item(Tool::Text,"Add text"),c.accent,cx));
        }
        inner.track_scroll(&self.find_ui.search_scroll).children(
            self.find_ui
                .results
                .iter()
                .enumerate()
                .map(|(i, (page, _, text))| {
                    let page = *page;
                    active(
                        control(("result", i), text.text.clone(), c),
                        i == self.find_ui.result,
                        c,
                    )
                    .w_full()
                    .reveal_on_focus(&self.find_ui.search_scroll)
                    .px(px(6.))
                    .py(px(7.))
                    .child(
                        col()
                            .w_full()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_color(c.muted)
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("Page {}", page + 1)),
                            )
                            .child(div().child(text.styled(c))),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.dispatch(SelectSearchResult { page, index: i }, w, cx);
                    }))
                }),
        )
    }

    fn animate_search_results(&self, inner: Stateful<Div>, has_matches: bool) -> AnyElement {
        if has_matches {
            // Keep the rows as direct children of the scroll container for scroll_to_item.
            let search_version = self.find_ui.search_version.load(Ordering::Relaxed);
            col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(::ui::smooth_scroll_with(
                    inner.debug_selector(|| "find-results".into()),
                    &self.find_ui.search_scroll,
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
            ::ui::smooth_scroll_with(inner, &self.find_ui.search_scroll).into_any_element()
        }
    }

    fn inspector_search_controls(&self, has_matches: bool, c: Colors, cx: &Context<Self>) -> Div {
        let status = if self.find_ui.searching {
            "Searching…".into()
        } else if has_matches {
            format!(
                "{} of {}{}",
                self.find_ui.result + 1,
                self.find_ui.results.len(),
                if self.find_ui.results.len() >= 1000 {
                    "+"
                } else {
                    ""
                }
            )
        } else if self.find_ui.no_text {
            "No text layer".into()
        } else if self.find_ui.query.is_empty() {
            String::new()
        } else {
            "No matches".into()
        };
        crate::ui::find_sidebar_controls(
            &self.find_ui.search,
            status,
            self.find_ui.searching,
            btn("prev-find", "chevron-up", "Previous match", Match(true), cx).enabled(has_matches),
            btn("next-find", "chevron-down", "Next match", Match(false), cx).enabled(has_matches),
            c,
        )
    }
}

fn inspector_note(c: Colors, text: &str) -> Div {
    div()
        .px(px(4.))
        .py(px(6.))
        .line_height(px(17.))
        .text_color(c.muted)
        .text_size(px(12.))
        .child(text.to_string())
}
