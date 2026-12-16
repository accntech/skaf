use std::rc::Rc;

use super::types::{Detail, Fill, Modification, Status, TrustStore};
use super::validate::{SignatureValidation, is_doc_timestamp, validate_doc_timestamp, validate_into};
use super::{Arc, Dict, DigestAlg, Document, HashMap, HashSet, ObjRef, Object, SignatureInfo};

/// Caches validated digest inputs and historical revisions across views of a document.
/// A cached digest can be reused only for bytes proven equal to the authenticated input.
#[derive(Debug, Default)]
pub struct DigestCache {
    values: std::sync::Mutex<CachedValues>,
    /// Candidate identities only: validation still uses current bytes and current trust.
    pub(crate) discovery: std::sync::Mutex<Option<TimestampCandidates>>,
    #[cfg(test)]
    pub(crate) discovery_scans: std::sync::atomic::AtomicUsize,
}

#[derive(Debug, Default)]
struct CachedValues {
    source: Option<craft_pdf::cos::SourceIdentity>,
    digests: HashMap<(usize, usize, usize, DigestAlg), Vec<u8>>,
    revisions: std::collections::VecDeque<Document>,
}

impl CachedValues {
    fn for_source(&mut self, source: craft_pdf::cos::SourceIdentity) {
        if self.source.as_ref() != Some(&source) {
            self.source = Some(source);
            self.digests.clear();
            self.revisions.clear();
        }
    }
}

/// Keep timestamp references in one immutable source. Overlay candidates are evaluated on
/// demand, so cache membership does not depend on the last edited snapshot.
#[derive(Debug)]
pub(crate) struct TimestampCandidates {
    source: craft_pdf::cos::SourceIdentity,
    pub(crate) candidates: Vec<ObjRef>,
}

pub(crate) const DISCOVERY_CACHE_LIMIT: usize = 4096;

pub(crate) fn is_document_timestamp(object: &Object) -> bool {
    object.as_dict().is_some_and(|d| is_doc_timestamp(d) && d.contains(b"ByteRange"))
}

/// An eligible overlay changes candidate membership without changing how unchanged objects
/// are decoded. Object streams and scalar indirect lengths force full discovery.
struct CandidateOverlay {
    changed: HashSet<u32>,
    original: Vec<ObjRef>,
    current: Vec<ObjRef>,
}

impl CandidateOverlay {
    fn read(doc: &Document, numbers: Vec<u32>) -> Option<Self> {
        use craft_pdf::cos::XrefEntry;
        let mut overlay = Self { changed: numbers.iter().copied().collect(), original: Vec::new(), current: Vec::new() };
        for (reference, object) in doc.scan_original_objects_subset(numbers.clone()) {
            match object.ok()?.as_ref() {
                Object::Dict(dict) => {
                    if is_doc_timestamp(dict) && dict.contains(b"ByteRange") {
                        overlay.original.push(reference);
                    }
                }
                Object::Null if matches!(doc.xref_entry(reference.num), None | Some(XrefEntry::Free { .. })) => {}
                _ => return None,
            }
        }
        for (reference, object) in doc.scan_objects_subset(numbers) {
            let object = object.ok()?;
            match object.as_ref() {
                Object::Dict(_) if is_document_timestamp(&object) => overlay.current.push(reference),
                Object::Dict(_) | Object::Null => {}
                _ => return None,
            }
        }
        Some(overlay)
    }

    fn replace(&self, mut candidates: Vec<ObjRef>, replacements: &[ObjRef]) -> Vec<ObjRef> {
        if !self.changed.is_empty() {
            candidates.retain(|key| !self.changed.contains(&key.num));
            candidates.extend_from_slice(replacements);
            candidates.sort_unstable_by_key(|r| r.num);
        }
        candidates
    }
}

impl DigestCache {
    pub(crate) fn timestamp_candidates(&self, doc: &Document) -> Vec<ObjRef> {
        let source = doc.source_identity();
        let modified = doc.modified_objects();
        let overlay =
            (!doc.encryption_changed() && doc.repair_log().is_empty() && !doc.revisions().is_empty() && modified.len() <= DISCOVERY_CACHE_LIMIT)
                .then(|| CandidateOverlay::read(doc, modified))
                .flatten();
        if let Ok(mut slot) = self.discovery.lock() {
            if let Some(overlay) = &overlay
                && let Some(original) = slot.as_ref().filter(|cached| cached.source == source)
            {
                let candidates = overlay.replace(original.candidates.clone(), &overlay.current);
                if candidates.len() > DISCOVERY_CACHE_LIMIT {
                    *slot = None;
                }
                return candidates;
            }
            *slot = None;
        }
        #[cfg(test)]
        self.discovery_scans.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut complete = true;
        let mut candidates = Vec::new();
        for (reference, object) in doc.scan_objects_checked() {
            match object {
                Ok(object) if is_document_timestamp(&object) => candidates.push(reference),
                Ok(_) => {}
                Err(_) => complete = false,
            }
        }
        if let Some(overlay) = overlay.filter(|_| complete && candidates.len() <= DISCOVERY_CACHE_LIMIT) {
            let original = overlay.replace(candidates.clone(), &overlay.original);
            if original.len() <= DISCOVERY_CACHE_LIMIT
                && let Ok(mut slot) = self.discovery.lock()
            {
                *slot = Some(TimestampCandidates { source, candidates: original });
            }
        }
        candidates
    }

