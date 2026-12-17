//! Copying pages between documents: the basis of Combine Files, Insert Pages from File,
//! Extract Pages and Split.
//!
//! A page is deep-copied with everything it references (content streams, resources, fonts,
//! images, annotations), renumbered into the destination. Objects shared between the copied
//! pages (a font used on every page) are copied once. The copy never follows `/Parent` from a
//! page, so the source page tree does not come along. It rewires what points *back* into the
//! document:
//! - an annotation's `/P` points at its new page;
//! - link and GoTo destinations that target a copied page point at the copy. Links to pages that
//!   were not copied are dropped, so they don't dangle;
//! - form-field widgets keep their field hierarchy, and the top-level fields are registered in the
//!   destination `/AcroForm`. When only some of a document's pages are copied, a field brings only
//!   the kids that lead to a widget on those pages: the rest of the form stays behind with its
//!   values;
//! - structure-tree links (`/StructParent(s)`) and article beads (`/B`) are removed, because the
//!   source structure tree is not copied;
//! - named destinations are resolved against the source's name tree and become explicit ones;
//! - layers (optional content groups) used by the pages are registered in the destination's
//!   `/OCProperties`, keeping their default on/off state.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::{INHERITABLE, OrganizeError, pages_root, rebuild, walk};

mod carry;
mod combine;
mod copy;
mod fields;

use carry::{Mark, bookmark_for_file, source_outline};
pub(crate) use carry::{set_attachments, set_attachments_exact};
pub use combine::{
    CombineGroup, CombineOutcome, Combiner, Run, SplitBy, combine, combine_grouped, combine_grouped_with, combine_ordered_groups, combine_selected,
    combine_selected_with, combine_with, extract_pages, split, split_ranges,
};
pub(crate) use copy::{Copier, copy_object};
use copy::{MAX_COPY_DEPTH, SKIP_ON_PAGE};
use fields::{add_kid, field_and_widget, register_fields, resolve_field_conflicts, split_own_field};
pub use fields::{combine_field_conflicts, field_name_conflicts};
pub(crate) use fields::{listed_fields, share_fields_with_originals};

/// How colliding fully-qualified field names are resolved when pages are imported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldConflicts {
    /// The incoming field's own `/T` is renamed to the first free `Name-1`, `Name-2`… variant,
    /// so it stays its own field (the default; Combine and Insert from File use it).
    #[default]
    Rename,
    /// The older behaviour: a field that arrives with a taken name becomes one field with the
    /// one already there. Duplicate, Replace, Extract and Split always use it.
    Merge,
}

/// What [`import_pages_with`] did beyond placing the pages.
pub struct ImportOutcome {
    /// The new pages, in order.
    pub pages: Vec<ObjRef>,
    /// Every field renamed to keep its name separate: old fully-qualified name → new one.
    pub renamed_fields: Vec<(String, String)>,
}

/// Copy pages `src_pages` (0-based, in the given order) of `src` into `dst`, inserting them at
/// position `at`, resolving field-name collisions per `conflicts`. Returns the new page
/// references in order and what the conflict resolution renamed.
///
/// Resources identical to ones already in `dst` (the same fonts, images, colour profiles) are
/// shared rather than stored twice (see `dedupe`).
pub fn import_pages_with(
    dst: &mut Document,
    src: &Document,
    src_pages: &[usize],
    at: usize,
    conflicts: FieldConflicts,
) -> Result<ImportOutcome, OrganizeError> {
    let before: HashSet<u32> = dst.object_numbers().into_iter().collect();
    let mut staged = dst.clone();
    let imported = import_pages_mapped(&mut staged, src, src_pages, at, conflicts)?;
    let created = added_objects(&staged, &before);
    crate::dedupe::dedupe_resources(&mut staged, &created, true);
    *dst = staged;
    Ok(ImportOutcome { pages: imported.pages, renamed_fields: imported.renamed_fields })
}

/// The objects in `dst` that are not among `before`, the numbers it held before an import: the
/// ones the import added. They are not always numbered above the others: when no number is left
/// above the highest (the document holds object 4294967295, or its `/Size` is exhausted),
/// [`Document::add`] fills free numbers below it.
fn added_objects(dst: &Document, before: &HashSet<u32>) -> Vec<ObjRef> {
    let live = dst.object_numbers();
    let mut imported = Vec::with_capacity(live.len().saturating_sub(before.len()));
    for number in live {
        if !before.contains(&number) {
            imported.push(ObjRef::new(number, dst.generation(number)));
        }
    }
    imported
}

