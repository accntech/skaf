//! Language selection, catalog snapshots and transfers for Docs.
//!
//! An operation owns a reference to the profile that started it. Switching
//! profiles cancels its workers and isolates stale completions and progress.
use crate::CmdError;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

mod jobs;
mod languages;
mod sample;
#[cfg(not(target_arch = "wasm32"))]
use crate::io::language_packs as store;
pub use jobs::*;
pub use languages::*;
pub use sample::FixedBackend;

pub const MAX_LOCALE_LEN: usize = 35;
pub(crate) const MAX_PACKS: usize = 1000;
const MAX_DOC_LANGUAGES: usize = 64;
const MAX_PARAGRAPHS_SCANNED: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
pub struct Pack {
    pub locale: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub url: String,
    pub source: Option<String>,
    pub size: u64,
    pub licence: String,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub spelling: bool,
    #[serde(default)]
    pub hyphenation: bool,
}
impl Pack {
    pub fn source_link(&self) -> &str {
        match &self.source {
            Some(page) if !page.is_empty() => page,
            _ => &self.url,
        }
    }
}

#[derive(Debug, Clone, Serialize, Eq, PartialEq)]
pub struct Installed<Text = String, Location = PathBuf> {
    pub locale: Text,
    #[serde(flatten)]
    pub credit: PackCredit<Text>,
    pub path: Location,
}

#[derive(Debug, Clone, Serialize, Eq, PartialEq)]
pub struct PackCredit<Text> {
    pub name: Text,
    pub licence: Text,
}

impl<Text, Location> std::ops::Deref for Installed<Text, Location> {
    type Target = PackCredit<Text>;

    fn deref(&self) -> &Self::Target {
        &self.credit
    }
}

