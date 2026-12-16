//! Remove Hidden Information and Sanitize Document (architecture §11.1, execution plan M8.4).
//!
//! [`scan`] counts what each category would remove; [`remove_hidden`] removes the chosen
//! categories; [`sanitize`] removes all of them. Every removal makes the next save a full
//! rewrite, so the earlier revision (which still holds the data) leaves the file.

use std::collections::HashSet;

use craft_pdf::cos::content::{Matrix, Pieces};
use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::interp::{Mode, Scope, process};
use crate::{RedactError, Report, annots_of, listed_annotations, page_streams_within};

/// The categories of Acrobat's Remove Hidden Information panel that Baya PDF handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hidden {
    /// Document information (`/Info`) and XMP metadata streams.
    Metadata,
    /// Embedded files, associated files (`/AF`) and file attachment annotations.
    Attachments,
    /// Comments and markup annotations (with their pop-ups).
    Comments,
    /// Interactive form fields (flattened: their appearance stays as page content).
    FormFields,
    /// Text drawn invisibly (render modes 3 and 7) or wholly off the page.
    HiddenText,
    /// Optional content (layers) that is off: its content, then the layers themselves.
    HiddenLayers,
    Bookmarks,
    /// Links, actions (open action, additional actions, what bookmarks run) and document JavaScript.
    LinksActionsScripts,
    /// Private data of other applications (`/PieceInfo`), prepress data on images and Forms
    /// (`/OPI`, `/Alternates`), and page thumbnails (`/Thumb`), which a producer stores as a
    /// picture of the page as it was.
    PrivateData,
}

pub const HIDDEN: [Hidden; 9] = [
    Hidden::Metadata,
    Hidden::Attachments,
    Hidden::Comments,
    Hidden::FormFields,
    Hidden::HiddenText,
    Hidden::HiddenLayers,
    Hidden::Bookmarks,
    Hidden::LinksActionsScripts,
    Hidden::PrivateData,
];

impl Hidden {
    pub fn label(self) -> &'static str {
        match self {
            Hidden::Metadata => "Metadata",
            Hidden::Attachments => "File attachments",
            Hidden::Comments => "Comments and markups",
            Hidden::FormFields => "Form fields",
            Hidden::HiddenText => "Hidden text",
            Hidden::HiddenLayers => "Hidden layers",
            Hidden::Bookmarks => "Bookmarks",
            Hidden::LinksActionsScripts => "Links, actions and JavaScripts",
            Hidden::PrivateData => "Private data of other applications",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Hidden::Metadata => "metadata",
            Hidden::Attachments => "attachments",
            Hidden::Comments => "comments",
            Hidden::FormFields => "form-fields",
            Hidden::HiddenText => "hidden-text",
            Hidden::HiddenLayers => "hidden-layers",
            Hidden::Bookmarks => "bookmarks",
            Hidden::LinksActionsScripts => "links-actions-scripts",
            Hidden::PrivateData => "private-data",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        HIDDEN.into_iter().find(|h| h.id() == id)
    }
}

#[cfg(test)]
thread_local! {
    /// Passes over every page's content ([`content_pass`]) made on this thread.
    static CONTENT_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Walks of the whole object graph for owned entries ([`owners`]) made by [`scan_only`] on
    /// this thread.
    static OWNER_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many content passes and owner walks this thread has made, for tests to count the work.
#[cfg(test)]
pub(crate) fn passes() -> (usize, usize) {
    (CONTENT_PASSES.with(std::cell::Cell::get), OWNER_WALKS.with(std::cell::Cell::get))
}

fn catalog(doc: &Document) -> Option<(ObjRef, Dict)> {
    let r = doc.root()?;
    Some((r, doc.get(r).as_dict()?.clone()))
}

fn sub(doc: &Document, d: &Dict, key: &[u8]) -> Option<Dict> {
    d.get(key).and_then(|o| doc.resolve(o).as_dict().cloned())
}

/// The most name-tree nodes one count reads.
const NAME_TREE_NODE_BUDGET: usize = 100_000;

/// Entries of a name tree (`/Names` leaves, `/Kids` recursion). Each indirect node is read once,
/// however many `/Kids` arrays list it, so shared or cyclic kids cost one step per node rather
/// than one per path. Every `/Kids` entry the walk does not descend into (a repeated reference or
/// a non-dictionary) costs a step as well, so a long `/Kids` array of repeats cannot outrun the
/// budget. Depth and a total step budget bound the rest.
fn name_tree_len(doc: &Document, node: &Dict) -> usize {
    let mut traverse = NameTreeCount { remaining: NAME_TREE_NODE_BUDGET - 1, seen: HashSet::new() };
    traverse.node(doc, node, 0)
}

struct NameTreeCount {
    remaining: usize,
    seen: HashSet<ObjRef>,
}

impl NameTreeCount {
    fn node(&mut self, doc: &Document, node: &Dict, depth: usize) -> usize {
        if depth > 32 {
            return 0;
        }
        let mut total =
            node.get(b"Names").map_or(0, |value| crate::read_value(doc, value, |value| value.as_array().map_or(0, |items| items.len() / 2)));
        if let Some(kids) = node.get(b"Kids") {
            crate::read_value(doc, kids, |value| {
                for item in value.as_array().into_iter().flatten() {
                    if self.remaining == 0 {
                        break;
                    }
                    self.remaining -= 1;
                    let resolved = match item.as_ref() {
                        Some(reference) if self.seen.insert(reference) => Some(doc.get(reference)),
                        Some(_) => continue,
                        None => None,
                    };
                    if let Some(dict) = resolved.as_deref().unwrap_or(item).as_dict() {
                        total = total.saturating_add(self.node(doc, dict, depth + 1));
                    }
                }
            });
        }
        total
    }
}

/// The most distinct outline items one count reads, over all levels together.
const OUTLINE_ITEM_BUDGET: usize = 100_000;

fn outline_len(doc: &Document, first: Option<&Object>, depth: usize) -> usize {
    let mut walk = OutlineCount::default();
    walk.follow(first, depth);
    while walk.count < OUTLINE_ITEM_BUDGET {
        let Some((reference, depth)) = walk.pending.pop() else { break };
        let object = doc.resolve(&Object::Ref(reference));
        walk.follow(Some(&object), depth);
    }
    walk.count
}

/// Direct links borrow their containing dictionary. Indirect links go on a shared work
/// list so a long sequence of siblings does not grow the stack.
#[derive(Default)]
struct OutlineCount {
    pending: Vec<(ObjRef, usize)>,
    seen: HashSet<ObjRef>,
    count: usize,
}

impl OutlineCount {
    fn follow(&mut self, mut current: Option<&Object>, depth: usize) {
        if depth > 64 {
            return;
        }
        while let Some(item) = current {
            if self.count >= OUTLINE_ITEM_BUDGET {
                return;
            }
            if let Some(reference) = item.as_ref() {
                if self.seen.insert(reference) {
                    self.pending.push((reference, depth));
                }
                return;
            }
            let Some(dict) = item.as_dict() else { return };
            self.count += 1;
            self.follow(dict.get(b"First"), depth + 1);
            current = dict.get(b"Next");
        }
    }
}

/// Stage changes to outline actions through all links that a full save can follow.
struct OutlineEdits<'a> {
    doc: &'a Document,
    pending: Vec<ObjRef>,
    visited: HashSet<ObjRef>,
    items: usize,
}