/// Insert Pages from File: [`import_pages_with`], and the inserted file's bookmarks come along
/// under one new bookmark titled `title` (the file's name) at its first inserted page, as Combine
/// Files does for each file. That bookmark goes among the top-level bookmarks where the pages went:
/// before the first one that points after them. Bookmarks to pages left out stay behind, unless a
/// bookmark below them leads to an inserted page; a file without bookmarks adds none. Catalog
/// attachments are merged with the destination's attachments, with duplicate name-tree keys
/// renamed, as in Combine Files.
pub fn insert_file_pages(
    dst: &mut Document,
    src: &Document,
    title: &str,
    src_pages: &[usize],
    at: usize,
    conflicts: FieldConflicts,
) -> Result<ImportOutcome, OrganizeError> {
    let before: HashSet<u32> = dst.object_numbers().into_iter().collect();
    let mut staged = dst.clone();
    let imported = import_pages_mapped(&mut staged, src, src_pages, at, conflicts)?;
    let added = added_objects(&staged, &before);
    crate::dedupe::dedupe_resources(&mut staged, &added, true);
    if let Some(&first) = imported.pages.first() {
        let outline = source_outline(src, imported.page_map, true);
        if !outline.is_empty() {
            let length = crate::page_count(&staged)?;
            let old_length = length.saturating_sub(imported.pages.len());
            let after = at.min(old_length).saturating_add(imported.pages.len());
            insert_file_bookmark(&mut staged, &Mark { title: title.to_owned(), page: first, outline }, after)?;
        }

        let mut attachments = Vec::new();
        carry::collect_attachments(&mut staged, src, &mut attachments)?;
        if !attachments.is_empty() {
            let mut merged = crate::attachments::entries(&staged);
            merged.extend(attachments);
            set_attachments(&mut staged, merged)?;
        }
    }
    *dst = staged;
    Ok(ImportOutcome { pages: imported.pages, renamed_fields: imported.renamed_fields })
}

/// Add `mark` (a file's bookmark holding its own, collapsed) to the top level of `doc`'s outline,
/// before the first top-level bookmark that points at page `after` (0-based) or later.
fn insert_file_bookmark(doc: &mut Document, mark: &Mark, after: usize) -> Result<(), OrganizeError> {
    let top = crate::outline::top_level_bookmarks(doc);
    let index = top.iter().position(|bookmark| bookmark.page.is_some_and(|page| page >= after));
    let root = crate::outline::container(doc, &[])?;
    let file = doc.add(Object::Null);
    let bookmark = bookmark_for_file(doc, file, mark)?;
    doc.set(file, Object::Dict(bookmark));
    let mut items = crate::outline::children(doc, root);
    items.insert(index.unwrap_or(items.len()).min(items.len()), file);
    crate::outline::relink_and_recount(doc, root, &items)?;
    Ok(())
}

/// Copy pages `src_pages` (0-based, in the given order) of `src` into `dst`, inserting them at
/// position `at`. Returns the new page references in order.
///
/// Fields keep their names ([`FieldConflicts::Merge`]): this is what Duplicate and Replace
/// Pages use, where the incoming fields are copies of the document's own and renaming them
/// would silently change what the form exports. Combine and Insert from File, which bring in
/// another document's fields, use [`import_pages_with`] and [`FieldConflicts::Rename`].
///
/// Resources identical to ones already in `dst` (the same fonts, images, colour profiles) are
/// shared rather than stored twice (see `dedupe`).
pub fn import_pages(dst: &mut Document, src: &Document, src_pages: &[usize], at: usize) -> Result<Vec<ObjRef>, OrganizeError> {
    import_pages_with(dst, src, src_pages, at, FieldConflicts::Merge).map(|o| o.pages)
}

/// What `import_pages_mapped` copied.
struct Imported {
    /// The new pages, in order.
    pages: Vec<ObjRef>,
    /// Source page → destination page.
    page_map: HashMap<ObjRef, ObjRef>,
    /// Every source object copied → its copy.
    objects: HashMap<ObjRef, ObjRef>,
    /// Fields renamed to keep their names separate (old → new fully-qualified name).
    renamed_fields: Vec<(String, String)>,
}

