use super::types::{Modification, kind};
use super::{Dict, Document, HashMap, HashSet, ObjRef, Object};
use std::cell::{Cell, OnceCell};

/// The most annotation-list entries one classification expands. Pages sharing one long /Annots
/// array, or many pages rewritten to list one, would otherwise cost pages × entries; past this
/// the lists are not compared, and the change is refused.
const MAX_ANNOT_ENTRIES: usize = 1 << 22;

struct SignedPages {
    refs: Vec<ObjRef>,
    contents: HashSet<u32>,
    pages: HashSet<u32>,
    arrays: HashSet<u32>,
    annotations: HashSet<u32>,
    complete: bool,
}

impl SignedPages {
    fn read(doc: &Document, budget: &Cell<usize>) -> Self {
        let refs = baya_pdf_annot::page_refs(doc).unwrap_or_default();
        let mut contents = HashSet::new();
        let mut pages = HashSet::new();
        let mut arrays = HashSet::new();
        let mut annotations = HashSet::new();
        let mut complete = true;
        for &page in &refs {
            pages.insert(page.num);
            let object = doc.get(page);
            let Some(dict) = object.as_dict() else { continue };
            match dict.get(b"Contents") {
                Some(Object::Ref(r)) => {
                    contents.insert(r.num);
                    if let Some(entries) = doc.get(*r).as_array() {
                        contents.extend(entries.iter().filter_map(Object::as_ref).map(|r| r.num));
                    }
                }
                Some(Object::Array(entries)) => contents.extend(entries.iter().filter_map(Object::as_ref).map(|r| r.num)),
                _ => {}
            }
            if let Some(list) = dict.get(b"Annots")
                && list.as_ref().is_none_or(|r| arrays.insert(r.num))
                && complete
            {
                match annot_refs(doc, Some(list), budget) {
                    Some(found) => annotations.extend(found.into_iter().map(|r| r.num)),
                    None => complete = false,
                }
            }
        }
        Self { refs, contents, pages, arrays, annotations, complete }
    }
}

fn same_location(doc: &Document, old: &Document, number: u32) -> bool {
    use craft_pdf::cos::XrefEntry;
    if doc.is_edited(number) {
        return false;
    }
    let current = doc.xref_entry(number);
    if current != old.xref_entry(number) {
        return false;
    }
    match current {
        Some(XrefEntry::InFile { .. }) => true,
        Some(XrefEntry::InStream { stream, .. }) => !doc.is_edited(stream) && doc.xref_entry(stream) == old.xref_entry(stream),
        _ => false,
    }
}

fn accepts_signed_refs(doc: &Document, old: &Document, number: u32, original: &OnceCell<Option<HashSet<ObjRef>>>) -> bool {
    let before = old.accepted_generations(number);
    let after = doc.accepted_generations(number);
    if before.is_empty() || before == after {
        return true;
    }
    if after.is_empty() || !after.iter().all(|g| before.contains(g)) {
        return false;
    }
    original.get_or_init(|| references(old)).as_ref().is_some_and(|references| {
        before.iter().filter(|g| !after.contains(g)).all(|generation| !references.contains(&ObjRef { num: number, generation: *generation }))
    })
}

fn permits(change: &'static str, level: Option<u8>) -> bool {
    matches!(change, kind::SIGNATURE | kind::SECURITY_STORE | kind::METADATA)
        || change == kind::FORM_FILL && matches!(level, None | Some(2 | 3))
        || change == kind::COMMENTS && matches!(level, None | Some(3))
}

fn record(changes: &mut Vec<&'static str>, change: &'static str) {
    if !changes.contains(&change) {
        changes.push(change);
    }
}

/// Classify changes using each object's role in the signed revision.
pub(super) fn classify_changes(doc: &Document, old: Option<Document>, level: Option<u8>) -> Modification {
    let Some(old) = old else { return Modification::Disallowed(vec![kind::UNREADABLE]) };
    let mut disallowed = Vec::new();
    let mut allowed = Vec::new();
    let annot_budget = Cell::new(MAX_ANNOT_ENTRIES);
    let pages = SignedPages::read(&old, &annot_budget);
    if !pages.complete {
        record(&mut disallowed, kind::OTHER);
    }
    let (page_nodes, kids_arrays) = page_tree_nodes(&old).unwrap_or_else(|| {
        record(&mut disallowed, kind::PAGES);
        Default::default()
    });
    let signed_resources = signed_page_resources(&old, &pages.refs).unwrap_or_else(|| {
        record(&mut disallowed, kind::PAGE_CONTENT);
        HashMap::new()
    });
    let old_xfa_data = xfa_data_packets(&old);
    let dss = dss_parts(doc, &old);
    let catalog = old.root().map(|r| old.get(r));
    let catalog_ref = |key| catalog.as_deref()?.as_dict()?.reference(key).map(|r| r.num);
    let classifier = ChangedObjectClassifier {
        doc,
        old: &old,
        old_content: &pages.contents,
        old_metadata: catalog_ref(b"Metadata"),
        old_xfa_data: &old_xfa_data,
        signed_pages: &pages.pages,
        signed_annots: &pages.arrays,
        page_nodes: &page_nodes,
        kids_arrays: &kids_arrays,
        old_form: catalog_ref(b"AcroForm"),
        placed_annots: &pages.annotations,
        annot_budget: &annot_budget,
        signed_resources: &signed_resources,
        old_info: old.trailer().reference(b"Info").map(|r| r.num),
        dss: &dss,
    };
    let is_page_role = |number| pages.contents.contains(&number) || pages.pages.contains(&number) || signed_resources.contains_key(&number);
    let violation = |number| if is_page_role(number) { kind::PAGE_CONTENT } else { kind::OTHER };
    for &(_, number) in doc.xref_oddities().iter().filter(|o| !old.xref_oddities().contains(o)) {
        let category = if pages.contents.contains(&number) || pages.pages.contains(&number) { kind::PAGE_CONTENT } else { kind::OTHER };
        record(&mut disallowed, category);
    }
    refuse_unlisted_bodies(doc, &old, &is_page_role, &mut disallowed);
    if doc.root() != old.root() {
        record(&mut disallowed, kind::STRUCTURE);
    }
    let current = doc.object_numbers();
    let original_references = OnceCell::new();
    for &number in &current {
        if same_location(doc, &old, number) {
            continue;
        }
        if !accepts_signed_refs(doc, &old, number, &original_references) {
            record(&mut disallowed, violation(number));
            continue;
        }
        if !(doc.is_edited(number) || doc.xref_entry_is_exact(number)) {
            record(&mut disallowed, kind::OTHER);
            continue;
        }
        let reference = ObjRef { num: number, generation: doc.generation(number) };
        let after = doc.get(reference);
        let before = old.try_get(number).ok().filter(|value| !matches!(value.as_ref(), Object::Null));
        if before.as_deref().is_some_and(|value| same_object(value, &after)) {
            continue;
        }
        if let Some(kind) = classifier.classify(reference, &after, before.as_deref()) {
            record(if permits(kind, level) { &mut allowed } else { &mut disallowed }, kind);
        }
    }
    let current: HashSet<_> = current.into_iter().collect();
    for number in old.object_numbers().into_iter().filter(|n| !current.contains(n)) {
        let value = old.get(ObjRef { num: number, generation: old.generation(number) });
        let serialization = matches!(value.as_ref(), Object::Stream(s) if matches!(s.dict.name(b"Type"), Some(b"XRef" | b"ObjStm")));
        if is_page_role(number) || !serialization {
            record(&mut disallowed, violation(number));
        }
    }
    if level == Some(1) {
        only_validation_data(&mut allowed, &mut disallowed, doc, &old);
    }
    if disallowed.is_empty() { Modification::Allowed(allowed) } else { Modification::Disallowed(disallowed) }
}

/// DocMDP P=1 ("no changes allowed") permits only validation data to follow the signed revision:
/// the security store, and document timestamps that draw nothing. A later approval signature, a
/// visible widget or a changed catalog `/Perms` breaks the certification.
fn only_validation_data(allowed: &mut Vec<&'static str>, disallowed: &mut Vec<&'static str>, doc: &Document, old: &Document) {
    if let Some(position) = allowed.iter().position(|category| *category == kind::SIGNATURE)
        && !only_invisible_timestamps_added(doc, old)
    {
        allowed.remove(position);
        record(disallowed, kind::SIGNATURE);
    }
    let perms_match = catalog_value(doc, b"Perms", |current| catalog_value(old, b"Perms", |signed| same_entry(current, signed)));
    if !perms_match {
        record(disallowed, kind::STRUCTURE);
    }
}

