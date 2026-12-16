//! Redaction and the structure tree: tags must not keep what was removed from the page.
//!
//! Marked content (MCIDs) that applying redactions changed is found by comparing each MCID's
//! operators before and after. Elements owning such content lose their alternate text, actual
//! text, title and expansion (which may spell out the removed words), as do their ancestors;
//! references to marked content that is now empty are dropped from the element.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::RedactError;

/// The marked content of one content stream. Every operator inside some MCID is serialized once
/// into `ops`, and each MCID holds the ranges of `ops` its sequences span (marked-content
/// operators are not written, so a sequence is one range however deeply it nests), with whether
/// anything is drawn inside it. Copying the operators into every enclosing MCID instead would
/// hold `depth` copies of nested content.
#[derive(Default)]
struct Marked {
    ops: Vec<u8>,
    ids: HashMap<i64, MarkedContent>,
}

#[derive(Default)]
struct MarkedContent {
    segments: Vec<Range<usize>>,
    len: usize,
    draws: bool,
}

struct OpenMark {
    mcid: i64,
    start: usize,
    drawings_before: usize,
}

impl Marked {
    fn close(&mut self, open: OpenMark, drawings: usize) {
        let end = self.ops.len();
        let content = self.ids.entry(open.mcid).or_default();
        content.segments.push(open.start..end);
        content.len = content.len.saturating_add(end - open.start);
        content.draws |= drawings != open.drawings_before;
    }

    fn bytes<'a>(&'a self, content: &'a MarkedContent) -> impl Iterator<Item = &'a u8> + 'a {
        content.segments.iter().flat_map(|range| &self.ops[range.clone()])
    }
}

/// Most bytes [`touched`] compares for one stream. Once spent, unchecked MCIDs are treated
/// as changed so their descriptions cannot retain redacted text.
const MAX_COMPARED: usize = 1 << 28;

fn by_mcid(doc: &Document, resources: &Dict, data: &[u8]) -> Marked {
    let direct = resources.get(b"Properties");
    let held = direct.and_then(Object::as_ref).map(|reference| doc.resolve(&Object::Ref(reference)));
    let props = held.as_deref().or(direct).and_then(Object::as_dict);
    let mut named = HashMap::new();
    let mut marks = Marked::default();
    let mut open = Vec::new();
    let mut active = 0;
    let mut drawings = 0;
    for op in craft_pdf::cos::content::ops(data) {
        match op.op.as_slice() {
            b"BDC" => {
                let id = match op.back(0) {
                    Some(Object::Name(name)) => {
                        if let Some(&known) = named.get(name) {
                            known
                        } else {
                            let id = props.and_then(|props| props.get(name)).and_then(|entry| {
                                crate::read_value(doc, entry, |value| {
                                    value.as_dict()?.get(b"MCID").and_then(|value| crate::read_value(doc, value, Object::as_int))
                                })
                            });
                            named.insert(name.clone(), id);
                            id
                        }
                    }
                    Some(value) => crate::read_value(doc, value, |value| value.as_dict()?.int(b"MCID")),
                    None => None,
                };
                open.push(id.map(|mcid| {
                    active += 1;
                    OpenMark { mcid, start: marks.ops.len(), drawings_before: drawings }
                }));
            }
            b"BMC" => open.push(None),
            b"EMC" => {
                if let Some(Some(mark)) = open.pop() {
                    active -= 1;
                    marks.close(mark, drawings);
                }
            }
            _ if active != 0 => {
                let draws = match op.op.as_slice() {
                    b"Tj" | b"'" | b"\"" => op.back(0).and_then(Object::as_string).is_some_and(|s| !s.bytes.is_empty()),
                    b"TJ" => op.back(0).and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_string).any(|s| !s.bytes.is_empty()),
                    b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" | b"sh" | b"Do" | b"BI" => true,
                    _ => false,
                };
                drawings += usize::from(draws);
                craft_pdf::cos::content::write_op(&op, &mut marks.ops);
            }
            _ => {}
        }
    }
    for mark in open.into_iter().rev().flatten() {
        marks.close(mark, drawings);
    }
    marks
}

