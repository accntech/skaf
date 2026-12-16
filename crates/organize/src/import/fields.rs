use super::copy::WIDGET_KEYS;
use super::{Dict, Document, HashMap, HashSet, ObjRef, Object, OrganizeError};

/// Rename the top-level fields about to be registered in `dst` whose fully-qualified names
/// (`parent.T.child`) are already taken, so each imported field stays its own field instead of
/// blurring into the destination's field of the same name (fields of one fully-qualified name
/// are one field). A colliding node's own `/T` becomes the first free `Name-1`, `Name-2`…
/// variant, so everything below it keeps its place in the tree. Returns what was renamed
/// (old fully-qualified name → new one), in order.
pub(super) fn resolve_field_conflicts(dst: &mut Document, fields: &[ObjRef]) -> Result<Vec<(String, String)>, OrganizeError> {
    let mut taken = taken_field_names(dst)?;
    let mut applied = Vec::new();
    for (object, partial, old, new) in plan_renames(dst, fields, &mut taken) {
        let label = craft_pdf::cos::PdfString::text(&partial);
        dst.update_dict(object, |dict| dict.set(b"T".to_vec(), label))?;
        applied.push((old, new));
    }
    Ok(applied)
}

/// What inserting `src` into `dst` would rename, in the incoming field order.
pub fn field_name_conflicts(dst: &Document, src: &Document) -> Vec<(String, String)> {
    match taken_field_names(dst) {
        Ok(mut names) => preview_renames(src, &mut names),
        Err(_) => Vec::new(),
    }
}

/// Predict each source's field renames with the names reserved by earlier sources.
pub fn combine_field_conflicts(sources: &[&Document]) -> Vec<Vec<(String, String)>> {
    let mut names = HashSet::new();
    sources.iter().map(|doc| preview_renames(doc, &mut names)).collect()
}

fn preview_renames(doc: &Document, names: &mut HashSet<String>) -> Vec<(String, String)> {
    let Ok(roots) = field_roots(doc) else { return Vec::new() };
    plan_renames(doc, &roots, names).into_iter().map(|(_, _, original, renamed)| (original, renamed)).collect()
}

/// Walk field trees `roots` in `doc` and plan the renames that would keep every name separate
/// from `taken`: each node's fully-qualified name joins `taken` (so a later field of the same
/// import collides with an earlier one), and a node already taken is renamed to the first free
/// variant of its own `/T`. Names are compared and renamed as decoded text, not as stored
/// bytes, so one name written in two encodings (PDFDocEncoding, UTF-16BE) is one name.
/// Read-only: returns (node, new `/T`, old name, new name). Cycle- and depth-safe.
fn plan_renames(doc: &Document, roots: &[ObjRef], taken: &mut std::collections::HashSet<String>) -> Vec<(ObjRef, String, String, String)> {
    let mut reserved = HashSet::new();
    visit_fields(doc, roots, |_, prefix, name| {
        let path = qualified_optional(prefix, name);
        if !name.is_empty() {
            reserved.insert(path.clone());
        }
        path
    });
    let mut planned = Vec::new();
    let mut next_suffix = HashMap::new();
    visit_fields(doc, roots, |reference, prefix, name| {
        if name.is_empty() {
            return prefix.to_owned();
        }
        let path = qualified(prefix, name);
        if taken.insert(path.clone()) {
            return path;
        }
        let next = next_suffix.entry(path.clone()).or_insert(1usize);
        loop {
            #[cfg(test)]
            crate::work(1);
            let local = format!("{name}-{next}");
            *next += 1;
            let full = qualified(prefix, &local);
            if !reserved.contains(&full) && taken.insert(full.clone()) {
                planned.push((reference, local, path, full.clone()));
                return full;
            }
        }
    });
    planned
}

