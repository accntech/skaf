use super::{Dict, Document, Field, FormError, ObjRef, Object, PdfString, invalid};

/// The AcroForm dictionary's reference, creating the form (with `/Helv` in `/DR`) if needed.
pub(crate) fn ensure_form(doc: &mut Document) -> Result<ObjRef, FormError> {
    let root = doc.root().ok_or(FormError::NoForm)?;
    let existing = doc.get(root);
    let slot = existing.as_dict().and_then(|dict| dict.get(b"AcroForm"));
    let reference = match slot {
        Some(Object::Ref(reference)) if doc.get(*reference).as_dict().is_some() => *reference,
        other => {
            let form = other.and_then(Object::as_dict).cloned().unwrap_or_default();
            let reference = doc.add(form);
            doc.update_dict(root, |dict| dict.set(b"AcroForm".to_vec(), Object::Ref(reference)))?;
            reference
        }
    };
    let object = doc.get(reference);
    let mut form = object.as_dict().cloned().unwrap_or_default();
    let empty = Object::Array(Vec::new());
    let da = Object::String(PdfString::literal(b"/Helv 0 Tf 0 g".to_vec()));
    for (key, value) in [(b"Fields".as_slice(), empty), (b"DA", da)] {
        if !form.contains(key) {
            form.set(key.to_vec(), value);
        }
    }
    let (resources, mut fonts) = form_fonts(doc, &form);
    let mut changed = inline_fonts_as_objects(doc, &mut fonts);
    for (resource, base) in [("Helv", "Helvetica"), ("TiRo", "Times-Roman"), ("Cour", "Courier")] {
        if !fonts.contains(resource.as_bytes()) {
            let mut font = Dict::new();
            for (key, value) in [(b"Type".as_slice(), "Font"), (b"Subtype", "Type1"), (b"BaseFont", base), (b"Encoding", "WinAnsiEncoding")] {
                font.set(key.to_vec(), Object::name(value));
            }
            fonts.set(resource.as_bytes().to_vec(), Object::Ref(doc.add(font)));
            changed = true;
        }
    }
    if changed {
        store_form_fonts(doc, &mut form, resources, fonts);
    }
    if changed || object.as_dict() != Some(&form) {
        doc.set(reference, Object::Dict(form));
    }
    Ok(reference)
}

/// The form dictionary's `/DR` and its `/Font` dictionary, resolved (empty where missing).
fn form_fonts(doc: &Document, form: &Dict) -> (Dict, Dict) {
    let Some(raw) = form.get(b"DR") else { return (Dict::new(), Dict::new()) };
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    let Some(resources) = resolved.as_deref().unwrap_or(raw).as_dict() else { return (Dict::new(), Dict::new()) };
    let fonts = resources.get(b"Font").and_then(|raw| {
        let resolved = raw.as_ref().map(|_| doc.resolve(raw));
        resolved.as_deref().unwrap_or(raw).as_dict().cloned()
    });
    (resources.clone(), fonts.unwrap_or_default())
}

/// Each /DR font its own object: Acrobat, redrawing a text field after it is typed in, shows
/// nothing when the font is a dictionary written inline in /DR (#3441). Fonts written inline
/// (by an earlier save, or another writer) become objects saying the same; a font that is an
/// object already, or an entry that isn't a dictionary, is left alone. Whether any changed.
fn inline_fonts_as_objects(doc: &mut Document, fonts: &mut Dict) -> bool {
    let keys: Vec<_> = fonts.iter().filter(|(_, font)| font.as_dict().is_some()).map(|(name, _)| name.clone()).collect();
    let changed = !keys.is_empty();
    for name in &keys {
        if let Some(font) = fonts.get_mut(name) {
            let dict = match std::mem::replace(font, Object::Null) {
                Object::Dict(value) => value,
                Object::Stream(value) => value.dict,
                other => {
                    *font = other;
                    continue;
                }
            };
            *font = Object::Ref(doc.add(Object::Dict(dict)));
        }
    }
    changed
}

/// Write `fonts` back as the `/DR /Font` of the form dictionary `af`. An indirect `/DR` or
/// `/Font` stays the object it is.
fn store_form_fonts(doc: &mut Document, form: &mut Dict, mut resources: Dict, fonts: Dict) {
    write_resource(doc, &mut resources, b"Font", fonts);
    write_resource(doc, form, b"DR", resources);
}

