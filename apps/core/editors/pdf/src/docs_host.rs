//! Connect the Docs editor to the shared desktop window.
use super::*;
use desktop_shell::alignment;
use docs::{DialogMut, WordDialog, word::WordId};
use skaf_docs_ui as docs;
use std::path::Path;

impl docs::Host for Editor {
    fn active_word(&self) -> Option<WordId> {
        Editor::active_word(self)
    }
    fn activate_word(&mut self, id: WordId) {
        self.workspace.select(Some(OpenDocument::Word(id)));
    }
    fn words(&self) -> &word::Words {
        &self.workspace.secondary
    }
    fn words_mut(&mut self) -> &mut word::Words {
        &mut self.workspace.secondary
    }
    fn has_dialog(&self) -> bool {
        self.dialog.is_some()
    }
    fn dialog(&self) -> Option<&WordDialog> {
        self.dialog.as_ref()?.body.word()
    }
    fn dialog_mut(&mut self) -> Option<DialogMut<'_>> {
        let dialog = self.dialog.as_mut()?;
        Some(DialogMut {
            body: dialog.body.word_mut()?,
            error: &mut dialog.error,
        })
    }
    fn chart_and_words(&mut self) -> Option<(&mut word::ChartWorksheet, &mut word::Words)> {
        Some((
            self.dialog.as_mut()?.body.chart_mut()?,
            &mut self.workspace.secondary,
        ))
    }
    fn dispatch(&mut self, command: docs::Command, w: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(command.into(), w, cx)
    }
    fn show(&mut self, form: docs::Form, w: &mut Window, cx: &mut Context<Self>) {
        self.show(form.into(), w, cx)
    }
    fn close_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(w, cx)
    }
    fn show_autofill_print(
        &mut self,
        document: skaf_docs::doc::Document,
        count: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_autofill_print(document, count, w, cx)
    }
    fn message(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.message(msg, cx)
    }
    fn notice_error(&mut self, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        self.notice_error(error, cx)
    }
    fn error(&mut self, error: impl std::fmt::Display, w: &mut Window, cx: &mut Context<Self>) {
        self.error(error, w, cx)
    }
    fn alignment_settings(&self) -> alignment::Settings {
        self.prefs.alignment
    }
    fn autocorrect(&self) -> bool {
        self.prefs.editing.autocorrect
    }
    fn annotation_author(&self) -> &str {
        self.prefs.annotation_author()
    }
    fn dictionary_path(&self) -> Option<PathBuf> {
        self.docs_dictionary_path.clone()
    }
    fn reading_view(&self, path: Option<&Path>, pages: usize) -> View {
        self.prefs.reading_view_for_path(path, pages)
    }
    fn reading_tools(&self) -> bool {
        self.prefs.reading.show_tools
    }
    fn reading_sidebar(&self) -> bool {
        self.prefs.reading.show_sidebar
    }
    fn record_reading_position(&mut self, cx: &mut Context<Self>) {
        self.record_reading_position(cx)
    }
    fn save_folder(&self, path: Option<&Path>) -> Option<PathBuf> {
        self.prefs.saving.folder(path)
    }
    fn restore_tab_pin(&mut self, id: WordId) {
        self.restore_tab_pin(OpenDocument::Word(id))
    }
    fn remove_tab_pin(&mut self, id: WordId, quit: bool, cx: &mut Context<Self>) {
        self.remove_tab_pin(OpenDocument::Word(id), quit, cx)
    }
    fn remember_closed_word(&mut self, id: WordId, path: Option<PathBuf>) {
        self.workspace.remember_closed(OpenDocument::Word(id), path);
    }
    fn remove_recovery(&mut self, id: WordId) {
        self.recovery.remove(OpenDocument::Word(id));
    }
    fn deactivate_document(&mut self, cx: &mut Context<Self>) {
        self.switch(None, cx)
    }
    fn resume_document(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.workspace.primary.session.docs().last().map(|d| d.id) {
            self.switch(Some(id), cx);
        } else {
            self.resume_open_document(cx);
        }
    }
    fn reset_zoom_input(&mut self) {
        self.zoom_input = None;
    }
    fn request_close(&mut self, id: WordId, w: &mut Window, cx: &mut Context<Self>) {
        self.close_tabs(vec![OpenDocument::Word(id)], w, cx)
    }
    fn cancel_quit(&mut self) {
        self.workspace.cancel_quit();
    }
    fn continue_close(&mut self, plan: docs::ClosePlan, w: &mut Window, cx: &mut Context<Self>) {
        self.continue_close(workspace_close_plan(plan), w, cx)
    }
    fn output_targets_open_tab(&self, path: &Path, except: WordId) -> bool {
        self.output_targets_open_tab(path, Some(OpenDocument::Word(except)))
    }
    fn remember_saved_tab(&mut self, id: WordId, previous: Option<PathBuf>, path: &Path) {
        self.remember_saved_tab(OpenDocument::Word(id), previous, path)
    }
    fn report_saved_output(&mut self, path: &Path, export: bool, cx: &mut Context<Self>) {
        self.report_saved_output(path, export, cx)
    }
    #[cfg(target_os = "macos")]
    fn paper_cursor(&self) -> desktop_shell::cursor::PaperCursor {
        self.paper_cursor.shared()
    }
}
impl From<docs::Form> for Form {
    fn from(value: docs::Form) -> Self {
        match value {
            docs::Form::WordStyle(id) => Self::WordStyle(id),
            docs::Form::ChartData => Self::ChartData,
            docs::Form::ExamChoices => Self::ExamChoices,
            docs::Form::WordQrCode { editing } => Self::WordQrCode { editing },
            docs::Form::ProtectWord(id) => Self::ProtectWord(id),
            docs::Form::RemoveWordPassword(id) => Self::RemoveWordPassword(id),
            docs::Form::CommentAuthor => Self::CommentAuthor,
            docs::Form::Print => Self::Print,
        }
    }
}
impl From<docs::Command> for Command {
    fn from(value: docs::Command) -> Self {
        match value {
            docs::Command::Word(action) => Self::Word(action),
            docs::Command::Search => Self::Search,
            docs::Command::Ask(form) => Self::Ask(form.into()),
            docs::Command::Next(d) => Self::Next(d),
            docs::Command::ZoomTo(scale) => Self::ZoomTo(scale),
            docs::Command::Actual => Self::Actual,
            docs::Command::Alignment(change) => Self::Alignment(change),
            docs::Command::Compare { combine } => Self::CompareWord { combine },
            docs::Command::Export(format) => Self::ExportWordCopy(format.extension()),
            docs::Command::Zoom(scale) => Self::Zoom(scale),
            docs::Command::Accept => Self::Accept,
            docs::Command::ToggleFocusMode => Self::ToggleFocusMode,
            docs::Command::GoToPage => Self::GoToPage,
            docs::Command::Fit => Self::Fit,
            docs::Command::Width => Self::Width,
            docs::Command::Undo => Self::Undo,
            docs::Command::Redo => Self::Redo,
            docs::Command::Dismiss => Self::Dismiss,
            docs::Command::ToggleContinuous => Self::ToggleContinuous,
            docs::Command::Save(new) => Self::Save(new),
            docs::Command::Copy => Self::Copy,
            docs::Command::SelectAll => Self::SelectAll,
        }
    }
}
impl Command {
    pub(crate) fn docs_command(&self) -> Option<docs::Command> {
        Some(match self {
            Self::Word(action) => docs::Command::Word(action.clone()),
            Self::Fit => docs::Command::Fit,
            Self::Width => docs::Command::Width,
            Self::Zoom(factor) => docs::Command::Zoom(*factor),
            Self::ZoomTo(scale) => docs::Command::ZoomTo(*scale),
            Self::Actual => docs::Command::Actual,
            Self::Next(d) => docs::Command::Next(*d),
            Self::Save(new) => docs::Command::Save(*new),
            Self::Search => docs::Command::Search,
            Self::ToggleFocusMode => docs::Command::ToggleFocusMode,
            Self::GoToPage => docs::Command::GoToPage,
            Self::Undo => docs::Command::Undo,
            Self::Redo => docs::Command::Redo,
            Self::ToggleContinuous => docs::Command::ToggleContinuous,
            Self::Copy => docs::Command::Copy,
            Self::SelectAll => docs::Command::SelectAll,
            _ => return None,
        })
    }
}
pub(crate) fn docs_close_plan(plan: ClosePlan) -> docs::ClosePlan {
    plan.map_ids(|tab| match tab {
        OpenDocument::Word(id) => docs::Tab::Word(id),
        OpenDocument::Office(id) => docs::Tab::Office(id),
        OpenDocument::Pdf(DocId(id)) => docs::Tab::Other(id),
    })
}

fn workspace_close_plan(plan: docs::ClosePlan) -> ClosePlan {
    plan.map_ids(|tab| match tab {
        docs::Tab::Word(id) => OpenDocument::Word(id),
        docs::Tab::Office(id) => OpenDocument::Office(id),
        docs::Tab::Other(id) => OpenDocument::Pdf(DocId(id)),
    })
}

#[cfg(test)]
mod tests {
    use super::Editor;
    use skaf_docs_ui::word::raster::tests as raster;

    #[gpui::test]
    fn inactive_tabs_release_thumbnails_and_share_one_pixel_budget(cx: &mut gpui::TestAppContext) {
        raster::inactive_tabs_release_thumbnails_and_share_one_pixel_budget(cx, |w, cx| {
            Editor::new(vec![], Default::default(), w, cx)
        });
    }
    #[gpui::test]
    fn tall_outline_view_bands_render_at_full_display_density(cx: &mut gpui::TestAppContext) {
        raster::tall_outline_view_bands_render_at_full_display_density(cx, |w, cx| {
            Editor::new(vec![], Default::default(), w, cx)
        });
    }
}
