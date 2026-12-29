//! Skaf Docs font registry. Opening a database only reads static data.
//! Native directories are indexed on demand, independently of glyph drawing.
use kurbo::BezPath;
use skrifa::outline::{
    DrawSettings, Engine, GlyphStyles, Hinting, HintingInstance, HintingOptions, OutlineGlyphFormat, OutlinePen, SmoothMode, Target,
};
use skrifa::{
    GlyphId, MetadataProvider,
    instance::{Location, LocationRef, Size},
    raw::FileRef,
    string::StringId,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, PoisonError, RwLock, RwLockReadGuard,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
};

mod cache;
mod catalog;
mod embedded;
mod face;
mod fallback;
mod fallback_data;
mod instances;
mod lookup;
mod menu;
mod names;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod user;

pub use face::{FALLBACK_FAMILY, FaceRef, FontFace, UnscaledMetrics, bundled, bundled_inter};
pub use names::{LocalName, base_style, legacy_family, name_language_matches, system_font_dirs};
pub use user::{FONT_FILE_EXTS, FontFormat, Installed, MAX_FONT_FILE_BYTES, UserFont, UserFontError, decode_font_file, is_font_file_name, sniff};

use cache::BoundedCache;
use face::{BUNDLED, FontBytes};
use fallback_data::{DiagramFallbackCache, FallbackCache, RunFallbackCache};
#[cfg(test)]
pub(crate) use names::last_resort_face;
use names::{MAX_FILE_FACES, enumerate_faces};
#[cfg(not(target_arch = "wasm32"))]
use {
    catalog::NativeCatalog,
    fallback_data::{CoverageIndex, SysFallback},
};
#[cfg(test)]
use {
    fallback_data::{Coverage, RUN_FALLBACK_CACHE_CHARS, SYS_FALLBACK_MAX_FILE, file_coverage, ranges_hold},
    names::{MAX_NAME_CHARS, file_face_names, font_faces, name},
};

type DrawingCache<K, V> = Mutex<BoundedCache<K, V>>;
#[cfg(test)]
type Hook = Mutex<Option<Box<dyn FnOnce(&FontDb) + Send>>>;

static DATABASE: OnceLock<FontDb> = OnceLock::new();

#[derive(Default)]
struct RegistryRevision(AtomicU64);

impl RegistryRevision {
    fn publish(&self) -> u64 {
        self.0.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    fn observe(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}

pub struct FontDb {
    revision: RegistryRevision,
    faces: RwLock<Vec<Arc<FontFace>>>,
    user: RwLock<user::UserFonts>,
    embedded: Mutex<HashMap<u32, usize>>,
    instances: Mutex<instances::Variations>,
    family_set: Mutex<Option<catalog::FamilySetMemo>>,
    // Keep path memory separate from the hint programs shared across glyphs.
    outlines: DrawingCache<(u32, u32), Arc<BezPath>>,
    hinted: DrawingCache<(u32, u32, u32), Option<Arc<BezPath>>>,
    hinters: DrawingCache<(u32, u32), Option<Arc<HintingInstance>>>,
    diagram_fallbacks: RwLock<DiagramFallbackCache>,
    fallbacks: RwLock<FallbackCache>,
    run_fallbacks: RwLock<RunFallbackCache>,

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    font_dirs: Vec<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    catalog_gen: AtomicU32,
    #[cfg(not(target_arch = "wasm32"))]
    cataloged: OnceLock<()>,
    #[cfg(not(target_arch = "wasm32"))]
    background_catalog: Mutex<std::sync::Weak<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    catalog: RwLock<NativeCatalog>,
    #[cfg(not(target_arch = "wasm32"))]
    sys: Mutex<SysFallback>,
    #[cfg(not(target_arch = "wasm32"))]
    coverage: Mutex<CoverageIndex>,
    // Serialize competing searches separately from loading a single family.
    #[cfg(not(target_arch = "wasm32"))]
    searching: Mutex<()>,
    #[cfg(not(target_arch = "wasm32"))]
    loading: Mutex<()>,
    #[cfg(test)]
    diagram_search_hook: Hook,
    #[cfg(test)]
    diagram_publish_hook: Hook,
    #[cfg(test)]
    diagram_searches: AtomicU64,
    #[cfg(test)]
    run_style_hook: Hook,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    system_miss_hook: Hook,
}

fn static_faces(bytes: &'static [u8], index: Option<u32>) -> impl Iterator<Item = Arc<FontFace>> {
    let faces = match index {
        Some(slot) => skrifa::FontRef::from_index(bytes, slot).map(|font| names::font_faces(&font, slot)).unwrap_or_default(),
        None => enumerate_faces(bytes, MAX_FILE_FACES),
    };
    faces.into_iter().take(MAX_FILE_FACES).filter_map(move |info| info.open(FontBytes::Static(bytes)).map(Arc::new))
}

fn read_registry<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    match lock.read() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
impl FontDb {
    /// A lazily initialized registry shared by the editor and renderers.
    pub fn global() -> &'static Self {
        fn installed() -> FontDb {
            FontDb::with_font_dirs(system_font_dirs())
        }
        DATABASE.get_or_init(installed)
    }
    pub(crate) fn global_if_init() -> Option<&'static Self> {
        DATABASE.get()
    }
    pub(crate) fn is_global(&self) -> bool {
        let Some(shared) = Self::global_if_init() else { return false };
        std::ptr::eq(shared, self)
    }
    pub(crate) fn math_families(&self) -> Vec<String> {
        let mut families: Vec<_> = self
            .read_faces()
            .iter()
            .filter(|face| face.skrifa().is_some_and(|font| font.table_data(skrifa::Tag::new(b"MATH")).is_some()))
            .map(|face| face.family.clone())
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        families.extend(self.read_catalog().iter().filter(|entry| entry.math).map(|entry| entry.family.clone()));
        families.sort_by_cached_key(|family| family.to_ascii_lowercase());
        families.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        families
    }