/// Whether every signature object `doc` gained or changed since the signed revision `old` is an
/// invisible document timestamp. A signature annotation (a widget, or a dictionary carrying a
/// signature value or role) that the signed revision did not hold byte for byte must be a
/// `/SubFilter /ETSI.RFC3161` value in a widget that shows nothing — no positive-area `/Rect`,
/// or the Hidden or NoView flag set. An approval signature, an empty signature widget, or a
/// visible one fails, whatever `/Type` or `/SubFilter` it claims. Judged on the objects
/// themselves, not on the `/AcroForm /Fields` listing, so a widget with no `/T` or one reached
/// only through a page's `/Annots` is covered too.
fn only_invisible_timestamps_added(doc: &Document, old: &Document) -> bool {
    doc.object_numbers().into_iter().all(|number| {
        let current = doc.get(ObjRef::new(number, doc.generation(number)));
        let Some(dict) = current.as_dict() else { return true };
        let signature_value = matches!(dict.name(b"Type"), Some(b"Sig" | b"DocTimeStamp"));
        let signature_field = dict.name(b"FT") == Some(b"Sig") || dict.name(b"Subtype") == Some(b"Widget");
        if !signature_value && !signature_field {
            return true;
        }
        if old.try_get(number).is_ok_and(|original| !matches!(original.as_ref(), Object::Null) && same_object(&original, &current)) {
            return true;
        }
        if signature_field && timestamp_widget_visible(doc, dict) {
            return false;
        }
        if signature_value {
            return super::validate::is_doc_timestamp(dict);
        }
        let value = dict.get(b"V").map(|value| doc.resolve(value));
        value.as_deref().and_then(Object::as_dict).is_some_and(super::validate::is_doc_timestamp)
    })
}

fn timestamp_widget_visible(doc: &Document, widget: &Dict) -> bool {
    super::listing::widget_flags(doc, widget) & (2 | 32) == 0
        && super::listing::widget_rect(doc, widget).is_some_and(|[x0, y0, x1, y1]| (x0 - x1).abs() > 0.5 && (y0 - y1).abs() > 0.5)
}

struct ChangedObjectClassifier<'a> {
    doc: &'a Document,
    old: &'a Document,
    old_content: &'a HashSet<u32>,
    old_metadata: Option<u32>,
    old_xfa_data: &'a HashSet<u32>,
    signed_pages: &'a HashSet<u32>,
    signed_annots: &'a HashSet<u32>,
    page_nodes: &'a HashSet<u32>,
    kids_arrays: &'a HashSet<u32>,
    placed_annots: &'a HashSet<u32>,
    annot_budget: &'a Cell<usize>,
    signed_resources: &'a HashMap<u32, bool>,
    old_info: Option<u32>,
    old_form: Option<u32>,
    dss: &'a HashSet<u32>,
}

impl ChangedObjectClassifier<'_> {
    fn classify(&self, r: ObjRef, new: &Object, before: Option<&Object>) -> Option<&'static str> {
        let number = r.num;
        if let Some(category) = self.resource_kind(r, new, before) {
            return Some(category);
        }
        if self.dss.contains(&number) {
            return Some(kind::SECURITY_STORE);
        }
        match new {
            Object::Dict(dict) => self.dictionary_role(number, dict, before.and_then(Object::as_dict)),
            Object::Stream(stream) => self.stream_role(number, stream, before),
            Object::Array(_) if before.is_some() && self.kids_arrays.contains(&number) => Some(kind::PAGES),
            Object::Array(_) if self.signed_annots.contains(&number) && before.is_some_and(|value| value.as_array().is_some()) => {
                self.compare_annotations(before, Some(new))
            }
            _ => before.map(|_| kind::OTHER),
        }
    }

    fn resource_kind(&self, r: ObjRef, new: &Object, before: Option<&Object>) -> Option<&'static str> {
        let extensible = *self.signed_resources.get(&r.num)?;
        if extensible && new.as_dict().is_some_and(|dict| self.keeps_previous_entries(dict, before)) {
            return None;
        }
        Some(kind::PAGE_CONTENT)
    }

    fn keeps_previous_entries(&self, dict: &Dict, before: Option<&Object>) -> bool {
        before.and_then(Object::as_dict).is_some_and(|previous| previous.iter().all(|(key, value)| same_entry(dict.get(key), Some(value))))
    }

    fn compare_annotations(&self, before: Option<&Object>, now: Option<&Object>) -> Option<&'static str> {
        let Some(previous) = annot_refs(self.old, before, self.annot_budget) else {
            return Some(kind::OTHER);
        };
        let Some(current) = annot_refs(self.doc, now, self.annot_budget) else {
            return Some(kind::OTHER);
        };
        self.annots_change(&previous, &current)
    }

    /// A signed page's annotations going from `was` to `now`, compared by object number. Only an
    /// entry that resolves is on the page: one rewritten to a generation its slot does not accept
    /// draws nothing, whatever its number. `None` when the page shows the same annotations in
    /// the same order.
    fn annots_change(&self, was: &[ObjRef], now: &[ObjRef]) -> Option<&'static str> {
        let originals: Vec<_> =
            was.iter().filter(|reference| !matches!(self.old.get(**reference).as_ref(), Object::Null)).map(|reference| reference.num).collect();
        let mut kept = HashSet::new();
        let original_numbers: HashSet<_> = originals.iter().copied().collect();
        let mut prior_order = originals.iter().copied();
        let mut comments = false;
        let is_widget = |number| {
            self.old.try_get(number).ok().is_some_and(|object| object.as_dict().is_some_and(|dict| dict.name(b"Subtype") == Some(b"Widget")))
        };
        let mut added = Vec::new();
        for &reference in now {
            if matches!(self.doc.get(reference).as_ref(), Object::Null) {
                continue;
            }
            if original_numbers.contains(&reference.num) {
                kept.insert(reference.num);
                comments |= prior_order.next() != Some(reference.num);
            } else {
                if self.placed_annots.contains(&reference.num) {
                    if is_widget(reference.num) {
                        return Some(kind::OTHER);
                    }
                    comments = true;
                }
                added.push(reference);
            }
        }
        for removed in original_numbers.difference(&kept) {
            if is_widget(*removed) {
                return Some(kind::OTHER);
            }
            comments = true;
        }
        comments |= prior_order.next().is_some();
        if comments { Some(kind::COMMENTS) } else { (!added.is_empty()).then(|| added_annots(self.doc, &added)) }
    }

    fn dictionary_role(&self, number: u32, dict: &Dict, before: Option<&Dict>) -> Option<&'static str> {
        if self.signed_pages.contains(&number) {
            return self.page_change_kind(dict, before);
        }
        let category = before
            .map(|signed| {
                let old_root = self.old.root().map(|root| root.num);
                match number {
                    node if self.page_nodes.contains(&node) => kind::PAGES,
                    catalog if old_root == Some(catalog) => catalog_kind(self.doc, self.old, dict, signed),
                    form if self.old_form == Some(form) => acroform_kind(self.doc, self.old, dict, Some(signed)),
                    info if self.old_info == Some(info) => kind::METADATA,
                    _ => change_kind(self.doc, self.old, dict, Some(signed)),
                }
            })
            .unwrap_or_else(|| change_kind(self.doc, self.old, dict, None));
        Some(category)
    }

    /// A changed object that was a page in the signed revision, judged by what the page shows
    /// rather than by any `/Type` its new version carries. Only its annotations may change (see
    /// [`Self::annots_change`]); any other difference (content, resources, a relabelled or dropped
    /// `/Type`) is a page content change.
    fn page_change_kind(&self, d: &Dict, before: Option<&Dict>) -> Option<&'static str> {
        let Some(previous) = before.filter(|original| same_but_annots(d, original)) else {
            return Some(kind::PAGE_CONTENT);
        };
        self.compare_annotations(previous.get(b"Annots"), d.get(b"Annots"))
    }

    fn stream_role(&self, number: u32, stream: &craft_pdf::cos::Stream, before: Option<&Object>) -> Option<&'static str> {
        if self.old_content.contains(&number) {
            return Some(kind::PAGE_CONTENT);
        }
        let original = before?;
        if matches!(original, Object::Stream(value) if matches!(value.dict.name(b"Type"), Some(b"XRef" | b"ObjStm"))) {
            return None;
        }
        let role = match number {
            metadata if self.old_metadata == Some(metadata) && stream.dict.name(b"Type") == Some(b"Metadata") => kind::METADATA,
            data if self.old_xfa_data.contains(&data) => kind::FORM_FILL,
            _ => kind::OTHER,
        };
        Some(role)
    }
}