/// Walk each field once in sibling order. The visitor returns the path its children inherit,
/// which lets rename planning see the same tree before and after changing a parent's name.
fn visit_fields(doc: &Document, roots: &[ObjRef], mut visit: impl FnMut(ObjRef, &str, &str) -> String) {
    fn branch(
        doc: &Document,
        fields: impl Iterator<Item = ObjRef>,
        prefix: &str,
        left: usize,
        seen: &mut HashSet<ObjRef>,
        visit: &mut impl FnMut(ObjRef, &str, &str) -> String,
    ) {
        for reference in fields.filter(|_| left > 0) {
            if !seen.insert(reference) {
                continue;
            }
            let object = doc.get(reference);
            let Some(dict) = object.as_dict() else { continue };
            let name = dict.get(b"T").and_then(|name| doc.resolve(name).as_string().map(|text| text.to_text())).unwrap_or_default();
            let path = visit(reference, prefix, &name);
            if let Some(kids) = dict.get(b"Kids").map(|kids| doc.resolve(kids))
                && let Some(kids) = kids.as_array()
            {
                branch(doc, kids.iter().filter_map(Object::as_ref), &path, left - 1, seen, visit);
            }
        }
    }
    branch(doc, roots.iter().copied(), "", 33, &mut HashSet::new(), &mut visit);
}

/// The field names in use in `dst`: every name in its form, and every name hanging only off a
/// page's widgets — a field the form never lists still owns its name.
fn taken_field_names(dst: &Document) -> Result<std::collections::HashSet<String>, OrganizeError> {
    let mut taken = HashSet::new();
    visit_fields(dst, &field_roots(dst)?, |_, prefix, name| {
        let path = qualified_optional(prefix, name);
        if !name.is_empty() {
            taken.insert(path.clone());
        }
        path
    });
    Ok(taken)
}

/// A document's field trees, wherever they are rooted: the `/AcroForm /Fields` entries, and
/// the fields behind widgets on pages (climbed to their root, for forms that never registered
/// them).
fn field_roots(doc: &Document) -> Result<Vec<ObjRef>, OrganizeError> {
    let mut roots = Vec::new();
    let mut found = HashSet::new();
    if let Some(catalog) = doc.root().map(|root| doc.get(root))
        && let Some(form) = catalog.as_dict().and_then(|dict| dict.get(b"AcroForm")).map(|object| doc.resolve(object))
        && let Some(fields) = form.as_dict().and_then(|dict| dict.get(b"Fields")).map(|object| doc.resolve(object))
    {
        roots.extend(fields.as_array().into_iter().flatten().filter_map(Object::as_ref).filter(|root| found.insert(*root)));
    }
    for page in crate::pages(doc)? {
        let leaf = doc.get(page.obj);
        let Some(annotations) = leaf.as_dict().and_then(|dict| dict.get(b"Annots")).map(|object| doc.resolve(object)) else { continue };
        for annotation in annotations.as_array().into_iter().flatten() {
            let Some(mut root) = annotation.as_ref() else { continue };
            let object = doc.resolve(annotation);
            let widget =
                object.as_dict().and_then(|dict| dict.get(b"Subtype")).is_some_and(|subtype| doc.resolve(subtype).as_name() == Some(b"Widget"));
            if !widget {
                continue;
            }
            let mut seen = HashSet::from([root]);
            for _ in 0..32 {
                let Some(parent) = doc.get(root).as_dict().and_then(|dict| dict.reference(b"Parent")) else { break };
                if !seen.insert(parent) || doc.get(parent).as_dict().is_none() {
                    break;
                }
                root = parent;
            }
            if found.insert(root) {
                roots.push(root);
            }
        }
    }
    Ok(roots)
}

/// `prefix.name`, or `name` at the top level.
fn qualified(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") }
}

/// The prefix a node's children hang under: its own name, when it has one.
fn qualified_optional(prefix: &str, name: &str) -> String {
    if name.is_empty() { prefix.to_string() } else { qualified(prefix, name) }
}

/// A field list may be direct or stand in its own indirect array.
struct Kids {
    holder: Option<ObjRef>,
    entries: Option<Vec<Object>>,
}

