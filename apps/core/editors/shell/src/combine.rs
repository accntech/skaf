//! File grouping, page order and preview identities for the Combine workspace.
use anyhow::{Result, ensure};
use gpui::SharedString;
use std::path::PathBuf;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreviewSize {
    Thumbnail,
    Detail,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewKey {
    pub source: usize,
    pub page: usize,
    pub size: PreviewSize,
}

impl PreviewKey {
    /// Adjacent targets in navigation order, independent of the currently painted page.
    pub fn neighbors(self, page_count: usize) -> (Option<Self>, Option<Self>) {
        if self.page >= page_count {
            return (None, None);
        }
        let key = |page| Self { page, ..self };
        let previous = self.page.checked_sub(1).map(key);
        let next = self.page.checked_add(1).filter(|&page| page < page_count).map(key);
        (previous, next)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Options {
    pub reduce_size: bool,
    pub skip_unavailable: bool,
}

impl Item {
    pub fn key(&self) -> SharedString {
        match &self.pages {
            Pages::File(pages) => format!("combine-file-{}-{}", self.source, pages.first().copied().unwrap_or(0)),
            Pages::Page(page) => format!("combine-page-{}-{page}", self.source),
        }
        .into()
    }

    pub fn preview(&self) -> Option<PreviewKey> {
        Some(PreviewKey { source: self.source, page: *self.pages.included().first()?, size: PreviewSize::Thumbnail })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pages {
    File(Vec<usize>),
    Page(usize),
}

impl Pages {
    pub fn included(&self) -> &[usize] {
        match self {
            Self::File(pages) => pages,
            Self::Page(page) => std::slice::from_ref(page),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub source: usize,
    pub pages: Pages,
}

impl Item {
    fn is_page_of(&self, source: usize) -> bool {
        self.source == source && matches!(self.pages, Pages::Page(_))
    }
}

enum Toggle {
    Expand,
    Collapse,
}

fn toggle_action(items: &[Item], index: usize) -> Option<Toggle> {
    let item = items.get(index)?;
    match &item.pages {
        Pages::File(pages) => (pages.len() > 1).then_some(Toggle::Expand),
        Pages::Page(_) => [index.checked_sub(1), index.checked_add(1)]
            .into_iter()
            .flatten()
            .filter_map(|i| items.get(i))
            .any(|other| other.is_page_of(item.source))
            .then_some(Toggle::Collapse),
    }
}

pub fn toggle_pages(items: &mut Vec<Item>, index: usize) -> Option<usize> {
    let action = toggle_action(items, index)?;
    let item = &items[index];
    let source = item.source;
    match action {
        Toggle::Expand => {
            let expanded = item.pages.included().iter().map(|&page| Item { source, pages: Pages::Page(page) }).collect::<Vec<_>>();
            items.splice(index..=index, expanded);
            Some(index)
        }
        Toggle::Collapse => {
            let first = (0..index).rev().take_while(|&i| items[i].is_page_of(source)).last().unwrap_or(index);
            let last = (index + 1..items.len()).take_while(|&i| items[i].is_page_of(source)).last().unwrap_or(index);
            let pages = items[first..=last].iter().flat_map(|item| item.pages.included().iter().copied()).collect();
            items.splice(first..=last, [Item { source, pages: Pages::File(pages) }]);
            Some(first)
        }
    }
}

pub fn can_toggle(items: &[Item], index: usize) -> bool {
    toggle_action(items, index).is_some()
}

pub fn folder_files(folders: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for folder in folders {
        let mut files = std::fs::read_dir(&folder)?.collect::<std::io::Result<Vec<_>>>()?;
        files.sort_by_cached_key(|entry| entry.file_name());
        paths.extend(files.into_iter().filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name();
            (path.is_file() && !name.to_string_lossy().starts_with('.')).then_some(path)
        }));
    }
    ensure!(!paths.is_empty(), "The selected folders have no files.");
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::{Item, Pages, toggle_pages};

    #[test]
    fn collapsing_pages_keeps_order_and_only_groups_adjacent_pages_of_the_source() {
        let page = |source, page| Item { source, pages: Pages::Page(page) };
        let mut items = vec![page(0, 3), page(0, 1), page(1, 0), page(0, 2)];
        assert!(super::can_toggle(&items, 1));
        assert!(!super::can_toggle(&items, 2));
        assert_eq!(toggle_pages(&mut items, 1), Some(0));
        assert_eq!(items, [Item { source: 0, pages: Pages::File(vec![3, 1]) }, page(1, 0), page(0, 2),]);
        assert!(super::can_toggle(&items, 0));
        assert_eq!(toggle_pages(&mut items, 0), Some(0));
        assert_eq!(items, [page(0, 3), page(0, 1), page(1, 0), page(0, 2)]);
        assert_eq!(toggle_pages(&mut items, 3), None);
        items.push(Item { source: 0, pages: Pages::File(vec![7]) });
        let original = items.clone();
        for index in [4, 5, usize::MAX] {
            assert!(!super::can_toggle(&items, index));
            assert_eq!(toggle_pages(&mut items, index), None);
            assert_eq!(items, original);
        }
    }

    #[test]
    fn folder_selection_sorts_each_folder_and_skips_hidden_or_nested_entries() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("more");
        assert!(super::folder_files(vec![folder.clone()]).is_err());
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(root.path().join(".hidden"), []).unwrap();
        assert!(super::folder_files(vec![root.path().into()]).is_err());
        let paths = [root.path().join("b"), root.path().join("c"), folder.join("a")];
        for path in paths.iter().rev() {
            std::fs::write(path, []).unwrap();
        }
        assert_eq!(super::folder_files(vec![root.path().into(), folder]).unwrap(), paths);
    }
}
