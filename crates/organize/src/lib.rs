//! baya-pdf-organize — page and document-structure edits (L4).
//!
//! Every operation mutates a `craft_pdf::cos::Document` (copy-on-write), so callers snapshot the
//! document before an edit for undo. Operations never drop data they do not understand.
//!
//! Page-tree strategy: before restructuring, inheritable page attributes (`Resources`,
//! `MediaBox`, `CropBox`, `Rotate` — ISO 32000-2 §7.7.3.4) are copied onto each page, then the
//! tree is rebuilt as a single flat `/Pages` node. Intermediate nodes become unreachable (a full
//! save drops them; an incremental save leaves them untouched). Flat trees are valid for any
//! page count and are what most producers write for small documents.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, XrefEntry};
use std::collections::{HashMap, HashSet};

mod attachments;
mod boxes;
mod comments;
mod dedupe;
mod import;
mod labels;
mod outline;
mod outline_io;
mod pdfx;
mod prune;
mod separation;
mod templates;
mod transition;
pub mod view;
mod xmp;

pub use attachments::{add_attachment, attachment_keys, delete_attachment, mime_for_name, set_attachment_description};
pub use boxes::{BoxSpec, PageBox, defined_page_boxes, page_boxes, set_page_box};
pub use comments::import_comments;
pub use dedupe::dedupe_resources;
pub use import::{
    CombineGroup, CombineOutcome, Combiner, FieldConflicts, ImportOutcome, Run, SplitBy, combine, combine_field_conflicts, combine_grouped,
    combine_grouped_with, combine_ordered_groups, combine_selected, combine_selected_with, combine_with, extract_pages, field_name_conflicts,
    import_pages, import_pages_with, import_value, insert_file_pages, page_as_form, reachable, split, split_ranges,
};
pub use labels::{LabelRange, LabelStyle, PageLabels, number_pages, page_label_ranges, page_labels, set_page_label_ranges};
pub use outline::{
    Bookmark, BookmarkPage, OutlineEntry, OutlineError, add_bookmark, add_bookmark_at, add_bookmark_tree, bookmark_page, bookmarks, delete_bookmark,
    move_bookmark, rename_bookmark, set_bookmark_color, set_bookmark_open, set_bookmark_page, set_bookmark_style, top_level_bookmarks,
};
pub use outline_io::{MAX_IMPORT_BOOKMARKS, OutlineNode, OutlineTree, import_outline, outline_tree, unmapped, view_arity};
pub use templates::{Template, set_template_hidden, spawn_template, templates};
pub use transition::{TRANSITION_DIRECTIONS, TRANSITION_STYLES, Transition, TransitionSpec, set_transition};
pub use view::{InitialView, displays_doc_title, initial_view, set_initial_view};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum OrganizeError {
    #[error("the document has no page tree")]
    NoPageTree,
    /// Holds the 0-based index; the message names the 1-based page a user counts (#1550).
    #[error("page {} does not exist", .0.saturating_add(1))]
    NoSuchPage(usize),
    #[error("a document must keep at least one page")]
    WouldRemoveAllPages,
    #[error("{0}")]
    InvalidBox(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Cos(#[from] craft_pdf::cos::CosError),
}

const INHERITABLE: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

/// A leaf page in document order.
#[derive(Clone, Debug, PartialEq)]
pub struct PageRef {
    pub obj: ObjRef,
}

fn pages_root(doc: &Document) -> Result<ObjRef, OrganizeError> {
    let root = doc.root().map(|reference| doc.get(reference));
    let page_tree = root.as_deref().and_then(Object::as_dict).and_then(|catalog| catalog.reference(b"Pages"));
    page_tree.ok_or(OrganizeError::NoPageTree)
}

/// A branch supplies inherited attributes and a cursor into its child array.
struct PageBranch {
    node: std::sync::Arc<Object>,
    children: std::sync::Arc<Object>,
    next: usize,
    owners: [Option<usize>; INHERITABLE.len()],
}

/// Visits leaves in tree order while holding one cursor per open branch.
struct PageWalk<'a> {
    doc: &'a Document,
    seen: HashSet<ObjRef>,
    pending: Vec<PageBranch>,
    candidate: Option<ObjRef>,
    leaf: Option<std::sync::Arc<Object>>,
}

impl<'a> PageWalk<'a> {
    fn new(doc: &'a Document, root: ObjRef) -> Self {
        Self { doc, seen: HashSet::new(), pending: Vec::new(), candidate: Some(root), leaf: None }
    }

    fn next_values(&mut self) -> Option<(ObjRef, [Option<&Object>; INHERITABLE.len()])> {
        while self.seen.len() < 1_000_000 {
            let reference = match self.candidate.take() {
                Some(root) => root,
                None => {
                    let branch = self.pending.last_mut()?;
                    let Some(child) = branch.children.as_array().and_then(|kids| kids.get(branch.next)) else {
                        self.pending.pop();
                        continue;
                    };
                    branch.next += 1;
                    let Some(child) = child.as_ref() else { continue };
                    child
                }
            };
            if !self.seen.insert(reference) {
                continue;
            }
            let node = self.doc.get(reference);
            let Some(dict) = node.as_dict() else { continue };
            let mut owners = self.pending.last().map_or([None; INHERITABLE.len()], |parent| parent.owners);
            let kind = dict.name(b"Type");
            if kind == Some(b"Pages") || (kind != Some(b"Page") && dict.contains(b"Kids")) {
                if let Some(kids) = dict.get(b"Kids") {
                    let depth = self.pending.len();
                    for (key, owner) in INHERITABLE.into_iter().zip(&mut owners) {
                        if dict.contains(key) {
                            *owner = Some(depth);
                        }
                    }
                    let children = self.doc.resolve(kids);
                    self.pending.push(PageBranch { node, children, next: 0, owners });
                }
                continue;
            }
            self.leaf = Some(node);
            let dict = self.leaf.as_ref()?.as_dict()?;
            let values = std::array::from_fn(|i| {
                let key = INHERITABLE[i];
                dict.get(key).or_else(|| self.pending[owners[i]?].node.as_dict()?.get(key))
            });
            return Some((reference, values));
        }
        None
    }
}

impl Iterator for PageWalk<'_> {
    type Item = (ObjRef, Dict);

    fn next(&mut self) -> Option<Self::Item> {
        let (reference, values) = self.next_values()?;
        let mut inherited = Dict::new();
        for (key, value) in INHERITABLE.into_iter().zip(values) {
            if let Some(value) = value {
                inherited.set(key.to_vec(), value.clone());
            }
        }
        Some((reference, inherited))
    }
}

