use super::*;
mod accept;
mod documents;
mod menu;
mod view;
use crate::ui::{btn, button, digits_only, labeled, spacer};
use ::ui::surface::SurfaceExt as _;
use gpui_component::label::Label;
#[cfg(test)]
use menu::{matching_tools, menu_items};
use skaf_docs::doc::Document as WordDocument;
use skaf_pdf_engine::Protection;
use skaf_pdf_engine::input;
use std::path::Path;

mod appearance;
mod new_pdf;
mod preferences;
mod print;
pub(super) use new_pdf::NewPdf;
pub(super) use preferences::Section as SettingsSection;
pub(super) use print::PrintDefaults;

#[derive(Clone)]
pub enum Form {
    ChartData,
    WordStyle(Option<String>),
    ExamChoices,
    Settings(SettingsSection),
    NewFile,
    Error(String),
    RepairWord(skaf_docs::WordRepair),
    MissingRecent(PathBuf),
    Close(ClosePlan),
    SaveOverlap {
        command: Box<Command>,
        ticket: u64,
    },
    New(new_pdf::NewPdf),
    Print,
    Bookmark,
    CommentAuthor,
    DuplicateFields(Vec<usize>, usize),
    More,
    CompactTools,
    Compressed(Arc<Vec<u8>>, usize),
    EditNote(usize, usize, String),
    Reply(usize, usize),
    Field(usize),
    Studio(forms::studio::Property),
    Output(outputs::OutputForm),
    Protect,
    RemovePdfPassword,
    ProtectWord(word::WordId),
    RemoveWordPassword(word::WordId),
    Unlock(PathBuf),
    UnlockWord(PathBuf),
    SignPdfCopy {
        identity: PathBuf,
        doc: DocId,
        revision: u64,
    },
    Commands,
    Documents,
    QrCode,
    WordQrCode {
        editing: bool,
    },
    Watermark,
    NumberPages,
}

impl Form {
    fn unlock_path(&self) -> Option<&Path> {
        match self {
            Self::Unlock(path) | Self::UnlockWord(path) => Some(path),
            _ => None,
        }
    }

    fn has_qr_preview(&self) -> bool {
        matches!(self, Self::QrCode | Self::WordQrCode { .. })
    }

    fn is_picker(&self) -> bool {
        matches!(self, Self::NewFile | Self::More | Self::CompactTools)
    }

    fn is_menu(&self) -> bool {
        matches!(self, Self::Commands | Self::Documents) || self.is_picker()
    }

    fn requires_number(&self) -> bool {
        self.number_limit().is_some()
    }

    fn number_limit(&self) -> Option<usize> {
        match self {
            Self::New(_) => Some(1000),
            Self::NumberPages => Some(1_000_000),
            _ => None,
        }
    }

    pub(super) fn parse_number(&self, text: &str) -> Result<usize> {
        let limit = self
            .number_limit()
            .context("This dialog does not take a number.")?;
        let message = match self {
            Self::New(_) => "Enter a whole number from 1 to 1,000.",
            _ => "Choose a starting number from 1 to 1,000,000.",
        };
        let value = text
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=limit).contains(n) && digits_only(text))
            .context(message)?;
        Ok(value)
    }
}

use word::WordQrInput;

/// Large, mutually exclusive editors share the same focus and dismissal logic.
pub(crate) enum DialogBody {
    Standard,
    Word(skaf_docs_ui::WordDialog),
    Print(Box<print::Setup>),
    Settings(Box<preferences::Setup>),
}

