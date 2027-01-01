//! Index and read installed proofing language packs.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};

use crate::hyphen::Patterns;
use crate::lang::{self, LITURGICAL_LATIN, ProofLang};

mod files;
pub(crate) use files::{read_dictionary_path, read_pack_path};

const MAX_METADATA_BYTES: u64 = 1 << 20;
const MAX_SCAN_BYTES: u64 = 16 << 20;
const MAX_ITEM_BYTES: u64 = 64 << 20;
const MAX_NOTICE_BYTES: u64 = 4 << 20;
const MAX_ALL_NOTICES: u64 = 16 << 20;
const MAX_DIRECTORY_ENTRIES: usize = 4096;
const MAX_PACKS: usize = 1024;
const MAX_NOTICE_FILES: usize = 64;
const PATTERN_FILE: &str = "hyphenation.pat";
const MAX_PATTERN_CACHE: usize = 256;
const MAX_PATTERN_MEMORY: usize = 256 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPack<Text = String, Location = PathBuf> {
    pub locale: Text,
    pub name: Text,
    pub licence: Text,
    pub path: Location,
    pub spelling: bool,
    pub hyphenation: bool,
}

/// Iterate one stable inventory snapshot. The registry lock is released
/// before running the callback, which may also inspect or refresh the store.
pub fn visit_installed(mut visit: impl FnMut(InstalledPack<&str, &Path>)) {
    let (scan, _) = inventory();
    for item in &scan.packs {
        let p = &item.pack;
        visit(InstalledPack {
            locale: &p.locale,
            name: &p.name,
            licence: &p.licence,
            path: &p.path,
            spelling: p.spelling,
            hyphenation: p.hyphenation,
        });
    }
}

struct Entry {
    pack: InstalledPack,
}

#[derive(Default)]
struct Inventory {
    packs: Vec<Entry>,
    errors: Vec<(String, String)>,
}

impl Inventory {
    fn locate(&self, locale: &str) -> Option<usize> {
        self.packs.binary_search_by(|entry| entry.pack.locale.as_str().cmp(locale)).ok()
    }

    fn language_range(&self, language: &str) -> std::ops::Range<usize> {
        let base = |entry: &Entry| entry.pack.locale.split('-').next().unwrap_or_default().cmp(language);
        let first = self.packs.partition_point(|entry| base(entry).is_lt());
        let end = first + self.packs[first..].partition_point(|entry| base(entry).is_eq());
        first..end
    }
}

#[derive(Default)]
enum InventoryState {
    #[default]
    Unscanned,
    Scanning,
    Ready(Arc<Inventory>),
}

#[derive(Clone)]
enum PatternState {
    Ready(Arc<Patterns>),
    Unavailable,
}

impl PatternState {
    fn patterns(self) -> Option<Arc<Patterns>> {
        match self {
            Self::Ready(patterns) => Some(patterns),
            Self::Unavailable => None,
        }
    }
}

#[derive(Default)]
struct PackState {
    root: Option<PathBuf>,
    epoch: u64,
    inventory: InventoryState,
    patterns: BTreeMap<ProofLang, PatternState>,
    pattern_order: VecDeque<ProofLang>,
    pattern_bytes: usize,
    pattern_errors: BTreeMap<String, String>,
}

static PACKS: LazyLock<RwLock<PackState>> = LazyLock::new(|| RwLock::new(PackState::default()));
static SCAN_PACKS: Mutex<()> = Mutex::new(());
static LOAD_PATTERNS: Mutex<()> = Mutex::new(());

fn replace_inventory(change_root: impl FnOnce(&mut Option<PathBuf>)) {
    let retired = {
        let mut state = PACKS.write().unwrap_or_else(PoisonError::into_inner);
        let mut root = state.root.take();
        change_root(&mut root);
        let next = PackState { epoch: state.epoch.wrapping_add(1), root, ..Default::default() };
        std::mem::replace(&mut *state, next)
    };
    // The old pattern trie and decoded dictionaries can be large.
    // Readers of the new generation need not wait for them to deallocate.
    crate::registry::bump_generation();
    drop(retired);
}

