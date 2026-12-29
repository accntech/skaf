//! Per-document reading state. The editor owns the active ID and the live session.

mod tabs;
pub use tabs::{ClosePlan, CloseStep, TabInfo, Workspace, next_close};

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zoom {
    #[default]
    Fit,
    Width,
    Scale(f32),
}

#[derive(Default)]
pub struct View {
    pub page: usize,
    pub zoom: Zoom,
    pub continuous: bool,
    pub print_range: Option<String>,
    pub collapsed_groups: std::collections::HashSet<&'static str>,
}

impl View {
    /// Only real page changes should write reading history.
    pub fn select(&mut self, page: usize) -> bool {
        std::mem::replace(&mut self.page, page) != page
    }
}

pub struct Tabs<DocId> {
    views: HashMap<DocId, View>,
}

impl<DocId> Default for Tabs<DocId> {
    fn default() -> Self {
        Self { views: HashMap::new() }
    }
}

impl<DocId: std::hash::Hash + Eq> Tabs<DocId> {
    pub fn open(&mut self, id: DocId, initial: impl FnOnce() -> View) {
        self.views.entry(id).or_insert_with(initial);
    }

    pub fn remove(&mut self, id: &DocId) {
        self.views.remove(id);
    }

    pub fn get(&self, id: &DocId) -> Option<&View> {
        self.views.get(id)
    }

    pub fn get_mut(&mut self, id: &DocId) -> Option<&mut View> {
        self.views.get_mut(id)
    }

    pub fn view_mut(&mut self, id: DocId) -> &mut View {
        self.views.entry(id).or_default()
    }

    pub fn page(&self, active: Option<DocId>) -> usize {
        active.and_then(|id| self.get(&id)).map_or(0, |view| view.page)
    }

    pub fn destination(&self, active: Option<DocId>, requested: usize, count: usize, jumping: bool) -> Option<usize> {
        let page = requested.min(count.saturating_sub(1));
        // Holding an arrow at the edge must not restart the last page turn.
        (!jumping || page != self.page(active)).then_some(page)
    }

    pub fn can_restore_preview(&self, id: DocId, page: usize, revision: u64, current: u64) -> bool {
        revision == current && self.get(&id).is_some_and(|view| view.page == page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Clone, Copy, Hash, Eq, PartialEq)]
    struct DocId(u64);

    #[test]
    fn switching_tabs_preserves_positions_and_only_reuses_current_pixels() {
        let mut tabs = Tabs::default();
        let (a, b) = (DocId(1), DocId(2));
        tabs.open(a, || View { page: 3, print_range: Some("2-4".into()), ..Default::default() });
        tabs.open(b, View::default);
        assert!(tabs.view_mut(b).select(1));
        assert!(!tabs.view_mut(b).select(1));
        tabs.open(a, || panic!("restored an already open tab"));
        assert_eq!(tabs.page(Some(a)), 3);
        assert_eq!(tabs.page(Some(b)), 1);
        assert_eq!(tabs.get(&a).unwrap().print_range.as_deref(), Some("2-4"));
        assert!(tabs.can_restore_preview(a, 3, 7, 7));
        assert!(!tabs.can_restore_preview(a, 3, 6, 7));
        assert!(!tabs.can_restore_preview(a, 1, 7, 7));
        tabs.remove(&a);
        assert!(!tabs.can_restore_preview(a, 3, 7, 7));
        assert_eq!(tabs.page(None), 0);
    }

    #[test]
    fn navigation_clamps_after_deletion_and_ignores_repeated_jumps() {
        let mut tabs = Tabs::default();
        let id = DocId(1);
        tabs.view_mut(id).select(3);
        assert_eq!(tabs.destination(Some(id), 9, 4, true), None);
        assert_eq!(tabs.destination(Some(id), 9, 3, true), Some(2));
        assert_eq!(tabs.destination(None, 9, 0, false), Some(0));
    }
}
