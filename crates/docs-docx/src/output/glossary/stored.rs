//! Original glossary parts live under a dedicated package directory. The
//! directory and its links are checked again when saving a recovered document.
use skaf_docs_model::{BuildingBlock, Document};
use skaf_docs_opc::{PackageOut, Rel, RelOut, Rels, RelsOut, normalize, relative, rels_path};
use skaf_docs_xml::{Doctype, El, Node, Options, Writer};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hasher};
use std::io;
use std::sync::Arc;

pub(crate) const RECORD: &str = "skaf:docx.glossary";
pub(crate) const GENERATED: &str = "word/glossary.xml";
pub(crate) const RELATION: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/glossaryDocument";
pub(crate) const MAX_FILES: usize = 64;
pub(crate) const MAX_PART: u64 = 8 << 20;
const XML_LIMIT: usize = 8 << 20;
const XML_NAMESPACES: &[&str] = &[
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
    "http://schemas.microsoft.com/office/word/2012/wordml",
    "http://schemas.microsoft.com/office/word/2015/wordml/symex",
    "http://schemas.microsoft.com/office/word/2018/wordml/cex",
    "http://schemas.microsoft.com/office/word/2023/wordml/word16du",
];

fn token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

pub(crate) fn part_path(path: &str) -> bool {
    let lower = normalize(path);
    if lower == GENERATED {
        return token(path) && !path.starts_with('/');
    }
    lower.starts_with("word/glossary/")
        && token(path)
        && !path.contains(['\\', ':', '%', '#', '?'])
        && !lower.ends_with(".rels")
        && !lower.contains("vba")
        && path.split('/').all(|seg| !seg.is_empty() && !seg.eq_ignore_ascii_case("_rels") && !seg.ends_with(['.', ' ']))
}

pub(crate) fn rels_part(path: &str) -> Option<String> {
    let (dir, leaf) = path.rsplit_once('/')?;
    let dir = dir.strip_suffix("/_rels")?;
    let part = format!("{dir}/{}", leaf.strip_suffix(".rels")?);
    part_path(&part).then_some(part)
}

pub(crate) fn mime_allowed(mime: &str) -> bool {
    token(mime) && mime.contains('/') && !mime.to_ascii_lowercase().contains("vba")
}

