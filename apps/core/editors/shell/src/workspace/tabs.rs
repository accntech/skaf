//! Keep tab order, Home return and interrupted close operations independent of document type.

use crate::documents::DocumentStrip;
use std::{
    hash::Hash,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub enum ClosePlan<Id> {
    Quit,
    Tabs(Vec<Id>),
}

impl<Id> ClosePlan<Id> {
    pub fn map_ids<T>(self, map: impl FnMut(Id) -> T) -> ClosePlan<T> {
        match self {
            Self::Quit => ClosePlan::Quit,
            Self::Tabs(ids) => ClosePlan::Tabs(ids.into_iter().map(map).collect()),
        }
    }
}

pub enum CloseStep<Id> {
    Close(Id),
    Confirm(Id),
}

/// Close from the right and skip tabs that have already closed while waiting
/// for a save. The caller keeps the remaining list with the confirmation sheet.
pub fn next_close<Id>(tabs: &mut Vec<Id>, mut dirty: impl FnMut(&Id) -> Option<bool>) -> Option<CloseStep<Id>> {
    while let Some(tab) = tabs.pop() {
        if let Some(dirty) = dirty(&tab) {
            return Some(if dirty { CloseStep::Confirm(tab) } else { CloseStep::Close(tab) });
        }
    }
    None
}

pub struct TabInfo<Id> {
    pub id: Id,
    pub name: String,
    pub dirty: bool,
    pub pinned: bool,
}

enum Navigation<Id> {
    Home,
    Document(Id),
}

enum Quit<Id> {
    Idle,
    Closing(Vec<QuitTab<Id>>),
}

struct QuitTab<Id> {
    id: Id,
    state: QuitTabState,
}

enum QuitTabState {
    Open,
    Closed(Option<PathBuf>),
}

/// Owns the window's document collections and its single active tab.
pub struct Workspace<Id, Primary = (), Secondary = ()> {
    pub primary: Primary,
    pub secondary: Secondary,
    navigation: Navigation<Id>,
    pub strip: DocumentStrip<Id>,
    home_return: Option<Id>,
    quitting: Quit<Id>,
}

impl<Id, Primary: Default, Secondary: Default> Default for Workspace<Id, Primary, Secondary> {
    fn default() -> Self {
        Self::new(Primary::default(), Secondary::default())
    }
}

impl<Id, Primary, Secondary> Workspace<Id, Primary, Secondary> {
    pub fn new(primary: Primary, secondary: Secondary) -> Self {
        Self { primary, secondary, navigation: Navigation::Home, strip: DocumentStrip::default(), home_return: None, quitting: Quit::Idle }
    }

    pub fn active(&self) -> Option<Id>
    where
        Id: Copy,
    {
        match self.navigation {
            Navigation::Home => None,
            Navigation::Document(tab) => Some(tab),
        }
    }

    pub fn select(&mut self, active: Option<Id>) {
        self.navigation = active.map_or(Navigation::Home, Navigation::Document);
    }
}

impl<Id: Copy + Eq + Hash, Primary, Secondary> Workspace<Id, Primary, Secondary> {
    pub fn order_tabs(&self, tabs: impl IntoIterator<Item = TabInfo<Id>>) -> Vec<TabInfo<Id>> {
        let tabs = tabs.into_iter().map(|mut tab| {
            tab.pinned = self.strip.pinned.contains(&tab.id);
            tab
        });
        let mut tabs = tabs.collect::<Vec<_>>();
        if !self.strip.pinned.is_empty() {
            tabs.sort_by_key(|tab| !tab.pinned);
        }
        tabs
    }

    pub fn leave_for_home(&mut self) {
        if let Navigation::Document(active) = self.navigation {
            self.home_return = Some(active);
        }
    }

    pub fn return_from_home(&self, exists: impl FnOnce(Id) -> bool, fallback: impl FnOnce() -> Option<Id>) -> Option<Id> {
        self.home_return.filter(|id| exists(*id)).or_else(fallback)
    }

    /// Start a quit attempt with the original tab order. Repeated confirmations share it.
    pub fn begin_quit(&mut self, tabs: impl IntoIterator<Item = Id>) {
        if matches!(self.quitting, Quit::Idle) {
            self.quitting = Quit::Closing(tabs.into_iter().map(|id| QuitTab { id, state: QuitTabState::Open }).collect());
        }
    }

    pub fn cancel_quit(&mut self) {
        self.quitting = Quit::Idle;
    }

    /// The on-disk original remains eligible for restoration after a tab that
    /// participates in a quit attempt is saved or discarded.
    pub fn remember_closed(&mut self, id: Id, path: Option<PathBuf>) {
        if let Quit::Closing(tabs) = &mut self.quitting
            && let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id)
        {
            tab.state = QuitTabState::Closed(path);
        }
    }

    pub fn restorable_paths<'a>(
        &self,
        open: impl IntoIterator<Item = Id>,
        path: impl Fn(Id) -> Option<&'a Path>,
        eligible: impl Fn(&Path) -> bool,
    ) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut include = |path: &Path| {
            if eligible(path) && !paths.iter().any(|existing| existing == path) {
                paths.push(path.to_path_buf());
            }
        };
        if let Quit::Closing(tabs) = &self.quitting {
            for tab in tabs {
                let closed_path = match &tab.state {
                    QuitTabState::Open => None,
                    QuitTabState::Closed(path) => path.as_deref(),
                };
                if let Some(path) = path(tab.id).or(closed_path) {
                    include(path);
                }
            }
        }
        for id in open {
            if let Some(path) = path(id) {
                include(path);
            }
        }
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_from_home_prefers_the_last_active_tab_when_it_still_exists() {
        let mut workspace = Workspace::new(vec![4, 8], [12]);
        workspace.select(Some(8));
        workspace.leave_for_home();
        workspace.select(None);
        workspace.leave_for_home();
        assert_eq!(workspace.active(), None);
        assert_eq!(workspace.return_from_home(|id| id == 8, || Some(4)), Some(8));
        assert_eq!(workspace.return_from_home(|_| false, || Some(4)), Some(4));
    }

    #[test]
    fn close_steps_resume_on_the_remaining_tabs_after_confirmation() {
        let mut tabs = vec![1, 2, 3, 4];
        let dirty = |id: &u8| match id {
            1 | 4 => Some(false),
            2 => Some(true),
            _ => None,
        };
        assert!(matches!(next_close(&mut tabs, dirty), Some(CloseStep::Close(4))));
        assert!(matches!(next_close(&mut tabs, dirty), Some(CloseStep::Confirm(2))));
        assert!(matches!(next_close(&mut tabs, dirty), Some(CloseStep::Close(1))));
        assert!(next_close(&mut tabs, dirty).is_none());
    }

    #[test]
    fn quitting_remembers_both_open_and_closed_tabs_once() {
        let mut workspace = Workspace::new((), ());
        workspace.begin_quit([1, 2, 3]);
        workspace.remember_closed(2, Some("second.docx".into()));
        workspace.begin_quit([1, 3]);
        let path = |id| match id {
            1 => Some(Path::new("first.pdf")),
            3 => Some(Path::new("private.docx")),
            _ => None,
        };
        let eligible = |path: &Path| path != Path::new("private.docx");
        assert_eq!(workspace.restorable_paths([1, 3], path, eligible), [PathBuf::from("first.pdf"), PathBuf::from("second.docx")]);
        workspace.cancel_quit();
        assert_eq!(workspace.restorable_paths([1, 3], path, eligible), [PathBuf::from("first.pdf")]);
    }
}