impl Installed<&str, &std::path::Path> {
    fn into_owned(self) -> Installed {
        Installed {
            locale: self.locale.to_owned(),
            credit: PackCredit { name: self.name.to_owned(), licence: self.licence.to_owned() },
            path: self.path.into(),
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct Cancel(Arc<OnceLock<()>>);
impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.get_or_init(|| ());
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.get().is_some()
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.is_cancelled() { Err("Language pack operation cancelled".into()) } else { Ok(()) }
    }
}

pub trait Backend: Send + Sync {
    /// Offline catalog lookup. Acquiring a new snapshot requires explicit consent.
    fn index(&self) -> Result<Vec<Pack>, String>;
    fn fetch_index(&self, cancel: &Cancel) -> Result<Vec<Pack>, String>;
    fn index_override(&self) -> Option<String> {
        None
    }
    fn enable_network(&self) -> Result<(), String>;
    fn network_on(&self) -> bool;
    fn packs_dir(&self) -> Option<PathBuf>;
    fn installed(&self) -> Vec<Installed> {
        proof::packs::installed()
            .into_iter()
            .map(|entry| Installed { locale: entry.locale, credit: PackCredit { name: entry.name, licence: entry.licence }, path: entry.path })
            .collect()
    }
    /// Backends that cache an inventory can check membership without copying it.
    /// Preserve custom backends' existing inventory overrides by default.
    fn has_locale(&self, locale: &str) -> bool {
        self.installed().iter().any(|entry| entry.locale == locale)
    }
    fn install(&self, pack: &Pack, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String>;
    fn remove(&self, locale: &str) -> Result<(), String>;
}

pub fn valid_locale(locale: &str) -> bool {
    let head = locale.as_bytes().first();
    locale.len() <= MAX_LOCALE_LEN
        && head.is_some_and(u8::is_ascii_lowercase)
        && locale.split('-').all(|sub| !sub.is_empty() && sub.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

pub fn parse_locale(raw: &str) -> Result<String, CmdError> {
    let input = raw.trim();
    if input.len() <= MAX_LOCALE_LEN {
        let tag = input.to_ascii_lowercase().replace('_', "-");
        if valid_locale(&tag) {
            return Ok(tag);
        }
    }
    Err(CmdError::Params("Expected a locale such as nl or pt-PT".into()))
}

static GENERATION: AtomicU64 = AtomicU64::new(0);
static CURRENT: LazyLock<RwLock<Arc<Profile>>> = LazyLock::new(Default::default);

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
fn profile() -> Arc<Profile> {
    Arc::clone(&CURRENT.read().unwrap_or_else(PoisonError::into_inner))
}
pub(crate) fn network_off() -> String {
    "Pack Downloads are disabled.. Enable it in File › Options › Language.".into()
}

#[derive(Default)]
struct Profile {
    service: Option<Arc<dyn Backend>>,
    catalog: Mutex<CatalogState>,
    queue: Mutex<jobs::Queue>,
}

#[derive(Default)]
enum CatalogSnapshot {
    #[default]
    Unloaded,
    Local(Arc<[Pack]>),
    Remote(Arc<[Pack]>),
}

#[derive(Default)]
enum AutomaticRefresh {
    #[default]
    Eligible,
    Consumed,
}

#[derive(Default)]
struct CatalogState {
    snapshot: CatalogSnapshot,
    automatic: AutomaticRefresh,
}

impl CatalogSnapshot {
    fn items(&self) -> Option<&Arc<[Pack]>> {
        match self {
            Self::Unloaded => None,
            Self::Local(items) | Self::Remote(items) => Some(items),
        }
    }
}

impl CatalogState {
    fn claim_automatic_refresh(&mut self) -> bool {
        matches!(std::mem::replace(&mut self.automatic, AutomaticRefresh::Consumed), AutomaticRefresh::Eligible)
    }

    fn publish_local(&mut self, snapshot: Arc<[Pack]>) -> Arc<[Pack]> {
        if let Some(items) = self.snapshot.items() {
            return Arc::clone(items);
        }
        self.snapshot = CatalogSnapshot::Local(Arc::clone(&snapshot));
        GENERATION.fetch_add(1, Ordering::AcqRel);
        snapshot
    }

    fn publish_remote(&mut self, items: Arc<[Pack]>) {
        self.snapshot = CatalogSnapshot::Remote(items);
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }

    fn refreshed(&self) -> bool {
        matches!(self.snapshot, CatalogSnapshot::Remote(_))
    }
}

fn normalized(items: Vec<Pack>) -> Arc<[Pack]> {
    let mut list = items;
    list.truncate(MAX_PACKS);
    list.retain(|p| valid_locale(&p.locale) && p.locale.split('-').next() != Some("en"));
    list.sort_by(|a, b| a.locale.cmp(&b.locale));
    list.dedup_by(|a, b| a.locale == b.locale);
    list.into()
}

impl Profile {
    fn service(&self) -> Result<&dyn Backend, String> {
        self.service.as_deref().ok_or_else(|| "Language pack storage is unavailable".to_string())
    }
    fn connected(&self) -> Result<&dyn Backend, String> {
        let service = self.service()?;
        if service.network_on() { Ok(service) } else { Err(network_off()) }
    }
    fn current(&self) -> bool {
        std::ptr::eq(self, profile().as_ref())
    }
    fn catalog(&self) -> Arc<[Pack]> {
        if let Some(items) = locked(&self.catalog).snapshot.items() {
            return Arc::clone(items);
        }
        let Some(store) = &self.service else { return Arc::default() };
        // A denied or temporarily unreadable index must not poison the
        // shared profile's cache for subsequent callers.
        let Ok(raw) = store.index() else { return Arc::default() };
        locked(&self.catalog).publish_local(normalized(raw))
    }
    fn choice(&self, id: &str) -> Option<Pack> {
        let items = self.catalog();
        items.binary_search_by(|p| p.locale.as_str().cmp(id)).ok().map(|i| items[i].clone())
    }
    fn selected(&self, id: &str) -> Result<Pack, String> {
        self.service()?;
        let pack = self.choice(id).ok_or_else(|| format!("There is no language pack for {id}"))?;
        writable(self.connected()?)?;
        Ok(pack)
    }
    fn sync_reader(&self, service: &dyn Backend) -> Result<(), String> {
        let dir = service.packs_dir();
        let active = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
        if !std::ptr::eq(self, active.as_ref()) {
            return Err("The active language profile changed".into());
        }
        if proof::packs::packs_dir() == dir {
            proof::packs::reload();
        } else {
            proof::packs::set_packs_dir(dir);
        }
        Ok(())
    }
    fn put(&self, pack: &Pack, token: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<Installed, String> {
        if !self.current() {
            return Err("The active language profile changed".into());
        }
        let service = self.connected()?;
        writable(service)?;
        service.install(pack, token, progress)?;
        self.sync_reader(service)?;
        service
            .installed()
            .into_iter()
            .find(|p| p.locale == pack.locale)
            .ok_or_else(|| format!("Language pack {} is absent after installation", pack.locale))
    }
}

fn writable(service: &dyn Backend) -> Result<(), String> {
    if let Some(dir) = service.packs_dir() {
        crate::file_access::check_write(dir.to_str().ok_or("Invalid language pack folder")?)?;
    }
    Ok(())
}

pub fn set_backend(backend: Option<Arc<dyn Backend>>) {
    let next = Arc::new(Profile { service: backend, ..Default::default() });
    let root = next.service.as_ref().and_then(|s| s.packs_dir());
    let previous = {
        let mut guard = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
        proof::packs::set_packs_dir(root);
        let previous = std::mem::replace(&mut *guard, next);
        GENERATION.fetch_add(1, Ordering::AcqRel);
        previous
    };
    locked(&previous.queue).stop();
}

#[cfg(not(target_arch = "wasm32"))]
pub fn use_font_store(user: bool) -> bool {
    store::LocalStore::new(user).is_some_and(install_local_backend)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn use_font_store_in(dir: PathBuf, user: bool) {
    install_local_backend(store::LocalStore::in_dir(dir, user));
}

#[cfg(not(target_arch = "wasm32"))]
fn install_local_backend(local: store::LocalStore) -> bool {
    let backend: Arc<dyn Backend> = Arc::new(local);
    set_backend(Some(backend));
    true
}
pub fn index_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}
pub fn backend() -> Option<Arc<dyn Backend>> {
    profile().service.clone()
}
pub fn index_override() -> Option<String> {
    backend()?.index_override()
}
pub fn installed() -> Vec<Installed> {
    profile().service.as_deref().map_or_else(Vec::new, Backend::installed)
}
pub fn is_installed(locale: &str) -> bool {
    let current = profile();
    match &current.service {
        Some(service) => service.has_locale(locale),
        None => false,
    }
}
pub(crate) fn catalog() -> Arc<[Pack]> {
    profile().catalog()
}
pub fn available() -> Vec<Pack> {
    catalog().to_vec()
}
pub fn available_len() -> usize {
    catalog().len()
}
pub fn find(locale: &str) -> Option<Pack> {
    profile().choice(locale)
}
pub fn fetched() -> bool {
    locked(&profile().catalog).refreshed()
}
pub fn install(locale: &str, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<Installed, String> {
    let active = profile();
    let selected = active.selected(locale)?;
    active.put(&selected, cancel, progress)
}

pub fn remove(locale: &str) -> Result<(), String> {
    let active = profile();
    let store = active.service()?;
    locked(&active.queue).can_remove(locale)?;
    if !valid_locale(locale) || !store.has_locale(locale) {
        return Err(format!("No installed language pack for {locale}"));
    }
    writable(store)?;
    store.remove(locale)?;
    active.sync_reader(store)
}

pub const SCOWL_TITLE: &str = "English spelling dictionaries (SCOWL)";
pub fn licence_texts() -> Vec<(String, String)> {
    let mut all = proof::packs::licence_texts();
    if let Some(text) = proof::scowl::notice() {
        all.insert(usize::min(2, all.len()), (SCOWL_TITLE.to_owned(), text.to_owned()));
    }
    all
}

#[cfg(test)]
mod checks {
    use super::*;

    #[test]
    fn bundled_dictionary_credit_follows_the_build_inputs() {
        let entries = licence_texts();
        let mut matches = entries.iter().filter(|entry| entry.0 == SCOWL_TITLE);
        let shown = matches.next().map(|entry| entry.1.as_str());
        assert_eq!(shown, proof::scowl::notice());
        assert!(matches.next().is_none());
        if let Some(terms) = shown {
            assert!(terms.to_ascii_lowercase().contains("ispell"));
        }
    }

    #[test]
    fn build_language_selection_keeps_english_and_limits_optional_packs() {
        let chosen = std::env::var("SKAF_DOCS_LANGUAGES").or_else(|_| std::env::var("CRAFT_PROOF_EMBED")).unwrap_or_default();
        let mut allowed: BTreeSet<_> = chosen.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase).collect();
        if allowed.is_empty() {
            allowed.extend(["pt", "de", "it", "ru", "pl"].map(String::from));
        }
        allowed.insert("en".into());
        let locales = proof::packs::embedded_locales();
        assert!(locales.contains(&"en-us"));
        for locale in locales {
            let base = locale.split_once('-').map_or(*locale, |(base, _)| base);
            assert!(allowed.contains("all") || allowed.contains(base), "{locale}");
        }
    }

    #[test]
    fn pack_queries_see_current_entries_and_use_exact_tags() {
        let sample = FixedBackend::sample();
        let tag = "pt-br";
        let mut entries = locked(&sample.installed);
        entries.push(Installed {
            locale: tag.to_owned(),
            credit: PackCredit { name: "Portuguese".into(), licence: String::new() },
            path: Default::default(),
        });
        drop(entries);
        assert!(sample.has_locale(tag));
        assert!(!sample.has_locale("pt"));
        assert!(!sample.has_locale("PT-BR"));
        locked(&sample.installed).clear();
        assert!(!sample.has_locale(tag));
    }

    #[test]
    fn catalog_keeps_remote_snapshot_and_consumes_automatic_refresh_once() {
        let _guard = locked(&crate::custom_dict::DICT_TEST_LOCK);
        let local: Arc<[Pack]> = Arc::from([]);
        let remote: Arc<[Pack]> = Arc::from([]);
        let mut catalog = CatalogState::default();
        assert!(catalog.snapshot.items().is_none());
        assert!(catalog.claim_automatic_refresh());
        assert!(!catalog.claim_automatic_refresh());
        assert!(Arc::ptr_eq(&catalog.publish_local(Arc::clone(&local)), &local));
        assert!(!catalog.refreshed());
        catalog.publish_remote(Arc::clone(&remote));
        assert!(catalog.refreshed());
        assert!(Arc::ptr_eq(&catalog.publish_local(local), &remote));
        assert!(!catalog.claim_automatic_refresh());
    }

    #[test]
    fn changing_profiles_retires_queued_work_and_isolates_errors() {
        let _guard = locked(&crate::custom_dict::DICT_TEST_LOCK);
        let saved = backend();
        let sample = Arc::new(FixedBackend::sample());
        set_backend(Some(sample.clone()));
        let owner = profile();
        let index = owner.catalog();
        assert!(Arc::ptr_eq(&index, &owner.catalog()));
        let token = Cancel::new();
        {
            let mut state = locked(&owner.queue);
            state.pending_for_test(token.clone());
        }
        set_backend(saved);
        assert!(token.is_cancelled());
        assert!(!fetching());
        assert!(errors().is_empty());
        sample.enable_network().unwrap();
        assert!(owner.put(&index[0], &Cancel::new(), &mut |_, _| {}).is_err());
        assert!(sample.installed().is_empty());
    }
}
