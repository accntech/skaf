//! Read and update measurement groups in the catalog's PieceInfo record.
use super::{MAX_ANNOTATIONS, MAX_LISTED_WORK, MAX_POINTS, Result, claimed_kind, invalid, put};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};
use baya_pdf_annot::Meta;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

pub const PIECE: &[u8] = b"PCft_Measure";
pub const MAX_VERSION: i64 = 11;
pub const DEFAULT_GROUP: u32 = 0;
pub const MAX_GROUPS: usize = 1024;
pub const MAX_NAME_BYTES: usize = 256;
pub const MAX_NEW_COORDINATES: usize = 1 << 20;

/// A group as stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Group {
    pub id: u32,
    pub name: String,
}

/// One `/Dimensions` entry: the stored dictionary, kept whole, and the parts this module reads.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    dict: Dict,
    annot: Option<ObjRef>,
    group: u32,
}

/// The record as read.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub groups: Vec<Group>,
    group_dicts: HashMap<u32, Dict>,
    entries: Vec<Entry>,
    /// Index into `entries` by annotation.
    by_annot: HashMap<ObjRef, usize>,
    version: i64,
    /// The stored `/Private` keys this module doesn't use, written back as they were.
    extra: Dict,
    /// The stored `/NextGroup`: no group id below it is given out again.
    next_group: u32,
    /// The stored `/Version` is newer than [`MAX_VERSION`]: edits are refused.
    pub newer: bool,
    /// The stored record has more groups or entries than this build reads: edits are refused,
    /// so a rewrite can't drop the rest.
    pub capped: bool,
    /// The stored record holds a key or item this build can't read: edits are refused, so a
    /// rewrite can't drop it.
    pub damaged: bool,
}

/// A measurement's place on the pages, as [`crate::list`] numbers it (0-based).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct At {
    pub page: usize,
    pub index: usize,
}

/// A group and the measurements in it, in page order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GroupListing {
    pub id: u32,
    pub name: String,
    pub members: Vec<At>,
}

/// Every group, plus whether the record was written by a newer build (read-only then).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Groups {
    pub groups: Vec<GroupListing>,
    pub read_only: bool,
}

/// A change to the groups. Ids are those [`groups`] reports.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupEdit {
    /// A new, empty group.
    Add {
        name: String,
    },
    Rename {
        group: u32,
        name: String,
    },
    /// Delete a group other than [`DEFAULT_GROUP`]. With members it is refused unless
    /// `move_to` names the group they go to.
    Delete {
        group: u32,
        move_to: Option<u32>,
    },
    /// Move measurements into `group`.
    Assign {
        group: u32,
        members: Vec<At>,
    },
}

impl Default for Record {
    fn default() -> Self {
        Self {
            groups: vec![Group { id: DEFAULT_GROUP, name: "Default".into() }],
            group_dicts: HashMap::new(),
            entries: Vec::new(),
            by_annot: HashMap::new(),
            version: 0,
            extra: Dict::new(),
            next_group: 0,
            newer: false,
            capped: false,
            damaged: false,
        }
    }
}

impl Record {
    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    pub fn group_of(&self, annot: ObjRef) -> u32 {
        let id = self.assigned(annot);
        if self.group(id).is_some() { id } else { DEFAULT_GROUP }
    }

    pub fn read_only(&self) -> bool {
        self.newer || self.capped || self.damaged
    }

    fn assigned(&self, annot: ObjRef) -> u32 {
        self.by_annot.get(&annot).map_or(DEFAULT_GROUP, |i| self.entries[*i].group)
    }

    fn store(&mut self, entry: Entry) -> bool {
        if let Some(id) = entry.annot {
            match self.by_annot.entry(id) {
                std::collections::hash_map::Entry::Vacant(loc) => {
                    loc.insert(self.entries.len());
                }
                std::collections::hash_map::Entry::Occupied(_) => return false,
            }
        }
        self.entries.push(entry);
        true
    }

    fn scan_groups(&mut self, doc: &Document, array: &[Object]) {
        for raw in array.iter().take(MAX_GROUPS) {
            let resolved = doc.resolve(raw);
            let Some(dict) = resolved.as_dict() else {
                self.damaged = true;
                continue;
            };
            let Some(id) = read_u32(doc, dict, b"Id") else {
                self.damaged = true;
                continue;
            };
            if self.group_dicts.contains_key(&id) {
                self.damaged = true;
                continue;
            }
            let mut name = super::text(doc, dict, b"Name");
            if name.len() > MAX_NAME_BYTES {
                name.truncate(name.floor_char_boundary(MAX_NAME_BYTES));
                self.damaged = true;
            }
            self.group_dicts.insert(id, dict.clone());
            if id == DEFAULT_GROUP {
                if !name.trim().is_empty() {
                    self.groups[0].name = name;
                }
            } else {
                self.groups.push(Group { id, name });
            }
        }
        self.capped |= self.groups.len() > MAX_GROUPS;
    }

