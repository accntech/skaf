use std::collections::HashSet;

use super::face::{FALLBACK_FAMILY, FontBytes, FontFace};
#[cfg(not(target_arch = "wasm32"))]
use super::fallback_data::read_fallback_file;
#[cfg(not(target_arch = "wasm32"))]
use super::names::{MAX_FILE_FACES, enumerate_faces};
use super::names::{base_style, last_resort_face, norm, style_italic, style_weight};
use super::{Arc, FontDb, MetadataProvider};

fn style_distance(weight: f32, italic: bool, target_weight: f32, target_italic: bool) -> f32 {
    (weight - target_weight).abs() + if italic == target_italic { 0.0 } else { 1000.0 }
}

impl FontDb {
    /// Resolve a typographic family, legacy family, full name or PostScript name.
    /// Unavailable families fall back to a bundled face.
    pub fn face(&self, family: &str, style: &str) -> Arc<FontFace> {
        self.resolve_name(family, style)
            .or_else(|| {
                let english = self.english_family(family)?;
                if english.eq_ignore_ascii_case(family) {
                    return None;
                }
                self.resolve_name(&english, style)
            })
            .or_else(|| self.find(FALLBACK_FAMILY, style))
            .or_else(|| self.find(FALLBACK_FAMILY, "Regular"))
            .or_else(|| self.read_faces().first().cloned())
            .unwrap_or_else(last_resort_face)
    }

    fn resolve_name(&self, name: &str, style: &str) -> Option<Arc<FontFace>> {
        self.find(name, style).or_else(|| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.load_cataloged(name);
                // A concurrent lookup may have loaded the name while this lookup waited.
                self.find(name, style)
            }
            #[cfg(target_arch = "wasm32")]
            None
        })
    }

    /// A regular face suitable for a font menu entry. Preview files are temporary.
    pub fn preview_face(&self, family: &str) -> Option<Arc<FontFace>> {
        if let Some(face) = self.find(family, "Regular") {
            return Some(face);
        }
        let english = self.english_family(family).filter(|alias| !alias.eq_ignore_ascii_case(family));
        if let Some(entry) = english.as_deref().and_then(|name| self.find(name, "Regular")) {
            return Some(entry);
        }
        #[cfg(not(target_arch = "wasm32"))]
        for key in std::iter::once(family).chain(english.as_deref()) {
            if let Some(face) = self.unshared_face(key) {
                return Some(face);
            }
        }
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn unshared_face(&self, family: &str) -> Option<Arc<FontFace>> {
        let (path, name, style) = {
            let catalog = self.read_catalog();
            let best = |legacy: bool| {
                catalog
                    .candidates(family)
                    .filter(|entry| {
                        let name = if legacy { &entry.legacy } else { &entry.family };
                        name.eq_ignore_ascii_case(family)
                    })
                    .min_by_key(|entry| {
                        let style = entry.style.as_str();
                        if matches!(norm(style).as_str(), "regular" | "normal" | "book" | "roman") {
                            return -1;
                        }
                        style_distance(style_weight(style), style_italic(style), 400.0, false) as i32
                    })
            };
            let entry = best(false).or_else(|| best(true))?;
            (entry.path.clone(), entry.family.clone(), entry.style.clone())
        };
        let bytes = Arc::new(read_fallback_file(&path)?);
        let metadata = enumerate_faces(&bytes, MAX_FILE_FACES)
            .into_iter()
            .find(|item| item.family.eq_ignore_ascii_case(&name) && item.style.eq_ignore_ascii_case(&style))?;
        metadata.open(FontBytes::Owned(bytes)).map(Arc::new)
    }

    /// Total bytes of registered font files, counting shared bytes once and excluding built-ins.
    pub fn loaded_font_bytes(&self) -> usize {
        let mut counted = HashSet::new();
        self.read_faces()
            .iter()
            .filter_map(|face| match &face.bytes {
                FontBytes::Owned(bytes) if counted.insert(Arc::as_ptr(bytes)) => Some(bytes.len()),
                _ => None,
            })
            .fold(0, usize::saturating_add)
    }

    /// Whether a family or face name is present in the database or system catalog.
    pub fn has_family(&self, family: &str) -> bool {
        // A bundled font can resolve before a native directory scan. Once
        // indexed, use the same aliases as the font menu and avoid walking
        // every face for each substitute in a Word family list.
        #[cfg(not(target_arch = "wasm32"))]
        if self.cataloged.get().is_none() && self.is_loaded(family) {
            return true;
        }
        let names = self.family_set();
        if family.bytes().any(|byte| byte.is_ascii_uppercase()) { names.contains(&family.to_ascii_lowercase()) } else { names.contains(family) }
    }

    /// Whether the name resolves among the loaded faces.
    pub fn is_loaded(&self, family: &str) -> bool {
        let loaded = self.read_faces();
        for entry in loaded.iter() {
            if entry.named(family) {
                return true;
            }
        }
        false
    }

    /// Variable-font axis tags, labels, minima, defaults and maxima, in font order.
    pub fn axes(&self, family: &str, style: &str) -> Vec<(String, String, f32, f32, f32)> {
        let face = self.face(family, base_style(style));
        let Some(font) = face.skrifa() else { return Vec::new() };
        let mut axes = Vec::new();
        for axis in font.axes().iter() {
            let tag_bytes = axis.tag().to_be_bytes();
            let tag = String::from_utf8_lossy(&tag_bytes);
            let label = font.localized_strings(axis.name_id()).english_or_first().map_or_else(|| tag.to_string(), |name| name.to_string());
            axes.push((tag.into_owned(), label, axis.min_value(), axis.default_value(), axis.max_value()));
        }
        axes
    }

    pub(super) fn find(&self, family: &str, style: &str) -> Option<Arc<FontFace>> {
        if let Some((label, settings)) = style.split_once('{') {
            let registered = self
                .read_faces()
                .iter()
                .find(|face| face.style == style && (face.family.eq_ignore_ascii_case(family) || face.legacy_family.eq_ignore_ascii_case(family)))
                .cloned();
            return registered.or_else(|| self.variation(family, style, label, settings));
        }
        let mut best = Match::default();
        let mut target = None;
        let folded = norm(style);
        for face in self.read_faces().iter() {
            if face.family.eq_ignore_ascii_case(family) || face.legacy_family.eq_ignore_ascii_case(family) {
                let tier = if face.family.eq_ignore_ascii_case(family) { 0 } else { 2 };
                if face.style == style || face.style.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).eq(folded.chars()) {
                    if tier == 0 {
                        return Some(Arc::clone(face));
                    }
                    best.offer(tier, 0., face);
                } else {
                    let (weight, italic) = *target.get_or_insert_with(|| (style_weight(style), style_italic(style)));
                    best.offer(tier + 1, style_distance(face.weight, face.italic, weight, italic), face);
                }
            } else if face.full_name.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(family)) {
                best.offer(4, 0., face);
            } else if face.postscript.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(family)) {
                best.offer(5, 0., face);
            }
        }
        best.face
    }
}

/// Lower ranks win. Within a rank preserve registration order on equal distance.
#[derive(Default)]
struct Match {
    rank: u8,
    distance: f32,
    face: Option<Arc<FontFace>>,
}
impl Match {
    fn offer(&mut self, rank: u8, distance: f32, face: &Arc<FontFace>) {
        if self.face.is_none() || rank.cmp(&self.rank).then_with(|| distance.total_cmp(&self.distance)).is_lt() {
            self.rank = rank;
            self.distance = distance;
            self.face = Some(Arc::clone(face));
        }
    }
}
