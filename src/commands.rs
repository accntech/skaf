use super::*;
use crate::file_picker::{self, FileTypes};
use baya_pdf_engine::input;
use baya_pdf_engine::render::{OpenError, PageRenderer, RenderRequest, RequestKind};
use baya_pdf_engine::{NewAnnotation, Shape};
use std::path::Path;

enum FileOpenError {
    Read(std::io::Error),
    Document(OpenError),
}

fn is_missing(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pick {
    Open,
    Combine,
    Insert,
    Image,
    Attach,
}

#[derive(Clone)]
pub enum Command {
    Home,
    Example,
    Recent(PathBuf),
    RemoveRecent(PathBuf),
    ClearRecent,
    New,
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
    Theme,
    Fullscreen,
    ToggleContinuous,
    ToggleFocusMode,
    Mode(Tool),
    Grid,
    Alignment(alignment::Change),
    Zoom(f32),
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
    Discard(bool),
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

    fn prepare_command(
        &mut self,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<(Command, bool)>> {
        use Command::*;
        if let Alignment(change) = cmd {
            if self.dialog.is_none() && !self.grid && !self.combine_open() && self.doc().is_some() {
                let mut updated = self.prefs.clone();
                updated.alignment.change(change);
                updated.persist()?;
                self.prefs = updated;
                menus::set(cx, self.prefs.alignment);
            }
            return Ok(None);
        }
        self.markup.cancel_move(cx);
        self.cancel_component_drag(cx);
        if let Some(Form::MissingRecent(missing)) = self.dialog.as_ref().map(|d| &d.form)
            && let RemoveRecent(path) = &cmd
            && path == missing
        {
            self.remove_recent_path(path)?;
            self.dispatch(Dismiss, window, cx);
            return Ok(None);
        }
        if self.dialog.is_some()
            && let Ask(Form::Settings(section)) = cmd
        {
            self.select_settings_section(section, window, cx);
            return Ok(None);
        }
        if self.dialog.is_some()
            && !matches!(
                cmd,
                Dismiss | Accept | Discard(_) | Quit | StepStampPreview(_)
            )
        {
            return Ok(None);
        }
        let width = f32::from(window.viewport_size().width);
        let compact = ui::compact_workspace(width);
        if compact
            && (!self.grid || ui::compact_organizer(width))
            && matches!(cmd, ToggleLeft)
            && !self.combine_open()
        {
            self.leave_focus_mode();
            self.compact_navigation_open = !self.compact_navigation_open;
            self.compact_inspector_open = false;
            if self.compact_navigation_open && !self.grid {
                self.reveal_page(self.page());
            } else if !self.compact_navigation_open {
                window.focus(&self.focus, cx);
            }
            return Ok(None);
        }
        if matches!(cmd, Ask(Form::PageView)) {
            self.show(Form::PageView, window, cx);
            return Ok(None);
        }
        if self.combine_open() {
            match &cmd {
                Home
                | Switch(_)
                | New
                | Recent(_)
                | Example
                | Close(_)
                | OpenPaths(_)
                | Pick(crate::Pick::Open) => {
                    self.close_combine(cx);
                }
                Dismiss if self.dialog.is_none() => {
                    self.combine_escape(window, cx);
                    return Ok(None);
                }
                Theme
                | Fullscreen
                | Quit
                | Pick(crate::Pick::Combine)
                | Ask(Form::Commands | Form::Settings(_)) => {}
                Dismiss | Accept | Discard(_) if self.dialog.is_some() => {}
                _ => return Ok(None),
            }
        }
        Ok(self
            .finish_command_drafts(cmd, window, cx)
            .map(|command| (command, compact)))
    }

    fn finish_command_drafts(
        &mut self,
        mut cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Command> {
        use Command::*;
        if !self.finish_inline_field_for_command(&cmd, window, cx) {
            return None;
        }
        if self.comment.is_some() {
            match cmd {
                Accept | Dismiss => {
                    if matches!(cmd, Dismiss) {
                        self.cancel_comment(window, cx);
                    } else if !self.finish_comment(window, cx) {
                        return None;
                    }
                    self.open_next(window, cx);
                    return None;
                }
                Copy | SelectAll | Undo | Redo => return None,
                Fit | Width | Actual | Zoom(_) | Theme | Fullscreen => (),
                _ if !self.finish_comment(window, cx) => return None,
                _ => (),
            }
        }
        if self.content.is_editing() && matches!(cmd, Mode(tool) if tool == self.tool) {
            self.content.cancel_pending_command();
            return None;
        }
        if self.content.is_editing()
            && !self.clean_text_format(cx)
            && !self.clean_picture_selection()
            && !matches!(
                cmd,
                Fit | Width
                    | Actual
                    | Zoom(_)
                    | Theme
                    | Fullscreen
                    | Dismiss
                    | Accept
                    | SetContentLock(_)
            )
            && !self.finish_content_for_command(&mut cmd, window, cx)
        {
            return None;
        }
        let clean_selection = self.clean_text_format(cx) || self.clean_picture_selection();
        if clean_selection
            && !matches!(
                cmd,
                Undo | Redo
                    | SetContentLock(_)
                    | Fit
                    | Width
                    | Actual
                    | Zoom(_)
                    | Theme
                    | Fullscreen
            )
        {
            self.content.clear();
        }
        Some(cmd)
    }

    fn focus_for_command(&self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        if self.comment.is_none()
            && !(matches!(cmd, Undo | Redo) && self.can_step_text_format(matches!(cmd, Undo), cx))
            && !matches!(
                cmd,
                Studio(_)
                    | Search
                    | GoToPage
                    | Match(_)
                    | SelectSearchResult { .. }
                    | Accept
                    | Ask(_)
                    | Dismiss
                    | New
                    | StepStampPreview(_)
            )
        {
            window.focus(&self.focus, cx);
        }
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
        match cmd {
            Alignment(_) => unreachable!("handled before PDF edits"),
            Home => self.switch(None, cx),
            Example => self.open_example_document(cx)?,
            Recent(path) => self.enqueue(vec![path], window, cx),
            RemoveRecent(path) => self.remove_recent_path(&path)?,
            ClearRecent => {
                self.prefs.clear_history();
                self.missing_recents.clear();
                self.recent_check = None;
                self.prefs.persist()?;
            }
            New => self.show(
                Form::New(crate::dialogs::NewPdf::from_settings(&self.prefs.editing)),
                window,
                cx,
            ),
            Switch(id) => self.switch(Some(id), cx),
            Close(id) => self.request_close_tab(id, window, cx),
            Quit => self.ask_close(true, window, cx),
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
            Theme => {
                let mut prefs = self.prefs.clone();
                prefs.follow_system = false;
                prefs.dark = !prefs.dark;
                self.save_appearance(prefs, window, cx)?;
            }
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
            ToggleFocusMode => self.toggle_focus_mode(window, cx)?,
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
            Fit | Width | Zoom(_) | Actual => {
                let id = self.id()?;
                let zoom = match cmd {
                    Fit => super::Zoom::Fit,
                    Width => super::Zoom::Width,
                    Zoom(f) => super::Zoom::Scale((self.scale * f).clamp(0.12, 6.)),
                    _ => super::Zoom::Scale(1.),
                };
                self.tabs.entry(id).or_default().zoom = zoom;
                self.record_reading_position(cx);
                if !self.continuous() {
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
                    .is_some_and(|d| matches!(d.form, Form::Close(true)))
                {
                    self.quit_tabs = None;
                }
                if self.dialog.is_none() && self.split_setup.take().is_some() {
                    window.focus(&self.focus, cx);
                }
                self.close_dialog(window, cx);
                self.open_next(window, cx);
            }
            Accept => self.accept(window, cx)?,
            Discard(quit) => {
                self.close_dialog(window, cx);
                self.close_after_confirmation(self.id()?, quit, cx);
                if quit {
                    self.ask_close(true, window, cx);
                }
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
            MarkSelection(tool) => {
                let (shape, mark) = self.selection_markup(tool)?;
                self.annotate(shape, String::new(), Some(mark), cx)?;
            }
            CommentSelection => self.comment_selection(window, cx)?,
            Extract => self.show_extraction(window, cx)?,
            Images => self.open_output(outputs::OutputKind::Images, window, cx)?,
            Text => self.open_output(outputs::OutputKind::Text, window, cx)?,
            Split => self.open_split(window, cx)?,
            StaticCopy => self.open_output(outputs::OutputKind::StaticCopy, window, cx)?,
            RevealOutput => self.reveal_output(cx)?,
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

    fn open_example_document(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let id = if let Some(d) = self
            .session
            .docs()
            .iter()
            .find(|d| d.path.is_none() && d.name == EXAMPLE)
        {
            d.id
        } else {
            self.session
                .open(EXAMPLE, None, Arc::new(GUIDE.to_vec()), None)?
        };
        self.switch(Some(id), cx);

        Ok(())
    }

    pub(super) fn refresh_recents(&mut self, cx: &mut Context<Self>) {
        // A disconnected volume can block metadata lookups. Keep them out of render
        // and replace the previous check so it cannot overwrite a newer result.
        let paths = self.prefs.recent.clone();
        if paths.is_empty() {
            return;
        }
        let check = cx.background_spawn(async move {
            paths
                .into_iter()
                .filter(|p| p.metadata().is_err_and(|e| is_missing(&e)))
                .collect::<BTreeSet<_>>()
        });
        self.recent_check = Some(cx.spawn(async move |this, cx| {
            let mut missing = check.await;
            let _ = this.update(cx, |this, cx| {
                missing.retain(|p| this.prefs.recent.contains(p));
                if this.missing_recents != missing {
                    this.missing_recents = missing;
                    cx.notify();
                }
            });
        }));
    }

    fn remove_recent_path(&mut self, path: &Path) -> Result<()> {
        let mut updated = self.prefs.clone();
        updated.recent.retain(|p| p != path);
        updated.prune_history();
        updated.persist()?;
        self.prefs = updated;
        self.missing_recents.remove(path);

        Ok(())
    }

    fn request_close_tab(&mut self, id: DocId, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.get(id).is_some_and(|d| d.dirty) {
            self.switch(Some(id), cx);
            self.ask_close(false, window, cx);
        } else {
            self.close_tab(id, cx);
        }
    }

    fn step_command_history(
        &mut self,
        undo: bool,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        if self.can_step_text_format(undo, cx) {
            self.step_text_format(undo, window, cx)?;
            return Ok(false);
        }
        if self.step_picture_history(undo, cx)? {
            return Ok(false);
        }
        let doc = self.doc().context("Open a PDF first.")?;
        let id = doc.id;
        let inspected = self.markup.inspected_comment(doc);
        let (same_pages, label) = if undo {
            if doc.can_undo().is_none() {
                return Ok(false);
            }
            let same_pages = doc.undo_preserves_pages();
            (same_pages, self.session.undo(id)?)
        } else {
            if doc.can_redo().is_none() {
                return Ok(false);
            }
            let same_pages = doc.redo_preserves_pages();
            (same_pages, self.session.redo(id)?)
        };
        if same_pages {
            self.preview.invalidate();
            self.reset_page_selection(page, cx);
            if label.as_str() == markup::FORMAT_MARKUP_LABEL
                && let Some((page, index)) = inspected
            {
                self.format_existing(page, index, window, cx)?;
            }
            self.refresh_after_change(cx);
        } else {
            self.changed(page, cx);
        }

        Ok(true)
    }

    fn toggle_navigation(&mut self, page: usize, window: &mut Window) {
        self.leave_focus_mode();
        let width = f32::from(window.viewport_size().width);
        self.left = !self.show_navigation(width);
        self.grid = false;
        if self.left && width < 945. {
            self.exit_markup();
            self.panel = None;
        }
        self.reveal_page(page);
    }

    fn toggle_inspector(&mut self, p: Panel, compact: bool) {
        self.leave_focus_mode();
        self.exit_markup();
        let visible = if compact {
            self.compact_inspector_open
        } else {
            !self.grid || self.organizer.inspector_open
        };
        self.panel = (!visible || self.panel != Some(p)).then_some(p);
        self.compact_navigation_open = false;
        self.compact_inspector_open = self.panel.is_some();
        self.organizer.inspector_open = self.grid && self.panel.is_some();
        if self.panel == Some(Panel::Studio) {
            self.grid = false;
            self.tool = Tool::Select;
            self.selected_text = None;
            self.gesture = None;
        } else if self.panel == Some(Panel::Edit) {
            self.grid = false;
            self.tool = Tool::EditText;
            self.selected_text = None;
            self.gesture = None;
        } else if matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
        ) {
            self.tool = Tool::Select;
        }
        self.content.clear();
    }

    fn toggle_continuous(&mut self, page: usize, cx: &mut Context<Self>) -> Result<()> {
        let id = self.id()?;
        let continuous = !self.continuous();
        if let Some(mode) = &mut self.focus_mode {
            mode.continuous = continuous;
        } else {
            self.tabs.entry(id).or_default().continuous = continuous;
        }
        self.grid = false;
        self.painted_page.set(None);
        self.wheel = Default::default();
        self.goto(page, cx);

        Ok(())
    }

    pub(super) fn select_editor_tool(
        &mut self,
        tool: Tool,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(tool, Tool::Select | Tool::Pan) {
            self.leave_focus_mode();
        }
        #[cfg(target_os = "macos")]
        {
            self.paper_cursor
                .note_glyph(markup::note_glyph(self.markup.note_icon()));
            self.paper_cursor.tool_changed(tool, window.capslock().on);
        }
        self.content.clear();
        if self.panel == Some(Panel::Studio) {
            self.panel = Some(Panel::Tools);
        }
        self.tool = tool;
        self.markup.close();
        if tool.is_markup() {
            self.markup.open(tool, window, cx);
        }
        if tool.is_markup()
            || matches!(
                tool,
                Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
            )
        {
            self.panel = Some(Panel::Edit);
        }
        if compact {
            self.compact_inspector_open = false;
            self.compact_navigation_open = false;
        }
        self.grid = false;
        self.gesture = None;
        self.selected_text = None;
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_focus_mode();
        self.exit_markup();
        if matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
        ) {
            self.tool = Tool::Select;
            self.content.clear();
        }
        self.panel = Some(Panel::Search);
        self.compact_navigation_open = false;
        self.compact_inspector_open = true;
        self.grid = false;
        self.search.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        if self.query.is_empty() {
            self.find(self.search.read(cx).value().to_string(), true, cx);
        }
    }

    fn insert_blank_after(&mut self, page: usize, cx: &mut Context<Self>) -> Result<()> {
        let p = &self.doc().context("No document")?.info.pages[page];
        self.edit(
            Edit::InsertBlankPage {
                at: page + 1,
                width: p.width as f64,
                height: p.height as f64,
            },
            cx,
        )?;
        self.goto(page + 1, cx);

        Ok(())
    }

    fn delete_command_pages(
        &mut self,
        pages: Vec<usize>,
        first: usize,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            pages.len() < self.count(),
            "Keep at least one page in the document."
        );
        self.edit(Edit::DeletePages { pages }, cx)?;
        self.goto(first, cx);
        self.message_with_undo("Pages deleted", cx);

        Ok(())
    }

    fn select_page_or_text(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid {
            self.selection = (0..self.count()).collect();
            self.sync_organizer_range(window, cx);
        } else if let Some(t) = self.preview.text(page) {
            self.selected_text = Some(0..t.glyphs.len());
        }
    }

    fn copy_selected_text(&mut self, page: usize, cx: &mut Context<Self>) -> Result<()> {
        self.doc().context("No document")?.check_copying()?;
        if let (Some(t), Some(range)) = (self.preview.text(page), self.selected_text.clone()) {
            cx.write_to_clipboard(ClipboardItem::new_string(t.text_of(range)));
            self.message("Text copied", cx);
        }

        Ok(())
    }

    fn compress_document(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let id = self.id()?;
        let old = self.doc().context("No document")?.bytes.len();
        let (data, _, _) = self.session.reduced_bytes(id)?;
        if data.len() >= old {
            self.message(
                format!(
                    "Already compact · {} before, {} after. No copy saved.",
                    document::size_label(old),
                    document::size_label(data.len())
                ),
                cx,
            );
        } else {
            self.show(Form::Compressed(data, old), window, cx);
        }

        Ok(())
    }

    fn toggle_layer(&mut self, i: usize, page: usize, cx: &mut Context<Self>) -> Result<()> {
        let doc = self.doc().context("No document")?;
        let layer = doc.info.layers.get(i).context("Layer not found")?;
        ensure!(
            self.session.set_layer_visible(doc.id, i, !layer.visible),
            "The layer could not be changed."
        );
        self.changed(page, cx);

        Ok(())
    }

    fn export_attachment(
        &mut self,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("No document")?;
        doc.check_copying()?;
        let att = doc
            .info
            .attachments
            .get(i)
            .context("Attachment not found")?;
        let data =
            baya_pdf_engine::render::attachment_data(&doc.bytes, doc.password.as_deref(), att)
                .map_err(anyhow::Error::msg)?;
        self.export(
            document::attachment_name(&att.name),
            Arc::new(data),
            window,
            cx,
        );

        Ok(())
    }

    pub fn move_pages(
        &mut self,
        pages: Vec<usize>,
        to: usize,
        cx: &mut Context<Self>,
    ) -> Result<Vec<usize>> {
        ensure!(
            !self.content.is_editing() && self.dialog.is_none() && self.comment.is_none(),
            "Finish the current action before moving pages."
        );
        let id = self.id()?;
        let count = self.count();
        let len = pages.len();
        // The PDF keeps the moved pages in their original relative order.
        let moved: BTreeSet<_> = pages.iter().copied().collect();
        self.session.apply(id, Edit::MovePages { pages, to })?;
        let mut order: Vec<_> = (0..count).filter(|n| !moved.contains(n)).collect();
        let to = to.min(order.len());
        order.splice(to..to, moved);
        self.preview.reorder_thumbnails(&order, cx);
        self.goto(to, cx);
        self.selection = (to..to + len).collect();
        self.refresh_after_change(cx);
        Ok(order)
    }

    pub fn annotate(
        &mut self,
        shape: Shape,
        contents: String,
        mark: Option<canvas::Mark>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        // Deferred comments keep the exact appearance of the original selection.
        let style = match &mark {
            Some(mark) => mark.style().clone(),
            None if matches!(shape, Shape::Note { .. }) => self.markup.style(Tool::Note),
            None => baya_pdf_engine::Style::default_for(&shape),
        };
        let page = self.page();
        let annotation = NewAnnotation {
            page,
            shape,
            style,
            contents,
            author: self.prefs.annotation_author().into(),
        };
        let edit =
            if matches!(annotation.shape, Shape::Note { .. }) && self.markup.print_note_icon() {
                Edit::AddPrintableNote(annotation)
            } else if let Some(canvas::Mark::Rectangle(_, corners, _)) = &mark
                && (corners.radius > 0. || corners.squircle)
            {
                Edit::AddRoundedRectangle {
                    annotation,
                    radius: corners.radius,
                    squircle: corners.squircle,
                }
            } else {
                Edit::AddAnnotation(annotation)
            };
        self.session.apply(self.id()?, edit)?;
        // Annotation edits keep text, search hits and the current scroll offset valid.
        self.selected_text = None;
        self.clear_notice();
        self.preview.annotated(page, mark);
        cx.notify();
        Ok(())
    }

    fn close_tab(&mut self, id: DocId, cx: &mut Context<Self>) {
        let closing = self.active == Some(id);
        self.recovery.remove(id);
        self.session.close(id);
        self.studio_drafts.retain(|(doc, _), _| *doc != id);
        self.tabs.remove(&id);
        self.tab_previews.remove(id);
        if closing {
            self.switch(self.session.docs().last().map(|d| d.id), cx);
        }
    }

    fn close_after_confirmation(&mut self, id: DocId, quit: bool, cx: &mut Context<Self>) {
        // Keep the on-disk copy eligible for restoration while closing edited tabs.
        if quit
            && let Some(tabs) = &mut self.quit_tabs
            && let Some((_, path)) = tabs.iter_mut().find(|(tab, _)| *tab == id)
        {
            *path = self
                .session
                .get(id)
                .and_then(|doc| doc.path.as_deref())
                .map(PathBuf::from);
        }
        self.close_tab(id, cx);
    }

    pub(crate) fn restorable_tab_paths(&self) -> Vec<PathBuf> {
        if !self.prefs.remember_recent {
            return Vec::new();
        }
        let mut paths = Vec::new();
        let mut include = |path: &Path| {
            if self.prefs.recent.iter().any(|recent| recent == path)
                && !paths.iter().any(|existing| existing == path)
            {
                paths.push(path.to_path_buf());
            }
        };
        if let Some(tabs) = &self.quit_tabs {
            for (id, closed_path) in tabs {
                let path = self
                    .session
                    .get(*id)
                    .and_then(|doc| doc.path.as_deref())
                    .map(Path::new);
                if let Some(path) = path.or(closed_path.as_deref()) {
                    include(path);
                }
            }
        }
        for path in self
            .session
            .docs()
            .iter()
            .filter_map(|doc| doc.path.as_deref())
        {
            include(Path::new(path));
        }
        paths
    }

    pub fn ask_close(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if quit {
            let Some(d) = self.session.docs().iter().find(|d| d.dirty) else {
                self.flush_reading_history();
                self.remember_open_tabs();
                cx.quit();
                return;
            };
            if self.quit_tabs.is_none() {
                self.quit_tabs = Some(
                    self.session
                        .docs()
                        .iter()
                        .map(|doc| (doc.id, None))
                        .collect(),
                );
            }
            self.switch(Some(d.id), cx);
        }
        self.show(Form::Close(quit), window, cx);
    }

    pub fn enqueue(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_comment(window, cx) || !self.finish_inline_field(window, cx) {
            return;
        }
        self.queued.extend(paths);
        self.open_next(window, cx);
    }

    pub(super) fn open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.organizer.busy() {
            self.enqueue(paths, window, cx);
        } else {
            self.dispatch(Command::OpenPaths(paths), window, cx);
        }
    }

    pub(super) fn open_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening
            || self.dialog.is_some()
            || self.comment.is_some()
            || self.inline_field.is_some()
            || (self.content.is_editing()
                && !self.clean_text_format(cx)
                && !self.clean_picture_selection())
        {
            return;
        }
        while !self.queued.is_empty() {
            let requested = self.queued.remove(0);
            let path = requested
                .canonicalize()
                .unwrap_or_else(|_| requested.clone());
            if let Some(doc) = self
                .session
                .docs()
                .iter()
                .find(|d| d.path.as_deref() == path.to_str() && d.path.is_some())
            {
                self.switch(Some(doc.id), cx);
                continue;
            }
            self.opening = true;
            let context = self.session.open_context();
            let source = path.clone();
            let job = cx.background_spawn(async move {
                let raw = Arc::new(input::read(&source).map_err(FileOpenError::Read)?);
                let name = document::name(&source);
                let pdf = source
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                    || raw.starts_with(b"%PDF");
                let file = if pdf {
                    Some(source.to_string_lossy().into_owned())
                } else {
                    None
                };
                let (name, bytes) = if pdf {
                    (name, raw)
                } else {
                    let (_, data) = document::session()
                        .convert_to_pdf(&name, &raw)
                        .map_err(|e| FileOpenError::Document(OpenError::Invalid(e.to_string())))?;
                    (format!("{name}.pdf"), data)
                };
                context
                    .prepare_open(name, file, bytes, None)
                    .map_err(FileOpenError::Document)
            });
            cx.spawn_in(window, async move |this, cx| {
                let result = job.await;
                let _ = cx.update(|window, cx| {
                    this.update(cx, |this, cx| {
                        this.opening = false;
                        if this.dialog.is_some()
                            || this.comment.is_some()
                            || this.inline_field.is_some()
                            || (this.content.is_editing()
                                && !this.clean_text_format(cx)
                                && !this.clean_picture_selection())
                        {
                            this.queued.insert(0, requested);
                            return;
                        }
                        // A retry can find a restored file even if the PDF itself is invalid.
                        if result.is_err() && this.prefs.recent.contains(&requested) {
                            this.refresh_recents(cx);
                        }
                        match result {
                            Ok(prepared) => {
                                let id = this.session.commit_open(prepared);
                                this.switch(Some(id), cx);
                                this.prefs.remember(&path);
                                this.open_next(window, cx);
                            }
                            Err(FileOpenError::Read(error))
                                if is_missing(&error) && this.prefs.recent.contains(&requested) =>
                            {
                                this.missing_recents.insert(requested.clone());
                                this.show(Form::MissingRecent(requested), window, cx);
                            }
                            Err(FileOpenError::Read(error)) => {
                                this.error(
                                    OpenError::Invalid(format!(
                                        "{} ({error})",
                                        document::name(&path)
                                    )),
                                    window,
                                    cx,
                                );
                            }
                            Err(FileOpenError::Document(
                                OpenError::NeedsPassword | OpenError::WrongPassword,
                            )) => this.show(Form::Unlock(path), window, cx),
                            Err(FileOpenError::Document(error)) => this.error(error, window, cx),
                        }
                        cx.notify();
                    })
                });
            })
            .detach();
            break;
        }
    }

    fn pick(&mut self, which: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let (prompt, types) = match which {
            Pick::Combine => {
                self.open_combine(window, cx);
                return;
            }
            Pick::Open => ("Open", Some(FileTypes::Documents)),
            Pick::Insert => ("Insert pages", Some(FileTypes::Documents)),
            Pick::Image => ("Choose an image", Some(FileTypes::Images)),
            Pick::Attach => ("Attach", None),
        };
        let answer = file_picker::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: !matches!(which, Pick::Image | Pick::Attach),
                prompt: Some(prompt.into()),
            },
            types,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    let result = answer.and_then(|paths| {
                        let Some(paths) = paths.filter(|p| !p.is_empty()) else {
                            return Ok(());
                        };
                        let page = this.page();
                        match which {
                            Pick::Open => this.enqueue(paths, window, cx),
                            Pick::Combine => unreachable!("Combine uses its own workspace"),
                            Pick::Insert => {
                                let id = this.id()?;
                                document::insert_files(&mut this.session, id, page, paths)?;
                                this.changed(page + 1, cx);
                            }
                            Pick::Attach => {
                                let path = &paths[0];
                                this.edit(
                                    Edit::AddAttachment {
                                        name: document::name(path),
                                        bytes: input::read(path)?,
                                        description: None,
                                        mime: None,
                                    },
                                    cx,
                                )?;
                                this.panel = Some(Panel::Files);
                                this.grid = false;
                            }
                            Pick::Image => this.stage_image(&paths[0], window, cx)?,
                        }
                        Ok(())
                    });
                    if let Err(e) = result {
                        this.error(e, window, cx);
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub fn export(
        &self,
        name: String,
        data: Arc<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = dirs::document_dir().unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            let _ = cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    let res = answer.and_then(|path| {
                        if let Some(path) = path {
                            this.finish_export(path, &data, cx)?;
                        }
                        Ok(())
                    });
                    if let Err(e) = res {
                        this.error(e, window, cx)
                    }
                })
            });
        })
        .detach();
    }

    pub(crate) fn finish_export(
        &mut self,
        path: PathBuf,
        data: &[u8],
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let target = path.canonicalize().unwrap_or_else(|_| path.clone());
        for open_path in self
            .session
            .docs()
            .iter()
            .filter_map(|d| d.path.as_deref())
            .map(Path::new)
        {
            ensure!(
                open_path != path && open_path.canonicalize().as_ref().ok() != Some(&target),
                "Choose a different name from the open file."
            );
        }
        document::write_file(&path, data, true)?;
        if self.prefs.saving.record_folder(path.parent())
            && let Err(error) = self.prefs.persist()
        {
            eprintln!("Could not save the last output folder. {error}");
        }
        if self.prefs.saving.reveal_export {
            cx.reveal_path(&path);
        }
        self.message(format!("Exported {}", document::name(&path)), cx);
        self.last_output = Some(path);
        self.notice_action = Some(Command::RevealOutput);
        Ok(())
    }

    pub fn save_dialog(
        &mut self,
        as_new: bool,
        close: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let id = doc.id;
        let prev = doc.path.as_deref().map(PathBuf::from);
        if !as_new && let Some(path) = prev.as_ref() {
            if let Err(error) = self.finish_save(id, path, close, window, cx) {
                if close == Some(true) {
                    self.quit_tabs = None;
                }
                return Err(error);
            }
        } else {
            let dir = self
                .prefs
                .saving
                .folder(prev.as_deref())
                .or_else(|| prev.as_deref().and_then(Path::parent).map(PathBuf::from))
                .or_else(dirs::document_dir)
                .unwrap_or_default();
            let rx = cx.prompt_for_new_path(&dir, Some(&doc.name));
            cx.spawn_in(window, async move |this, cx| {
                let Ok(answer) = rx.await else { return };
                let _ = cx.update(|window, cx| {
                    this.update(cx, |this, cx| {
                        let result = answer.and_then(|path| {
                            let Some(mut path) = path else {
                                if close == Some(true) {
                                    this.quit_tabs = None;
                                }
                                return Ok(());
                            };
                            if path.extension().is_none() {
                                path.set_extension("pdf");
                                ensure!(
                                    !path.exists(),
                                    "That file exists. Include .pdf in the name to confirm replacement."
                                );
                            }
                            ensure!(
                                path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")),
                                "Use a .pdf filename. To save images, choose an image format in Save As."
                            );
                            this.finish_save(id, &path, close, window, cx)
                        });
                        if let Err(e) = result {
                            if close == Some(true) {
                                this.quit_tabs = None;
                            }
                            this.error(e, window, cx);
                        }
                    })
                });
            })
            .detach();
        }
        Ok(())
    }

    fn finish_save(
        &mut self,
        id: DocId,
        path: &Path,
        close: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let previous = self
            .session
            .get(id)
            .context("The document was closed")?
            .edit_generation();
        document::save(&mut self.session, id, path)?;
        self.recovery.remove(id);
        if self.active == Some(id) {
            if let Some(doc) = self.session.get(id) {
                self.markup.after_save(doc, previous);
            }
            self.preview.refresh_after_save();
        }
        if self.prefs.saving.record_folder(path.parent())
            && let Err(error) = self.prefs.persist()
        {
            eprintln!("Could not save the last output folder. {error}");
        }
        self.prefs.remember(path);
        self.record_reading_position(cx);
        self.last_output = Some(path.to_path_buf());
        self.message(format!("Saved {}", document::name(path)), cx);
        self.notice_action = Some(Command::RevealOutput);
        if let Some(quit) = close {
            self.close_after_confirmation(id, quit, cx);
            if quit {
                self.ask_close(true, window, cx);
            }
        }
        Ok(())
    }

    pub(super) fn reset_search(&mut self) {
        self.search_version.fetch_add(1, Ordering::Relaxed);
        self.query.clear();
        self.searching = false;
        self.no_text = false;
        self.results.clear();
        self.search_scroll.set_offset(Point::default());
        self.result = 0;
    }

    pub fn find(&mut self, query: String, jump_to_first: bool, cx: &mut Context<Self>) {
        self.reset_search();
        self.query = query.trim().into();
        cx.notify();
        if self.query.is_empty() {
            return;
        }
        let Some(doc) = self.doc() else { return };
        let id = doc.id;
        let Some(config) = self.session.render_config(id) else {
            return;
        };
        let data = doc.display.clone();
        let query = self.query.clone();
        let needle = query.clone();
        self.searching = true;
        let version = self.search_version.clone();
        let token = version.load(Ordering::Relaxed);
        let timer = cx.background_executor().timer(Duration::from_millis(130));
        let job = cx.background_spawn(async move {
            timer.await;
            if version.load(Ordering::Relaxed) != token {
                return (vec![], false);
            }
            let mut renderer = PageRenderer::new(data, config);
            let mut hits = vec![];
            let mut any_text = false;
            for n in 0..renderer.page_count() {
                if version.load(Ordering::Relaxed) != token {
                    break;
                }
                let r = renderer.render(RenderRequest {
                    page: n,
                    kind: RequestKind::Text,
                    ..Default::default()
                });
                if let Some(text) = r.text {
                    any_text |= !text.glyphs.is_empty();
                    for range in text.find_opts_limited(&needle, false, false, 1000 - hits.len()) {
                        let snippet = text
                            .text_of(
                                range.start.saturating_sub(18)
                                    ..(range.end + 30).min(text.glyphs.len()),
                            )
                            .replace('\n', " ");
                        hits.push((n, range, snippet));
                    }
                }
                if hits.len() >= 1000 {
                    break;
                }
            }
            (hits, !any_text)
        });
        cx.spawn(async move |this, cx| {
            let (hits, no_text) = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.active == Some(id)
                    && this.query == query
                    && this.search_version.load(Ordering::Relaxed) == token
                {
                    this.searching = false;
                    this.results = hits;
                    this.no_text = no_text;
                    if !jump_to_first {
                        let page = this.page();
                        if let Some(index) = this.results.iter().position(|hit| hit.0 == page) {
                            this.result = index;
                            this.search_scroll.scroll_to_item(index);
                        }
                    } else if this.panel == Some(Panel::Search)
                        && !this.grid
                        && this.dialog.is_none()
                        && let Some((page, _, _)) = this.results.first()
                    {
                        this.goto(*page, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn next_result(&mut self, back: bool, cx: &mut Context<Self>) {
        let len = self.results.len();
        if len > 0 {
            self.result = (self.result + if back { len - 1 } else { 1 }) % len;
            self.search_scroll.scroll_to_item(self.result);
            self.goto(self.results[self.result].0, cx);
        }
    }
}