/// The streams of `doc`'s XFA form that hold its data and state: the `datasets` and `form`
/// packets of the AcroForm's `/XFA` array (name, stream, name, stream, …). A form given as one
/// XFA stream holds its template too, and is not listed.
fn xfa_data_packets(doc: &Document) -> HashSet<u32> {
    catalog_value(doc, b"AcroForm", |form| {
        let Some(xfa) = form.and_then(Object::as_dict).and_then(|dict| dict.get(b"XFA")) else { return HashSet::new() };
        let held = xfa.as_ref().map(|_| doc.resolve(xfa));
        let Some(items) = held.as_deref().unwrap_or(xfa).as_array() else { return HashSet::new() };
        items
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|[name, stream]| {
                let reference = stream.as_ref()?;
                let held = name.as_ref().map(|_| doc.resolve(name));
                let name = held.as_deref().unwrap_or(name).as_string()?.to_text();
                matches!(name.as_str(), "datasets" | "form").then_some(reference.num)
            })
            .collect()
    })
}

/// Where an object sits in the Document Security Store (ISO 32000-2 §12.8.4.3).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DssRole {
    /// The `/DSS` dictionary.
    Dss,
    /// A `/Certs`, `/CRLs`, `/OCSPs` (or a VRI entry's `/Cert`, `/CRL`, `/OCSP`) array.
    DataArray,
    /// A certificate, CRL, OCSP response or timestamp token stream.
    Data,
    /// The `/VRI` dictionary.
    VriMap,
    /// One entry of `/VRI`.
    VriEntry,
}

/// The indirect objects the catalog's `/DSS` reaches by the keys the standard defines, and the
/// role each plays there. Any other key is not followed: `/DSS << /X 5 0 R >>` does not make
/// object 5 part of the store.
fn dss_walk(doc: &Document) -> Option<HashSet<(ObjRef, DssRole)>> {
    let Some(catalog) = doc.root().map(|root| doc.get(root)) else { return Some(HashSet::new()) };
    let Some(dss) = catalog.as_dict().and_then(|c| c.get(b"DSS")) else { return Some(HashSet::new()) };
    let mut walk = DssWalk { doc, left: 100_000, found: HashSet::new() };
    walk.visit(dss, DssRole::Dss)?;
    Some(walk.found)
}

struct DssWalk<'a> {
    doc: &'a Document,
    left: usize,
    found: HashSet<(ObjRef, DssRole)>,
}

impl DssWalk<'_> {
    fn visit(&mut self, object: &Object, role: DssRole) -> Option<()> {
        self.left = self.left.checked_sub(1)?;
        let direct = if let Some(reference) = object.as_ref() {
            if !self.found.insert((reference, role)) || role == DssRole::Data {
                return Some(());
            }
            Some(self.doc.resolve(object))
        } else {
            None
        };
        match (role, direct.as_deref().unwrap_or(object)) {
            (DssRole::Dss, Object::Dict(dict)) => {
                self.visit_keys(dict, b"Certs", b"CRLs", b"OCSPs")?;
                if let Some(vri) = dict.get(b"VRI") {
                    self.visit(vri, DssRole::VriMap)?;
                }
            }
            (DssRole::VriEntry, Object::Dict(dict)) => {
                self.visit_keys(dict, b"Cert", b"CRL", b"OCSP")?;
                if let Some(timestamp) = dict.get(b"TS") {
                    self.visit(timestamp, DssRole::Data)?;
                }
            }
            (DssRole::VriMap, Object::Dict(dict)) => {
                for (_, entry) in dict.iter() {
                    self.visit(entry, DssRole::VriEntry)?;
                }
            }
            (DssRole::DataArray, Object::Array(array)) => {
                for value in array {
                    self.visit(value, DssRole::Data)?;
                }
            }
            _ => {}
        }
        Some(())
    }

    fn visit_keys(&mut self, dict: &Dict, cert: &[u8], crl: &[u8], ocsp: &[u8]) -> Option<()> {
        for entry in [cert, crl, ocsp].into_iter().filter_map(|key| dict.get(key)) {
            self.visit(entry, DssRole::DataArray)?;
        }
        Some(())
    }
}

/// Whether `now` only adds to `before`: an array keeps every element, a dictionary keeps every
/// entry (an entry that is an array or dictionary may itself have grown).
pub(crate) fn only_grew(doc: &Document, old: &Document, before: &Object, now: &Object, depth: u8) -> bool {
    match (before, now) {
        (Object::Array(before), Object::Array(after)) => array_grew(before, after),
        (Object::Dict(before), Object::Dict(after)) => before.iter().all(|(key, value)| {
            after.get(key).is_some_and(|replacement| {
                same_object(value, replacement) || (depth < 4 && only_grew(doc, old, &old.resolve(value), &doc.resolve(replacement), depth + 1))
            })
        }),
        _ => same_object(before, now),
    }
}

fn array_grew(before: &[Object], after: &[Object]) -> bool {
    const MAX_NON_REFERENCE_ENTRIES: usize = 10_000;
    if before.len() > after.len() {
        return false;
    }
    if after.iter().all(|item| item.as_ref().is_some()) {
        let references: HashSet<_> = after.iter().filter_map(Object::as_ref).collect();
        if before.iter().all(|item| item.as_ref().is_some()) {
            return before.iter().all(|item| item.as_ref().is_some_and(|reference| references.contains(&reference)));
        }
        return before.is_empty();
    }
    if after.len() > MAX_NON_REFERENCE_ENTRIES {
        return false;
    }
    if before.iter().zip(after).all(|(a, b)| same_object(a, b)) {
        return true;
    }
    let mut scalars = HashSet::new();
    let mut composites = Vec::new();
    for item in after {
        match scalar(item) {
            Some(tag) => {
                scalars.insert(tag);
            }
            None => composites.push(item),
        }
    }
    before.iter().all(|item| match scalar(item) {
        Some(tag) => scalars.contains(&tag),
        None => composites.iter().any(|other| same_object(item, other)),
    })
}

/// A borrowed primitive key, following the same string and number comparison rules as
/// `same_object`. A real equal to an integer is represented by the integer key.
#[derive(PartialEq, Eq, Hash)]
enum Scalar<'a> {
    Null,
    Bool(bool),
    Integer(i64),
    Fraction(u64),
    Name(&'a [u8]),
    Text(&'a [u8]),
    Reference(ObjRef),
}

fn scalar(value: &Object) -> Option<Scalar<'_>> {
    match value {
        Object::Null => Some(Scalar::Null),
        Object::Bool(value) => Some(Scalar::Bool(*value)),
        Object::Int(value) => Some(Scalar::Integer(*value)),
        Object::Real(value) => match integral_real(*value) {
            Some(integer) => Some(Scalar::Integer(integer)),
            None if value.is_nan() => None,
            None => Some(Scalar::Fraction(value.to_bits())),
        },
        Object::Name(name) => Some(Scalar::Name(name)),
        Object::String(text) => Some(Scalar::Text(&text.bytes)),
        Object::Ref(reference) => Some(Scalar::Reference(*reference)),
        _ => None,
    }
}

fn integral_real(value: f64) -> Option<i64> {
    if value.fract() == 0.0 { i64::try_from(value as i128).ok() } else { None }
}