fn visit_pages<T>(
    doc: &Document,
    mut visit: impl FnMut(ObjRef, [Option<&Object>; INHERITABLE.len()]) -> std::ops::ControlFlow<T>,
) -> Result<Option<T>, OrganizeError> {
    let mut pages = PageWalk::new(doc, pages_root(doc)?);
    while let Some((reference, values)) = pages.next_values() {
        if let std::ops::ControlFlow::Break(result) = visit(reference, values) {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

fn walk(doc: &Document) -> Result<Vec<(ObjRef, Dict)>, OrganizeError> {
    Ok(PageWalk::new(doc, pages_root(doc)?).collect())
}

/// Leaf pages in document order.
pub fn pages(doc: &Document) -> Result<Vec<PageRef>, OrganizeError> {
    let mut result = Vec::new();
    visit_pages::<()>(doc, |obj, _| {
        result.push(PageRef { obj });
        std::ops::ControlFlow::Continue(())
    })?;
    Ok(result)
}

/// Effective inherited page rotation, clockwise in degrees.
pub fn page_rotation(doc: &Document, index: usize) -> Result<i64, OrganizeError> {
    let mut remaining = index;
    visit_pages(doc, |_, [_, _, _, rotation]| {
        if remaining == 0 {
            return std::ops::ControlFlow::Break(rotation_value(doc, rotation));
        }
        remaining -= 1;
        std::ops::ControlFlow::Continue(())
    })?
    .ok_or(OrganizeError::NoSuchPage(index))
}

/// Effective inherited rotation of every leaf page, clockwise in degrees, from one walk of the
/// page tree (what [`page_rotation`] gives per page).
pub fn page_rotations(doc: &Document) -> Result<Vec<i64>, OrganizeError> {
    let mut result = Vec::new();
    visit_pages::<()>(doc, |_, [_, _, _, rotation]| {
        result.push(rotation_value(doc, rotation));
        std::ops::ControlFlow::Continue(())
    })?;
    Ok(result)
}

pub fn page_count(doc: &Document) -> Result<usize, OrganizeError> {
    let mut count = 0;
    visit_pages::<()>(doc, |_, _| {
        count += 1;
        std::ops::ControlFlow::Continue(())
    })?;
    Ok(count)
}

fn rotation_value(doc: &Document, rotation: Option<&Object>) -> i64 {
    rotation.and_then(|value| doc.resolve(value).as_int()).unwrap_or(0).rem_euclid(360)
}

/// Rebuild the page tree as one flat node with `order` as its kids (attributes pushed down).
fn rebuild(doc: &mut Document, order: &[(ObjRef, Dict)]) -> Result<(), OrganizeError> {
    let root = pages_root(doc)?;
    for (page, inherited) in order {
        let source = doc.get(*page);
        let Some(dict) = source.as_dict() else {
            // update_dict returns the usual COS type or missing-object error for this leaf.
            doc.update_dict(*page, |_| ())?;
            continue;
        };
        let needed = INHERITABLE.into_iter().filter(|key| !dict.contains(key)).filter_map(|key| Some((key, inherited.get(key)?)));
        let same_parent = dict.reference(b"Parent") == Some(root);
        if same_parent && needed.clone().next().is_none() {
            continue;
        }
        doc.update_dict(*page, |dict| {
            for (key, value) in needed {
                dict.set(key.to_vec(), value.clone());
            }
            if !same_parent {
                dict.set(b"Parent".to_vec(), Object::Ref(root));
            }
        })?;
    }
    let children = order.iter().map(|(ref_id, _)| Object::Ref(*ref_id)).collect();
    doc.update_dict(root, |dict| {
        for (key, value) in
            [(b"Type".as_slice(), Object::name("Pages")), (b"Kids", Object::Array(children)), (b"Count", Object::Int(order.len() as i64))]
        {
            if dict.get(key) != Some(&value) {
                dict.set(key.to_vec(), value);
            }
        }
        for key in INHERITABLE.into_iter().chain([b"Parent".as_slice()]) {
            dict.remove(key);
        }
    })?;
    Ok(())
}

/// Gather the document's `/Type /Page` objects into a new page tree when the catalog leads to no
/// page (its `/Pages` is missing or points at a lost object). Readers then find the pages by
/// scanning the file, in file order, and edits must address those same pages. Returns how many
/// pages were gathered; 0 leaves the document unchanged.
pub fn recover_page_tree(doc: &mut Document) -> Result<usize, OrganizeError> {
    if visit_pages(doc, |_, _| std::ops::ControlFlow::Break(())).is_ok_and(|first| first.is_some()) {
        return Ok(0);
    }
    let catalog = doc.root().ok_or(OrganizeError::NoPageTree)?;
    let mut container_offsets = HashMap::new();
    let mut positions = Vec::new();
    for (reference, object) in doc.scan_objects() {
        if !object.as_dict().is_some_and(|dict| dict.name(b"Type") == Some(b"Page")) {
            continue;
        }
        let (offset, index) = match doc.xref_entry(reference.num) {
            Some(XrefEntry::InFile { offset, .. }) => (offset, 0),
            Some(XrefEntry::InStream { stream, index }) => {
                let origin = container_offsets.entry(stream).or_insert_with(|| match doc.xref_entry(stream) {
                    Some(XrefEntry::InFile { offset, .. }) => offset,
                    _ => u64::MAX,
                });
                (*origin, index)
            }
            _ => (u64::MAX, 0),
        };
        positions.push((offset, index, reference));
    }
    if positions.is_empty() {
        return Ok(0);
    }
    positions.sort_unstable();
    let order: Vec<_> = positions.into_iter().map(|(_, _, page)| (page, Dict::new())).collect();
    let root = doc.add(Dict::new());
    doc.update_dict(catalog, |catalog| catalog.set(b"Pages".to_vec(), Object::Ref(root)))?;
    rebuild(doc, &order)?;
    Ok(order.len())
}

fn check(indices: &[usize], n: usize) -> Result<(), OrganizeError> {
    for &index in indices {
        if index >= n {
            return Err(if n == 0 {
                OrganizeError::Invalid("the document's page tree lists no pages: the file is damaged".into())
            } else {
                OrganizeError::NoSuchPage(index)
            });
        }
    }
    Ok(())
}

/// Rotate pages by a multiple of 90° (positive = clockwise), adjusting `/Rotate` (§7.7.3.3).
pub fn rotate_pages(doc: &mut Document, indices: &[usize], degrees: i64) -> Result<(), OrganizeError> {
    if degrees % 90 != 0 {
        return Err(OrganizeError::Invalid("rotation must be a multiple of 90 degrees".into()));
    }
    let mut pages = Vec::new();
    visit_pages::<()>(doc, |page, [_, _, _, rotate]| {
        pages.push((page, rotate.cloned()));
        std::ops::ControlFlow::Continue(())
    })?;
    check(indices, pages.len())?;
    let delta = degrees.rem_euclid(360);
    for &index in indices {
        let (page, inherited) = &pages[index];
        let object = doc.get(*page);
        let current = object.as_dict().and_then(|dict| dict.get(b"Rotate")).or(inherited.as_ref());
        let rotation = (rotation_value(doc, current) + delta) % 360;
        doc.update_dict(*page, |dict| dict.set(b"Rotate".to_vec(), Object::Int(rotation)))?;
    }
    Ok(())
}

/// Delete pages. Refuses to delete every page.
///
/// # Errors
///
/// This operation is not transactional: an error can leave `doc` partially modified. Callers
/// that need atomic edits (including replacement) must use a working clone and keep it only on
/// success; discard the working clone on error. The engine does this for its history boundary.
pub fn delete_pages(doc: &mut Document, indices: &[usize]) -> Result<(), OrganizeError> {
    let all = walk(doc)?;
    check(indices, all.len())?;
    let mut selected = vec![false; all.len()];
    for &index in indices {
        selected[index] = true;
    }
    let mut retained = Vec::with_capacity(all.len().saturating_sub(indices.len()));
    let mut removed = Vec::new();
    for (marked, entry) in selected.into_iter().zip(all) {
        if marked {
            removed.push(entry.0);
        } else {
            retained.push(entry);
        }
    }
    if retained.is_empty() {
        return Err(OrganizeError::WouldRemoveAllPages);
    }

    rebuild(doc, &retained)?;
    labels::drop_deleted_pages(doc, indices)?;
    let mut widgets = Vec::new();
    for &page in &removed {
        let object = doc.get(page);
        let Some(annotations) = object.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| doc.resolve(value)) else { continue };
        widgets.extend(
            annotations
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Object::as_ref)
                .filter(|&widget| doc.get(widget).as_dict().is_some_and(|dict| dict.name(b"Subtype") == Some(b"Widget"))),
        );
    }
    drop_widgets(doc, widgets)?;
    drop_destinations_to(doc, &removed, &retained)?;
    let page_refs: Vec<_> = retained.into_iter().map(|entry| entry.0).collect();
    separation::drop_deleted_plates(doc, &page_refs, &removed)?;
    for page in removed {
        doc.free(page);
    }
    Ok(())
}

/// Bookmarks, and links on the `keep` pages, that go to one of the `gone` pages lose that
/// destination (/Dest, or a GoTo /A), rather than pointing at nothing; so does the catalog's /OpenAction.
/// A bookmark left with no destination and no surviving children is removed from the outline; one
/// with surviving children stays as a heading for them.
fn drop_destinations_to(doc: &mut Document, gone: &[ObjRef], keep: &[(ObjRef, Dict)]) -> Result<(), OrganizeError> {
    let deleted = gone.iter().copied().collect();
    let removed_names = drop_named_destinations(doc, &deleted)?;
    let is_deleted = |value: &Object| {
        let object = doc.resolve(value);
        match object.as_ref() {
            Object::Name(name) => removed_names.contains(name),
            Object::String(name) => removed_names.contains(&name.bytes),
            _ => goes_to(doc, &object, &deleted),
        }
    };
    let mut stripped = HashSet::new();
    let mut edits = Vec::new();
    let mut visited = HashSet::new();
    let mut inspect = |holder, dict: &Dict, outline| {
        if !visited.insert(holder) {
            return;
        }
        let dest = dict.get(b"Dest").is_some_and(is_deleted);
        let action = dict.get(b"A").map(|entry| doc.resolve(entry));
        let goto = action
            .as_deref()
            .and_then(Object::as_dict)
            .is_some_and(|action| action.name(b"S") == Some(b"GoTo") && action.get(b"D").is_some_and(is_deleted));
        if dest || goto {
            edits.push((holder, dest, goto));
            if outline {
                stripped.insert(holder);
            }
        }
    };

    for bookmark in outline::items(doc) {
        let object = doc.get(bookmark);
        if let Some(dict) = object.as_dict() {
            inspect(bookmark, dict, true);
        }
    }
    for &(page, _) in keep {
        let object = doc.get(page);
        let annotations = object.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| doc.resolve(value));
        for link in annotations.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref) {
            let object = doc.get(link);
            if let Some(dict) = object.as_dict().filter(|dict| dict.name(b"Subtype") == Some(b"Link")) {
                inspect(link, dict, false);
            }
        }
    }

    let opening = doc.root().filter(|&reference| {
        let catalog = doc.get(reference);
        let action = catalog.as_dict().and_then(|dict| dict.get(b"OpenAction")).map(|value| doc.resolve(value));
        match action.as_deref() {
            Some(Object::Dict(dict)) => dict.name(b"S") == Some(b"GoTo") && dict.get(b"D").is_some_and(is_deleted),
            Some(dest) => is_deleted(dest),
            None => false,
        }
    });
    for (holder, dest, action) in edits {
        doc.update_dict(holder, |dict| {
            for (delete, key) in [(dest, b"Dest".as_slice()), (action, b"A")] {
                if delete {
                    dict.remove(key);
                }
            }
        })?;
    }
    if let Some(root) = opening {
        if visited.contains(&root) && outline::items(doc).contains(&root) {
            stripped.insert(root);
        }
        doc.update_dict(root, |catalog| {
            catalog.remove(b"OpenAction");
        })?;
    }
    prune_emptied(doc, &stripped)
}

