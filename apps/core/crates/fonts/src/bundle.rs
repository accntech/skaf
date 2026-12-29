//! Description of a bundled face. Multiple collection entries can share the same bytes.
#[derive(Clone, Copy)]
pub struct EmbeddedFace {
    pub family: &'static str,
    pub style: &'static str,
    pub bytes: &'static [u8],
    pub role: Option<&'static str>,
    pub index: u32,
    pub scripts: &'static [&'static str],
}

impl EmbeddedFace {
    pub const fn new(family: &'static str, style: &'static str, scripts: &'static [&'static str], bytes: &'static [u8]) -> Self {
        Self { role: None, bytes, index: 0, family, scripts, style }
    }

    #[must_use]
    pub const fn with_index(mut self, index: u32) -> Self {
        self.index = index;
        self
    }

    pub fn name(&self) -> String {
        [self.family, self.style].join(" ")
    }

    pub fn has_script(&self, tag: &str) -> bool {
        font_pack::supports_script(self.scripts, tag)
    }

    pub fn covers(&self, character: char) -> bool {
        use skrifa::{FontRef, MetadataProvider as _};
        FontRef::from_index(self.bytes, self.index).is_ok_and(|font| font.charmap().map(character).is_some())
    }

    pub fn is_cjk(&self) -> bool {
        self.scripts.iter().any(|s| matches!(s.split('-').next(), Some("Hani" | "Jpan" | "Kore" | "Hant" | "Hans")))
    }

    pub fn weight(&self) -> u16 {
        let mut normalized = String::with_capacity(self.style.len());
        normalized.extend(self.style.chars().filter(|ch| !matches!(*ch, ' ' | '-')).map(|ch| ch.to_ascii_lowercase()));
        let has = |suffix: &str| normalized.contains(suffix);
        if has("ultralight") || has("extralight") {
            return 200;
        }
        if has("demibold") || has("semibold") {
            return 600;
        }
        if has("ultrabold") || has("extrabold") {
            return 800;
        }
        match () {
            _ if has("thin") => 100,
            _ if has("light") => 300,
            _ if has("medium") => 500,
            _ if has("bold") => 700,
            _ if has("heavy") || has("black") => 900,
            _ => 400,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EmbeddedFace;
    #[test]
    fn a_collection_slot_is_respected_during_coverage_checks() {
        let inter = EmbeddedFace::new("Inter", "Regular", &["Latn"], font_pack::INTER_REGULAR);
        assert!(inter.covers('A'));
        assert!(!inter.with_index(1).covers('A'));
    }

    #[test]
    fn collection_face_uses_script_boundaries_and_compound_style_names() {
        const FACE: EmbeddedFace = EmbeddedFace::new("Harbor", "Semi-Bold Italic", &["Hant-HK", "Latn"], &[]).with_index(7);
        assert!(FACE.is_cjk() && FACE.has_script("Hant") && FACE.has_script("Hant-HK"));
        assert!(!FACE.has_script("Han") && !FACE.has_script("Hant-TW"));
        assert_eq!(FACE.index, 7);
        assert_eq!(FACE.name(), "Harbor Semi-Bold Italic");
        for (style, expected) in [("Semi-Bold Italic", 600), ("Ultra Light", 200), ("Book", 400), ("extraBold", 800), ("BLACK", 900), ("Medium", 500)]
        {
            assert_eq!(EmbeddedFace { style, ..FACE }.weight(), expected);
        }
    }
}
