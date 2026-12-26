//! Dictionary discovery and the generation used by proofing caches.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, PoisonError, RwLock};

use crate::lang::{self, ProofLang};
use crate::packs;

mod encoding;
pub use encoding::decode;

const MAX_DICTIONARY_FILE: u64 = 64 << 20;
const MAX_REPORTED_LANGUAGES: usize = 512;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictionaryOrigin {
    UserFolder,
    Pack,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictionarySource {
    pub aff: PathBuf,
    pub dic: PathBuf,
    pub origin: DictionaryOrigin,
}

impl DictionarySource {
    pub fn is_pack(&self) -> bool {
        self.origin == DictionaryOrigin::Pack
    }

    pub fn is_user(&self) -> bool {
        self.origin == DictionaryOrigin::UserFolder
    }

    pub fn read(&self) -> Result<(String, String), String> {
        let bytes = |path: &Path| {
            if self.is_pack() {
                let folder = path.parent().ok_or("invalid pack file")?;
                let name = path.file_name().ok_or("missing pack file")?;
                packs::read_pack_path(folder, Path::new(name), MAX_DICTIONARY_FILE)
            } else {
                packs::read_dictionary_path(path, MAX_DICTIONARY_FILE)
            }
        };
        let aff = bytes(&self.aff)?;
        let dic = bytes(&self.dic)?;
        decode(&aff, &dic)
    }
}

#[derive(Default)]
struct Registry {
    folder: Option<PathBuf>,
    loaded: HashMap<ProofLang, PathBuf>,
    discovered: HashMap<ProofLang, Option<PathBuf>>,
    errors: HashMap<ProofLang, String>,
}

static REGISTRY: LazyLock<RwLock<Registry>> = LazyLock::new(|| RwLock::new(Registry::default()));
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn dictionary_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

pub(crate) fn bump_generation() {
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    registry.loaded.clear();
    registry.discovered.clear();
    registry.errors.clear();
    GENERATION.fetch_add(1, Ordering::Release);
}

pub fn set_dictionaries_folder(folder: Option<PathBuf>) {
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    *registry = Registry { folder, ..Default::default() };
    GENERATION.fetch_add(1, Ordering::Release);
}

pub fn dictionaries_folder() -> Option<PathBuf> {
    REGISTRY.read().unwrap_or_else(PoisonError::into_inner).folder.clone()
}

pub fn dictionary_load_error(lang: ProofLang) -> Option<String> {
    REGISTRY.read().unwrap_or_else(PoisonError::into_inner).errors.get(&lang).cloned()
}

pub(crate) fn report_dictionary_error_at(generation: u64, lang: ProofLang, path: &Path, error: &str) {
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    if generation == dictionary_generation() && (registry.errors.len() < MAX_REPORTED_LANGUAGES || registry.errors.contains_key(&lang)) {
        let message: String = error.chars().take(2048).collect();
        registry.errors.entry(lang).or_insert_with(|| format!("{}: {message}", path.display()));
    }
}

pub(crate) fn report_dictionary_loaded(generation: u64, lang: ProofLang, path: &Path) {
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    if generation == dictionary_generation() && (registry.loaded.len() < MAX_REPORTED_LANGUAGES || registry.loaded.contains_key(&lang)) {
        registry.loaded.insert(lang, path.to_path_buf());
    }
}

pub fn dictionary_file(lang: ProofLang) -> Option<PathBuf> {
    let generation = dictionary_generation();
    {
        let registry = REGISTRY.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(path) = registry.loaded.get(&lang) {
            return Some(path.clone());
        }
        if let Some(path) = registry.discovered.get(&lang) {
            return path.clone();
        }
    }
    let path = dictionary_candidates(lang).into_iter().next().map(|source| source.dic);
    let mut registry = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    if generation == dictionary_generation() && registry.discovered.len() < MAX_REPORTED_LANGUAGES {
        registry.discovered.entry(lang).or_insert_with(|| path.clone());
    }
    path
}

/// The dictionary selected for a dynamically provisioned locale, if it has a local source.
pub fn pack_dictionary_file(lang: ProofLang) -> Option<PathBuf> {
    lang.spelling_locale()?;
    dictionary_file(lang)
}

pub fn installed_dictionaries() -> Vec<(ProofLang, Option<PathBuf>)> {
    let configured = ProofLang::PROOFED.into_iter().filter(|lang| !lang.is_english());
    let mut used: HashSet<_> = configured.clone().collect();
    let existing = configured.map(|lang| (lang, dictionary_file(lang)));
    let dynamic = packs::installed().into_iter().filter_map(|pack| {
        let lang = ProofLang::from_tag(Some(&pack.locale));
        if lang.spelling_locale().is_some() && used.insert(lang) { Some((lang, dictionary_file(lang))) } else { None }
    });
    existing.chain(dynamic).collect()
}

/// Look for a named Hunspell pair in configured folders, installed packs and system directories.
pub fn find(names: &[&str]) -> Option<(PathBuf, PathBuf)> {
    candidates(names, false, &directories(names)).into_iter().next().map(|source| (source.aff, source.dic))
}

pub fn dictionary_candidates(lang: ProofLang) -> Vec<DictionarySource> {
    use ProofLang::*;
    let tags: &[&str] = match lang {
        ProofLang::En => &["en_US", "en-US"],
        ProofLang::EnGb => &["en_GB", "en-GB"],
        ProofLang::EnAu => {
            // Australian sources are exhausted before the British fallback. In particular, a
            // British override cannot accidentally replace a local Australian dictionary.
            let au = &["en_AU", "en-AU"];
            let gb = &["en_GB", "en-GB"];
            let mut out = candidates(au, true, &directories(au));
            out.extend(candidates(gb, true, &directories(gb)));
            return out;
        }
        ProofLang::EnCa => &["en_CA", "en-CA"],
        Pl => &["pl_PL", "pl-PL", "pl"],
        Pt => &["pt_BR", "pt-BR", "pt"],
        It => &["it_IT", "it_CH", "it-IT", "it"],
        Hr => &["hr_HR", "hr-HR", "hr"],
        Tr => &["tr_TR", "tr-TR", "tr"],
        Ru => &["ru_RU", "ru-RU", "ru"],
        Cs => &["cs_CZ", "cs-CZ", "cs"],
        Id => &["id_ID", "id-ID", "id", "in_ID"],
        Es => &["es_ES", "es-ES", "es_ANY", "es"],
        EsMx => &["es_MX", "es-MX", "es_419", "es-419", "es_ANY", "es"],
        Es419 => &["es_419", "es-419", "es_ANY", "es", "es_US", "es_MX", "es_AR", "es-AR"],
        EsUy => &["es_UY", "es-UY", "es_AR", "es-AR", "es_419", "es-419", "es_ANY", "es"],
        Gu => &["gu_IN", "gu-IN", "gu"],
        Hi => &["hi_IN", "hi-IN", "hi"],
        Bg | De | Pack(_) => {
            let Some(locale) = lang.spelling_locale() else { return Vec::new() };
            let names: Vec<_> = lang::locale_candidates(locale)
                .into_iter()
                .flat_map(|candidate| {
                    let candidate = lang::normalize_tag(&candidate).unwrap_or(candidate);
                    if candidate.contains('-') { vec![candidate.replace('-', "_"), candidate] } else { vec![candidate] }
                })
                .collect();
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            return candidates(&names, false, &directories(&names));
        }
        Other => return Vec::new(),
    };
    candidates(tags, lang.is_english(), &directories(tags))
}

struct Directories {
    user: Vec<PathBuf>,
    system: Vec<PathBuf>,
}

fn directories(names: &[&str]) -> Directories {
    let mut dirs = Directories { user: dictionaries_folder().into_iter().collect(), system: Vec::new() };
    if cfg!(target_arch = "wasm32") {
        return dirs;
    }
    for key in ["SKAF_DICTIONARIES", "WORDCRAFT_DICTIONARIES"] {
        if let Some(path) = std::env::var_os(key).filter(|path| !path.is_empty()) {
            dirs.user.push(path.into());
        }
    }
    let home = std::env::var_os("HOME").filter(|path| !path.is_empty()).map(PathBuf::from);
    let mut office = Vec::new();
    if cfg!(target_os = "macos") {
        if let Some(home) = &home {
            let support = home.join("Library/Application Support");
            dirs.user.extend([support.join("Skaf/dictionaries"), support.join("WordCraft/dictionaries")]);
            dirs.system.push(home.join("Library/Spelling"));
        }
        dirs.system.extend(["/Library/Spelling", "/opt/homebrew/share/hunspell", "/usr/local/share/hunspell"].map(PathBuf::from));
        office.push(PathBuf::from("/Applications/LibreOffice.app/Contents/Resources/extensions"));
    } else if cfg!(windows) {
        for env in ["LOCALAPPDATA", "APPDATA"] {
            if let Some(directory) = std::env::var_os(env).filter(|value| !value.is_empty()).map(PathBuf::from) {
                dirs.user.extend([directory.join("Skaf/dictionaries"), directory.join("WordCraft/dictionaries")]);
                dirs.system.push(directory.join("hunspell"));
            }
        }
        for env in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(directory) = std::env::var_os(env).filter(|value| !value.is_empty()).map(PathBuf::from) {
                office.push(directory.join("LibreOffice/share/extensions"));
            }
        }
    } else {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|value| value.is_absolute())
            .or_else(|| home.as_ref().map(|home| home.join(".local/share")));
        if let Some(data) = data {
            dirs.user.extend([data.join("skaf/dictionaries"), data.join("wordcraft/dictionaries")]);
        }
        if let Some(home) = home {
            dirs.system.push(home.join(".local/share/hunspell"));
        }
        dirs.system.extend(
            ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts", "/usr/local/share/hunspell", "/usr/local/share/myspell"]
                .map(PathBuf::from),
        );
        office.extend(["/usr/lib/libreoffice/share/extensions", "/opt/libreoffice/share/extensions"].map(PathBuf::from));
    }
    if let Some(name) = names.first().and_then(|name| lang::normalize_tag(name)) {
        let primary = name.split('-').next().unwrap_or_default();
        let extensions = [format!("dict-{primary}"), format!("dict-{name}")];
        for office in office {
            dirs.system.extend(extensions.iter().map(|extension| office.join(extension)));
        }
    }
    let mut seen = HashSet::new();
    dirs.user.retain(|path| seen.insert(path.clone()));
    dirs.system.retain(|path| seen.insert(path.clone()));
    dirs
}