impl Kids {
    fn read(doc: &Document, field: ObjRef) -> Self {
        let object = doc.get(field);
        let stored = object.as_dict().and_then(|dict| dict.get(b"Kids"));
        let holder = stored.and_then(Object::as_ref);
        let entries = match holder {
            Some(reference) => doc.get(reference).as_array().cloned(),
            None => stored.and_then(Object::as_array).cloned(),
        };
        Self { holder, entries }
    }

    fn change(self, doc: &mut Document, field: ObjRef, change: impl FnOnce(Vec<Object>) -> Vec<Object>) -> Result<(), OrganizeError> {
        let entries = Object::Array(change(self.entries.unwrap_or_default()));
        if let Some(holder) = self.holder {
            doc.set(holder, entries);
        } else {
            doc.update_dict(field, |dict| dict.set(b"Kids".to_vec(), entries))?;
        }
        Ok(())
    }
}

pub(super) fn add_kid(dst: &mut Document, field: ObjRef, kid: ObjRef) -> Result<(), OrganizeError> {
    Kids::read(dst, field).change(dst, field, |mut entries| {
        entries.push(Object::Ref(kid));
        entries
    })
}

fn remove_kid(dst: &mut Document, field: ObjRef, kid: ObjRef) -> Result<(), OrganizeError> {
    let kids = Kids::read(dst, field);
    if !kids.entries.as_ref().is_some_and(|entries| entries.iter().any(|entry| entry.as_ref() == Some(kid))) {
        return Ok(());
    }
    kids.change(dst, field, |mut entries| {
        entries.retain(|entry| entry.as_ref() != Some(kid));
        entries
    })
}

/// Baya PDF patch (#1810): split a widget that doubles as its own field into a parent field
/// holding the field keys (name, value, flags…) and a widget child holding the annotation keys
/// (rectangle, appearance, page). The parent takes the widget's place among the top-level fields;
/// later copies of the page add widget children of it, so every page has its own widget and the
/// field stays one.
pub(super) fn split_own_field(dst: &mut Document, fields: &mut [ObjRef], widget: ObjRef) {
    let container = dst.get(widget);
    let Some(dict) = container.as_dict() else { return };
    let (mut field, mut child) = field_and_widget(dst, dict);
    field.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(widget)]));
    let parent = dst.add(field);
    child.set(b"Parent".to_vec(), Object::Ref(parent));
    dst.set(widget, Object::Dict(child));
    if let Some(entry) = fields.iter_mut().find(|reference| **reference == widget) {
        *entry = parent;
    }
}

/// A combined field/widget has two additional-action namespaces (ISO 32000-1 tables 194/196).
/// Partition them as well as the ordinary entries, including when copying a later widget.
pub(super) fn field_and_widget(doc: &Document, d: &Dict) -> (Dict, Dict) {
    let mut field = Dict::new();
    let mut widget = Dict::new();
    for (key, value) in d.iter() {
        if key == b"AA" {
            let action = doc.resolve(value);
            if let Some(actions) = action.as_dict() {
                let mut field_actions = Dict::new();
                let mut widget_actions = Dict::new();
                for (event, action) in actions.iter() {
                    let target = match event.as_slice() {
                        b"E" | b"X" | b"D" | b"U" | b"Fo" | b"Bl" | b"PO" | b"PC" | b"PV" | b"PI" => &mut widget_actions,
                        _ => &mut field_actions,
                    };
                    target.set(event.clone(), action.clone());
                }
                if !field_actions.is_empty() {
                    field.set(key.clone(), Object::Dict(field_actions));
                }
                if !widget_actions.is_empty() {
                    widget.set(key.clone(), Object::Dict(widget_actions));
                }
                continue;
            }
        }
        let target = if WIDGET_KEYS.contains(&key.as_slice()) { &mut widget } else { &mut field };
        target.set(key.clone(), value.clone());
    }
    (field, widget)
}