pub fn set_packs_dir(root: Option<PathBuf>) {
    replace_inventory(|configured| *configured = root);
}

pub fn reload() {
    replace_inventory(|_| {});
}

pub fn packs_dir() -> Option<PathBuf> {
    PACKS.read().unwrap_or_else(PoisonError::into_inner).root.clone()
}

/// Query the same inventory as `installed` without cloning paths, names, and
/// license strings for unrelated locales. Tags are already normalized by the caller.
pub fn has_locale(locale: &str) -> bool {
    inventory().0.locate(locale).is_some()
}

pub fn installed() -> Vec<InstalledPack> {
    inventory().0.packs.iter().map(|entry| entry.pack.clone()).collect()
}

pub fn load_errors() -> Vec<(String, String)> {
    let (scan, epoch) = inventory();
    let mut errors = scan.errors.clone();
    let state = PACKS.read().unwrap_or_else(PoisonError::into_inner);
    if state.epoch == epoch {
        errors.extend(state.pattern_errors.iter().map(|(key, reason)| (key.clone(), reason.clone())));
    }
    errors
}

pub fn embedded_locales() -> &'static [&'static str] {
    crate::data::LOCALES
}

pub fn licence_texts() -> Vec<(String, String)> {
    let mut notices: Vec<_> =
        crate::data::LICENCES.iter().chain(crate::data::OPTIONAL_NOTICES).map(|&(title, text)| (title.into(), text.into())).collect();
    let mut remaining = MAX_ALL_NOTICES;
    visit_installed(|pack| {
        let path = pack.path.join("LICENCES");
        if remaining == 0 || !std::fs::symlink_metadata(&path).is_ok_and(|entry| entry.is_dir()) {
            return;
        }
        let Ok(files) = path.read_dir() else { return };
        let mut names = files.take(MAX_DIRECTORY_ENTRIES).filter_map(Result::ok).map(|entry| entry.file_name()).collect::<Vec<_>>();
        names.sort_unstable();
        for name in names.into_iter().take(MAX_NOTICE_FILES) {
            let Some(title) = name.to_str() else { continue };
            let relative = Path::new("LICENCES").join(&name);
            if let Ok(bytes) = read_pack_path(pack.path, &relative, MAX_NOTICE_BYTES.min(remaining)) {
                remaining -= bytes.len() as u64;
                if let Ok(text) = String::from_utf8(bytes) {
                    notices.push((format!("{} ({}): {}", pack.name, pack.locale, display_text(title)), text));
                }
            }
        }
    });
    notices
}

fn inventory() -> (Arc<Inventory>, u64) {
    {
        let state = PACKS.read().unwrap_or_else(PoisonError::into_inner);
        if let InventoryState::Ready(scan) = &state.inventory {
            return (Arc::clone(scan), state.epoch);
        }
    }
    // Concurrent cold lookups share one directory scan. Reload can advance
    // the epoch during I/O without waiting for the scanner to finish.
    let _scanning = SCAN_PACKS.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let (root, epoch) = {
            let mut state = PACKS.write().unwrap_or_else(PoisonError::into_inner);
            if let InventoryState::Ready(scan) = &state.inventory {
                return (Arc::clone(scan), state.epoch);
            }
            state.inventory = InventoryState::Scanning;
            (state.root.clone(), state.epoch)
        };
        let scan = Arc::new(root.as_deref().map(scan_root).unwrap_or_default());
        let mut current = PACKS.write().unwrap_or_else(PoisonError::into_inner);
        if current.epoch == epoch {
            current.inventory = InventoryState::Ready(Arc::clone(&scan));
            return (scan, epoch);
        }
    }
}