/// The MCIDs whose content changed between `before` and `after`, and those left empty.
pub(crate) fn touched(doc: &Document, resources: &Dict, before: &[u8], after: &[u8]) -> (HashSet<i64>, HashSet<i64>) {
    let old = by_mcid(doc, resources, before);
    let new = by_mcid(doc, resources, after);
    let mut changed = HashSet::new();
    let mut empty = HashSet::new();
    let mut left = MAX_COMPARED;
    for (&id, source) in &old.ids {
        let output = new.ids.get(&id);
        if output.is_none_or(|content| !content.draws) {
            empty.insert(id);
        }
        let same = output.filter(|content| content.len == source.len).is_some_and(|output| {
            if let Some(remaining) = left.checked_sub(source.len) {
                left = remaining;
                old.bytes(source).eq(new.bytes(output))
            } else {
                false
            }
        });
        if !same {
            changed.insert(id);
        }
    }
    (changed, empty)
}

fn mcid_of(doc: &Document, o: &Object, page: Option<ObjRef>, target: ObjRef, stream: Option<(ObjRef, ObjRef)>) -> Option<i64> {
    crate::read_value(doc, o, |value| match value {
        Object::Int(id) if page == Some(target) && stream.is_none() => Some(*id),
        Object::Dict(content) if content.name(b"Type") == Some(b"MCR") => {
            if content.reference(b"Pg").or(page) != Some(target) || content.reference(b"Stm") != stream.map(|(old, _)| old) {
                return None;
            }
            crate::read_value(doc, content.get(b"MCID")?, Object::as_int)
        }
        _ => None,
    })
}

/// Clean the elements owning `changed` marked content on `page`; returns how many changed.
pub(crate) fn clean(
    doc: &mut Document,
    page: ObjRef,
    stream: Option<(ObjRef, ObjRef)>,
    changed: &HashSet<i64>,
    empty: &HashSet<i64>,
) -> Result<usize, RedactError> {
    clean_within(doc, page, stream, changed, empty, MAX_STRUCT_REFS)
}

/// [`clean`], visiting at most `limit` structure-tree references. Fail-closed (#3302): when the
/// cleanup can't be shown complete, it is [`RedactError::Tags`] and the redaction isn't made. That
/// is a tree too large to walk in full (it could hide an element that repeats the redacted text),
/// an element whose inherited page can't be found (its ancestry too deep, or looping), and an
/// element written in place that would need changing (only the object holding it could be).
pub(crate) fn clean_within(
    doc: &mut Document,
    page: ObjRef,
    stream: Option<(ObjRef, ObjRef)>,
    changed: &HashSet<i64>,
    empty: &HashSet<i64>,
    limit: usize,
) -> Result<usize, RedactError> {
    if changed.is_empty() && stream.is_none() {
        return Ok(0);
    }
    let mut pages = HashMap::new();
    let (edits, parents) = visit_elements(doc, [b"IDTree", b"ParentTree", b"K"], limit, |reference, d, inherited, kids| {
        let pg = d.reference(b"Pg").or(inherited);
        let pg = if pg.is_some() { pg } else { inherited_page(doc, d, &mut pages)? };
        let mut sensitive = false;
        let mut remove = Vec::new();
        let mut remap = Vec::new();
        for (index, kid) in kids.values.iter().enumerate() {
            let Some(id) = mcid_of(doc, kid, pg, page, stream) else { continue };
            sensitive |= changed.contains(&id);
            if empty.contains(&id) {
                remove.push(index);
            } else if stream.is_some() {
                remap.push(index);
            }
        }
        if reference.is_none() && (sensitive || !remove.is_empty() || !remap.is_empty()) {
            return Err(RedactError::Tags);
        }
        let edit = sensitive || !remap.is_empty() || (stream.is_some() && !remove.is_empty());
        Ok((pg, edit.then_some(ContentEdit { sensitive, remove, remap })))
    })?;
    let mut affected = Vec::new();
    let mut count = 0;
    for (reference, kids, edit) in edits {
        let mut remove = edit.remove.into_iter().peekable();
        let mut remap = edit.remap.into_iter().peekable();
        let mut kept = Vec::with_capacity(kids.values.len());
        for (index, mut kid) in kids.values.into_iter().enumerate() {
            if remove.next_if_eq(&index).is_some() {
                continue;
            }
            if remap.next_if_eq(&index).is_some()
                && let Some((original, replacement)) = stream
            {
                let update = |m: &mut Dict| {
                    m.set(b"Stm".to_vec(), Object::Ref(replacement));
                    if m.reference(b"StmOwn") == Some(original) {
                        m.set(b"StmOwn".to_vec(), Object::Ref(replacement));
                    }
                };
                if let Object::Dict(dict) = &mut kid {
                    update(dict);
                } else if let Some(target) = kid.as_ref() {
                    doc.update_dict(target, update)?;
                }
            }
            kept.push(kid);
        }
        let next = Kids { is_array: kids.is_array, values: kept }.into_pdf();
        let mut description_changed = false;
        doc.update_dict(reference, |element| {
            if edit.sensitive {
                description_changed = (element.get(b"K") != next.as_ref()) | clear_descriptions(element);
            }
            write_kids(element, next);
        })?;
        if edit.sensitive {
            affected.push(reference);
            count += usize::from(description_changed);
        }
    }
    Ok(count + clear_ancestors(doc, &affected, &parents, limit)?)
}

