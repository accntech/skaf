//! Desktop storage for spelling and hyphenation packs. A build pin authorizes
//! the release index. Only entries from the validated snapshot may be installed.
use crate::packs::{self, Backend, Cancel, Pack};
use serde::Deserialize;
use serde_json::json;
use std::{
    env,
    io::Seek,
    path::PathBuf,
    sync::{Arc, PoisonError, RwLock},
};

mod archive;
mod download;
mod files;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, String>;
const INDEX: &str = "https://github.com/storytold/craft-i18n/releases/download/language-packs-2/index.json";
const PIN: &str = "b35c7aef0591177f18233b551da16035dcd615549ff874e169ffd19f16fea74b";
const MAX_INDEX: u64 = 4 << 20;
const MAX_ARCHIVE: u64 = 128 << 20;
const MAX_SETTINGS: u64 = 1 << 20;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn safe_locale(locale: &str) -> bool {
    packs::valid_locale(locale) && !archive::reserved(locale)
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).filter(|s| !s.is_empty()).map(PathBuf::from)
}

fn profile() -> Option<PathBuf> {
    if let Some(dir) = env_path("SKAF_DOCS_PACK_STORE").or_else(|| env_path("CRAFT_FONT_STORE")) {
        return Some(dir);
    }
    let home = env_path("HOME");
    let (base, legacy) = if cfg!(windows) {
        (env_path("LOCALAPPDATA")?, "Craft Fonts")
    } else if cfg!(target_os = "macos") {
        (home?.join("Library/Application Support"), "Craft Fonts")
    } else {
        (env_path("XDG_DATA_HOME").filter(|p| p.is_absolute()).or_else(|| home.map(|p| p.join(".local/share")))?, "craft-fonts")
    };
    let current = base.join("Skaf/Docs");
    let old = base.join(legacy);
    if !current.join("settings.json").exists()
        && !files::directory(&current).exists()
        && (files::directory(&old).is_dir() || old.join("settings.json").is_file() || old.join("indexes/language-packs.json").is_file())
    {
        Some(old)
    } else {
        Some(current)
    }
}

#[derive(Deserialize)]
struct Resource {
    #[serde(flatten)]
    description: Pack,
    sha256: String,
}

#[derive(Deserialize)]
struct Catalog {
    format: u32,
    release: String,
    packs: Vec<Resource>,
}

impl Catalog {
    fn decode(bytes: &[u8], development: bool) -> Result<Self> {
        if bytes.len() as u64 > MAX_INDEX || (!development && download::digest(bytes) != PIN) {
            return Err("Language pack index does not match the pinned release".into());
        }
        let index: Self = serde_json::from_slice(bytes).map_err(error)?;
        if index.format != 1 || index.release.is_empty() || index.packs.len() > 1024 {
            return Err("Unsupported language pack index".into());
        }
        let mut locales = std::collections::HashSet::new();
        for resource in &index.packs {
            let p = &resource.description;
            if !safe_locale(&p.locale)
                || !locales.insert(&p.locale)
                || p.licence.is_empty()
                || p.size == 0
                || p.size > MAX_ARCHIVE
                || !download::valid(&p.url, development)
                || p.source.as_deref().is_some_and(|address| !download::valid(address, false))
                || resource.sha256.len() != 64
                || !resource.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err("Invalid entry in the language pack index".into());
            }
        }
        Ok(index)
    }
    fn descriptions(&self) -> Vec<Pack> {
        self.packs.iter().take(packs::MAX_PACKS).map(|entry| entry.description.clone()).collect()
    }
    fn selected(&self, pack: &Pack) -> Result<&Resource> {
        self.packs
            .iter()
            .find(|entry| &entry.description == pack)
            .ok_or_else(|| "Language pack details have changed. Refresh the list before installing.".into())
    }
}

pub(crate) struct LocalStore {
    root: PathBuf,
    allow_enable: bool,
    testing: Option<String>,
    index: RwLock<Option<Arc<Catalog>>>,
}

