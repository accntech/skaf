//! Inventory package-owned XML stores and extension parts without interpreting
//! their payloads. Only follow internal edges, with one read per canonical name.
use super::*;
use skaf_docs_model::interop::{CUSTOM_XML_ROOTS, EMBEDDED_PARTS, UNMODELLED_ROOTS};
use skaf_docs_opc::{ContentTypes, Rel, normalize, rels_path};
use std::{
    collections::{HashSet, VecDeque},
    fmt::Write,
    sync::Arc,
};

fn token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}
fn path_allowed(name: &str) -> bool {
    token(name)
        && !name.contains(['%', '?', ':', '#', '\\'])
        && name.split('/').all(|part| !part.is_empty() && !part.ends_with([' ', '.']) && !part.eq_ignore_ascii_case("_rels"))
        && !normalize(name).contains("vba")
        && !name.ends_with(".rels")
}

#[derive(Default)]
pub(super) struct Roots {
    queue: VecDeque<String>,
    custom: String,
    other: String,
    count: usize,
}

impl Roots {
    pub(super) fn accept(&mut self, rel: &Rel, body: bool) -> Option<bool> {
        if body && rel.kind() == "fontTable" && !rel.target.eq_ignore_ascii_case(FONTS) {
            return None;
        }
        let custom = rel.kind() == "customXml";
        let auxiliary = if body {
            rel.ty == "http://schemas.microsoft.com/office/2006/relationships/keyMapCustomizations" && rel.target == "word/customizations.xml"
        } else {
            rel.ty == "http://schemas.openxmlformats.org/officedocument/2006/relationships/metadata/core-properties"
                && rel.target.strip_prefix("docProps/core").and_then(|s|s.strip_suffix(".xml")).is_some_and(|n|n.parse::<u16>().is_ok())
        };
        if !auxiliary && !custom
            && !(body && rel.kind() == "fontTable")
            && !matches!(rel.kind(), "webSettings" | "stylesWithEffects" | "people" | "thumbnail" | "webextensiontaskpanes")
            && !rel.ty.starts_with("urn:")
        {
            return Some(false);
        }
        if rel.external {
            return custom.then_some(true);
        }
        if !token(&rel.ty) || !path_allowed(&rel.target) || self.count == 512 {
            return None;
        }
        self.count += 1;
        if body && rel.kind() == "fontTable" {
            self.queue.push_back(rel.target.clone());
            return Some(true);
        }
        let manifest = if custom { &mut self.custom } else { &mut self.other };
        writeln!(manifest, "{}\t{}\t{}", if body { "D" } else { "P" }, crate::strict::relationship(&rel.ty), rel.target).ok()?;
        self.queue.push_back(rel.target.clone());
        Some(true)
    }