impl DialogBody {
    pub(crate) fn word(&self) -> Option<&skaf_docs_ui::WordDialog> {
        if let Self::Word(dialog) = self {
            Some(dialog)
        } else {
            None
        }
    }
    pub(crate) fn word_mut(&mut self) -> Option<&mut skaf_docs_ui::WordDialog> {
        if let Self::Word(dialog) = self {
            Some(dialog)
        } else {
            None
        }
    }
    pub(crate) fn chart(&self) -> Option<&word::ChartWorksheet> {
        self.word()?.chart()
    }
    pub(crate) fn chart_mut(&mut self) -> Option<&mut word::ChartWorksheet> {
        self.word_mut()?.chart_mut()
    }
    pub(crate) fn exam_choices(&self) -> Option<&word::ExamChoices> {
        self.word()?.exam_choices()
    }
    pub(crate) fn style(&self) -> Option<&word::StyleDraft> {
        self.word()?.style()
    }
    pub(crate) fn style_mut(&mut self) -> Option<&mut word::StyleDraft> {
        self.word_mut()?.style_mut()
    }
    fn print(&self) -> Option<&print::Setup> {
        if let Self::Print(value) = self {
            Some(value)
        } else {
            None
        }
    }
    fn print_mut(&mut self) -> Option<&mut print::Setup> {
        if let Self::Print(value) = self {
            Some(value)
        } else {
            None
        }
    }
    fn settings(&self) -> Option<&preferences::Setup> {
        if let Self::Settings(value) = self {
            Some(value)
        } else {
            None
        }
    }
    fn settings_mut(&mut self) -> Option<&mut preferences::Setup> {
        if let Self::Settings(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

pub struct Dialog {
    pub(crate) body: DialogBody,
    pub(super) form: Form,
    pub(super) field_options: Option<forms::FieldOptions>,
    pub(super) stamp: Option<stamps::Stamp>,
    qr: qr_code::PreviewState,
    word_qr: Option<WordQrInput>,
    pub(super) input: Option<Entity<InputState>>,
    password_confirmation: Option<Entity<InputState>>,
    title: String,
    detail: String,
    action: &'static str,
    pub error: Option<String>,
    pub return_focus: FocusHandle,
    scope: FocusHandle,
    document: Option<(SharedString, SharedString)>,
    submit: FocusHandle,
    documents: Vec<documents::Entry>,
    selected: usize,
    scroll: ScrollHandle,
}

#[derive(Default)]
pub(super) enum Modal {
    #[default]
    Closed,
    Active(Dialog),
    Exiting(Dialog),
}

impl Modal {
    pub(super) fn as_ref(&self) -> Option<&Dialog> {
        match self {
            Self::Active(dialog) => Some(dialog),
            _ => None,
        }
    }

    pub(super) fn as_mut(&mut self) -> Option<&mut Dialog> {
        match self {
            Self::Active(dialog) => Some(dialog),
            _ => None,
        }
    }

    pub(super) fn is_some(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    pub(super) fn is_none(&self) -> bool {
        !self.is_some()
    }

    fn take_active(&mut self) -> Option<Dialog> {
        if self.is_some()
            && let Self::Active(dialog) = std::mem::take(self)
        {
            Some(dialog)
        } else {
            None
        }
    }

    pub(super) fn finish_exit(&mut self) {
        if matches!(self, Self::Exiting(_)) {
            *self = Self::Closed;
        }
    }

    pub(super) fn presented(&self) -> Option<&Dialog> {
        match self {
            Self::Active(dialog) | Self::Exiting(dialog) => Some(dialog),
            Self::Closed => None,
        }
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
        .tooltip(move |_, cx| ::ui::tooltip(name.clone(), cx))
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
        if key == "escape"
            && let Some(style) = self.dialog.as_mut().and_then(|d| d.body.style_mut())
            && style.dismiss_font_picker(w, cx)
        {
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.print_key(key, w, cx) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let Some(d) = self.dialog.as_ref() else {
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
            let forward = key == "down";
            let next = if matches!(d.form, Form::Documents) {
                let len = d.documents.len();
                (len != 0).then(|| (d.selected + if forward { 1 } else { len - 1 }) % len)
            } else {
                let items = self.editor_menu_items(&d.form, &query, cx);
                let len = items.len();
                (1..=len)
                    .map(|step| (d.selected + if forward { step } else { len - step }) % len)
                    .find(|&index| self.menu_item_enabled(&items[index].2, cx))
            };
            if let (Some(next), Some(d)) = (next, self.dialog.as_mut()) {
                d.selected = next;
                d.scroll.scroll_to_item(next);
                cx.notify();
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub fn show(&mut self, form: Form, w: &mut Window, cx: &mut Context<Self>) {
        self.show_with_print_document(form, None, w, cx);
    }

    pub(crate) fn show_autofill_print(
        &mut self,
        document: WordDocument,
        record_count: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_with_print_document(Form::Print, Some((document, record_count)), w, cx);
    }

    fn show_with_print_document(
        &mut self,
        form: Form,
        print_document: Option<(WordDocument, usize)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_focus = w.focused(cx).unwrap_or_else(|| self.focus.clone());
        let body = match &form {
            Form::ChartData => {
                let Some(chart) = self.make_chart_worksheet(w, cx) else {
                    return;
                };
                DialogBody::Word(skaf_docs_ui::WordDialog::Chart(Box::new(chart)))
            }
            Form::WordStyle(id) => {
                let Some(style) = self.make_word_style_draft(id.as_deref(), w, cx) else {
                    return;
                };
                DialogBody::Word(skaf_docs_ui::WordDialog::Style(Box::new(style)))
            }
            Form::ExamChoices => {
                let Some(exam) = self.make_exam_choices(w, cx) else {
                    return;
                };
                DialogBody::Word(skaf_docs_ui::WordDialog::ExamChoices(Box::new(exam)))
            }
            Form::Settings(section) => DialogBody::Settings(Box::new(preferences::Setup::new(
                &self.prefs,
                self.theme_format(),
                *section,
                w,
                cx,
            ))),
            _ => DialogBody::Standard,
        };
        let mut qr = qr_code::PreviewState::Empty;
        let word_qr = if let Form::WordQrCode { editing } = form {
            let Some((field, text)) = WordQrInput::new(self, editing, w, cx) else {
                return;
            };
            qr = qr_code::PreviewState::from_existing(&text);
            let input = &field.input;
            cx.subscribe(input, |editor, input, event, cx| match event {
                InputEvent::Change => {
                    if let Some(dialog) = editor.dialog.as_mut().filter(|dialog| {
                        dialog.word_qr.as_ref().is_some_and(|qr| qr.input == input)
                    }) {
                        dialog.error = None;
                        dialog.qr.update(&input.read(cx).value(), cx);
                    }
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            })
            .detach();
            input.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
            Some(field)
        } else {
            None
        };
        self.dialog.finish_exit();
        let doc = self.doc();
        let (title, detail, action, initial) = match &form {
            Form::ChartData => ("Chart data", String::new(), "Apply data", None),
            Form::ExamChoices => ("Format answer choices", String::new(), "Apply", None),
            Form::WordStyle(id) => (
                if id.is_some() {
                    "Edit Style"
                } else {
                    "New Style"
                },
                if id.is_some() {
                    "Changes apply to text that uses this style."
                } else {
                    "Starts with the selected text’s formatting."
                }
                .into(),
                if id.is_some() {
                    "Save Style"
                } else {
                    "Create Style"
                },
                body.style().map(|draft| draft.name.clone()),
            ),
            Form::Settings(_) => ("Settings", String::new(), "Done", None),
            Form::QrCode => (
                "QR code",
                "Text or URL".into(),
                "Save PNG…",
                Some(String::new()),
            ),
            Form::WordQrCode { editing } => (
                if *editing {
                    "Edit QR code"
                } else {
                    "Insert QR code"
                },
                "Text or URL".into(),
                if *editing { "Update" } else { "Insert" },
                None,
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
            Form::NewFile => ("New", String::new(), "Create", None),
            Form::Error(msg) => ("Couldn’t complete the action", msg.clone(), "OK", None),
            Form::RepairWord(repair) => {
                let removed = repair.removed();
                let lines = if removed == 1 {
                    "drawn line"
                } else {
                    "drawn lines"
                };
                (
                    "Repair Word document?",
                    format!(
                        "Skaf can open a copy of “{}” by removing {removed} invalid {lines}. The original file will be kept.",
                        document::name(repair.source())
                    ),
                    "Open repaired copy",
                    None,
                )
            }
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
            Form::SaveOverlap { .. } => (
                "Save with overlap?",
                "Your edit may cover nearby content. Choose Cancel to keep editing.".into(),
                "Apply and save",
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
            Form::Protect => {
                let changing = self.doc().is_some_and(|doc| doc.security_summary().is_some());
                (
                    if changing {
                        "Change opening password"
                    } else {
                        "Set opening password"
                    },
                    "The password takes effect when you save the PDF. Keep it somewhere safe."
                        .into(),
                    if changing {
                        "Change password"
                    } else {
                        "Set password"
                    },
                    Some(String::new()),
                )
            }
            Form::RemovePdfPassword => (
                "Remove opening password?",
                "After you save, anyone with access to this PDF file can open it without a password."
                    .into(),
                "Remove password",
                None,
            ),
            Form::ProtectWord(_) => {
                let changing = self.word().is_some_and(|tab| tab.is_encrypted());
                (
                    if changing {
                        "Change opening password"
                    } else {
                        "Set opening password"
                    },
                    "The password takes effect when you save the DOCX. Keep it somewhere safe."
                        .into(),
                    if changing {
                        "Change password"
                    } else {
                        "Set password"
                    },
                    Some(String::new()),
                )
            }
            Form::RemoveWordPassword(_) => (
                "Remove opening password?",
                "After you save, anyone with access to this DOCX file can open it without a password."
                    .into(),
                "Remove password",
                None,
            ),
            Form::Unlock(path) => (
                "Open protected PDF",
                format!("Password for {}", document::name(path)),
                "Open PDF",
                Some(String::new()),
            ),
            Form::UnlockWord(path) => (
                "Open protected Word document",
                format!("Password for {}", document::name(path)),
                "Open document",
                Some(String::new()),
            ),
            Form::SignPdfCopy { identity, .. } => (
                "Digitally sign PDF copy",
                format!("Enter the password for {} to add an invisible digital signature to a copy.", document::name(identity)),
                "Sign Copy",
                Some(String::new()),
            ),
            Form::Documents => (
                "Search documents",
                String::new(),
                "Open",
                Some(String::new()),
            ),
            Form::Commands => ("Find a tool", "".into(), "Run", Some(String::new())),
        };
        let command_search_prompt = if self.active_sheet(cx).is_some() {
            "Search workbook and app commands"
        } else if self.word().is_some() {
            "Search document and app commands"
        } else {
            "Search tools and commands"
        };
        let input = initial.map(|val| {
            let masked = matches!(
                form,
                Form::Protect | Form::ProtectWord(_) | Form::SignPdfCopy { .. }
            ) || form.unlock_path().is_some()
                || matches!(form,Form::Field(i) if self.password_field(i));
            let input = cx.new(|cx| {
                let state = InputState::new(w, cx)
                    .placeholder(if matches!(form, Form::Commands) {
                        command_search_prompt
                    } else if matches!(form, Form::Documents) {
                        "Search open and recent documents"
                    } else if matches!(form, Form::QrCode) {
                        "https://example.com"
                    } else if matches!(form, Form::WordStyle(None)) {
                        "Enter a style name"
                    } else if form.unlock_path().is_some() {
                        "Enter opening password"
                    } else if matches!(form, Form::SignPdfCopy { .. }) {
                        "Enter digital identity password"
                    } else if matches!(form, Form::Protect | Form::ProtectWord(_)) {
                        "Enter a new password"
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
            let prose = matches!(
                form,
                Form::Bookmark | Form::EditNote(..) | Form::Reply(..) | Form::Watermark
            ) || matches!(form, Form::Field(i) if self.form_field_at(i).is_some_and(|(field, _)| {
                field.kind == skaf_pdf_engine::FormFieldKind::Text
                    && !field.has(skaf_pdf_engine::field_flags::FILE_SELECT)
            }));
            if prose && !masked {
                crate::autocorrect::attach(&input, w, cx);
            }
            cx.subscribe_in(&input, w, |this, input, event, w, cx| match event {
                InputEvent::PressEnter { .. } => this.dispatch(Command::Accept, w, cx),
                InputEvent::Change => {
                    let documents = this
                        .dialog
                        .as_ref()
                        .filter(|d| matches!(d.form, Form::Documents))
                        .map(|_| this.document_entries(&input.read(cx).value()));
                    let selected = this
                        .dialog
                        .as_ref()
                        .filter(|d| matches!(d.form, Form::Commands))
                        .map_or(0, |_| this.first_command_result(&input.read(cx).value(), cx));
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
                            d.qr.update(&input.read(cx).value(), cx);
                        }
                        if let Some(options) = &mut d.field_options {
                            options.custom_changed();
                        }
                        if let Some(entries) = documents {
                            d.documents = entries;
                        }
                        d.selected = selected;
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
        let password_confirmation =
            matches!(form, Form::Protect | Form::ProtectWord(_)).then(|| {
                let field = cx.new(|cx| {
                    InputState::new(w, cx)
                        .placeholder("Re-enter password")
                        .masked(true)
                });
                cx.subscribe_in(&field, w, |editor, _, event, w, cx| match event {
                    InputEvent::PressEnter { .. } => editor.dispatch(Command::Accept, w, cx),
                    InputEvent::Change => {
                        if let Some(dialog) = editor.dialog.as_mut() {
                            dialog.error = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Focus | InputEvent::Blur => cx.notify(),
                })
                .detach();
                field
            });
        let submit = cx.focus_handle().tab_stop(true);
        if input.is_none()
            && word_qr.is_none()
            && body.chart().is_none()
            && !matches!(form, Form::Settings(_))
        {
            w.focus(&submit, cx);
        }
        let title = match (&form, body.style()) {
            (Form::WordStyle(Some(_)), Some(draft)) => format!("Edit {}", draft.name),
            _ => title.to_owned(),
        };
        self.dialog = Modal::Active(Dialog {
            body,
            field_options: if let Form::Field(i) = &form {
                self.field_options(*i, None)
            } else {
                None
            },
            stamp: self.make_stamp(&form, w, cx),
            qr,
            word_qr,
            return_focus,
            scope: cx.focus_handle(),
            document: if matches!(form, Form::Close(_)) {
                doc.map(|doc| {
                    (
                        doc.name.clone().into(),
                        document_details(doc.info.pages.len(), doc.bytes.len()),
                    )
                })
                .or_else(|| {
                    self.word()
                        .map(|t| (t.display_name().into(), "Word document".into()))
                })
                .or_else(|| {
                    self.active_office()
                        .and_then(|id| self.office_tabs.get(&id))
                        .map(|tab| {
                            let kind = if tab.format == FileFormat::Slides {
                                "Presentation"
                            } else {
                                "Workbook"
                            };
                            (tab.name.clone().into(), kind.into())
                        })
                })
            } else {
                None
            },
            submit,
            documents: if matches!(form, Form::Documents) {
                self.document_entries("")
            } else {
                Vec::new()
            },
            selected: if matches!(form, Form::Commands) {
                self.first_command_result("", cx)
            } else {
                0
            },
            scroll: ScrollHandle::new(),
            form,
            input,
            password_confirmation,
            title,
            detail,
            action,
            error: None,
        });
        if matches!(self.dialog.as_ref().map(|d| &d.form), Some(Form::Print))
            && let Err(error) = self.start_print(print_document, w, cx)
        {
            self.close_dialog(w, cx);
            self.notice_error(error, cx);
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
            .and_then(|d| d.body.print())
            .is_some_and(|s| s.submitting())
        {
            return;
        }
        if let Some(dialog) = self.dialog.take_active() {
            if let Form::Output(f) = &dialog.form {
                f.cancel();
            }
            if matches!(
                dialog.form,
                Form::Unlock(_)
                    | Form::UnlockWord(_)
                    | Form::Protect
                    | Form::ProtectWord(_)
                    | Form::SignPdfCopy { .. }
            ) {
                for input in [&dialog.input, &dialog.password_confirmation]
                    .into_iter()
                    .flatten()
                {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
            }
            let target = if matches!(dialog.form, Form::Protect)
                || dialog.form.unlock_path().is_some()
                || dialog.form.is_menu()
                || (dialog.body.chart().is_some() && !dialog.return_focus.is_rendered(window))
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
                self.dialog = Modal::Exiting(dialog);
            }
        }
    }
}

#[cfg(test)]
mod focus_tests;

#[cfg(test)]
mod tests;