struct ContentEdit {
    sensitive: bool,
    remove: Vec<usize>,
    remap: Vec<usize>,
}

struct Kids {
    is_array: bool,
    values: Vec<Object>,
}

impl Kids {
    fn read(doc: &Document, element: &Dict) -> Self {
        let root = element.get(b"K");
        if let Some(root) = root {
            crate::read_value(doc, root, |value| match value {
                Object::Array(values) => Kids { is_array: true, values: values.clone() },
                _ => Kids { is_array: false, values: vec![root.clone()] },
            })
        } else {
            Kids { is_array: false, values: Vec::new() }
        }
    }

    fn into_pdf(self) -> Option<Object> {
        if self.is_array { Some(Object::Array(self.values)) } else { self.values.into_iter().next() }
    }
}

fn write_kids(element: &mut Dict, kids: Option<Object>) {
    match kids {
        Some(kids) => element.set(b"K".to_vec(), kids),
        None => {
            element.remove(b"K");
        }
    }
}

fn clear_descriptions(element: &mut Dict) -> bool {
    let mut changed = false;
    for key in DESCRIPTIONS {
        changed |= element.remove(key).is_some();
    }
    changed
}

type ElementEdits<E> = (Vec<(ObjRef, Kids, E)>, Parents);

/// The supplied policy sees each structure element once. The walk records all incoming
/// edges, including from elements embedded in another object and from both auxiliary trees.
fn visit_elements<E>(
    doc: &Document,
    order: [&[u8]; 3],
    limit: usize,
    mut inspect: impl FnMut(Option<ObjRef>, &Dict, Option<ObjRef>, &Kids) -> Result<(Option<ObjRef>, Option<E>), RedactError>,
) -> Result<ElementEdits<E>, RedactError> {
    let Some(root) = doc.root().and_then(|root| doc.get(root).as_dict()?.get(b"StructTreeRoot").map(|object| doc.resolve(object))) else {
        return Ok((Vec::new(), Parents::new()));
    };
    let mut pending: Vec<_> = root
        .as_dict()
        .into_iter()
        .flat_map(|dict| order.into_iter().filter_map(|key| dict.get(key)))
        .map(|object| (object.clone(), None, Above::default()))
        .collect();
    let mut visited = HashSet::new();
    let mut parents = Parents::new();
    let mut edits = Vec::new();
    let mut steps = 0;
    while let Some((object, page, above)) = pending.pop() {
        if over_budget(&mut steps, pending.len(), limit) {
            return Err(RedactError::Tags);
        }
        let reference = object.as_ref();
        let resolved = if let Some(reference) = reference {
            parents.record(reference, above);
            if !visited.insert(reference) {
                continue;
            }
            if visited.len() > limit {
                return Err(RedactError::Tags);
            }
            Some(doc.get(reference))
        } else {
            None
        };
        let value = resolved.as_deref().unwrap_or(&object);
        if let Object::Array(values) = value {
            pending.extend(values.iter().cloned().map(|value| (value, page, above)));
            continue;
        }
        let dict = match value {
            Object::Dict(dict) => dict,
            Object::Stream(stream) if reference.is_some() => &stream.dict,
            _ => continue,
        };
        if !dict.contains(b"S") {
            pending.extend(tree_node_entries(dict).map(|value| (value.clone(), page, above)));
            continue;
        }
        let kids = Kids::read(doc, dict);
        let (page, edit) = inspect(reference, dict, page, &kids)?;
        let above = reference.map_or_else(|| above.through(dict), Above::element);
        if let Some((reference, edit)) = reference.zip(edit) {
            pending.extend(kids.values.iter().cloned().map(|value| (value, page, above)));
            edits.push((reference, kids, edit));
        } else {
            pending.extend(kids.values.into_iter().map(|value| (value, page, above)));
        }
    }
    Ok((edits, parents))
}

/// Where the walk reached an object from: the nearest element above it that is an object of its
/// own, and whether an element written in place between them carries a description (which only
/// rewriting the object holding it could remove).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Above {
    element: Option<ObjRef>,
    described_in_place: bool,
}