/// The objects of the Document Security Store that count as validation data added after
/// signing: its dictionary, `/Certs`/`/CRLs`/`/OCSPs` arrays, `/VRI` and its entries, when
/// - they are reached by the standard's keys and have the shape of their role, and
/// - they are new, or were already part of the signed store and have only grown.
///
/// An existing object is never made "document security store" by pointing the store at it: the
/// page's `/Contents` array, or a dictionary labelled `/Type /DSS`, keep being judged as what they
/// are. The data streams need no entry here: new objects are not changes, and rewriting an
/// existing one is judged on its own.
fn dss_parts(doc: &Document, old: &Document) -> HashSet<u32> {
    let (Some(after), Some(before)) = (dss_walk(doc), dss_walk(old)) else { return HashSet::new() };
    let signed: HashSet<_> = before.into_iter().map(|(reference, _)| reference.num).collect();
    after
        .into_iter()
        .filter_map(|(reference, role)| {
            let current = doc.get(reference);
            if !role.permits(doc, &current) {
                return None;
            }
            if let Ok(previous) = old.try_get(reference.num)
                && !matches!(previous.as_ref(), Object::Null)
                && !(signed.contains(&reference.num) && only_grew(doc, old, &previous, &current, 0))
            {
                return None;
            }
            Some(reference.num)
        })
        .collect()
}

impl DssRole {
    fn permits(self, doc: &Document, value: &Object) -> bool {
        match (self, value) {
            (Self::Dss, Object::Dict(dict)) => dict.iter().all(|(k, _)| matches!(k.as_slice(), b"Type" | b"Certs" | b"CRLs" | b"OCSPs" | b"VRI")),
            (Self::DataArray, Object::Array(values)) => {
                values.iter().all(|entry| entry.as_ref().is_some() && matches!(doc.resolve(entry).as_ref(), Object::Stream(_)))
            }
            (Self::VriMap, Object::Dict(dict)) => dict.iter().all(|(_, entry)| doc.resolve(entry).as_dict().is_some()),
            (Self::VriEntry, Object::Dict(dict)) => {
                dict.iter().all(|(k, _)| matches!(k.as_slice(), b"Type" | b"Cert" | b"CRL" | b"OCSP" | b"TU" | b"TS"))
            }
            _ => false,
        }
    }
}

/// What adding `added` annotations amounts to: signing (signature widgets only), form fill
/// (other widgets) or comments.
fn added_annots(doc: &Document, added: &[ObjRef]) -> &'static str {
    if added.is_empty() {
        return kind::COMMENTS;
    }
    let mut field = kind::SIGNATURE;
    for &reference in added {
        let object = doc.get(reference);
        match object.as_dict() {
            Some(dict) if dict.name(b"Subtype") == Some(b"Widget") => {
                if dict.name(b"FT") != Some(b"Sig") {
                    field = kind::FORM_FILL;
                }
            }
            _ => return kind::COMMENTS,
        }
    }
    field
}

/// The references in the annotation list `o` (inline or indirect), its length spent from
/// `budget`. `None` past the budget.
fn annot_refs(doc: &Document, o: Option<&Object>, budget: &Cell<usize>) -> Option<Vec<ObjRef>> {
    array_values(doc, o, |values| {
        budget.set(budget.get().checked_sub(values.len())?);
        Some(values.iter().filter_map(Object::as_ref).collect())
    })
}

/// Every indirect reference in `doc`'s objects and trailer. `None` (nothing can be shown
/// unreferenced) when an object can't be read, or past a bound on references or nesting.
fn references(doc: &Document) -> Option<HashSet<ObjRef>> {
    let mut inventory = ReferenceInventory { remaining: 1 << 24, references: HashSet::new() };
    for (_, object) in doc.scan_objects_checked() {
        inventory.read(object.ok()?.as_ref(), 0)?;
    }
    for (_, value) in doc.trailer().iter() {
        inventory.read(value, 0)?;
    }
    Some(inventory.references)
}

struct ReferenceInventory {
    remaining: usize,
    references: HashSet<ObjRef>,
}

impl ReferenceInventory {
    fn read(&mut self, object: &Object, depth: u8) -> Option<()> {
        self.remaining = self.remaining.checked_sub(1)?;
        if depth > 64 {
            return None;
        }
        match object {
            Object::Ref(reference) => {
                self.references.insert(*reference);
                if self.references.len() > 1 << 22 {
                    return None;
                }
            }
            Object::Array(values) => {
                for value in values {
                    self.read(value, depth + 1)?;
                }
            }
            _ => {
                let dict = match object {
                    Object::Stream(stream) => Some(&stream.dict),
                    _ => object.as_dict(),
                };
                if let Some(dict) = dict {
                    for (_, value) in dict.iter() {
                        self.read(value, depth + 1)?;
                    }
                }
            }
        }
        Some(())
    }
}

/// When an entry it follows leads to no object, the renderer rebuilds its object index from the
/// `N G obj` headers in the file, and there the last header for a number wins. A body appended
/// after signing that is not where this reader reads its number can then be drawn in place of
/// the object compared: a new body for a signed page's content that no section lists, or a
/// revision written back to an earlier body (#6754). No writer leaves one, so each is refused,
/// as page content when the number had a signed role (`signed_role`).
fn refuse_unlisted_bodies(doc: &Document, old: &Document, signed_role: &dyn Fn(u32) -> bool, disallowed: &mut Vec<&'static str>) {
    if let Some(missing) = unlisted_bodies(doc, old) {
        for number in missing {
            record(disallowed, if signed_role(number) { kind::PAGE_CONTENT } else { kind::OTHER });
        }
    } else {
        record(disallowed, kind::OTHER);
    }
}

/// The object numbers with a body in the bytes appended after the signed revision `old` that
/// `doc` does not read for them: for each number and generation, the last `N G obj` header there
/// must be where `doc`'s cross-reference entry for that number points, with that generation. A
/// renderer that rebuilds its object index from the file's headers takes the last one, so any
/// other body is one it may draw while this reader compares another. `None` past a bound on the
/// headers found, or on the work spent finding them, when the appended bytes cannot be judged.
///
/// The scan finds more headers than a renderer's would (it does not skip dictionaries or check
/// that an object follows), so it errs towards refusing.
fn unlisted_bodies(doc: &Document, old: &Document) -> Option<Vec<u32>> {
    let start = old.bytes().len();
    let data = doc.bytes();
    let Some(appended) = data.get(start..) else { return Some(Vec::new()) };
    let mut work = appended.len().saturating_mul(16).saturating_add(1 << 20);
    let candidates = revision_headers(appended, start, &mut work)?;
    let mut sections = None;
    let references = OnceCell::new();
    let mut unlisted = Vec::new();
    for ((number, generation), header) in candidates {
        use craft_pdf::cos::XrefEntry;
        let matches_xref = match doc.xref_entry(number) {
            Some(XrefEntry::InFile { offset, generation: listed }) if generation == listed => header_matches(doc, offset, header, &mut work)?,
            None if old.xref_entry(number).is_none() => {
                if sections.is_none() {
                    sections = Some(xref_stream_sections(doc, &mut work)?);
                }
                sections.as_ref()?.contains(&header)
                    && references.get_or_init(|| referenced_numbers(doc)).as_ref().is_some_and(|numbers| !numbers.contains(&number))
            }
            _ => false,
        };
        if !matches_xref {
            unlisted.push(number);
        }
    }
    unlisted.sort_unstable();
    unlisted.dedup();
    Some(unlisted)
}

fn referenced_numbers(doc: &Document) -> Option<HashSet<u32>> {
    Some(references(doc)?.into_iter().map(|r| r.num).collect())
}

fn revision_headers(appended: &[u8], start: usize, work: &mut usize) -> Option<HashMap<(u32, u16), usize>> {
    const MAX_HEADERS: usize = 1 << 20;
    let mut last = HashMap::new();
    let mut remaining = appended;
    while let Some(skip) = remaining.iter().position(u8::is_ascii_digit) {
        let header = &remaining[skip..];
        let number = header.split_at(header.iter().position(|b| !b.is_ascii_digit()).unwrap_or(header.len()));
        remaining = number.1;
        if let Some(number) = decimal::<u32>(number.0) {
            let tail = HeaderTail { bytes: remaining, work };
            if let Some((generation, next)) = tail.parse()? {
                last.insert((number, generation), start + appended.len() - header.len());
                if last.len() > MAX_HEADERS {
                    return None;
                }
                remaining = next;
            }
        }
    }
    Some(last)
}

fn decimal<T: std::str::FromStr>(s: &[u8]) -> Option<T> {
    std::str::from_utf8(s).ok()?.parse().ok()
}

/// The object parser used for recovery accepts a number-like token as the generation.
struct HeaderTail<'a, 'b> {
    bytes: &'a [u8],
    work: &'b mut usize,
}

