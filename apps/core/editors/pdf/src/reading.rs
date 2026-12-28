//! Default reader layout and local reading history.
use crate::{Editor, View, Zoom};
use gpui::Context;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DefaultZoom {
    #[default]
    FitPage,
    FitWidth,
    ActualSize,
}

impl From<DefaultZoom> for Zoom {
    fn from(zoom: DefaultZoom) -> Self {
        match zoom {
            DefaultZoom::FitPage => Self::Fit,
            DefaultZoom::FitWidth => Self::Width,
            DefaultZoom::ActualSize => Self::Scale(1.),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Position {
    page: Option<usize>,
    zoom: Option<Zoom>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub continuous: bool,
    pub zoom: DefaultZoom,
    pub remember_page: bool,
    pub remember_zoom: bool,
    pub show_sidebar: bool,
    pub show_tools: bool,
    pub auto_hide_page_toolbar: bool,
    pub always_show_focus_toolbar: bool,
    history: BTreeMap<PathBuf, Position>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            continuous: true,
            zoom: DefaultZoom::FitPage,
            remember_page: false,
            remember_zoom: false,
            show_sidebar: true,
            show_tools: true,
            auto_hide_page_toolbar: false,
            always_show_focus_toolbar: false,
            history: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    pub fn prune_history(&mut self, recent: &[PathBuf]) {
        self.history.retain(|path, position| {
            if !self.remember_page {
                position.page = None;
            }
            if !self.remember_zoom {
                position.zoom = None;
            }
            recent.contains(path) && *position != Position::default()
        });
    }

    fn view(&self, path: Option<&Path>, count: usize) -> View {
        let position = path
            .and_then(|path| self.history.get(path))
            .copied()
            .unwrap_or_default();
        let page = if self.remember_page {
            position
                .page
                .unwrap_or_default()
                .min(count.saturating_sub(1))
        } else {
            0
        };
        let remembered_zoom = if self.remember_zoom {
            position.zoom
        } else {
            None
        };
        let zoom = remembered_zoom
            .filter(|z| !matches!(z, Zoom::Scale(scale) if !(0.12..=6.).contains(scale)))
            .unwrap_or_else(|| self.zoom.into());
        View {
            page,
            zoom,
            continuous: self.continuous,
            ..View::default()
        }
    }

    fn record(&mut self, path: &Path, view: &View) -> bool {
        let position = Position {
            page: self.remember_page.then_some(view.page),
            zoom: self.remember_zoom.then_some(view.zoom),
        };
        if position == Position::default() || self.history.get(path) == Some(&position) {
            return false;
        }
        self.history.insert(path.to_path_buf(), position);
        true
    }
}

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
        let (path, view) = if let Some(id) = self.words.active {
            let Some(tab) = self.words.tabs.get(&id) else {
                return;
            };
            (tab.storage.path(), &tab.view)
        } else {
            let Some(id) = self.active else { return };
            let Some(view) = self.tabs.get(&id) else {
                return;
            };
            (
                self.session
                    .get(id)
                    .and_then(|doc| doc.path.as_deref())
                    .map(Path::new),
                view,
            )
        };
        let Some(path) = path else { return };
        if !self.prefs.recent.iter().any(|recent| recent == path)
            || !self.prefs.reading.record(path, view)
            || self.reading_history_save.is_some()
        {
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
            eprintln!("Could not save reading history. {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DefaultZoom, Settings, View, Zoom};
    use std::path::Path;

    #[test]
    fn continuous_scrolling_is_the_default_unless_single_page_is_saved() {
        let missing: Settings = serde_json::from_str("{}").unwrap();
        let single: Settings = serde_json::from_str(r#"{"continuous":false}"#).unwrap();
        assert!(missing.view(None, 3).continuous);
        assert!(!single.view(None, 3).continuous);
    }

    #[test]
    fn reading_defaults_and_remembered_values_are_independent() {
        let path = Path::new("/documents/notes.pdf");
        let mut settings = Settings {
            continuous: true,
            zoom: DefaultZoom::FitWidth,
            remember_page: true,
            ..Default::default()
        };
        let old_view = View {
            page: 5,
            zoom: Zoom::Scale(2.),
            continuous: false,
            ..View::default()
        };
        assert!(settings.record(path, &old_view));
        let restored = settings.view(Some(path), 3);
        assert_eq!(restored.page, 2);
        assert_eq!(restored.zoom, Zoom::Width);
        assert!(restored.continuous);

        settings.remember_page = false;
        settings.remember_zoom = true;
        assert!(settings.record(path, &old_view));
        let serialized = serde_json::to_string(&settings).unwrap();
        let mut settings: Settings = serde_json::from_str(&serialized).unwrap();
        let restored = settings.view(Some(path), 6);
        assert_eq!(restored.page, 0);
        assert_eq!(restored.zoom, Zoom::Scale(2.));
        settings.prune_history(&[]);
        assert_eq!(settings.view(Some(path), 6).zoom, Zoom::Width);
    }
}