/// Add top-level fields to the destination's `/AcroForm /Fields` (creating the form if needed).
pub(super) fn register_fields(dst: &mut Document, fields: &[ObjRef]) -> Result<(), OrganizeError> {
    if fields.is_empty() {
        return Ok(());
    }
    let root = dst.root().ok_or(OrganizeError::NoPageTree)?;
    let catalog = dst.get(root).as_dict().cloned().ok_or(OrganizeError::NoPageTree)?;
    let (form_ref, mut form) = match catalog.get(b"AcroForm") {
        Some(Object::Ref(r)) => (Some(*r), dst.get(*r).as_dict().cloned().unwrap_or_default()),
        Some(Object::Dict(d)) => (None, d.clone()),
        _ => (None, Dict::new()),
    };
    let mut list = form_fields(dst, &form);
    let mut listed: HashSet<ObjRef> = list.iter().filter_map(Object::as_ref).collect();
    for f in fields {
        #[cfg(test)]
        crate::work(1);
        if listed.insert(*f) {
            list.push(Object::Ref(*f));
        }
    }
    form.set(b"Fields".to_vec(), Object::Array(list));
    match form_ref {
        Some(r) => dst.set(r, Object::Dict(form)),
        None => {
            let r = dst.add(form);
            dst.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Ref(r)))?;
        }
    }
    Ok(())
}

/// At most this many field nodes are read when matching copied widgets to their originals.
const MAX_FIELD_NODES: usize = 100_000;

/// Make the widgets on `page`, copied from a page of the same document, more widgets of the
/// fields they were copied from, so that each field stays one field, with one value shown on
/// every page (#1429: a page template spawned without renaming). A copied field is matched to
/// the field of the same fully-qualified name under the top-level fields the form listed before
/// the copy (`before`); the copies of the matched fields leave the form.
pub(crate) fn share_fields_with_originals(dst: &mut Document, page: ObjRef, before: &HashSet<ObjRef>) -> Result<(), OrganizeError> {
    let catalog = dst.root().ok_or(OrganizeError::NoPageTree)?;
    let root = dst.get(catalog);
    let stored = root.as_dict().and_then(|dict| dict.get(b"AcroForm"));
    let form_ref = stored.and_then(Object::as_ref);
    let form = stored.map(|value| dst.resolve(value));
    let mut list = form.as_deref().and_then(Object::as_dict).map_or_else(Vec::new, |dict| form_fields(dst, dict));

    struct Originals<'a> {
        doc: &'a Document,
        names: HashMap<String, ObjRef>,
        seen: HashSet<ObjRef>,
    }
    impl Originals<'_> {
        fn record(&mut self, node: ObjRef, path: &str, depth: usize) {
            if depth == 0 || self.seen.len() >= MAX_FIELD_NODES || !self.seen.insert(node) {
                return;
            }
            let object = self.doc.get(node);
            let Some(dict) = object.as_dict() else { return };
            let name = dict.get(b"T").and_then(|value| self.doc.resolve(value).as_string().map(|text| text.to_text()));
            let path = if let Some(name) = name.as_deref().filter(|name| !name.is_empty()) {
                std::borrow::Cow::Owned(qualified(path, name))
            } else {
                std::borrow::Cow::Borrowed(path)
            };
            if dict.contains(b"T") {
                self.names.entry(path.to_string()).or_insert(node);
            }
            if let Some(kids) = dict.get(b"Kids").map(|value| self.doc.resolve(value))
                && let Some(kids) = kids.as_array()
            {
                for child in kids.iter().rev().filter_map(Object::as_ref) {
                    self.record(child, &path, depth - 1);
                }
            }
        }
    }

    let mut originals = Originals { doc: dst, names: HashMap::new(), seen: HashSet::new() };
    for root in list.iter().rev().filter_map(Object::as_ref).filter(|root| before.contains(root)) {
        originals.record(root, "", 33);
    }
    let mut originals = originals.names;
    let object = dst.get(page);
    let annotations = object.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| dst.resolve(value));
    let widgets: Vec<_> = annotations
        .as_deref()
        .and_then(Object::as_array)
        .into_iter()
        .flatten()
        .filter_map(Object::as_ref)
        .filter(|&r| dst.get(r).as_dict().is_some_and(|dict| dict.name(b"Subtype") == Some(b"Widget")))
        .collect();
    let mut dispositions = HashMap::<ObjRef, (bool, bool)>::new();
    for widget in widgets {
        let object = dst.get(widget);
        let Some(dict) = object.as_dict() else { continue };
        let own_field = dict.contains(b"T");
        let prior_parent = dict.reference(b"Parent");
        let anchor = if own_field { Some(widget) } else { prior_parent };
        let Some((name, root)) = anchor.and_then(|node| name_and_top(dst, node)) else { continue };
        let progress = dispositions.entry(root).or_default();
        let Some(original) = originals.get_mut(&name) else {
            progress.1 = true;
            continue;
        };
        adopt_imported_widget(dst, &mut list, original, widget, dict, own_field, prior_parent)?;
        progress.0 = true;
    }
    list.retain(|entry| {
        let state = entry.as_ref().and_then(|reference| dispositions.get(&reference));
        state.is_none_or(|&(merged, still_has_widgets)| !merged || still_has_widgets)
    });
    if let Some(reference) = form_ref {
        dst.update_dict(reference, |form| form.set(b"Fields".to_vec(), Object::Array(list)))?;
    } else if form.is_some() {
        dst.update_dict(catalog, |root| {
            if let Some(Object::Dict(form)) = root.get_mut(b"AcroForm") {
                form.set(b"Fields".to_vec(), Object::Array(list));
            }
        })?;
    }
    Ok(())
}

