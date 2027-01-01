//! Flatten (Acrobat: Fill & Sign ▸ flatten, Print production ▸ Flattener, Prepare form ▸
//! Flatten): annotation appearances become ordinary page content and the annotations go away.
//!
//! Each visible annotation's normal appearance (for check boxes and radio buttons, the one its
//! `/AS` selects) is drawn into the page with the matrix of ISO 32000-2 §12.5.5 (Algorithm 8.1:
//! the appearance's bounding box, transformed by its `/Matrix`, mapped onto `/Rect`). Hidden
//! annotations and replies are left alone (a reply is not shown on the page: [`is_reply`]);
//! links are kept (they have no ink and stay clickable). Flattened
//! comments take their pop-ups and replies with them; flattened widgets are removed from the
//! form's field tree. An annotation whose appearance cannot be drawn is not flattened: it stays
//! as it is, so no comment or field value is lost with nothing in its place.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use craft_pdf::cos::content::Matrix;
use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use crate::{EditError, check, n, page_list, place_tagged};

const HIDDEN: i64 = 2;
const NO_ROTATE: i64 = 16;
const NO_VIEW: i64 = 32;

/// A reply of type R: a markup annotation with an `/IRT` to the annotation it answers and an
/// `/RT` other than `/Group` (R is the default, so a missing, unknown or malformed `/RT` reads as
/// R, as the comment list reads it). It is shown in its comment's thread, never on the page
/// ("Interactive PDF processors shall not display replies to an annotation individually", ISO
/// 32000-2 Table 172), so flattening neither draws it nor builds it an appearance; it goes with
/// its comment. A `/RT /Group` member is part of its group's look and is flattened as any other
/// annotation. `/IRT` is a markup annotation's entry: a widget, link or pop-up with one is no
/// reply, and is flattened (or kept) as it would be without. Keep in step with hayro-interpret's
/// Skaf patch (81).
fn is_reply(doc: &Document, d: &Dict) -> bool {
    let Some(parent) = d.get(b"IRT") else { return false };
    if matches!(d.name(b"Subtype"), Some(b"Widget" | b"Link" | b"Popup")) {
        return false;
    }
    if d.get(b"RT").is_some_and(|entry| doc.resolve(entry).as_name() == Some(b"Group")) {
        return false;
    }
    doc.resolve(parent).as_dict().is_some()
}

fn fixed_numbers<const N: usize>(doc: &Document, entry: Option<&Object>) -> Option<[f64; N]> {
    let object = doc.resolve(entry?);
    let entries: &[Object; N] = object.as_array()?.as_slice().try_into().ok()?;
    let mut out = [0.0; N];
    for (number, entry) in out.iter_mut().zip(entries) {
        *number = doc.resolve(entry).as_f64()?;
    }
    Some(out)
}

fn flags(doc: &Document, annotation: &Dict) -> i64 {
    annotation.get(b"F").and_then(|entry| doc.resolve(entry).as_int()).unwrap_or(0)
}

/// The appearance stream to draw for an annotation, if it has one.
fn appearance(doc: &Document, annotation: &Dict) -> Option<ObjRef> {
    let appearances = doc.resolve(annotation.get(b"AP")?);
    let normal = appearances.as_dict()?.get(b"N")?;
    let resolved = doc.resolve(normal);
    if let Some(reference) = normal.as_ref().filter(|r| matches!(doc.get(*r).as_ref(), Object::Stream(_))) {
        return Some(reference);
    }
    let reference = resolved.as_dict()?.reference(annotation.name(b"AS")?)?;
    matches!(doc.get(reference).as_ref(), Object::Stream(_)).then_some(reference)
}

/// Whether a widget's field has a value: its `/V`, or the nearest one inherited through `/Parent`
/// (ISO 32000-2 §12.7.4.1). An empty string or array is no value. Past the depth limit the answer
/// is yes: a value that wasn't checked must not be removed.
fn has_value(doc: &Document, widget: &Dict) -> bool {
    fn value(doc: &Document, dict: &Dict) -> Option<bool> {
        let object = doc.resolve(dict.get(b"V")?);
        Some(match object.as_ref() {
            Object::Null => false,
            Object::String(text) => !text.to_text().is_empty(),
            Object::Array(entries) => !entries.is_empty(),
            _ => true,
        })
    }
    if let Some(found) = value(doc, widget) {
        return found;
    }
    let mut next = widget.reference(b"Parent");
    let mut seen = HashSet::new();
    for _ in 1..64 {
        let Some(reference) = next.filter(|r| seen.insert(*r)) else { return false };
        let parent = doc.get(reference);
        let Some(dict) = parent.as_dict() else { return false };
        if let Some(found) = value(doc, dict) {
            return found;
        }
        next = dict.reference(b"Parent");
    }
    next.is_some_and(|reference| seen.insert(reference) && doc.get(reference).as_dict().is_some())
}

