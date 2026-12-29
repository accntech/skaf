use crate::{ContentTypes, Error, Limits, Oversized, ReadMeter, Rels, dir_of, file_of, lookup_key, normalize, percent_decode, rels_path, spelling};
use archive::Archive;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use xml_tree::{El, Options};
fn archive<'a>(bytes: &'a [u8], limits: &Limits) -> Result<Archive<'a>, Error> {
    Ok(Archive::open(bytes, limits.directory)?)
}
fn xml(part: &str, bytes: &[u8], options: &Options<'_>) -> Result<El, Error> {
    options.parse(bytes).map_err(|error| Error::Xml { part: part.to_owned(), error })
}

/// Retain source element names and declarations when editing namespace-aware
/// elements. Both trees have the same node positions.
pub fn editable_xml(part: &str, bytes: &[u8], names: &xml_tree::Canonical<'_>) -> Result<(El, El), Error> {
    let original = Options { doctype: xml_tree::Doctype::Reject, comments: true, pis: true, cdata: true, ..Options::default().strict() };
    let canonical = Options { names: xml_tree::Names::Canonical(names), ns_decls: false, ..original };
    Ok((xml(part, bytes, &original)?, xml(part, bytes, &canonical)?))
}

/// Serialize an edited tree with its original qualified names.
pub fn encode_xml(root: &El) -> Vec<u8> {
    let mut writer = xml_tree::Writer::new();
    writer.decl(false);
    writer.tree(root);
    writer.into_bytes()
}
#[derive(Clone, Debug, Default)]
pub struct Package {
    files: BTreeMap<String, Arc<Vec<u8>>>,
    index: HashMap<String, String>,
    omitted: Vec<String>,
    size: u64,
}
impl Package {
    pub fn open(bytes: &[u8], limits: &Limits) -> Result<Self, Error> {
        let mut zip = archive(bytes, limits)?;
        let mut files = BTreeMap::new();
        let mut used = 0u64;
        let mut work = 0u64;
        let mut omitted = Vec::new();
        for i in 0..zip.len() {
            let Some(raw) = zip.virtual_entry_name(i)? else {
                continue;
            };
            let name = spelling(&raw);
            if name.ends_with('/') {
                continue;
            }
            let Some(claim) = zip.virtual_entry_size(i)? else {
                continue;
            };
            let available = limits.max_total.saturating_sub(used);
            let work_left = limits.max_work.saturating_sub(work);
            let bound = limits.max_part.min(available).min(work_left);
            if claim > bound {
                if limits.oversized == Oversized::Refuse {
                    return Err(if claim > limits.max_part {
                        Error::PartTooLarge { part: name, limit: limits.max_part }
                    } else {
                        Error::PackageTooLarge { limit: if claim > available { limits.max_total } else { limits.max_work } }
                    });
                }
                log::warn!("skipping oversized OPC part {name}");
                continue;
            }
            match zip.read_virtual_index(i, bound) {
                Ok(Some(data)) => {
                    let size = data.len() as u64;
                    work = work.saturating_add(size);
                    if let Some(previous) = files.insert(name, Arc::new(data)) {
                        used -= previous.len() as u64;
                    }
                    used += size;
                }
                Ok(None) => {}
                Err(e) => {
                    // A failed checksum may be reported only after the last decoded byte.
                    work = work.saturating_add(claim.saturating_add(1).min(work_left));
                    if e.is_limit() && limits.oversized == Oversized::Refuse {
                        return Err(e.into());
                    }
                    log::warn!("could not read OPC part {name}: {e}");
                    omitted.push(name);
                }
            }
        }
        Ok(Self::assemble(files, omitted))
    }
    pub fn from_parts(files: BTreeMap<String, Vec<u8>>) -> Self {
        Self::assemble(files.into_iter().map(|(n, b)| (spelling(&n), Arc::new(b))).collect(), Vec::new())
    }
    fn assemble(mut files: BTreeMap<String, Arc<Vec<u8>>>, omitted: Vec<String>) -> Self {
        let mut index = HashMap::with_capacity(files.len());
        let mut collisions = HashSet::new();
        for name in files.keys() {
            let normalized = normalize(name);
            match index.entry(normalized) {
                std::collections::hash_map::Entry::Occupied(slot) => {
                    collisions.insert(slot.key().clone());
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(name.clone());
                }
            }
        }
        if !collisions.is_empty() {
            let mut mentioned = HashSet::new();
            for (path, data) in &files {
                let filename = file_of(path);
                if !filename.as_bytes().last_chunk::<5>().is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".rels")) {
                    continue;
                }
                let (dir, folder) = crate::split_dir(dir_of(path));
                if !folder.eq_ignore_ascii_case("_rels") {
                    continue;
                }
                crate::metadata::visit_relationships(data, dir, |edge| {
                    if edge.external {
                        return;
                    }
                    if collisions.contains(&normalize(edge.target)) {
                        mentioned.insert(edge.target.to_owned());
                    }
                    if edge.target.contains('%') {
                        let decoded = percent_decode(edge.target);
                        if collisions.contains(&normalize(&decoded)) {
                            mentioned.insert(decoded);
                        }
                    }
                });
            }
            let mut chosen = HashSet::new();
            for name in files.keys() {
                let key = normalize(name);
                if mentioned.contains(name) && chosen.insert(key.clone()) {
                    index.insert(key, name.clone());
                }
            }
            files.retain(|name, _| index.get(&normalize(name)) == Some(name));
        }
        let size = files.values().map(|b| b.len() as u64).sum();
        Self { files, index, omitted, size }
    }
    pub fn skipped(&self) -> &[String] {
        &self.omitted
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn names(&self) -> impl ExactSizeIterator<Item = &str> + DoubleEndedIterator {
        self.files.keys().map(AsRef::as_ref)
    }
    pub fn canonical(&self, name: &str) -> Option<&str> {
        self.index.get(lookup_key(name).as_ref()).map(String::as_str)
    }
    pub fn get_shared(&self, name: &str) -> Option<&Arc<Vec<u8>>> {
        self.files.get(self.canonical(name)?)
    }
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.get_shared(name).map(|b| b.as_slice())
    }
    pub fn xml(&self, name: &str, options: &Options<'_>) -> Result<Option<El>, Error> {
        self.get(name).map(|bytes| xml(name, bytes, options)).transpose()
    }
    pub fn rels(&self, part: &str) -> Rels {
        self.get(&rels_path(part)).map(|b| Rels::parse_in(b, part, |n| self.canonical(n).map(str::to_owned))).unwrap_or_default()
    }
    pub fn content_types(&self) -> ContentTypes {
        // The normal spelling is overwhelmingly common and needs no
        // canonicalization. Unusual case and escaped names still use the index.
        const TYPES: &str = "[Content_Types].xml";
        let data = self.files.get(TYPES).or_else(|| self.get_shared(TYPES));
        data.map_or_else(ContentTypes::default, |xml| ContentTypes::parse(xml))
    }
}
pub struct LazyPackage<'a> {
    zip: Archive<'a>,
    parts: BTreeMap<String, (String, usize, u64)>,
    limits: ReadMeter,
}
impl<'a> LazyPackage<'a> {
    pub fn open(bytes: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        let mut zip = archive(bytes, limits)?;
        let mut parts = BTreeMap::new();
        let mut folders = HashSet::new();
        for i in 0..zip.len() {
            if let Some(name) = zip.virtual_entry_name(i)? {
                let name = spelling(&name);
                let key = normalize(&name);
                // Directory records and parent path components are not OPC parts.
                // Before omitting an explicit record, verify that it is empty,
                // has a unique spelling and cannot alias a part of the package.
                if let Some(folder) = key.strip_suffix('/') {
                    // Even an empty compressed entry must have a short stream.
                    // Bound that work before asking the ZIP reader to verify it.
                    if !matches!(zip.entry_sizes(i)?, Some((0, ..=64)))
                        || folder.split('/').any(|segment| matches!(segment, "" | "." | ".."))
                        || parts.contains_key(folder)
                        || !folders.insert(folder.to_owned())
                        || zip.entry_is_symlink(i)? != Some(false)
                        || zip.read_virtual_index(i, 0)?.is_none_or(|bytes| !bytes.is_empty())
                    {
                        return Err(Error::Zip(format!("invalid directory entry {name}")));
                    }
                    continue;
                }
                if folders.contains(&key) {
                    return Err(Error::Zip(format!("part {name} aliases a directory entry")));
                }
                let size = zip.virtual_entry_size(i)?.unwrap_or_default();
                parts.entry(key).or_insert((name, i, size));
            }
        }
        // A duplicate physical entry can be folded out of the virtual index.
        if !folders.is_empty() && zip.has_duplicate_names() {
            return Err(Error::Zip("duplicate entries in package with directories".into()));
        }
        Ok(Self { zip, parts, limits: limits.metered() })
    }
    pub fn names(&self) -> Vec<&str> {
        self.parts.keys().map(String::as_str).collect()
    }
    pub fn has(&self, part: &str) -> bool {
        self.parts.contains_key(lookup_key(part).as_ref())
    }
    pub fn canonical(&self, name: &str) -> Option<String> {
        Some(self.parts.get(lookup_key(name).as_ref())?.0.clone())
    }
    pub fn spent(&self) -> u64 {
        self.limits.allowance.used()
    }
    pub fn read(&mut self, part: &str) -> Result<Option<Vec<u8>>, Error> {
        // extract applies the package cap even when no caller limit is set.
        self.extract(part, u64::MAX, false)
    }
    pub fn read_limited(&mut self, part: &str, maximum: u64) -> Result<Option<Vec<u8>>, Error> {
        self.extract(part, maximum, false)
    }
    pub fn read_optional_limited(&mut self, part: &str, maximum: u64) -> Result<Option<Vec<u8>>, Error> {
        self.extract(part, maximum, true)
    }
    fn extract(&mut self, part: &str, maximum: u64, optional: bool) -> Result<Option<Vec<u8>>, Error> {
        let Some((_, i, claimed)) = self.parts.get(lookup_key(part).as_ref()) else {
            return Ok(None);
        };
        let per_part = self.limits.max_part.min(maximum);
        if *claimed > per_part {
            return Err(Error::PartTooLarge { part: part.to_owned(), limit: per_part });
        }
        let meter = &mut self.limits.allowance;
        let remaining = meter.remaining();
        if *claimed > remaining {
            let _ = meter.charge(remaining);
            return Err(Error::PackageTooLarge { limit: meter.limit() });
        }
        match self.zip.read_virtual_index(*i, per_part.min(remaining)) {
            Ok(data) => {
                meter.charge_len(data.as_ref().map_or(0, Vec::len)).map_err(|over| Error::PackageTooLarge { limit: over.limit })?;
                Ok(data)
            }
            Err(e) => {
                let penalty = if optional { per_part.saturating_add(1).min(remaining) } else { remaining };
                let _ = meter.charge(penalty);
                Err(match e {
                    archive::Error::Entry { .. } | archive::Error::NotZip(_) => Error::Zip(format!("{part}: {e}")),
                    other => other.into(),
                })
            }
        }
    }
    pub fn read_xml(&mut self, part: &str, options: &Options<'_>) -> Result<Option<El>, Error> {
        self.read(part)?.map(|bytes| xml(part, &bytes, options)).transpose()
    }
    pub fn rels(&mut self, part: &str) -> Result<Rels, Error> {
        Ok(self.read(&rels_path(part))?.map(|b| Rels::parse(&b, part)).unwrap_or_default())
    }
}
pub fn declared_oversized(bytes: &[u8], limits: &Limits) -> Option<(String, u64)> {
    let mut zip = archive(bytes, limits).ok()?;
    (0..zip.len()).find_map(|i| {
        let size = zip.virtual_entry_size(i).ok()??;
        if size <= limits.max_part {
            return None;
        }
        Some((spelling(&zip.virtual_entry_name(i).ok()??), size))
    })
}
