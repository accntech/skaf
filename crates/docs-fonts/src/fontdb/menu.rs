//! Font menu projections. Keep font file access outside the menu code.
use super::catalog::{FamilySetMemo, display_order, loaded_names};
#[cfg(not(target_arch = "wasm32"))]
use super::names::{style_italic, style_weight};
use super::{FontDb, LocalName, name_language_matches};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};

#[derive(Default)]
struct Styles {
    primary: Vec<(bool, f32, String)>,
    alternate: Vec<(bool, f32, String)>,
}

impl Styles {
    fn matching(&mut self, family: &str, primary: &str, legacy: &str) -> Option<&mut Vec<(bool, f32, String)>> {
        if family.eq_ignore_ascii_case(primary) {
            Some(&mut self.primary)
        } else if self.primary.is_empty() && family.eq_ignore_ascii_case(legacy) {
            Some(&mut self.alternate)
        } else {
            None
        }
    }

    fn finish(self) -> Vec<String> {
        let mut entries = if self.primary.is_empty() { self.alternate } else { self.primary };
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
        entries.dedup_by(|a, b| a.2 == b.2);
        entries.into_iter().map(|(_, _, name)| name).collect()
    }
}

impl FontDb {
    /// Return distinct family names, including legacy family subdivisions.
    pub fn families(&self) -> Vec<String> {
        self.menu_names(None)
    }

    /// Substitute UI translations before ordering the entries for display.
    pub fn families_in(&self, lang: &str) -> Vec<String> {
        let localized = self.localized_names(lang).into_iter().map(|(key, name)| (key.to_lowercase(), name)).collect();
        self.menu_names(Some(localized))
    }

    fn menu_names(&self, translated: Option<HashMap<String, String>>) -> Vec<String> {
        let mut labels = Vec::new();
        let mut seen = HashSet::new();
        let mut record = |name: &str| {
            if seen.insert(name.to_ascii_lowercase()) {
                labels.push(translated.as_ref().and_then(|lookup| lookup.get(&name.to_lowercase())).cloned().unwrap_or_else(|| name.to_owned()));
            }
        };
        for face in self.read_faces().iter() {
            record(&face.family);
            record(&face.legacy_family);
        }
        #[cfg(not(target_arch = "wasm32"))]
        for face in self.read_catalog().iter() {
            record(&face.family);
            record(&face.legacy);
        }
        display_order(labels)
    }

    /// Visit translations in resolution order and stop on the first result.
    fn translations<T>(&self, mut inspect: impl FnMut(&LocalName) -> Option<T>) -> Option<T> {
        for entry in self.read_faces().iter() {
            if let Some(value) = entry.local_names.iter().find_map(&mut inspect) {
                return Some(value);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        for entry in self.read_catalog().iter() {
            if let Some(value) = entry.local.iter().find_map(&mut inspect) {
                return Some(value);
            }
        }
        None
    }

    pub fn localized_names(&self, lang: &str) -> Vec<(String, String)> {
        let mut represented = HashSet::new();
        let mut labels = Vec::new();
        self.translations::<()>(|item| {
            if name_language_matches(lang, &item.lang) && represented.insert(item.english.to_ascii_lowercase()) {
                labels.push((item.english.clone(), item.name.clone()));
            }
            None
        });
        labels
    }

    pub fn english_family(&self, family: &str) -> Option<String> {
        self.translations(|entry| entry.name.eq_ignore_ascii_case(family).then(|| entry.english.clone()))
    }

    pub fn east_asian_families(&self) -> Vec<String> {
        let mut labels = Vec::new();
        for face in self.read_faces().iter() {
            if face.is_east_asian() {
                labels.push(face.family.clone());
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        for entry in self.read_catalog().iter() {
            if entry.east_asian {
                labels.push(entry.family.clone());
            }
        }
        display_order(labels)
    }

    fn styles_for(&self, family: &str) -> Vec<String> {
        let mut choices = Styles::default();
        for face in self.read_faces().iter() {
            if !face.style.contains('{')
                && let Some(list) = choices.matching(family, &face.family, &face.legacy_family)
            {
                list.push((face.italic, face.weight, face.style.clone()));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut names = HashSet::new();
            for (tier, entries) in [(true, &choices.primary), (false, &choices.alternate)] {
                names.extend(entries.iter().map(|(_, _, label)| (tier, label.to_ascii_lowercase())));
            }
            for entry in self.read_catalog().candidates(family) {
                let tier = entry.family.eq_ignore_ascii_case(family);
                if let Some(list) = choices.matching(family, &entry.family, &entry.legacy)
                    && names.insert((tier, entry.style.to_ascii_lowercase()))
                {
                    list.push((style_italic(&entry.style), style_weight(&entry.style), entry.style.clone()));
                }
            }
        }
        choices.finish()
    }

    /// Prefer typographic names over legacy groups and translated aliases.
    pub fn styles(&self, family: &str) -> Vec<String> {
        let entries = self.styles_for(family);
        if !entries.is_empty() {
            return entries;
        }
        self.english_family(family).map(|name| self.styles_for(&name)).unwrap_or_default()
    }

    fn stamp(&self) -> (u64, usize, u32) {
        let (count, rev) = self.face_snapshot();
        #[cfg(not(target_arch = "wasm32"))]
        let scan = self.catalog_gen.load(super::Ordering::Acquire);
        #[cfg(target_arch = "wasm32")]
        let scan = 0;
        (rev, count, scan)
    }

    pub(crate) fn family_set(&self) -> Arc<HashSet<String>> {
        #[cfg(not(target_arch = "wasm32"))]
        self.initialize_catalog();
        let key = self.stamp();
        let lock = || self.family_set.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(hit) = lock().as_ref().filter(|memo| memo.key == key) {
            return hit.set.clone();
        }
        // No cache mutex during metadata discovery or the initial directory scan.
        let mut names = HashSet::new();
        for face in self.read_faces().iter() {
            names.extend(loaded_names(face).map(str::to_ascii_lowercase));
        }
        #[cfg(not(target_arch = "wasm32"))]
        for entry in self.read_catalog().iter() {
            names.extend(entry.aliases().map(str::to_ascii_lowercase));
            names.extend(entry.local.iter().map(|alias| alias.name.to_ascii_lowercase()));
        }
        let result = Arc::new(names);
        if key == self.stamp() {
            let mut memo = lock();
            if let Some(hit) = memo.as_ref().filter(|v| v.key == key) {
                return hit.set.clone();
            }
            *memo = Some(FamilySetMemo { key, set: result.clone() });
        }
        result
    }
}