impl<'a> HeaderTail<'a, '_> {
    fn parse(mut self) -> Option<Option<(u16, &'a [u8])>> {
        self.separators()?;
        let generation = self.consume_while(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))?;
        if generation.is_empty() {
            return Some(None);
        }
        self.separators()?;
        let generation = decimal(generation).unwrap_or_default();
        Some(self.bytes.strip_prefix(b"obj").map(|remainder| (generation, remainder)))
    }

    fn separators(&mut self) -> Option<()> {
        loop {
            self.consume_while(is_white_space)?;
            if !self.bytes.starts_with(b"%") {
                return Some(());
            }
            self.consume_while(|b| !matches!(b, b'\r' | b'\n'))?;
        }
    }

    fn consume_while(&mut self, allowed: impl Fn(u8) -> bool) -> Option<&'a [u8]> {
        let count = self.bytes.iter().take(*self.work).take_while(|&&b| allowed(b)).count();
        spend(self.work, count)?;
        let (matched, remainder) = self.bytes.split_at(count);
        self.bytes = remainder;
        Some(matched)
    }
}

fn spend(work: &mut usize, units: usize) -> Option<()> {
    *work = work.checked_sub(units)?;
    (*work > 0).then_some(())
}

/// The offsets used in an xref may be absolute or relative to a shifted PDF header.
fn header_matches(doc: &Document, offset: u64, expected: usize, work: &mut usize) -> Option<bool> {
    let Ok(offset) = usize::try_from(offset) else { return Some(false) };
    let mut matches = after_white_space(doc.bytes(), offset, work)? == Some(expected);
    if doc.header_offset() != 0
        && let Some(relative) = offset.checked_add(doc.header_offset())
    {
        matches |= after_white_space(doc.bytes(), relative, work)? == Some(expected);
    }
    Some(matches)
}

fn after_white_space(data: &[u8], offset: usize, work: &mut usize) -> Option<Option<usize>> {
    let Some(bytes) = data.get(offset..) else { return Some(None) };
    let blank = bytes.iter().take(*work).take_while(|&&b| is_white_space(b)).count();
    spend(work, blank)?;
    Some(Some(offset + blank))
}

fn xref_stream_sections(doc: &Document, work: &mut usize) -> Option<HashSet<usize>> {
    let mut sections = HashSet::new();
    for revision in doc.revisions().iter().filter(|r| r.is_stream) {
        let base = if revision.header_relative { doc.header_offset() } else { 0 };
        let Some(offset) = usize::try_from(revision.xref_offset).ok().and_then(|at| at.checked_add(base)) else { continue };
        sections.extend(after_white_space(doc.bytes(), offset, work)?);
    }
    Some(sections)
}

/// PDF white space (ISO 32000-2 §7.2.3, Table 1).
fn is_white_space(b: u8) -> bool {
    matches!(b, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn refs(doc: &Document, o: Option<&Object>) -> Vec<ObjRef> {
    array_values(doc, o, |values| values.iter().filter_map(Object::as_ref).collect())
}

fn array_values<T>(doc: &Document, value: Option<&Object>, read: impl FnOnce(&[Object]) -> T) -> T {
    resolved_value(doc, value, |object| read(object.and_then(Object::as_array).map_or(&[], Vec::as_slice)))
}

fn resolved_value<T>(doc: &Document, value: Option<&Object>, read: impl FnOnce(Option<&Object>) -> T) -> T {
    let held = value.filter(|item| item.as_ref().is_some()).map(|item| doc.resolve(item));
    read(held.as_deref().or(value))
}

fn catalog_value<T>(doc: &Document, key: &[u8], visit: impl FnOnce(Option<&Object>) -> T) -> T {
    let root = doc.root().map(|reference| doc.get(reference));
    let item = root.as_deref().and_then(Object::as_dict).and_then(|catalog| catalog.get(key));
    resolved_value(doc, item, visit)
}

/// An AcroForm change that only adds signature fields (and sets `/SigFlags`) is signing.
fn acroform_kind(doc: &Document, old: &Document, now: &Dict, before: Option<&Dict>) -> &'static str {
    let validate = |previous: &Dict| {
        let old_fields = previous.get(b"Fields");
        let new_fields = now.get(b"Fields");
        if lost_entries(doc, old, old_fields, new_fields) {
            return kind::OTHER;
        }
        if !same_entries(now, previous, &[b"Fields", b"SigFlags"]) {
            return kind::FORM_FILL;
        }
        let previous: HashSet<_> = refs(old, old_fields).into_iter().collect();
        let mut added = refs(doc, new_fields);
        added.retain(|entry| !previous.contains(entry));
        if added.is_empty() || added_annots(doc, &added) == kind::SIGNATURE { kind::SIGNATURE } else { kind::FORM_FILL }
    };
    match before {
        Some(previous) => validate(previous),
        None => catalog_value(old, b"AcroForm", |form| form.and_then(Object::as_dict).map_or_else(|| validate(&Dict::new()), validate)),
    }
}

/// Whether two page dictionaries are the same apart from `/Annots`. Dictionaries are compared
/// without regard to key order at every depth: a writer may re-serialise a page's inline
/// resources in another order without changing what the page shows.
fn same_but_annots(d: &Dict, b: &Dict) -> bool {
    same_entries(d, b, &[b"Annots"])
}

/// Whether two dictionaries hold the same entries apart from `skip`, using the dictionary's
/// own key lookup regardless of serialization order.
fn same_entries(a: &Dict, b: &Dict, skip: &[&[u8]]) -> bool {
    let retained = |d: &Dict| d.len() - skip.iter().filter(|key| d.contains(key)).count();
    retained(a) == retained(b)
        && a.iter().filter(|(key, _)| !skip.contains(&key.as_slice())).all(|(key, value)| b.get(key).is_some_and(|other| same_object(value, other)))
}

/// Object equality where dictionaries (and stream dictionaries) ignore key order; arrays keep it.
/// A string is its bytes (ISO 32000-2 §7.3.4.1): written as a literal or as hexadecimal, it is the
/// same string, so a later save that respells one changes nothing it says. Likewise a number is
/// its value (§7.3.3: "wherever a real number is expected, an integer may be used instead"), so a
/// signed `/Rect [20.0 20.0 120.0 40.0]` saved again as `[20 20 120 40]` is the same rectangle.
/// References compare by object and generation, and stream data byte for byte as stored. The
/// recursion follows the parsed nesting, which the parser bounds.
fn same_object(a: &Object, b: &Object) -> bool {
    match (a, b) {
        (Object::String(a), Object::String(b)) => a.bytes == b.bytes,
        (Object::Int(i), Object::Real(r)) | (Object::Real(r), Object::Int(i)) => integral_real(*r) == Some(*i),
        (Object::Dict(a), Object::Dict(b)) => same_entries(a, b, &[]),
        (Object::Stream(a), Object::Stream(b)) => a.raw == b.raw && same_entries(&a.dict, &b.dict, &[]),
        (Object::Array(a), Object::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(v, w)| same_object(v, w)),
        _ => a == b,
    }
}

/// [`same_object`] for an entry that may be absent: both absent, or both present and the same.
fn same_entry(a: Option<&Object>, b: Option<&Object>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_object(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Whether a dictionary was a signature object: a signature or timestamp value, a signature
/// reference or its transform parameters, or a signature form field. Used to decide from the
/// signed revision, so a later relabel of some other object cannot pose as a signature change.
fn is_signature_dict(d: &Dict) -> bool {
    matches!(d.name(b"Type"), Some(b"Sig" | b"DocTimeStamp" | b"SigRef" | b"TransformParams")) || d.name(b"FT") == Some(b"Sig")
}

/// The objects the signed pages draw from, by reference, with the role each held when signed
/// (#1787): `true` for a container (a page's resources dictionary, or one of its category
/// dictionaries), where a name added later can't be reached by unchanged content; `false` for
/// everything reached from a container's entries (fonts and their files, XObjects and their own
/// resources, graphics states and soft masks, colour spaces, patterns, shadings, optional-content
/// properties), where any change changes what the page shows. Resources are the page's own or
/// inherited. Bounded by depth and by the number of objects visited; past the bound the rest is
/// judged as before.
fn signed_page_resources(old: &Document, pages: &[ObjRef]) -> Option<HashMap<u32, bool>> {
    let mut visitor = ResourceInventory {
        doc: old,
        stop: pages.iter().map(|r| r.num).chain(old.root().map(|r| r.num)).collect(),
        roles: HashMap::new(),
        expanded: HashSet::new(),
        containers: HashSet::new(),
        entries: 4_000_000,
    };
    let mut parent_resources = HashMap::new();
    let mut read = HashSet::new();
    for &page in pages {
        let Some(owner) = resource_owner(old, page, &mut parent_resources)? else { continue };
        if !read.insert(owner) {
            continue;
        }
        let object = old.get(owner);
        let value = object.as_dict()?.get(b"Resources")?;
        visitor.inspect_container(value, true)?;
    }
    Some(visitor.roles)
}

fn resource_owner(doc: &Document, page: ObjRef, memo: &mut HashMap<ObjRef, Option<ObjRef>>) -> Option<Option<ObjRef>> {
    let mut path = Vec::new();
    let mut current = Some(page);
    let owner = loop {
        let Some(node) = current else { break None };
        if let Some(owner) = memo.get(&node) {
            break *owner;
        }
        if path.len() >= 64 || path.contains(&node) {
            return None;
        }
        path.push(node);
        let object = doc.get(node);
        let Some(dict) = object.as_dict() else { break None };
        if dict.contains(b"Resources") {
            break Some(node);
        }
        current = dict.reference(b"Parent");
    };
    for node in path {
        memo.insert(node, owner);
    }
    Some(owner)
}

struct ResourceInventory<'a> {
    doc: &'a Document,
    stop: HashSet<u32>,
    roles: HashMap<u32, bool>,
    expanded: HashSet<u32>,
    containers: HashSet<(u32, bool)>,
    entries: usize,
}

impl ResourceInventory<'_> {
    fn inspect_container(&mut self, object: &Object, resources_root: bool) -> Option<()> {
        const CATEGORIES: [&[u8]; 7] = [b"Font", b"XObject", b"ExtGState", b"ColorSpace", b"Pattern", b"Shading", b"Properties"];
        let held = if let Some(reference) = object.as_ref() {
            self.roles.entry(reference.num).or_insert(true);
            if !self.containers.insert((reference.num, resources_root)) {
                return Some(());
            }
            Some(self.doc.get(reference))
        } else {
            None
        };
        let Some(dict) = held.as_deref().unwrap_or(object).as_dict() else { return Some(()) };
        if resources_root {
            for category in CATEGORIES.into_iter().filter_map(|key| dict.get(key)) {
                self.inspect_container(category, false)?;
            }
        } else {
            for (_, member) in dict.iter() {
                self.inspect_leaf(member, 0)?;
            }
        }
        Some(())
    }

    fn inspect_leaf(&mut self, object: &Object, depth: usize) -> Option<()> {
        self.entries = self.entries.checked_sub(1)?;
        if depth > 32 || self.roles.len() >= 50_000 {
            return None;
        }
        if let Some(reference) = object.as_ref() {
            if self.stop.contains(&reference.num) {
                return Some(());
            }
            self.roles.insert(reference.num, false);
            if self.expanded.insert(reference.num) {
                let held = self.doc.get(reference);
                // A reference to a reference occupies another slot and is visited through
                // the same depth and cycle limits as a container value.
                return self.inspect_leaf(&held, depth + 1);
            }
            return Some(());
        }
        match object {
            Object::Dict(dict) => {
                for (_, entry) in dict.iter() {
                    self.inspect_leaf(entry, depth + 1)?;
                }
            }
            Object::Stream(stream) => {
                for (_, entry) in stream.dict.iter() {
                    self.inspect_leaf(entry, depth + 1)?;
                }
            }
            Object::Array(entries) => {
                for entry in entries {
                    self.inspect_leaf(entry, depth + 1)?;
                }
            }
            _ => {}
        }
        Some(())
    }
}

/// Whether the catalog `d` keeps every developer extension the signed catalog `b` declared, each
/// with the same value: it may only declare more.
fn extensions_kept(doc: &Document, old: &Document, d: &Dict, b: &Dict) -> bool {
    resolved_value(old, b.get(b"Extensions"), |signed| {
        let Some(signed) = signed.and_then(Object::as_dict) else { return true };
        resolved_value(doc, d.get(b"Extensions"), |current| {
            current.and_then(Object::as_dict).is_some_and(|current| signed.iter().all(|(key, value)| same_entry(current.get(key), Some(value))))
        })
    })
}

/// A change to the signed catalog `b`, now `d`.
fn catalog_kind(doc: &Document, old: &Document, d: &Dict, b: &Dict) -> &'static str {
    let keys: &[&[u8]] = &[b"AcroForm", b"DSS", b"Perms", b"Metadata", b"Extensions"];
    if !same_entries(d, b, keys) {
        kind::STRUCTURE
    } else if !extensions_kept(doc, old, d, b) {
        // Developer extensions (ISO 32000-2 §7.12) only declare what the file uses. A writer
        // adding a /DSS also declares the ESIC extension it belongs to, so a declaration may be
        // added, but none that was signed may change or go.
        kind::STRUCTURE
    } else if !same_entry(d.get(b"AcroForm"), b.get(b"AcroForm")) {
        // Compare the forms themselves, inline or not.
        catalog_value(doc, b"AcroForm", |form| {
            form.and_then(Object::as_dict).map_or_else(|| acroform_kind(doc, old, &Dict::new(), None), |now| acroform_kind(doc, old, now, None))
        })
    } else if !same_entry(b.get(b"Perms"), d.get(b"Perms")) {
        kind::SIGNATURE
    } else {
        kind::METADATA
    }
}