    fn scan_entries(&mut self, doc: &Document, array: &[Object]) {
        for raw in array.iter().take(MAX_ANNOTATIONS) {
            let value = doc.resolve(raw);
            let Some(dict) = value.as_dict() else {
                self.damaged = true;
                continue;
            };
            self.damaged |= dict.contains(b"Id") && integer(doc, dict, b"Id").is_none();
            let group = read_u32(doc, dict, b"Group");
            self.damaged |= group.is_none() && dict.contains(b"Group");
            let item = Entry { dict: dict.clone(), annot: dict.get(b"Annot").and_then(Object::as_ref), group: group.unwrap_or(DEFAULT_GROUP) };
            if !self.store(item) {
                self.damaged = true;
            }
        }
    }
}

pub fn read(doc: &Document) -> Record {
    let Some(mut private) = private_dict(doc) else {
        return Record::default();
    };
    let mut record = Record::default();
    let version = integer(doc, &private, b"Version");
    let next = read_u32(doc, &private, b"NextGroup");
    record.damaged = (private.contains(b"Version") && version.is_none()) || (private.contains(b"NextGroup") && next.is_none());
    record.version = version.unwrap_or(0);
    record.newer = record.version > MAX_VERSION;
    record.next_group = next.unwrap_or(DEFAULT_GROUP);
    for (key, limit) in [(b"Groups".as_slice(), MAX_GROUPS), (b"Dimensions", MAX_ANNOTATIONS)] {
        if let Some(value) = private.get(key).map(|v| doc.resolve(v)) {
            if let Some(list) = value.as_array() {
                record.capped |= list.len() > limit;
                if key == b"Groups" {
                    record.scan_groups(doc, list);
                } else {
                    record.scan_entries(doc, list);
                }
            } else {
                record.damaged = true;
            }
        }
        private.remove(key);
    }
    private.remove(b"Version");
    private.remove(b"NextGroup");
    record.extra = private;
    record
}

fn catalog_pieces(doc: &Document) -> Option<Dict> {
    let root = doc.get(doc.root()?);
    let value = doc.resolve(root.as_dict()?.get(b"PieceInfo")?);
    value.as_dict().cloned()
}

fn piece(doc: &Document) -> Option<Dict> {
    let pieces = catalog_pieces(doc)?;
    doc.resolve(pieces.get(PIECE)?).as_dict().cloned()
}

fn private_dict(doc: &Document) -> Option<Dict> {
    let entry = piece(doc)?;
    doc.resolve(entry.get(b"Private")?).as_dict().cloned()
}

fn integer(doc: &Document, dict: &Dict, key: &[u8]) -> Option<i64> {
    doc.resolve(dict.get(key)?).as_int()
}
fn read_u32(doc: &Document, dict: &Dict, key: &[u8]) -> Option<u32> {
    u32::try_from(integer(doc, dict, key)?).ok()
}

#[derive(Default)]
struct PageIndex {
    present: HashSet<ObjRef>,
    measurements: Vec<(At, Option<ObjRef>)>,
    truncated: bool,
}

impl PageIndex {
    fn of(doc: &Document) -> Self {
        let mut index = Self::default();
        let mut remaining = MAX_ANNOTATIONS;
        for (page, p) in baya_pdf_model::pages(doc).into_iter().enumerate() {
            let Some(resolved) = p.dict.get(b"Annots").map(|o| doc.resolve(o)) else { continue };
            let Some(array) = resolved.as_array() else { continue };
            for (i, object) in array.iter().enumerate() {
                if remaining == 0 {
                    index.truncated = true;
                    return index;
                }
                remaining -= 1;
                let id = object.as_ref();
                if let Some(reference) = id
                    && !index.present.insert(reference)
                {
                    continue;
                }
                if doc.resolve(object).as_dict().is_some_and(|d| claimed_kind(doc, d).is_some()) {
                    index.measurements.push((At { page, index: i }, id));
                }
            }
        }
        index
    }
}

