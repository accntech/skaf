use crate::{
    CT_RELATIONSHIPS, Error, LazyPackage, Limits, NS_CONTENT_TYPES, NS_RELATIONSHIPS, RT_BASE, file_of, normalize, percent_decode, rels_path,
};
use archive::{Archive, Compression as Encoding, Writer as Zip};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    hash::BuildHasher,
    sync::Arc,
};
use xml_tree::Writer as Xml;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    Store,
    Deflate,
}
pub fn compression_for(name: &str) -> Compression {
    let ext = file_of(name).rsplit_once('.').map(|(_, s)| s.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "mp4" | "mov" | "m4v" | "mp3" | "ogg" | "zip" | "wmv" | "wma" | "avi" | "m4a" | "webm" | "docx"
        | "xlsx" | "pptx" => Compression::Store,
        _ => Compression::Deflate,
    }
}
#[derive(Default)]
pub struct ZipOut(Zip);
impl ZipOut {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&mut self, name: &str, data: &[u8], compression: Compression) -> Result<(), Error> {
        self.0.add(
            name,
            data,
            match compression {
                Compression::Store => Encoding::Stored,
                Compression::Deflate => Encoding::Deflated,
            },
        )?;
        Ok(())
    }
    pub fn finish(self) -> Result<Vec<u8>, Error> {
        Ok(self.0.finish()?)
    }
}
pub fn zip_entries(parts: &[(String, Vec<u8>)]) -> Result<Vec<u8>, Error> {
    let mut out = ZipOut::new();
    for (name, bytes) in parts {
        out.add(name, bytes, compression_for(name))?;
    }
    out.finish()
}

