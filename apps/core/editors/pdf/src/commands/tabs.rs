use super::*;

impl Editor {
    pub(crate) fn set_tab_pinned(
        &mut self,
        tab: OpenDocument,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        if pinned {
            self.workspace.strip.pinned.insert(tab);
        } else {
            self.workspace.strip.pinned.remove(&tab);
        }
        self.workspace.strip.last_layout = None;
        cx.notify();
        if let Some(path) = tab.path(self).map(PathBuf::from)
            && self.prefs.remember_recent
            && self.prefs.recent.contains(&path)
        {
            self.prefs.pinned_tabs.retain(|p| p != &path);
            if pinned {
                self.prefs.pinned_tabs.push(path);
            }
            if let Err(error) = self.prefs.persist() {
                self.message(format!("Couldn’t save tab preference. {error}"), cx);
            }
        }
    }

    pub(crate) fn restore_tab_pin(&mut self, tab: OpenDocument) {
        if self.prefs.remember_recent
            && tab
                .path(self)
                .is_some_and(|path| self.prefs.pinned_tabs.iter().any(|p| p == path))
        {
            self.workspace.strip.pinned.insert(tab);
        }
    }

    pub(crate) fn remember_saved_tab(
        &mut self,
        tab: OpenDocument,
        previous: Option<PathBuf>,
        path: &Path,
    ) {
        // Keep a pin with the document through its first save or a change of name.
        if self.workspace.strip.pinned.contains(&tab) && self.prefs.remember_recent {
            self.prefs
                .pinned_tabs
                .retain(|p| Some(p) != previous.as_ref() && p != path);
            self.prefs.pinned_tabs.push(path.into());
        }
        self.prefs.remember(path);
    }

    pub(crate) fn remove_tab_pin(&mut self, tab: OpenDocument, quit: bool, cx: &mut Context<Self>) {
        if quit {
            self.workspace.strip.pinned.remove(&tab);
        } else if self.workspace.strip.pinned.contains(&tab) {
            self.set_tab_pinned(tab, false, cx);
        }
    }

    pub(crate) fn continue_close(
        &mut self,
        plan: ClosePlan,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match plan {
            ClosePlan::Quit => self.ask_quit(w, cx),
            ClosePlan::Tabs(tabs) => self.close_tabs(tabs, w, cx),
        }
    }

    pub(crate) fn close_tabs(
        &mut self,
        mut tabs: Vec<OpenDocument>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use desktop_shell::workspace::{CloseStep, next_close};
        while let Some(step) = next_close(&mut tabs, |&tab| self.tab_dirty(tab)) {
            match step {
                CloseStep::Close(OpenDocument::Pdf(id)) => self.close_tab(id, false, cx),
                CloseStep::Close(OpenDocument::Word(id)) => self.close_word(id, false, cx),
                CloseStep::Confirm(tab) => {
                    self.activate_document(tab, cx);
                    self.show(Form::Close(ClosePlan::Tabs(tabs)), w, cx);
                    return;
                }
            }
        }
    }

    fn close_tab(&mut self, id: DocId, quit: bool, cx: &mut Context<Self>) {
        let closing = self.pdf_active() == Some(id);
        self.remove_tab_pin(OpenDocument::Pdf(id), quit, cx);
        self.recovery.remove(OpenDocument::Pdf(id));
        self.workspace.primary.session.close(id);
        self.studio_drafts.retain(|(doc, _), _| *doc != id);
        self.workspace.primary.tabs.remove(&id);
        self.tab_previews.remove(id);
        if closing {
            let last_word = self.workspace.secondary.ids().next_back();
            if self.workspace.primary.session.docs().is_empty()
                && let Some(id) = last_word
            {
                self.switch_word(id, cx);
            } else {
                self.switch(
                    self.workspace.primary.session.docs().last().map(|d| d.id),
                    cx,
                );
            }
        }
    }

    pub(super) fn close_after_confirmation(
        &mut self,
        id: DocId,
        quit: bool,
        cx: &mut Context<Self>,
    ) {
        if quit {
            let tab = OpenDocument::Pdf(id);
            let path = tab.path(self).map(Path::to_owned);
            self.workspace.remember_closed(tab, path);
        }
        self.close_tab(id, quit, cx);
    }

    pub(crate) fn restorable_tab_paths(&self) -> Vec<PathBuf> {
        if !self.prefs.remember_recent {
            return Vec::new();
        }
        self.workspace.restorable_paths(
            self.open_document_ids(),
            |tab| tab.path(self),
            |path| self.prefs.recent.iter().any(|recent| recent == path),
        )
    }

    pub(super) fn ask_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self
            .workspace
            .secondary
            .first_unsaved()
            .map(OpenDocument::Word)
            .or_else(|| {
                self.workspace
                    .primary
                    .session
                    .docs()
                    .iter()
                    .find(|doc| doc.dirty)
                    .map(|doc| OpenDocument::Pdf(doc.id))
            });
        let Some(dirty) = dirty else {
            self.flush_reading_history();
            self.remember_open_tabs();
            // Each Office window owns a separate unsaved-changes prompt.
            if cx.windows().len() > 1 {
                window.remove_window();
            } else {
                cx.quit();
            }
            return;
        };
        let tabs = self.open_document_ids().collect::<Vec<_>>();
        self.workspace.begin_quit(tabs);
        self.activate_document(dirty, cx);
        self.show(Form::Close(ClosePlan::Quit), window, cx);
    }
}
