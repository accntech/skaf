//! Standalone backend for the command previews and offline test clients.
use super::{Backend, Cancel, Installed, Mutex, Ordering, Pack, PackCredit, PathBuf, locked};
use std::sync::atomic::AtomicBool;

#[derive(Default)]
pub struct FixedBackend<Directory = Vec<Pack>> {
    pub packs: Directory,
    pub allow_download: NetworkConsent,
    pub installed: Mutex<Vec<Installed>>,
}

#[derive(Default)]
pub struct NetworkConsent {
    enabled: AtomicBool,
    user_required: bool,
}

impl<Directory> FixedBackend<Directory> {
    pub fn require_user_consent(&mut self) {
        self.allow_download.user_required = true;
    }
}

impl FixedBackend {
    pub fn sample() -> Self {
        let rows = [
            ("nl", "Nederlands", 1950, "BSD-3-Clause", true),
            ("ca", "Català", 1480, "GPL-2.0-or-later OR LGPL-2.1-or-later", false),
            ("fr", "Français", 1120, "MPL-2.0", true),
            ("pl", "Polski", 4620, "GPL-2.0-or-later OR LGPL-2.1-or-later OR MPL-1.1 OR Apache-2.0 OR CC-BY-4.0", true),
            ("el", "Ελληνικά", 2310, "MPL-1.1 OR GPL-2.0-or-later OR LGPL-2.1-or-later", true),
            ("sk", "Slovenčina", 2040, "GPL-2.0-only OR LGPL-2.1-only OR MPL-1.1", false),
        ];
        let mut packs: Vec<_> = rows
            .into_iter()
            .map(|(code, title, kb, licence, embedded)| Pack {
                locale: code.to_owned(),
                name: title.to_owned(),
                spelling: true,
                hyphenation: true,
                size: kb * 1000u64,
                version: "0000000".into(),
                licence: licence.into(),
                class: if embedded { "Embeddable" } else { "Download-only" }.into(),
                source: Some("https://github.com/LibreOffice/dictionaries".into()),
                url: format!("https://github.com/storytold/craft-i18n/releases/download/language-packs-2/{code}.tar.zst"),
            })
            .collect();
        packs.sort_by(|a, b| a.locale.cmp(&b.locale));
        Self { packs, ..Default::default() }
    }
}

impl<Directory: AsRef<[Pack]> + Send + Sync> Backend for FixedBackend<Directory> {
    fn has_locale(&self, locale: &str) -> bool {
        locked(&self.installed).iter().any(|pack| pack.locale == locale)
    }
    fn packs_dir(&self) -> Option<PathBuf> {
        None
    }
    fn installed(&self) -> Vec<Installed> {
        locked(&self.installed).clone()
    }
    fn network_on(&self) -> bool {
        self.allow_download.enabled.load(Ordering::Acquire)
    }
    fn enable_network(&self) -> Result<(), String> {
        if self.allow_download.user_required {
            return Err("A user must authorize downloads".into());
        }
        self.allow_download.enabled.store(true, Ordering::Release);
        Ok(())
    }
    fn index(&self) -> Result<Vec<Pack>, String> {
        Ok(self.packs.as_ref().to_vec())
    }
    fn fetch_index(&self, cancel: &Cancel) -> Result<Vec<Pack>, String> {
        cancel.check()?;
        self.index()
    }
    fn remove(&self, locale: &str) -> Result<(), String> {
        locked(&self.installed).retain(|entry| entry.locale != locale);
        Ok(())
    }
    fn install(&self, pack: &Pack, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
        cancel.check()?;
        progress(pack.size, pack.size);
        cancel.check()?;
        let next = Installed {
            path: std::path::Path::new(""),
            credit: PackCredit { licence: pack.licence.as_str(), name: pack.name.as_str() },
            locale: pack.locale.as_str(),
        };
        let mut entries = locked(&self.installed);
        if let Some(current) = entries.iter_mut().find(|p| p.locale == next.locale) {
            next.name.clone_into(&mut current.credit.name);
            next.licence.clone_into(&mut current.credit.licence);
            current.path.clear();
        } else {
            entries.push(next.into_owned());
        }
        Ok(())
    }
}