/// The nodes of `doc`'s page tree and the /Kids arrays that are objects of their own, by number:
/// every dictionary with /Kids from the catalog's /Pages down. Each node, and each /Kids array
/// object, is read once. `None` past a million nodes.
fn page_tree_nodes(doc: &Document) -> Option<(HashSet<u32>, HashSet<u32>)> {
    const MAX_NODES: usize = 1_000_000;
    let (mut nodes, mut arrays) = (HashSet::new(), HashSet::new());
    let mut visited = HashSet::new();
    let mut next = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages"));
    let mut branch: Vec<PageKids> = Vec::new();
    let mut entries = 0usize;
    while next.is_some() || !branch.is_empty() {
        if let Some(reference) = next.take() {
            if !visited.insert(reference) {
                continue;
            }
            let node = doc.get(reference);
            let Some(kids) = node.as_dict().and_then(|dict| dict.get(b"Kids")) else { continue };
            if !nodes.insert(reference.num) {
                continue;
            }
            if nodes.len() > MAX_NODES {
                return None;
            }
            match kids.as_ref() {
                Some(array) if arrays.insert(array.num) => branch.push(PageKids { owner: doc.resolve(kids), inline: false, index: 0 }),
                None => branch.push(PageKids { owner: node, inline: true, index: 0 }),
                Some(_) => {}
            }
        } else if let Some(frame) = branch.last_mut() {
            let Some(child) = frame.next() else {
                branch.pop();
                continue;
            };
            entries += 1;
            if entries > 4 * MAX_NODES {
                return None;
            }
            next = child.as_ref();
        }
    }
    Some((nodes, arrays))
}

struct PageKids {
    owner: std::sync::Arc<Object>,
    inline: bool,
    index: usize,
}

impl PageKids {
    fn next(&mut self) -> Option<&Object> {
        let array = if self.inline { self.owner.as_dict()?.get(b"Kids")? } else { &self.owner };
        let item = array.as_array()?.get(self.index)?;
        self.index += 1;
        Some(item)
    }
}

/// Whether a list of references (`/Fields`) no longer holds an entry it held when signed. An
/// entry is still held only by a reference that resolves now and that the signed revision
/// resolved too, so to the same slot (a repaired alias counts): one rewritten to a generation
/// the slot does not accept names nothing, and one to a newer generation names another object.
fn lost_entries(doc: &Document, old: &Document, was: Option<&Object>, now: Option<&Object>) -> bool {
    let live = |doc: &Document, reference| !matches!(doc.get(reference).as_ref(), Object::Null);
    array_values(doc, now, |current| {
        let retained: HashSet<_> = current
            .iter()
            .filter_map(Object::as_ref)
            .filter(|&reference| live(doc, reference) && live(old, reference))
            .map(|reference| reference.num)
            .collect();
        array_values(old, was, |signed| {
            signed.iter().filter_map(Object::as_ref).any(|reference| live(old, reference) && !retained.contains(&reference.num))
        })
    })
}