/// Unlink the outline items left empty once `stripped` lost their destinations: an item goes when
/// it has no destination and all its children go, and it either was stripped or has children.
fn prune_emptied(doc: &mut Document, stripped: &HashSet<ObjRef>) -> Result<(), OrganizeError> {
    if stripped.is_empty() {
        return Ok(());
    }
    let mut removed = HashSet::new();
    for (item, children) in outline::tree(doc).into_iter().skip(1).rev() {
        if (stripped.contains(&item) || !children.is_empty())
            && children.iter().all(|child| removed.contains(child))
            && doc.get(item).as_dict().is_some_and(|dict| !dict.contains(b"Dest") && !dict.contains(b"A"))
        {
            removed.insert(item);
        }
    }
    outline::unlink_items(doc, &removed)?;
    Ok(())
}

/// True when a destination (an array, or a dictionary whose /D is one) opens one of the `gone` pages.
fn goes_to(doc: &Document, dest: &Object, gone: &HashSet<ObjRef>) -> bool {
    let root = doc.resolve(dest);
    let nested;
    let stored = if let Some(dict) = root.as_dict() {
        let Some(destination) = dict.get(b"D") else { return false };
        nested = doc.resolve(destination);
        nested.as_ref()
    } else {
        root.as_ref()
    };
    match stored.as_array().and_then(|entries| entries.first()) {
        Some(Object::Ref(page)) => gone.contains(page),
        _ => false,
    }
}

