//! Transient registrations for document fonts. Only faces introduced by
//! these registrations are eligible for automatic removal.
use super::{FontDb, FontFace};
use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;

struct Registration<'a> {
    db: &'a FontDb,
    faces: HashSet<u32>,
}

impl FontDb {
    /// Register all styles atomically and retain them until the returned
    /// guard is dropped. A second document can share a previously added face.
    #[must_use = "store this registration with the open document"]
    pub fn register_embedded_fonts(&self, files: Vec<(Vec<u8>, String)>) -> impl Send + Sync + '_ {
        let files = files.into_iter().map(|(data, family)| (data, Some(family))).collect();
        let decoded = Self::parse_files(files);
        let mut selected = HashSet::new();
        let mut changed = false;
        // Both operations take the registration lock before the catalog.
        // Parsing and fallback invalidation must stay outside both locks.
        let revision = {
            let mut counts = self.embedded.lock().unwrap_or_else(PoisonError::into_inner);
            let mut catalog = self.faces.write().unwrap_or_else(PoisonError::into_inner);
            let key = |f: &FontFace| (f.family.to_ascii_lowercase(), f.style.to_ascii_lowercase());
            let mut by_name: HashMap<_, _> = catalog.iter().map(|f| (key(f), f.id())).collect();
            for face in decoded {
                let id = *by_name.entry(key(&face)).or_insert_with(|| {
                    let id = face.id();
                    catalog.push(face);
                    counts.insert(id, 0);
                    changed = true;
                    id
                });
                if let Some(count) = counts.get_mut(&id)
                    && selected.insert(id)
                {
                    *count += 1;
                }
            }
            changed.then(|| self.mark_registry_change())
        };
        if let Some(revision) = revision {
            self.expire_fallbacks(revision);
        }
        Registration { db: self, faces: selected }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if self.faces.is_empty() {
            return;
        }
        let (revision, retired) = {
            let mut counts = self.db.embedded.lock().unwrap_or_else(PoisonError::into_inner);
            self.faces.retain(|id| {
                let Some(count) = counts.get_mut(id) else { return false };
                *count -= 1;
                if *count > 0 {
                    return false;
                }
                counts.remove(id);
                true
            });
            if self.faces.is_empty() {
                return;
            }
            self.db.retire_faces(&self.faces)
        };
        self.db.forget_drawings(&self.faces);
        self.db.expire_fallbacks(revision);
        drop(retired);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn last_registration_removes_only_transient_faces_and_live_layouts_still_work() {
        let db = FontDb::with_font_dirs(vec![]);
        let name = "Scoped Test Family";
        let file = || (super::super::BUNDLED[0].to_vec(), name.to_owned());
        let first = db.register_embedded_fonts(vec![file(), file(), (super::super::BUNDLED[0].to_vec(), "Source Sans 3".into())]);
        let second = db.register_embedded_fonts(vec![file()]);
        let face = db.face(name, "Regular");
        let weak = Arc::downgrade(&face);
        assert_eq!(face.family, name);
        let outline = Arc::downgrade(&db.outline(&face, face.glyph_for('T')));
        drop(first);
        assert!(outline.upgrade().is_some());
        assert!(db.has_family(name));
        let generation = db.generation();
        drop(second);
        assert!(outline.upgrade().is_none());
        assert!(db.generation() > generation);
        assert!(!db.has_family(name));
        assert!(db.has_family("Source Sans 3"));
        assert_ne!(face.glyph_for('A'), 0);
        let rendered = db.outline(&face, face.glyph_for('T'));
        let retained_by_cache = Arc::downgrade(&rendered);
        assert!(!rendered.elements().is_empty());
        drop(rendered);
        assert!(retained_by_cache.upgrade().is_none());
        drop(face);
        assert!(weak.upgrade().is_none());
    }
}