pub fn groups(doc: &Document) -> Groups {
    let record = read(doc);
    let pages = PageIndex::of(doc);
    let mut groups: Vec<_> = record.groups.iter().map(|g| GroupListing { id: g.id, name: g.name.clone(), members: Vec::new() }).collect();
    let slot: HashMap<_, _> = groups.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
    for (at, id) in pages.measurements {
        let group = id.map_or(DEFAULT_GROUP, |reference| record.assigned(reference));
        let bucket = slot.get(&group).copied().unwrap_or(0);
        groups[bucket].members.push(at);
    }
    Groups { groups, read_only: record.read_only() || pages.truncated }
}

pub fn apply(doc: &mut Document, edit: &GroupEdit, meta: &Meta) -> Result<u32> {
    let mut record = read(doc);
    if record.newer {
        return Err(invalid("the measurement groups were saved by a newer version of Baya PDF and can't be changed here"));
    }
    let pages = PageIndex::of(doc);
    if record.capped || pages.truncated {
        return Err(invalid("the document has more measurement groups or annotations than Baya PDF can change"));
    }
    if record.damaged {
        return Err(invalid("the measurement groups are damaged, so Baya PDF can't change them without losing what it can't read"));
    }
    let mut shapes = HashMap::new();
    let group = match edit {
        GroupEdit::Add { name } => record.add_group(name)?,
        GroupEdit::Rename { group, name } => {
            let slot = record.find_group(*group)?;
            record.groups[slot].name = record.valid_name(name, Some(*group))?;
            *group
        }
        GroupEdit::Delete { group, move_to } => {
            record.remove_group(&pages, *group, *move_to)?;
            *group
        }
        GroupEdit::Assign { group, members } => {
            record.move_to(doc, &pages, *group, members, &mut shapes)?;
            *group
        }
    };
    write(doc, record, &pages, meta, shapes)?;
    Ok(group)
}

impl Record {
    fn find_group(&self, id: u32) -> Result<usize> {
        self.groups.iter().position(|g| g.id == id).ok_or_else(|| invalid("there is no such measurement group"))
    }

    fn valid_name(&self, input: &str, except: Option<u32>) -> Result<String> {
        let name = input.trim();
        if name.is_empty() {
            return Err(invalid("a measurement group needs a name"));
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(invalid("a measurement group name must be at most 256 bytes"));
        }
        if !PdfString::text(name).text_eq(name) {
            return Err(invalid("a measurement group name can't start with a byte order mark (U+FEFF)"));
        }
        let folded = name.to_lowercase();
        if self.groups.iter().any(|g| except != Some(g.id) && g.name.to_lowercase() == folded) {
            return Err(invalid("there is already a measurement group with that name"));
        }
        Ok(name.into())
    }

    fn add_group(&mut self, name: &str) -> Result<u32> {
        if self.groups.len() >= MAX_GROUPS {
            return Err(invalid("a document can have at most 1024 measurement groups"));
        }
        let name = self.valid_name(name, None)?;
        let known: HashSet<_> = self.groups.iter().map(|g| g.id).collect();
        let highest = known.iter().copied().max().unwrap_or(DEFAULT_GROUP);
        let exhausted = || invalid("no measurement group ids are left");
        let id = highest.checked_add(1).ok_or_else(exhausted)?.max(self.next_group);
        self.next_group = id.checked_add(1).ok_or_else(exhausted)?;
        for entry in &mut self.entries {
            if !known.contains(&entry.group) {
                entry.group = DEFAULT_GROUP;
            }
        }
        self.groups.push(Group { id, name });
        Ok(id)
    }

    fn remove_group(&mut self, pages: &PageIndex, group: u32, move_to: Option<u32>) -> Result<()> {
        if group == DEFAULT_GROUP {
            return Err(invalid("the default measurement group can't be deleted"));
        }
        let slot = self.find_group(group)?;
        let destination = move_to.unwrap_or(DEFAULT_GROUP);
        if let Some(target) = move_to {
            if target == group {
                return Err(invalid("move the measurements to a different group"));
            }
            self.find_group(target)?;
        } else {
            let count = self.entries.iter().filter(|e| e.group == group && e.annot.is_none_or(|a| pages.present.contains(&a))).count();
            if count > 0 {
                let suffix = if count == 1 { "" } else { "s" };
                return Err(invalid(&format!("the group still has {count} measurement{suffix}: choose a group to move them to")));
            }
        }
        for entry in &mut self.entries {
            if entry.group == group {
                entry.group = destination;
            }
        }
        self.next_group = self.next_group.max(group.saturating_add(1));
        self.groups.remove(slot);
        self.group_dicts.remove(&group);
        Ok(())
    }