/// The annotations on `pages` and, above each widget among them, its fields up to the top one.
/// A field copied with those pages keeps only these kids: its other kids sit on pages left behind,
/// and carry their own values and appearances.
fn fields_on(src: &Document, pages: impl IntoIterator<Item = ObjRef>) -> HashSet<ObjRef> {
    let mut kept = HashSet::new();
    for reference in pages {
        let object = src.get(reference);
        let Some(annotations) = object.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| src.resolve(value)) else { continue };
        let Some(list) = annotations.as_array() else { continue };
        for entry in list {
            let first = match entry {
                Object::Ref(reference) => Some(*reference),
                _ => src.resolve(entry).as_dict().and_then(|dict| dict.reference(b"Parent")),
            };
            let ancestors = std::iter::successors(first, |&node| src.get(node).as_dict().and_then(|dict| dict.reference(b"Parent")));
            for reference in ancestors.take(MAX_COPY_DEPTH) {
                if !kept.insert(reference) {
                    break;
                }
            }
        }
    }
    kept
}

/// `import_pages`, also returning what was copied from where.
fn import_pages_mapped(
    dst: &mut Document,
    src: &Document,
    src_pages: &[usize],
    at: usize,
    conflicts: FieldConflicts,
) -> Result<Imported, OrganizeError> {
    import_from_page_index(dst, src, &walk(src)?, src_pages, at, conflicts)
}

fn import_from_page_index(
    dst: &mut Document,
    src: &Document,
    source: &[(ObjRef, Dict)],
    src_pages: &[usize],
    at: usize,
    conflicts: FieldConflicts,
) -> Result<Imported, OrganizeError> {
    if let Some(bad) = src_pages.iter().find(|i| **i >= source.len()) {
        return Err(OrganizeError::NoSuchPage(*bad));
    }
    let mut existing = walk(dst)?;
    let root = pages_root(dst)?;
    let mut map = HashMap::new();
    let targets: Vec<_> = src_pages
        .iter()
        .map(|&index| {
            let (page, inherited) = &source[index];
            let page = crate::separation::canonical_page(src, *page);
            let copy = *map.entry(page).or_insert_with(|| dst.add(Object::Null));
            (page, copy, inherited)
        })
        .collect();
    for (page, copy, _) in &targets {
        for alias in crate::separation::aliases(src, *page) {
            map.entry(alias).or_insert(*copy);
        }
    }
    let mut copier = Copier::new(src, HashMap::new(), map);
    if src_pages.iter().collect::<HashSet<_>>().len() < source.len() {
        copier.kept = Some(Rc::new(fields_on(src, copier.pages.keys().copied())));
    }
    let mut annot_pages = HashMap::new();
    let mut resources = ResourceMerges::default();
    let mut new_pages = Vec::with_capacity(targets.len());
    let mut done = HashSet::with_capacity(targets.len());
    for (page, new, inherited) in targets {
        // A page listed twice: make a second, independent page object sharing resources, and
        // with copies of its own annotations (an annotation belongs to one page: its `/P`, its
        // popup, a widget's place). Destinations still map to the pages copied.
        let repeat = !done.insert(page);
        let new = if repeat { dst.add(Object::Null) } else { new };
        let mut own = repeat.then(|| {
            let mut c = Copier::new(src, HashMap::new(), HashMap::new());
            c.pages = copier.pages.clone();
            c.names = copier.names.clone();
            c.kept = copier.kept.clone();
            c
        });
        let page_object = src.get(page);
        let empty = Dict::new();
        let src_dict = page_object.as_dict().unwrap_or(&empty);
        let resources = resources.page_resources(src, src_dict);
        let mut d = Dict::new();
        for (k, v) in src_dict.iter() {
            if SKIP_ON_PAGE.contains(&k.as_slice()) || (k.as_slice() == b"Resources" && resources.is_some()) {
                continue;
            }
            if k.as_slice() == b"Annots" {
                let annotations = copy_page_annotations(dst, &mut copier, own.as_mut(), new, v, &mut annot_pages)?;
                d.set(k.clone(), Object::Array(annotations));
                continue;
            }
            // Its list of plates names pages: the copies made here, not copies of the pages.
            if k.as_slice() == b"SeparationInfo" {
                let pages = copier.pages.clone();
                let mut copy = |v: &Object| copier.copy_value(dst, v, None);
                if let Some(info) = crate::separation::copy_info(src, v, &pages, new, repeat, &mut copy)? {
                    d.set(k.clone(), info);
                }
                continue;
            }
            d.set(k.clone(), copier.copy_value(dst, v, None)?);
        }
        if let Some(r) = resources {
            let r = copier.copy_value(dst, &r, None)?;
            d.set(b"Resources".to_vec(), r);
        }
        for k in INHERITABLE {
            if !d.contains(k)
                && let Some(v) = inherited.get(k)
            {
                let v = copier.copy_value(dst, v, None)?;
                d.set(k.to_vec(), v);
            }
        }
        d.set(b"Type".to_vec(), Object::name("Page"));
        d.set(b"Parent".to_vec(), Object::Ref(root));
        dst.set(new, Object::Dict(d));
        // The repeat's own annotations are fixed up, its fields and layers registered, with the rest.
        if let Some(own) = own {
            copier.annots.extend(own.annots);
            copier.fields.extend(own.fields);
            copier.ocgs.extend(own.ocgs);
        }
        new_pages.push(new);
    }
    copier.fix_annotations(dst, &annot_pages)?;
    let renamed_fields = match conflicts {
        FieldConflicts::Rename => resolve_field_conflicts(dst, &copier.fields)?,
        FieldConflicts::Merge => Vec::new(),
    };
    register_fields(dst, &copier.fields)?;
    register_layers(dst, src, &copier.ocgs)?;
    let at = at.min(existing.len());
    let inserted: Vec<(ObjRef, Dict)> = new_pages.iter().map(|r| (*r, Dict::new())).collect();
    existing.splice(at..at, inserted);
    rebuild(dst, &existing)?;
    Ok(Imported { pages: new_pages, page_map: Rc::unwrap_or_clone(copier.pages), objects: copier.map, renamed_fields })
}