impl<'a> OutlineEdits<'a> {
    fn new(doc: &'a Document) -> Self {
        Self { doc, pending: Vec::new(), visited: HashSet::new(), items: 0 }
    }

    fn inline(&mut self, item: &mut Dict, depth: usize) -> Option<usize> {
        self.items += 1;
        if depth > MAX_DIRECT_DEPTH || self.items > OUTLINE_ITEM_BUDGET {
            return None;
        }
        let mut changed = 0;
        let action = item.get(b"A").and_then(|value| {
            crate::read_value(self.doc, value, |value| {
                let action = value.as_dict()?;
                if action.name(b"S") == Some(b"GoTo") {
                    if !action.contains(b"Next") {
                        return None;
                    }
                    if let Some(place) = action.get(b"D") {
                        let jump = Dict::from_iter([(b"S".to_vec(), Object::name("GoTo")), (b"D".to_vec(), place.clone())]);
                        return Some(Some(jump));
                    }
                }
                Some(None)
            })
        });
        if let Some(action) = action {
            changed += 1;
            if let Some(jump) = action {
                item.set(b"A".to_vec(), Object::Dict(jump));
            } else {
                item.remove(b"A");
            }
        }
        for key in [b"First".as_slice(), b"Last", b"Next", b"Prev", b"Parent"] {
            match item.get_mut(key) {
                Some(Object::Ref(reference)) => self.pending.push(*reference),
                Some(Object::Dict(child)) => changed += self.inline(child, depth + 1)?,
                _ => {}
            }
        }
        Some(changed)
    }

    fn finish(mut self, mut output: impl FnMut(ObjRef, Dict)) -> Option<usize> {
        let mut changed = 0;
        while let Some(reference) = self.pending.pop() {
            if !self.visited.insert(reference) {
                continue;
            }
            if self.visited.len() > OUTLINE_ITEM_BUDGET {
                return None;
            }
            let held = self.doc.get(reference);
            let Some(mut item) = held.as_dict().cloned() else { continue };
            let edits = self.inline(&mut item, 0)?;
            if edits != 0 {
                output(reference, item);
                changed += edits;
            }
        }
        Some(changed)
    }
}

/// A bounded count of outline actions that would change. An incomplete walk still counts as one.
fn outline_action_count(doc: &Document, cat: &Dict) -> usize {
    let mut edits = OutlineEdits::new(doc);
    let inline = match cat.get(b"Outlines") {
        Some(Object::Ref(reference)) => {
            edits.pending.push(*reference);
            0
        }
        Some(Object::Dict(root)) => edits.inline(&mut root.clone(), 0).unwrap_or(1),
        _ => return 0,
    };
    inline + edits.finish(|_, _| {}).unwrap_or(1)
}

/// Entries that hold a category's data wherever they appear, not only on the catalog and pages:
/// XMP on images, fonts and Forms, private data on Forms, associated files on pages and
/// annotations, additional actions on fields. Images and Forms also carry prepress data: an OPI
/// proxy's link to the original file, and alternate images, which can be the unedited original.
const OWNED: [(Hidden, &[u8]); 6] = [
    (Hidden::Metadata, b"Metadata"),
    (Hidden::PrivateData, b"PieceInfo"),
    (Hidden::PrivateData, b"OPI"),
    (Hidden::PrivateData, b"Alternates"),
    (Hidden::Attachments, b"AF"),
    (Hidden::LinksActionsScripts, b"AA"),
];

/// Keys whose dictionary values map names a producer chooses to objects (resources, glyph
/// procedures, named destinations, role and class maps, private data by application). A name
/// there may be spelt like an owned entry (a font called `/AF`), so these maps are walked but
/// never stripped.
const NAME_MAPS: [&[u8]; 14] = [
    b"Font",
    b"XObject",
    b"ExtGState",
    b"ColorSpace",
    b"Pattern",
    b"Shading",
    b"Properties",
    b"CharProcs",
    b"Dests",
    b"RoleMap",
    b"ClassMap",
    b"Colorants",
    b"Schema",
    b"PieceInfo",
];

/// How deep the owner sweep follows dictionaries and arrays written in place.
const MAX_DIRECT_DEPTH: usize = 64;

/// What a dictionary is to the owner sweep.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Held {
    /// An object that may own an entry of [`OWNED`].
    Owner,
    /// A [`NAME_MAPS`] map: its keys are names, its values owners.
    Map,
    /// An appearance dictionary (`/AP`): its dictionary values map appearance states.
    Appearances,
}

impl Held {
    fn child(self, key: &[u8]) -> Held {
        match self {
            Held::Owner if NAME_MAPS.contains(&key) => Held::Map,
            Held::Owner if key == b"AP" => Held::Appearances,
            Held::Appearances => Held::Map,
            _ => Held::Owner,
        }
    }
}

/// Indirect objects that hold an owned entry, each with the role it was reached in.
type Holders = Vec<(ObjRef, Held)>;

/// The objects reachable from the catalog that hold one of `keys` outside a name map, and how
/// many dictionaries hold each key. Each object is read at most once per [`Held`] role, so a
/// shared or cyclic graph costs one step per object.
fn owners(doc: &Document, keys: &[&[u8]]) -> Result<(Vec<usize>, Holders), RedactError> {
    owner_sweep(doc, keys, |_, _, _| {})
}

fn owner_sweep(doc: &Document, keys: &[&[u8]], mut record: impl FnMut(ObjRef, bool, &Object)) -> Result<(Vec<usize>, Holders), RedactError> {
    let mut seen = HashSet::new();
    let mut pending = Vec::new();
    if let Some(root) = doc.root() {
        seen.insert((root, Held::Owner));
        pending.push((root, Held::Owner));
    }
    let mut totals = vec![0usize; keys.len()];
    let mut holders = Vec::new();
    while let Some((reference, role)) = pending.pop() {
        let mut occupied = false;
        let object = doc.get(reference);
        walk_owned(&object, role, 0, &mut |event| match event {
            Ownership::Reference(target, role) => {
                if seen.insert((target, role)) {
                    pending.push((target, role));
                }
            }
            Ownership::Dictionary(dict, own) => {
                for (index, key) in keys.iter().enumerate() {
                    if let Some(value) = dict.get(key) {
                        totals[index] = totals[index].saturating_add(1);
                        record(reference, own, value);
                        occupied = true;
                    }
                }
            }
        })?;
        if occupied {
            holders.push((reference, role));
        }
    }
    Ok((totals, holders))
}

enum Ownership<'a> {
    Reference(ObjRef, Held),
    Dictionary(&'a Dict, bool),
}

fn walk_owned<'a>(value: &'a Object, role: Held, depth: usize, record: &mut impl FnMut(Ownership<'a>)) -> Result<(), RedactError> {
    if depth > MAX_DIRECT_DEPTH {
        return Err(RedactError::TooDeep);
    }
    match value {
        Object::Ref(reference) => record(Ownership::Reference(*reference, role)),
        Object::Array(items) => {
            for item in items {
                walk_owned(item, Held::Owner, depth + 1, record)?;
            }
        }
        Object::Dict(dict) => walk_dictionary(dict, role, depth, record)?,
        Object::Stream(stream) => walk_dictionary(&stream.dict, Held::Owner, depth, record)?,
        _ => {}
    }
    Ok(())
}