fn write_resource(doc: &mut Document, parent: &mut Dict, name: &[u8], child: Dict) {
    let object = Object::Dict(child);
    if let Some(existing) = parent.reference(name) {
        doc.set(existing, object);
    } else {
        parent.set(name.to_vec(), object);
    }
}

/// Filling a field: the form's inline `/DR` fonts become objects (see
/// [`inline_fonts_as_objects`]), so a form an earlier version of Baya PDF made works in Acrobat
/// once it has been filled here too (#3441). Only the font storage changes; nothing is added.
/// Not in a form a signature covers: there the file stays as the signer saw it, apart from the
/// value itself.
pub(crate) fn form_fonts_as_objects(doc: &mut Document, all: &[crate::Field]) -> Result<(), FormError> {
    if all.iter().filter(|field| field.kind == crate::FieldKind::Signature).any(|field| holds_value(doc, field.obj)) {
        return Ok(());
    }
    let Some(root) = doc.root() else { return Ok(()) };
    let catalog = doc.get(root);
    let Some(entry) = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm")) else { return Ok(()) };
    let reference = entry.as_ref();
    let resolved = reference.map(|reference| doc.get(reference));
    let Some(form) = resolved.as_deref().unwrap_or(entry).as_dict() else { return Ok(()) };
    let (resources, mut fonts) = form_fonts(doc, form);
    if !inline_fonts_as_objects(doc, &mut fonts) {
        return Ok(());
    }

    let mut replacement = form.clone();
    store_form_fonts(doc, &mut replacement, resources, fonts);
    if let Some(reference) = reference {
        doc.set(reference, Object::Dict(replacement));
    } else {
        doc.update_dict(root, |dict| dict.set(b"AcroForm".to_vec(), Object::Dict(replacement)))?;
    }
    Ok(())
}

/// Whether `d` has a non-null entry `key` (a `null` entry is absent per ISO 32000-2 §7.3.9).
fn dict_has(doc: &Document, d: &Dict, key: &[u8]) -> bool {
    d.get(key).is_some_and(|v| !matches!(*doc.resolve(v), Object::Null))
}

/// Whether the field `r`, or the nearest ancestor that has one, holds a `/V` (the entry is
/// inheritable, ISO 32000-2 §12.7.4). The `/Parent` chain is followed at most 64 deep, as deep
/// as the field walk goes, so a cyclic chain ends.
fn holds_value(doc: &Document, field: ObjRef) -> bool {
    let mut visited = [field; 65];
    let mut reference = field;
    for depth in 0..visited.len() {
        if visited[..depth].contains(&reference) {
            break;
        }
        visited[depth] = reference;
        let field = doc.get(reference);
        let Some(field) = field.as_dict() else { break };
        if dict_has(doc, field, b"V") {
            return true;
        }
        let Some(parent) = field.reference(b"Parent") else { break };
        reference = parent;
    }
    false
}

pub(super) fn add_to_page(doc: &mut Document, page: ObjRef, widget: ObjRef) -> Result<(), FormError> {
    append_annotations(doc, page, &[Object::Ref(widget)])
}

pub(super) fn append_annotations(doc: &mut Document, page: ObjRef, widgets: &[Object]) -> Result<(), FormError> {
    let object = doc.get(page);
    let current = object.as_dict().and_then(|dict| dict.get(b"Annots"));
    let indirect = current.and_then(Object::as_ref).map(|reference| (reference, doc.get(reference)));
    if let Some((reference, value)) = indirect
        && let Some(original) = value.as_array()
    {
        let mut updated = Vec::with_capacity(original.len() + widgets.len());
        updated.extend_from_slice(original);
        updated.extend_from_slice(widgets);
        doc.set(reference, Object::Array(updated));
    } else {
        let original = current.and_then(Object::as_array).map_or(&[][..], Vec::as_slice);
        let mut updated = Vec::with_capacity(original.len() + widgets.len());
        updated.extend_from_slice(original);
        updated.extend_from_slice(widgets);
        doc.update_dict(page, |dict| dict.set(b"Annots".to_vec(), Object::Array(updated)))?;
    }
    Ok(())
}

pub(super) fn add_to_fields(doc: &mut Document, form: ObjRef, field: ObjRef) -> Result<(), FormError> {
    let mut entries = list_of(doc, form, b"Fields");
    entries.push(Object::Ref(field));
    let form_object = doc.get(form);
    if form_object.as_dict().is_some() {
        doc.update_dict(form, |dict| dict.set(b"Fields".to_vec(), Object::Array(entries)))?;
    } else {
        let mut replacement = Dict::new();
        replacement.set(b"Fields".to_vec(), Object::Array(entries));
        doc.set(form, Object::Dict(replacement));
    }
    Ok(())
}