impl LocalStore {
    pub(crate) fn new(user: bool) -> Option<Self> {
        Some(Self::in_dir(profile()?, user))
    }
    pub(crate) fn in_dir(root: PathBuf, user: bool) -> Self {
        let testing =
            ["SKAF_DOCS_PACK_INDEX", "CRAFT_LANGUAGE_PACK_INDEX"].iter().find_map(|key| env::var(key).ok().filter(|s| !s.trim().is_empty()));
        if testing.is_some() {
            log::warn!("Docs uses a custom language index. The release index pin is disabled for this store.");
        }
        Self { root, allow_enable: user, testing, index: RwLock::default() }
    }
    fn settings(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    fn cache(&self) -> PathBuf {
        let name =
            self.testing.as_ref().map_or_else(|| "language-packs.json".to_owned(), |url| format!("docs-{}.json", download::digest(url.as_bytes())));
        self.root.join("indexes").join(name)
    }
    fn snapshot(&self) -> Result<Option<Arc<Catalog>>> {
        if let Some(index) = self.index.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
            return Ok(Some(Arc::clone(index)));
        }
        let Some(raw) = files::read(&self.cache(), MAX_INDEX)? else { return Ok(None) };
        let verified = Catalog::decode(&raw, self.testing.is_some())?;
        let mut slot = self.index.write().unwrap_or_else(PoisonError::into_inner);
        Ok(Some(Arc::clone(slot.get_or_insert_with(|| Arc::new(verified)))))
    }
    fn check_write(&self) -> Result<()> {
        crate::file_access::check_write(self.root.to_str().ok_or("Invalid language pack store path")?)
    }
    fn consent(&self) -> Result<()> {
        if self.network_on() { Ok(()) } else { Err(packs::network_off()) }
    }
}

impl Backend for LocalStore {
    fn has_locale(&self, locale: &str) -> bool {
        skaf_docs_proof::packs::has_locale(locale)
    }
    fn packs_dir(&self) -> Option<PathBuf> {
        Some(files::directory(&self.root))
    }
    fn index_override(&self) -> Option<String> {
        self.testing.clone()
    }
    fn network_on(&self) -> bool {
        files::object(&self.settings(), MAX_SETTINGS).is_ok_and(|value| value.get("network").is_some_and(|n| n == "on"))
    }
    fn enable_network(&self) -> Result<()> {
        if !self.allow_enable {
            return Err("Only a person using Docs can enable language pack downloads".into());
        }
        self.check_write()?;
        let _lock = files::lock(&self.root)?;
        let mut settings = files::object(&self.settings(), MAX_SETTINGS)?;
        settings["network"] = json!("on");
        let bytes = serde_json::to_vec(&settings).map_err(error)?;
        if bytes.len() as u64 > MAX_SETTINGS {
            return Err("Language pack settings are too large".into());
        }
        files::atomic(&self.settings(), &bytes)
    }
    fn index(&self) -> Result<Vec<Pack>> {
        Ok(self.snapshot()?.map(|index| index.descriptions()).unwrap_or_default())
    }
    fn fetch_index(&self, cancel: &Cancel) -> Result<Vec<Pack>> {
        self.check_write()?;
        self.consent()?;
        let mut raw = Vec::new();
        download::copy(self.testing.as_deref().unwrap_or(INDEX), self.testing.is_some(), MAX_INDEX, cancel, &mut raw, |_| {})?;
        let index = Catalog::decode(&raw, self.testing.is_some())?;
        cancel.check()?;
        let descriptions = index.descriptions();
        self.check_write()?;
        let _lock = files::lock(&self.root)?;
        cancel.check()?;
        self.consent()?;
        files::atomic(&self.cache(), &raw)?;
        self.index.write().unwrap_or_else(PoisonError::into_inner).replace(Arc::new(index));
        Ok(descriptions)
    }
    fn install(&self, pack: &Pack, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
        cancel.check()?;
        self.consent()?;
        let index = self.snapshot()?.ok_or("Refresh the list of languages to download a pack")?;
        let entry = index.selected(pack)?;
        self.check_write()?;
        files::folder(&self.root)?;
        let unpacked = tempfile::Builder::new().prefix(".language-").tempdir_in(&self.root).map_err(error)?;
        let mut archive_file = tempfile::tempfile_in(&self.root).map_err(error)?;
        let (received, checksum) =
            download::copy(&pack.url, self.testing.is_some(), pack.size, cancel, &mut archive_file, |n| progress(n, pack.size))?;
        if received != pack.size || checksum != entry.sha256 {
            return Err("Language archive did not match its index entry".into());
        }
        archive_file.rewind().map_err(error)?;
        archive::unpack(archive_file, unpacked.path(), pack, cancel)?;
        let record = json!({"locale":pack.locale,"name":pack.name,"release":index.release,"version":pack.version,
            "licence":pack.licence,"size":received,"sha256":checksum});
        cancel.check()?;
        self.consent()?;
        files::publish(&self.root, &pack.locale, Some((unpacked.path(), record)), cancel)
    }
    fn remove(&self, locale: &str) -> Result<()> {
        self.check_write()?;
        files::publish(&self.root, locale, None, &Cancel::new())
    }
}
