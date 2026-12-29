//! Coordinate reading history for the active document.
use crate::{Editor, View};
pub(crate) use desktop_shell::reading::{DefaultZoom, Settings};
use gpui::Context;
use std::{path::Path, time::Duration};
impl crate::preferences::Preferences {
    pub(super) fn initial_reading_view(&self, doc: Option<&skaf_pdf_engine::Document>) -> View {
        let Some(doc) = doc else {
            return self.reading.view(None, 0);
        };
        self.reading_view_for_path(doc.path.as_deref().map(Path::new), doc.info.pages.len())
    }

    pub(super) fn reading_view_for_path(&self, path: Option<&Path>, count: usize) -> View {
        let path = path
            .filter(|path| self.remember_recent && self.recent.iter().any(|recent| recent == path));
        self.reading.view(path, count)
    }
}

impl Editor {
    pub(crate) fn record_reading_position(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.remember_recent
            || !(self.prefs.reading.remember_page || self.prefs.reading.remember_zoom)
        {
            return;
        }
        let (path, view) = if let Some(id) = self.active_word() {
            let Some(tab) = self.workspace.secondary.get(id) else {
                return;
            };
            (tab.path(), tab.reading_view())
        } else {
            let Some(id) = self.pdf_active() else { return };
            let Some(view) = self.workspace.primary.tabs.get(&id) else {
                return;
            };
            (
                self.workspace
                    .primary
                    .session
                    .get(id)
                    .and_then(|doc| doc.path.as_deref())
                    .map(Path::new),
                view,
            )
        };
        let Some(path) = path else { return };
        if !self.prefs.recent.iter().any(|recent| recent == path)
            || !self.prefs.reading.record(path, view)
        {
            return;
        }
        self.schedule_profile_save(cx);
    }

    pub(crate) fn schedule_profile_save(&mut self, cx: &mut Context<Self>) {
        if self.reading_history_save.is_some() {
            return;
        }
        self.reading_history_save = Some(cx.spawn(async move |editor, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(550))
                .await;
            let _ = editor.update(cx, |editor, _| editor.flush_reading_history());
        }));
    }

    pub(super) fn flush_reading_history(&mut self) {
        if self.reading_history_save.take().is_some()
            && let Err(error) = self.prefs.persist()
        {
            eprintln!("Could not save window settings. {error}");
        }
    }
}