/// The most parts a dotted field name may have ("a.b.c" has three).
const MAX_NAME_PARTS: usize = 32;

/// The field attributes a field inherits from its parents (ISO 32000-2 §12.7.4.1, §12.7.5.2).
const INHERITED_KEYS: [&[u8]; 8] = [b"FT", b"Ff", b"V", b"DV", b"DA", b"Q", b"MaxLen", b"Opt"];

/// The parts of a full field name: `a.b` is the field `b` under the parent field `a`, since a
/// field's own (partial) name can't contain a period (ISO 32000-2 §12.7.4.2) (#2696).
pub(super) fn name_parts(name: &str) -> Result<Vec<&str>, FormError> {
    let mut parts = Vec::new();
    let mut empty = false;
    for part in name.split('.') {
        if parts.len() == MAX_NAME_PARTS {
            return invalid(format!("field names can have at most {MAX_NAME_PARTS} parts"));
        }
        empty |= part.trim().is_empty();
        parts.push(part);
    }
    if empty {
        return invalid("field names can't be empty, or have an empty part between periods");
    }
    Ok(parts)
}

/// Why the full name `name` can't be used beside the field named `other`, if it can't: the
/// same name, or one inside the other (a field that has a value can't also hold fields).
pub(super) fn clash(name: &str, other: &str) -> Option<String> {
    use std::cmp::Ordering;

    let (prefix, full) = match name.len().cmp(&other.len()) {
        Ordering::Equal if name == other => return Some(format!("a field named {name:?} already exists")),
        Ordering::Equal => return None,
        Ordering::Less => (name, other),
        Ordering::Greater => (other, name),
    };
    full.strip_prefix(prefix).filter(|remaining| remaining.starts_with('.')).map(|_| format!("{name:?} can't be used beside the field {other:?}"))
}

/// The array `key` of `holder` (`/Fields` of the form, `/Kids` of a field).
pub(super) fn list_of(doc: &Document, holder: ObjRef, key: &[u8]) -> Vec<Object> {
    array_at(doc, holder, key).as_deref().and_then(Object::as_array).cloned().unwrap_or_default()
}

fn array_at(doc: &Document, holder: ObjRef, key: &[u8]) -> Option<std::sync::Arc<Object>> {
    let object = doc.get(holder);
    Some(doc.resolve(object.as_dict()?.get(key)?))
}

/// Add `field` to `parent`'s `/Kids`, or to the form's `/Fields` at the top.
fn link(doc: &mut Document, form: ObjRef, owner: Option<ObjRef>, field: ObjRef) -> Result<(), FormError> {
    if let Some(parent) = owner {
        let mut children = list_of(doc, parent, b"Kids");
        children.push(Object::Ref(field));
        doc.update_dict(parent, |dict| dict.set(b"Kids".to_vec(), Object::Array(children)))?;
        Ok(())
    } else {
        add_to_fields(doc, form, field)
    }
}

/// The node named `name` (its own `/T`) directly under `parent`, or at the top of the form.
pub(super) fn child_named(doc: &Document, af: ObjRef, parent: Option<ObjRef>, name: &str) -> Option<ObjRef> {
    let (holder, key): (_, &[u8]) = parent.map_or((af, b"Fields"), |node| (node, b"Kids"));
    let array = array_at(doc, holder, key)?;
    array.as_array()?.iter().filter_map(Object::as_ref).find(|&reference| {
        let object = doc.get(reference);
        object.as_dict().and_then(|dict| dict.get(b"T")).is_some_and(|stored| crate::text_of(&doc.resolve(stored)).as_deref() == Some(name))
    })
}

/// The values a parent field passes to the fields under it that can't be turned off by giving
/// the field a neutral one of its own, as `/Ff` and `/Q` can.
const PASSED_VALUES: [&[u8]; 3] = [b"V", b"DV", b"MaxLen"];

/// Whether `field` may go in the field tree under the full name `parts`, changing nothing. The
/// field list holds only terminal fields, so a parent left empty by a move isn't in it: a node
/// of the same name there is found here.
/// `inherited` is what the field will hold as its own before it moves (see [`inherited`]).
pub(super) fn check_place(doc: &Document, af: ObjRef, field: ObjRef, parts: &[&str], inherited: &Dict) -> Result<(), FormError> {
    placement_in_tree(doc, af, field, parts, Some(inherited)).map(|_| ())
}