/// Remove the named destinations (the catalog's /Names /Dests tree and the legacy /Dests
/// dictionary) that open one of the `gone` pages. Returns the removed names, so that the links
/// using them can lose their destination too. Names of surviving pages are left alone.
fn drop_named_destinations(doc: &mut Document, gone: &HashSet<ObjRef>) -> Result<HashSet<Vec<u8>>, OrganizeError> {
    let mut removed = HashSet::new();
    let Some(root) = doc.root() else { return Ok(removed) };
    let catalog = doc.get(root);
    let Some(catalog) = catalog.as_dict() else { return Ok(removed) };
    let names = [b"Dests".as_slice(), b"Names"];
    for slot in names {
        let Some(entry) = catalog.get(slot) else { continue };
        let indirect = entry.as_ref();
        let stored = indirect.map(|reference| doc.get(reference));
        let dict = match stored.as_deref().unwrap_or(entry) {
            Object::Dict(dict) => dict,
            Object::Stream(stream) if indirect.is_some() => &stream.dict,
            _ => continue,
        };
        let changed = if slot == b"Dests" {
            let mut output = dict.clone();
            prune_legacy(doc, &mut output, gone, &mut removed).then_some(output)
        } else if let Some(tree) = dict.get(b"Dests") {
            prune_tree_slot(doc, tree, gone, &mut removed)?.map(|output| {
                let mut names = dict.clone();
                names.set(b"Dests".to_vec(), Object::Dict(output));
                names
            })
        } else {
            None
        };
        if let Some(output) = changed {
            if let Some(owner) = indirect {
                doc.update_dict(owner, |dict| *dict = output)?;
            } else {
                doc.update_dict(root, |catalog| catalog.set(slot.to_vec(), Object::Dict(output)))?;
            }
        }
    }
    Ok(removed)
}