/// Copy a page's annotations while preserving the parent field identity on repeated pages.
fn copy_page_annotations<'a>(
    dst: &mut Document,
    copier: &mut Copier<'a>,
    mut repeat: Option<&mut Copier<'a>>,
    page: ObjRef,
    stored: &Object,
    owners: &mut HashMap<ObjRef, ObjRef>,
) -> Result<Vec<Object>, OrganizeError> {
    let source = copier.src;
    let array = source.resolve(stored);
    let entries = array.as_array().map_or(&[][..], Vec::as_slice);
    let mut output = Vec::with_capacity(entries.len());
    for entry in entries {
        let annotation = source.resolve(entry);
        let widget = annotation.as_dict().filter(|dict| dict.name(b"Subtype") == Some(b"Widget"));
        let own_field = widget.is_some_and(|widget| !widget.contains(b"Parent"));
        let parent = widget.and_then(|widget| widget.reference(b"Parent"));
        let shared = parent.filter(|_| repeat.is_some()).and_then(|source| copier.map.get(&source).copied());
        let standalone = if own_field {
            entry
                .as_ref()
                .and_then(|original| copier.map.get(&original).copied())
                .and_then(|copy| dst.get(copy).as_dict().and_then(|dict| dict.reference(b"Parent")))
        } else {
            None
        };

        let target = if let Some(field) = shared.or(standalone) {
            let target = dst.add(Object::Null);
            let mut copied = copier.copy_value(dst, &annotation, Some(target))?;
            if standalone.is_some() {
                let Object::Dict(dict) = copied else { continue };
                let (_, mut child) = field_and_widget(dst, &dict);
                child.set(b"Parent".to_vec(), Object::Ref(field));
                copier.fields.retain(|root| *root != target);
                copied = Object::Dict(child);
            }
            dst.set(target, copied);
            add_kid(dst, field, target)?;
            target
        } else {
            let active = if own_field { &mut *copier } else { repeat.as_deref_mut().unwrap_or(copier) };
            let target = match entry {
                Object::Ref(reference) => active.copy_ref(dst, *reference)?,
                Object::Dict(_) => {
                    let target = dst.add(Object::Null);
                    let copied = active.copy_value(dst, entry, Some(target))?;
                    dst.set(target, copied);
                    target
                }
                _ => continue,
            };
            if own_field && copier.fields.contains(&target) {
                split_own_field(dst, &mut copier.fields, target);
            }
            target
        };
        owners.insert(target, page);
        output.push(Object::Ref(target));
    }
    Ok(output)
}