/// Replace existing OPC parts while preserving untouched entries as compressed
/// data. Keys are normalized OPC names. Signed packages cannot be modified
/// without invalidating their signatures.
pub fn rewrite_parts(bytes: &[u8], limits: &Limits, replacements: BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, Error> {
    rewrite_parts_with_additions(bytes, limits, replacements, BTreeMap::new())
}

/// Replace existing OPC parts and append new parts with their supplied package
/// names. Unchanged archive entries retain their compressed bytes.
pub fn rewrite_parts_with_additions(
    bytes: &[u8],
    limits: &Limits,
    replacements: BTreeMap<String, Vec<u8>>,
    additions: BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, Error> {
    rewrite_parts_with_changes(bytes, limits, replacements, additions, HashSet::new())
}

/// Apply part changes in one write. Replacement and removal keys are normalized OPC names.
pub fn rewrite_parts_with_changes(
    bytes: &[u8],
    limits: &Limits,
    mut replacements: BTreeMap<String, Vec<u8>>,
    additions: BTreeMap<String, Vec<u8>>,
    mut removals: HashSet<String>,
) -> Result<Vec<u8>, Error> {
    if replacements.is_empty() && additions.is_empty() && removals.is_empty() {
        return Ok(bytes.to_vec());
    }
    let mut package = LazyPackage::open(bytes, limits)?;
    if package.rels("")?.list.iter().any(|link| link.ty.contains("/digital-signature/")) {
        return Err(Error::Write("signed documents cannot be edited".into()));
    }
    let mut input = Archive::open(bytes, limits.directory)?;
    if input.has_duplicate_names() || input.has_overlapping_files()? {
        return Err(Error::Zip("ambiguous entries in document package".into()));
    }
    let mut seen = HashSet::with_capacity(input.len());
    let mut output = Zip::new();
    output.set_comment(input.comment())?;
    let mut remaining = limits.max_total;
    for index in 0..input.len() {
        let name = input.entry_name(index)?.ok_or_else(|| Error::Zip("unsafe document part name".into()))?;
        let key = normalize(&name);
        let unescaped = percent_decode(&name);
        let decoded = normalize(&unescaped);
        if decoded.starts_with("_xmlsignatures/") {
            return Err(Error::Write("signed documents cannot be edited".into()));
        }
        if archive::has_traversal_component(&unescaped)
            || unescaped.contains('\\')
            || unescaped.trim_end_matches('/').split('/').any(|part| matches!(part, "" | "."))
            || !seen.insert(decoded)
        {
            return Err(Error::Zip("ambiguous or unsafe document part name".into()));
        }
        if removals.remove(&key) {
            if replacements.contains_key(&key) || package.canonical(&name).is_none() {
                return Err(Error::Write("invalid removal from the document package".into()));
            }
        } else if let Some(replacement) = replacements.remove(&key) {
            if input.entry_is_dir(index)? != Some(false)
                || input.entry_is_symlink(index)? != Some(false)
                || input.entry_is_encrypted(index)? != Some(false)
            {
                return Err(Error::Zip("replacement target is not a regular document part".into()));
            }
            let size = replacement.len() as u64;
            if size > limits.max_part {
                return Err(Error::PartTooLarge { part: name, limit: limits.max_part });
            }
            remaining = remaining.checked_sub(size).ok_or(Error::PackageTooLarge { limit: limits.max_total })?;
            let compression = match compression_for(&name) {
                Compression::Store => Encoding::Stored,
                Compression::Deflate => Encoding::Deflated,
            };
            output.add(&name, &replacement, compression)?;
        } else {
            input.copy_entry_to(index, &mut output)?;
        }
    }
    if !replacements.is_empty() {
        return Err(Error::Write("replacement target is missing from the document package".into()));
    }
    if !removals.is_empty() {
        return Err(Error::Write("removal target is missing from the document package".into()));
    }
    let has_additions = !additions.is_empty();
    for (name, data) in additions {
        let unescaped = percent_decode(&name);
        let decoded = normalize(&unescaped);
        if unescaped.contains('\\')
            || unescaped.ends_with('/')
            || archive::has_traversal_component(&unescaped)
            || unescaped.split('/').any(|part| matches!(part, "" | "."))
            || decoded.starts_with("_xmlsignatures/")
            || !seen.insert(decoded)
        {
            return Err(Error::Zip("ambiguous or unsafe new document part name".into()));
        }
        let size = data.len() as u64;
        if size > limits.max_part {
            return Err(Error::PartTooLarge { part: name, limit: limits.max_part });
        }
        remaining = remaining.checked_sub(size).ok_or(Error::PackageTooLarge { limit: limits.max_total })?;
        let compression = match compression_for(&name) {
            Compression::Store => Encoding::Stored,
            Compression::Deflate => Encoding::Deflated,
        };
        output.add(&name, &data, compression)?;
    }
    let bytes = output.finish()?;
    if has_additions {
        LazyPackage::open(&bytes, limits)?;
    }
    Ok(bytes)
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelOut<S = String> {
    pub id: S,
    pub ty: S,
    pub target: S,
    pub external: bool,
}
#[derive(Clone, Debug, Default)]
pub struct RelsOut {
    pub items: Vec<RelOut>,
    // Keep just the first index. Targets can be long data or file URLs,
    // and keeping one more String per target used to double that storage.
    ids: HashMap<u64, usize>,
}

impl RelsOut {
    fn push(&mut self, kind: &str, target: &str, external: bool, reuse: bool) -> String {
        let short = kind.strip_prefix(RT_BASE).or_else(|| (!kind.contains("://")).then_some(kind));
        let name = short.unwrap_or(kind);
        let stamp = self.ids.hasher().hash_one((short.is_some(), name, target, external));
        if reuse && let Some(&position) = self.ids.get(&stamp) {
            // The hash is only a hint. Check the actual relationship both
            // for collisions and for edits made through the public items.
            let same = |rel: &RelOut| {
                rel.external == external
                    && rel.target == target
                    && match short {
                        Some(local) => rel.ty.strip_prefix(RT_BASE) == Some(local),
                        None => rel.ty == name,
                    }
            };
            if let Some(found) = self.items.get(position).filter(|item| same(item)).or_else(|| self.items.iter().find(|item| same(item))) {
                return found.id.clone();
            }
        }
        let index = self.items.len();
        let id = format!("rId{}", index + 1);
        let ty = match short {
            Some(local) => format!("{RT_BASE}{local}"),
            None => name.to_owned(),
        };
        self.items.push(RelOut { id: id.clone(), ty, target: target.to_owned(), external });
        self.ids.entry(stamp).or_insert(index);
        id
    }
    pub fn add(&mut self, kind: &str, target: &str, external: bool) -> String {
        self.push(kind, target, external, true)
    }
    pub fn add_new(&mut self, kind: &str, target: &str, external: bool) -> String {
        self.push(kind, target, external, false)
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn to_xml(&self) -> Vec<u8> {
        let mut xml = Xml::document();
        xml.open("Relationships", &[("xmlns", NS_RELATIONSHIPS)]);
        for r in &self.items {
            let node = xml.tag("Relationship").attr("Id", &r.id).attr("Type", &r.ty).attr("Target", &r.target);
            if r.external {
                node.attr("TargetMode", "External").empty();
            } else {
                node.empty();
            }
        }
        xml.close();
        xml.into_bytes()
    }
}
enum Payload {
    Owned(Vec<u8>),
    Shared(Arc<Vec<u8>>),
}
impl Payload {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Owned(data) => data,
            Self::Shared(data) => data,
        }
    }
}

pub struct PackageOut {
    files: Vec<(String, Payload)>,
    relationships: HashMap<String, usize>,
    overrides: Vec<(String, String)>,
    defaults: Vec<(String, String)>,
    types: HashMap<String, usize>,
}
impl Default for PackageOut {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            relationships: HashMap::new(),
            overrides: Vec::new(),
            types: [("rels".into(), 0), ("xml".into(), 1)].into(),
            defaults: [("rels".into(), CT_RELATIONSHIPS.into()), ("xml".into(), "application/xml".into())].into(),
        }
    }
}
impl PackageOut {
    /// Give a preserved part an explicit MIME type without copying the
    /// payload or changing the default type of unrelated files.
    pub fn typed_shared(&mut self, name: &str, content_type: &str, data: Arc<Vec<u8>>) {
        let path = name.trim_start_matches('/');
        self.overrides.push((path.into(), content_type.into()));
        self.files.push((path.into(), Payload::Shared(data)));
    }
    pub fn xml_part(&mut self, name: &str, content_type: &str, data: Vec<u8>) {
        self.overrides.push((name.trim_start_matches('/').into(), content_type.into()));
        self.raw(name, data)
    }
    pub fn rels(&mut self, part: &str, rels: &RelsOut) {
        if rels.is_empty() {
            return;
        }
        let name = rels_path(part);
        let bytes = rels.to_xml();
        if let Some(&i) = self.relationships.get(&name) {
            self.files[i].1 = Payload::Owned(bytes);
        } else {
            self.relationships.insert(name.clone(), self.files.len());
            self.files.push((name, Payload::Owned(bytes)));
        }
    }
    pub fn raw(&mut self, name: &str, data: Vec<u8>) {
        self.files.push((name.trim_start_matches('/').into(), Payload::Owned(data)));
    }
    pub fn binary(&mut self, name: &str, content_type: &str, data: Vec<u8>) {
        self.binary_part(name, content_type, Payload::Owned(data))
    }
    /// Retain the original media buffer until its ZIP entry is written.
    pub fn binary_shared(&mut self, name: &str, content_type: &str, data: Arc<Vec<u8>>) {
        self.binary_part(name, content_type, Payload::Shared(data))
    }
    fn binary_part(&mut self, name: &str, content_type: &str, data: Payload) {
        let name = name.trim_start_matches('/');
        let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        if let Some(&i) = self.types.get(&ext) {
            if self.defaults[i].1 != content_type {
                self.overrides.push((name.into(), content_type.into()));
            }
        } else {
            self.types.insert(ext.clone(), self.defaults.len());
            self.defaults.push((ext, content_type.to_owned()));
        }
        self.files.push((name.into(), data));
    }
    pub fn content_types_xml(&self) -> Vec<u8> {
        let mut xml = Xml::document();
        xml.open("Types", &[("xmlns", NS_CONTENT_TYPES)]);
        for (ext, mime) in &self.defaults {
            xml.empty("Default", &[("Extension", ext), ("ContentType", mime)]);
        }
        for (name, mime) in &self.overrides {
            xml.empty("Override", &[("PartName", &format!("/{name}")), ("ContentType", mime)]);
        }
        xml.close();
        xml.into_bytes()
    }
    pub fn finish(self) -> Result<Vec<u8>, Error> {
        self.finish_with_order(&[])
    }