fn walk_dictionary<'a>(dict: &'a Dict, role: Held, depth: usize, record: &mut impl FnMut(Ownership<'a>)) -> Result<(), RedactError> {
    if role != Held::Map {
        record(Ownership::Dictionary(dict, depth == 0));
    }
    for (key, value) in dict.iter() {
        walk_owned(value, role.child(key), depth + 1, record)?;
    }
    Ok(())
}

/// Removes owned keys in place. The read pass must finish before this mutation runs.
fn strip_owned(object: &mut Object, role: Held, keys: &[&[u8]], depth: usize) {
    if depth > MAX_DIRECT_DEPTH {
        return;
    }
    match object {
        Object::Dict(dict) => strip_dictionary(dict, role, keys, depth),
        Object::Stream(stream) => strip_dictionary(&mut stream.dict, Held::Owner, keys, depth),
        Object::Array(entries) => {
            for entry in entries {
                strip_owned(entry, Held::Owner, keys, depth + 1);
            }
        }
        _ => {}
    }
}

fn strip_dictionary(dict: &mut Dict, role: Held, keys: &[&[u8]], depth: usize) {
    if role != Held::Map {
        for key in keys {
            dict.remove(key);
        }
    }
    let nested: Vec<_> = dict
        .iter()
        .filter(|(_, value)| matches!(value, Object::Dict(_) | Object::Array(_) | Object::Stream(_)))
        .map(|(key, _)| (key.clone(), role.child(key)))
        .collect();
    for (key, role) in nested {
        if let Some(value) = dict.get_mut(&key) {
            strip_owned(value, role, keys, depth + 1);
        }
    }
}

/// The pages that hold a thumbnail (`/Thumb`), a picture of the page as it was whatever was removed
/// from it since (#6749). Only a page's own entry is one: elsewhere `/Thumb` can be a name a
/// producer chose (a collection item's field), so it is not swept like an [`OWNED`] key.
///
/// The page tree's leaves come from the page walk, which also finds leaves without `/Type /Page`.
/// That walk stops at its limits and skips pages outside the tree, and a full save still keeps
/// such a page when something else names it (a destination), so every object of the file that
/// says it is a page is looked at as well, and so is every leaf of a page tree node (one with
/// `/Type /Pages`, or reached from the catalog's `/Pages`) that has no other `/Type`, which keeps
/// one the walk cut off before reaching (a limit) when it has no `/Type /Page`. A `/Kids` array
/// elsewhere (a form field's widgets) does not name pages.
fn page_thumbnails(doc: &Document) -> Vec<ObjRef> {
    let mut thumbnails: std::collections::BTreeSet<_> =
        baya_pdf_model::pages(doc).into_iter().filter_map(|page| has_thumbnail(&page.dict).then_some(page.obj)).collect();
    let mut nodes: Vec<_> = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages")).into_iter().collect();
    for (reference, value) in doc.scan_objects() {
        let Some(dict) = value.as_dict() else { continue };
        match dict.name(b"Type") {
            Some(b"Pages") => nodes.push(reference),
            Some(b"Page") if dict.contains(b"Thumb") => {
                thumbnails.insert(reference);
            }
            _ => {}
        }
    }
    let mut visited = HashSet::new();
    let mut arrays = HashSet::new();
    while let Some(reference) = nodes.pop() {
        if !visited.insert(reference) {
            continue;
        }
        let node = doc.get(reference);
        let Some(kids) = node.as_dict().and_then(|dict| dict.get(b"Kids")) else { continue };
        if kids.as_ref().is_some_and(|reference| !arrays.insert(reference)) {
            continue;
        }
        crate::read_value(doc, kids, |value| {
            for child in value.as_array().into_iter().flatten().filter_map(Object::as_ref) {
                let value = doc.get(child);
                let Some(dict) = value.as_dict() else { continue };
                if dict.contains(b"Kids") {
                    nodes.push(child);
                } else if has_thumbnail(dict) {
                    thumbnails.insert(child);
                }
            }
        });
    }
    thumbnails.into_iter().collect()
}

fn has_thumbnail(dict: &Dict) -> bool {
    dict.contains(b"Thumb") && matches!(dict.name(b"Type"), None | Some(b"Page"))
}

/// Every value of `key` held outside a name map, as [`owners`] finds them: with the indirect
/// object that holds it and whether it is that object's own entry (rather than one in a
/// dictionary written inside it). Fails as [`owners`] does for a graph nested too deeply.
pub(crate) fn owned_values(doc: &Document, key: &[u8]) -> Result<Vec<(ObjRef, bool, Object)>, RedactError> {
    let mut values = Vec::new();
    owner_sweep(doc, &[key], |reference, own, value| values.push((reference, own, value.clone())))?;
    Ok(values)
}

/// The form-field dictionaries under `/AcroForm /Fields` (through `/Kids`), each once. A field's
/// own `/A` acts when its widgets are used, so action removal must reach it as well as the
/// widgets the pages list. A field object, and an indirect `/Kids` array, is entered once
/// however many parents name it, so a field written in place inside a shared array is listed
/// once and a cyclic or shared graph ends. The walk stops descending past [`MAX_DIRECT_DEPTH`]
/// (removal refuses such a nest).
fn scan_fields(doc: &Document, mut visit: impl FnMut(Option<ObjRef>, &Dict)) {
    let Some(root) = doc.root() else { return };
    let catalog = doc.get(root);
    let Some(acro) = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm")) else { return };
    crate::read_value(doc, acro, |acro| {
        if let Some(fields) = acro.as_dict().and_then(|acro| acro.get(b"Fields")) {
            let mut walk = FieldScan { arrays: HashSet::new(), fields: HashSet::new() };
            walk.scan(doc, fields, 0, &mut visit);
        }
    });
}

struct FieldScan {
    arrays: HashSet<ObjRef>,
    fields: HashSet<ObjRef>,
}

impl FieldScan {
    fn scan(&mut self, doc: &Document, array: &Object, depth: usize, visit: &mut impl FnMut(Option<ObjRef>, &Dict)) {
        if array.as_ref().is_some_and(|reference| !self.arrays.insert(reference)) {
            return;
        }
        crate::read_value(doc, array, |value| {
            for source in value.as_array().into_iter().flatten().rev() {
                let reference = source.as_ref();
                crate::read_value(doc, source, |value| {
                    let Some(field) = value.as_dict() else { return };
                    if reference.is_some_and(|reference| !self.fields.insert(reference)) {
                        return;
                    }
                    visit(reference, field);
                    if depth < MAX_DIRECT_DEPTH
                        && let Some(children) = field.get(b"Kids")
                    {
                        self.scan(doc, children, depth + 1, visit);
                    }
                });
            }
        });
    }
}

/// Widget and Screen annotations that hold an action (`/A`) and that a full save keeps, but that
/// neither a page's `/Annots` nor the field walk reaches: one only the structure tree names, or a
/// widget its parent's `/Kids` leaves out (#9438). The owner sweep follows every reference from the
/// catalog, so it finds them. Each is listed once, in object order.
fn unreached_actions(doc: &Document) -> Result<Vec<ObjRef>, RedactError> {
    let mut reached = listed_annotations(doc);
    scan_fields(doc, |reference, _| reached.extend(reference));
    unreached_actions_excluding(doc, &reached)
}

