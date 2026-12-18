use super::*;
use baya_pdf_engine::Protection;
use baya_pdf_engine::input;
use gpui_component::{FocusTrapElement as _, label::Label, live_region::LiveRegion};
use ui::surface::SurfaceExt as _;
use ui::{btn, button, digits_only, labeled, spacer};

mod appearance;
mod new_pdf;
mod preferences;
mod print;
pub(super) use new_pdf::NewPdf;
pub(super) use preferences::Section as SettingsSection;
pub(super) use print::PrintDefaults;

#[derive(Clone)]
pub enum Form {
    Settings(SettingsSection),
    Error(String),
    MissingRecent(PathBuf),
    Close(bool),
    New(new_pdf::NewPdf),
    Print,
    Bookmark,
    CommentAuthor,
    DuplicateFields(Vec<usize>, usize),
    More,
    CompactTools,
    PageView,
    Compressed(Arc<Vec<u8>>, usize),
    EditNote(usize, usize, String),
    Reply(usize, usize),
    Field(usize),
    Studio(forms::studio::Property),
    Info(&'static str),
    Output(outputs::OutputForm),
    Protect,
    Unlock(PathBuf),
    Commands,
    Zoom,
    QrCode,
    Watermark,
    NumberPages,
}

impl Form {
    fn is_picker(&self) -> bool {
        matches!(self, Self::More | Self::CompactTools | Self::PageView)
    }

    fn is_menu(&self) -> bool {
        matches!(self, Self::Commands) || self.is_picker()
    }

    fn requires_number(&self) -> bool {
        matches!(self, Self::New(_) | Self::NumberPages | Self::Zoom)
    }

    pub(super) fn parse_number(&self, text: &str) -> Result<usize> {
        let (range, message) = match self {
            Self::New(_) => (1..=1000, "Enter a whole number from 1 to 1,000."),
            Self::NumberPages => (
                1..=1_000_000,
                "Choose a starting number from 1 to 1,000,000.",
            ),
            Self::Zoom => (12..=600, "Choose a zoom between 12 and 600."),
            _ => anyhow::bail!("This dialog does not take a number."),
        };
        let value = text
            .parse::<usize>()
            .ok()
            .filter(|n| range.contains(n) && digits_only(text))
            .context(message)?;
        Ok(value)
    }
}

pub struct Dialog {
    pub(super) form: Form,
    pub(super) field_options: Option<forms::FieldOptions>,
    pub(super) stamp: Option<stamps::Stamp>,
    qr: Option<qr_code::Preview>,
    print: Option<Box<print::Setup>>,
    settings: Option<Box<preferences::Setup>>,
    pub(super) input: Option<Entity<InputState>>,
    title: String,
    detail: String,
    action: &'static str,
    pub error: Option<String>,
    pub return_focus: FocusHandle,
    scope: FocusHandle,
    document: Option<(SharedString, SharedString)>,
    submit: FocusHandle,
    selected: usize,
    scroll: ScrollHandle,
}

fn matching_tools(has_doc: bool, query: &str) -> Vec<panels::Item> {
    let query = query.trim().to_lowercase();
    panels::commands(has_doc)
        .into_iter()
        .filter(|(_, name, command)| {
            let aliases = match command {
                Command::Pick(Pick::Combine) => "merge join append",
                Command::Grid => "reorder rearrange move sort pages thumbnails",
                Command::ToggleLeft => "thumbnails bookmarks sidebar",
                Command::Mode(Tool::Highlight) => "marker highlighter",
                Command::Mode(Tool::Pen) => "pen pencil ink freehand",
                Command::Mode(Tool::Text) => "type insert new add text",
                Command::Mode(Tool::EditText) => "change existing text font formatting",
                Command::Mode(Tool::EditImage) => {
                    "move or resize image edit existing images reposition picture photo vector"
                }
                Command::Mode(Tool::QrCode) => {
                    "qrcode generate add edit update place insert link url png"
                }
                Command::Pick(Pick::Image) => "place insert picture photo",
                Command::Save(true) => "pdf image png jpg jpeg tif tiff",
                Command::Images => "png jpg jpeg tif tiff",
                Command::Text => "txt",
                Command::Compress => "reduce size optimize shrink",
                Command::TogglePanel(Panel::Studio) => "prepare form add edit detect fillable fields checkbox radio button signature comb",
                Command::TogglePanel(Panel::Properties) => "properties metadata author title",
                Command::Ask(Form::Protect) => "password encrypt security",
                Command::Unprotect => "remove password unlock decrypt security",
                Command::Ask(Form::Settings(SettingsSection::Appearance)) => {
                    "theme customize colors dark light accent contrast"
                }
                Command::Search => "search in document",
                _ => "",
            };
            let terms = format!("{} {aliases}", name.to_lowercase());
            query.split_whitespace().all(|word| terms.contains(word))
        })
        .collect()
}

fn menu_items(form: &Form, has_doc: bool, query: &str) -> Vec<panels::Item> {
    use Command::*;
    match form {
        Form::CompactTools => vec![
            (Tool::Select.icon(), "Select", Mode(Tool::Select)),
            (Tool::Pan.icon(), "Pan", Mode(Tool::Pan)),
            ("printer", "Print", Ask(Form::Print)),
            (Tool::Move.icon(), "Move components  G", Mode(Tool::Move)),
            (Tool::Text.icon(), "Add text", Mode(Tool::Text)),
            (Tool::Highlight.icon(), "Highlight", Mode(Tool::Highlight)),
            (Tool::Underline.icon(), "Underline", Mode(Tool::Underline)),
            (Tool::Pen.icon(), "Draw", Mode(Tool::Pen)),
            (Tool::Box.icon(), review::RECTANGLE_TOOLTIP, Mode(Tool::Box)),
            (Tool::Note.icon(), "Add note", Mode(Tool::Note)),
            (Tool::Sign.icon(), "Draw signature", Mode(Tool::Sign)),
            (
                Tool::EditText.icon(),
                "Edit existing text",
                Mode(Tool::EditText),
            ),
            panels::add_image_tool(),
            panels::qr_tool(),
            panels::artwork_tool(),
            panels::studio_tool(),
            ("layout-grid", "Organize pages", Grid),
            ("undo-2", "Undo", Undo),
            ("redo-2", "Redo", Redo),
            ("message-square", "Comments", TogglePanel(Panel::Comments)),
            ("panel-right", "All tools", TogglePanel(Panel::Tools)),
        ],
        Form::PageView => vec![
            ("scan", "Fit page", Fit),
            ("move-horizontal", "Fit width", Width),
            ("minus", "Zoom out", Zoom(1. / 1.2)),
            ("plus", "Zoom in", Zoom(1.2)),
            ("zoom-in", "Actual size", Actual),
            ("percent", "Set zoom…", Ask(Form::Zoom)),
            ("list-ordered", "Continuous scrolling", ToggleContinuous),
            ("focus", "Focus mode", ToggleFocusMode),
        ],
        Form::More => vec![
            ("underline", "Underline    U", Mode(Tool::Underline)),
            (Tool::Box.icon(), review::RECTANGLE_TOOLTIP, Mode(Tool::Box)),
            ("signature", "Draw signature    S", Mode(Tool::Sign)),
            ("file-pen-line", "Edit existing text", Mode(Tool::EditText)),
            panels::add_image_tool(),
            panels::qr_tool(),
            panels::artwork_tool(),
            panels::studio_tool(),
            ("layout-grid", "Organize pages", Grid),
            ("printer", "Print", Ask(Form::Print)),
        ],
        _ => matching_tools(has_doc, query),
    }
}

fn document_details(pages: usize, bytes: usize) -> SharedString {
    let page_label = if pages == 1 { "page" } else { "pages" };
    let kb = bytes as f64 / 1024.;
    let (size, unit) = if kb < 1024. {
        (kb, "KB")
    } else {
        (kb / 1024., "MB")
    };
    format!("{pages} {page_label} · {size:.1} {unit}").into()
}

fn document_name(name: SharedString) -> Stateful<Div> {
    div()
        .id("document-name")
        .role(Role::Label)
        .aria_value(name.clone())
        .truncate()
        .text_ellipsis_middle()
        .text_size(px(14.))
        .line_height(px(20.))
        .child(name.clone())
        .tooltip(move |_, cx| ui::tooltip(name.clone(), cx))
}

pub(super) fn document_summary(name: SharedString, details: SharedString, c: Colors) -> Div {
    row()
        .gap(px(12.))
        .p(px(12.))
        .squircle(px(8.), c.footer)
        .child(icon("file-text", 26.).text_color(c.file_icon))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(document_name(name).font_weight(FontWeight::SEMIBOLD))
                .child(
                    Label::new(details)
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(c.muted),
                ),
        )
}