impl Above {
    fn element(r: ObjRef) -> Self {
        Self { element: Some(r), described_in_place: false }
    }

    /// Below an element written in place.
    fn through(self, d: &Dict) -> Self {
        Self { described_in_place: self.described_in_place || DESCRIPTIONS.iter().any(|k| d.contains(k)), ..self }
    }
}

/// The keys of an element that describe its content, and so may repeat what was removed: one
/// policy for the element that owned it, the elements above it and elements written in place.
/// The title (`/T`) is included, as producers often fill it with the element's text.
const DESCRIPTIONS: [&[u8]; 4] = [b"Alt", b"ActualText", b"T", b"E"];

/// Charges one step of a structure-tree walk visiting at most `limit` references. Kids are queued
/// for every element that lists them, and an indirect `/K` array shared by many elements is
/// listed again for each, so the steps and the queue are bounded too, not only the distinct
/// references: past either the cleanup can't be shown complete, and is refused.
fn over_budget(steps: &mut usize, pending: usize, limit: usize) -> bool {
    *steps += 1;
    *steps > limit.saturating_mul(STEPS_PER_REFERENCE) || pending > limit.saturating_mul(STEPS_PER_REFERENCE)
}

/// Work items a walk may spend per reference it may visit: elements, their marked-content kids and
/// the tree nodes between them, with room to spare for real trees.
const STEPS_PER_REFERENCE: usize = 8;

/// Each element's parents as the walk found them: through `/K`, which `/P` may not agree with.
/// A parent listing the element many times (a shared `/K` array of repeats) is held once.
struct Parents(HashMap<ObjRef, HashSet<Above>>);

impl Parents {
    fn new() -> Self {
        Self(HashMap::new())
    }

    fn record(&mut self, r: ObjRef, above: Above) {
        if above.element.is_some() || above.described_in_place {
            self.0.entry(r).or_default().insert(above);
        }
    }
}

/// Remove the descriptions of every element above `elements`, through both `/P` and the walk's
/// `parents`; returns how many elements changed. [`RedactError::Tags`] when an element written in
/// place above them carries one, or when there are more than `limit` ancestors.
fn clear_ancestors(doc: &mut Document, elements: &[ObjRef], parents: &Parents, limit: usize) -> Result<usize, RedactError> {
    let mut pending = elements.to_vec();
    let mut known: HashSet<_> = elements.iter().copied().collect();
    let mut count = 0;
    while let Some(element) = pending.pop() {
        let held = doc.get(element);
        let explicit = held.as_dict().and_then(|dict| dict.reference(b"P"));
        let implicit = parents.0.get(&element).into_iter().flatten();
        if implicit.clone().any(|parent| parent.described_in_place) {
            return Err(RedactError::Tags);
        }
        for reference in explicit.into_iter().chain(implicit.filter_map(|parent| parent.element)) {
            if !known.insert(reference) {
                continue;
            }
            if known.len() > limit {
                return Err(RedactError::Tags);
            }
            let held = doc.get(reference);
            let Some(dict) = held.as_dict().filter(|dict| dict.contains(b"S")) else { continue };
            if DESCRIPTIONS.iter().any(|key| dict.contains(key)) {
                doc.update_dict(reference, |dict| {
                    clear_descriptions(dict);
                })?;
                count += 1;
            }
            pending.push(reference);
        }
    }
    Ok(count)
}

/// The page an element inherits (§14.7.4.4): the nearest `/Pg` among its ancestors, following
/// `/P`. `Ok(None)` when none has one; [`RedactError::Tags`] when the lookup gives up (more than
/// [`MAX_PARENTS`] ancestors, or a loop), which isn't the same as having no page. `pages` keeps
/// each ancestor's answer, so siblings don't climb the same chain again.
#[derive(Clone, Copy)]
enum ParentPage {
    Walking,
    Page(Option<ObjRef>),
}

fn inherited_page(doc: &Document, dict: &Dict, pages: &mut HashMap<ObjRef, ParentPage>) -> Result<Option<ObjRef>, RedactError> {
    use std::collections::hash_map::Entry;
    let mut visited = Vec::new();
    let mut current = dict.reference(b"P");
    let found = loop {
        let Some(reference) = current else { break None };
        match pages.entry(reference) {
            Entry::Occupied(entry) => match *entry.get() {
                ParentPage::Page(page) => break page,
                ParentPage::Walking => return Err(RedactError::Tags),
            },
            Entry::Vacant(entry) => {
                if visited.len() == MAX_PARENTS {
                    return Err(RedactError::Tags);
                }
                entry.insert(ParentPage::Walking);
                visited.push(reference);
            }
        }
        let value = doc.get(reference);
        let Some(ancestor) = value.as_dict() else { break None };
        if let Some(page) = ancestor.reference(b"Pg") {
            break Some(page);
        }
        current = ancestor.reference(b"P");
    };
    pages.extend(visited.into_iter().map(|reference| (reference, ParentPage::Page(found))));
    Ok(found)
}