fn scan_root(root: &Path) -> Inventory {
    let mut result = Inventory::default();
    let mut named = match root.read_dir() {
        Ok(entries) => entries.take(MAX_DIRECTORY_ENTRIES).filter_map(Result::ok).map(|entry| (entry.file_name(), entry)).collect::<Vec<_>>(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return result,
        Err(error) => {
            result.errors.push((root.display().to_string(), error.to_string()));
            return result;
        }
    };
    // Save the filename once. The ordering preserves the original scan
    // ceiling, which is applied before validating individual manifests.
    named.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    let mut remaining = MAX_SCAN_BYTES;
    for (filename, candidate) in named.into_iter().take(MAX_PACKS) {
        let Some(locale) = filename.to_str() else { continue };
        if locale.starts_with('.') || candidate.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        match inspect(candidate.path(), locale, &mut remaining) {
            Ok(pack) => result.packs.push(pack),
            Err(error) => result.errors.push((display_text(locale), error.chars().take(512).collect())),
        }
    }
    result
}

fn lowercase_locale(tag: &str) -> bool {
    lang::normalize_tag(tag).is_some() && tag.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn display_text(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{00ad}' | '\u{061c}' | '\u{06dd}' | '\u{070f}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
        })
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn validate_manifest(value: &toml::Value, paths: bool, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err("pack.toml nesting exceeds the limit".into());
    }
    match value {
        toml::Value::Table(fields) => fields.iter().try_for_each(|(key, value)| {
            let name = key.to_ascii_lowercase();
            let last = name.rsplit('_').next().unwrap_or_default();
            validate_manifest(value, matches!(last, "path" | "file" | "files"), depth + 1)
        }),
        toml::Value::Array(items) => items.iter().try_for_each(|value| validate_manifest(value, paths, depth + 1)),
        toml::Value::String(path) if paths && !files::is_relative(path) => Err("pack.toml contains an unsafe relative path".into()),
        _ => Ok(()),
    }
}

/// Validate an unpacked directory with the same rules the reader uses,
/// without exposing it to the global installed-pack registry.
pub fn validate_directory(path: &Path, locale: &str) -> Result<InstalledPack, String> {
    let mut remaining = MAX_METADATA_BYTES;
    inspect(path.to_owned(), locale, &mut remaining).map(|entry| entry.pack)
}

fn inspect(path: PathBuf, folder: &str, remaining: &mut u64) -> Result<Entry, String> {
    if !lowercase_locale(folder) {
        return Err("the pack folder name must be a lowercase language tag".into());
    }
    let bytes = read_pack_path(&path, Path::new("pack.toml"), MAX_METADATA_BYTES.min(*remaining))?;
    *remaining = remaining.saturating_sub(bytes.len() as u64);
    let text = std::str::from_utf8(&bytes).map_err(|_| "pack.toml must be UTF-8".to_string())?;
    let table: toml::Table = text.parse().map_err(|error: toml::de::Error| format!("pack.toml: {}", error.message()))?;
    let data = toml::Value::Table(table);
    validate_manifest(&data, false, 0)?;
    let locale = data.get("locale").and_then(toml::Value::as_str).ok_or("pack.toml has no locale")?;
    if locale != folder {
        return Err("pack.toml locale does not match its folder name".into());
    }
    let licence = data
        .get("licence")
        .or_else(|| data.get("license"))
        .and_then(toml::Value::as_str)
        .map(display_text)
        .filter(|name| !name.is_empty())
        .ok_or("pack.toml has no licence")?;
    let name = data.get("name").and_then(toml::Value::as_str).map(display_text).filter(|name| !name.is_empty()).unwrap_or_else(|| folder.to_owned());
    let spelling = ["spelling.aff", "spelling.dic"].into_iter().all(|file| files::verify_file(&path.join(file), false));
    let patterns = files::verify_file(&path.join(PATTERN_FILE), false);
    Ok(Entry { pack: InstalledPack { locale: folder.to_owned(), name, licence, path, spelling, hyphenation: patterns } })
}

fn canonical_region(locale: &str) -> &str {
    match locale {
        "es" => "es-es",
        "de" => "de-de",
        _ => locale,
    }
}

fn normalized_name(name: &str) -> Option<String> {
    lang::normalize_tag(name).map(|tag| tag.to_ascii_lowercase())
}

fn same_language(left: &str, right: &str) -> bool {
    left.split('-').next() == right.split('-').next() && lang::same_script(left, right)
}