struct TreePlacement {
    parent: Option<ObjRef>,
    existing: usize,
    inherits_style: bool,
}

fn placement_in_tree(doc: &Document, form: ObjRef, field: ObjRef, parts: &[&str], inherited: Option<&Dict>) -> Result<TreePlacement, FormError> {
    let Some((leaf, parents)) = parts.split_last() else { return invalid("field names can't be empty") };
    let source = doc.get(field);
    let supplied = PASSED_VALUES.map(|key| {
        inherited
            .and_then(|dict| dict.get(key))
            .or_else(|| source.as_dict().and_then(|dict| dict.get(key)))
            .is_some_and(|value| !matches!(doc.resolve(value).as_ref(), Object::Null))
    });
    let mut placement = TreePlacement { parent: None, existing: 0, inherits_style: false };
    for part in parents {
        let Some(parent) = child_named(doc, form, placement.parent, part) else { return Ok(placement) };
        let object = doc.get(parent);
        if let Some(dict) = object.as_dict() {
            if PASSED_VALUES.into_iter().zip(supplied).any(|(key, owned)| !owned && dict_has(doc, dict, key)) {
                return invalid(format!("{part:?} holds a value for the fields under it, so {:?} can't be put there", parts.join(".")));
            }
            placement.inherits_style |= dict_has(doc, dict, b"Ff") || dict_has(doc, dict, b"Q");
        }
        placement.existing += 1;
        placement.parent = Some(parent);
    }
    if child_named(doc, form, placement.parent, leaf).is_some() {
        return invalid(format!("a field named {:?} already exists", parts.join(".")));
    }
    Ok(placement)
}

/// Put `field` in the field tree under the full name `parts`, creating the missing parents.
pub(super) fn attach(doc: &mut Document, form: ObjRef, field: ObjRef, parts: &[&str]) -> Result<(), FormError> {
    let Some((leaf, parents)) = parts.split_last() else { return invalid("field names can't be empty") };
    let TreePlacement { mut parent, existing, inherits_style } = placement_in_tree(doc, form, field, parts, None)?;
    for &part in &parents[existing..] {
        let mut group = Dict::new();
        group.set(b"T".to_vec(), PdfString::text(part));
        group.set(b"Kids".to_vec(), Object::Array(Vec::new()));
        if let Some(parent) = parent {
            group.set(b"Parent".to_vec(), Object::Ref(parent));
        }
        let reference = doc.add(Object::Dict(group));
        link(doc, form, parent, reference)?;
        parent = Some(reference);
    }

    doc.update_dict(field, |dict| {
        dict.set(b"T".to_vec(), PdfString::text(leaf));
        if let Some(parent) = parent {
            dict.set(b"Parent".to_vec(), Object::Ref(parent));
        } else {
            dict.remove(b"Parent");
        }
        if inherits_style {
            for key in [b"Ff".as_slice(), b"Q"] {
                if !dict.contains(key) {
                    dict.set(key.to_vec(), Object::Int(0));
                }
            }
        }
    })?;
    link(doc, form, parent, field)
}

/// What `field` inherits from its parents and doesn't hold itself, changing nothing.
pub(super) fn inherited(doc: &Document, field: ObjRef) -> Dict {
    let object = doc.get(field);
    let Some(own) = object.as_dict() else { return Dict::new() };
    let mut missing = INHERITED_KEYS.map(|key| !dict_has(doc, own, key));
    let mut out = Dict::new();
    for ancestor in ancestors(doc, field) {
        let Some(dict) = ancestor.as_dict() else { break };
        for (key, missing) in INHERITED_KEYS.into_iter().zip(&mut missing) {
            if *missing && let Some(value) = dict.get(key).filter(|value| !matches!(doc.resolve(value).as_ref(), Object::Null)) {
                out.set(key.to_vec(), value.clone());
                *missing = false;
            }
        }
        if !missing.contains(&true) {
            break;
        }
    }
    let effective = |key: &[u8]| own.get(key).filter(|value| !matches!(doc.resolve(value).as_ref(), Object::Null)).or_else(|| out.get(key));
    let button = effective(b"FT").is_some_and(|value| doc.resolve(value).as_name() == Some(b"Btn"));
    let flags = effective(b"Ff").and_then(|value| doc.resolve(value).as_int()).and_then(|value| u32::try_from(value).ok()).unwrap_or(0);
    if !button || flags & crate::flags::PUSH_BUTTON != 0 {
        out.remove(b"Opt");
    }
    out
}