impl Editor {
    pub fn modal_key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        if self.print_key(key, w, cx) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let Some(d) = self.dialog.as_mut() else {
            return;
        };
        if d.form.is_picker() && key == "enter" && d.submit.is_focused(w) {
            self.dispatch(Command::Accept, w, cx);
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        if d.form.is_menu() && matches!(key, "up" | "down") {
            let query = d
                .input
                .as_ref()
                .map(|i| i.read(cx).value())
                .unwrap_or_default();
            let len = menu_items(&d.form, self.active.is_some(), &query).len();
            if len > 0 {
                d.selected = (d.selected + if key == "up" { len - 1 } else { 1 }) % len;
                d.scroll.scroll_to_item(d.selected);
                cx.notify();
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub fn show(&mut self, form: Form, w: &mut Window, cx: &mut Context<Self>) {
        self.closing = None;
        let return_focus = w.focused(cx).unwrap_or_else(|| self.focus.clone());
        let doc = self.doc();
        let (title, detail, action, initial) = match &form {
            Form::Settings(_) => ("Settings", String::new(), "Done", None),
            Form::QrCode => (
                "QR code",
                "Text or URL".into(),
                "Save PNG…",
                Some(String::new()),
            ),
            Form::Watermark => (
                "Watermark",
                "Watermark text".into(),
                "Add",
                Some("DRAFT".into()),
            ),
            Form::NumberPages => (
                "Add page numbers",
                "Starting number".into(),
                "Add",
                Some("1".into()),
            ),
            Form::Error(msg) => ("Couldn’t complete the action", msg.clone(), "OK", None),
            Form::MissingRecent(path) => (
                "File not found",
                format!(
                    "Couldn’t find “{}”. Use Open file to locate it again, or reconnect the drive.",
                    document::name(path)
                ),
                "OK",
                None,
            ),
            Form::Close(_) => (
                "Save changes?",
                "If you discard your changes, they will be lost.".into(),
                "Save",
                None,
            ),
            Form::Print => ("Print", String::new(), "Print", None),
            Form::New(_) => ("New PDF", String::new(), "Create PDF", Some("1".into())),
            Form::Bookmark => (
                "Add bookmark",
                format!("Name for page {}", self.page() + 1),
                "Add",
                Some(format!("Page {}", self.page() + 1)),
            ),
            Form::CommentAuthor => (
                "Comment author",
                "Use this name for new comments and replies. Leave blank to use User.".into(),
                "Save name",
                Some(self.prefs.comment_author.clone()),
            ),
            Form::EditNote(_, _, s) => {
                ("Edit comment", "Comment".into(), "Update", Some(s.clone()))
            }
            Form::Reply(_, _) => ("Reply", "Your comment".into(), "Reply", Some(String::new())),
            Form::Studio(property) => self.studio_dialog(*property),
            Form::Field(i) => self.form_dialog(*i),
            Form::DuplicateFields(..) => (
                "Duplicate pages",
                "Choose how answers on copied pages relate to the originals.".into(),
                "Make independent copies",
                None,
            ),
            Form::More => ("More tools", String::new(), "Run", None),
            Form::CompactTools => ("Tools", String::new(), "Run", None),
            Form::PageView => ("Page view", String::new(), "Run", None),
            Form::Compressed(data, old) => (
                "Save compressed copy?",
                format!(
                    "{} → {}   ·   {:.1}% smaller\nImages may lose detail. Choose a name and location for the copy.",
                    document::size_label(*old),
                    document::size_label(data.len()),
                    100.0 * (old - data.len()) as f64 / *old as f64
                ),
                "Choose location…",
                None,
            ),
            Form::Output(f) => (f.title(), String::new(), f.action(), None),
            Form::Info(key) => (
                "Document properties",
                key.to_string(),
                "Apply",
                Some(doc.and_then(|d| d.info_value(key)).unwrap_or_default()),
            ),
            Form::Protect => (
                "Protect PDF",
                "Choose a password to open this PDF. Save to apply protection.".into(),
                "Protect",
                Some(String::new()),
            ),
            Form::Unlock(path) => (
                "Open protected PDF",
                format!("Password for {}", document::name(path)),
                "Open PDF",
                Some(String::new()),
            ),
            Form::Commands => ("Find a tool", "".into(), "Run", Some(String::new())),
            Form::Zoom => (
                "Zoom",
                "Zoom percentage from 12 to 600".into(),
                "Apply",
                Some(format!("{:.0}", self.scale * 100.)),
            ),
        };
        let input = initial.map(|val| {
            let masked = matches!(form, Form::Protect | Form::Unlock(_))
                || matches!(form,Form::Field(i) if self.password_field(i));
            let input = cx.new(|cx| {
                let state = InputState::new(w, cx)
                    .placeholder(if matches!(form, Form::Commands) {
                        "Search tools and commands"
                    } else if matches!(form, Form::QrCode) {
                        "https://example.com"
                    } else {
                        ""
                    })
                    .default_value(val)
                    .masked(masked);
                if form.requires_number() {
                    state.validate(|text, _| digits_only(text))
                } else {
                    state
                }
            });
            cx.subscribe_in(&input, w, |this, input, event, w, cx| match event {
                InputEvent::PressEnter { .. } => this.dispatch(Command::Accept, w, cx),
                InputEvent::Change => {
                    if let Some(d) = this.dialog.as_mut() {
                        // Let people finish typing before the first submission.
                        if d.error.is_some() && d.form.requires_number() {
                            d.error = d
                                .form
                                .parse_number(&input.read(cx).value())
                                .err()
                                .map(|err| err.to_string());
                        } else {
                            d.error = None;
                        }
                        if matches!(d.form, Form::QrCode) {
                            d.error = qr_code::update(&mut d.qr, &input.read(cx).value(), cx);
                        }
                        if let Some(options) = &mut d.field_options {
                            options.custom_changed();
                        }
                        d.selected = 0;
                        d.scroll.set_offset(Point::default());
                    }
                    this.refresh_stamp(cx);
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            })
            .detach();
            input.update(cx, |field, cx| {
                field.focus(w, cx);
                field.select_all(w, cx);
            });
            input
        });
        let submit = cx.focus_handle().tab_stop(true);
        if input.is_none() && !matches!(form, Form::Settings(_)) {
            w.focus(&submit, cx);
        }
        self.dialog = Some(Dialog {
            field_options: if let Form::Field(i) = &form {
                self.field_options(*i)
            } else {
                None
            },
            stamp: self.make_stamp(&form, w, cx),
            qr: None,
            print: None,
            settings: if let Form::Settings(section) = form {
                Some(Box::new(preferences::Setup::new(
                    &self.prefs,
                    section,
                    w,
                    cx,
                )))
            } else {
                None
            },
            return_focus,
            scope: cx.focus_handle(),
            document: if matches!(form, Form::Close(_)) {
                doc.map(|doc| {
                    (
                        doc.name.clone().into(),
                        document_details(doc.info.pages.len(), doc.bytes.len()),
                    )
                })
            } else {
                None
            },
            submit,
            selected: 0,
            scroll: ScrollHandle::new(),
            form,
            input,
            title: title.into(),
            detail,
            action,
            error: None,
        });
        if matches!(self.dialog.as_ref().map(|d| &d.form), Some(Form::Print))
            && let Err(error) = self.start_print(w, cx)
        {
            self.close_dialog(w, cx);
            self.show(Form::Error(error.to_string()), w, cx);
            return;
        }
        self.refresh_stamp(cx);
        cx.notify();
    }

    pub fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.apply_settings(window, cx) {
            self.message(format!("Could not save the latest settings. {error}"), cx);
        }
        if self
            .dialog
            .as_ref()
            .and_then(|d| d.print.as_ref())
            .is_some_and(|s| s.submitting)
        {
            return;
        }
        if let Some(dialog) = self.dialog.take() {
            if let Form::Output(f) = &dialog.form {
                f.cancel();
            }
            let target = if matches!(dialog.form, Form::Protect | Form::Unlock(_))
                || dialog.form.is_menu()
            {
                &self.focus
            } else {
                &dialog.return_focus
            };
            window.focus(target, cx);
            #[cfg(target_os = "macos")]
            if self.focus.is_focused(window) {
                self.paper_cursor
                    .tool_changed(self.tool, window.capslock().on);
            }
            if !cx.reduce_motion() {
                self.closing = Some(dialog);
            }
        }
    }

    fn run_command(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(w, cx);
        w.focus(&self.focus, cx);
        self.dispatch(cmd, w, cx);
    }

    pub fn accept(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let Some(d) = self.dialog.as_ref() else {
            return Ok(());
        };
        let text = d
            .input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        let form = d.form.clone();
        let mut number = || {
            form.parse_number(&text).inspect_err(|_| {
                if let Some(input) = &d.input {
                    input.focus_handle(cx).focus(w, cx);
                }
            })
        };
        let page = self.page();
        if d.input.is_some()
            && !form.requires_number()
            && !matches!(
                form,
                Form::Commands | Form::Info(_) | Form::Field(_) | Form::CommentAuthor
            )
        {
            ensure!(!text.trim().is_empty(), "Enter a value to continue.");
        }
        match form {
            Form::Settings(_) => {
                self.save_settings(w, cx);
                return Ok(());
            }
            Form::Error(_) | Form::MissingRecent(_) => {}
            Form::QrCode => {
                let qr = d.qr.as_ref().context("Enter a shorter text or URL.")?;
                self.export("QR code.png".into(), qr.png()?, w, cx);
            }
            Form::Watermark | Form::NumberPages => {
                if form.requires_number() {
                    number()?;
                }
                let (_, edit) = self.stamp_edit(d, cx)?;
                self.edit(edit, cx)?;
            }
            Form::Print => return self.submit_print(w, cx),
            Form::New(settings) => {
                let count = number()?;
                let (width, height) = settings.points();
                let bytes = self.session.create_blank(width, height, count)?;
                let id = self.session.open_new("Untitled.pdf", bytes)?;
                self.switch(Some(id), cx);
            }
            Form::Close(quit) => {
                self.close_dialog(w, cx);
                self.save_dialog(false, Some(quit), w, cx)?;
                return Ok(());
            }
            Form::Zoom => {
                let z = number()?;
                self.run_command(Command::Zoom(z as f32 / 100. / self.scale), w, cx);
                return Ok(());
            }
            Form::Bookmark => {
                let index = self.doc().context("No document")?.info.outline.len();
                self.edit(
                    Edit::AddBookmark {
                        parent: vec![],
                        index,
                        title: text,
                        page,
                        left: None,
                        top: None,
                    },
                    cx,
                )?;
                self.bookmarks = true;
                self.left = true;
                self.grid = false;
                if w.viewport_size().width < px(945.) {
                    self.panel = None;
                }
            }
            Form::CommentAuthor => self.prefs.set_comment_author(&text)?,
            Form::EditNote(page, index, _) => {
                self.edit(Edit::SetAnnotationContents { page, index, text }, cx)?
            }
            Form::Reply(page, index) => self.edit(
                Edit::ReplyToAnnotation {
                    page,
                    index,
                    text,
                    author: self.prefs.annotation_author().into(),
                },
                cx,
            )?,
            Form::Studio(property) => self.studio_set_property(property, text.trim(), cx)?,
            Form::Field(i) => {
                let options = d.field_options.clone();
                self.apply_field(i, options.as_ref(), text, cx)?;
            }
            Form::DuplicateFields(pages, at) => self.copy_form_pages(pages, at, true, cx)?,
            Form::Output(f) => {
                self.accept_output(f, w, cx)?;
                return Ok(());
            }
            Form::Compressed(data, _) => self.export("compressed.pdf".into(), data, w, cx),
            Form::Info(key) => self.edit(
                Edit::SetInfo {
                    key: key.into(),
                    value: text,
                },
                cx,
            )?,
            Form::Protect => {
                self.edit(
                    Edit::Protect(Protection {
                        open_password: Some(text),
                        ..Default::default()
                    }),
                    cx,
                )?;
                self.message("Password added. Save to apply.", cx);
            }
            Form::Unlock(path) => {
                let id = self.session.open(
                    document::name(&path),
                    Some(path.to_string_lossy().into_owned()),
                    Arc::new(input::read(&path)?),
                    Some(&text),
                )?;
                self.switch(Some(id), cx);
                self.prefs.remember(&path);
            }
            Form::Commands | Form::More | Form::CompactTools | Form::PageView => {
                let cmd = menu_items(&form, self.active.is_some(), &text)
                    .into_iter()
                    .nth(d.selected)
                    .context("No matching command.")?
                    .2;
                self.run_command(cmd, w, cx);
                return Ok(());
            }
        }
        self.dispatch(Command::Dismiss, w, cx);
        Ok(())
    }

    pub fn dialog_view(
        &self,
        d: &Dialog,
        progress: f32,
        viewport: Size<Pixels>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let palette = d.form.is_menu();
        let unlocking = matches!(d.form, Form::Unlock(_));
        let printing = d.print.is_some();
        let width = f32::from(viewport.width);
        let compact = if printing {
            ui::compact_workspace(width)
        } else {
            width < 600.
        };
        let suggestion = match d.form {
            Form::Studio(forms::studio::Property::Suggestion { index, kind }) => {
                Some((index, kind))
            }
            _ => None,
        };
        let short = (printing || suggestion.is_some()) && viewport.height < px(460.);
        let padding = px(if compact { 16. } else { 24. });
        let cancel = !palette && !matches!(d.form, Form::Error(_) | Form::MissingRecent(_));
        let narrow = width < 530.;
        let nested = d.print.as_ref().is_some_and(|s| s.nested());
        let preview_layout = if narrow
            && viewport.height < px(500.)
            && d.print
                .as_ref()
                .is_some_and(|s| s.show_preview && !s.submitting)
        {
            print::PreviewLayout::Inset
        } else if short && compact && width >= 490. {
            print::PreviewLayout::Beside
        } else {
            print::PreviewLayout::Below
        };
        let inset = preview_layout == print::PreviewLayout::Inset;
        let title = || {
            div()
                .text_size(px(20.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(d.title.clone())
        };
        let header = if let Some(s) = d.print.as_ref() {
            s.header(
                self.doc().map(|doc| doc.name.clone()).unwrap_or_default(),
                c,
                compact,
                narrow,
                inset,
                cx,
            )
        } else if let Form::Unlock(path) = &d.form {
            row()
                .flex_none()
                .gap(px(12.))
                .child(
                    gpui_component::Icon::default()
                        .data(include_bytes!("../assets/protected-pdf.svg"))
                        .size(px(48.))
                        .flex_none()
                        .text_color(c.accent),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(title())
                        .child(document_name(document::name(path).into()).text_color(c.muted)),
                )
        } else {
            row()
                .flex_none()
                .child(title().flex_1().min_w_0())
                .when(!cancel, |s| {
                    s.child(
                        btn("dismiss", "x", "Close", Command::Dismiss, cx)
                            .size(px(28.))
                            .mr(px(-5.))
                            .text_color(c.muted),
                    )
                })
        };
        let mut validation = d.error.clone().map(|e| {
            div()
                .id("dialog-validation")
                .max_h(px(95.))
                .overflow_y_scroll()
                .mt(px(10.))
                .when(
                    matches!(
                        d.form,
                        Form::New(_)
                            | Form::Unlock(_)
                            | Form::NumberPages
                            | Form::Watermark
                            | Form::QrCode
                            | Form::Output(_)
                    ),
                    |s| {
                        s.mt(px(8.))
                            .max_h(px(if unlocking { 48. } else { 32. }))
                            .text_size(px(12.))
                            .line_height(px(16.))
                    },
                )
                .text_color(c.danger)
                .child(LiveRegion::new("dialog-error", e).assertive())
                .with_animation("validation", motion::enter(140), |v, t| {
                    v.opacity(t).relative().top(px((1. - t) * 3.))
                })
        });
        let mut action = d.action;
        let mut enabled = true;
        let mut body = col()
            .id("dialog-body")
            .when(
                (compact && !palette && !printing)
                    || suggestion.is_some()
                    || matches!(d.form, Form::QrCode),
                |s| s.overflow_y_scroll(),
            )
            .min_h_0()
            .px(padding)
            .pt(padding)
            .pb(if palette { px(16.) } else { padding })
            .when(printing && compact, |s| s.pb(px(8.)))
            .when(short, |s| s.py(px(8.)))
            .child(header)
            .when_some(d.print.as_deref(), |s, setup| {
                (action, enabled) = setup.action(cx);
                s.flex_1().child(setup.view(c, compact, preview_layout, cx))
            })
            .when(!unlocking && !d.detail.is_empty(), |s| {
                s.child(
                    div()
                        .id("dialog-detail")
                        .max_h(px(105.))
                        .overflow_y_scroll()
                        .mt(px(8.))
                        .text_color(c.muted)
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .child(d.detail.clone()),
                )
            })
            .when_some(d.document.clone(), |s, (name, details)| {
                s.child(document_summary(name, details, c).mt(px(20.)))
            })
            .when_some(d.input.as_ref(), |s, i| {
                let field = ui::field(i, d.error.is_some(), |input| {
                    input
                        .when(matches!(d.form, Form::Protect) || unlocking, |input| {
                            input.mask_toggle()
                        })
                        .when(matches!(d.form, Form::New(_)), |input| {
                            input.aria_label("Pages")
                        })
                        .when(!d.detail.is_empty(), |input| {
                            input.aria_label(d.detail.clone())
                        })
                        .when(d.form.requires_number(), ui::numeric_input)
                        .when(compact && d.form.requires_number(), |i| {
                            ui::input_height(i, px(44.))
                        })
                });
                if unlocking {
                    return s.child(
                        col()
                            .flex_none()
                            .mt(px(20.))
                            .gap(px(8.))
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Password")
                            .child(field.m(px(-ui::FIELD_GUTTER))),
                    );
                }
                if let Form::New(settings) = d.form {
                    // The input emits PressEnter before propagating the action.
                    // Consume it here so Return cannot replace the selected page count.
                    let pages = col()
                        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
                        .child(field.m(px(-ui::FIELD_GUTTER)))
                        .children(validation.take());
                    return s.child(settings.view(pages, c, compact, cx).mt(px(20.)));
                }
                // Use the existing dialog padding for the gutter so the input
                // border still aligns with the title and footer actions.
                let gap = if suggestion.is_some() {
                    6.
                } else if palette {
                    14.
                } else {
                    20.
                };
                s.child(
                    field
                        .m(px(-ui::FIELD_GUTTER))
                        .mt(px(gap - ui::FIELD_GUTTER)),
                )
            })
            .when(matches!(d.form, Form::QrCode), |s| {
                enabled = d.qr.is_some();
                s.child(self.qr_preview(d.qr.as_ref()))
            })
            .when_some(suggestion, |s, (index, kind)| {
                s.children(validation.take())
                    .child(self.suggestion_type_picker(index, kind, compact, cx))
            })
            .children(self.form_extra(d, cx))
            .children(self.stamp_controls(d, compact, cx))
            .when_some(
                if let Form::Output(f) = &d.form {
                    Some(f)
                } else {
                    None
                },
                |s, f| {
                    if let Some((fields, label, valid)) = self.export_fields(f, compact, cx) {
                        action = label;
                        enabled = valid;
                        s.child(fields)
                    } else {
                        s.child(self.output_fields(f, cx))
                    }
                },
            )
            .when(d.settings.is_none(), |s| s.children(validation.take()));

        if let Some(setup) = &d.settings {
            body = setup
                .view(c, width, cx)
                .children(validation.map(|v| div().mx(px(20.)).mb(px(10.)).flex_none().child(v)));
        }

        if palette {
            let query = d
                .input
                .as_ref()
                .map(|i| i.read(cx).value())
                .unwrap_or_default();
            let items = menu_items(&d.form, self.active.is_some(), &query);
            body =
                body.child(
                    col()
                        .id("commands-list")
                        .when(d.form.is_picker(), |s| s.track_focus(&d.submit))
                        .track_scroll(&d.scroll)
                        .min_h_0()
                        .max_h(px(356.))
                        .mt(px(12.))
                        .overflow_y_scroll()
                        .when(items.is_empty(), |s| {
                            s.child(
                                div()
                                    .px(px(10.))
                                    .py(px(14.))
                                    .text_color(c.muted)
                                    .child("No matching tools"),
                            )
                        })
                        .children(items.into_iter().enumerate().map(
                            |(i, (symbol, title, cmd))| {
                                let checked = match cmd {
                                    Command::ToggleContinuous => self.continuous(),
                                    Command::ToggleFocusMode => self.focus_mode.is_some(),
                                    _ => false,
                                };
                                ui::control(("run", i), title, c)
                                    .min_h(px(if compact { 44. } else { 36. }))
                                    .w_full()
                                    .gap(px(10.))
                                    .px(px(9.))
                                    .when(i == d.selected, |s| {
                                        s.surface(c.hover, None).aria_selected(true)
                                    })
                                    .child(icon(symbol, 16.))
                                    .child(div().min_w_0().flex_1().child(title))
                                    .when(checked, |s| s.child(icon("check", 16.)))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.run_command(cmd.clone(), w, cx)
                                    }))
                            },
                        )),
                );
        }

        let card = col()
            .id("dialog")
            .debug_selector(|| "dialog-card".into())
            .role(Role::Dialog)
            .aria_label(
                d.print
                    .as_deref()
                    .and_then(|s| s.nested_label())
                    .map_or_else(|| d.title.clone(), str::to_owned),
            )
            .tab_stop(false)
            .occlude()
            .relative()
            .top(px((1. - progress) * 12.))
            .w_full()
            .max_w(px(if printing && !compact {
                920.
            } else if suggestion.is_some() {
                416.
            } else if d.settings.is_some() {
                892.
            } else {
                576.
            }))
            .when(printing, |s| s.h(px(700.)))
            .when(d.settings.is_some(), |s| {
                s.h(px(if width < 700. { 612. } else { 588. }))
            })
            .max_h(relative(if printing && compact { 0.97 } else { 0.9 }))
            .squircle_frame(ui::surface::DIALOG, c.bg, c.line)
            .shadow_lg()
            .child(body)
            .when(!palette && !nested && d.settings.is_none(), |s| {
                let footer_button = |id, label, cmd| {
                    labeled(id, "", label, cmd, cx)
                        .px(px(if inset { 8. } else { 12. }))
                        .when(printing, |b| b.w(px(if inset { 82. } else { 92. })))
                        .when(printing && compact, |b| b.h(px(44.)))
                };
                let mut footer = row()
                    .flex_none()
                    .border_t_1()
                    .border_color(c.line)
                    .child(ui::surface::footer(c.footer))
                    .flex_wrap()
                    .px(padding)
                    .py(px(if short || (printing && compact) {
                        8.
                    } else {
                        16.
                    }))
                    .gap(px(8.))
                    .text_size(px(14.));
                if let Form::MissingRecent(path) = &d.form {
                    footer = footer.child(
                        labeled(
                            "remove-from-list",
                            "",
                            "Remove from list",
                            Command::RemoveRecent(path.clone()),
                            cx,
                        )
                        .outline(),
                    );
                } else if let Form::Close(quit) = d.form {
                    footer = footer.child(
                        button("discard", "Discard", Command::Discard(quit), cx)
                            .danger()
                            .px(px(10.))
                            .h(px(32.))
                            .child("Discard"),
                    );
                }
                s.child(
                    footer
                        .when_some(d.print.as_deref(), |s, p| {
                            s.child(p.summary(c, narrow, inset, cx))
                        })
                        .when(!printing || (narrow && !inset), |s| s.child(spacer()))
                        .when(cancel, |s| {
                            s.child(
                                footer_button("cancel", "Cancel", Command::Dismiss)
                                    .enabled(!d.print.as_ref().is_some_and(|s| s.submitting))
                                    .outline(),
                            )
                        })
                        .child(
                            footer_button("accept", action, Command::Accept)
                                .enabled(enabled)
                                .track_focus(&d.submit)
                                .primary(),
                        ),
                )
            })
            .focus_trap("dialog", &d.scope);
        let shade = ui::dialog_backdrop(c).when(
            self.dialog.is_some() && matches!(d.form, Form::Commands),
            |s| {
                s.on_click(cx.listener(|editor, _, w, cx| {
                    editor.dispatch(Command::Dismiss, w, cx);
                }))
            },
        );
        row()
            .id("shade")
            .absolute()
            .inset_0()
            .px(px(12.))
            .occlude()
            .justify_center()
            .opacity(progress)
            .child(shade)
            .child(card)
            .when(self.dialog.is_some(), |s| {
                s.children(
                    d.print
                        .as_ref()
                        .and_then(|p| p.options_popup(viewport, c, compact, cx)),
                )
            })
            .when(self.dialog.is_none(), |s| {
                s.child(div().absolute().inset_0().occlude())
            })
    }
}

#[cfg(test)]
mod focus_tests;

#[cfg(test)]
mod tests {
    use super::{Command, Editor, Form, Preferences, Root};
    use crate::ui::Colors;
    use gpui::{
        AppContext as _, ClipboardItem, Hsla, TestAppContext, VisualTestContext, point, px, size,
    };
    use gpui_component::input::Paste;

    #[test]
    fn common_tool_names_find_the_intended_command() {
        use crate::Pick;
        let first = |query| super::matching_tools(true, query).remove(0).2;
        assert!(matches!(first("add image"), Command::Pick(Pick::Image)));
        assert!(matches!(
            first("insert picture"),
            Command::Pick(Pick::Image)
        ));
        assert!(matches!(
            first("edit qr"),
            Command::Mode(crate::Tool::QrCode)
        ));
        assert!(matches!(first("MERGE"), Command::Pick(Pick::Combine)));
        assert!(matches!(first("reorder pages"), Command::Grid));
        assert!(matches!(first("pencil"), Command::Mode(crate::Tool::Pen)));
        assert!(matches!(
            first("marker"),
            Command::Mode(crate::Tool::Highlight)
        ));
        assert!(matches!(first("search document"), Command::Search));
        assert!(super::matching_tools(false, "marker").is_empty());
    }

    #[gpui::test]
    fn dialog_fade_is_continuous_when_interrupted(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(false);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
            let prefs = Preferences {
                startup: crate::document::Startup::Home,
                ..Default::default()
            };
            let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let mut frame = |ms, command: Option<Command>| {
            view.executor()
                .advance_clock(std::time::Duration::from_millis(ms));
            view.update(|w, cx| {
                if let Some(command) = command {
                    editor.update(cx, |e, cx| {
                        if e.dialog.as_ref().is_some_and(|d| d.form.is_menu()) {
                            e.run_command(command, w, cx);
                        } else {
                            e.dispatch(command, w, cx);
                        }
                    });
                }
                w.draw(cx).clear(cx);
                w.rendered_scene()
                    .quads
                    .iter()
                    .filter(|q| q.bounds.size == w.viewport_size().scale(w.scale_factor()))
                    .filter_map(|q| q.background.as_solid())
                    .find(|color| color.l == 0. && color.a < 1.)
                    .map_or(0., |color| color.a)
            })
        };
        assert_eq!(frame(0, Some(Command::New)), 0.);
        let entering = frame(48, None);
        assert!(entering > 0.);
        assert_eq!(frame(0, Some(Command::Dismiss)), entering);
        let exiting = frame(36, None);
        assert!(exiting > 0. && exiting < entering);
        assert_eq!(frame(0, Some(Command::Ask(Form::Commands))), exiting);
        let open = frame(195, None);
        assert!(open > entering);
        assert_eq!(frame(0, Some(Command::Home)), open);
        let closing = frame(60, None);
        assert!(closing > 0. && closing < open);
        assert_eq!(frame(65, None), 0.);
    }

    #[test]
    #[ignore = "requires a graphics device for GPUI scene capture"]
    fn dialogs_dim_the_workspace_without_a_snapshot() -> anyhow::Result<()> {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(gpui_kit_assets::AllAssets),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
            let prefs = Preferences {
                startup: crate::document::Startup::New,
                ..Default::default()
            };
            let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?;
        let editor = editor.unwrap();
        let draw = |cx: &mut gpui::HeadlessAppContext, command: Option<Command>| {
            cx.update_window(window.into(), |_, w, cx| {
                if let Some(command) = command {
                    editor.update(cx, |e, cx| {
                        if e.dialog.as_ref().is_some_and(|d| d.form.is_menu()) {
                            e.run_command(command, w, cx);
                        } else {
                            e.dispatch(command, w, cx);
                        }
                    });
                }
                w.draw(cx).clear(cx);
                let viewport = w.viewport_size().scale(w.scale_factor());
                assert!(
                    !w.rendered_scene()
                        .polychrome_sprites
                        .iter()
                        .any(|sprite| sprite.bounds.size == viewport)
                );
                editor.read(cx).dialog.is_some()
            })
        };
        assert!(draw(&mut cx, None)?);
        assert!(!draw(&mut cx, Some(Command::Dismiss))?);
        assert!(draw(&mut cx, Some(Command::Ask(Form::Commands)))?);
        let settings = Form::Settings(super::SettingsSection::General);
        assert!(draw(&mut cx, Some(Command::Ask(settings)))?);

        let focus = cx.update_window(window.into(), |_, w, cx| w.focused(cx))?;
        for resized in [size(px(650.), px(850.)), size(px(1100.), px(600.))] {
            cx.update_window(window.into(), |_, w, _| {
                w.set_bounds(gpui::Bounds::new(w.bounds().origin, resized), None);
            })?;
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| {
                assert_eq!(w.viewport_size(), resized);
                w.simulate_next_frame(cx);
            })?;
            assert!(draw(&mut cx, None)?);
            cx.update_window(window.into(), |_, w, cx| {
                assert_eq!(w.focused(cx), focus);
            })?;
        }

        assert!(!draw(&mut cx, Some(Command::Dismiss))?);
        cx.update(|cx| cx.set_reduce_motion(false));
        assert!(draw(&mut cx, Some(Command::Ask(Form::Commands)))?);
        // Sample the rendered workspace outside the card during a normal entrance.
        let brightness = |cx: &mut gpui::HeadlessAppContext| -> anyhow::Result<u8> {
            Ok(cx.capture_screenshot(window.into())?.get_pixel(16, 300)[0])
        };
        let start = brightness(&mut cx)?;
        cx.advance_clock(std::time::Duration::from_millis(48));
        assert!(draw(&mut cx, None)?);
        let middle = brightness(&mut cx)?;
        cx.advance_clock(std::time::Duration::from_millis(147));
        assert!(draw(&mut cx, None)?);
        let end = brightness(&mut cx)?;
        assert!(start > middle && middle > end, "{start} → {middle} → {end}");
        Ok(())
    }

    #[gpui::test]
    fn only_the_command_palette_dismisses_on_backdrop_click(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(400.), px(850.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Ask(Form::Commands), w, cx);
            });
            w.draw(cx).clear(cx);
        });

        let backdrop = view.debug_bounds("dialog-backdrop").unwrap();
        assert_eq!(backdrop.size, size(px(400.), px(850.)));
        let card = view.debug_bounds("dialog-card").unwrap();
        view.simulate_click(card.origin + point(px(30.), px(28.)), Default::default());
        view.update(|_, cx| assert!(editor.read(cx).dialog.is_some()));

        view.simulate_click(point(px(6.), px(120.)), Default::default());
        view.update(|w, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            assert!(editor.focus.is_focused(w));
        });

        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::New, w, cx));
            w.draw(cx).clear(cx);
        });
        assert_eq!(view.debug_bounds("dialog-backdrop"), Some(backdrop));
        view.simulate_click(point(px(6.), px(120.)), Default::default());
        view.update(|_, cx| {
            assert!(matches!(
                editor.read(cx).dialog.as_ref().map(|d| &d.form),
                Some(Form::New(_))
            ))
        });
    }

    #[gpui::test]
    fn search_advances_exactly_one_result_per_return(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let entity = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            entity.update(cx, |e, cx| {
                e.dispatch(Command::Search, w, cx);
                e.results = vec![(0, 0..2, "ab".to_string()); 5];
                cx.notify();
            });
            w.draw(cx).clear(cx);
        });
        view.simulate_keystrokes("enter");
        view.update(|_, cx| assert_eq!(entity.read(cx).result, 1));
        view.simulate_keystrokes("shift-enter");
        view.update(|_, cx| assert_eq!(entity.read(cx).result, 0));
    }

    #[gpui::test]
    fn compact_menus_keep_selection_and_respond_to_keyboard(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let entity = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            entity.update(cx, |editor, cx| {
                editor.dispatch(Command::Grid, w, cx);
                editor.selection = [0, 2].into();
                editor.dispatch(Command::TogglePanel(crate::Panel::Comments), w, cx);
                assert!(editor.grid);
                assert!(editor.organizer.inspector_open);
                assert_eq!(editor.panel, Some(crate::Panel::Comments));
                assert_eq!(editor.selection, [0, 2].into());
                editor.show(Form::More, w, cx);
            });
            w.draw(cx).clear(cx);
        });
        view.simulate_keystrokes("down enter");
        view.update(|_, cx| {
            let editor = entity.read(cx);
            assert!(editor.dialog.is_none());
            assert_eq!(editor.tool, crate::Tool::Box);
        });
    }

    #[test]
    fn save_dialog_groups_page_count_and_file_size() {
        assert_eq!(super::document_details(1, 512), "1 page · 0.5 KB");
        assert_eq!(super::document_details(33, 819), "33 pages · 0.8 KB");
        assert_eq!(super::document_details(2, 1024 * 1024), "2 pages · 1.0 MB");
    }

    #[test]
    fn page_count_requires_digits_and_an_inclusive_range() {
        let parse = |text| Form::New(Default::default()).parse_number(text);
        for text in [
            "",
            "0",
            "1001",
            "5asdf",
            "+1",
            "-2",
            "1.5",
            "1e2",
            "9 2",
            "18446744073709551616",
        ] {
            assert_eq!(
                format!("{:#}", parse(text).unwrap_err()),
                "Enter a whole number from 1 to 1,000."
            );
        }
        assert_eq!(parse("1").unwrap(), 1);
        assert_eq!(parse("1000").unwrap(), 1000);
        assert!(!Form::CommentAuthor.requires_number());
    }

    #[gpui::test]
    fn new_pdf_rejects_mixed_edits_and_shows_errors_only_until_corrected(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let input = cx.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::New, w, cx);
                editor.dialog.as_ref().unwrap().input.clone().unwrap()
            })
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.simulate_keystrokes("5 a s d f");
        for text in ["1.5", "-8", "2\t3", "5asdf"] {
            cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
            cx.dispatch_action(Paste);
            assert_eq!(cx.update(|_, cx| input.read(cx).value().to_string()), "5");
        }

        cx.simulate_keystrokes("backspace 0");
        cx.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                w.focus(&editor.dialog.as_ref().unwrap().submit, cx);
                editor.dispatch(Command::Accept, w, cx);
                assert!(editor.dialog.as_ref().unwrap().error.is_some());
            })
        });
        let check = |cx: &mut VisualTestContext, border: bool, ring: bool| {
            cx.update(|w, cx| {
                w.draw(cx).clear(cx);
                let danger: Hsla = Colors::new(false).danger.into();
                let painted = |width, color| {
                    crate::ui::surface::painted(w).any(|(paint, curves)| {
                        paint.color.as_solid() == Some(color)
                            && super::focus_tests::has_band(
                                &paint,
                                &curves,
                                px(width).scale(w.scale_factor()),
                            )
                    })
                };
                assert_eq!(painted(1., danger), border);
                assert_eq!(painted(3., danger.opacity(0.2)), ring);
            })
        };
        check(&mut cx, true, true);
        cx.simulate_keystrokes("tab");
        check(&mut cx, true, false);
        cx.simulate_keystrokes("shift-tab backspace");
        check(&mut cx, true, true);
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("3".into())));
        cx.dispatch_action(Paste);
        check(&mut cx, false, false);
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(editor.read(cx).dialog.is_none());
            assert_eq!(editor.read(cx).count(), 3);
        });
    }
}