fn unreached_actions_excluding(doc: &Document, reached: &HashSet<ObjRef>) -> Result<Vec<ObjRef>, RedactError> {
    let (_, holders) = owners(doc, &[b"A"])?;
    let found: std::collections::BTreeSet<_> = holders
        .into_iter()
        .filter_map(|(reference, _)| {
            if reached.contains(&reference) {
                return None;
            }
            doc.get(reference)
                .as_dict()
                .is_some_and(|dict| dict.contains(b"A") && matches!(dict.name(b"Subtype"), Some(b"Widget" | b"Screen")))
                .then_some(reference)
        })
        .collect();
    Ok(found.into_iter().collect())
}

/// Removes `/A` from every field dictionary, direct ones included: the spec lets a field be
/// written in place in `/Fields` or `/Kids`, and such a field has no object to update, so the
/// array that holds it is rewritten instead. Only what changed is written, and an object keeps
/// its kind (a stream stays a stream). Bounded like the rest of the walk for a malformed nest.
fn strip_field_actions(doc: &mut Document, cat: &mut Dict) -> Result<(), RedactError> {
    let Some(acro) = cat.get(b"AcroForm") else { return Ok(()) };
    let acro_ref = acro.as_ref();
    let held = acro_ref.map(|_| doc.resolve(acro));
    let acro = held.as_deref().unwrap_or(acro);
    let Some(fields) = acro.as_dict().and_then(|dict| dict.get(b"Fields")) else { return Ok(()) };
    let fields_ref = fields.as_ref();
    let mut seen: HashSet<_> = fields_ref.into_iter().collect();
    let mut array = crate::read_value(doc, fields, Clone::clone);
    if strip_field_array(doc, &mut array, 0, &mut seen)? {
        if let Some(reference) = fields_ref {
            doc.set_existing(reference, array)?;
        } else {
            let mut replacement = acro.clone();
            if let Some(dict) = replacement.as_dict_mut() {
                dict.set(b"Fields".to_vec(), array);
            }
            if let Some(reference) = acro_ref {
                doc.set_existing(reference, replacement)?;
            } else {
                cat.set(b"AcroForm".to_vec(), replacement);
            }
        }
    }
    Ok(())
}

fn strip_field_array(doc: &mut Document, array: &mut Object, depth: usize, seen: &mut HashSet<ObjRef>) -> Result<bool, RedactError> {
    if depth > MAX_DIRECT_DEPTH {
        return Err(RedactError::FieldDepth);
    }
    let Object::Array(fields) = array else { return Ok(false) };
    let mut changed = false;
    for field in fields {
        if let Some(reference) = field.as_ref() {
            if !seen.insert(reference) {
                continue;
            }
            let mut held = (*doc.resolve(field)).clone();
            if strip_field(doc, &mut held, depth, seen)? {
                doc.set_existing(reference, held)?;
            }
        } else {
            changed |= strip_field(doc, field, depth, seen)?;
        }
    }
    Ok(changed)
}

fn strip_field(doc: &mut Document, field: &mut Object, depth: usize, seen: &mut HashSet<ObjRef>) -> Result<bool, RedactError> {
    let Some(dict) = field.as_dict_mut() else { return Ok(false) };
    let mut changed = dict.remove(b"A").is_some();
    if let Some(children) = dict.get_mut(b"Kids") {
        if let Some(reference) = children.as_ref() {
            if seen.insert(reference) {
                let mut array = (*doc.resolve(children)).clone();
                if strip_field_array(doc, &mut array, depth + 1, seen)? {
                    doc.set_existing(reference, array)?;
                }
            }
        } else {
            changed |= strip_field_array(doc, children, depth + 1, seen)?;
        }
    }
    Ok(changed)
}

/// Whether an annotation holds a primary action (`/A`) that only action removal takes out:
/// links go whole, and one with `/AA` is counted through it.
fn primary_action_only(d: &Dict) -> bool {
    has_primary_action(d) && !d.contains(b"AA") && d.name(b"Subtype") != Some(b"Link")
}

/// Whether an annotation's `/A` is an action. A Movie annotation's is not: it says whether and how
/// its movie plays, and playing is the default (ISO 32000, movie annotations), so taking out `/A false`
/// would turn playback on (#9437).
fn has_primary_action(d: &Dict) -> bool {
    d.contains(b"A") && d.name(b"Subtype") != Some(b"Movie")
}

/// A comment as the comments list sees it, less file attachments (removed with Attachments) and
/// redaction marks.
fn is_comment(subtype: &[u8]) -> bool {
    !matches!(subtype, b"FileAttachment" | b"Redact") && baya_pdf_annot::is_comment_subtype(&String::from_utf8_lossy(subtype))
}

/// The layers that are off in the default configuration: listed off (or not listed on, under
/// `/BaseState /OFF`), or turned off on screen by one of its usage rules (`/AS`, ISO 32000-2,
/// 8.11.4.4): a rule for the View event in the View category hides a layer whose
/// `/Usage /View /ViewState` is OFF. Rules that turn a layer on, or apply only when printing or
/// exporting, leave it as the lists say.
fn hidden_layers(doc: &Document) -> Vec<ObjRef> {
    let Some((_, catalog)) = catalog(doc) else { return Vec::new() };
    let Some(properties) = catalog.get(b"OCProperties") else { return Vec::new() };
    crate::read_value(doc, properties, |properties| {
        let Some(properties) = properties.as_dict() else { return Vec::new() };
        let Some(defaults) = properties.get(b"D") else { return Vec::new() };
        crate::read_value(doc, defaults, |defaults| {
            let Some(defaults) = defaults.as_dict() else { return Vec::new() };
            let on: std::collections::HashSet<_> = layer_refs(doc, defaults.get(b"ON"), |groups| groups.collect());
            let off: std::collections::HashSet<_> = layer_refs(doc, defaults.get(b"OFF"), |groups| groups.collect());
            let all: Vec<_> = layer_refs(doc, properties.get(b"OCGs"), |groups| groups.collect());
            let base_off = defaults.get(b"BaseState").is_some_and(|base| crate::resolve_chain(doc, base).as_name() == Some(b"OFF"));
            let mut hidden: Vec<_> = all.iter().copied().filter(|group| off.contains(group) || (base_off && !on.contains(group))).collect();
            let Some(rules) = defaults.get(b"AS") else { return hidden };
            let known: std::collections::HashSet<_> = all.into_iter().collect();
            let mut visited: std::collections::HashSet<_> = hidden.iter().copied().collect();
            let mut read_lists = std::collections::HashSet::new();
            crate::read_value(doc, rules, |rules| {
                for rule in rules.as_array().into_iter().flatten() {
                    if rule.as_ref().is_some_and(|alias| !read_lists.insert(alias)) {
                        continue;
                    }
                    crate::read_value(doc, rule, |rule| {
                        let Some(rule) = rule.as_dict().filter(|rule| rule.name(b"Event") == Some(b"View")) else { return };
                        if !rule.get(b"Category").is_some_and(|value| {
                            crate::read_value(doc, value, |value| {
                                value.as_array().is_some_and(|categories| categories.iter().any(|category| category.as_name() == Some(b"View")))
                            })
                        }) {
                            return;
                        }
                        let groups = rule.get(b"OCGs");
                        if groups.and_then(Object::as_ref).is_some_and(|alias| !read_lists.insert(alias)) {
                            return;
                        }
                        layer_refs(doc, groups, |groups| {
                            hidden.extend(groups.filter(|group| known.contains(group) && visited.insert(*group) && hidden_usage(doc, *group)));
                        });
                    });
                }
            });
            hidden
        })
    })
}