fn ancestors(doc: &Document, field: ObjRef) -> impl Iterator<Item = std::sync::Arc<Object>> + '_ {
    let mut parent = doc.get(field).as_dict().and_then(|dict| dict.reference(b"Parent"));
    let mut seen = std::collections::HashSet::new();
    std::iter::from_fn(move || {
        let reference = parent.take().filter(|reference| seen.len() <= 64 && seen.insert(*reference))?;
        let current = doc.get(reference);
        parent = current.as_dict()?.reference(b"Parent");
        Some(current)
    })
}

/// Whether an ancestor of `field` has an effective entry for `key`.
pub(crate) fn ancestor_sets(doc: &Document, field: ObjRef, key: &[u8]) -> bool {
    ancestors(doc, field).any(|ancestor| ancestor.as_dict().is_some_and(|dict| dict_has(doc, dict, key)))
}

/// Copy onto `field` what it inherits (`add`, from [`inherited`]), so it keeps it when it moves.
pub(super) fn own_inherited(doc: &mut Document, field: ObjRef, add: &Dict) -> Result<(), FormError> {
    if add.is_empty() {
        return Ok(());
    }
    doc.update_dict(field, |dict| {
        for (name, inherited) in add.iter() {
            if dict.get(name) != Some(inherited) {
                dict.set(name.clone(), inherited.clone());
            }
        }
    })?;
    Ok(())
}

/// Take `field` out of the field tree: from its parent's `/Kids`, or from `/Fields`.
pub(super) fn detach(doc: &mut Document, field: ObjRef) -> Result<(), FormError> {
    let prune = |doc: &Document, owner: &Dict, key: &[u8]| {
        let removed = owner.get(key).and_then(|raw| {
            let array = doc.resolve(raw);
            let array = array.as_array()?;
            Some(array.iter().filter(|child| child.as_ref() != Some(field)).cloned().collect())
        });
        Object::Array(removed.unwrap_or_default())
    };

    let parent = doc.get(field).as_dict().and_then(|dict| dict.reference(b"Parent"));
    if let Some(parent) = parent {
        let node = doc.get(parent);
        if let Some(dict) = node.as_dict() {
            let updated = prune(doc, dict, b"Kids");
            doc.update_dict(parent, |dict| dict.set(b"Kids".to_vec(), updated))?;
        }
        return Ok(());
    }

    let root = doc.root().ok_or(FormError::NoForm)?;
    let catalog = doc.get(root);
    match catalog.as_dict().and_then(|dict| dict.get(b"AcroForm")) {
        Some(Object::Ref(reference)) => {
            let form = doc.get(*reference);
            if let Some(form) = form.as_dict() {
                let fields = prune(doc, form, b"Fields");
                doc.update_dict(*reference, |dict| dict.set(b"Fields".to_vec(), fields))?;
            }
        }
        Some(Object::Dict(form)) => {
            let fields = prune(doc, form, b"Fields");
            let mut updated = form.clone();
            updated.set(b"Fields".to_vec(), fields);
            doc.update_dict(root, |dict| dict.set(b"AcroForm".to_vec(), Object::Dict(updated)))?;
        }
        _ => {}
    }
    Ok(())
}

/// The first free "<base>N" name: not a field's, and not held by a node at the top of the field
/// tree (`held`), such as a parent field left empty by a move, which isn't in `existing`.
pub(super) fn free_name(existing: &[Field], held: &[String], base: &str) -> String {
    let mut occupied = std::collections::HashSet::new();
    for name in existing.iter().map(|field| field.name.as_str()) {
        if let Some(rest) = name.strip_prefix(base) {
            occupied.insert(rest.split_once('.').map_or(rest, |(head, _)| head));
        }
    }
    occupied.extend(held.iter().filter_map(|name| name.strip_prefix(base)));
    let mut suffix = 1usize;
    loop {
        let text = suffix.to_string();
        if !occupied.contains(text.as_str()) {
            return format!("{base}{text}");
        }
        suffix += 1;
    }
}

