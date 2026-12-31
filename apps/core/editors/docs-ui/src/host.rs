//! The operations the enclosing desktop window supplies to Docs.
use super::*;
use std::path::Path;
use word::WordId;

#[derive(Clone)]
pub enum Form {
    WordStyle(Option<String>),
    ChartData,
    ExamChoices,
    WordQrCode { editing: bool },
    ProtectWord(WordId),
    RemoveWordPassword(WordId),
    CommentAuthor,
    Print,
}

#[derive(Clone)]
pub enum Command {
    Word(word::Action),
    Search,
    Ask(Form),
    Next(i32),
    Zoom(f32),
    ZoomTo(f32),
    Actual,
    Alignment(alignment::Change),
    Compare { combine: bool },
    Export(palette::CopyFormat),
    Accept,
    ToggleFocusMode,
    GoToPage,
    Fit,
    Width,
    Undo,
    Redo,
    Dismiss,
    ToggleContinuous,
    Save(bool),
    Copy,
    SelectAll,
}

pub type ClosePlan = desktop_shell::workspace::ClosePlan<Tab>;
#[derive(Clone, Copy)]
pub enum Tab {
    Other(u64),
    Word(WordId),
    Office(usize),
}

pub enum WordDialog {
    Chart(Box<word::ChartWorksheet>),
    ExamChoices(Box<word::ExamChoices>),
    Style(Box<word::StyleDraft>),
}
impl WordDialog {
    pub fn chart(&self) -> Option<&word::ChartWorksheet> {
        if let Self::Chart(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub fn chart_mut(&mut self) -> Option<&mut word::ChartWorksheet> {
        if let Self::Chart(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub fn exam_choices(&self) -> Option<&word::ExamChoices> {
        if let Self::ExamChoices(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub fn exam_choices_mut(&mut self) -> Option<&mut word::ExamChoices> {
        if let Self::ExamChoices(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub fn style(&self) -> Option<&word::StyleDraft> {
        if let Self::Style(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub fn style_mut(&mut self) -> Option<&mut word::StyleDraft> {
        if let Self::Style(value) = self {
            Some(value)
        } else {
            None
        }
    }
}
pub struct DialogMut<'a> {
    pub body: &'a mut WordDialog,
    pub error: &'a mut Option<String>,
}

pub trait Host: chrome::Chrome + files::FileHost {
    fn active_word(&self) -> Option<WordId>;
    fn activate_word(&mut self, id: WordId);
    fn words(&self) -> &word::Words;
    fn words_mut(&mut self) -> &mut word::Words;
    fn has_dialog(&self) -> bool;
    fn dialog(&self) -> Option<&WordDialog>;
    fn dialog_mut(&mut self) -> Option<DialogMut<'_>>;
    fn chart_and_words(&mut self) -> Option<(&mut word::ChartWorksheet, &mut word::Words)>;
    fn dispatch(&mut self, command: Command, w: &mut Window, cx: &mut Context<Self>);
    fn show(&mut self, form: Form, w: &mut Window, cx: &mut Context<Self>);
    fn close_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>);
    fn show_autofill_print(
        &mut self,
        document: skaf_docs::doc::Document,
        count: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    );
    fn message(&mut self, msg: impl Into<String>, cx: &mut Context<Self>);
    fn notice_error(&mut self, error: impl std::fmt::Display, cx: &mut Context<Self>);
    fn error(&mut self, error: impl std::fmt::Display, w: &mut Window, cx: &mut Context<Self>);
    fn word_error(&mut self, error: skaf_docs::CmdError, cx: &mut Context<Self>) {
        self.notice_error(crate::notices::word_error_message(error), cx);
    }
    fn alignment_settings(&self) -> alignment::Settings;
    fn autocorrect(&self) -> bool;
    fn annotation_author(&self) -> &str;
    fn dictionary_path(&self) -> Option<PathBuf>;
    fn reading_view(&self, path: Option<&Path>, pages: usize) -> View;
    fn reading_tools(&self) -> bool;
    fn reading_sidebar(&self) -> bool;
    fn record_reading_position(&mut self, cx: &mut Context<Self>);
    fn save_folder(&self, path: Option<&Path>) -> Option<PathBuf>;
    fn restore_tab_pin(&mut self, id: WordId);
    fn remove_tab_pin(&mut self, id: WordId, quit: bool, cx: &mut Context<Self>);
    fn remember_closed_word(&mut self, id: WordId, path: Option<PathBuf>);
    fn remove_recovery(&mut self, id: WordId);
    fn deactivate_document(&mut self, cx: &mut Context<Self>);
    fn resume_document(&mut self, cx: &mut Context<Self>);
    fn reset_zoom_input(&mut self);
    fn request_close(&mut self, id: WordId, w: &mut Window, cx: &mut Context<Self>);
    fn cancel_quit(&mut self);
    fn continue_close(&mut self, plan: ClosePlan, w: &mut Window, cx: &mut Context<Self>);
    fn output_targets_open_tab(&self, path: &Path, except: WordId) -> bool;
    fn remember_saved_tab(&mut self, id: WordId, previous: Option<PathBuf>, path: &Path);
    fn report_saved_output(&mut self, path: &Path, export: bool, cx: &mut Context<Self>);
    #[cfg(target_os = "macos")]
    fn paper_cursor(&self) -> cursor::PaperCursor;
}