/// Drop the entries of a legacy /Dests dictionary that go to a `gone` page. True when any went.
fn prune_legacy(doc: &Document, dests: &mut Dict, gone: &HashSet<ObjRef>, dead: &mut HashSet<Vec<u8>>) -> bool {
    let mut retained = Dict::new();
    for (key, value) in dests.iter() {
        if goes_to(doc, value, gone) {
            dead.insert(key.clone());
        } else {
            retained.set(key.clone(), value.clone());
        }
    }
    if retained.len() == dests.len() {
        return false;
    }
    *dests = retained;
    true
}

/// Prune a name tree held in `slot` (a reference, or a dictionary written inline). A reference is
/// updated in place and yields `None`; an inline dictionary that changed is handed back.
fn prune_tree_slot(doc: &mut Document, slot: &Object, gone: &HashSet<ObjRef>, dead: &mut HashSet<Vec<u8>>) -> Result<Option<Dict>, OrganizeError> {
    let mut stack = Vec::new();
    let mut seen = HashSet::new();
    let inline = match slot {
        Object::Ref(r) => {
            seen.insert(*r);
            stack.push(*r);
            None
        }
        Object::Dict(d) => {
            let mut node = d.clone();
            prune_tree_node(doc, &mut node, gone, dead, &mut stack, &mut seen).then_some(node)
        }
        _ => None,
    };
    // Name trees consist of shallow indirect nodes: graph depth must not become call-stack
    // depth. Visit each indirect node once, even when cyclic or shared. Unlike the depth-limited
    // outline::name_tree lookup, deletion must inspect every reachable node to remove references
    // to freed pages. Both walks use seen sets to stop cycles.
    while let Some(r) = stack.pop() {
        let Some(mut node) = doc.get(r).as_dict().cloned() else { continue };
        if prune_tree_node(doc, &mut node, gone, dead, &mut stack, &mut seen) {
            doc.update_dict(r, |d| *d = node)?;
        }
    }
    Ok(inline)
}

/// Drop the /Names pairs going to a `gone` page, and queue /Kids for the iterative walk.
/// True when `node` itself changed; child nodes are written back by the caller.
fn prune_tree_node(
    doc: &Document,
    node: &mut Dict,
    gone: &HashSet<ObjRef>,
    dead: &mut HashSet<Vec<u8>>,
    stack: &mut Vec<ObjRef>,
    seen: &mut HashSet<ObjRef>,
) -> bool {
    let mut changed = false;
    if let Some(names) = node.get(b"Names").map(|n| doc.resolve(n))
        && let Some(pairs) = names.as_array()
    {
        let mut kept = Vec::with_capacity(pairs.len());
        for pair in pairs.chunks(2) {
            match pair {
                [key, value] if goes_to(doc, value, gone) => {
                    if let Some(s) = doc.resolve(key).as_string() {
                        dead.insert(s.bytes.clone());
                    }
                }
                _ => kept.extend_from_slice(pair),
            }
        }
        if kept.len() != pairs.len() {
            node.set(b"Names".to_vec(), Object::Array(kept));
            changed = true;
        }
    }
    if let Some(children) = node.get(b"Kids").map(|k| doc.resolve(k))
        && let Some(kids) = children.as_array()
    {
        for kid in kids.iter().rev() {
            if let Some(r) = kid.as_ref()
                && seen.insert(r)
            {
                stack.push(r);
            }
        }
    }
    changed
}