    fn move_to(&mut self, doc: &Document, pages: &PageIndex, group: u32, members: &[At], prepared: &mut HashMap<ObjRef, Dict>) -> Result<()> {
        self.find_group(group)?;
        if members.is_empty() {
            return Err(invalid("choose the measurements to move"));
        }
        if members.len() > MAX_ANNOTATIONS {
            return Err(invalid("too many measurements in one move"));
        }
        let mut fits = Fitting::new();
        let mut coordinates = 0;
        for at in members {
            let location =
                pages.measurements.binary_search_by_key(at, |(at, _)| *at).map_err(|_| invalid("there is no measurement at that place"))?;
            let p = at.page.saturating_add(1);
            let i = at.index.saturating_add(1);
            let Some(annot) = pages.measurements[location].1 else {
                return Err(invalid(&format!(
                    "measurement {i} on page {p} is stored inside the page's annotation list, so it can't be moved to a group"
                )));
            };
            if let Some(&slot) = self.by_annot.get(&annot) {
                self.entries[slot].group = group;
            } else {
                let geometry = geometry(doc, annot, &mut fits);
                if fits.spent() {
                    return Err(too_large());
                }
                let geometry = geometry
                    .ok_or_else(|| invalid(&format!("measurement {i} on page {p} has no shape that can be read, so it can't be moved to a group")))?;
                coordinates = prepare(coordinates, &geometry).ok_or_else(too_large)?;
                prepared.insert(annot, geometry);
                self.store(Entry { dict: Dict::new(), annot: Some(annot), group });
            }
        }
        Ok(())
    }
}

pub fn prune(doc: &mut Document, meta: impl FnOnce() -> Meta) -> Result<usize> {
    let record = read(doc);
    if record.read_only() || record.entries.is_empty() {
        return Ok(0);
    }
    let pages = PageIndex::of(doc);
    if pages.truncated {
        return Ok(0);
    }
    let removed = record.entries.iter().filter(|item| item.annot.is_some_and(|a| !pages.present.contains(&a))).count();
    if removed > 0 {
        write(doc, record, &pages, &meta(), HashMap::new())?;
    }
    Ok(removed)
}

fn write(doc: &mut Document, record: Record, pages: &PageIndex, meta: &Meta, prepared: HashMap<ObjRef, Dict>) -> Result<()> {
    let root = doc.root().ok_or_else(|| invalid("the document has no catalog"))?;
    let mut catalog = catalog_pieces(doc).unwrap_or_default();
    let mut piece = catalog.get(PIECE).and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap_or_default();
    let date = meta
        .date
        .as_deref()
        .map(PdfString::text)
        .or_else(|| piece.get(b"LastModified").and_then(|o| doc.resolve(o).as_string().cloned()))
        .or_else(|| {
            let info = doc.resolve(doc.trailer().get(b"Info")?);
            let info = info.as_dict()?;
            [b"ModDate".as_slice(), b"CreationDate"].into_iter().find_map(|k| doc.resolve(info.get(k)?).as_string().cloned())
        })
        .ok_or_else(|| invalid("the measurement groups can't be saved without the date and time"))?;
    let encoded = encode(doc, record, pages, prepared)?;
    put(&mut piece, b"LastModified", date);
    put(&mut piece, b"Private", Object::Dict(encoded));
    put(&mut catalog, PIECE, Object::Ref(doc.add(Object::Dict(piece))));
    doc.update_dict(root, |c| put(c, b"PieceInfo", Object::Dict(catalog))).map_err(|e| invalid(&e.to_string()))
}

