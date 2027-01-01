use std::collections::HashSet;
use std::sync::PoisonError;

use super::face::{FontBytes, FontFace};
#[cfg(not(target_arch = "wasm32"))]
use super::names::{CatalogEntry, file_face_names, open_regular_font};
use super::names::{MAX_FAMILY_NAME, MAX_FILE_FACES, enumerate_faces};
use super::{Arc, FontDb};
#[cfg(not(target_arch = "wasm32"))]
use super::{HashMap, Ordering};

pub(super) struct FamilySetMemo {
    pub(super) key: (u64, usize, u32),
    pub(super) set: Arc<HashSet<String>>,
}

pub(super) fn display_order(mut names: Vec<String>) -> Vec<String> {
    names.sort_by_cached_key(|name| name.to_lowercase());
    names.dedup_by(|next, previous| next.eq_ignore_ascii_case(previous));
    names
}

pub(super) fn decode_faces(bytes: Vec<u8>, display_name: Option<&str>) -> impl Iterator<Item = Arc<FontFace>> + use<> {
    let data = Arc::new(bytes);
    let display_name: Option<String> = display_name.map(|name| name.trim().chars().take(MAX_FAMILY_NAME).collect());
    enumerate_faces(&data, MAX_FILE_FACES).into_iter().filter_map(move |record| {
        let mut face = record.open(FontBytes::Owned(Arc::clone(&data)))?;
        if let Some(alias) = display_name.as_deref()
            && !alias.is_empty()
            && !face.named(alias)
            && !face.local_names.iter().any(|entry| entry.name.eq_ignore_ascii_case(alias))
        {
            face.family = alias.to_owned();
            face.legacy_family = alias.to_owned();
        }
        Some(Arc::new(face))
    })
}

pub(super) fn loaded_names(face: &FontFace) -> impl Iterator<Item = &str> {
    [&face.family, &face.legacy_family]
        .into_iter()
        .map(String::as_str)
        .chain(face.full_name.as_deref())
        .chain(face.postscript.as_deref())
        .chain(face.local_names.iter().map(|name| name.name.as_str()))
}

#[cfg(not(target_arch = "wasm32"))]
impl CatalogEntry {
    pub(super) fn aliases(&self) -> impl Iterator<Item = &str> {
        [&self.family, &self.legacy].into_iter().map(String::as_str).chain(self.full_name.as_deref()).chain(self.postscript.as_deref())
    }
}