    /// Resolve a historical revision under the current source's authenticated decode context.
    pub(super) fn revision(&self, doc: &Document, bytes: &[u8], end: usize) -> Option<Document> {
        let covered = bytes.get(..end)?;
        let source = doc.source_identity();
        if let Ok(mut cache) = self.values.lock() {
            cache.for_source(source.clone());
            if let Some(index) = cache.revisions.iter().position(|revision| revision.bytes().as_slice() == covered)
                && let Some(found) = cache.revisions.remove(index)
            {
                cache.revisions.push_front(found.clone());
                return Some(found);
            }
        }
        let data = if covered.len() == doc.bytes().len() && std::ptr::eq(covered, doc.bytes().as_slice()) {
            doc.bytes().clone()
        } else {
            Arc::new(covered.to_vec())
        };
        let revision = doc.open_with_same_credentials(data).ok()?;
        if let Ok(mut cache) = self.values.lock() {
            cache.for_source(source);
            cache.revisions.push_front(revision.clone());
            cache.revisions.truncate(8);
        }
        Some(revision)
    }

    pub(super) fn digest(&self, doc: &Document, alg: DigestAlg, bytes: &[u8], l0: usize, o1: usize, end: usize) -> Vec<u8> {
        let compute = || alg.digest(&[&bytes[..l0], &bytes[o1..end]]);
        let covered = &bytes[..end];
        // An external or incrementally written buffer may use another allocation.
        // Verify every byte before attributing its digest to the immutable source.
        let Some(original) = doc.bytes().get(..end) else { return compute() };
        if !std::ptr::eq(original, covered) && original != covered {
            return compute();
        }
        let source = doc.source_identity();
        let key = (l0, o1, end, alg);
        if let Ok(mut cache) = self.values.lock() {
            cache.for_source(source.clone());
            if let Some(digest) = cache.digests.get(&key) {
                return digest.clone();
            }
        }
        let digest = compute();
        if let Ok(mut cache) = self.values.lock() {
            cache.for_source(source);
            if cache.digests.len() >= 64 {
                cache.digests.clear();
            }
            cache.digests.insert(key, digest.clone());
        }
        digest
    }
}

pub(crate) fn text(doc: &Document, d: &Dict, key: &[u8]) -> Option<String> {
    resolved(doc, d.get(key)?, |value| {
        let text = match value {
            Object::String(string) => std::borrow::Cow::Owned(string.to_text()),
            Object::Name(name) => String::from_utf8_lossy(name),
            _ => return None,
        };
        let trimmed = text.trim_matches('\0').trim();
        if trimmed.is_empty() {
            None
        } else if trimmed.len() == text.len() {
            Some(text.into_owned())
        } else {
            Some(trimmed.to_owned())
        }
    })
}

/// A signature field [`walk_sig_fields`] found.
type FieldWidgets = Vec<(Option<ObjRef>, Rc<Dict>)>;

pub(crate) struct Field {
    /// Fully qualified: the `/T` parts down the tree joined with dots, at most
    /// [`MAX_FIELD_NAME_BYTES`].
    pub(crate) name: String,
    /// The field dictionary (and its widget(s)).
    pub(super) r: Option<ObjRef>,
    pub(super) dict: Dict,
    /// A widget several fields list is listed under each of them, as one shared copy.
    pub(crate) widgets: FieldWidgets,
    /// Effective ReadOnly flag (`/Ff` bit 1): the field's own `/Ff`, else the one carried down
    /// the `/Kids` walk, else (for a field `/Fields` lists itself) the first found up `/Parent`;
    /// or'ed with the own `/Ff` of its separate widgets. Every field dictionary is cloned by the
    /// walk.
    pub(super) read_only: bool,
}

impl Field {
    /// The field's ReadOnly flag, as worked out when the field was listed.
    pub(super) fn read_only(&self) -> bool {
        self.read_only
    }

    /// The signature dictionary in /V. A field without one is unsigned, whether /V is missing,
    /// null or not a dictionary.
    pub(super) fn signature(&self, doc: &Document) -> Option<Dict> {
        self.dict.get(b"V").map(|v| doc.resolve(v)).and_then(|v| v.as_dict().cloned())
    }