/// Algorithm 8.1: the matrix that maps the form's bounding box onto the annotation rectangle.
fn placement(doc: &Document, form: &Dict, rect: [f64; 4]) -> Option<[f64; 6]> {
    let [x0, y0, x1, y1] = fixed_numbers(doc, form.get(b"BBox"))?;
    let matrix = fixed_numbers(doc, form.get(b"Matrix")).map_or(Matrix::IDENTITY, Matrix);
    let mut extent = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let (u, v) = matrix.apply(x, y);
        extent = [extent[0].min(u), extent[1].min(v), extent[2].max(u), extent[3].max(v)];
    }
    let [left, bottom, right, top] = extent;
    let (width, height) = (right - left, top - bottom);
    if width < 1e-9 || height < 1e-9 {
        return None;
    }
    let sx = (rect[2] - rect[0]) / width;
    let sy = (rect[3] - rect[1]) / height;
    Some([sx, 0.0, 0.0, sy, rect[0] - left * sx, rect[1] - bottom * sy])
}

/// `m` followed by a turn of `degrees` (the page's /Rotate) about the upper-left corner of
/// `rect`: a NoRotate annotation stays upright on a rotated page (ISO 32000-2 §12.5.3), its
/// upper-left corner where it was, which is how MuPDF and Poppler draw it.
fn upright(m: [f64; 6], degrees: i64, [left, _, _, top]: [f64; 4]) -> [f64; 6] {
    let [a, b, c, d, e, f] = m;
    match degrees.rem_euclid(360) {
        90 => [-b, a, -d, c, left + top - f, top - left + e],
        180 => [-a, -b, -c, -d, left * 2.0 - e, top * 2.0 - f],
        270 => [b, -a, d, -c, left - top + f, top + left - e],
        _ => m,
    }
}

#[derive(Clone, Copy)]
enum Which {
    /// Every comment and/or every form field.
    Comments { comments: bool, fields: bool },
    /// Fill & Sign text, marks and signatures only.
    FillSign,
}

fn selected(doc: &Document, d: &Dict, which: Which) -> bool {
    let subtype = d.name(b"Subtype").unwrap_or_default();
    match (which, subtype) {
        (Which::Comments { fields, .. }, b"Widget") => fields,
        (Which::Comments { comments: true, .. }, name) => std::str::from_utf8(name).is_ok_and(annot::is_comment_subtype),
        (Which::Comments { .. }, _) | (Which::FillSign, b"Widget" | b"Link" | b"Popup") => false,
        (Which::FillSign, _) => annot::is_fill_sign(doc, d),
    }
}

/// An XObject name that is not already on the page, so a later flatten cannot replace `PCFl0`.
fn xobject_name(names: &Dict, next: &mut u32) -> String {
    while let Some(after) = next.checked_add(1) {
        let name = format!("PCFl{next}");
        *next = after;
        if !names.contains(name.as_bytes()) {
            return name;
        }
    }
    format!("PCFl{}", names.len())
}

/// Copy usable property resources, including inherited resources supplied by the page model.
/// Invalid data must stay intact rather than being replaced while transferring membership.
fn properties(doc: &Document, page: &Dict) -> Option<Dict> {
    let resources = page.get(b"Resources").map(|entry| doc.resolve(entry));
    let properties = match resources.as_deref() {
        None => None,
        Some(Object::Dict(dict)) => dict.get(b"Properties").map(|entry| doc.resolve(entry)),
        _ => return None,
    };
    match properties.as_deref() {
        None => Some(Dict::default()),
        Some(Object::Dict(dict)) => Some(dict.clone()),
        _ => None,
    }
}

/// Validate an ISO 32000-1 §8.11.2.2 `/VE` visibility expression within recursion depth 16
/// and a shared node-visit `budget`.
fn valid_ve(doc: &Document, expr: &Object, depth: usize, remaining: &mut usize) -> bool {
    let mut stack = vec![(doc.resolve(expr), 0, depth)];
    let mut candidate = Some((expr.as_ref(), depth));
    loop {
        if let Some((reference, level)) = candidate.take() {
            if level > 16 || *remaining == 0 {
                return false;
            }
            *remaining -= 1;
            let Some((node, cursor, _)) = stack.last_mut() else { return false };
            if let Some(entries) = node.as_array() {
                let [operator, operands @ ..] = entries.as_slice() else { return false };
                let operator = doc.resolve(operator);
                if !matches!((operator.as_name(), operands), (Some(b"Not"), [_]) | (Some(b"And" | b"Or"), [_, ..])) {
                    return false;
                }
                *cursor = 1;
            } else {
                if level == 0 || !reference.is_some_and(|r| matches!(doc.get(r).as_ref(), Object::Dict(d) if d.name(b"Type") == Some(b"OCG"))) {
                    return false;
                }
                stack.pop();
            }
        } else {
            let Some((node, next, level)) = stack.last_mut() else { return true };
            if let Some(child) = node.as_array().and_then(|entries| entries.get(*next)) {
                let new_level = *level + 1;
                candidate = Some((child.as_ref(), new_level));
                let object = doc.resolve(child);
                *next += 1;
                stack.push((object, 0, new_level));
            } else {
                stack.pop();
            }
        }
    }
}