pub(crate) fn media_path(path: &str) -> bool {
    let lower = normalize(path);
    let Some(name) = lower.strip_prefix("word/media/") else { return false };
    token(path)
        && !path.starts_with('/')
        && !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

pub(crate) fn retains_key(doc: &Document, path: &str) -> bool {
    path == RECORD || part_path(path) || rels_part(path).is_some() || (doc.passthrough.contains_key(RECORD) && media_path(path))
}

pub(crate) fn links(data: &[u8], owner: &str, mut exists: impl FnMut(&str) -> bool) -> Option<(Rels, RelsOut, bool)> {
    let root = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(data).ok()?;
    if root.name != "Relationships" || root.attr("xmlns").is_some_and(|v| v != "http://schemas.openxmlformats.org/package/2006/relationships") {
        return None;
    }
    let src = Rels::parse(data, owner);
    let mut dest = RelsOut::default();
    let mut ids = HashSet::new();
    for relation in &src.list {
        if ids.len() == 256 {
            return None;
        }
        if relation.kind() == "glossaryDocument" || !usable_link(relation, &mut exists) || !ids.insert(relation.id.as_str()) {
            continue;
        }
        dest.items.push(RelOut {
            id: relation.id.clone(),
            ty: relation.ty.clone(),
            target: if relation.external { relation.target.clone() } else { relative(owner, &relation.target) },
            external: relation.external,
        });
    }
    // A second parse travels through the exact filtered relationships we can
    // preserve. Skipped records must not be visible to the story parser.
    if dest.items.len() == src.list.len() && src.list.len() == root.elements().count() {
        return Some((src, dest, true));
    }
    Some((Rels::parse(&dest.to_xml(), owner), dest, false))
}

fn usable_link(rel: &Rel, exists: &mut impl FnMut(&str) -> bool) -> bool {
    if !token(&rel.id) || !token(&rel.ty) || !token(&rel.target_raw) || rel.ty.to_ascii_lowercase().contains("vba") {
        return false;
    }
    if rel.external {
        return matches!(rel.kind(), "hyperlink" | "image") && skaf_docs_model::link::is_safe_href(&rel.target);
    }
    if rel.target_raw.contains(['\\', ':', '%', '#', '?']) {
        return false;
    }
    (part_path(&rel.target) && (rel.kind() == "image" || exists(&rel.target)))
        || (rel.kind() == "styles" && rel.target == "word/styles.xml")
        || (rel.kind() == "numbering" && rel.target == "word/numbering.xml")
        || (rel.kind() == "image" && media_path(&rel.target))
}

struct Fingerprint {
    remaining: usize,
    hash: DefaultHasher,
}
impl io::Write for Fingerprint {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.remaining = self.remaining.checked_sub(data.len()).ok_or_else(|| io::Error::other("glossary comparison limit exceeded"))?;
        self.hash.write(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn fingerprint(entries: &[BuildingBlock]) -> Option<u64> {
    let mut writer = Fingerprint { remaining: 16 << 20, hash: DefaultHasher::new() };
    serde_json::to_writer(&mut writer, entries).ok()?;
    Some(writer.hash.finish())
}

pub(crate) fn record(doc: &mut Document, root: &str, files: Vec<(String, String, Vec<u8>)>, rels: Vec<(String, Vec<u8>)>) -> Option<()> {
    use std::fmt::Write as _;
    let mut data = format!("{}\t{root}\n", fingerprint(&doc.glossary)?);
    for (path, mime, bytes) in files {
        writeln!(&mut data, "{path}\t{mime}").ok()?;
        doc.passthrough.insert(path, Arc::new(bytes));
    }
    for (path, bytes) in rels {
        doc.passthrough.insert(path, Arc::new(bytes));
    }
    doc.passthrough.insert(RECORD.into(), Arc::new(data.into_bytes()));
    Some(())
}

pub(super) enum Outcome {
    Kept(String),
    Render,
    Unsupported,
}

pub(super) fn emit(doc: &Document, body: &super::Body, package: &mut PackageOut) -> Outcome {
    let Some(data) = doc.passthrough.get(RECORD) else { return Outcome::Render };
    let Some((root, fingerprint, files)) = read_record(data) else { return Outcome::Unsupported };
    if super::stored::fingerprint(&doc.glossary) != Some(fingerprint) || !doc.passthrough.contains_key(root) {
        return Outcome::Render;
    }
    let private = doc.settings.remove_personal_info || doc.settings.remove_date_time;
    // Stage replacements until the entire retained package is validated.
    let mut rewritten = HashMap::new();
    let body_images: HashMap<_, _> = body.images.iter().map(|(&key, name)| (normalize(&format!("word/{name}")), key)).collect();
    let mut shared = HashSet::new();
    let mut relations = Vec::new();
    for &(name, mime) in &files {
        let Some(bytes) = doc.passthrough.get(name) else { return Outcome::Render };
        if bytes.len() > MAX_PART as usize {
            return Outcome::Unsupported;
        }
        if media_path(name)
            && let Some(key) = body_images.get(&normalize(name))
        {
            if doc.media.get(*key).is_none_or(|data| data != bytes) {
                return Outcome::Unsupported;
            }
            shared.insert(name);
        }
        if private && (name.to_ascii_lowercase().ends_with(".xml") || mime.ends_with("+xml") || mime == "application/xml") {
            match privacy(bytes, doc.settings.remove_personal_info, doc.settings.remove_date_time) {
                Some(Some(data)) => {
                    rewritten.insert(name, data);
                }
                Some(None) => {}
                None => {
                    log::warn!("The glossary is being written from its entries because its original XML could not be made private.");
                    return Outcome::Render;
                }
            }
        }
        let rel_path = rels_path(name);
        if let Some(data) = doc.passthrough.get(&rel_path) {
            if data.len() > 128 << 10 {
                return Outcome::Unsupported;
            }
            let Some((_, out, valid)) = links(data, name, |target| files.iter().any(|&(path, _)| path.eq_ignore_ascii_case(target))) else {
                return Outcome::Unsupported;
            };
            relations.push((name, rel_path, out, valid));
        }
    }
    // Native code does not emit arbitrary unregistered model passthrough keys.
    for (name, mime) in files {
        if shared.contains(name) {
            continue;
        }
        if let Some(data) = rewritten.remove(name) {
            package.xml_part(name, mime, data);
        } else {
            package.typed_shared(name, mime, doc.passthrough[name].clone());
        }
    }
    for (owner, path, output, unchanged) in relations {
        if unchanged {
            package.raw(&path, doc.passthrough[&path].as_ref().clone());
        } else {
            package.rels(owner, &output);
        }
    }
    Outcome::Kept(relative("word/document.xml", root))
}

type Record<'a> = (&'a str, u64, Vec<(&'a str, &'a str)>);

fn read_record(data: &[u8]) -> Option<Record<'_>> {
    if data.len() > 64 << 10 {
        return None;
    }
    let mut lines = std::str::from_utf8(data).ok()?.lines();
    let (fp, root) = lines.next()?.split_once('\t')?;
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for line in lines {
        let (name, mime) = line.split_once('\t')?;
        if files.len() == MAX_FILES
            || !(part_path(name) || media_path(name) && mime.starts_with("image/"))
            || !mime_allowed(mime)
            || !seen.insert(normalize(name))
        {
            return None;
        }
        files.push((name, mime));
    }
    if !part_path(root) || !files.contains(&(root, super::MIME)) {
        return None;
    }
    Some((root, fp.parse().ok()?, files))
}

fn privacy(data: &[u8], personal: bool, dates: bool) -> Option<Option<Vec<u8>>> {
    // UTF-16 input can still be decoded for editing. Rebuild it from the
    // model for a private save so its original encoding cannot leak metadata.
    let _ = std::str::from_utf8(data).ok()?;
    let limits = skaf_docs_xml::Limits { max_input: XML_LIMIT, max_depth: 128, ..Default::default() };
    let options = Options { doctype: Doctype::Reject, comments: true, pis: true, cdata: true, ..Options::default().strict().with_limits(limits) };
    let mut root = options.parse(data).ok()?;
    if !redact(&mut root, &mut HashMap::new(), personal, dates) {
        return Some(None);
    }
    let mut out = Writer::document();
    out.tree(&root);
    Some(Some(out.into_bytes()))
}

fn redact(node: &mut El, scopes: &mut HashMap<String, bool>, personal: bool, dates: bool) -> bool {
    let bindings: Vec<_> = node
        .attrs
        .iter()
        .filter_map(|(key, uri)| {
            let prefix = key.strip_prefix("xmlns:")?;
            let previous = scopes.insert(prefix.to_owned(), XML_NAMESPACES.contains(&uri.as_str()));
            Some((prefix.to_owned(), previous))
        })
        .collect();
    let mut changed = false;
    node.attrs.retain_mut(|(key, value)| {
        let Some((prefix, field)) = key.split_once(':') else { return true };
        if scopes.get(prefix) != Some(&true) {
            return true;
        }
        match field {
            "author" if personal => {
                "Author".clone_into(value);
                changed = true;
                true
            }
            "initials" | "userId" | "providerId" if personal => {
                changed = true;
                false
            }
            "date" | "dateUtc" if dates => {
                changed = true;
                false
            }
            _ => true,
        }
    });
    for child in &mut node.children {
        if let Node::El(child) = child {
            changed |= redact(child, scopes, personal, dates);
        }
    }
    for (prefix, value) in bindings.into_iter().rev() {
        if let Some(word) = value {
            scopes.insert(prefix, word);
        } else {
            scopes.remove(&prefix);
        }
    }
    changed
}