fn encode(doc: &Document, mut record: Record, pages: &PageIndex, prepared: HashMap<ObjRef, Dict>) -> Result<Dict> {
    let ids = record.groups.iter().map(|g| g.id).collect();
    let mut writer = DimensionWriter {
        doc,
        ids,
        new_shapes: prepared,
        fitting: Fitting::new(),
        dimensions: Vec::new(),
        area: false,
        coordinates: 0,
        last_id: record.entries.iter().filter_map(|e| integer(doc, &e.dict, b"Id")).max().unwrap_or(-1),
    };
    for entry in record.entries {
        if entry.annot.is_none_or(|a| pages.present.contains(&a)) {
            writer.add(entry, false)?;
        }
    }
    for &(_, id) in &pages.measurements {
        if let Some(id) = id
            && !record.by_annot.contains_key(&id)
        {
            writer.add(Entry { dict: Dict::new(), annot: Some(id), group: DEFAULT_GROUP }, true)?;
        }
    }
    if record.groups.len() > MAX_GROUPS {
        return Err(full_record());
    }
    let next = record.groups.iter().map(|g| u64::from(g.id) + 1).max().unwrap_or_default();
    let flags = std::mem::take(&mut record.extra);
    let mut private = flags;
    put(&mut private, b"Version", Object::Int(record.version.max(if writer.area { 5 } else { 3 })));
    if u64::from(record.next_group) > next {
        put(&mut private, b"NextGroup", Object::Int(i64::from(record.next_group)));
    }
    let groups = record
        .groups
        .into_iter()
        .map(|g| {
            let original = record.group_dicts.remove(&g.id).unwrap_or_default();
            Object::Dict(group_dict(doc, original, g))
        })
        .collect();
    put(&mut private, b"Groups", Object::Array(groups));
    put(&mut private, b"Dimensions", Object::Array(writer.dimensions));
    Ok(private)
}

fn group_dict(doc: &Document, mut d: Dict, group: Group) -> Dict {
    put(&mut d, b"Id", Object::Int(i64::from(group.id)));
    put(&mut d, b"Name", PdfString::text(&group.name));
    for (key, default) in [
        (b"Scale".as_slice(), Object::name("never")),
        (b"Unit", PdfString::text("mm").into()),
        (b"Frac", Object::name("decimal")),
        (b"Visible", Object::Bool(true)),
    ] {
        if !d.contains(key) {
            put(&mut d, key, default);
        }
    }
    let fractional = d.get(b"Frac").is_some_and(|v| doc.resolve(v).as_name() == Some(b"fraction"));
    if !fractional && !d.contains(b"Places") {
        put(&mut d, b"Places", Object::Int(2));
    }
    d
}

struct DimensionWriter<'doc> {
    doc: &'doc Document,
    ids: HashSet<u32>,
    last_id: i64,
    fitting: Fitting,
    new_shapes: HashMap<ObjRef, Dict>,
    dimensions: Vec<Object>,
    area: bool,
    coordinates: usize,
}

impl DimensionWriter<'_> {
    fn add(&mut self, entry: Entry, optional: bool) -> Result<()> {
        let mut d = entry.dict;
        if let Some(a) = entry.annot
            && !d.contains(b"Kind")
            && !has_shape(&d)
        {
            let shape = self.new_shapes.remove(&a).or_else(|| geometry(self.doc, a, &mut self.fitting));
            if self.fitting.spent() && !optional {
                return Err(too_large());
            }
            if let Some(shape) = shape {
                let Some(next) = prepare(self.coordinates, &shape) else {
                    return if optional { Ok(()) } else { Err(too_large()) };
                };
                self.coordinates = next;
                if d.is_empty() {
                    d = shape;
                } else {
                    for (k, v) in shape.iter() {
                        put(&mut d, k, v.clone());
                    }
                }
            } else if d.is_empty() {
                return Ok(());
            }
        }
        if self.dimensions.len() == MAX_ANNOTATIONS {
            return Err(full_record());
        }
        if integer(self.doc, &d, b"Id").is_none() {
            self.last_id = self.last_id.checked_add(1).ok_or_else(|| invalid("no measurement ids are left"))?;
            put(&mut d, b"Id", Object::Int(self.last_id));
        }
        let group = if self.ids.contains(&entry.group) { entry.group } else { DEFAULT_GROUP };
        put(&mut d, b"Group", Object::Int(i64::from(group)));
        if let Some(a) = entry.annot {
            put(&mut d, b"Annot", Object::Ref(a));
        }
        self.area |= matches!(d.get(b"Area"), Some(Object::Bool(true)));
        self.dimensions.push(Object::Dict(d));
        Ok(())
    }
}

fn prepare(coordinates: usize, shape: &Dict) -> Option<usize> {
    let added = shape.get(b"Points").and_then(Object::as_array).map_or(4, Vec::len);
    let total = coordinates.checked_add(added)?;
    (total <= MAX_NEW_COORDINATES).then_some(total)
}

fn full_record() -> super::MeasureError {
    invalid("the document would have more measurement groups or measurements than Baya PDF can read back")
}
fn too_large() -> super::MeasureError {
    invalid("the measurements are too large to add to the measurement groups")
}

#[path = "groups_geometry.rs"]
mod geometry;
use geometry::{Fitting, geometry, has_shape};

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