/// Validate an `/OCMD` dictionary's `/P` policy and `/VE` visibility expression, if present.
fn valid_ocmd(doc: &Document, d: &Dict) -> bool {
    const POLICIES: [&[u8]; 4] = [b"AllOn", b"AnyOn", b"AnyOff", b"AllOff"];
    let allowed = d.get(b"P").is_none_or(|entry| doc.resolve(entry).as_name().is_some_and(|name| POLICIES.contains(&name)));
    allowed && d.get(b"VE").is_none_or(|expression| valid_ve(doc, expression, 0, &mut 4096))
}

/// Preserve the stored value, not a reconstructed membership dictionary. A direct inline
/// dictionary lacks an indirect reference (ObjRef) to identify it in page resources, and an
/// OCMD with a malformed or overly deep `/VE` expression stays on the annotation.
fn transferable(doc: &Document, annotation: &Dict, usable_properties: bool) -> bool {
    let Some(entry) = annotation.get(b"OC") else { return true };
    if !usable_properties {
        return false;
    }
    let resolved = entry.as_ref().map(|_| doc.resolve(entry));
    let Object::Dict(membership) = resolved.as_deref().unwrap_or(entry) else { return false };
    match membership.name(b"Type") {
        Some(b"OCG") => resolved.is_some(),
        Some(b"OCMD") => valid_ocmd(doc, membership),
        _ => false,
    }
}

#[derive(Default)]
struct Retained {
    refs: HashSet<ObjRef>,
    inline: HashSet<usize>,
}

impl Retained {
    fn contains(&self, index: usize, entry: &Object) -> bool {
        self.inline.contains(&index) || entry.as_ref().is_some_and(|r| self.refs.contains(&r))
    }

    fn insert(&mut self, index: usize, entry: &Object) {
        if let Some(r) = entry.as_ref() {
            self.refs.insert(r);
        } else {
            self.inline.insert(index);
        }
    }
}

/// A page-local graph of replies and pop-ups keyed by their referenced parent.
#[derive(Default)]
struct AnnotationThreads {
    children: HashMap<ObjRef, Vec<AnnotationNode>>,
}

#[derive(Clone, Copy)]
enum AnnotationNode {
    Indirect(ObjRef),
    Inline(usize),
}

impl AnnotationNode {
    fn from_entry(slot: usize, entry: &Object) -> Self {
        entry.as_ref().map_or(Self::Inline(slot), Self::Indirect)
    }
}

impl AnnotationThreads {
    fn link(&mut self, annotation: &Dict, child: AnnotationNode, is_answer: bool) {
        if is_answer && let Some(parent) = annotation.reference(b"IRT") {
            self.children.entry(parent).or_default().push(child);
        }
        if annotation.name(b"Subtype") == Some(b"Popup")
            && let Some(parent) = annotation.reference(b"Parent")
        {
            self.children.entry(parent).or_default().push(child);
        }
    }