    /// True when /V holds something that is neither null nor a signature dictionary: signing the
    /// field would overwrite a value we can't read as a signature.
    pub(super) fn has_foreign_value(&self, doc: &Document) -> bool {
        self.dict.get(b"V").map(|v| doc.resolve(v)).is_some_and(|v| !matches!(*v, Object::Null) && v.as_dict().is_none())
    }
}

/// A dictionary's own `/Ff`, read as the forms reader reads it: a value that is not a `u32` is
/// ignored, so the field keeps what it inherits.
fn own_flags(doc: &Document, d: &Dict) -> Option<u32> {
    d.get(b"Ff").map(|f| doc.resolve(f)).and_then(|f| f.as_int()).and_then(|f| u32::try_from(f).ok())
}

/// The `/Ff` a field inherits through `/Parent` when it has none of its own. The whole chain is
/// followed, each indirect parent once; one that loops back can't be searched to its end, so it
/// reads as ReadOnly rather than as writable. A direct parent dictionary is copied by
/// [`Document::resolve`] at its step; an indirect one is shared. `known` remembers what each
/// indirect parent led to, so fields sharing a chain walk it once between them.
fn parent_flags(doc: &Document, d: &Dict, known: &mut HashMap<ObjRef, Option<u32>>) -> Option<u32> {
    let mut owner = None::<Arc<Object>>;
    let mut path = Vec::new();
    let result = 'search: loop {
        let mut child = owner.as_deref().and_then(Object::as_dict).unwrap_or(d);
        let reference = loop {
            match child.get(b"Parent") {
                Some(Object::Dict(parent)) => {
                    if let Some(flags) = own_flags(doc, parent) {
                        break 'search Some(flags);
                    }
                    child = parent;
                }
                Some(Object::Ref(reference)) => break *reference,
                _ => break 'search None,
            }
        };
        use std::collections::hash_map::Entry;
        match known.entry(reference) {
            Entry::Occupied(previous) => break *previous.get(),
            Entry::Vacant(slot) => {
                // Re-entering a pending node means its parent chain is cyclic.
                slot.insert(Some(1));
                path.push(reference);
            }
        }
        let parent = doc.resolve(&Object::Ref(reference));
        let Some(dict) = parent.as_dict() else { break None };
        if let Some(flags) = own_flags(doc, dict) {
            break Some(flags);
        }
        owner = Some(parent);
    };
    for reference in path {
        known.insert(reference, result);
    }
    result
}

/// Most fields looked at for signature fields; real forms have far fewer. Past it no more are
/// taken, and [`list_cached`] stands for the ones not read with one row ([`unread_fields`]).
pub(super) const MAX_FIELDS: usize = 20_000;
/// Most entries read from `/Fields` and all the `/Kids` arrays together: room for a few widgets
/// for each of [`MAX_FIELDS`]. A `/Kids` array several fields list is read under each of them, so
/// this bounds the walk where the field count can't. Past it no more entries are read: fields
/// already taken are still listed, without the widgets past it.
pub(super) const MAX_ENTRIES: usize = 100_000;
/// Longest fully qualified field name read, in bytes. Real names are far shorter; a field named
/// longer is passed over, and counts as unread as fields past [`MAX_FIELDS`] do unless it is a leaf
/// of another type.
pub(crate) const MAX_FIELD_NAME_BYTES: usize = 4096;
/// Most bytes of names the walk keeps, all the fields it lists together. A kid's name repeats its
/// parent's, so under the caps above one long name over many kids would still come to 80 MB.
pub(super) const MAX_NAME_BYTES: usize = 4 << 20;

/// Every signature field the walk reads ([`walk_sig_fields`] has its caps), depth first in
/// `/Fields` order.
pub(super) fn sig_fields(doc: &Document) -> Vec<Field> {
    walk_sig_fields(doc).0
}