/// Take widgets out of the form: out of their field's /Kids, or out of /AcroForm /Fields when
/// they are fields themselves. A field left without kids goes too.
fn drop_widgets(doc: &mut Document, mut widgets: Vec<ObjRef>) -> Result<(), OrganizeError> {
    fn without(doc: &Document, value: Option<&Object>, gone: &HashSet<ObjRef>) -> Option<Vec<Object>> {
        let resolved = doc.resolve(value?);
        let list = resolved.as_array()?;
        let present = |entry: &&Object| entry.as_ref().is_none_or(|r| !gone.contains(&r));
        let first = list.iter().position(|entry| !present(&entry))?;
        let mut retained = list[..first].to_vec();
        retained.extend(list[first + 1..].iter().filter(present).cloned());
        Some(retained)
    }

    let mut top_level = HashSet::new();
    let mut by_parent: HashMap<ObjRef, HashSet<ObjRef>> = HashMap::new();
    while !widgets.is_empty() {
        for widget in widgets.drain(..) {
            match doc.get(widget).as_dict().and_then(|dict| dict.reference(b"Parent")) {
                Some(parent) => {
                    by_parent.entry(parent).or_default().insert(widget);
                }
                None => {
                    top_level.insert(widget);
                }
            }
        }
        for (parent, removed) in by_parent.drain() {
            let field = doc.get(parent);
            if let Some(children) = without(doc, field.as_dict().and_then(|dict| dict.get(b"Kids")), &removed) {
                if children.is_empty() {
                    widgets.push(parent);
                }
                doc.update_dict(parent, |dict| dict.set(b"Kids".to_vec(), Object::Array(children)))?;
            }
        }
    }
    if top_level.is_empty() {
        return Ok(());
    }
    let Some(root) = doc.root() else { return Ok(()) };
    let catalog = doc.get(root);
    let Some(stored) = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm")) else { return Ok(()) };
    let form = match stored {
        Object::Ref(reference) => doc.get(*reference),
        Object::Dict(_) => doc.resolve(stored),
        _ => return Ok(()),
    };
    if let Some(dict) = form.as_dict()
        && let Some(fields) = without(doc, dict.get(b"Fields"), &top_level)
    {
        match stored {
            Object::Ref(reference) => doc.update_dict(*reference, |form| form.set(b"Fields".to_vec(), Object::Array(fields)))?,
            _ => {
                let mut form = dict.clone();
                form.set(b"Fields".to_vec(), Object::Array(fields));
                doc.update_dict(root, |catalog| catalog.set(b"AcroForm".to_vec(), Object::Dict(form)))?;
            }
        }
    }
    Ok(())
}

/// Move the pages at `indices` (kept in their relative order) so they start at position `to`
/// in the resulting document.
pub fn move_pages(doc: &mut Document, indices: &[usize], to: usize) -> Result<(), OrganizeError> {
    let all = walk(doc)?;
    check(indices, all.len())?;
    let selected: HashSet<usize> = indices.iter().copied().collect();
    let mut moving = Vec::with_capacity(selected.len());
    let mut rest = Vec::with_capacity(all.len());
    for (index, page) in all.into_iter().enumerate() {
        if selected.contains(&index) {
            moving.push(page);
        } else {
            rest.push(page);
        }
    }
    let at = to.min(rest.len());
    rest.splice(at..at, moving);
    rebuild(doc, &rest)
}

/// Reverse the order of the pages at `indices` among the positions they occupy; every other
/// page stays where it is. Fewer than two distinct pages is refused, since nothing would change.
pub fn reverse_pages(doc: &mut Document, indices: &[usize]) -> Result<(), OrganizeError> {
    let mut all = walk(doc)?;
    check(indices, all.len())?;
    let mut slots = indices.to_vec();
    slots.sort_unstable();
    slots.dedup();
    if slots.len() < 2 {
        return Err(OrganizeError::Invalid("reversing needs at least two pages".into()));
    }
    for (&left, &right) in slots.iter().zip(slots.iter().rev()).take(slots.len() / 2) {
        all.swap(left, right);
    }
    rebuild(doc, &all)
}

/// Duplicate pages: copies of `indices` (in order) are inserted at `at` in the page order
/// (clamped to the document's end), or after the last of them when `at` is `None`, sharing
/// fonts and images with the originals.
pub fn duplicate_pages(doc: &mut Document, indices: &[usize], at: Option<usize>) -> Result<(), OrganizeError> {
    let count = page_count(doc)?;
    check(indices, count)?;
    let selected: std::collections::BTreeSet<_> = indices.iter().copied().collect();
    let Some(&last) = selected.last() else { return Ok(()) };
    let order: Vec<_> = selected.into_iter().collect();
    let source = doc.clone();
    import_pages(doc, &source, &order, at.unwrap_or(last + 1)).map(|_| ())
}

