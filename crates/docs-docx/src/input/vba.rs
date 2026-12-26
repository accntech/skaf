//! Preserve VBA streams as opaque package parts.
use skaf_docs_model::{Document, interop::VBA_RELATED};
use skaf_docs_opc::{ContentTypes, LazyPackage, NS_RELATIONSHIPS, Rels, dir_of, normalize, rels_path, resolve};
use skaf_docs_xml::{Canonical, Doctype, Options};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    sync::Arc,
};

pub(super) const RELATION: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
const PROJECT: &str = "word/vbaProject.bin";
const PROJECT_TYPE: &str = "application/vnd.ms-office.vbaProject";
const MAX_PROJECT: u64 = 24 << 20;
const MAX_SIDECAR: u64 = 8 << 20;
const MAX_RELATED: usize = 64;
const MAX_RELATIONSHIP_BYTES: u64 = 256 << 10;
const STANDARD_SIDECARS: &[(&str, &str)] = &[
    ("word/vbaData.xml", "application/vnd.ms-word.vbaData+xml"),
    ("word/vbaProjectSignature.bin", "application/vnd.ms-office.vbaProjectSignature"),
    ("word/vbaProjectSignatureAgile.bin", "application/vnd.ms-office.vbaProjectSignatureAgile"),
    ("word/vbaProjectSignatureV3.bin", "application/vnd.ms-office.vbaProjectSignatureV3"),
];

pub(super) fn load(
    pkg: &mut LazyPackage<'_>,
    rels: &Rels,
    types: &ContentTypes,
    macro_enabled: bool,
    files: &mut HashSet<String>,
    doc: &mut Document,
) -> Option<()> {
    if !macro_enabled {
        return None;
    }
    // A broken VBA relationship must not hide the document story. Recognize
    // only the reserved VBA paths and leave unfamiliar package parts to the
    // ordinary inventory check. In particular, never trust a dangling link
    // to claim arbitrary package content.
    let relations_path = rels_path(PROJECT);
    files.insert(normalize(PROJECT));
    files.insert(normalize(&relations_path));
    for &(name, mime) in STANDARD_SIDECARS {
        if types.of(name) == Some(mime) {
            files.insert(normalize(name));
        }
    }
    let valid = rels.all(RELATION).any(|project| {
        project.ty == RELATION && !project.external && project.target.eq_ignore_ascii_case(PROJECT) && within_package("word", &project.target_raw)
    });
    if !valid || types.of(PROJECT) != Some(PROJECT_TYPE) {
        return Some(());
    }
    let Some(canonical) = pkg.canonical(PROJECT) else { return Some(()) };
    let Some(data) = optional_part(pkg, &canonical, MAX_PROJECT)? else { return Some(()) };
    if data.is_empty() {
        return Some(());
    }
    doc.passthrough.insert(PROJECT.to_owned(), Arc::new(data));
    let Some(xml) = optional_part(pkg, &relations_path, MAX_RELATIONSHIP_BYTES)? else { return Some(()) };
    let names = Canonical::new(&[("", NS_RELATIONSHIPS)]);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&names).strict() };
    let Ok(relationships) = options.parse(&xml) else { return Some(()) };
    if relationships.name != "Relationships" {
        return Some(());
    }
    let model_parts: HashSet<_> = rels.list.iter().filter(|r| !r.external).map(|r| normalize(&r.target)).collect();
    let mut seen = HashMap::<String, String>::new();
    let mut links = HashSet::new();
    let mut manifest = String::new();
    for rel in relationships.children("Relationship") {
        let (Some(ty), Some(raw)) = (rel.attr("Type").filter(|s| safe_field(s)), rel.attr("Target").filter(|s| safe_field(s))) else { continue };
        let base = dir_of(&canonical);
        if rel.attr("Id").is_none_or(|id| !safe_field(id))
            || rel.attr("TargetMode").is_some_and(|mode| !mode.eq_ignore_ascii_case("Internal"))
            || !within_package(base, raw)
        {
            continue;
        }
        let target = resolve(base, raw);
        let Some((name, mime)) = sidecar(pkg, types, &model_parts, &target) else { continue };
        let key = normalize(&name);
        // Never read or emit excess attachments. Recognize them as
        // sidecars so the package inventory does not retry a less bounded reader.
        if links.len() >= MAX_RELATED {
            files.insert(key);
            continue;
        }
        if !links.insert((ty, key.clone())) {
            continue;
        }
        let package_name = if let Some(old) = seen.get(&key) {
            old
        } else {
            files.insert(key.clone());
            let Some(bytes) = optional_part(pkg, &name, MAX_SIDECAR)? else { continue };
            if bytes.is_empty() {
                continue;
            }
            doc.passthrough.insert(name.clone(), Arc::new(bytes));
            seen.entry(key).or_insert(name)
        };
        writeln!(&mut manifest, "{ty}\t{package_name}\t{mime}").ok()?;
    }
    if !manifest.is_empty() {
        doc.passthrough.insert(VBA_RELATED.to_owned(), Arc::new(manifest.into_bytes()));
    }
    Some(())
}