    pub fn global_generation() -> u64 {
        Self::global_if_init().map(Self::generation).unwrap_or_default()
    }

    /// The Japanese document order takes priority for shared ideographs.
    pub fn with_font_dirs(font_dirs: Vec<PathBuf>) -> Self {
        let mut optional = crate::japanese_document_fonts();
        optional.extend(crate::FONT_PACK.iter().filter(|font| !font.supports_script("Jpan")));
        let bundled = BUNDLED.iter().flat_map(|bytes| static_faces(bytes, None));
        let supplied = optional.into_iter().flat_map(|entry| static_faces(entry.bytes, entry.index));
        Self::with_initial_faces(font_dirs, bundled.chain(supplied).collect(), true)
    }

    fn with_initial_faces(font_dirs: Vec<PathBuf>, initial: Vec<Arc<FontFace>>, system: bool) -> Self {
        // Charge actual path elements. A very large glyph is still rendered,
        // but must not evict the entire hot set just to memoize it.
        const MIB: usize = 1 << 20;
        #[cfg(target_arch = "wasm32")]
        let _ = system;
        Self {
            font_dirs,
            faces: initial.into(),
            outlines: BoundedCache::with_budget(face::OUTLINE_CACHE_MAX, 32 * MIB).into(),
            hinted: BoundedCache::with_budget(face::HINTED_CACHE_MAX, 16 * MIB).into(),
            hinters: BoundedCache::new(face::HINTER_CACHE_MAX).into(),
            revision: RegistryRevision::default(),
            user: Default::default(),
            embedded: Default::default(),
            instances: Default::default(),
            family_set: Default::default(),
            diagram_fallbacks: Default::default(),
            fallbacks: Default::default(),
            run_fallbacks: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            sys: SysFallback { enabled: system, ..Default::default() }.into(),
            #[cfg(not(target_arch = "wasm32"))]
            coverage: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            searching: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            loading: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            catalog_gen: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            cataloged: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            background_catalog: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            catalog: Default::default(),
            #[cfg(test)]
            diagram_search_hook: Default::default(),
            #[cfg(test)]
            diagram_publish_hook: Default::default(),
            #[cfg(test)]
            diagram_searches: Default::default(),
            #[cfg(test)]
            run_style_hook: Default::default(),
            #[cfg(all(test, not(target_arch = "wasm32")))]
            system_miss_hook: Default::default(),
        }
    }
    fn read_faces(&self) -> RwLockReadGuard<'_, Vec<Arc<FontFace>>> {
        read_registry(&self.faces)
    }

    fn face_snapshot(&self) -> (usize, u64) {
        let faces = self.read_faces();
        (faces.len(), self.generation())
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn read_catalog(&self) -> RwLockReadGuard<'_, NativeCatalog> {
        self.initialize_catalog();
        read_registry(&self.catalog)
    }
    pub fn set_system_fallback(&self, on: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        let revision = {
            let mut fallback = self.sys.lock().unwrap_or_else(PoisonError::into_inner);
            fallback.enabled = on;
            self.mark_registry_change()
        };
        #[cfg(target_arch = "wasm32")]
        let revision = {
            let _ = on;
            self.mark_registry_change()
        };
        self.expire_fallbacks(revision);
    }

    /// Identifies the published registry revision used to validate cached layouts.
    pub fn generation(&self) -> u64 {
        self.revision.observe()
    }

    fn mark_registry_change(&self) -> u64 {
        self.revision.publish()
    }

    fn expire_fallbacks(&self, generation: u64) {
        self.fallbacks.write().unwrap_or_else(PoisonError::into_inner).expire_before(generation);
        self.run_fallbacks.write().unwrap_or_else(PoisonError::into_inner).expire_before(generation);
        self.diagram_fallbacks.write().unwrap_or_else(PoisonError::into_inner).expire_before(generation);
    }

    /// Return the removed allocations so the caller can reclaim them outside
    /// both its ownership lock and the font directory lock.
    fn retire_faces(&self, retiring: &HashSet<u32>) -> (u64, Vec<Arc<FontFace>>) {
        let mut registry = self.faces.write().unwrap_or_else(PoisonError::into_inner);
        let retired = registry
            .extract_if(.., |face| {
                let removing = retiring.contains(&face.id());
                if removing {
                    face.retired.store(true, Ordering::Release);
                }
                removing
            })
            .collect();
        (self.mark_registry_change(), retired)
    }

    fn forget_drawings(&self, ids: &HashSet<u32>) {
        let retired = self.instances.lock().unwrap_or_else(PoisonError::into_inner).release(ids);
        drop(retired);
        self.outlines.lock().unwrap_or_else(PoisonError::into_inner).invalidate(|(id, _)| ids.contains(&id));
        self.hinted.lock().unwrap_or_else(PoisonError::into_inner).invalidate(|(id, _, _)| ids.contains(&id));
        self.hinters.lock().unwrap_or_else(PoisonError::into_inner).invalidate(|(id, _)| ids.contains(&id));
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_fonts() -> Self {
        Self::with_initial_faces(Vec::new(), BUNDLED.iter().flat_map(|bytes| static_faces(bytes, None)).collect(), false)
    }

    /// Returns true only when the global registry was installed here.
    #[cfg(feature = "test-support")]
    pub fn init_test_fonts() -> bool {
        static PINNED: OnceLock<bool> = OnceLock::new();
        *PINNED.get_or_init(|| {
            if DATABASE.get().is_some() {
                return false;
            }
            DATABASE.set(Self::test_fonts()).is_ok()
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use names::mini_font;