/// Cache merged resources for repeated pages and for leaves sharing an indirect resource
/// dictionary under one parent.
#[derive(PartialEq, Eq, Hash)]
struct ResourceOrigin {
    parent: Option<ObjRef>,
    local: Option<ObjRef>,
}

#[derive(Default)]
struct ResourceMerges {
    cached: HashMap<ResourceOrigin, Option<Rc<Object>>>,
}

impl ResourceMerges {
    fn page_resources(&mut self, src: &Document, page: &Dict) -> Option<Rc<Object>> {
        let parent = page.reference(b"Parent");
        let own = page.get(b"Resources");
        let local = own.and_then(Object::as_ref);
        if own.is_some() && local.is_none() {
            return Self::merge(src, own, parent).map(Rc::new);
        }
        let origin = ResourceOrigin { parent, local };
        if let Some(cached) = self.cached.get(&origin) {
            return cached.clone();
        }
        let merged = Self::merge(src, own, parent).map(Rc::new);
        if self.cached.len() < 128 {
            self.cached.insert(origin, merged.clone());
        }
        merged
    }

    fn merge(src: &Document, own: Option<&Object>, parent: Option<ObjRef>) -> Option<Object> {
        let mut current = own.map(|value| src.dict(value).unwrap_or_default());
        let mut changed = false;
        let mut visited = HashSet::new();
        let mut parent = parent;
        for _ in 0..256 {
            let Some(reference) = parent.filter(|reference| visited.insert(*reference)) else { break };
            let object = src.get(reference);
            let Some(dict) = object.as_dict() else { break };
            parent = dict.reference(b"Parent");
            let Some(source) = dict.get(b"Resources").and_then(|value| src.dict(value)) else { continue };
            let Some(target) = current.as_mut() else {
                current = Some(source);
                continue;
            };
            for (key, value) in source.iter() {
                if let Some(stored) = target.get(key) {
                    if let (Some(mut names), Some(fallbacks)) = (src.dict(stored), src.dict(value)) {
                        let before = names.len();
                        for (name, value) in fallbacks.iter() {
                            if !names.contains(name) {
                                names.set(name.clone(), value.clone());
                            }
                        }
                        if names.len() != before {
                            target.set(key.clone(), Object::Dict(names));
                            changed = true;
                        }
                    }
                } else {
                    target.set(key.clone(), value.clone());
                    changed = true;
                }
            }
        }
        current.filter(|_| changed).map(Object::Dict)
    }
}

/// Index name-tree entries once per copier. A legacy dictionary match takes priority;
/// the first matching name-tree entry wins when a malformed tree repeats a key.
#[derive(Default)]
struct DestinationNames {
    legacy: Option<std::sync::Arc<Object>>,
    tree: HashMap<Vec<u8>, Object>,
}

impl DestinationNames {
    fn read(src: &Document) -> Self {
        let mut names = Self::default();
        let Some(root) = src.root().map(|root| src.get(root)) else { return names };
        let Some(catalog) = root.as_dict() else { return names };
        names.legacy = catalog.get(b"Dests").map(|object| src.resolve(object));
        if let Some(outer) = catalog.get(b"Names").map(|object| src.resolve(object))
            && let Some(tree) = outer.as_dict().and_then(|dict| dict.get(b"Dests"))
        {
            let _ = visit_name_pairs::<()>(src, tree, 0, &mut HashSet::new(), &mut |key, value| {
                if !names.tree.contains_key(key) {
                    names.tree.insert(key.to_vec(), value.clone());
                }
                std::ops::ControlFlow::Continue(())
            });
        }
        names
    }

    fn lookup(&self, src: &Document, key: &[u8]) -> Option<std::sync::Arc<Object>> {
        let legacy = self.legacy.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(key));
        Some(src.resolve(legacy.or_else(|| self.tree.get(key))?))
    }
}

/// Walk the tree without cloning child arrays; a reader can terminate as soon as it finds a key.
pub(crate) fn visit_name_pairs<T>(
    src: &Document,
    node: &Object,
    depth: u8,
    seen: &mut HashSet<ObjRef>,
    visit: &mut impl FnMut(&[u8], &Object) -> std::ops::ControlFlow<T>,
) -> std::ops::ControlFlow<T> {
    visit_raw_name_pairs(src, node, depth, seen, &mut |key, value| {
        if let Some(key) = key.as_string() { visit(&key.bytes, value) } else { std::ops::ControlFlow::Continue(()) }
    })
}

