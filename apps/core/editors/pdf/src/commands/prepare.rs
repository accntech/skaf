use super::*;
use drafts::{CommentAction, Intent};

impl Editor {
    pub(super) fn prepare_command(
        &mut self,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<(Command, bool)>> {
        use Command::*;
        if let Alignment(change) = cmd {
            let supported = if self.word().is_some() {
                !matches!(change, alignment::Change::SnapPage)
            } else {
                self.doc().is_some() && !self.grid
            };
            if self.dialog.is_none() && !self.combine_open() && supported {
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
            && !matches!(cmd, Dismiss | Accept | Discard | Quit | StepStampPreview(_))
        {
            return Ok(None);
        }
        let width = f32::from(window.viewport_size().width);
        let compact = crate::ui::compact_workspace(width);
        if compact
            && (!self.grid || crate::ui::compact_organizer(width))
            && matches!(cmd, ToggleLeft)
            && !self.combine_open()
        {
            self.leave_focus_mode();
            self.compact_navigation_open = !self.compact_navigation_open;
            if self.grid || !desktop_shell::sidebar::below_page(window) {
                self.compact_inspector_open = false;
            }
            if self.compact_navigation_open && !self.grid {
                self.reveal_page(self.page());
            } else if !self.compact_navigation_open {
                window.focus(&self.focus, cx);
            }
            return Ok(None);
        }
        if self.combine_open() {
            match &cmd {
                Home
                | Switch(_)
                | SwitchOffice(_)
                | Word(_)
                | New(_)
                | Recent(_)
                | Close(_)
                | CloseTabs(_)
                | SaveTabAs(_)
                | OpenPaths(_)
                | Pick(crate::Pick::Open | crate::Pick::OpenFormat(_)) => {
                    self.close_combine(cx);
                }
                Dismiss if self.dialog.is_none() => {
                    self.combine_escape(window, cx);
                    return Ok(None);
                }
                SwitchTheme
                | SetTheme(_)
                | Fullscreen
                | Quit
                | Pick(crate::Pick::Combine)
                | Ask(Form::NewFile | Form::Commands | Form::Settings(_)) => {}
                Dismiss | Accept | Discard if self.dialog.is_some() => {}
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
        let policy = drafts::policy(match &cmd {
            Fit | Width | Actual | Zoom(_) | ZoomTo(_) | SwitchTheme | SetTheme(_) | Fullscreen => {
                Intent::View
            }
            Undo | Redo => Intent::History,
            Copy | SelectAll => Intent::Clipboard,
            SetContentLock(_) => Intent::Lock,
            Accept => Intent::Accept,
            Dismiss => Intent::Dismiss,
            _ => Intent::Other,
        });
        if self.comment.is_some() {
            match policy.comment {
                CommentAction::Cancel => {
                    self.cancel_comment(window, cx);
                    self.open_next(window, cx);
                    return None;
                }
                CommentAction::Accept => {
                    if self.finish_comment(window, cx) {
                        self.open_next(window, cx);
                    }
                    return None;
                }
                CommentAction::Consume => return None,
                CommentAction::Finish if !self.finish_comment(window, cx) => return None,
                CommentAction::Finish | CommentAction::Keep => (),
            }
        }
        if self.content.is_editing() && matches!(cmd, Mode(tool) if tool == self.tool) {
            self.content.cancel_pending_command();
            return None;
        }
        if policy.finish_content
            && self.content.is_editing()
            && !self.clean_text_format(cx)
            && !self.clean_picture_selection()
            && !self.finish_content_for_command(&mut cmd, window, cx)
        {
            return None;
        }
        // A synchronous commit may have turned an edit into a clean selection.
        if policy.clear_selection && (self.clean_text_format(cx) || self.clean_picture_selection())
        {
            self.content.clear();
        }
        Some(cmd)
    }

    pub(super) fn focus_for_command(
        &self,
        cmd: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use Command::*;
        if self.active_office().is_some()
            && matches!(
                cmd,
                Undo | Redo | Search | Zoom(_) | ZoomTo(_) | Actual | ToggleFocusMode | Sheet(_)
            )
        {
            return;
        }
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
                    | New(_)
                    | StepStampPreview(_)
            )
        {
            window.focus(&self.focus, cx);
        }
    }
}