/// The most ancestors [`inherited_page`] looks through; deeper trees, and cycles, go unanswered.
const MAX_PARENTS: usize = 256;

/// Whether `o` is an object reference (`/Type /OBJR`, direct or indirect) to one of `gone`.
fn refers_to(doc: &Document, o: &Object, gone: &HashSet<ObjRef>) -> bool {
    doc.resolve(o)
        .as_dict()
        .is_some_and(|d| d.name(b"Type") == Some(b"OBJR") && d.get(b"Obj").and_then(Object::as_ref).is_some_and(|r| gone.contains(&r)))
}

/// What a number or name tree node leads on to: its `/Nums` or `/Names` array (keys and values
/// alike; the walk ignores numbers and strings) and its `/Kids`.
fn tree_node_entries(d: &Dict) -> impl Iterator<Item = &Object> {
    [&b"Nums"[..], b"Names", b"Kids"].into_iter().filter_map(|key| d.get(key))
}

/// Drop the structure tree's object references (OBJR) to `gone`, annotations removed from their
/// pages (#2447). A tagged PDF's tree points at each link and comment it tags; left there, the
/// reference keeps the annotation, its URL or text included, in a full rewrite after the page
/// no longer lists it. Returns how many references were dropped.
///
/// Only elements that are objects of their own are edited: changing a structure element written in
/// place (a direct dictionary in a `/K` array or a tree) means rewriting the object that holds it,
/// so when one of those refers to a removed annotation it is [`RedactError::Tags`] (fail-closed).
/// Producers rarely write elements that way.
pub(crate) fn drop_object_refs(doc: &mut Document, gone: &HashSet<ObjRef>) -> Result<usize, RedactError> {
    drop_object_refs_within(doc, gone, MAX_STRUCT_REFS)
}

/// The most structure-tree references [`drop_object_refs`] visits.
const MAX_STRUCT_REFS: usize = 2_000_000;

/// [`drop_object_refs`], visiting at most `limit` references. Fail-closed: a tree too large to
/// walk in full could keep a reference the walk never reached, and an element written in place
/// can only be changed by rewriting what holds it, so either is [`RedactError::Tags`] rather than
/// a cleanup that leaves the annotation reachable (removing only the tree would not: an outline
/// item's `/SE` or a link's `/SD` still reaches its elements).
pub(crate) fn drop_object_refs_within(doc: &mut Document, gone: &HashSet<ObjRef>, limit: usize) -> Result<usize, RedactError> {
    if gone.is_empty() {
        return Ok(0);
    }
    let (edits, parents) = visit_elements(doc, [b"K", b"ParentTree", b"IDTree"], limit, |reference, _, _, kids| {
        let removed: Vec<_> = kids.values.iter().enumerate().filter_map(|(index, kid)| refers_to(doc, kid, gone).then_some(index)).collect();
        if reference.is_none() && !removed.is_empty() {
            return Err(RedactError::Tags);
        }
        Ok((None, (!removed.is_empty()).then_some(removed)))
    })?;
    let mut affected = Vec::with_capacity(edits.len());
    let mut count = 0;
    for (reference, mut kids, removed) in edits {
        count += removed.len();
        let mut removed = removed.into_iter().peekable();
        let mut index = 0;
        kids.values.retain(|_| {
            let keep = removed.next_if_eq(&index).is_none();
            index += 1;
            keep
        });
        doc.update_dict(reference, |element| {
            write_kids(element, kids.into_pdf());
            clear_descriptions(element);
        })?;
        affected.push(reference);
    }
    clear_ancestors(doc, &affected, &parents, limit)?;
    Ok(count)
}

/// Bytes held for comparing marked content, for tests that bound it.
#[cfg(test)]
pub(crate) fn retained_for_comparison(doc: &Document, resources: &Dict, data: &[u8]) -> usize {
    let marked = by_mcid(doc, resources, data);
    marked.ops.len() + marked.ids.values().map(|content| content.segments.len() * std::mem::size_of::<Range<usize>>()).sum::<usize>()
}