#[derive(Default)]
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct NativeCatalog {
    entries: Vec<CatalogEntry>,
    aliases: HashMap<String, Vec<usize>>,
    families: Vec<Vec<usize>>,
    by_path: HashMap<std::path::PathBuf, usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeCatalog {
    fn collect(entries: Vec<CatalogEntry>) -> Self {
        let mut family_ids = HashMap::new();
        let mut result = Self { entries, ..Default::default() };
        for (index, entry) in result.entries.iter().enumerate() {
            let next = result.families.len();
            let family = *family_ids.entry(entry.family.to_ascii_lowercase()).or_insert(next);
            if family == next {
                result.families.push(Vec::new());
            }
            result.families[family].push(index);
            for alias in entry.aliases() {
                result.aliases.entry(alias.to_ascii_lowercase()).or_default().push(family);
            }
            result.by_path.entry(entry.path.clone()).or_insert(index);
        }
        for groups in result.aliases.values_mut() {
            groups.sort_unstable();
            groups.dedup();
        }
        result
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &CatalogEntry> {
        self.entries.iter()
    }

    pub(super) fn first_at(&self, path: &std::path::Path) -> Option<&CatalogEntry> {
        self.by_path.get(path).map(|&index| &self.entries[index])
    }

    pub(super) fn source_paths(&self) -> Vec<std::path::PathBuf> {
        let mut paths: Vec<_> = self.by_path.keys().cloned().collect();
        paths.sort_unstable();
        paths
    }

    /// Search only the families referenced by this alias. Entries in a
    /// collection can advertise the same alias under more than one style.
    pub(super) fn candidates(&self, name: &str) -> impl Iterator<Item = &CatalogEntry> {
        let folded = name.to_ascii_lowercase();
        self.aliases.get(&folded).into_iter().flatten().flat_map(|&group| &self.families[group]).map(|&i| &self.entries[i])
    }

    fn family_paths(&self, name: &str) -> Vec<std::path::PathBuf> {
        let mut paths: Vec<_> = self.candidates(name).map(|face| &face.path).collect();
        paths.sort_unstable();
        paths.dedup();
        paths.into_iter().cloned().collect()
    }
}

impl FontDb {
    pub(super) fn parse_files(files: Vec<(Vec<u8>, Option<String>)>) -> Vec<Arc<FontFace>> {
        files.into_iter().flat_map(|(bytes, name)| decode_faces(bytes, name.as_deref())).collect()
    }

    /// Register faces found in a font file. Duplicate family and style pairs count once.
    pub fn add_font(&self, bytes: Vec<u8>) -> usize {
        self.publish_faces(decode_faces(bytes, None).collect(), false)
    }

    /// Decode outside the writer lock, then publish all resulting faces in one batch.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn add_fonts(&self, files: Vec<(Vec<u8>, Option<String>)>) -> usize {
        self.publish_faces(Self::parse_files(files), false)
    }

    pub(super) fn publish_faces(&self, decoded: Vec<Arc<FontFace>>, notify_documents: bool) -> usize {
        if decoded.is_empty() {
            return 0;
        }
        let mut faces = self.faces.write().unwrap_or_else(PoisonError::into_inner);
        let key = |face: &FontFace| (face.family.to_ascii_lowercase(), face.style.to_ascii_lowercase());
        let mut present: HashSet<_> = faces.iter().map(|face| key(face)).collect();
        let before = faces.len();
        faces.extend(decoded.into_iter().filter(|face| present.insert(key(face))));
        let added = faces.len() - before;
        let revision = (notify_documents && added != 0).then(|| self.mark_registry_change());
        drop(faces);
        if let Some(revision) = revision {
            self.expire_fallbacks(revision);
        }
        added
    }

    // The caller that built the initial index can reuse its count.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn initialize_catalog(&self) -> Option<usize> {
        let mut initialized = None;
        self.cataloged.get_or_init(|| {
            initialized = Some(self.scan_font_dirs());
        });
        initialized
    }

    /// Begin the initial native font scan without blocking the caller.
    pub fn scan_in_background(&'static self) {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = start_background_catalog(self);
    }

    /// Refresh the native catalog and return its number of faces.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_system_fonts(&self) -> usize {
        self.initialize_catalog().unwrap_or_else(|| self.scan_font_dirs())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn scan_font_dirs(&self) -> usize {
        let entries = collect_catalog(self.font_dirs.clone());
        let count = entries.len();
        let families: HashSet<_> = entries.iter().map(|entry| entry.family.to_ascii_lowercase()).collect();
        let index = NativeCatalog::collect(entries);
        log::debug!("cataloged {count} system font faces");
        let revision = {
            let mut catalog = self.catalog.write().unwrap_or_else(PoisonError::into_inner);
            let mut system = self.sys.lock().unwrap_or_else(PoisonError::into_inner);
            *catalog = index;
            system.families = families;
            system.tried.clear();
            system.misses.clear();
            self.catalog_gen.fetch_add(1, Ordering::AcqRel);
            // Rescans invalidate selection caches even if the same number of faces stay loaded.
            if self.cataloged.get().is_some() { self.mark_registry_change() } else { self.generation() }
        };
        self.expire_fallbacks(revision);
        count
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn load_cataloged(&self, family: &str) -> bool {
        let _loading = self.loading.lock().unwrap_or_else(PoisonError::into_inner);
        if self.is_loaded(family) {
            return true;
        }
        let paths = self.family_paths(family);
        if paths.is_empty() {
            return false;
        }
        let mut batch = Vec::new();
        for path in &paths {
            if let Some(data) = read_installed(path) {
                batch.extend(decode_faces(data, None));
            }
        }
        let count = self.publish_faces(batch, false);
        self.coverage.lock().unwrap_or_else(PoisonError::into_inner).record_loaded(paths);
        count > 0
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn family_paths(&self, family: &str) -> Vec<std::path::PathBuf> {
        self.read_catalog().family_paths(family)
    }
}

/// Tracks whether a background job has reserved the initial scan. The
/// catalog's OnceLock separately serializes that job with direct scans.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) enum BackgroundScan {
    #[default]
    Idle,
    Scheduled(std::sync::Weak<()>),
}

#[cfg(not(target_arch = "wasm32"))]
impl BackgroundScan {
    fn reserve(&mut self) -> Option<Arc<()>> {
        match self {
            Self::Scheduled(lease) if lease.strong_count() != 0 => None,
            Self::Idle | Self::Scheduled(_) => {
                let lease = Arc::new(());
                *self = Self::Scheduled(Arc::downgrade(&lease));
                Some(lease)
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn start_background_catalog(
    database: impl std::ops::Deref<Target = FontDb> + Send + 'static,
) -> std::io::Result<Option<std::thread::JoinHandle<()>>> {
    let reservation = {
        let mut pending = database.background_catalog.lock().unwrap_or_else(PoisonError::into_inner);
        if database.cataloged.get().is_some() {
            return Ok(None);
        }
        let Some(lease) = pending.reserve() else { return Ok(None) };
        lease
    };
    std::thread::Builder::new()
        .name("font-scan".into())
        .spawn(move || {
            database.initialize_catalog();
            drop(reservation);
        })
        .map(Some)
}

#[cfg(not(target_arch = "wasm32"))]
fn collect_catalog(mut directories: Vec<std::path::PathBuf>) -> Vec<CatalogEntry> {
    let mut visited = HashSet::new();
    let mut result = Vec::new();
    while let Some(dir) = directories.pop() {
        let identity = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !visited.insert(identity) {
            continue;
        }
        let Ok(children) = std::fs::read_dir(&dir) else { continue };
        for child in children.flatten() {
            let path = child.path();
            let Ok(file_type) = child.file_type() else { continue };
            let file_type = if file_type.is_symlink() {
                let Ok(target) = std::fs::metadata(&path) else { continue };
                target.file_type()
            } else {
                file_type
            };
            if file_type.is_dir() {
                directories.push(path);
            } else if file_type.is_file()
                && path
                    .extension()
                    .and_then(std::ffi::OsStr::to_str)
                    .is_some_and(|ext| ["ttf", "otf", "ttc", "otc"].iter().any(|suffix| suffix.eq_ignore_ascii_case(ext)))
            {
                result.extend(file_face_names(&path).into_iter().map(|face| CatalogEntry {
                    family: face.family,
                    style: face.style,
                    legacy: face.legacy,
                    full_name: face.full_name,
                    postscript: face.postscript,
                    local: face.local,
                    east_asian: face.east_asian,
                    math: face.math,
                    path: path.clone(),
                }));
            }
        }
    }
    result
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_installed(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read;

    let (file, length) = open_regular_font(path)?;
    // Allow large platform collections while bounding transient font reads.
    if length > 128 * 1024 * 1024 {
        return None;
    }
    let capacity = usize::try_from(length).ok()?;
    let mut data = Vec::new();
    data.try_reserve_exact(capacity).ok()?;
    file.take(length).read_to_end(&mut data).ok()?;
    Some(data)
}