    fn close_over(&self, marked: &mut Retained, mut queue: Vec<ObjRef>) {
        while let Some(parent) = queue.pop() {
            for node in self.children.get(&parent).into_iter().flatten() {
                match node {
                    AnnotationNode::Indirect(reference) if marked.refs.insert(*reference) => queue.push(*reference),
                    AnnotationNode::Inline(slot) => {
                        marked.inline.insert(*slot);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Untransferable annotations retain their replies and pop-ups, including transitive replies.
fn retained_annotations(doc: &Document, list: &[Object], usable_properties: bool) -> Retained {
    let mut graph = AnnotationThreads::default();
    let mut marked = Retained::default();
    for (slot, entry) in list.iter().enumerate() {
        let object = doc.resolve(entry);
        let Some(dict) = object.as_dict() else { continue };
        if !transferable(doc, dict, usable_properties) {
            marked.insert(slot, entry);
        }
        graph.link(dict, AnnotationNode::from_entry(slot, entry), true);
    }
    let roots = marked.refs.iter().copied().collect();
    graph.close_over(&mut marked, roots);
    marked
}

/// A Properties resource name that is not already on the page or in `pending`.
fn property_name(names: &Dict, next: &mut u64) -> Option<String> {
    while let Some(after) = next.checked_add(1) {
        let name = format!("PCFlOC{next}");
        *next = after;
        if !names.contains(name.as_bytes()) {
            return Some(name);
        }
    }
    None
}

/// Flatten comments and/or form fields on `pages`. Returns how many annotations were merged
/// into page content.
pub fn flatten(doc: &mut Document, pages: &[usize], comments: bool, fields: bool) -> Result<usize, EditError> {
    flatten_which(doc, pages, Which::Comments { comments, fields })
}

/// Bake Fill & Sign text, marks and signatures into `pages` and remove those annotations.
/// Other comments, links and form fields stay. Returns how many appearances were drawn.
/// Does not modify the document when nothing matches.
pub fn flatten_fill_sign(doc: &mut Document, pages: &[usize]) -> Result<usize, EditError> {
    flatten_which(doc, pages, Which::FillSign)
}

/// The first annotation flattening would turn into page content with `?` in it, before anything
/// changes: one whose appearance Skaf drew with `?` for characters its fonts can't draw
/// (`fonts::UNDRAWN_MARK`: a form field's value, a comment's text), or a comment without
/// an appearance whose text the standard fonts can't draw. Its page (0-based), whether it is a
/// form field, and the character.
fn undrawn_on(doc: &Document, all: &[model::Page], pages: &[usize], which: Which) -> Option<(usize, bool, char)> {
    for &index in pages {
        let page = all.get(index)?;
        let object = page.dict.get(b"Annots").map(|entry| doc.resolve(entry));
        let Some(entries) = object.as_deref().and_then(Object::as_array) else { continue };
        let usable = properties(doc, &page.dict).is_some();
        let retained = retained_annotations(doc, entries, usable);
        for (_, entry) in entries.iter().enumerate().filter(|(slot, entry)| !retained.contains(*slot, entry)) {
            let object = doc.resolve(entry);
            let Some(dict) = object.as_dict() else { continue };
            if !flatten_visible(doc, dict, which, usable) {
                continue;
            }
            let widget = dict.name(b"Subtype") == Some(b"Widget");
            if let Some(ch) = fonts::undrawn_mark(dict) {
                return Some((index, widget, ch));
            }
            if !widget
                && appearance(doc, dict).is_none()
                && let Some((_, ch)) = annot::appearance::undrawable_text(dict)
            {
                return Some((index, false, ch));
            }
        }
    }
    None
}

fn flatten_visible(doc: &Document, dict: &Dict, which: Which, usable: bool) -> bool {
    flags(doc, dict) & (HIDDEN | NO_VIEW) == 0 && selected(doc, dict, which) && transferable(doc, dict, usable) && !is_reply(doc, dict)
}

/// Ensure comments without stored appearances have appearances generated before flattening.
fn prepare_appearances(doc: &mut Document, list: &[Object], which: Which, retained: &HashSet<ObjRef>, usable_properties: bool) {
    let mut seen = HashSet::new();
    let build: Vec<_> = list
        .iter()
        .filter_map(Object::as_ref)
        .filter(|r| !retained.contains(r) && seen.insert(*r))
        .filter(|r| {
            let object = doc.get(*r);
            object.as_dict().is_some_and(|dict| {
                dict.name(b"Subtype") != Some(b"Widget") && flatten_visible(doc, dict, which, usable_properties) && appearance(doc, dict).is_none()
            })
        })
        .collect();
    for reference in build {
        let _ = annot::set_appearance(doc, reference);
    }
}

/// Include replies and pop-ups below any annotation that was flattened.
fn take_threads(doc: &Document, list: &[Object], removed: &mut Retained, stays: impl Fn(usize, &Object) -> bool) {
    let mut graph = AnnotationThreads::default();
    for (slot, entry) in list.iter().enumerate().filter(|(slot, entry)| !stays(*slot, entry)) {
        let object = doc.resolve(entry);
        if let Some(dict) = object.as_dict() {
            graph.link(dict, AnnotationNode::from_entry(slot, entry), is_reply(doc, dict));
        }
    }
    let roots = removed.refs.iter().copied().collect();
    graph.close_over(removed, roots);
}

/// Runs [`flatten_in`] on a copy of `doc` (unchanged objects are shared) and keeps it only on
/// success, so a page refused part way leaves the pages before it as they were.
fn flatten_which(doc: &mut Document, pages: &[usize], which: Which) -> Result<usize, EditError> {
    let mut work = doc.clone();
    let drawn = flatten_in(&mut work, pages, which)?;
    *doc = work;
    Ok(drawn)
}

/// `page` with what its own dictionary holds now, after an edit: re-reading this one page,
/// where walking the whole page tree again for every flattened page would be quadratic.
/// Inherited attributes stay as they were collected, under the page's own entries.
fn refreshed(doc: &Document, page: &model::Page) -> model::Page {
    let stored = doc.get(page.obj);
    let mut dict = stored.as_dict().cloned().unwrap_or_default();
    for (key, value) in page.dict.iter() {
        if !dict.contains(key) {
            dict.set(key.clone(), value.clone());
        }
    }
    model::Page { obj: page.obj, dict }
}

fn flatten_in(doc: &mut Document, pages: &[usize], which: Which) -> Result<usize, EditError> {
    let tree = page_list(doc);
    check(pages, tree.len())?;
    if let Some((index, widget, ch)) = undrawn_on(doc, &tree, pages, which) {
        return Err(EditError::Invalid(format!(
            "can't flatten {} on page {}: it shows ? in place of \"{}\" (U+{:04X}), which its font can't draw, and flattening would make that permanent (nothing was flattened); change or remove that text first",
            if widget { "a form field" } else { "a comment" },
            index + 1,
            ch.escape_debug(),
            u32::from(ch)
        )));
    }

    let mut drawn = 0;
    let mut removed_widgets = HashSet::new();
    for &index in pages {
        let page = &tree[index];
        let Some(annots) = page.dict.get(b"Annots").map(|entry| doc.resolve(entry)) else { continue };
        let Some(entries) = annots.as_array() else { continue };
        let mut pass = FlattenedPage::new(doc, page, entries);
        prepare_appearances(doc, entries, which, &pass.retained.refs, pass.has_properties());
        for (slot, entry) in entries.iter().enumerate() {
            let object = doc.resolve(entry);
            let Some(annotation) = object.as_dict() else { continue };
            if pass.retained.contains(slot, entry) || !transferable(doc, annotation, pass.has_properties()) {
                pass.retained.insert(slot, entry);
                continue;
            }
            let flags = flags(doc, annotation);
            if flags & (HIDDEN | NO_VIEW) != 0 || !selected(doc, annotation, which) || is_reply(doc, annotation) {
                continue;
            }

            let widget = annotation.name(b"Subtype") == Some(b"Widget");
            let appearance = appearance(doc, annotation);
            let geometry = appearance.and_then(|reference| {
                let rect = fixed_numbers(doc, annotation.get(b"Rect")).map(|[x0, y0, x1, y1]| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])?;
                let form = doc.get(reference);
                let matrix = placement(doc, form.as_dict()?, rect)?;
                let matrix = if flags & NO_ROTATE == 0 { matrix } else { upright(matrix, pass.rotation, rect) };
                Some((reference, matrix))
            });
            match geometry {
                Some((reference, matrix)) => {
                    if !pass.paint(reference, matrix, annotation.get(b"OC")) {
                        pass.retained.insert(slot, entry);
                        continue;
                    }
                    drawn += 1;
                }
                None => {
                    let stays = appearance.is_none() && (!widget || has_value(doc, annotation));
                    if stays && let Some(reference) = entry.as_ref() {
                        pass.undrawn.insert(reference);
                    }
                    if !widget || stays {
                        continue;
                    }
                }
            }
            pass.removed.insert(slot, entry);
            if widget && let Some(reference) = entry.as_ref() {
                removed_widgets.insert(reference);
            }
        }
        pass.commit(doc, page, entries)?;
    }

    let unique: HashSet<_> = pages.iter().copied().collect();
    let sweep_orphans = matches!(which, Which::Comments { fields: true, .. }) && unique.len() == tree.len();
    if sweep_orphans || !removed_widgets.is_empty() {
        let on_page = sweep_orphans.then(|| {
            let mut referenced = HashSet::new();
            for page in page_list(doc) {
                let Some(annots) = page.dict.get(b"Annots").map(|entry| doc.resolve(entry)) else { continue };
                referenced.extend(annots.as_array().into_iter().flatten().filter_map(Object::as_ref));
            }
            referenced
        });
        prune_fields(doc, &removed_widgets, on_page.as_ref())?;
    }
    Ok(drawn)
}

struct FlattenedPage {
    content: String,
    resources: Dict,
    appearances: Dict,
    optional_content: Option<Dict>,
    wrote_oc: bool,
    rotation: i64,
    retained: Retained,
    removed: Retained,
    undrawn: HashSet<ObjRef>,
    next_xobject: u32,
    next_property: u64,
}

impl FlattenedPage {
    fn new(doc: &Document, page: &model::Page, entries: &[Object]) -> Self {
        let resources = crate::place::copied_dict(doc, &page.dict, b"Resources");
        let appearances = crate::place::copied_dict(doc, &resources, b"XObject");
        let optional_content = properties(doc, &page.dict);
        let rotation = page.dict.get(b"Rotate").and_then(|entry| doc.resolve(entry).as_int()).unwrap_or(0);
        Self {
            content: String::new(),
            resources,
            appearances,
            retained: retained_annotations(doc, entries, optional_content.is_some()),
            optional_content,
            wrote_oc: false,
            rotation,
            removed: Retained::default(),
            undrawn: HashSet::new(),
            next_xobject: 0,
            next_property: 0,
        }
    }

    fn has_properties(&self) -> bool {
        self.optional_content.is_some()
    }

    fn paint(&mut self, reference: ObjRef, matrix: [f64; 6], membership: Option<&Object>) -> bool {
        use std::fmt::Write;
        if let Some(membership) = membership {
            let Some(properties) = self.optional_content.as_mut() else { return false };
            let Some(name) = property_name(properties, &mut self.next_property) else { return false };
            let _ = writeln!(self.content, "/OC /{name} BDC");
            properties.set(name.into_bytes(), membership.clone());
            self.wrote_oc = true;
        }

        let name = xobject_name(&self.appearances, &mut self.next_xobject);
        let [a, b, c, d, e, f] = matrix.map(n);
        let _ = writeln!(self.content, "q {a} {b} {c} {d} {e} {f} cm /{name} Do Q");
        self.appearances.set(name.into_bytes(), Object::Ref(reference));
        if membership.is_some() {
            self.content.push_str("EMC\n");
        }
        true
    }

    fn commit(mut self, doc: &mut Document, page: &model::Page, entries: &[Object]) -> Result<(), EditError> {
        if self.removed.refs.is_empty() && self.removed.inline.is_empty() {
            return Ok(());
        }
        take_threads(doc, entries, &mut self.removed, |slot, entry| {
            self.retained.contains(slot, entry) || entry.as_ref().is_some_and(|reference| self.undrawn.contains(&reference))
        });
        let kept: Vec<_> = entries.iter().enumerate().filter(|(slot, entry)| !self.removed.contains(*slot, entry)).map(|(_, e)| e.clone()).collect();
        if !self.content.is_empty() {
            self.resources.set(b"XObject".to_vec(), Object::Dict(self.appearances));
            if self.wrote_oc
                && let Some(properties) = self.optional_content
            {
                self.resources.set(b"Properties".to_vec(), Object::Dict(properties));
            }
            doc.update_dict(page.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(self.resources)))?;
            place_tagged(doc, &refreshed(doc, page), "Flattened", self.content.into_bytes(), false)?;
        }

        let page_now = doc.get(page.obj);
        let indirect = page_now.as_dict().and_then(|dict| dict.reference(b"Annots")).filter(|reference| doc.get(*reference).as_array().is_some());
        if let Some(reference) = indirect {
            doc.set(reference, Object::Array(kept));
        } else {
            doc.update_dict(page.obj, |d| {
                if kept.is_empty() {
                    d.remove(b"Annots");
                } else {
                    d.set(b"Annots".to_vec(), Object::Array(kept));
                }
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// How many field-tree nodes `prune_fields` visited on this thread.
    pub(crate) static KEEP_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the field at `r` is a signature field: its `/FT`, or the nearest one up its `/Parent`
/// chain (field types are inherited). The walk stops after 64 parents, so a cycle ends.
fn is_signature_field(doc: &Document, start: ObjRef) -> bool {
    let mut reference = Some(start);
    for _ in 0..=64 {
        let Some(object) = reference.map(|reference| doc.get(reference)) else { break };
        let Some(field) = object.as_dict() else { break };
        if let Some(field_type) = field.get(b"FT").map(|entry| doc.resolve(entry))
            && let Some(name) = field_type.as_name()
        {
            return name == b"Sig";
        }
        reference = field.reference(b"Parent");
    }
    false
}

/// Remove flattened widgets from the AcroForm field tree, and fields left without widgets. With
/// `on_page`, also the widgets (fields without kids) that are on no page.
///
/// A widget that stays on its page (a hidden one, which is not drawn) stays a field. When its
/// field tree is one `/AcroForm /Fields` does not list (a form whose `/Fields` leaves fields out,
/// or that has none), viewers find it from the page all the same; its tree is pruned like the
/// listed ones, and what survives is listed, so the widget left on the page belongs to the form
/// and its tree no longer holds the widgets flattened away. A document with no form dictionary
/// gets one only to list such a field.
fn prune_fields(doc: &mut Document, widgets: &HashSet<ObjRef>, on_page: Option<&HashSet<ObjRef>>) -> Result<(), EditError> {
    let Some(root) = doc.root() else { return Ok(()) };
    let af = doc.get(root).as_dict().and_then(|d| d.get(b"AcroForm").cloned());
    let af_ref = af.as_ref().and_then(Object::as_ref);
    let existing = af.as_ref().map(|af| doc.resolve(af)).and_then(|af| af.as_dict().cloned());
    let had_form = existing.is_some();
    let mut af_dict = existing.unwrap_or_default();
    let fields = af_dict.get(b"Fields").map(|f| doc.resolve(f)).and_then(|f| f.as_array().cloned()).unwrap_or_default();
    let mut sweep = PruneFields { removed: widgets, on_page, known: HashMap::new() };
    let mut survivors: Vec<_> = fields.iter().filter(|field| field.as_ref().is_none_or(|r| sweep.keep(doc, r))).cloned().collect();
    // Then the trees of the widgets left on the pages that the listed ones did not reach.
    let unlisted: Vec<ObjRef> =
        widget_roots(doc, &sweep.known).into_iter().filter(|(_, top)| !sweep.known.contains_key(top)).map(|(_, top)| top).collect();
    let mut adopted = HashSet::new();
    for top in unlisted {
        if adopted.insert(top) && sweep.keep(doc, top) {
            survivors.push(Object::Ref(top));
        }
    }
    // And the trees whose widgets were all flattened, which neither reaches: they lose those
    // widgets too, and are not listed, as no widget of theirs is left on a page.
    let mut kids_of = HashMap::new();
    let drawn_tops: Vec<ObjRef> = widgets.iter().filter_map(|w| field_top(doc, *w, &mut kids_of)).collect();
    for top in drawn_tops {
        if !sweep.known.contains_key(&top) {
            sweep.keep(doc, top);
        }
    }
    // A field taken out of a kept parent's `/Kids` leaves `/Fields` as long as it was, and still
    // needs `/CO` and `/SigFlags` cleaned.
    let removed_any = sweep.known.values().any(|state| !state.survives());
    if survivors.len() == fields.len() && widgets.is_empty() && adopted.is_empty() && !removed_any {
        return Ok(()); // only looked for fields on no page, and there were none
    }
    if !had_form && survivors.is_empty() {
        return Ok(()); // no form, and no field left to list in one
    }
    // Every field left in the tree, however deep: `known` stops at the depth cutoff, so walk the
    // kept tree again from `/Fields`, each node once (a cycle ends where it began).
    let mut surviving: HashSet<ObjRef> = HashSet::new();
    let mut stack: Vec<ObjRef> = survivors.iter().filter_map(Object::as_ref).collect();
    while let Some(r) = stack.pop() {
        if widgets.contains(&r) || sweep.known.get(&r).is_some_and(|state| !state.survives()) || !surviving.insert(r) {
            continue;
        }
        let Some(d) = doc.get(r).as_dict().cloned() else { continue };
        if let Some(kids) = d.get(b"Kids").map(|k| doc.resolve(k)).and_then(|k| k.as_array().cloned()) {
            stack.extend(kids.iter().filter_map(Object::as_ref));
        }
    }
    af_dict.set(b"Fields".to_vec(), Object::Array(survivors));
    // #2670: the calculation order keeps only the fields that are left, and goes once it is empty.
    // Only the form's keys change: an indirect `/CO` or `/SigFlags` may be shared, so it is neither
    // freed (that would null the other references) nor rewritten (they would see the shorter
    // list). A shortened order is the form's own direct array; once nothing refers to the old
    // object, a full save leaves it out.
    if let Some(co_obj) = af_dict.get(b"CO").cloned() {
        let co_array = doc.resolve(&co_obj).as_array().cloned().unwrap_or_default();
        let before = co_array.len();
        let co_survivors: Vec<Object> = co_array.into_iter().filter(|item| item.as_ref().is_some_and(|r| surviving.contains(&r))).collect();
        if co_survivors.is_empty() {
            af_dict.remove(b"CO");
        } else if co_survivors.len() != before {
            af_dict.set(b"CO".to_vec(), Object::Array(co_survivors));
        }
    }
    // #2670: with no signature field left, the form no longer claims to hold signatures.
    if !surviving.iter().any(|&r| is_signature_field(doc, r)) {
        af_dict.remove(b"SigFlags");
    }
    match af_ref.filter(|_| had_form) {
        Some(r) => doc.set(r, Object::Dict(af_dict)),
        None => doc.update_dict(root, |d| d.set(b"AcroForm".to_vec(), Object::Dict(af_dict)))?,
    }
    Ok(())
}

struct PruneFields<'a> {
    removed: &'a HashSet<ObjRef>,
    on_page: Option<&'a HashSet<ObjRef>>,
    known: HashMap<ObjRef, FieldVisit>,
}

enum FieldVisit {
    Visiting,
    Settled(bool),
    DepthLimited { survives: bool, depth: usize },
}

impl FieldVisit {
    fn survives(&self) -> bool {
        match *self {
            Self::Visiting => true,
            Self::Settled(survives) | Self::DepthLimited { survives, .. } => survives,
        }
    }
}

#[derive(Clone, Copy)]
enum Pruned {
    Settled(bool),
    DepthLimited(bool),
}

impl Pruned {
    fn survives(self) -> bool {
        match self {
            Self::Settled(survives) | Self::DepthLimited(survives) => survives,
        }
    }
}

struct FieldFrame {
    reference: ObjRef,
    kids: std::sync::Arc<Object>,
    cursor: usize,
    kept: Vec<Object>,
    cut: bool,
}

impl PruneFields<'_> {
    fn open(&mut self, doc: &Document, reference: ObjRef, depth: usize) -> Result<FieldFrame, Pruned> {
        #[cfg(test)]
        KEEP_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
        if self.removed.contains(&reference) {
            return Err(Pruned::Settled(false));
        }
        if depth > 64 {
            return Err(Pruned::DepthLimited(true));
        }
        match self.known.get(&reference) {
            // A back edge keeps the visiting node but does not mark the parent's result as depth-limited.
            Some(FieldVisit::Visiting) => return Err(Pruned::Settled(true)),
            Some(FieldVisit::Settled(survives)) => return Err(Pruned::Settled(*survives)),
            Some(FieldVisit::DepthLimited { survives, depth: previous }) if depth >= *previous => {
                return Err(Pruned::DepthLimited(*survives));
            }
            _ => {}
        }
        let object = doc.get(reference);
        let Some(dict) = object.as_dict().filter(|dict| !matches!(dict.name(b"Type"), Some(b"Pages" | b"Page"))) else {
            self.known.insert(reference, FieldVisit::Settled(true));
            return Err(Pruned::Settled(true));
        };

        let kids = dict.get(b"Kids").map(|entry| doc.resolve(entry)).filter(|kids| kids.as_array().is_some());
        if let Some(kids) = kids {
            self.known.insert(reference, FieldVisit::Visiting);
            Ok(FieldFrame { reference, kids, cursor: 0, kept: Vec::new(), cut: false })
        } else {
            let survives = self.on_page.is_none_or(|on_page| on_page.contains(&reference));
            self.known.insert(reference, FieldVisit::Settled(survives));
            Err(Pruned::Settled(survives))
        }
    }

    fn keep(&mut self, doc: &mut Document, root: ObjRef) -> bool {
        let first = match self.open(doc, root, 0) {
            Ok(frame) => frame,
            Err(result) => return result.survives(),
        };
        let mut stack = vec![first];
        while let Some(frame) = stack.last_mut() {
            let entries = frame.kids.as_array().map_or(&[][..], Vec::as_slice);
            if let Some(child) = entries.get(frame.cursor) {
                let Some(reference) = child.as_ref() else {
                    frame.kept.push(child.clone());
                    frame.cursor += 1;
                    continue;
                };
                match self.open(doc, reference, stack.len()) {
                    Ok(frame) => stack.push(frame),
                    Err(result) => {
                        if let Some(frame) = stack.last_mut() {
                            frame.finish_child(reference, result);
                        }
                    }
                }
                continue;
            }

            let Some(frame) = stack.pop() else { break };
            let survives = !frame.kept.is_empty();
            if frame.kept.len() != frame.kids.as_array().map_or(0, Vec::len) {
                let _ = doc.update_dict(frame.reference, |dict| dict.set(b"Kids".to_vec(), Object::Array(frame.kept)));
            }
            let result = if frame.cut { Pruned::DepthLimited(survives) } else { Pruned::Settled(survives) };
            let visit = match result {
                Pruned::Settled(survives) => FieldVisit::Settled(survives),
                Pruned::DepthLimited(survives) => FieldVisit::DepthLimited { survives, depth: stack.len() },
            };
            self.known.insert(frame.reference, visit);
            if let Some(parent) = stack.last_mut() {
                parent.finish_child(frame.reference, result);
            } else {
                return survives;
            }
        }
        true
    }
}

impl FieldFrame {
    fn finish_child(&mut self, child: ObjRef, result: Pruned) {
        if result.survives() {
            self.kept.push(Object::Ref(child));
        }
        self.cut |= matches!(result, Pruned::DepthLimited(_));
        self.cursor += 1;
    }
}

/// Most `/Parent` links climbed from a widget to the top of its field tree.
const MAX_PARENT_DEPTH: usize = 64;

/// Each widget on the pages, with the top of its field tree (see [`field_top`]), in page order.
/// A widget whose climb does not reach a top is left out, and so is one in `known` (already
/// visited), which is not climbed.
fn widget_roots<V>(doc: &Document, known: &HashMap<ObjRef, V>) -> Vec<(ObjRef, ObjRef)> {
    let mut roots = Vec::new();
    let mut links = HashMap::new();
    for page in page_list(doc) {
        let Some(annots) = page.dict.get(b"Annots").map(|entry| doc.resolve(entry)) else { continue };
        let Some(entries) = annots.as_array() else { continue };
        for reference in entries.iter().filter_map(Object::as_ref).filter(|r| !known.contains_key(r)) {
            let object = doc.get(reference);
            if !object.as_dict().is_some_and(|dict| {
                dict.name(b"Subtype") == Some(b"Widget") && [b"FT".as_slice(), b"T", b"Parent"].iter().any(|key| dict.contains(key))
            }) {
                continue;
            }
            if let Some(root) = field_top(doc, reference, &mut links) {
                roots.push((reference, root));
            }
        }
    }
    roots
}

/// The top of a field tree, climbed from `node` through `/Parent`: the first node with no
/// `/Parent`. Each link counts only when the parent's `/Kids` lists the node climbed from (the
/// parent is "the field whose Kids array includes this field", ISO 32000-2 §12.7.4.1, Table 226).
/// `None` when the climb does not reach a top: a cycle, a link to something that is not a field
/// dictionary (a page-tree node is not one) or does not list the node, or more than
/// [`MAX_PARENT_DEPTH`] links.
///
/// `kids_of` holds the set of `/Kids` each parent listed when it was first climbed through, so a
/// parent with many widgets is read once per pass, not once per widget. It is only valid while
/// the document does not change.
fn field_top(doc: &Document, node: ObjRef, kids_of: &mut HashMap<ObjRef, HashSet<ObjRef>>) -> Option<ObjRef> {
    let mut current = node;
    let mut path = HashSet::new();
    for _ in 0..=MAX_PARENT_DEPTH {
        if !path.insert(current) {
            return None;
        }
        let object = doc.get(current);
        let Some(link) = object.as_dict()?.get(b"Parent").filter(|value| !matches!(value, Object::Null)) else {
            return Some(current);
        };
        let parent = link.as_ref()?;
        let children = match kids_of.entry(parent) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let parent = doc.get(parent);
                let parent = parent.as_dict()?;
                if matches!(parent.name(b"Type"), Some(b"Pages" | b"Page")) {
                    return None;
                }
                let list = doc.resolve(parent.get(b"Kids")?);
                entry.insert(list.as_array()?.iter().filter_map(Object::as_ref).collect())
            }
        };
        if !children.contains(&current) {
            return None;
        }
        current = parent;
    }
    None
}