fn layer_refs<T>(doc: &Document, value: Option<&Object>, consume: impl FnOnce(&mut dyn Iterator<Item = ObjRef>) -> T) -> T {
    match value {
        Some(value) => crate::read_value(doc, value, |value| consume(&mut value.as_array().into_iter().flatten().filter_map(Object::as_ref))),
        None => consume(&mut std::iter::empty()),
    }
}

fn hidden_usage(doc: &Document, group: ObjRef) -> bool {
    let value = doc.get(group);
    value.as_dict().and_then(|layer| layer.get(b"Usage")).is_some_and(|usage| {
        crate::read_value(doc, usage, |usage| {
            usage
                .as_dict()
                .and_then(|usage| usage.get(b"View"))
                .is_some_and(|view| crate::read_value(doc, view, |view| view.as_dict().is_some_and(|view| view.name(b"ViewState") == Some(b"OFF"))))
        })
    })
}

struct LayerCleaner<'a> {
    doc: &'a mut Document,
    doomed: &'a HashSet<ObjRef>,
    kept: std::collections::HashMap<ObjRef, bool>,
}

impl LayerCleaner<'_> {
    fn retained(&self, value: &Object) -> bool {
        value.as_ref().is_none_or(|reference| !self.doomed.contains(&reference))
    }

    /// Rewrite each indirect object in its existing slot once, with cycles led back to that slot.
    fn once(
        &mut self,
        input: &Object,
        clean: impl FnOnce(&mut Self, &Object) -> Result<Option<Object>, RedactError>,
    ) -> Result<Option<Object>, RedactError> {
        let Some(reference) = input.as_ref() else { return clean(self, input) };
        if let Some(&keep) = self.kept.get(&reference) {
            return Ok(keep.then_some(Object::Ref(reference)));
        }
        self.kept.insert(reference, true);
        let previous = self.doc.resolve(input);
        match clean(self, &previous)? {
            Some(output) => {
                if output != *previous {
                    self.doc.set_existing(reference, output)?;
                }
                Ok(Some(Object::Ref(reference)))
            }
            None => {
                self.kept.insert(reference, false);
                Ok(None)
            }
        }
    }

    fn layer_list(&mut self, source: &Object, depth: usize) -> Result<Option<Object>, RedactError> {
        if depth > MAX_DIRECT_DEPTH {
            return Err(RedactError::TooDeep);
        }
        if !self.retained(source) {
            return Ok(None);
        }
        self.once(source, |run, value| {
            let Object::Array(entries) = value else { return Ok(Some(value.clone())) };
            let mut kept = Vec::with_capacity(entries.len());
            let mut already_names_layer = false;
            let mut still_names_layer = false;
            for entry in entries {
                already_names_layer |= !matches!(entry, Object::String(_));
                if let Some(output) = run.layer_list(entry, depth + 1)? {
                    still_names_layer |= !matches!(output, Object::String(_));
                    kept.push(output);
                }
            }
            // Nested groups consisting only of a heading disappear when their layers disappear.
            if depth != 0 && already_names_layer && !still_names_layer { Ok(None) } else { Ok(Some(Object::Array(kept))) }
        })
    }

    fn config(&mut self, mut config: Dict) -> Result<Dict, RedactError> {
        for key in [b"ON".as_slice(), b"OFF", b"Order", b"Locked", b"RBGroups"] {
            if let Some(source) = config.get(key) {
                let retained = self.layer_list(source, 0)?.unwrap_or(Object::Array(Vec::new()));
                config.set(key.to_vec(), retained);
            }
        }
        if let Some(source) = config.get(b"AS") {
            let retained = self.once(source, Self::usage_rules)?;
            if let Some(rules) = retained {
                config.set(b"AS".to_vec(), rules);
            }
        }
        Ok(config)
    }

    fn usage_rules(&mut self, rules: &Object) -> Result<Option<Object>, RedactError> {
        let Object::Array(rules) = rules else { return Ok(Some(rules.clone())) };
        let mut kept = Vec::with_capacity(rules.len());
        for rule in rules {
            kept.extend(self.once(rule, Self::usage_rule)?);
        }
        Ok(Some(Object::Array(kept)))
    }

    fn usage_rule(&mut self, rule: &Object) -> Result<Option<Object>, RedactError> {
        let Some(mut rule) = rule.as_dict().cloned() else { return Ok(None) };
        if let Some(layers) = rule.get(b"OCGs") {
            let Some(kept) = self.layer_list(layers, 0)? else { return Ok(None) };
            if crate::read_value(self.doc, &kept, |value| value.as_array().is_some_and(Vec::is_empty)) {
                return Ok(None);
            }
            rule.set(b"OCGs".to_vec(), kept);
        }
        Ok(Some(Object::Dict(rule)))
    }
}

/// Glyphs of hidden text, or content of hidden layers, on every page (`write` = remove them).
fn content_pass(doc: &mut Document, text: bool, layers: bool, write: bool) -> Result<(usize, std::collections::HashSet<ObjRef>), RedactError> {
    if !text && !layers {
        return Ok((0, HashSet::new()));
    }
    #[cfg(test)]
    CONTENT_PASSES.with(|n| n.set(n.get() + 1));
    let off: HashSet<_> = if layers { hidden_layers(doc).into_iter().collect() } else { HashSet::new() };
    let mut total = 0usize;
    let mut retained = HashSet::new();
    let mut retirement = Retirement::default();
    let mode = if write { Mode::Apply } else { Mode::Verify };
    let mut pages = baya_pdf_model::pages(doc);
    for index in 0..pages.len() {
        let Some(page) = pages.get(index) else { break };
        let mut budget = craft_pdf::cos::DecodeBudget::page();
        let (references, streams) = match page_streams_within(doc, &page.dict, index, &mut budget) {
            Ok(content) => content,
            Err(_) if write => return Err(RedactError::Unreadable(index + 1)),
            Err(_) => {
                total += 1;
                continue;
            }
        };
        let resources = crate::with_resources(doc, &page.dict, Clone::clone);
        let mut counts = Report::default();
        let mut images = craft_pdf::cos::ImageBudget::new(doc);
        let mut scope = Scope::new(&[], mode, &mut counts, budget, &mut images);
        if text {
            let [left, bottom, right, top] = page.crop(doc);
            scope.hidden_text = Some([left.min(right), bottom.min(top), left.max(right), bottom.max(top)]);
        }
        scope.hidden_layers.clone_from(&off);
        scope.layers_enabled = layers;
        let output = process(doc, &mut scope, &streams, &resources, Matrix::IDENTITY);
        if let Some(error) = output.error {
            return Err(error.on_page(index + 1));
        }
        if output.unparsed || output.ambiguous {
            if write {
                return Err(RedactError::Unreadable(index + 1));
            }
            total += 1;
            continue;
        }
        if output.vertical && write {
            return Err(RedactError::VerticalText(index + 1));
        }
        total = total.saturating_add(output.residue + scope.layer_blocks + scope.report.glyphs + usize::from(output.vertical));
        retained.extend(std::mem::take(&mut scope.retained_off_layers));
        let remaining = scope.into_budget();
        if write {
            let page = HiddenPage { source: page, index, references, streams, resources };
            if page.rewrite(doc, output, remaining, &mut retirement).map_err(|error| error.on_page(index + 1))? {
                // Localization may have changed what later pages inherit.
                pages = baya_pdf_model::pages(doc);
            }
        }
    }
    if write {
        crate::interp::unlink_doomed(doc, &retirement.xobjects, &retirement.properties)?;
    }
    Ok((total, retained))
}