fn adopt_imported_widget(
    doc: &mut Document,
    roots: &mut [Object],
    target: &mut ObjRef,
    copy: ObjRef,
    entry: &Dict,
    self_owned: bool,
    previous: Option<ObjRef>,
) -> Result<(), OrganizeError> {
    let current = doc.get(*target);
    if current.as_dict().is_some_and(|dict| dict.name(b"Subtype") == Some(b"Widget")) {
        let mut old_root = [*target];
        split_own_field(doc, &mut old_root, *target);
        let [parent] = old_root;
        replace_kid(doc, roots, *target, parent)?;
        *target = parent;
    }
    if let Some(previous) = previous {
        remove_kid(doc, previous, copy)?;
    }
    let mut annotation = if self_owned { field_and_widget(doc, entry).1 } else { entry.clone() };
    annotation.set(b"Parent".to_vec(), Object::Ref(*target));
    doc.set(copy, Object::Dict(annotation));
    add_kid(doc, *target, copy)?;
    Ok(())
}

/// The fully-qualified name of field `node` and its top-level field, climbing `/Parent` at most
/// 32 levels and never through a node twice.
fn name_and_top(doc: &Document, node: ObjRef) -> Option<(String, ObjRef)> {
    let mut visited = HashSet::new();
    let mut components = Vec::new();
    let mut object = node;
    for _ in 0..32 {
        if !visited.insert(object) {
            return None;
        }
        let field = doc.get(object);
        let dict = field.as_dict()?;
        if let Some(text) = dict.get(b"T").and_then(|value| doc.resolve(value).as_string().map(|value| value.to_text())) {
            components.push(text);
        }
        if let Some(parent) = dict.reference(b"Parent") {
            object = parent;
        } else {
            let capacity = components.iter().map(String::len).sum::<usize>() + components.len().saturating_sub(1);
            let mut name = String::with_capacity(capacity);
            for (index, component) in components.iter().rev().enumerate() {
                if index != 0 {
                    name.push('.');
                }
                name.push_str(component);
            }
            return Some((name, object));
        }
    }
    None
}