/// Replace Pages: the content of `targets` (in order) is replaced by that of `src_pages` of
/// `src`. As in Acrobat, only what the page shows changes (contents, resources and page boxes);
/// the original pages' links, comments, form widgets and the bookmarks pointing at them stay.
pub fn replace_pages(doc: &mut Document, targets: &[usize], src: &Document, src_pages: &[usize]) -> Result<(), OrganizeError> {
    let n = page_count(doc)?;
    check(targets, n)?;
    if targets.len() != src_pages.len() || targets.is_empty() {
        return Err(OrganizeError::Invalid(format!("{} pages can't replace {}", src_pages.len(), targets.len())));
    }
    let imported = import_pages(doc, src, src_pages, n)?;
    let all = pages(doc)?;
    const SHOWN: [&[u8]; 8] = [b"Contents", b"Resources", b"MediaBox", b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox", b"Rotate"];
    for (t, new) in targets.iter().zip(&imported) {
        // Import has already written the effective attributes on the new leaf.
        let source = doc.get(*new);
        let target = all[*t].obj;
        doc.update_dict(target, |d| {
            for k in SHOWN {
                match source.as_dict().and_then(|dict| dict.get(k)) {
                    Some(v) => d.set(k.to_vec(), v.clone()),
                    None => {
                        d.remove(k);
                    }
                }
            }
        })?;
    }
    // Drop the temporary copies (always the last pages now).
    delete_pages(doc, &(n..n + imported.len()).collect::<Vec<_>>())
}

/// Insert a blank page of `width × height` points at position `at` (0 = before the first page).
pub fn insert_blank_page(doc: &mut Document, at: usize, width: f64, height: f64) -> Result<ObjRef, OrganizeError> {
    let mut order = walk(doc)?;
    let parent = pages_root(doc)?;
    let dimensions = Object::Array(vec![Object::Int(0), Object::Int(0), Object::Real(width), Object::Real(height)]);
    let mut leaf = Dict::new();
    for (key, value) in [
        (b"Type".as_slice(), Object::name("Page")),
        (b"Parent", Object::Ref(parent)),
        (b"MediaBox", dimensions),
        (b"Resources", Object::Dict(Dict::new())),
    ] {
        leaf.set(key.to_vec(), value);
    }
    let page = doc.add(leaf);
    order.insert(at.min(order.len()), (page, Dict::new()));
    rebuild(doc, &order)?;
    Ok(page)
}

/// Document information keys editable in Document Properties ▸ Description.
pub const INFO_KEYS: [&str; 4] = ["Title", "Author", "Subject", "Keywords"];

/// The document-information entries the spec names (ISO 32000-2 table 349). Any other key in
/// `/Info` is a custom property (Document Properties ▸ Custom).
pub const STANDARD_INFO_KEYS: [&str; 9] = ["Title", "Author", "Subject", "Keywords", "Creator", "Producer", "CreationDate", "ModDate", "Trapped"];

/// Longest custom property name accepted, in bytes: the name length every reader is asked to
/// accept (§7.3.5, Annex C).
pub const MAX_CUSTOM_KEY_LEN: usize = 127;

/// The custom document properties: every `/Info` entry whose key the spec does not name and whose
/// value is text, in the dictionary's order, as (name, text), the text without NUL or whitespace
/// padding and entries that are only padding left out. At most 256 are listed.
pub fn custom_info(doc: &Document) -> Vec<(String, String)> {
    let Some(info) = document_info(doc) else { return Vec::new() };
    let Some(d) = info.as_dict() else { return Vec::new() };
    d.iter()
        .filter(|(k, _)| !STANDARD_INFO_KEYS.iter().any(|s| s.as_bytes() == k.as_slice()))
        .filter_map(|(k, v)| {
            // Padding (\0s and whitespace, in any mix) is not part of the value, and a value that
            // is only padding is no property. Filtered before the cap, so blank entries can't
            // crowd real ones out.
            let text = doc.resolve(v).as_string()?.to_text();
            let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            (!text.is_empty()).then(|| (String::from_utf8_lossy(k).into_owned(), text.to_owned()))
        })
        .take(256)
        .collect()
}

/// Whether `name` may be a custom property's key: not one the spec names (those are the
/// Description fields), not empty, at most [`MAX_CUSTOM_KEY_LEN`] bytes, and without the
/// characters a name cannot carry unescaped (whitespace, the delimiters `()<>[]{}/%` and `#`),
/// so every reader shows the same name. Acrobat refuses the standard and empty names too.
pub fn check_custom_key(name: &str) -> Result<(), OrganizeError> {
    let reason = match name {
        "" => Some("a custom property needs a name".to_owned()),
        standard if STANDARD_INFO_KEYS.contains(&standard) => Some(format!("{standard} is a standard document property, not a custom one")),
        long if long.len() > MAX_CUSTOM_KEY_LEN => Some(format!("a custom property name is at most {MAX_CUSTOM_KEY_LEN} bytes")),
        other => other
            .chars()
            .find(|&character| {
                matches!(character, '(' | ')' | '<' | '>' | '[' | ']' | '{' | '}' | '/' | '%' | '#')
                    || character.is_whitespace()
                    || character.is_control()
            })
            .map(|character| format!("a custom property name can't contain {character:?}")),
    };
    reason.map_or(Ok(()), |reason| Err(OrganizeError::Invalid(reason)))
}

/// Read a document-information entry as text: `/Info`, else the XMP packet (Title, Author,
/// Subject, Keywords, Creator and Producer, see `xmp`).
pub fn info(doc: &Document, key: &str) -> Option<String> {
    let text = document_info(doc)
        .as_deref()
        .and_then(Object::as_dict)
        .and_then(|dict| dict.get(key.as_bytes()))
        .and_then(|object| doc.resolve(object).as_string().map(|value| value.to_text()));
    text.filter(|text| !text.trim_matches('\0').trim().is_empty()).or_else(|| xmp::info_value(doc, key))
}

/// Whether the document information has an entry `key`, of any type.
pub fn has_info(doc: &Document, key: &str) -> bool {
    document_info(doc).as_deref().and_then(Object::as_dict).is_some_and(|dict| dict.contains(key.as_bytes()))
}

fn document_info(doc: &Document) -> Option<std::sync::Arc<Object>> {
    doc.trailer().get(b"Info").map(|value| doc.resolve(value))
}

/// Set (or clear, with an empty value) a document-information entry.
///
/// Documents with XMP metadata also carry Title, Author, Subject, Keywords, Creator and Producer
/// in the XMP packet, and viewers that read XMP first show its value: the packet's property is
/// changed (or removed) to match, and a custom property is kept there as `pdfx:<key>` as Acrobat
/// keeps it (see `xmp`).
pub fn set_info(doc: &mut Document, key: &str, value: &str) -> Result<(), OrganizeError> {
    if !STANDARD_INFO_KEYS.contains(&key) {
        check_custom_key(key)?;
    }
    let value = value.trim();
    let entry = match value {
        "" => None,
        text => Some(Object::String(PdfString::text(text))),
    };
    if xmp::catalog_metadata(doc).is_none() {
        return set_info_entry(doc, key.as_bytes(), entry);
    }

    // Keep the Info dictionary and the packet in sync if the update can be committed.
    let mut updated = doc.clone();
    set_info_entry(&mut updated, key.as_bytes(), entry)?;
    xmp::sync_info(&mut updated, key, value)?;
    *doc = updated;
    Ok(())
}

/// Set (or remove, with `None`) a document-information entry of any type.
fn set_info_entry(doc: &mut Document, key: &[u8], entry: Option<Object>) -> Result<(), OrganizeError> {
    let change = |dict: &mut Dict| {
        if let Some(value) = entry {
            dict.set(key.to_vec(), value);
            true
        } else {
            dict.remove(key).is_some()
        }
    };
    let existing = doc.trailer().get(b"Info");
    if let Some(reference) = existing.and_then(Object::as_ref)
        && doc.get(reference).as_dict().is_some()
    {
        doc.update_dict(reference, |dict| {
            change(dict);
        })?;
    } else {
        let mut dict = match existing {
            Some(Object::Dict(dict)) => dict.clone(),
            _ => Dict::new(),
        };
        if change(&mut dict) {
            let reference = doc.add(dict);
            doc.trailer_mut().set(b"Info".to_vec(), Object::Ref(reference));
        }
    }
    Ok(())
}

/// A standard a document can declare it meets, for [`remove_standard_id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standard {
    PdfA,
    PdfX,
}