#[derive(Default)]
struct Retirement {
    xobjects: Vec<ObjRef>,
    properties: Vec<Object>,
}

struct HiddenPage<'a> {
    source: &'a baya_pdf_model::Page,
    index: usize,
    references: Vec<Object>,
    streams: Vec<Vec<u8>>,
    resources: Dict,
}

impl HiddenPage<'_> {
    fn rewrite(
        mut self,
        doc: &mut Document,
        output: crate::interp::Output,
        mut budget: craft_pdf::cos::DecodeBudget,
        retired: &mut Retirement,
    ) -> Result<bool, RedactError> {
        retired.xobjects.extend(output.doomed);
        retired.properties.extend(output.retired_properties);
        let xobjects_changed = !output.xobjects.is_empty() || !output.replaced.is_empty();
        let changed = xobjects_changed || output.streams.iter().any(Option::is_some);
        if changed {
            crate::localize_resources(doc, &[self.index])?;
            let before = Pieces::join(&self.streams);
            let mut resources = self.resources.clone();
            for ((reference, data), replacement) in self.references.iter_mut().zip(&mut self.streams).zip(output.streams) {
                let Some(replacement) = replacement else { continue };
                let mut dict = crate::read_value(doc, reference, |object| match object {
                    Object::Stream(stream) => stream.dict.clone(),
                    _ => Dict::new(),
                });
                dict.remove(b"Length");
                dict.remove(b"PCAdded");
                *reference = Object::Ref(doc.add(Object::Stream(craft_pdf::cos::Stream::flate(dict, &replacement))));
                *data = replacement;
            }
            if xobjects_changed {
                let mut objects = sub(doc, &resources, b"XObject").unwrap_or_default();
                for (name, reference) in output.xobjects {
                    objects.set(name, Object::Ref(reference));
                }
                crate::interp::prune(doc, &mut budget, &mut objects, &output.replaced, &self.streams)?;
                resources.set(b"XObject".to_vec(), Object::Dict(objects));
            }
            retired.properties.extend(crate::interp::prune_properties(doc, &mut budget, &mut resources, &self.streams)?);
            crate::type3::prune_type3_from_resources(doc, &mut budget, &mut resources, &self.streams, Some(&self.source.dict))?;
            doc.update_dict(self.source.obj, |dict| {
                dict.set(b"Contents".to_vec(), Object::Array(self.references));
                dict.set(b"Resources".to_vec(), Object::Dict(resources));
            })?;
            let after = Pieces::join(&self.streams);
            let (changed, empty) = crate::tags::touched(doc, &self.resources, before.data(), after.data());
            crate::tags::clean(doc, self.source.obj, None, &changed, &empty)?;
        }
        for (old, new, changed, empty) in output.tag_changes {
            crate::tags::clean(doc, self.source.obj, Some((old, new)), &changed, &empty)?;
        }
        Ok(changed)
    }
}

/// How many items each category would remove (categories with nothing are included as 0).
pub fn scan(doc: &Document) -> Vec<(Hidden, usize)> {
    scan_only(doc, &HIDDEN)
}

/// [`scan`] for the categories in `which` alone, in [`HIDDEN`] order, each once. A category's
/// count costs what it reads: hidden text and hidden layers read every page's content, and
/// metadata, attachments, links and private data walk every object the catalog reaches, so
/// counting bookmarks alone does neither.
pub fn scan_only(doc: &Document, which: &[Hidden]) -> Vec<(Hidden, usize)> {
    let selection: HashSet<_> = which.iter().copied().collect();
    let root = doc.root().map(|reference| doc.get(reference));
    let empty = Dict::new();
    let catalog = root.as_deref().and_then(Object::as_dict).unwrap_or(&empty);
    let mut counts = [0; HIDDEN.len()];
    let mut annotation_counts = AnnotationCounts::default();
    if [Hidden::Attachments, Hidden::Comments, Hidden::LinksActionsScripts].iter().any(|category| selection.contains(category)) {
        annotation_counts.read(doc, selection.contains(&Hidden::LinksActionsScripts));
    }
    let categories = [Hidden::Metadata, Hidden::Attachments, Hidden::LinksActionsScripts, Hidden::PrivateData];
    if categories.iter().any(|category| selection.contains(category)) {
        #[cfg(test)]
        OWNER_WALKS.with(|n| n.set(n.get() + 1));
        let keys = OWNED.map(|(_, key)| key);
        let totals = owners(doc, &keys).map_or_else(|_| vec![1; OWNED.len()], |(totals, _)| totals);
        for ((category, _), total) in OWNED.into_iter().zip(totals) {
            counts[category as usize] += total;
        }
    }
    let names = catalog.get(b"Names");
    let name_entries = |key: &[u8]| {
        names.map_or(0, |names| {
            crate::read_value(doc, names, |value| {
                value
                    .as_dict()
                    .and_then(|dict| dict.get(key))
                    .map_or(0, |tree| crate::read_value(doc, tree, |tree| tree.as_dict().map_or(0, |dict| name_tree_len(doc, dict))))
            })
        })
    };
    let mut inspect = None;
    for category in HIDDEN.into_iter().filter(|category| selection.contains(category)) {
        let additional = match category {
            Hidden::Metadata => {
                doc.trailer().get(b"Info").map_or(0, |entry| crate::read_value(doc, entry, |value| value.as_dict().map_or(0, Dict::len)))
            }
            Hidden::Attachments => name_entries(b"EmbeddedFiles") + annotation_counts.attachments,
            Hidden::Comments => annotation_counts.comments,
            Hidden::FormFields => {
                let fields = baya_pdf_forms::fields(doc).len();
                fields.max(usize::from(catalog.contains(b"AcroForm")))
            }
            Hidden::HiddenText => content_pass(inspect.get_or_insert_with(|| doc.clone()), true, false, false).map_or(0, |(text, _)| text),
            Hidden::HiddenLayers => {
                hidden_layers(doc).len()
                    + content_pass(inspect.get_or_insert_with(|| doc.clone()), false, true, false).map_or(0, |(layers, _)| layers)
            }
            Hidden::Bookmarks => sub(doc, catalog, b"Outlines").map_or(0, |dict| outline_len(doc, dict.get(b"First"), 0)),
            Hidden::LinksActionsScripts => {
                name_entries(b"JavaScript") + outline_action_count(doc, catalog) + count_script_actions(doc, catalog, &mut annotation_counts)
            }
            Hidden::PrivateData => page_thumbnails(doc).len(),
        };
        counts[category as usize] += additional;
    }

    HIDDEN.into_iter().filter(|category| selection.contains(category)).map(|category| (category, counts[category as usize])).collect()
}

#[derive(Default)]
struct AnnotationCounts {
    attachments: usize,
    comments: usize,
    links: usize,
    actions: usize,
    listed: HashSet<ObjRef>,
}