/// Put `new` where `old` was: among its parent field's `/Kids`, or among the form's top-level
/// `fields` when it has no parent.
fn replace_kid(dst: &mut Document, fields: &mut [Object], old: ObjRef, new: ObjRef) -> Result<(), OrganizeError> {
    let replace = |items: &mut [Object]| {
        for slot in items.iter_mut().filter(|item| item.as_ref() == Some(old)) {
            *slot = Object::Ref(new);
        }
    };
    if let Some(parent) = dst.get(new).as_dict().and_then(|dict| dict.reference(b"Parent")) {
        Kids::read(dst, parent).change(dst, parent, |mut kids| {
            replace(&mut kids);
            kids
        })?;
    } else {
        replace(fields);
    }
    Ok(())
}

fn form_fields(doc: &Document, form: &Dict) -> Vec<Object> {
    let source = form.get(b"Fields").map(|value| doc.resolve(value));
    source.as_deref().and_then(Object::as_array).cloned().unwrap_or_default()
}

/// The top-level fields `doc`'s form lists now, before an import adds its own.
pub(crate) fn listed_fields(doc: &Document) -> HashSet<ObjRef> {
    let root = doc.root().map(|root| doc.get(root));
    let form = root.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"AcroForm")).map(|value| doc.resolve(value));
    form.as_deref()
        .and_then(Object::as_dict)
        .and_then(|dict| dict.get(b"Fields"))
        .map(|value| doc.resolve(value))
        .as_deref()
        .and_then(Object::as_array)
        .into_iter()
        .flatten()
        .filter_map(Object::as_ref)
        .collect()
}

#[cfg(test)]
mod template_tests {
    use std::sync::Arc;

    use super::*;

    fn doc(bodies: &[&str]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, b) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{b}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).as_bytes());
        Document::open(Arc::new(out)).expect("opens")
    }

    /// `/Kids` held in an array object of its own loses the kid; `/Kids` pointing at something
    /// that isn't an array (here a font) is never overwritten.
    #[test]
    fn removing_a_kid_rewrites_only_an_array() {
        let mut d = doc(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
            "<< /T (G) /Kids 4 0 R >>",
            "[6 0 R 7 0 R]",
            "<< /T (H) /Kids 8 0 R >>",
            "<< /T (a) /Parent 3 0 R >>",
            "<< /T (b) /Parent 3 0 R >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        ]);
        remove_kid(&mut d, ObjRef::new(3, 0), ObjRef::new(6, 0)).unwrap();
        assert_eq!(d.get(ObjRef::new(4, 0)).as_array().cloned(), Some(vec![Object::Ref(ObjRef::new(7, 0))]));
        remove_kid(&mut d, ObjRef::new(5, 0), ObjRef::new(6, 0)).unwrap();
        assert_eq!(d.get(ObjRef::new(8, 0)).as_dict().and_then(|f| f.name(b"Type")), Some(&b"Font"[..]), "the font is untouched");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn build(bodies: &[&str]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, b) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{b}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).as_bytes());
        Document::open(Arc::new(out)).expect("opens")
    }

    #[test]
    fn renaming_colliding_field_does_not_steal_later_sibling_name() {
        let dst = build(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (item) /Rect [0 0 10 10] >>",
        ]);
        let src = build(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R] >> >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (item) /Rect [0 0 10 10] >>",
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (item-1) /Rect [0 20 10 30] >>",
        ]);
        // Only "item" collides with dst; "item-1" in src is already unique and must not be stolen.
        assert_eq!(field_name_conflicts(&dst, &src), [("item".to_string(), "item-2".to_string())]);
    }

    #[test]
    fn field_roots_keeps_widget_with_dangling_parent_or_indirect_subtype() {
        let dst = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
            "<< /Type /Annot /Subtype 5 0 R /FT /Tx /T (orphan) /Parent 99 0 R /Rect [0 0 10 10] >>",
            "/Widget",
        ]);
        let src = build(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (orphan) /Rect [0 0 10 10] >>",
        ]);
        assert_eq!(field_name_conflicts(&dst, &src), [("orphan".to_string(), "orphan-1".to_string())]);
    }
}
