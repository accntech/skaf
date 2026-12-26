//! Per-database fallback lookups. A system file has a compact Unicode
//! coverage map. Search results are valid only for their database generation.
use super::face::{FALLBACK_FAMILY, FontFace};
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Weak},
};

pub(super) const BALLOT_BOXES: [char; 3] = ['☐', '☑', '☒'];
pub(super) const RUN_FALLBACK_CACHE_CHARS: usize = 1024 * 1024;
pub(super) type DiagramFallbackCache = SearchCache<(Vec<char>, u32, bool)>;
pub(super) type RunFallbackCache = SearchCache<(Vec<char>, u32, bool, bool)>;
pub(super) type FallbackCache = SearchCache<(char, u32)>;

pub(super) struct SearchCache<Key> {
    pub(super) map: HashMap<Key, Option<Weak<FontFace>>>,
    pub(super) chars: usize,
    pub(super) generation: u64,
    pub(super) faces: usize,
}

impl<Key> Default for SearchCache<Key> {
    fn default() -> Self {
        Self { map: HashMap::default(), chars: 0, generation: 0, faces: 0 }
    }
}

impl<Key: Hash + Eq> SearchCache<Key> {
    fn current(&self, (count, version): (usize, u64)) -> bool {
        version == self.generation && count == self.faces
    }

    pub(super) fn get(&self, key: &Key, state: (usize, u64)) -> Option<Option<Arc<FontFace>>> {
        if !self.current(state) {
            return None;
        }
        match self.map.get(key)? {
            Some(face) => Some(Some(face.upgrade()?)),
            None => Some(None),
        }
    }

    pub(super) fn remember(&mut self, key: Key, face: &Option<Arc<FontFace>>, state: (usize, u64), cost: usize) {
        if cost > RUN_FALLBACK_CACHE_CHARS {
            return;
        }
        if self.current(state) {
            // Two readers can finish the same search before either publishes.
            // Replacing an answer does not add another copy of its key.
            if let Some(slot) = self.map.get_mut(&key) {
                *slot = face.as_ref().map(Arc::downgrade);
                return;
            }
        }
        let limit = match cost {
            0 => 20_000,
            _ => 4096,
        };
        if !self.current(state) || self.chars > RUN_FALLBACK_CACHE_CHARS - cost || self.map.len() >= limit {
            self.map.clear();
            self.chars = 0;
            self.faces = state.0;
            self.generation = state.1;
        }
        self.map.insert(key, face.as_ref().map(Arc::downgrade));
        self.chars += cost;
    }

    pub(super) fn expire_before(&mut self, generation: u64) {
        if self.generation < generation {
            // Reset the allocation once. A late invalidation must not evict a
            // result already computed and published for the new font set.
            *self = Self { generation, ..Self::default() };
        }
    }
}

pub(super) fn arabic_block(letter: char) -> bool {
    matches!(letter,'\u{600}'..='\u{6ff}'|'\u{750}'..='\u{77f}'|'\u{8a0}'..='\u{8ff}'|'\u{fb50}'..='\u{fdff}'|'\u{fe70}'..='\u{feff}')
}

// Platform-specific preferences share the same script choices, but the
// order of text, UI and generic families affects existing document layout.
pub(super) fn rtl_families() -> impl Iterator<Item = &'static str> {
    let start: &[&str] = if cfg!(windows) {
        &["Vazirmatn"]
    } else if cfg!(target_os = "macos") {
        &["Helvetica", "Vazirmatn"]
    } else {
        &[]
    };
    let middle: &[&str] = if cfg!(windows) { &["Noto Sans Arabic UI", "Sahel", "Shabnam", "Samim"] } else { &[] };
    let end: &[&str] = if cfg!(windows) {
        &["David", "Miriam", "Segoe UI", "Tahoma", "Arial"]
    } else if cfg!(target_os = "macos") {
        &["Geeza Pro", "SF Arabic", "Arial", "Tahoma"]
    } else {
        &["Vazirmatn", "Segoe UI", "Arial", "Tahoma"]
    };
    start
        .iter()
        .copied()
        .chain(["Noto Naskh Arabic", "Noto Sans Arabic"])
        .chain(middle.iter().copied())
        .chain(["Noto Sans Hebrew"])
        .chain(end.iter().copied())
        .chain(["DejaVu Sans"])
}

type Priority = (usize, (bool, usize), bool, bool, bool, i32);