fn ordered<'a>(
    inventory: &'a Inventory,
    names: &[String],
    resource: impl Fn(&Entry) -> bool,
    fallback: bool,
    separate_latin: bool,
) -> Vec<&'a Entry> {
    let liturgic = names.iter().any(|name| name == LITURGICAL_LATIN);
    let eligible = |entry: &Entry| resource(entry) && (!separate_latin || (entry.pack.locale == LITURGICAL_LATIN) == liturgic);
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut append = |index: usize| {
        let entry = &inventory.packs[index];
        if eligible(entry) && seen.insert(index) {
            result.push(entry);
        }
    };
    for name in names {
        // The base alias precedes the explicit regional folder in the
        // inventory's filename order.
        if let Some(alias) = match name.as_str() {
            "es-es" => inventory.locate("es"),
            "de-de" => inventory.locate("de"),
            _ => None,
        } {
            append(alias);
        }
        if let Some(exact) = inventory.locate(name) {
            append(exact);
        }
    }
    if fallback {
        let mut regional: Vec<usize> = names
            .iter()
            .flat_map(|name| {
                let language = name.split('-').next().unwrap_or_default();
                inventory.language_range(language).filter(move |&index| same_language(name, &inventory.packs[index].pack.locale))
            })
            .collect();
        regional.sort_unstable();
        regional.dedup();
        for index in regional {
            append(index);
        }
    }
    result
}

pub(crate) fn spelling_packs(names: &[&str], exact: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let normalized: Vec<_> = names.iter().filter_map(|name| normalized_name(name)).collect();
    let Some(first) = normalized.first() else { return (Vec::new(), Vec::new()) };
    let snapshot = inventory().0;
    let packs = ordered(&snapshot, &normalized, |entry| entry.pack.spelling, !exact, false);
    let primary = first.split('-').next().unwrap_or_default();
    let exact_region = |entry: &Entry| {
        let locale = canonical_region(&entry.pack.locale);
        exact || locale == first || (lang::region(first).is_none() && locale == primary && same_language(first, locale))
    };
    let (own, other): (Vec<_>, Vec<_>) = packs.into_iter().partition(|pack| exact_region(pack));
    let paths = |items: Vec<&Entry>| items.into_iter().map(|entry| entry.pack.path.clone()).collect();
    (paths(own), paths(other))
}

fn pattern_locales(lang: ProofLang) -> Vec<String> {
    use ProofLang::*;
    let names: &[&str] = match lang {
        Pl => &["pl"],
        Bg => &["bg"],
        Pt => &["pt"],
        It => &["it"],
        Hr => &["hr"],
        Tr => &["tr"],
        Ru => &["ru"],
        Cs => &["cs"],
        Id => &["id"],
        Gu => &["gu-in", "gu"],
        Hi => &["hi-in", "hi"],
        Es => &["es-es", "es"],
        EsMx => &["es-mx", "es-419", "es"],
        Es419 => &["es-419", "es"],
        EsUy => &["es-uy", "es-419", "es"],
        De => &["de", "de-1996", "de-de"],
        Pack(locale) if locale.as_str() == LITURGICAL_LATIN => return vec![locale.to_string()],
        Pack(locale) => return lang::locale_candidates(locale),
        _ => &[],
    };
    names.iter().map(|name| (*name).into()).collect()
}