/// [`sig_fields`], and whether the walk read the whole form. It did not when a cap stopped it, a
/// field that is or holds a signature field was passed over for its name, a signature had no named
/// field to be listed under (a signed field without a usable /T, or a kid without one claiming a
/// signature its field doesn't have), or the form or its `/Fields` was there but of the wrong type:
/// a field it did not read may be signed, or claim one of the widgets listed.
///
/// Kids share their parent's name instead of each copying it. A kid with no /T but kids of its own
/// is a field all the same, which adds nothing to the names below it. A widget is listed under every field
/// that lists it, so two claims on one widget stay visible, and it is copied once. A field taken
/// by reference is taken where the walk first reaches it; one written in place in an indirect
/// array is queued once, however many fields list that array.
pub(crate) fn walk_sig_fields(doc: &Document) -> (Vec<Field>, bool) {
    let Some(root) = doc.root() else { return (Vec::new(), true) };
    let catalog = doc.get(root);
    let Some(form) = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm")) else { return (Vec::new(), true) };
    let form = doc.resolve(form);
    let Some(dict) = form.as_dict() else { return (Vec::new(), matches!(*form, Object::Null)) };
    let Some(top) = dict.get(b"Fields") else { return (Vec::new(), true) };
    let reference = top.as_ref();
    let top = doc.resolve(top);
    if !matches!(*top, Object::Null | Object::Array(_)) {
        return (Vec::new(), false);
    }
    let mut walk = FieldWalk {
        doc,
        entries: MAX_ENTRIES,
        fields: MAX_FIELDS,
        names: MAX_NAME_BYTES,
        whole: true,
        seen: HashSet::new(),
        copies: HashMap::new(),
        flags: HashMap::new(),
        fields_out: Vec::new(),
        pending: Vec::new(),
    };
    if let Some(fields) = top.as_array() {
        let unnamed: Rc<str> = Rc::from("");
        for (i, entry) in fields.iter().enumerate() {
            if !(walk.take_entry() && walk.take_field()) {
                break;
            }
            if let Some(slot) = slot(entry, reference, i) {
                walk.seen.insert(slot);
            }
            walk.pending.push(PendingField { entries: top.clone(), index: i, prefix: unnamed.clone(), sig: false, flags: None });
        }
    }
    walk.pending.reverse();
    while let Some(pending) = walk.pending.pop() {
        if !walk.visit(pending) {
            break;
        }
    }
    (walk.fields_out, walk.whole)
}

struct PendingField {
    entries: Arc<Object>,
    index: usize,
    prefix: Rc<str>,
    sig: bool,
    flags: Option<u32>,
}

type ObjectSlot = (ObjRef, Option<usize>);

struct FieldWalk<'a> {
    doc: &'a Document,
    entries: usize,
    fields: usize,
    names: usize,
    whole: bool,
    seen: HashSet<ObjectSlot>,
    copies: HashMap<ObjectSlot, Rc<Dict>>,
    flags: HashMap<ObjRef, Option<u32>>,
    fields_out: Vec<Field>,
    pending: Vec<PendingField>,
}