pub(crate) fn visit_raw_name_pairs<T>(
    src: &Document,
    node: &Object,
    depth: u8,
    seen: &mut HashSet<ObjRef>,
    visit: &mut impl FnMut(&Object, &Object) -> std::ops::ControlFlow<T>,
) -> std::ops::ControlFlow<T> {
    use std::ops::ControlFlow;
    if depth > 32 || node.as_ref().is_some_and(|reference| !seen.insert(reference)) {
        return ControlFlow::Continue(());
    }
    #[cfg(test)]
    crate::work(1);
    let resolved = src.resolve(node);
    let Some(dict) = resolved.as_dict() else { return ControlFlow::Continue(()) };
    if let Some(names) = dict.get(b"Names").map(|value| src.resolve(value))
        && let Some(pairs) = names.as_array()
    {
        for pair in pairs.as_chunks::<2>().0 {
            visit(&src.resolve(&pair[0]), &pair[1])?;
        }
    }
    if let Some(kids) = dict.get(b"Kids").map(|value| src.resolve(value))
        && let Some(kids) = kids.as_array()
    {
        for child in kids {
            visit_raw_name_pairs(src, child, depth + 1, seen, visit)?;
        }
    }
    ControlFlow::Continue(())
}

/// Write one flat name-tree leaf without moving the catalog's other name trees.
pub(crate) fn set_catalog_name_tree(
    doc: &mut Document,
    key: &[u8],
    mut entries: Vec<(Vec<u8>, Object)>,
    remove_empty_names: bool,
) -> Result<(), OrganizeError> {
    let root = doc.root().ok_or(OrganizeError::NoPageTree)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let tree = if entries.is_empty() {
        None
    } else {
        let pairs = entries.into_iter().flat_map(|(key, value)| [Object::String(craft_pdf::cos::PdfString::literal(key)), value]).collect();
        let mut leaf = Dict::new();
        leaf.set(b"Names".to_vec(), Object::Array(pairs));
        Some(doc.add(leaf))
    };
    let catalog = doc.get(root);
    let stored = catalog.as_dict().and_then(|dict| dict.get(b"Names"));
    let change = |names: &mut Dict| {
        if let Some(tree) = tree {
            names.set(key.to_vec(), Object::Ref(tree));
        } else {
            names.remove(key);
        }
    };
    if let Some(reference) = stored.and_then(Object::as_ref)
        && let Some(dict) = doc.get(reference).as_dict()
    {
        let mut names = dict.clone();
        change(&mut names);
        let empty = names.is_empty();
        doc.update_dict(reference, |dict| *dict = names)?;
        if !empty || !remove_empty_names {
            return Ok(());
        }
        doc.update_dict(root, |catalog| {
            catalog.remove(b"Names");
        })?;
    } else {
        if remove_empty_names && stored.is_none_or(|object| !matches!(object, Object::Dict(_))) && tree.is_none() {
            return Ok(());
        }
        let mut names = stored.and_then(Object::as_dict).cloned().unwrap_or_default();
        change(&mut names);
        doc.update_dict(root, |catalog| {
            if remove_empty_names && names.is_empty() {
                catalog.remove(b"Names");
            } else {
                catalog.set(b"Names".to_vec(), Object::Dict(names));
            }
        })?;
    }
    Ok(())
}

