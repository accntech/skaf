//! Regional defaults for new pages, localized values, and proofing.
use std::borrow::Cow;

use skaf_docs_geom::{Region, Unit};
use skaf_docs_model::Document;

use super::super::Session;

impl Session {
    pub(crate) fn blank_document(&self) -> Document {
        blank_document(&self.active_region())
    }

    pub fn format_length(&self, pt: f32) -> String {
        let region = self.active_region();
        let units = self.prefs.units.unwrap_or_else(|| region.units());
        region.format(units, pt)
    }

    pub fn units(&self) -> Unit {
        match self.prefs.units {
            Some(unit) => unit,
            None => self.active_region().units(),
        }
    }

    pub fn region(&self) -> Region {
        self.active_region().into_owned()
    }

    pub fn region_english(&self) -> Option<String> {
        let region = self.active_region();
        if region.language != "en" || region.territory == "US" {
            return None;
        }
        proofing_language("en", &region)
    }

    pub fn region_spanish(&self) -> String {
        let region = self.active_region();
        match region.language.as_str() {
            "es" | "spa" => proofing_language("es", &region).unwrap_or_else(default_spanish),
            _ => default_spanish(),
        }
    }

    fn active_region(&self) -> Cow<'_, Region> {
        if let Some(tag) = self.prefs.region.as_deref() { Cow::Owned(Region::from_tag(tag)) } else { Cow::Borrowed(&self.system_region) }
    }
}

pub(crate) fn blank_document(region: &Region) -> Document {
    let mut document = Document::new();
    let page = crate::io::region_page(region);
    document.last_section.page_w = page.page_w;
    document.last_section.page_h = page.page_h;
    document
}

fn default_spanish() -> String {
    "es-ES".into()
}

fn proofing_language(language: &str, region: &Region) -> Option<String> {
    if region.territory.is_empty() {
        return None;
    }
    let mut tag = String::with_capacity(language.len() + 1 + region.territory.len());
    tag.push_str(language);
    tag.push('-');
    tag.push_str(&region.territory);
    skaf_docs_proof::lang::normalize_tag(&tag)
}