impl FieldWalk<'_> {
    fn take_entry(&mut self) -> bool {
        let available = take(&mut self.entries);
        self.whole &= available;
        available
    }

    fn take_field(&mut self) -> bool {
        let available = take(&mut self.fields);
        self.whole &= available;
        available
    }

    fn name(&mut self, dict: &Dict, prefix: Rc<str>, signature: bool) -> Option<(Rc<str>, bool)> {
        let stored = dict.get(b"T").map(|value| self.doc.resolve(value));
        let len = match stored.as_deref() {
            Some(Object::String(string)) => string.bytes.len(),
            Some(Object::Name(name)) => name.len(),
            _ => 0,
        };
        let might_hide = signature || dict.contains(b"Kids");
        if len > MAX_FIELD_NAME_BYTES * 2 + 2 {
            self.whole &= !might_hide;
            return None;
        }
        let part = text(self.doc, dict, b"T");
        let listed = signature && part.is_some();
        let name = match part {
            None => prefix,
            Some(part) if prefix.is_empty() => Rc::from(part.as_str()),
            Some(part) => Rc::from(format!("{prefix}.{part}")),
        };
        if name.len() > MAX_FIELD_NAME_BYTES {
            self.whole &= !might_hide;
            return None;
        }
        if signature && !listed && holds_signature(self.doc, dict) {
            self.whole = false;
        }
        Some((name, listed))
    }

    fn visit(&mut self, pending: PendingField) -> bool {
        let Some(value) = pending.entries.as_array().and_then(|entries| entries.get(pending.index)) else { return true };
        let own = value.as_ref();
        if own.is_some_and(|r| !self.seen.insert((r, None))) {
            return true;
        }
        let indirect = own.map(|_| self.doc.resolve(value));
        let Some(dict) = indirect.as_deref().unwrap_or(value).as_dict() else { return true };
        let signature = dict.name(b"FT").map_or(pending.sig, |name| name == b"Sig");
        let Some((name, listed)) = self.name(dict, pending.prefix, signature) else { return true };
        let flags = own_flags(self.doc, dict).or(pending.flags).or_else(|| parent_flags(self.doc, dict, &mut self.flags)).unwrap_or(0);
        let (mut widgets, mut widget_flags) = (Vec::new(), 0);
        if listed && dict.name(b"Subtype") == Some(b"Widget") {
            widgets.push((own, Rc::new(dict.clone())));
        }
        if let Some(children) = dict.get(b"Kids") {
            let (extra, extra_flags) = self.queue_children(dict, children, &name, listed, signature, flags);
            widgets.extend(extra);
            widget_flags = if dict.contains(b"Rect") { 0 } else { extra_flags };
        }
        if listed {
            let Some(remaining) = self.names.checked_sub(name.len()) else {
                self.whole = false;
                return false;
            };
            self.names = remaining;
            self.fields_out.push(Field { name: name.to_string(), r: own, dict: dict.clone(), widgets, read_only: (flags | widget_flags) & 1 != 0 });
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_children(&mut self, parent: &Dict, children: &Object, name: &Rc<str>, listed: bool, signature: bool, flags: u32) -> (FieldWidgets, u32) {
        let owned = self.doc.resolve(children);
        let Some(children_list) = owned.as_array() else { return (Vec::new(), 0) };
        let array = children.as_ref();
        let base = self.pending.len();
        let mut widgets = Vec::new();
        let mut widget_flags = 0;
        for (index, entry) in children_list.iter().enumerate() {
            if !self.take_entry() {
                break;
            }
            let reference = entry.as_ref();
            let held = reference.map(|r| self.doc.get(r));
            let Some(dict) = held.as_deref().unwrap_or(entry).as_dict() else { continue };
            let slot = slot(entry, array, index);
            if dict.contains(b"T") || dict.contains(b"Kids") {
                if slot.is_some_and(|slot| !self.seen.insert(slot)) || !self.take_field() {
                    continue;
                }
                self.pending.push(PendingField { entries: owned.clone(), index, prefix: name.clone(), sig: signature, flags: Some(flags) });
                continue;
            }
            if !listed {
                self.whole &= !(dict.name(b"FT") == Some(b"Sig") || holds_signature(self.doc, dict));
                continue;
            }
            if holds_signature(self.doc, dict) && dict.get(b"V") != parent.get(b"V") {
                self.whole = false;
            }
            let cached = reference.map(|r| (r, None)).or(slot);
            let widget = match cached {
                Some(key) => self.copies.entry(key).or_insert_with(|| Rc::new(dict.clone())).clone(),
                None => Rc::new(dict.clone()),
            };
            widgets.push((reference, widget));
            widget_flags |= own_flags(self.doc, dict).unwrap_or(0);
        }
        self.pending[base..].reverse();
        (widgets, widget_flags)
    }
}

/// The slot of an entry written in place in an indirect array, which tells it apart when several
/// fields list that array. An entry by reference, or in a direct array (one owner), has none.
fn slot(entry: &Object, array: Option<ObjRef>, i: usize) -> Option<(ObjRef, Option<usize>)> {
    array.filter(|_| entry.as_ref().is_none()).map(|a| (a, Some(i)))
}

/// Whether `d`'s own /V is a signature dictionary.
fn holds_signature(doc: &Document, d: &Dict) -> bool {
    d.get(b"V").is_some_and(|v| doc.resolve(v).as_dict().is_some())
}

/// Take one from a budget; false once it is spent.
fn take(left: &mut usize) -> bool {
    let some = *left > 0;
    *left = left.saturating_sub(1);
    some
}

#[derive(Default)]
struct WidgetPages {
    pages: HashMap<ObjRef, usize>,
    annotations: HashMap<ObjRef, usize>,
}

impl WidgetPages {
    fn read(doc: &Document) -> Self {
        let mut indices = Self::default();
        for (index, reference) in baya_pdf_annot::page_refs(doc).unwrap_or_default().into_iter().enumerate() {
            indices.pages.insert(reference, index);
            let object = doc.get(reference);
            let Some(entries) = object.as_dict().and_then(|dict| dict.get(b"Annots")) else { continue };
            let shared = entries.as_ref().map(|_| doc.resolve(entries));
            if let Some(entries) = shared.as_deref().unwrap_or(entries).as_array() {
                indices.annotations.extend(entries.iter().filter_map(Object::as_ref).map(|r| (r, index)));
            }
        }
        indices
    }

    fn page(&self, reference: Option<ObjRef>, widget: &Dict) -> Option<usize> {
        reference.and_then(|r| self.annotations.get(&r).copied()).or_else(|| self.pages.get(&widget.reference(b"P")?).copied())
    }
}

/// Whether a signature widget is shown on its page: it isn't Hidden (`/F` bit 2) or NoView (bit 6),
/// as the forms crate reads a widget's flags, and its `/Rect` is four finite numbers whose box,
/// corners in either order, is wider and taller than half a point. The page badge
/// ([`SignatureInfo::visible`]) and the redrawn status layers ([`crate::show_status_layers`]) both
/// go by it, so they never disagree about a widget.
pub(crate) fn widget_shown(doc: &Document, widget: &Dict) -> bool {
    let flags = widget_flags(doc, widget);
    if flags & (2 | 32) != 0 {
        return false;
    }
    widget_rect(doc, widget)
        .is_some_and(|[x0, y0, x1, y1]| [x0, y0, x1, y1].into_iter().all(f64::is_finite) && (x1 - x0).abs() > 0.5 && (y1 - y0).abs() > 0.5)
}

pub(super) fn widget_flags(doc: &Document, widget: &Dict) -> i64 {
    widget.get(b"F").and_then(|value| resolved(doc, value, Object::as_int)).unwrap_or(0)
}

pub(super) fn widget_rect(doc: &Document, widget: &Dict) -> Option<[f64; 4]> {
    resolved(doc, widget.get(b"Rect")?, |rect| {
        let mut coordinates = rect.as_array()?.iter().filter_map(|number| resolved(doc, number, Object::as_f64));
        let values = [coordinates.next()?, coordinates.next()?, coordinates.next()?, coordinates.next()?];
        coordinates.next().is_none().then_some(values)
    })
}

fn resolved<T>(doc: &Document, object: &Object, read: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { read(&doc.resolve(object)) } else { read(object) }
}

/// List and validate every signature field. `bytes` is the file as stored (the ranges index it).
/// A form not read whole ([`walk_sig_fields`]) gets one more row, signed and of unknown validity,
/// for the fields not read: any of them may be signed, so the document still counts as signed.
pub fn list(doc: &Document, bytes: &[u8], trust: &TrustStore) -> Vec<SignatureInfo> {
    list_cached(doc, bytes, trust, &DigestCache::default())
}

/// [`list`], reusing digests and standalone-timestamp discovery from `cache`. Field/widget
/// structure and validation against `bytes` and `trust` are read again on every call.
pub fn list_cached(doc: &Document, bytes: &[u8], trust: &TrustStore, cache: &DigestCache) -> Vec<SignatureInfo> {
    let (fields, whole) = walk_sig_fields(doc);
    let pages = if fields.is_empty() { WidgetPages::default() } else { WidgetPages::read(doc) };
    let mut use_count = HashMap::<ObjRef, usize>::new();
    for reference in fields.iter().filter_map(|field| field.dict.reference(b"V")) {
        *use_count.entry(reference).or_default() += 1;
    }
    let mut rows = Vec::with_capacity(fields.len() + usize::from(!whole));
    for field in fields {
        let mut row = empty_signature(field.name.clone());
        row.read_only = field.read_only();
        if let Some((reference, widget)) = field.widgets.first() {
            row.page = pages.page(*reference, widget);
            row.rect = widget_rect(doc, widget).map(|[x0, y0, x1, y1]| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]);
            row.visible = widget_shown(doc, widget);
        }
        if let Some(signature) = field.signature(doc) {
            row.signed = true;
            if field.dict.reference(b"V").and_then(|r| use_count.get(&r)).is_some_and(|&n| n > 1) {
                row.details.push(Detail::of(
                    "The signature could not be checked ({}).",
                    Fill::Reason("more than one field refers to the same signature value".to_owned()),
                ));
            } else {
                validate_into(SignatureValidation { doc, bytes, trust, field: Some(&field), stamp_ref: None, info: &mut row, cache }, &signature);
            }
        }
        rows.push(row);
    }
    let standalone = cache.timestamp_candidates(doc).into_iter().filter(|r| !use_count.contains_key(r)).map(|r| r.num).collect();
    for (reference, object) in doc.scan_objects_subset(standalone) {
        let Ok(object) = object else { continue };
        if use_count.contains_key(&reference) || !is_document_timestamp(&object) {
            continue;
        }
        let Some(signature) = object.as_dict() else { continue };
        let mut row = empty_signature("DocumentTimestamp".to_owned());
        row.signed = true;
        row.sub_filter = Some("ETSI.RFC3161".to_owned());
        row.doc_timestamp = true;
        row.timestamp = true;
        validate_doc_timestamp(SignatureValidation { doc, bytes, trust, field: None, stamp_ref: Some(reference), info: &mut row, cache }, signature);
        rows.push(row);
    }
    if !whole {
        rows.push(unread_fields());
    }
    rows
}

