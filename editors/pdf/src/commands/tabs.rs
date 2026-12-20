use super::*;

impl Editor {
    pub(crate) fn set_tab_pinned(
        &mut self,
        tab: OpenDocument,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        if pinned {
            self.document_strip.pinned.insert(tab);
        } else {
            self.document_strip.pinned.remove(&tab);
        }
        self.document_strip.last_layout = None;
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
            self.document_strip.pinned.insert(tab);
        }
    }

    pub(crate) fn remember_saved_tab(
        &mut self,
        tab: OpenDocument,
        previous: Option<PathBuf>,
        path: &Path,
    ) {
        // Keep a pin with the document through its first save or a change of name.
        if self.document_strip.pinned.contains(&tab) && self.prefs.remember_recent {
            self.prefs
                .pinned_tabs
                .retain(|p| Some(p) != previous.as_ref() && p != path);
            self.prefs.pinned_tabs.push(path.into());
        }
        self.prefs.remember(path);
    }

    pub(crate) fn remove_tab_pin(&mut self, tab: OpenDocument, quit: bool, cx: &mut Context<Self>) {
        if quit {
            self.document_strip.pinned.remove(&tab);
        } else if self.document_strip.pinned.contains(&tab) {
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
        // Close from the right, stopping at each document that needs a decision.
        while let Some(tab) = tabs.pop() {
            match tab {
                OpenDocument::Pdf(id) => {
                    let Some(doc) = self.session.get(id) else {
                        continue;
                    };
                    if !doc.dirty {
                        self.close_tab(id, false, cx);
                        continue;
                    }
                    self.switch(Some(id), cx);
                }
                OpenDocument::Word(id) => {
                    let Some(word) = self.words.tabs.get(&id) else {
                        continue;
                    };
                    if !word.session.dirty {
                        self.close_word(id, false, cx);
                        continue;
                    }
                    self.switch_word(id, cx);
                }
            }
            self.show(Form::Close(ClosePlan::Tabs(tabs)), w, cx);
            break;
        }
    }

    fn close_tab(&mut self, id: DocId, quit: bool, cx: &mut Context<Self>) {
        let closing = self.active == Some(id);
        self.remove_tab_pin(OpenDocument::Pdf(id), quit, cx);
        self.recovery.remove(id);
        self.session.close(id);
        self.studio_drafts.retain(|(doc, _), _| *doc != id);
        self.tabs.remove(&id);
        self.tab_previews.remove(id);
        if closing {
            if self.session.docs().is_empty()
                && let Some(id) = self.words.tabs.keys().next_back().copied()
            {
                self.switch_word(id, cx);
            } else {
                self.switch(self.session.docs().last().map(|d| d.id), cx);
            }
        }
    }

    pub(super) fn close_after_confirmation(
        &mut self,
        id: DocId,
        quit: bool,
        cx: &mut Context<Self>,
    ) {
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
        self.close_tab(id, quit, cx);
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
        for path in self
            .words
            .tabs
            .values()
            .filter_map(|t| t.storage.path())
            .chain(self.words.restored.iter().map(PathBuf::as_path))
        {
            include(path);
        }
        paths
    }

    pub(super) fn ask_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((&id, _)) = self.words.tabs.iter().find(|(_, t)| t.session.dirty) {
            self.switch_word(id, cx);
            self.show(Form::Close(ClosePlan::Quit), window, cx);
            return;
        }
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
        self.show(Form::Close(ClosePlan::Quit), window, cx);
    }
}