/// The own names (`/T`) of the nodes in the form's `/Fields`, changing nothing.
pub(super) fn top_names(doc: &Document) -> Vec<String> {
    let Some(form) = crate::read::acroform_object(doc) else { return Vec::new() };
    let Some(form) = form.as_dict() else { return Vec::new() };
    let Some(roots) = form.get(b"Fields").map(|raw| doc.resolve(raw)) else { return Vec::new() };
    roots
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|raw| {
            let object = raw.as_ref().map(|_| doc.resolve(raw));
            let own = object.as_deref().unwrap_or(raw).as_dict()?.get(b"T")?;
            crate::text_of(&doc.resolve(own))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// /Opt is inheritable only for check boxes and radio buttons, using effective FT/Ff.
    #[test]
    fn inherited_options_are_limited_to_checkboxes_and_radios() {
        for (ft, flags, expected) in
            [("Btn", 0, true), ("Btn", crate::flags::RADIO, true), ("Btn", crate::flags::PUSH_BUTTON, false), ("Ch", 0, false), ("Tx", 0, false)]
        {
            for own_type in [false, true] {
                let mut doc = Document::new_empty();
                let mut parent = Dict::new();
                parent.set(b"FT".to_vec(), Object::name(ft));
                parent.set(b"Ff".to_vec(), Object::Int(i64::from(flags)));
                parent.set(b"Opt".to_vec(), Object::Array(vec![Object::String(PdfString::text("export"))]));
                parent.set(b"DA".to_vec(), PdfString::text("/Helv 10 Tf 0 g"));
                let p = doc.add(parent);
                let mut child = Dict::new();
                child.set(b"Parent".to_vec(), Object::Ref(p));
                if own_type {
                    child.set(b"FT".to_vec(), Object::name(ft));
                    child.set(b"Ff".to_vec(), Object::Int(i64::from(flags)));
                }
                let c = doc.add(child);
                let inherited = inherited(&doc, c);
                assert_eq!(inherited.contains(b"Opt"), expected, "{ft}, flags {flags}, own {own_type}");
                assert!(inherited.contains(b"DA"));
            }
        }
    }

    fn one_page() -> Document {
        let mut doc = Document::new_empty();
        let pages = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Parent".to_vec(), Object::Ref(pages));
        page.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 600.into(), 800.into()]));
        let page = doc.add(page);
        doc.update_dict(pages, |d| {
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
            d.set(b"Count".to_vec(), Object::Int(1));
        })
        .unwrap();
        doc
    }

    fn reopen(doc: &Document) -> Document {
        let bytes = craft_pdf::cos::write_incremental(doc, &craft_pdf::cos::SaveOptions::default()).unwrap();
        hayro_syntax::Pdf::new(bytes.clone()).unwrap();
        Document::open(std::sync::Arc::new(bytes)).unwrap()
    }

    /// Moving a choice field must not turn its ancestor's unrelated /Opt into local choices.
    #[test]
    fn moving_choice_fields_does_not_copy_ancestor_options() {
        for combo in [false, true] {
            for own_options in [false, true] {
                let mut doc = one_page();
                let options = if own_options { vec!["local".into()] } else { Vec::new() };
                let kind = if combo { crate::NewField::Combo { options, editable: false } } else { crate::NewField::List { options, multi: false } };
                crate::add_field(&mut doc, 0, [50.0, 700.0, 250.0, 720.0], &kind, Some("old.pick")).unwrap();
                let f = crate::fields(&doc).into_iter().find(|f| f.name == "old.pick").unwrap();
                let parent = doc.get(f.obj).as_dict().unwrap().reference(b"Parent").unwrap();
                if !own_options {
                    doc.update_dict(f.obj, |d| {
                        d.remove(b"Opt");
                    })
                    .unwrap();
                }
                doc.update_dict(parent, |d| d.set(b"Opt".to_vec(), Object::Array(vec![Object::String(PdfString::text("borrowed"))]))).unwrap();
                let before = crate::fields(&doc).into_iter().find(|f| f.name == "old.pick").unwrap().options;
                crate::set_props(&mut doc, "old.pick", &crate::FieldProps { name: Some("new.pick".into()), ..Default::default() }).unwrap();
                let after = crate::fields(&doc).into_iter().find(|f| f.name == "new.pick").unwrap();
                assert_eq!(after.options, before);
                assert_eq!(doc.get(after.obj).as_dict().unwrap().contains(b"Opt"), own_options);
                let reopened = reopen(&doc);
                let after = crate::fields(&reopened).into_iter().find(|f| f.name == "new.pick").unwrap();
                assert_eq!(after.options, before);
                assert_eq!(reopened.get(after.obj).as_dict().unwrap().contains(b"Opt"), own_options);
            }
        }
    }

    #[test]
    fn moving_buttons_preserves_inherited_export_mapping() {
        for kind in [crate::NewField::CheckBox, crate::NewField::Radio { group: None, export: "0".into() }] {
            let mut doc = one_page();
            crate::add_field(&mut doc, 0, [50.0, 700.0, 70.0, 720.0], &kind, Some("old.button")).unwrap();
            let field = crate::fields(&doc).into_iter().find(|f| f.name == "old.button").unwrap();
            let state = field.widgets.first().unwrap().on_state.clone().unwrap();
            let parent = doc.get(field.obj).as_dict().unwrap().reference(b"Parent").unwrap();
            let opt = Object::Array(vec![Object::String(PdfString::text("exported"))]);
            doc.update_dict(parent, |d| d.set(b"Opt".to_vec(), opt.clone())).unwrap();
            doc.update_dict(field.obj, |d| {
                d.remove(b"Opt");
            })
            .unwrap();
            crate::set_props(&mut doc, "old.button", &crate::FieldProps { name: Some("new.button".into()), ..Default::default() }).unwrap();
            for doc in [&doc, &reopen(&doc)] {
                let after = crate::fields(doc).into_iter().find(|f| f.name == "new.button").unwrap();
                assert_eq!(doc.get(after.obj).as_dict().unwrap().get(b"Opt"), Some(&opt));
                assert_eq!(after.export_of(0), Some("exported"));
                assert_eq!(after.state_for("exported"), Some(state.as_str()));
            }
        }
    }

    #[test]
    fn null_entries_on_parents_and_unsigned_signatures_are_treated_as_absent() {
        let mut doc = Document::new_empty();
        let mut sig = Dict::new();
        sig.set(b"FT".to_vec(), Object::name("Sig"));
        sig.set(b"T".to_vec(), PdfString::text("sig"));
        sig.set(b"V".to_vec(), Object::Null);
        let sig_ref = doc.add(Object::Dict(sig));
        assert!(!holds_value(&doc, sig_ref));

        let mut grand = Dict::new();
        grand.set(b"FT".to_vec(), Object::name("Tx"));
        grand.set(b"MaxLen".to_vec(), Object::Int(10));
        let grand_ref = doc.add(Object::Dict(grand));

        let mut parent = Dict::new();
        parent.set(b"Parent".to_vec(), Object::Ref(grand_ref));
        parent.set(b"T".to_vec(), PdfString::text("group"));
        parent.set(b"V".to_vec(), Object::Null);
        parent.set(b"MaxLen".to_vec(), Object::Null);
        let parent_ref = doc.add(Object::Dict(parent));

        let mut child = Dict::new();
        child.set(b"Parent".to_vec(), Object::Ref(parent_ref));
        child.set(b"T".to_vec(), PdfString::text("item"));
        let child_ref = doc.add(Object::Dict(child));

        let inh = inherited(&doc, child_ref);
        assert_eq!(inh.get(b"MaxLen"), Some(&Object::Int(10)));
        assert!(!inh.contains(b"V"));
        assert!(!ancestor_sets(&doc, child_ref, b"V"));
        assert!(ancestor_sets(&doc, child_ref, b"MaxLen"));

        // Button /Opt is inherited, text /Opt is not; null kids and /Parent cycles are handled.
        let opt_val = Object::Array(vec![Object::String(PdfString::text("Choice1"))]);
        doc.update_dict(grand_ref, |d| {
            d.set(b"Opt".to_vec(), opt_val.clone());
            d.set(b"Parent".to_vec(), Object::Ref(parent_ref));
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Null, Object::Ref(parent_ref)]));
        })
        .unwrap();
        assert!(!inherited(&doc, child_ref).contains(b"Opt"));
        doc.update_dict(grand_ref, |d| d.set(b"FT".to_vec(), Object::name("Btn"))).unwrap();
        let inh_cycle = inherited(&doc, child_ref);
        assert_eq!(inh_cycle.get(b"Opt"), Some(&opt_val));
        assert!(!holds_value(&doc, child_ref));
        assert_eq!(child_named(&doc, grand_ref, Some(grand_ref), "group"), Some(parent_ref));
    }
}