fn optional_part(pkg: &mut LazyPackage<'_>, name: &str, limit: u64) -> Option<Option<Vec<u8>>> {
    match pkg.read_optional_limited(name, limit) {
        Ok(data) => Some(data),
        Err(error) if !error.is_limit() => Some(None),
        Err(_) => None,
    }
}

fn sidecar<'a>(pkg: &LazyPackage<'_>, types: &'a ContentTypes, model_parts: &HashSet<String>, target: &str) -> Option<(String, &'a str)> {
    let path = pkg.canonical(target)?;
    let name = normalize(&path);
    let base = name.strip_prefix("word/")?;
    if !safe_field(&path)
        || base.split('/').any(|p| p.is_empty() || matches!(p, "." | ".." | "_rels"))
        || base.ends_with(".rels")
        || model_parts.contains(&name)
        || super::ALLOWED.iter().any(|generated| generated.eq_ignore_ascii_case(&path))
    {
        return None;
    }
    let mime = types.of(&path)?;
    safe_field(mime).then_some((path, mime))
}

// OPC permits references such as ../WORD/part.bin. Reject only parent steps
// that would move above the package root before resolving the target.
fn within_package(base: &str, raw: &str) -> bool {
    if !safe_field(raw) || raw.starts_with("//") || raw.contains(['\\', '%', '#', '?']) || raw.contains("://") {
        return false;
    }
    let mut depth = if raw.starts_with('/') { 0 } else { base.split('/').filter(|s| !s.is_empty()).count() };
    for part in raw.split('/') {
        match part {
            ".." if depth == 0 => return false,
            ".." => depth -= 1,
            "" | "." => {}
            _ => depth += 1,
        }
    }
    true
}

fn safe_field(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_archive::{Compression, Writer};

    #[test]
    fn direct_import_retains_vba_without_parsing_its_bytes() {
        let mut package = Writer::new();
        let document = format!("<w:document xmlns:w=\"{}\"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>", super::super::NS);
        let relns = "http://schemas.openxmlformats.org/package/2006/relationships";
        let relationships = format!(
            "<Relationships xmlns=\"{relns}\"><Relationship Id=\"rIdVba\" Type=\"{RELATION}\" Target=\"/WORD/vbaProject.bin\"/></Relationships>"
        );
        let sidecar_relation = "http://schemas.microsoft.com/office/2006/relationships/wordVbaData";
        let sidecar_mime = "application/vnd.ms-word.vbaData+xml";
        let children = format!(
            "<Relationships xmlns=\"{relns}\"><Relationship Id=\"rId1\" Type=\"{sidecar_relation}\" Target=\"vbaData.xml\"/></Relationships>"
        );
        let flavor = crate::Flavor::MacroDocument;
        let types = format!(
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"bin\" ContentType=\"{PROJECT_TYPE}\"/><Override PartName=\"/word/document.xml\" ContentType=\"{}\"/><Override PartName=\"/word/vbaData.xml\" ContentType=\"{sidecar_mime}\"/></Types>",
            flavor.main_content_type()
        );
        let vba_data = &[0xff, 0xfe, 0x00, 0x00];
        for (part, bytes) in [
            ("[Content_Types].xml", types.as_bytes()),
            ("word/document.xml", document.as_bytes()),
            ("word/_rels/document.xml.rels", relationships.as_bytes()),
            ("WORD/vbaproject.bin", &b"Opaque project"[..]),
            ("WORD/_rels/vbaproject.bin.rels", children.as_bytes()),
            ("word/vbaData.xml", vba_data.as_slice()),
        ] {
            package.add(part, bytes, Compression::Deflated).unwrap();
        }
        let package = package.finish().unwrap();
        let doc = super::super::read(&package).expect("macro package should take native path");
        assert_eq!(doc.passthrough[PROJECT].as_slice(), b"Opaque project");
        assert_eq!(doc.passthrough["word/vbaData.xml"].as_slice(), vba_data);
        assert_eq!(doc.passthrough[VBA_RELATED].as_slice(), format!("{sidecar_relation}\tword/vbaData.xml\t{sidecar_mime}\n").as_bytes(),);
    }
}