fn candidates(names: &[&str], exact: bool, dirs: &Directories) -> Vec<DictionarySource> {
    // File stems are generated from language tags rather than arbitrary filesystem names.
    let names: Vec<_> = names.iter().copied().take(32).filter(|name| lang::normalize_tag(name).is_some()).collect();
    let Some(first) = names.first().and_then(|name| lang::normalize_tag(name)) else { return Vec::new() };
    let first = first.to_ascii_lowercase();
    let (systems_exact, systems_other): (Vec<_>, Vec<_>) =
        names.iter().copied().partition(|name| exact || lang::normalize_tag(name).is_some_and(|tag| tag.eq_ignore_ascii_case(&first)));
    let (pack_exact, pack_fallback) = packs::spelling_packs(&names, exact);
    let pack_name = ["spelling"];
    let sources = [
        (dirs.user.as_slice(), names.as_slice(), DictionaryOrigin::UserFolder),
        (&pack_exact, &pack_name, DictionaryOrigin::Pack),
        (&dirs.system, &systems_exact, DictionaryOrigin::System),
        (&pack_fallback, &pack_name, DictionaryOrigin::Pack),
        (&dirs.system, &systems_other, DictionaryOrigin::System),
    ];
    let mut seen = HashSet::new();
    sources
        .into_iter()
        .flat_map(|(folders, stems, origin)| folders.iter().flat_map(move |dir| stems.iter().map(move |stem| (dir, *stem, origin))))
        .filter_map(|(dir, stem, origin)| {
            let dic = dir.join(format!("{stem}.dic"));
            if seen.contains(&dic) || !is_dictionary_file(&dic, origin) {
                return None;
            }
            let aff = dir.join(format!("{stem}.aff"));
            if !is_dictionary_file(&aff, origin) {
                return None;
            }
            seen.insert(dic.clone());
            Some(DictionarySource { aff, dic, origin })
        })
        .collect()
}

