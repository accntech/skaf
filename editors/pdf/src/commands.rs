mod actions;
mod drafts;
mod navigation;
mod open;
mod prepare;
mod save;
mod tabs;
use super::*;
use crate::file_picker::{self, FileTypes};
use skaf_pdf_engine::input;
use skaf_pdf_engine::render::{OpenError, PageRenderer, RenderRequest, RequestKind};
use skaf_pdf_engine::{NewAnnotation, Shape};
use std::path::Path;

enum FileOpenError {
    Read(std::io::Error),
    Word(anyhow::Error),
    Conversion(skaf_pdf_engine::EditError),
    Pdf(OpenError),
}

fn is_missing(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pick {
    Open,
    OpenFormat(::ui::home::Format),
    Combine,
    Insert,
    Image,
    Attach,
}

/// Remaining work travels with the confirmation or save sheet. Cancelling
/// either drops the plan without affecting a later close request.
#[derive(Clone)]
pub(crate) enum ClosePlan {
    Quit,
    Tabs(Vec<OpenDocument>),
}

#[derive(Clone)]
pub enum Command {
    CloseTabs(Vec<OpenDocument>),
    SaveTabAs(OpenDocument),
    Word(word::Action),
    Home,
    Recent(PathBuf),
    RemoveRecent(PathBuf),
    ClearRecent,
    New(FileFormat),
    Pick(Pick),
    OpenPaths(Vec<PathBuf>),
    Switch(DocId),
    Close(DocId),
    Quit,
    Save(bool),
    Undo,
    Redo,
    ToggleLeft,
    TogglePanel(Panel),
    SwitchTheme,
    SetTheme(ThemeMode),
    Fullscreen,
    ToggleContinuous,
    ToggleFocusMode,
    Mode(Tool),
    Grid,
    Alignment(alignment::Change),
    Zoom(f32),
    ZoomTo(f32),
    Fit,
    Width,
    Actual,
    Next(i32),
    Jump(usize),
    ScrollToPage(usize),
    Search,
    GoToPage,
    Match(bool),
    SelectSearchResult { page: usize, index: usize },
    StepStampPreview(isize),
    Ask(Form),
    Dismiss,
    Accept,
    Discard,
    Rotate(i64),
    Duplicate,
    Delete,
    DeleteComponent(usize, usize),
    DeleteSelectedComponents,
    Move(i32),
    Blank,
    Copy,
    MarkSelection(Tool),
    CommentSelection,
    SelectAll,
    Images,
    Compress,
    Split,
    StaticCopy,
    RevealOutput,
    Extract,
    Text,
    Layer(usize),
    Attachment(usize),
    SelectComment(usize, usize),
    EditComment(review::CommentTarget),
    SetCommentLock(review::CommentTarget),
    SetContentLock(bool),
    FormatMark(usize, usize),
    RemoveNote(review::CommentTarget),
    Field(usize),
    Studio(forms::studio::Action),
    Unprotect,
    ResetForm,
    Flatten,
}

impl Command {
    pub(super) fn follow_page_edit(&mut self, before: (DocId, u64), doc: &Document) {
        if let Self::EditComment(target) | Self::SetCommentLock(target) = self {
            target.follow_page_edit(before, doc);
        }
    }
}

impl Editor {
    pub fn dispatch(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        // Reselecting the visible PDF must not finish drafts or reset the viewport.
        if matches!(cmd, Command::Switch(id) if self.active == Some(id)) && !self.combine_open() {
            return;
        }
        if self.organizer.busy() {
            return;
        }
        if self.grid
            && (self.split_setup.is_some() || !self.organizer.selection_valid())
            && matches!(
                cmd,
                Command::Delete | Command::Rotate(_) | Command::Duplicate | Command::Move(_)
            )
        {
            return;
        }
        if self.in_studio() {
            self.finish_pending_studio_property(window, cx);
        }
        let grid = self.grid;
        let opens_page_actions = matches!(cmd, Command::Split | Command::Extract);
        let selection = self.grid.then(|| self.selection.clone());
        let editing = self.content.is_editing();
        if let Err(err) = self.execute(cmd, window, cx) {
            self.error(format!("{err:#}"), window, cx);
        }
        self.sync_studio_review();
        if editing && !self.content.is_editing() {
            self.open_next(window, cx);
        }
        if !self.grid {
            self.organizer.inspector_open = false;
            self.organizer.dismiss();
        } else if !grid || selection.as_ref() != Some(&self.selection) {
            // Split and Extract can open the organizer directly from the reader.
            self.leave_focus_mode();
            self.sync_organizer_range(window, cx);
        }
        if grid != self.grid {
            self.compact_navigation_open = self.grid && opens_page_actions;
            if self.compact_navigation_open {
                self.compact_inspector_open = false;
            }
        }
        cx.notify();
    }

    fn execute(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        use Command::*;
        let Some((mut cmd, compact)) = self.prepare_command(cmd, window, cx)? else {
            return Ok(());
        };
        let page = self.page();
        if self.dialog.is_none() {
            let before = self.doc().map(|doc| (doc.id, doc.edit_generation()));
            self.finish_pending_markup(window, cx);
            if let (Some(before), Some(doc)) = (before, self.doc()) {
                cmd.follow_page_edit(before, doc);
            }
        }
        let pages = self.selection.iter().copied().collect::<Vec<_>>();
        let first = pages.first().copied().unwrap_or(page);
        let last = pages.last().copied().unwrap_or(page);
        self.focus_for_command(&cmd, window, cx);
        #[cfg(test)]
        self.observe_command_effect(&cmd);
        if self.word_command(&cmd, window, cx)? {
            return Ok(());
        }
        match cmd {
            Word(_) => (),
            New(FileFormat::Docs) => {
                let mut doc = skaf_docs::doc::Document::new();
                let (width, height) = self.prefs.editing.paper.points();
                doc.last_section.page_w = width as f32;
                doc.last_section.page_h = height as f32;
                doc.last_section.set_landscape(self.prefs.editing.landscape);
                self.add_word(Default::default(), doc, window, cx);
            }
            Alignment(_) => unreachable!("handled before PDF edits"),
            Home => self.go_home(cx),
            Recent(path) => self.enqueue(vec![path], window, cx),
            RemoveRecent(path) => self.remove_recent_path(&path)?,
            ClearRecent => {
                self.prefs.clear_history();
                self.missing_recents.clear();
                self.recent_check = None;
                self.prefs.persist()?;
            }
            New(FileFormat::Pdf) => self.show(
                Form::New(crate::dialogs::NewPdf::from_settings(&self.prefs.editing)),
                window,
                cx,
            ),
            New(format) => self.message(
                format!(
                    "Skaf {} is coming soon. It will let you create and edit {}.",
                    format.name(),
                    format.file_description()
                ),
                cx,
            ),
            Switch(id) => self.switch(Some(id), cx),
            Close(id) => self.close_tabs(vec![OpenDocument::Pdf(id)], window, cx),
            CloseTabs(tabs) => self.close_tabs(tabs, window, cx),
            SaveTabAs(tab) => {
                match tab {
                    OpenDocument::Pdf(id) if self.session.get(id).is_some() => {
                        self.switch(Some(id), cx)
                    }
                    OpenDocument::Word(id) if self.words.tabs.contains_key(&id) => {
                        self.switch_word(id, cx)
                    }
                    _ => return Ok(()),
                }
                self.dispatch(Save(true), window, cx);
            }
            Quit => self.ask_quit(window, cx),
            Pick(which) => self.pick(which, window, cx),
            OpenPaths(paths) => self.enqueue(paths, window, cx),
            Save(true) if self.doc().is_some_and(Document::allows_copying) => {
                self.open_output(outputs::OutputKind::SaveAs, window, cx)?;
            }
            Save(as_new) => self.save_dialog(as_new, None, window, cx)?,
            Undo | Redo => {
                if !self.step_command_history(matches!(cmd, Undo), page, window, cx)? {
                    return Ok(());
                }
            }
            SwitchTheme => {
                let mode = if self.prefs.dark {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                };
                self.save_appearance(mode, window, cx)?;
            }
            SetTheme(mode) => self.save_appearance(mode, window, cx)?,
            ToggleLeft => self.toggle_navigation(page, window),
            SelectComment(page, index) => self.select_comment(page, index, window, cx)?,
            EditComment(target) => self.edit_comment(target, window, cx)?,
            SetContentLock(locked) => self.set_content_lock(locked, window, cx)?,
            SetCommentLock(change) => self.set_comment_lock(change, window, cx)?,
            FormatMark(page, index) => self.format_existing(page, index, window, cx)?,
            Studio(action) => self.studio_action(action, window, cx)?,
            TogglePanel(p) => self.toggle_inspector(p, compact),
            Fullscreen => window.toggle_fullscreen(),
            ToggleContinuous => self.toggle_continuous(page, cx)?,
            ToggleFocusMode => self.toggle_focus_mode(window)?,
            Mode(Tool::QrCode) if !self.doc().is_some_and(Document::allows_modification) => {
                self.show(Form::QrCode, window, cx);
            }
            Mode(tool) => self.select_editor_tool(tool, compact, window, cx),
            Grid => {
                self.leave_focus_mode();
                self.grid = !self.grid;
                self.goto(page, cx);
                self.tool = Tool::Select;
            }
            Fit | Width | Zoom(_) | ZoomTo(_) | Actual => {
                let zoom = match cmd {
                    Fit => super::Zoom::Fit,
                    Width => super::Zoom::Width,
                    Zoom(f) => super::Zoom::Scale((self.zoom_target() * f).clamp(0.12, 6.)),
                    ZoomTo(scale) => super::Zoom::Scale(scale.clamp(0.12, 6.)),
                    _ => super::Zoom::Scale(1.),
                };
                if let Some(tab) = self.word_mut() {
                    tab.set_zoom(zoom);
                    return Ok(());
                }
                let id = self.id()?;
                self.animate_zoom = matches!(zoom, super::Zoom::Scale(_)) && !self.grid;
                self.tabs.view_mut(id).zoom = zoom;
                self.record_reading_position(cx);
                if !self.continuous() && !self.animate_zoom {
                    self.canvas_scroll.set_offset(Point::default());
                }
                self.grid = false;
                self.reveal_comment_editor(window, cx);
            }
            Next(n) => self.goto_with_motion(page.saturating_add_signed(n as isize), true, cx),
            Jump(n) | ScrollToPage(n) => {
                let animate = !self.grid
                    && (matches!(cmd, ScrollToPage(_))
                        || (self.focus_mode.is_some() && page.abs_diff(n) == 1));
                self.compact_navigation_open = false;
                self.grid = false;
                self.goto_with_motion(n, animate, cx);
            }
            GoToPage => {
                self.grid = false;
                self.focus_page_input(window, cx);
            }
            Search => self.focus_search(window, cx),
            Match(back) => self.next_result(back, cx),
            SelectSearchResult { page, index } => {
                if self
                    .results
                    .get(index)
                    .is_some_and(|result| result.0 == page)
                {
                    self.result = index;
                }
                self.goto(page, cx);
                if compact {
                    self.compact_inspector_open = false;
                    window.focus(&self.focus, cx);
                }
            }
            StepStampPreview(direction) => self.step_stamp_preview(direction, cx),
            Ask(form) => self.show(form, window, cx),
            Dismiss => {
                if self
                    .dialog
                    .as_ref()
                    .is_some_and(|d| matches!(d.form, Form::Close(ClosePlan::Quit)))
                {
                    self.quit_tabs = None;
                    self.words.restored.clear();
                }
                if self.dialog.is_none() && self.split_setup.take().is_some() {
                    window.focus(&self.focus, cx);
                }
                self.close_dialog(window, cx);
                self.open_next(window, cx);
            }
            Accept => self.accept(window, cx)?,
            Discard => {
                let Some(Form::Close(plan)) = self.dialog.as_ref().map(|d| &d.form) else {
                    return Ok(());
                };
                let plan = plan.clone();
                self.close_dialog(window, cx);
                let quit = matches!(plan, ClosePlan::Quit);
                if let Some(id) = self.words.active {
                    self.close_word(id, quit, cx);
                } else {
                    self.close_after_confirmation(self.id()?, quit, cx);
                }
                self.continue_close(plan, window, cx);
            }
            Rotate(degrees) => {
                let selected = self.selection.clone();
                self.edit(Edit::RotatePages { pages, degrees }, cx)?;
                self.selection = selected;
            }
            Duplicate => {
                if self.pages_have_fields(&pages) {
                    self.show(Form::DuplicateFields(pages, last + 1), window, cx);
                    return Ok(());
                }
                self.edit(
                    Edit::DuplicatePages {
                        pages,
                        at: Some(last + 1),
                    },
                    cx,
                )?;
                self.goto(last + 1, cx);
            }
            Blank => self.insert_blank_after(page, cx)?,
            Delete => self.delete_command_pages(pages, first, cx)?,
            DeleteComponent(page, index) => {
                self.apply_canvas_deletion(
                    Edit::DeleteAnnotation { page, index },
                    "Annotation deleted",
                    cx,
                )?;
            }
            DeleteSelectedComponents => {
                self.delete_component_selection(window, cx);
            }
            Move(direction) => {
                let to = if direction < 0 {
                    first.saturating_sub(1)
                } else {
                    (last + 2 - pages.len()).min(self.count() - pages.len())
                };
                self.move_pages(pages, to, cx)?;
            }
            SelectAll => self.select_page_or_text(page, window, cx),
            Copy => self.copy_selected_text(page, cx)?,
            MarkSelection(tool) => match self.selection_markup(tool) {
                Ok((shape, mark)) => self.annotate(shape, String::new(), Some(mark), cx)?,
                Err(error) => self.notice_error(error, cx),
            },
            CommentSelection => {
                if let Err(error) = self.comment_selection(window, cx) {
                    self.notice_error(error, cx);
                }
            }
            Extract => self.show_extraction(window, cx)?,
            Images => self.open_output(outputs::OutputKind::Images, window, cx)?,
            Text => self.open_output(outputs::OutputKind::Text, window, cx)?,
            Split => self.open_split(window, cx)?,
            StaticCopy => self.open_output(outputs::OutputKind::StaticCopy, window, cx)?,
            RevealOutput => {
                if let Err(error) = self.reveal_output(cx) {
                    self.notice_error(error, cx);
                }
            }
            Compress => self.compress_document(window, cx)?,
            Layer(i) => self.toggle_layer(i, page, cx)?,
            Attachment(i) => self.export_attachment(i, window, cx)?,
            RemoveNote(target) => self.delete_comment(target, cx)?,
            Field(n) => self.open_form_field(n, window, cx)?,
            Unprotect => {
                self.edit(Edit::RemoveProtection, cx)?;
                self.message("Protection removed. Save to apply.", cx);
            }
            ResetForm => {
                self.edit(Edit::ResetForm { names: None }, cx)?;
                self.message_with_undo("Fields reset", cx);
            }
            Flatten => {
                self.edit(
                    Edit::Flatten {
                        comments: true,
                        fields: true,
                    },
                    cx,
                )?;
                self.message_with_undo("PDF flattened", cx);
            }
        }
        if !self.grid
            || self
                .split_setup
                .as_ref()
                .is_some_and(|setup| self.doc().is_none_or(|doc| !setup.matches(doc)))
        {
            self.split_setup = None;
        }
        Ok(())
    }
}