pub(crate) fn hyphenation(lang: ProofLang) -> Option<Arc<Patterns>> {
    {
        let state = PACKS.read().unwrap_or_else(PoisonError::into_inner);
        state.root.as_ref()?;
        if let Some(cached) = state.patterns.get(&lang) {
            return cached.clone().patterns();
        }
    }
    let options = pattern_locales(lang);
    if options.is_empty() {
        return None;
    }
    // Pack pattern construction can be large. Serialize the cold path while cache hits keep
    // using the shared state lock, and never hold the state lock across file I/O.
    let _loading = LOAD_PATTERNS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(cached) = PACKS.read().unwrap_or_else(PoisonError::into_inner).patterns.get(&lang) {
        return cached.clone().patterns();
    }
    let (scan, epoch) = inventory();
    let mut failures = Vec::new();
    let mut result = None;
    for entry in ordered(&scan, &options, |entry| entry.pack.hyphenation, true, true) {
        let pattern = read_pack_path(&entry.pack.path, Path::new(PATTERN_FILE), MAX_ITEM_BYTES).and_then(|bytes| {
            let text = std::str::from_utf8(&bytes).map_err(|_| "hyphenation patterns must be UTF-8".to_string())?;
            let patterns = Patterns::parse(text);
            if patterns.estimated_bytes() > MAX_PATTERN_MEMORY {
                return Err("hyphenation pattern memory budget exceeded".into());
            }
            if patterns.is_empty() {
                return Err("no usable hyphenation patterns".into());
            }
            Ok(Arc::new(patterns))
        });
        match pattern {
            Ok(patterns) => {
                result = Some(patterns);
                break;
            }
            Err(error) => failures.push((entry.pack.locale.clone(), error)),
        }
    }
    let mut retired = Vec::new();
    let mut state = PACKS.write().unwrap_or_else(PoisonError::into_inner);
    if state.epoch != epoch {
        return None;
    }
    if let Some(existing) = state.patterns.get(&lang) {
        return existing.clone().patterns();
    }
    state.pattern_errors.extend(failures);
    let bytes = result.as_ref().map_or(0, |patterns| patterns.estimated_bytes());
    while state.patterns.len() >= MAX_PATTERN_CACHE || bytes.saturating_add(state.pattern_bytes) > MAX_PATTERN_MEMORY {
        let Some(oldest) = state.pattern_order.pop_front() else { break };
        let evicted = state.patterns.remove(&oldest).and_then(PatternState::patterns);
        state.pattern_bytes = state.pattern_bytes.saturating_sub(evicted.as_ref().map_or(0, |patterns| patterns.estimated_bytes()));
        retired.extend(evicted);
    }
    state.pattern_order.push_back(lang);
    state.patterns.insert(lang, result.clone().map_or(PatternState::Unavailable, PatternState::Ready));
    state.pattern_bytes += bytes;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sandbox(tempfile::TempDir);

    impl Sandbox {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn pack(&self, name: &str) -> PathBuf {
            let folder = self.0.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("pack.toml"), format!("locale = {name:?}\nname = {name:?}\nlicence = 'MIT'\n")).unwrap();
            std::fs::write(folder.join("hyphenation.pat"), "a1b\n").unwrap();
            folder
        }
    }

    #[test]
    fn a_pack_manifest_cannot_point_outside_its_folder() {
        let root = Sandbox::new();
        let folder = root.pack("nl");
        std::fs::write(folder.join("pack.toml"), "locale='nl'\nlicence='MIT'\n[spelling]\nfiles=['safe/file', '../escape']\n").unwrap();
        let scan = scan_root(root.0.path());
        assert!(scan.packs.is_empty());
        assert!(scan.errors.iter().any(|(name, error)| name == "nl" && error.contains("unsafe relative path")));
    }

    #[test]
    fn installed_pattern_fallback_matches_the_script_only() {
        let root = Sandbox::new();
        for name in ["sr", "sr-cyrl", "sr-latn", "sr-latn-rs"] {
            root.pack(name);
        }
        let scan = scan_root(root.0.path());
        let options = pattern_locales(ProofLang::from_tag(Some("sr-Latn-RS")));
        let entries = ordered(&scan, &options, |entry| entry.pack.hyphenation, true, true);
        let order: Vec<_> = entries.iter().map(|entry| entry.pack.locale.as_str()).collect();
        assert_eq!(order, ["sr-latn-rs", "sr-latn"]);
        let data = read_pack_path(&entries[0].pack.path, Path::new(PATTERN_FILE), 1024).unwrap();
        assert!(!Patterns::parse(std::str::from_utf8(&data).unwrap()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn pack_files_are_opened_without_following_symlinks() {
        let root = Sandbox::new();
        let pack = root.pack("it");
        let outside = root.0.path().join("outside");
        std::fs::write(&outside, "external").unwrap();
        std::os::unix::fs::symlink(&outside, pack.join("spelling.dic")).unwrap();
        assert!(read_pack_path(&pack, Path::new("spelling.dic"), 1024).is_err());
        assert!(read_pack_path(&pack, Path::new("../outside"), 1024).is_err());
    }
}