/// Appearance and role restrictions for objects present in the signed revision.
fn altered_signed_field(old: &Document, before: &Dict, after: &Dict) -> Option<&'static str> {
    let was_widget = before.name(b"Subtype") == Some(b"Widget");
    let field_type = before.name(b"FT");
    if was_widget
        && field_type == Some(b"Sig")
        && before.get(b"V").is_some_and(|v| old.resolve(v).as_dict().is_some())
        && !same_entries(after, before, &[])
    {
        return Some(kind::PAGE_CONTENT);
    }
    if (was_widget || before.contains(b"FT")) && (after.name(b"Subtype") != before.name(b"Subtype") || after.name(b"FT") != field_type) {
        return Some(kind::OTHER);
    }
    (was_widget && ![b"Rect".as_slice(), b"F"].iter().all(|key| same_entry(after.get(key), before.get(key)))).then_some(kind::PAGE_CONTENT)
}

fn changed_page(doc: &Document, old: &Document, page: &Dict, before: Option<&Dict>) -> &'static str {
    let Some(before) = before else { return kind::COMMENTS };
    if !same_but_annots(page, before) {
        return kind::PAGE_CONTENT;
    }
    let signed: HashSet<_> = refs(old, before.get(b"Annots")).into_iter().collect();
    let mut added = refs(doc, page.get(b"Annots"));
    added.retain(|r| !signed.contains(r));
    added_annots(doc, &added)
}