pub(super) fn face_priority(face: &FontFace, rtl: bool, emoji: Option<char>, complex: Option<char>, prefer_serif: Option<bool>) -> Priority {
    let family = face.family.as_str();
    let rank = |ch| crate::fallback_rank(ch, family);
    let script_rank = match (rtl, emoji) {
        (true, _) => rtl_families().take_while(|candidate| !family.eq_ignore_ascii_case(candidate)).count(),
        (false, Some(icon)) => rank(icon),
        _ => 0,
    };
    let typography = complex.map(|sample| (!face.has_layout_tables(), rank(sample))).unwrap_or_default();
    let wrong_style = prefer_serif.is_some_and(|wanted| wanted != face.is_serif());
    let substitute = !family.eq_ignore_ascii_case(FALLBACK_FAMILY);
    (script_rank, typography, wrong_style, substitute, face.italic, (400. - face.weight).abs() as i32)
}

pub(super) fn fallback_order(set: &[Arc<FontFace>], skip: u32, rtl: bool, script: Option<char>) -> Vec<&Arc<FontFace>> {
    let mut order = Vec::with_capacity(set.len());
    order.extend(set.iter().filter(|item| item.id != skip));
    // Resolve expensive script and layout preferences once per candidate.
    order.sort_by_cached_key(|font| face_priority(font, rtl, None, script, None));
    order
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use system::*;

#[cfg(not(target_arch = "wasm32"))]
mod system {
    use super::super::{
        MetadataProvider,
        names::{TableReader, mini_font, open_regular_font},
    };
    use std::{
        collections::HashSet,
        io::Read,
        path::{Path, PathBuf},
        time::SystemTime,
    };

    pub(in crate::fontdb) const SYS_MISSES_MAX: usize = 1 << 16;
    pub(in crate::fontdb) const SYS_FALLBACK_MAX_FILE: u64 = 40 * 1024 * 1024;

    #[derive(Default)]
    pub(in crate::fontdb) struct SysFallback {
        pub tried: HashSet<&'static str>,
        pub misses: HashSet<char>,
        // Reset together with the other catalog-derived state on every refresh.
        pub families: HashSet<String>,
        pub enabled: bool,
    }

    type Stamp = (u64, SystemTime);
    type Interval = (u32, u32);

    pub(in crate::fontdb) fn file_stamp(name: &Path) -> Option<Stamp> {
        let details = name.metadata().ok()?;
        if !details.is_file() {
            return None;
        }
        Some((details.len(), details.modified().ok()?))
    }

    pub(in crate::fontdb) fn read_fallback_file(name: &Path) -> Option<Vec<u8>> {
        let (source, size) = open_regular_font(name)?;
        if size > SYS_FALLBACK_MAX_FILE {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(usize::try_from(size).ok()?).ok()?;
        // Enforce the byte limit on the open file even when its size changes.
        let mut stream = source.take(SYS_FALLBACK_MAX_FILE);
        stream.read_to_end(&mut data).ok()?;
        if stream.limit() == 0 && stream.into_inner().read(&mut [0u8]).ok()? != 0 {
            return None;
        }
        Some(data)
    }

    #[derive(Default)]
    pub(in crate::fontdb) struct CoverageIndex {
        pub files: Vec<IndexedFile>,
        pub loaded: HashSet<PathBuf>,
        pub reads: usize,
        pub generation: Option<u32>,
    }

    pub(in crate::fontdb) struct IndexedFile {
        pub path: PathBuf,
        pub used: bool,
        pub stamp: Option<Stamp>,
        pub ranges: Option<Box<[Interval]>>,
    }

    impl CoverageIndex {
        pub fn record_loaded(&mut self, paths: Vec<std::path::PathBuf>) {
            for path in paths {
                if let Ok(slot) = self.files.binary_search_by(|entry| entry.path.cmp(&path)) {
                    self.files[slot].used = true;
                }
                self.loaded.insert(path);
            }
        }

        pub fn file_holds(&mut self, file: &Path, cp: u32) -> bool {
            let index = self.files.partition_point(|item| item.path.as_path() < file);
            let Some(item) = self.files.get_mut(index).filter(|item| item.path == file) else { return false };
            ranges_hold(item.ranges(&mut self.reads), cp)
        }
    }

    impl IndexedFile {
        pub fn ranges(&mut self, counter: &mut usize) -> &[Interval] {
            if self.ranges.is_none() {
                *counter = counter.saturating_add(1);
                self.stamp = file_stamp(&self.path);
                self.ranges = Some(file_coverage(&self.path));
            }
            self.ranges.as_deref().unwrap_or_default()
        }
    }

    pub(in crate::fontdb) fn ranges_hold(segments: &[Interval], code: u32) -> bool {
        let at = segments.partition_point(|&(_, last)| last < code);
        segments.get(at).is_some_and(|&(first, _)| first <= code)
    }

    #[derive(Default)]
    pub(in crate::fontdb) struct Coverage {
        spans: Vec<Interval>,
        unsorted: bool,
        count: usize,
    }

    impl Coverage {
        pub const MAX_RANGES: usize = 131_072;
        pub const MAX_MAPPINGS: usize = 4 * 0x110000;

        fn compact(&mut self) {
            if !self.unsorted {
                return;
            }
            self.spans.sort_unstable_by_key(|span| span.0);
            self.spans.dedup_by(|later, prior| {
                if later.0.saturating_sub(prior.1) > 1 {
                    return false;
                }
                prior.1 = prior.1.max(later.1);
                true
            });
            self.unsorted = false;
        }

        pub fn push(&mut self, point: u32) -> bool {
            if self.count == Self::MAX_MAPPINGS {
                return false;
            }
            self.count += 1;
            if let Some(last) = self.spans.last_mut()
                && last.0 <= point
                && point.saturating_sub(last.1) <= 1
            {
                last.1 = point.max(last.1);
                return true;
            }
            if self.spans.len() >= Self::MAX_RANGES {
                self.compact();
                // Amortize a sort over at least a quarter of the range budget.
                if Self::MAX_RANGES - self.spans.len() < Self::MAX_RANGES / 4 {
                    return false;
                }
            }
            self.unsorted |= self.spans.last().is_some_and(|last| point.saturating_sub(last.1) <= 1);
            self.spans.push((point, point));
            true
        }

        pub fn add(&mut self, font: &skrifa::FontRef<'_>) -> bool {
            for (point, _) in font.charmap().mappings() {
                if !self.push(point) {
                    return false;
                }
            }
            true
        }

        pub fn finish(mut self) -> Box<[Interval]> {
            if self.spans.is_empty() {
                return Box::default();
            }
            self.compact();
            self.spans.into()
        }
    }

    pub(in crate::fontdb) fn file_coverage(path: &Path) -> Box<[Interval]> {
        let Some(mut tables) = TableReader::open(path) else { return Box::default() };
        let mut visited = HashSet::new();
        let mut index = Coverage::default();
        for face in 0..tables.len() {
            let Some(key) = tables.locate(face, b"cmap") else { continue };
            if !visited.insert(key) {
                continue;
            }
            let Some(bytes) = tables.read(key, 16 * 1024 * 1024) else { continue };
            let data = mini_font(&[(*b"cmap", bytes)]);
            if let Ok(map) = skrifa::FontRef::new(&data)
                && !index.add(&map)
            {
                break;
            }
        }
        index.finish()
    }

    #[cfg(test)]
    #[test]
    fn out_of_order_duplicates_merge_without_wrapping_at_u32_max() {
        let mut index = Coverage::default();
        for value in [7, 9, 8, 7, 8, u32::MAX, 0, 7, 1] {
            assert!(index.push(value));
        }
        let table = index.finish();
        assert_eq!(&*table, &[(0, 1), (7, 9), (u32::MAX, u32::MAX)]);
        assert!(!ranges_hold(&table, 10));
        assert!(ranges_hold(&table, u32::MAX));
    }
}

#[test]
fn publishing_one_entry_twice_charges_it_once() {
    let mut cache = SearchCache::<u32>::default();
    for _ in 0..2 {
        cache.remember(7, &None, (9, 1), 11)
    }
    assert_eq!(cache.chars, 11);
    assert!(cache.get(&7, (9, 1)).unwrap().is_none());
    cache.remember(8, &None, (9, 2), 5);
    assert!(cache.get(&7, (9, 2)).is_none());
    assert_eq!(cache.chars, 5);
}

#[test]
fn delayed_expiration_preserves_replacement_version_and_does_not_keep_removed_face_alive() {
    let db = super::FontDb::test_fonts();
    let font = db.face(FALLBACK_FAMILY, "Regular");
    let mut cache = SearchCache::default();
    let selected = Some(font.clone());
    cache.remember('A', &selected, (9, 2), 0);
    cache.expire_before(2);
    assert!(cache.get(&'A', (9, 2)).flatten().is_some());
    drop(db);
    drop(font);
    drop(selected);
    assert!(cache.get(&'A', (9, 2)).is_none());
    cache.expire_before(3);
    assert!(cache.map.is_empty());
}