fn empty_signature(field: String) -> SignatureInfo {
    SignatureInfo {
        field,
        signed: false,
        read_only: false,
        page: None,
        rect: None,
        visible: false,
        signer: None,
        certificate: None,
        chain: Vec::new(),
        date: None,
        signing_time: None,
        reason: None,
        location: None,
        contact: None,
        sub_filter: None,
        doc_timestamp: false,
        certify: None,
        revision: 0,
        signed_len: 0,
        digest: None,
        algorithm: None,
        timestamp: false,
        timestamp_time: None,
        status: Status::Unknown,
        modification: Modification::None,
        verdict_shown: false,
        details: Vec::new(),
    }
}

/// The row [`list_cached`] adds for the fields a walk cut short did not read ([`walk_sig_fields`]).
/// Any of them may be signed, so the row is signed, of unknown validity: the document still counts
/// as signed, and nothing rewrites it in full.
fn unread_fields() -> SignatureInfo {
    let mut row = empty_signature("UnreadFields".to_owned());
    row.signed = true;
    row.details.push(Detail::plain(
        "This form has too many fields, or a field name too long, for Baya PDF to read them all. Any signature among the rest is not listed, so the document is treated as signed.",
    ));
    row
}

/// A widget's `/MK /R` as a quarter turn (0, 90, 180 or 270); missing, malformed or not a
/// multiple of 90 counts as 0, as `baya-pdf-forms` reads it for the fields it draws.
pub(super) fn mk_rotation(doc: &Document, widget: &Dict) -> i64 {
    let rotation = widget.get(b"MK").and_then(|value| {
        resolved(doc, value, |appearance| {
            let rotation = appearance.as_dict()?.get(b"R")?;
            resolved(doc, rotation, |rotation| {
                if let Some(integer) = rotation.as_int() {
                    return Some(integer);
                }
                let real = rotation.as_f64()?;
                (real.is_finite() && real.abs() <= 1.0e6).then(|| real.round() as i64)
            })
        })
    });
    match rotation.unwrap_or_default().rem_euclid(360) {
        turn @ (90 | 180 | 270) => turn,
        _ => 0,
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;

    /// A document whose AcroForm lists a signature field `depth` levels below a root field, with
    /// `ff` on that root: the flag reaches the leaf through `/Kids`, not through `/Parent`.
    fn field_doc(depth: usize, ff: Option<i64>) -> Document {
        let mut doc = Document::new_empty();
        let mut leaf = Dict::new();
        leaf.set(b"T".to_vec(), Object::Name(b"leaf".to_vec()));
        let mut kid = doc.add(Object::Dict(leaf));
        for _ in 1..depth {
            let mut d = Dict::new();
            // Each level is a field of its own (`/T`), so the walk follows `/Kids` through it.
            d.set(b"T".to_vec(), Object::Name(b"mid".to_vec()));
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(kid)]));
            kid = doc.add(Object::Dict(d));
        }
        let mut top = Dict::new();
        top.set(b"T".to_vec(), Object::Name(b"root".to_vec()));
        top.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
        if let Some(ff) = ff {
            top.set(b"Ff".to_vec(), Object::Int(ff));
        }
        top.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(kid)]));
        let top_ref = doc.add(Object::Dict(top));
        let mut form = Dict::new();
        form.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(top_ref)]));
        let form_ref = doc.add(Object::Dict(form));
        let root = doc.root().expect("a catalog");
        doc.update_dict(root, |d| d.set(b"AcroForm".to_vec(), Object::Ref(form_ref))).expect("catalog");
        doc
    }

    #[test]
    fn a_read_only_flag_is_inherited_through_kids() {
        let leaf = |doc: &Document| sig_fields(doc).into_iter().find(|f| f.name.ends_with("leaf")).expect("the leaf field");
        assert!(leaf(&field_doc(3, Some(1))).read_only());
        assert!(!leaf(&field_doc(3, Some(0))).read_only());
        assert!(!leaf(&field_doc(3, None)).read_only(), "a short chain with no flags is writable");
        // 80 levels deep the flag still reaches the leaf: the walk carries it, not a /Parent scan
        assert!(leaf(&field_doc(80, Some(1))).read_only());
    }

    /// A signature field listed directly in `/Fields`, under `depth` parents linked by `/Parent`
    /// alone, the topmost carrying `ff` (or, with `cycle`, linking back to the field).
    fn parent_chain_doc(depth: usize, ff: Option<i64>, cycle: bool) -> Document {
        let mut doc = Document::new_empty();
        let mut leaf = Dict::new();
        leaf.set(b"T".to_vec(), Object::Name(b"leaf".to_vec()));
        leaf.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
        let leaf_ref = doc.add(Object::Dict(leaf.clone()));
        let mut parent = leaf_ref;
        for i in 0..depth {
            let mut d = Dict::new();
            if i + 1 == depth {
                match (ff, cycle) {
                    (_, true) => d.set(b"Parent".to_vec(), Object::Ref(leaf_ref)),
                    (Some(ff), _) => d.set(b"Ff".to_vec(), Object::Int(ff)),
                    _ => {}
                }
            }
            let this = doc.add(Object::Dict(d));
            doc.update_dict(parent, |p| p.set(b"Parent".to_vec(), Object::Ref(this))).expect("parent");
            parent = this;
        }
        let mut form = Dict::new();
        form.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(leaf_ref)]));
        let form_ref = doc.add(Object::Dict(form));
        let root = doc.root().expect("a catalog");
        doc.update_dict(root, |d| d.set(b"AcroForm".to_vec(), Object::Ref(form_ref))).expect("catalog");
        doc
    }

    #[test]
    fn a_read_only_flag_is_inherited_through_a_long_parent_chain() {
        let leaf = |doc: &Document| sig_fields(doc).into_iter().find(|f| f.name == "leaf").expect("the leaf field");
        assert!(leaf(&parent_chain_doc(3, Some(1), false)).read_only());
        assert!(leaf(&parent_chain_doc(200, Some(1), false)).read_only(), "past 64 parents");
        assert!(!leaf(&parent_chain_doc(200, Some(0), false)).read_only());
        assert!(!leaf(&parent_chain_doc(200, None, false)).read_only());
        assert!(leaf(&parent_chain_doc(5, None, true)).read_only(), "a loop can't be searched to its end");
    }

    fn with_fields(mut doc: Document, listed: Vec<ObjRef>) -> Document {
        let mut form = Dict::new();
        form.set(b"Fields".to_vec(), Object::Array(listed.into_iter().map(Object::Ref).collect()));
        let form_ref = doc.add(Object::Dict(form));
        let root = doc.root().expect("a catalog");
        doc.update_dict(root, |d| d.set(b"AcroForm".to_vec(), Object::Ref(form_ref))).expect("catalog");
        doc
    }

    fn dict(entries: &[(&str, Object)]) -> Dict {
        let mut d = Dict::new();
        for (k, v) in entries {
            d.set(k.as_bytes().to_vec(), v.clone());
        }
        d
    }

    fn read_only_of(doc: &Document, name: &str) -> bool {
        sig_fields(doc).into_iter().find(|f| f.name == name).expect("the field").read_only()
    }

    #[test]
    fn a_separate_widgets_own_flag_counts() {
        let build = |widget_ff: i64| {
            let mut doc = Document::new_empty();
            let widget = doc.add(Object::Dict(dict(&[("Subtype", Object::name("Widget")), ("Ff", Object::Int(widget_ff))])));
            let field = doc.add(Object::Dict(dict(&[
                ("T", Object::Name(b"sig".to_vec())),
                ("FT", Object::name("Sig")),
                ("Kids", Object::Array(vec![Object::Ref(widget)])),
            ])));
            with_fields(doc, vec![field])
        };
        assert!(read_only_of(&build(1), "sig"));
        assert!(!read_only_of(&build(0), "sig"));
    }

    #[test]
    fn a_flag_that_is_not_a_u32_is_ignored_as_the_forms_reader_ignores_it() {
        let top = |ff: i64| {
            let mut doc = Document::new_empty();
            let field = doc.add(Object::Dict(dict(&[("T", Object::Name(b"sig".to_vec())), ("FT", Object::name("Sig")), ("Ff", Object::Int(ff))])));
            with_fields(doc, vec![field])
        };
        assert!(!read_only_of(&top(-1), "sig"), "-1 sets every bit as an i64, and no bit as a u32 flag");
        // The kid's -2 is dropped, so it keeps the ReadOnly its parent field set.
        let mut doc = Document::new_empty();
        let kid = doc.add(Object::Dict(dict(&[("T", Object::Name(b"kid".to_vec())), ("Ff", Object::Int(-2))])));
        let field = doc.add(Object::Dict(dict(&[
            ("T", Object::Name(b"sig".to_vec())),
            ("FT", Object::name("Sig")),
            ("Ff", Object::Int(1)),
            ("Kids", Object::Array(vec![Object::Ref(kid)])),
        ])));
        assert!(read_only_of(&with_fields(doc, vec![field]), "sig.kid"));
    }

    #[test]
    fn a_kids_ancestor_governs_before_parent_does() {
        let mut doc = Document::new_empty();
        let parent = doc.add(Object::Dict(dict(&[("Ff", Object::Int(0))])));
        let kid = doc.add(Object::Dict(dict(&[("T", Object::Name(b"kid".to_vec())), ("Parent", Object::Ref(parent))])));
        let field = doc.add(Object::Dict(dict(&[
            ("T", Object::Name(b"sig".to_vec())),
            ("FT", Object::name("Sig")),
            ("Ff", Object::Int(1)),
            ("Kids", Object::Array(vec![Object::Ref(kid)])),
        ])));
        assert!(read_only_of(&with_fields(doc, vec![field]), "sig.kid"));
    }

    #[test]
    fn fields_sharing_a_long_parent_chain_read_it_correctly() {
        let mut doc = Document::new_empty();
        let mut above = doc.add(Object::Dict(dict(&[("Ff", Object::Int(1))])));
        for _ in 0..300 {
            above = doc.add(Object::Dict(dict(&[("Parent", Object::Ref(above))])));
        }
        let listed: Vec<ObjRef> = (0..50)
            .map(|i| {
                doc.add(Object::Dict(dict(&[
                    ("T", Object::Name(format!("f{i}").into_bytes())),
                    ("FT", Object::name("Sig")),
                    ("Parent", Object::Ref(above)),
                ])))
            })
            .collect();
        let doc = with_fields(doc, listed);
        let fields = sig_fields(&doc);
        assert_eq!(fields.len(), 50);
        assert!(fields.iter().all(Field::read_only));
    }
}