impl Standard {
    pub fn label(self) -> &'static str {
        match self {
            Standard::PdfA => "PDF/A",
            Standard::PdfX => "PDF/X",
        }
    }
}

/// Remove what identifies the document as meeting `standard`: the `pdfaid:` XMP properties of
/// ISO 19005, or ISO 15930's `GTS_PDFXVersion` and `GTS_PDFXConformance` in the document
/// information and as `pdfxid:` XMP properties, with the `pdfx:` copies that mirror those
/// information entries as custom properties (see `xmp`; a packet that binds `pdfx` to another
/// namespace keeps that namespace's properties). Output intents and other metadata stay. Refused,
/// changing nothing, when the document declares nothing of the kind: a `pdfx:` copy alone is not a
/// declaration.
pub fn remove_standard_id(doc: &mut Document, standard: Standard) -> Result<(), OrganizeError> {
    let (props, info_keys): (&[&str], &[&str]) = match standard {
        Standard::PdfA => (&["pdfaid:part", "pdfaid:conformance", "pdfaid:amd", "pdfaid:rev"], &[]),
        Standard::PdfX => (&["pdfxid:GTS_PDFXVersion", "pdfxid:GTS_PDFXConformance"], &["GTS_PDFXVersion", "GTS_PDFXConformance"]),
    };
    let declared: Vec<_> = info_keys.iter().copied().filter(|key| info(doc, key).is_some()).collect();
    let packet_changed = xmp::remove_identification(doc, props, info_keys, !declared.is_empty())?;
    if !packet_changed && declared.is_empty() {
        return Err(OrganizeError::Invalid(format!("the document doesn't declare {}", standard.label())));
    }
    for key in declared {
        set_info_entry(doc, key.as_bytes(), None)?;
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Steps taken on this thread by loops whose cost follows the input's shape, so a test can
    /// bound the work a hostile document causes without timing it.
    static WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count `n` steps of input-shaped work (see [`WORK`]).
#[cfg(test)]
fn work(n: usize) {
    WORK.with(|w| w.set(w.get().saturating_add(n)));
}

/// The steps counted on this thread since the last call.
#[cfg(test)]
fn take_work() -> usize {
    WORK.with(|w| w.replace(0))
}

#[cfg(test)]
mod tests;
