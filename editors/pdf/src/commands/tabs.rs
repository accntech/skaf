use super::*;

impl Editor {
    pub(super) fn request_close_tab(
        &mut self,
        id: DocId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.get(id).is_some_and(|d| d.dirty) {
            self.switch(Some(id), cx);
            self.ask_close(false, window, cx);
        } else {
            self.close_tab(id, cx);
        }
    }
}

impl Editor {
    fn close_tab(&mut self, id: DocId, cx: &mut Context<Self>) {
        let closing = self.active == Some(id);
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

    pub fn ask_close(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if quit {
            if let Some((&id, _)) = self.words.tabs.iter().find(|(_, t)| t.session.dirty) {
                self.switch_word(id, cx);
                self.show(Form::Close(true), window, cx);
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
        }
        self.show(Form::Close(quit), window, cx);
    }
}