/// A downloaded pack may not redirect either file to another location.
/// User and system installations can link to a shared dictionary.
fn is_dictionary_file(path: &Path, origin: DictionaryOrigin) -> bool {
    match origin {
        DictionaryOrigin::Pack => std::fs::symlink_metadata(path).is_ok_and(|entry| entry.is_file()),
        DictionaryOrigin::UserFolder | DictionaryOrigin::System => path.is_file(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn pack_checks_refuse_links_accepted_by_system_installations() {
        let folder = std::env::temp_dir().join(format!("skaf-proof-link-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("words");
        let link = folder.join("linked");
        std::fs::write(&file, "1\nword\n").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(is_dictionary_file(&file, DictionaryOrigin::Pack));
        assert!(!is_dictionary_file(&link, DictionaryOrigin::Pack));
        assert!(is_dictionary_file(&link, DictionaryOrigin::System));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_configured_folder_is_preferred_and_exact_lookup_refuses_other_dialects() {
        let root = std::env::temp_dir().join(format!("skaf-proof-sources-{}", std::process::id()));
        let user = root.join("user");
        let system = root.join("system");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        for (folder, name) in [(&user, "en_GB"), (&user, "en_CA"), (&system, "en_CA")] {
            std::fs::write(folder.join(format!("{name}.aff")), "SET UTF-8\n").unwrap();
            std::fs::write(folder.join(format!("{name}.dic")), "1\ncolour\n").unwrap();
        }
        let dirs = Directories { user: vec![user.clone()], system: vec![system.clone()] };
        let matches = candidates(&["en_CA", "en-CA"], true, &dirs);
        assert_eq!(matches[0].dic, user.join("en_CA.dic"));
        assert_eq!(matches[0].read().unwrap().1, "1\ncolour\n");
        assert_eq!(matches.last().unwrap().dic, system.join("en_CA.dic"));
        assert!(!matches.iter().any(|pair| pair.dic.ends_with("en_GB.dic")));
        let _ = std::fs::remove_dir_all(root);
    }
}