/// Register copied optional content groups in the destination's `/OCProperties`, keeping each
/// layer's default visibility from the source.
pub(crate) fn register_layers(dst: &mut Document, src: &Document, ocgs: &[(ObjRef, ObjRef)]) -> Result<(), OrganizeError> {
    if ocgs.is_empty() {
        return Ok(());
    }
    let source = src.root().map(|r| src.get(r));
    let properties = source.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"OCProperties")).map(|value| src.resolve(value));
    let config = properties.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"D")).map(|value| src.resolve(value));
    let config = config.as_deref().and_then(Object::as_dict);
    let refs = |key| -> HashSet<ObjRef> {
        let value = config.and_then(|dict| dict.get(key)).map(|value| src.resolve(value));
        value.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref).collect()
    };
    let base_off = config.and_then(|dict| dict.get(b"BaseState")).is_some_and(|value| src.resolve(value).as_name() == Some(b"OFF"));
    let (source_on, source_off) = (refs(b"ON"), refs(b"OFF"));
    let root = dst.root().ok_or(OrganizeError::NoPageTree)?;
    let catalog = dst.get(root).as_dict().cloned().ok_or(OrganizeError::NoPageTree)?;
    let (props_ref, mut props) = match catalog.get(b"OCProperties") {
        Some(Object::Ref(r)) => (Some(*r), dst.get(*r).as_dict().cloned().unwrap_or_default()),
        Some(Object::Dict(d)) => (None, d.clone()),
        _ => (None, Dict::new()),
    };
    let list = |d: &Dict, k: &[u8], doc: &Document| d.get(k).map(|v| doc.resolve(v)).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let mut all = list(&props, b"OCGs", dst);
    let mut config = props.get(b"D").map(|d| dst.resolve(d)).and_then(|d| d.as_dict().cloned()).unwrap_or_default();
    let (mut on, mut off, mut order) = (list(&config, b"ON", dst), list(&config, b"OFF", dst), list(&config, b"Order", dst));
    let mut known: HashSet<_> = all.iter().filter_map(Object::as_ref).collect();
    for &(from, to) in ocgs {
        if known.insert(to) {
            let layer = Object::Ref(to);
            all.push(layer.clone());
            order.push(layer.clone());
            if source_off.contains(&from) || (base_off && !source_on.contains(&from)) {
                off.push(layer);
            } else {
                on.push(layer);
            }
        }
    }
    props.set(b"OCGs".to_vec(), Object::Array(all));
    config.set(b"ON".to_vec(), Object::Array(on));
    config.set(b"OFF".to_vec(), Object::Array(off));
    config.set(b"Order".to_vec(), Object::Array(order));
    props.set(b"D".to_vec(), Object::Dict(config));
    match props_ref {
        Some(r) => dst.set(r, Object::Dict(props)),
        None => dst.update_dict(root, |c| c.set(b"OCProperties".to_vec(), Object::Dict(props)))?,
    }
    Ok(())
}

/// The objects `value` (of `src`) refers to, directly or through others, each once whatever the
/// cycles: what [`import_value`] copies. Refused past `max_objects` objects or `max_bytes` bytes
/// of stream data, with a message that says how much there is.
pub fn reachable(src: &Document, value: &Object, max_objects: usize, max_bytes: usize) -> Result<Vec<ObjRef>, OrganizeError> {
    let over_limit = || {
        OrganizeError::Invalid(format!(
            "it uses more than {max_objects} objects or {} MB of fonts, images and other data; copy fewer objects at a time",
            max_bytes >> 20
        ))
    };
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    let mut bytes = 0usize;
    // The first object borrows the caller's value. Further objects borrow their own Arc.
    let mut pending = Vec::new();
    let mut next = Some(value);
    let mut held;
    loop {
        let object = match next.take() {
            Some(first) => first,
            None => {
                let Some(reference) = pending.pop() else { return Ok(found) };
                held = src.get(reference);
                held.as_ref()
            }
        };
        let mut inside = vec![object];
        while let Some(object) = inside.pop() {
            match object {
                Object::Ref(reference) if seen.insert(*reference) => {
                    if found.len() == max_objects {
                        return Err(over_limit());
                    }
                    found.push(*reference);
                    pending.push(*reference);
                }
                Object::Array(array) => inside.extend(array),
                Object::Dict(dict) => inside.extend(dict.iter().map(|(_, value)| value)),
                Object::Stream(stream) => {
                    bytes = bytes.checked_add(stream.raw.len()).filter(|total| *total <= max_bytes).ok_or_else(over_limit)?;
                    inside.extend(stream.dict.iter().map(|(_, value)| value));
                }
                _ => {}
            }
        }
    }
}

/// Copy `value` from `src` into `dst` with every object it refers to, each once (cycles end), as
/// Insert Pages copies a page's resources; what equals an object already in `dst` (the same font
/// or image) is shared rather than stored twice. Returns `value` as `dst` refers to it. A chain
/// nested more than 256 levels deep is refused; [`reachable`] bounds the size first.
pub fn import_value(dst: &mut Document, src: &Document, value: &Object) -> Result<Object, OrganizeError> {
    let before: HashSet<u32> = dst.object_numbers().into_iter().collect();
    let mut staged = dst.clone();
    let copied = copy_object(&mut staged, src, value, HashMap::new())?;
    // Keep the copied value addressable while resource deduplication rewrites its references.
    let temporary = staged.add(Object::Array(vec![copied]));
    let created = added_objects(&staged, &before);
    crate::dedupe::dedupe_resources(&mut staged, &created, true);
    let value = staged.get(temporary).as_array().and_then(|array| array.first()).cloned().unwrap_or(Object::Null);
    staged.free(temporary);
    *dst = staged;
    Ok(value)
}