fn change_kind(doc: &Document, old: &Document, d: &Dict, before: Option<&Dict>) -> &'static str {
    if let Some(forbidden) = before.and_then(|signed| altered_signed_field(old, signed, d)) {
        return forbidden;
    }
    match (d.name(b"Type"), before) {
        (Some(b"Sig" | b"DocTimeStamp" | b"SigRef" | b"TransformParams"), None) => return kind::SIGNATURE,
        (Some(b"Catalog"), signed) => return signed.map_or(kind::FORM_FILL, |b| catalog_kind(doc, old, d, b)),
        (Some(b"Page"), signed) => return changed_page(doc, old, d, signed),
        (Some(b"Pages"), Some(_)) => return kind::PAGES,
        (Some(b"Pages"), None) => return kind::STRUCTURE,
        _ => {}
    }
    let role = before.unwrap_or(d);
    let subtype = role.name(b"Subtype");
    if subtype != d.name(b"Subtype") {
        return kind::OTHER;
    }
    let can_sign = before.is_none_or(is_signature_dict);
    let signed_field = role.name(b"FT") == Some(b"Sig") && can_sign;
    match subtype {
        Some(b"Widget") => {
            return if d.name(b"FT") == Some(b"Sig") && can_sign { kind::SIGNATURE } else { kind::FORM_FILL };
        }
        Some(b"Link") => return kind::LINKS,
        Some(_) if role.name(b"Type") == Some(b"Annot") || role.contains(b"Rect") => return kind::COMMENTS,
        _ => {}
    }
    if signed_field {
        kind::SIGNATURE
    } else if role.contains(b"Fields") {
        acroform_kind(doc, old, d, before)
    } else if before.is_none() || role.contains(b"FT") || role.contains(b"DR") || (role.contains(b"T") && role.contains(b"Kids")) {
        kind::FORM_FILL
    } else {
        kind::OTHER
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A signed page's change, judged by [`ChangedObjectClassifier::page_change_kind`] with no
    /// other signed roles in play; `None` when nothing the page shows changed.
    fn page_change_kind(doc: &Document, old: &Document, d: &Dict, before: Option<&Dict>) -> Option<&'static str> {
        let (none, budget, resources) = (HashSet::new(), Cell::new(MAX_ANNOT_ENTRIES), HashMap::new());
        let classifier = ChangedObjectClassifier {
            doc,
            old,
            old_content: &none,
            old_metadata: None,
            old_xfa_data: &none,
            signed_pages: &none,
            signed_annots: &none,
            page_nodes: &none,
            kids_arrays: &none,
            placed_annots: &none,
            annot_budget: &budget,
            signed_resources: &resources,
            old_info: None,
            old_form: None,
            dss: &none,
        };
        classifier.page_change_kind(d, before)
    }

    fn font(order: &[&str], base: &str) -> Object {
        let mut d = Dict::new();
        for k in order {
            match *k {
                "Type" => d.set(b"Type".to_vec(), Object::name("Font")),
                "Subtype" => d.set(b"Subtype".to_vec(), Object::name("Type1")),
                "BaseFont" => d.set(b"BaseFont".to_vec(), Object::name(base)),
                _ => {
                    let mut w = Dict::new();
                    w.set(b"Differences".to_vec(), Object::Array(vec![Object::Int(32), Object::name("space")]));
                    w.set(b"Type".to_vec(), Object::name("Encoding"));
                    d.set(b"Encoding".to_vec(), Object::Dict(w));
                }
            }
        }
        Object::Dict(d)
    }

    fn page(fonts: Vec<(&str, Object)>, annots: Vec<Object>) -> Dict {
        let mut f = Dict::new();
        fonts.into_iter().for_each(|(k, v)| f.set(k.as_bytes().to_vec(), v));
        let mut r = Dict::new();
        r.set(b"Font".to_vec(), Object::Dict(f));
        let mut p = Dict::new();
        p.set(b"Type".to_vec(), Object::name("Page"));
        p.set(b"Resources".to_vec(), Object::Dict(r));
        p.set(b"Annots".to_vec(), Object::Array(annots));
        p
    }

    #[test]
    fn reordered_inline_resources_are_not_page_content() {
        let doc = Document::new_empty();
        let order = ["Type", "Subtype", "BaseFont", "Encoding"];
        let before = page(vec![("F1", font(&order, "Times-Roman")), ("F2", font(&order, "Helvetica"))], vec![]);
        let unchanged = page_change_kind(&doc, &doc, &before, Some(&before));
        let reordered = page(
            vec![
                ("F2", font(&["Encoding", "BaseFont", "Type", "Subtype"], "Helvetica")),
                ("F1", font(&["BaseFont", "Subtype", "Encoding", "Type"], "Times-Roman")),
            ],
            vec![],
        );
        assert_eq!(page_change_kind(&doc, &doc, &reordered, Some(&before)), unchanged);
        assert_eq!(change_kind(&doc, &doc, &reordered, Some(&before)), change_kind(&doc, &doc, &before, Some(&before)));

        // A changed value inside the nested dictionary still is a page content change.
        let changed = page(vec![("F2", font(&order, "Helvetica")), ("F1", font(&order, "Courier"))], vec![]);
        assert_eq!(page_change_kind(&doc, &doc, &changed, Some(&before)), Some(kind::PAGE_CONTENT));
        assert_eq!(change_kind(&doc, &doc, &changed, Some(&before)), kind::PAGE_CONTENT);
    }

    /// The page as signed and the same page with its inline resources reordered are each no
    /// page change at all, stated as `None` rather than only equal to each other, and so is a page
    /// whose numbers and strings are respelled as well (§7.3.3, §7.3.4.1).
    #[test]
    fn reordered_and_respelled_pages_are_no_page_change() {
        let doc = Document::new_empty();
        let order = ["Type", "Subtype", "BaseFont", "Encoding"];
        let mut before = page(vec![("F1", font(&order, "Times-Roman")), ("F2", font(&order, "Helvetica"))], vec![]);
        before.set(b"MediaBox".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Real(612.0), Object::Real(792.0)]));
        before.set(
            b"PieceInfo".to_vec(),
            Object::Dict(Dict::from_iter([(b"Note".to_vec(), Object::String(craft_pdf::cos::PdfString::literal("signed")))])),
        );
        let mut reordered = page(
            vec![
                ("F2", font(&["Encoding", "BaseFont", "Type", "Subtype"], "Helvetica")),
                ("F1", font(&["BaseFont", "Subtype", "Encoding", "Type"], "Times-Roman")),
            ],
            vec![],
        );
        reordered.set(b"MediaBox".to_vec(), Object::Array(vec![Object::Real(0.0), Object::Int(0), Object::Int(612), Object::Int(792)]));
        reordered.set(
            b"PieceInfo".to_vec(),
            Object::Dict(Dict::from_iter([(b"Note".to_vec(), Object::String(craft_pdf::cos::PdfString { bytes: b"signed".to_vec(), hex: true }))])),
        );
        assert_eq!(page_change_kind(&doc, &doc, &before, Some(&before)), None);
        assert_eq!(page_change_kind(&doc, &doc, &reordered, Some(&before)), None);
        assert_eq!(page_change_kind(&doc, &doc, &before, Some(&reordered)), None);

        // A real that is not the integer it replaced is a moved box.
        let mut moved = reordered.clone();
        moved.set(b"MediaBox".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Real(612.5), Object::Int(792)]));
        assert_eq!(page_change_kind(&doc, &doc, &moved, Some(&before)), Some(kind::PAGE_CONTENT));
    }

    /// Numbers compare by value across integer and real, and only when the values are equal.
    #[test]
    fn integers_and_reals_compare_by_value() {
        let same = |a: Object, b: Object| same_object(&a, &b) && same_object(&b, &a);
        assert!(same(Object::Int(20), Object::Real(20.0)));
        assert!(same(Object::Int(0), Object::Real(-0.0)));
        assert!(same(Object::Int(-7), Object::Real(-7.0)));
        assert!(!same(Object::Int(20), Object::Real(20.5)));
        assert!(!same(Object::Int(20), Object::Real(f64::NAN)));
        assert!(!same(Object::Int(i64::MAX), Object::Real(f64::INFINITY)));
        assert!(!same(Object::Int(i64::MAX), Object::Real(9_223_372_036_854_775_808.0)));
        assert!(!same(Object::Int(1), Object::Bool(true)));
    }

    #[test]
    fn a_swapped_nested_key_is_page_content_both_ways() {
        let doc = Document::new_empty();
        let order = ["Type", "Subtype", "BaseFont"];
        let signed = page(vec![("F1", font(&order, "Times-Roman"))], vec![]);
        // Same entry count, but /Subtype was dropped and /Encoding added in its place.
        let swapped = page(vec![("F1", font(&["Type", "Encoding", "BaseFont"], "Times-Roman"))], vec![]);
        for (now, then) in [(&swapped, &signed), (&signed, &swapped)] {
            assert_eq!(page_change_kind(&doc, &doc, now, Some(then)), Some(kind::PAGE_CONTENT));
            assert_eq!(change_kind(&doc, &doc, now, Some(then)), kind::PAGE_CONTENT);
        }
    }

    #[test]
    fn reordered_arrays_are_still_page_content() {
        let doc = Document::new_empty();
        let mut before = page(vec![], vec![]);
        before.set(b"MediaBox".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(612), Object::Int(792)]));
        let mut after = before.clone();
        after.set(b"MediaBox".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(792), Object::Int(612)]));
        assert_eq!(page_change_kind(&doc, &doc, &after, Some(&before)), Some(kind::PAGE_CONTENT));
    }

    /// A PDF of `objs` (numbered from 1) whose trailer also holds `trailer_extra`.
    fn pdf(objs: &[&str], trailer_extra: &str) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    /// A P=1 signed revision whose catalog `/Perms` and trailer `/Info` are one indirect
    /// dictionary (object 3). A later revision points its `/DocMDP` at another signature
    /// dictionary already in the file, in place: the reference stays, no object is added, and
    /// as the signed `/Info` the object reads as metadata, but the certification's own record
    /// has changed.
    #[test]
    fn a_perms_dictionary_shared_with_info_rewritten_in_place_is_a_structure_change() {
        let signed = pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /Perms 3 0 R >>",
                "<< /Type /Pages /Kids [] /Count 0 >>",
                "<< /DocMDP 4 0 R >>",
                "<< /Type /Sig >>",
                "<< /Type /Sig >>",
            ],
            "/Info 3 0 R",
        );
        let old = Document::open(Arc::new(signed.clone())).unwrap();
        let mut doc = Document::open(Arc::new(signed)).unwrap();
        let other = ObjRef { num: 5, generation: 0 };
        doc.update_dict(ObjRef { num: 3, generation: 0 }, |p| p.set(b"DocMDP".to_vec(), Object::Ref(other))).unwrap();
        let edited = craft_pdf::cos::write_incremental(&doc, &craft_pdf::cos::SaveOptions { object_streams: false, ..Default::default() }).unwrap();
        let doc = Document::open(Arc::new(edited)).unwrap();
        match classify_changes(&doc, Some(old), Some(1)) {
            Modification::Disallowed(kinds) => assert!(kinds.contains(&kind::STRUCTURE), "{kinds:?}"),
            other => panic!("the certification's /Perms changed in place under P=1: {other:?}"),
        }
    }

    /// `signed` with a revision appended that writes `before` and then object 3, listed where its
    /// header is.
    fn append_object_3(signed: &[u8], before: &[u8]) -> Vec<u8> {
        let at = signed.windows(9).rposition(|w| w == b"startxref").unwrap() + 9;
        let prev: String =
            signed.get(at..).unwrap().iter().skip_while(|b| b.is_ascii_whitespace()).take_while(|b| b.is_ascii_digit()).map(|b| *b as char).collect();
        let mut bytes = signed.to_vec();
        bytes.extend_from_slice(before);
        let object = bytes.len();
        bytes.extend_from_slice(b"3 0 obj\n(x)\nendobj\n");
        let section = bytes.len();
        bytes.extend_from_slice(
            format!("xref\n3 1\n{object:010} 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R /Prev {prev} >>\nstartxref\n{section}\n%%EOF\n").as_bytes(),
        );
        bytes
    }

    /// A comment of digits (`%1%1%1…`), a run of signed numbers (`1 +1+1+1…`), or a short one
    /// before long white space, appended after signing, would make the header scan start at each
    /// digit and read to the end of the run every time, quadratic in the appended bytes. Past a
    /// bound on that work the appended bytes are not judged; an ordinary revision is.
    #[test]
    fn the_header_scan_is_bounded_on_runs_that_restart_it() {
        let signed = pdf(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"], "");
        let old = Document::open(Arc::new(signed.clone())).unwrap();
        let comment = [b"%".to_vec(), b"1%".repeat(50_000), b"\n".to_vec()].concat();
        let numbers = [b"1 ".to_vec(), b"+1".repeat(50_000), b"\n".to_vec()].concat();
        // Each start reads the short run of numbers, then the same long white space after it.
        let spaced = [b"1".to_vec(), b"+1".repeat(2_000), b" ".repeat(1 << 20), b"\n".to_vec()].concat();
        for (what, run) in [("a comment of digits", comment), ("a run of signed numbers", numbers), ("signed numbers before white space", spaced)] {
            let doc = Document::open(Arc::new(append_object_3(&signed, &run))).unwrap();
            assert_eq!(unlisted_bodies(&doc, &old), None, "{what}");
        }
        let doc = Document::open(Arc::new(append_object_3(&signed, b"% an ordinary comment 1 2 3\n"))).unwrap();
        assert_eq!(unlisted_bodies(&doc, &old), Some(Vec::new()));
    }

    /// Many entries of an appended section that point at one place before a long run of white
    /// space would make matching each header to its entry read that run again every time. Past
    /// the same bound on work, the appended bytes are not judged.
    #[test]
    fn matching_headers_to_their_entries_is_bounded_too() {
        let signed = pdf(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"], "");
        let old = Document::open(Arc::new(signed.clone())).unwrap();
        let at = signed.windows(9).rposition(|w| w == b"startxref").unwrap() + 9;
        let prev: String =
            signed.get(at..).unwrap().iter().skip_while(|b| b.is_ascii_whitespace()).take_while(|b| b.is_ascii_digit()).map(|b| *b as char).collect();
        let mut bytes = signed.clone();
        let blank = bytes.len();
        bytes.extend_from_slice(&b" ".repeat(1 << 20));
        bytes.push(b'\n');
        let count = 2_000u32;
        for num in 3..3 + count {
            bytes.extend_from_slice(format!("{num} 0 obj\n(x)\nendobj\n").as_bytes());
        }
        let section = bytes.len();
        bytes.extend_from_slice(format!("xref\n3 {count}\n").as_bytes());
        for _ in 0..count {
            bytes.extend_from_slice(format!("{blank:010} 00000 n \n").as_bytes());
        }
        bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R /Prev {prev} >>\nstartxref\n{section}\n%%EOF\n", 3 + count).as_bytes());
        let doc = Document::open(Arc::new(bytes)).unwrap();
        assert_eq!(unlisted_bodies(&doc, &old), None);
    }
}