    /// Place specified parts immediately after the manifest, retaining the
    /// insertion order of all remaining entries and equal names.
    pub fn finish_with_order(mut self, preferred: &[&str]) -> Result<Vec<u8>, Error> {
        if !preferred.is_empty() {
            self.files.sort_by_key(|(name, _)| preferred.iter().position(|part| part.eq_ignore_ascii_case(name)).unwrap_or(preferred.len()));
        }
        let manifest = "[Content_Types].xml";
        let mut out = ZipOut::new();
        out.add(manifest, &self.content_types_xml(), Compression::Deflate)?;
        let mut known = HashSet::from([normalize(manifest)]);
        for (name, data) in self.files {
            if known.insert(normalize(&name)) {
                out.add(&name, data.bytes(), compression_for(&name))?;
            } else {
                log::warn!("duplicate document part {name}");
            }
        }
        out.finish()
    }
}

#[cfg(test)]
mod relationship_index_tests {
    use super::*;

    #[test]
    fn additive_rewrites_reject_aliases_and_enforce_entry_limits() -> Result<(), Error> {
        let original = zip_entries(&[("ppt/original.xml".into(), b"original".to_vec())])?;
        let limits = Limits::new(2, 1024, 1024);
        let additions = || BTreeMap::from([("ppt/new.xml".into(), b"added".to_vec())]);
        let edited = rewrite_parts_with_additions(&original, &limits, BTreeMap::new(), additions())?;
        let mut package = LazyPackage::open(&edited, &limits)?;
        assert_eq!(package.read("ppt/original.xml")?.as_deref(), Some(b"original".as_slice()));
        assert_eq!(package.read("ppt/new.xml")?.as_deref(), Some(b"added".as_slice()));
        assert!(rewrite_parts_with_additions(&original, &Limits::new(1, 1024, 1024), BTreeMap::new(), additions(),).is_err());
        for alias in ["PPT/%6Friginal.xml", "ppt/%2e%2e/escape.xml"] {
            assert!(rewrite_parts_with_additions(&original, &limits, BTreeMap::new(), BTreeMap::from([(alias.into(), Vec::new())]),).is_err());
        }
        Ok(())
    }

    #[test]
    fn reuse_validates_index_and_preserves_first_duplicate() {
        let mut refs = RelsOut::default();
        let a = refs.add("image", "a.png", false);
        let b = refs.add_new("image", "a.png", false);
        assert_ne!(a, b);
        assert_eq!(refs.add(&format!("{RT_BASE}image"), "a.png", false), a);
        let mut copy = refs.clone();
        copy.items[0].target = "b.png".into();
        assert_eq!(copy.add("image", "a.png", false), b);
        copy.items[1].external = true;
        let fresh = copy.add("image", "a.png", false);
        assert_ne!(fresh, b);
        assert_eq!(copy.add("image", "a.png", false), fresh);
        assert_eq!(refs.add("image", "a.png", false), a);
    }
}