impl AnnotationCounts {
    fn read(&mut self, doc: &Document, scripts: bool) {
        for page in baya_pdf_model::pages(doc) {
            crate::with_annots(doc, &page.dict, |annots| {
                for entry in annots {
                    if scripts {
                        self.listed.extend(entry.as_ref());
                    }
                    crate::read_value(doc, entry, |value| {
                        let Some(dict) = value.as_dict() else { return };
                        match dict.name(b"Subtype").unwrap_or_default() {
                            b"FileAttachment" => self.attachments += 1,
                            b"Link" => self.links += 1,
                            name if is_comment(name) => self.comments += 1,
                            _ => {}
                        }
                        self.actions += usize::from(scripts && primary_action_only(dict));
                    });
                }
            });
        }
    }
}

fn count_script_actions(doc: &Document, catalog: &Dict, annotations: &mut AnnotationCounts) -> usize {
    let mut count = annotations.links + annotations.actions;
    count += usize::from(catalog.get(b"OpenAction").is_some_and(|entry| crate::read_value(doc, entry, |value| value.as_dict().is_some())));
    scan_fields(doc, |reference, dict| {
        if reference.is_none_or(|reference| !annotations.listed.contains(&reference)) && dict.contains(b"A") && !dict.contains(b"AA") {
            count += 1;
        }
        annotations.listed.extend(reference);
    });
    count
        + unreached_actions_excluding(doc, &annotations.listed).map_or(0, |objects| {
            objects.into_iter().filter(|&reference| doc.get(reference).as_dict().is_some_and(|dict| !dict.contains(b"AA"))).count()
        })
}

/// [`crate::globals::unshare`] for what left without marks: past `images` it is refused as finding
/// what shares the dictionaries is, since the error redaction gives (redact fewer pages at a time)
/// means nothing when no page was chosen.
pub(crate) fn unshare_unmarked(
    doc: &mut Document,
    before: &std::collections::HashSet<u32>,
    images: &mut craft_pdf::cos::ImageBudget,
) -> Result<usize, RedactError> {
    crate::globals::unshare(doc, before, images).map_err(|e| match e {
        RedactError::ImagesPastAllowance => RedactError::SharedJbig2Budget,
        e => e,
    })
}

/// No edits become visible until the complete outline has passed its depth and work limits.
fn strip_outline_actions(doc: &mut Document, cat: &mut Dict) -> Result<(), RedactError> {
    let mut edits = OutlineEdits::new(doc);
    let root = match cat.get(b"Outlines") {
        Some(Object::Dict(root)) => {
            let mut root = root.clone();
            edits.inline(&mut root, 0).ok_or(RedactError::TooDeep)?;
            Some(root)
        }
        Some(Object::Ref(reference)) => {
            edits.pending.push(*reference);
            None
        }
        _ => return Ok(()),
    };
    let mut staged = Vec::new();
    edits.finish(|reference, dict| staged.push((reference, dict))).ok_or(RedactError::TooDeep)?;
    if let Some(root) = root {
        cat.set(b"Outlines".to_vec(), Object::Dict(root));
    }
    for (reference, dict) in staged {
        doc.set(reference, Object::Dict(dict));
    }
    Ok(())
}

/// Remove the chosen categories. Returns what was removed per category.
///
/// # Errors
///
/// This operation is not transactional: an error may leave `doc` partially modified, with
/// sensitive content still present. Call this on a working clone and replace the original only
/// on success. On any error, discard the working clone; do not save or reuse it.
pub fn remove_hidden(doc: &mut Document, which: &[Hidden]) -> Result<Vec<(Hidden, usize)>, RedactError> {
    // Only what the chosen categories need is counted: a full scan reads every page's content
    // twice and walks the whole object graph, which removing bookmarks alone doesn't need.
    let counts = scan_only(doc, which);
    remove_counted(doc, which, &counts, false)
}

/// Take off every page the annotations the chosen categories remove (with `fields`, the widgets
/// flattening kept), and the actions of those that stay when links, actions and scripts go.
fn drop_page_annotations(doc: &mut Document, which: &[Hidden], fields: bool) -> Result<(), RedactError> {
    let comments = which.contains(&Hidden::Comments);
    let attachments = which.contains(&Hidden::Attachments);
    let actions = which.contains(&Hidden::LinksActionsScripts);
    let should_drop = |annotation: &Dict| {
        let kind = annotation.name(b"Subtype").unwrap_or_default();
        (comments && is_comment(kind)) || (fields && kind == b"Widget") || (attachments && kind == b"FileAttachment") || (actions && kind == b"Link")
    };
    let pages: Vec<_> = baya_pdf_model::pages(doc).into_iter().map(|page| (page.obj, annots_of(doc, &page.dict))).collect();
    let mut indirect = std::collections::HashMap::new();
    for list in pages.iter().map(|(_, list)| list) {
        for reference in list.iter().filter_map(Object::as_ref) {
            indirect.entry(reference).or_insert_with(|| {
                let value = doc.get(reference);
                let Some(dict) = value.as_dict() else { return AnnotationCleanup::default() };
                AnnotationCleanup {
                    drop: should_drop(dict),
                    popup_of: (dict.name(b"Subtype") == Some(b"Popup")).then(|| dict.reference(b"Parent")).flatten(),
                    clear_actions: actions && (dict.contains(b"AA") || has_primary_action(dict)),
                }
            });
        }
    }
    let mut actions_cleared = std::collections::HashSet::new();
    for (page, mut annotations) in pages {
        let mut to_clear = Vec::new();
        annotations.retain_mut(|annotation| {
            if let Some(reference) = annotation.as_ref() {
                let Some(decision) = indirect.get(&reference) else { return true };
                if decision.drop || decision.popup_of.is_some_and(|parent| indirect.get(&parent).is_some_and(|parent| parent.drop)) {
                    return false;
                }
                if decision.clear_actions && actions_cleared.insert(reference) {
                    to_clear.push(reference);
                }
                return true;
            }
            if annotation.as_dict().is_some_and(should_drop) {
                return false;
            }
            if actions && let Object::Dict(dict) = annotation {
                clear_annotation_actions(dict);
            }
            true
        });
        for reference in to_clear {
            doc.update_dict(reference, clear_annotation_actions)?;
        }
        doc.update_dict(page, |dict| {
            if annotations.is_empty() {
                dict.remove(b"Annots");
            } else {
                dict.set(b"Annots".to_vec(), Object::Array(annotations));
            }
        })?;
    }
    Ok(())
}

#[derive(Default)]
struct AnnotationCleanup {
    drop: bool,
    popup_of: Option<ObjRef>,
    clear_actions: bool,
}

fn clear_annotation_actions(dict: &mut Dict) {
    if has_primary_action(dict) {
        dict.remove(b"A");
    }
    dict.remove(b"AA");
}