/// Page `page` of `src` as a form XObject in `dst` (its content and resources, no annotations),
/// for backgrounds and watermarks taken from a PDF. The form's `/BBox` is the visible crop box
/// (clipped to the media box), and its `/Matrix` undoes the page rotation, so it draws upright
/// as displayed. Returns the form and its displayed size in points.
pub fn page_as_form(dst: &mut Document, src: &Document, page: usize) -> Result<(ObjRef, (f64, f64)), OrganizeError> {
    use craft_pdf::cos::Stream;
    let mut position = 0;
    let source_page = crate::visit_pages(src, |obj, attrs| {
        if position != page {
            position += 1;
            return std::ops::ControlFlow::Continue(());
        }
        let mut dict = Dict::new();
        for (key, value) in INHERITABLE.into_iter().zip(attrs) {
            if let Some(value) = value {
                dict.set(key.to_vec(), value.clone());
            }
        }
        std::ops::ControlFlow::Break(baya_pdf_model::Page { obj, dict })
    })?
    .ok_or(OrganizeError::NoSuchPage(page))?;
    let source_object = src.get(source_page.obj);
    let d = &source_page.dict;
    // Keep an explicitly empty source empty: callers such as 3D posters reject it.
    // The viewer's Letter fallback must not turn that invalid input into a usable picture.
    let raw_rect = |key: &[u8]| -> Option<[f64; 4]> {
        let obj = src.resolve(d.get(key)?);
        let [a, b, c, e] = obj.as_array()?.as_slice() else { return None };
        let [Some(x0), Some(y0), Some(x1), Some(y1)] = [a, b, c, e].map(|v| src.resolve(v).as_f64()) else { return None };
        [x0, y0, x1, y1].iter().all(|v| v.is_finite()).then(|| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
    };
    let bbox =
        raw_rect(b"CropBox").or_else(|| raw_rect(b"MediaBox")).filter(|b| b[0] == b[2] || b[1] == b[3]).unwrap_or_else(|| source_page.crop(src));
    let rotation = d.get(b"Rotate").and_then(|angle| src.resolve(angle).as_int()).unwrap_or_default().rem_euclid(360);
    // Page to form is the inverse of the model's orthonormal view transform.
    let [a, b, c, direction, x, y] = baya_pdf_model::view_matrix_for(rotation, bbox);
    let transform = [a, c, b, direction, -(a * x + b * y), -(c * x + direction * y)];
    let (width, height) = (bbox[2] - bbox[0], bbox[3] - bbox[1]);
    let size = if a == 0.0 { (height, width) } else { (width, height) };
    let content = source_object
        .as_dict()
        .and_then(|dict| dict.get(b"Contents"))
        .map(|object| crate::prune::content_bytes(src, object).map(|(bytes, _)| bytes))
        .transpose()
        .map_err(|why| OrganizeError::Invalid(format!("page {} content: {why}", page + 1)))?
        .unwrap_or_default();
    let mut staged = dst.clone();
    let mut copier = Copier::new(src, Default::default(), Default::default());
    let resources =
        d.get(b"Resources").map(|entry| copier.copy_value(&mut staged, entry, None)).transpose()?.unwrap_or_else(|| Object::Dict(Dict::new()));
    register_layers(&mut staged, src, &copier.ocgs)?;
    let numbers = |items: &[f64]| Object::Array(items.iter().copied().map(Object::Real).collect());
    let metadata = Dict::from_iter([
        (b"Type".to_vec(), Object::name("XObject")),
        (b"Subtype".to_vec(), Object::name("Form")),
        (b"BBox".to_vec(), numbers(&bbox)),
        (b"Matrix".to_vec(), numbers(&transform)),
        (b"Resources".to_vec(), resources),
    ]);
    let r = staged.add(Object::Stream(Stream::flate(metadata, &content)));
    *dst = staged;
    Ok((r, size))
}