    pub(super) fn load(
        mut self,
        pkg: &mut LazyPackage<'_>,
        types: Option<&ContentTypes>,
        doc: &mut Document,
        files: &mut HashSet<String>,
    ) -> Option<()> {
        if self.queue.is_empty() {
            return Some(());
        }
        let mut seen = HashSet::new();
        let mut manifest = String::new();
        let mut left = 32_u64 << 20;
        let mut links = 0;
        while let Some(requested) = self.queue.pop_front() {
            let Some(name) = pkg.canonical(&requested) else { continue };
            let key = normalize(&name);
            if !seen.insert(key.clone()) {
                continue;
            }
            if !path_allowed(&name) || !files.insert(key) || doc.passthrough.contains_key(&name) {
                return None;
            }
            let font_table = name.eq_ignore_ascii_case(FONTS);
            let mime = if font_table {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"
            } else {
                types.and_then(|ct| ct.of(&name)).or_else(|| match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
                    "xml" => Some("application/xml"),
                    "ttf" | "otf" => Some("application/x-font-ttf"),
                    "odttf" => Some("application/vnd.openxmlformats-officedocument.obfuscatedFont"),
                    _ => None,
                })?
            };
            if !token(mime) || mime.to_ascii_lowercase().contains("vba") {
                return None;
            }
            let bytes = pkg.read_limited(&name, left.min(16 << 20)).ok()??;
            let bytes = if font_table || name.eq_ignore_ascii_case("word/stylesWithEffects.xml") || name.eq_ignore_ascii_case("word/webSettings.xml")
            {
                crate::strict::retained(bytes)?
            } else {
                bytes
            };
            left = left.checked_sub(bytes.len() as u64)?;
            if font_table {
                let ns = Canonical::new(parts::PREFIXES);
                let table = Options { doctype: Doctype::Reject, ..Options::canonical(&ns).strict() }.parse(&bytes).ok()?;
                if table.name != "w:fonts" {
                    return None;
                }
                let mut families = HashSet::new();
                for font in table.children("w:font") {
                    if font.child("w:family").and_then(|c| c.attr("w:val")) != Some("roman") {
                        continue;
                    }
                    for family in font.attr("w:name").unwrap_or("").split(';').map(str::trim).filter(|s| !s.is_empty()) {
                        if family.len() > 1024 || families.len() >= 4096 {
                            return None;
                        }
                        if families.insert(family) {
                            doc.settings.roman_fonts.push(family.to_owned());
                        }
                    }
                }
            }
            if name.eq_ignore_ascii_case(metadata::BIB_ITEM) && bytes.windows(13).any(|chunk| chunk == b"/bibliography") {
                match crate::read_sources(&bytes) {
                    Ok(decoded) => {
                        metadata::bibliography(pkg, doc, files, &bytes, decoded)?;
                        continue;
                    }
                    Err(crate::DocxError::NotWord(_)) => (),
                    Err(_) => return None,
                }
            }
            writeln!(manifest, "P\t{name}\t{mime}").ok()?;
            doc.passthrough.insert(name.clone(), Arc::new(bytes));
            let index = rels_path(&name);
            if !pkg.has(&index) {
                continue;
            }
            files.insert(normalize(&index));
            let relations = pkg.rels(&name).ok()?;
            let mut ids = HashSet::new();
            for r in &relations.list {
                links += 1;
                if links > 4096 || !token(&r.ty) || !token(&r.id) || !token(&r.target) || !ids.insert(&r.id) {
                    return None;
                }
                if font_table && (r.external || r.kind() != "font") {
                    return None;
                }
                let mut dest = r.target.as_str();
                let actual;
                let mode = if r.external {
                    if !skaf_docs_model::link::is_safe_href(&r.target) {
                        return None;
                    }
                    "E"
                } else {
                    if !pkg.has(&r.target) {
                        continue;
                    }
                    if !path_allowed(&r.target) {
                        return None;
                    }
                    actual = pkg.canonical(&r.target)?;
                    dest = &actual;
                    self.queue.push_back(actual.clone());
                    "I"
                };
                writeln!(manifest, "R\t{name}\t{}\t{}\t{}\t{mode}", r.id, crate::strict::relationship(&r.ty), dest).ok()?;
                if manifest.len() > 2 << 20 {
                    return None;
                }
            }
        }
        // A store link can be stale. Never re-emit an unresolved root.
        for (key, rows) in [(CUSTOM_XML_ROOTS, self.custom), (UNMODELLED_ROOTS, self.other)] {
            let mut valid = String::new();
            for line in rows.lines() {
                if let Some((_, dest)) = line.rsplit_once('\t')
                    && let Some(name) = pkg.canonical(dest)
                    && doc.passthrough.contains_key(&name)
                {
                    let (prefix, _) = line.rsplit_once('\t')?;
                    writeln!(valid, "{prefix}\t{name}").ok()?;
                }
            }
            if !valid.is_empty() {
                doc.passthrough.insert(key.into(), Arc::new(valid.into_bytes()));
            }
        }
        if !manifest.is_empty() {
            doc.passthrough.insert(EMBEDDED_PARTS.into(), Arc::new(manifest.into_bytes()));
        }
        // Properties left over from deleted stores are not live roots.
        for name in pkg.names() {
            if name.starts_with("customxml/") && !metadata::is_fit_part(name) {
                files.insert(name.to_owned());
            }
        }
        Some(())
    }
}