/// [`remove_hidden`] with `counts` from a scan of at least the categories in `which`. With
/// `every_page`, every page's annotation list is rewritten even when no chosen category changes
/// it, as removal did before it skipped that work; tests compare the two.
pub(crate) fn remove_counted(
    doc: &mut Document,
    which: &[Hidden],
    counts: &[(Hidden, usize)],
    every_page: bool,
) -> Result<Vec<(Hidden, usize)>, RedactError> {
    let root = doc.root().filter(|&reference| doc.get(reference).as_dict().is_some()).ok_or(RedactError::NothingToApply)?;
    let included: HashSet<_> = which.iter().copied().collect();
    let count = |category| counts.iter().find_map(|&(key, n)| (key == category).then_some(n)).unwrap_or(0);
    let kept_before = crate::globals::kept(doc)?;
    let has_form = doc.get(root).as_dict().is_some_and(|catalog| catalog.contains(b"AcroForm"));
    let fields = included.contains(&Hidden::FormFields) && (has_form || count(Hidden::FormFields) > 0);
    let annotations = every_page
        || fields
        || [Hidden::Comments, Hidden::Attachments, Hidden::LinksActionsScripts].iter().any(|category| included.contains(category));
    let listed = annotations.then(|| listed_annotations(doc));

    if fields {
        flatten_forms(doc, root)?;
    }
    let text = included.contains(&Hidden::HiddenText);
    let layers = included.contains(&Hidden::HiddenLayers);
    let change_content = (text && (fields || count(Hidden::HiddenText) != 0)) || (layers && (fields || count(Hidden::HiddenLayers) != 0));
    let retained = if change_content { content_pass(doc, text, layers, true)?.1 } else { HashSet::new() };
    if let Some(before) = listed {
        drop_page_annotations(doc, which, fields)?;
        let current = listed_annotations(doc);
        let gone = before.difference(&current).copied().collect();
        crate::tags::drop_object_refs(doc, &gone)?;
    }

    let updated = clean_catalog(doc, root, &included, &retained)?;
    doc.set(root, Object::Dict(updated));
    if included.contains(&Hidden::LinksActionsScripts) {
        for reference in unreached_actions(doc)? {
            doc.update_dict(reference, |dict| {
                dict.remove(b"A");
            })?;
        }
    }
    let keys: Vec<_> = OWNED.iter().filter_map(|(category, key)| included.contains(category).then_some(*key)).collect();
    if !keys.is_empty() {
        for (reference, role) in owners(doc, &keys)?.1 {
            let mut value = doc.get(reference).as_ref().clone();
            strip_owned(&mut value, role, &keys, 0);
            doc.set(reference, value);
        }
    }
    let unlinked = crate::interp::unlink_undrawn(doc)?;
    let done: Vec<_> = which
        .iter()
        .filter_map(|&category| {
            let n = if fields && category == Hidden::FormFields { count(category).max(1) } else { count(category) };
            (n > 0).then_some((category, n))
        })
        .collect();
    if done.is_empty() && unlinked == 0 {
        return Err(RedactError::NothingToApply);
    }
    unshare_unmarked(doc, &kept_before, &mut craft_pdf::cos::ImageBudget::new(doc))?;
    doc.require_full_save_with_new_id();
    Ok(done)
}

fn flatten_forms(doc: &mut Document, root: ObjRef) -> Result<(), RedactError> {
    baya_pdf_forms::redraw_fields(doc, |doc, field| {
        field.widgets.iter().any(|widget| !doc.get(widget.obj).as_dict().is_some_and(|dict| dict.contains(b"AP")))
    })?;
    let pages = (0..baya_pdf_model::pages(doc).len()).collect::<Vec<_>>();
    baya_pdf_edit::flatten(doc, &pages, false, true)?;
    doc.update_dict(root, |dict| {
        dict.remove(b"AcroForm");
    })?;
    Ok(())
}

fn clean_catalog(doc: &mut Document, root: ObjRef, included: &HashSet<Hidden>, retained: &HashSet<ObjRef>) -> Result<Dict, RedactError> {
    let mut catalog = doc.get(root).as_dict().cloned().unwrap_or_default();
    let actions = included.contains(&Hidden::LinksActionsScripts);
    let attachments = included.contains(&Hidden::Attachments);
    if included.contains(&Hidden::Metadata) {
        doc.trailer_mut().remove(b"Info");
    }
    if (actions || attachments)
        && let Some(mut names) = sub(doc, &catalog, b"Names")
    {
        if actions {
            names.remove(b"JavaScript");
        }
        if attachments {
            names.remove(b"EmbeddedFiles");
        }
        catalog.set(b"Names".to_vec(), Object::Dict(names));
    }
    if included.contains(&Hidden::Bookmarks) {
        catalog.remove(b"Outlines");
        if catalog.name(b"PageMode") == Some(b"UseOutlines") {
            catalog.remove(b"PageMode");
        }
    } else if actions {
        strip_outline_actions(doc, &mut catalog)?;
    }
    if actions {
        if catalog.get(b"OpenAction").is_some_and(|value| crate::read_value(doc, value, |value| value.as_dict().is_some())) {
            catalog.remove(b"OpenAction");
        }
        strip_field_actions(doc, &mut catalog)?;
    }
    if included.contains(&Hidden::FormFields) {
        catalog.remove(b"AcroForm");
    }
    if included.contains(&Hidden::HiddenLayers) {
        let off = hidden_layers(doc);
        if !off.is_empty() {
            let doomed: HashSet<_> = off.into_iter().filter(|reference| !retained.contains(reference)).collect();
            clean_layer_configurations(doc, &mut catalog, &doomed)?;
        }
    }
    if included.contains(&Hidden::PrivateData) {
        for page in page_thumbnails(doc) {
            doc.update_dict(page, |dict| {
                dict.remove(b"Thumb");
            })?;
        }
    }
    Ok(catalog)
}

fn clean_layer_configurations(doc: &mut Document, catalog: &mut Dict, doomed: &HashSet<ObjRef>) -> Result<(), RedactError> {
    let Some(mut layers) = sub(doc, catalog, b"OCProperties") else { return Ok(()) };
    let mut cleaner = LayerCleaner { doc, doomed, kept: std::collections::HashMap::new() };
    if let Some(objects) = layers.get(b"OCGs")
        && let Some(remaining) = crate::read_value(cleaner.doc, objects, |value| {
            value.as_array().map(|objects| objects.iter().filter(|object| cleaner.retained(object)).cloned().collect())
        })
    {
        layers.set(b"OCGs".to_vec(), Object::Array(remaining));
    }
    if let Some(default) = sub(cleaner.doc, &layers, b"D") {
        layers.set(b"D".to_vec(), Object::Dict(cleaner.config(default)?));
    }
    if let Some(configs) = layers.get(b"Configs").and_then(|value| crate::read_value(cleaner.doc, value, |value| value.as_array().cloned())) {
        let mut kept = Vec::with_capacity(configs.len());
        for config in configs {
            let retained =
                cleaner.once(&config, |run, config| config.as_dict().map(|dict| run.config(dict.clone()).map(Object::Dict)).transpose())?;
            kept.extend(retained);
        }
        layers.set(b"Configs".to_vec(), Object::Array(kept));
    }
    catalog.set(b"OCProperties".to_vec(), Object::Dict(layers));
    Ok(())
}

/// Sanitize Document: remove every category of hidden information.
pub fn sanitize(doc: &mut Document) -> Result<Vec<(Hidden, usize)>, RedactError> {
    match remove_hidden(doc, &HIDDEN) {
        // Nothing hidden is fine for Sanitize: the full rewrite still drops old revisions. The
        // rewrite is a new file either way, so it asks for a new identifier itself (when something
        // was removed, `remove_hidden` has already asked).
        Err(RedactError::NothingToApply) => {
            doc.require_full_save_with_new_id();
            Ok(Vec::new())
        }
        r => r,
    }
}
