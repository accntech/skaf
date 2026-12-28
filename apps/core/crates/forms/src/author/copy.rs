//! Copy and paste a field (#1571): a new, independently named field from some or all of a
//! field's widgets.

use super::lifecycle::WIDGET_KEYS;
use super::look::redraw_field;
use super::tree::{add_to_fields, add_to_page, ensure_form, free_name, inherited, top_names};
use std::collections::HashMap;

use super::{Dict, Document, Field, FieldKind, FormError, ObjRef, Object, PdfString, Widget, fields, invalid};

/// Keys a copy never takes from its source: what ties a field into the tree, names it, or binds
/// it to a structure element or an XFA template node.
pub(super) const COPY_DROPS: [&[u8]; 8] = [b"Kids", b"Parent", b"T", b"NM", b"StructParent", b"PCSom", b"PCXfaNode", b"PCItems"];

/// Give widget `w` a look of its own: every stream its `/AP` reaches (`/N`, `/D`, `/R`, directly
/// or per state) is added again as a new object, and an indirect `/MK` or `/BS` becomes direct,
/// so redrawing or restyling the copy can't change the source. Resources the streams use stay
/// shared.
pub(super) fn own_look(doc: &mut Document, widget: &mut Dict) {
    for key in [b"MK", b"BS"] {
        if let Some(raw) = widget.get(key).filter(|raw| raw.as_ref().is_some())
            && let Some(properties) = doc.resolve(raw).as_dict().cloned()
        {
            widget.set(key.to_vec(), Object::Dict(properties));
        }
    }
    let Some(current) = widget.get(b"AP").map(|raw| doc.resolve(raw)) else { return };
    let Some(appearances) = current.as_dict() else { return };
    let mut copy = Dict::new();
    for (key, appearance) in appearances.iter() {
        let value = doc.resolve(appearance);
        let fresh = if let Object::Dict(states) = value.as_ref() {
            let mut copied_states = Dict::new();
            for (name, stream) in states.iter() {
                let new_stream = own_stream(doc, stream);
                copied_states.set(name.clone(), new_stream);
            }
            Object::Dict(copied_states)
        } else {
            own_stream(doc, appearance)
        };
        copy.set(key.clone(), fresh);
    }
    widget.set(b"AP".to_vec(), Object::Dict(copy));
}

/// A new object holding the stream `look` refers to; anything else as it is.
fn own_stream(doc: &mut Document, source: &Object) -> Object {
    if let Some(reference) = source.as_ref() {
        let object = doc.get(reference);
        if matches!(object.as_ref(), Object::Stream(_)) {
            return Object::Ref(doc.add(object.as_ref().clone()));
        }
    }
    source.clone()
}

/// `name` as a position in a button field's `/Opt` (`/0`, `/1` ...), as ISO 32000-2 lets the
/// on states of buttons with `/Opt` be named.
fn opt_position(name: &[u8]) -> Option<usize> {
    if name == b"0" {
        return Some(0);
    }
    if !matches!(name.first(), Some(b'1'..=b'9')) {
        return None;
    }
    name.iter().try_fold(0usize, |value, &digit| {
        if !digit.is_ascii_digit() {
            return None;
        }
        value.checked_mul(10)?.checked_add(usize::from(digit - b'0'))
    })
}

/// `name` renamed after the new position `moved` gives its old one, when it is a position.
fn renumbered(name: &[u8], moved: &HashMap<usize, usize>) -> Option<Vec<u8>> {
    opt_position(name).and_then(|i| moved.get(&i)).map(|j| j.to_string().into_bytes())
}

/// Rename a copied widget's on states that are `/Opt` positions (in `/AP /N`, `/AP /D`, `/AP /R`
/// and `/AS`) after the positions its field's copied `/Opt` gives them. Other names stay.
fn renumber_states(doc: &Document, w: &mut Dict, moved: &HashMap<usize, usize>) {
    if let Some(appearance) = w.get(b"AP").map(|value| doc.resolve(value))
        && let Some(original) = appearance.as_dict()
    {
        let mut rewritten = None;
        for key in [b"N".as_slice(), b"D", b"R"] {
            let Some(states) = original.get(key).map(|value| doc.resolve(value)) else { continue };
            let Some(states) = states.as_dict() else { continue };
            if !states.iter().any(|(name, _)| renumbered(name, moved).is_some()) {
                continue;
            }
            let mut output = Dict::new();
            for (name, value) in states.iter() {
                output.set(renumbered(name, moved).unwrap_or_else(|| name.clone()), value.clone());
            }
            rewritten.get_or_insert_with(|| original.clone()).set(key.to_vec(), Object::Dict(output));
        }
        if let Some(rewritten) = rewritten {
            w.set(b"AP".to_vec(), Object::Dict(rewritten));
        }
    }
    if let Some(appearance) = w.name(b"AS").and_then(|name| renumbered(name, moved)) {
        w.set(b"AS".to_vec(), Object::Name(appearance));
    }
}

/// "Check Box1" → "Check Box", "address.city" → "city": what a copy's name counts up from.
fn copy_base(name: &str) -> &str {
    let component = name.rsplit_once('.').map_or(name, |(_, component)| component);
    let end = component.as_bytes().iter().rposition(|digit| !digit.is_ascii_digit()).map_or(0, |index| index + 1);
    let stem = &component[..end];
    if stem.trim().is_empty() { "Field" } else { stem }
}

/// Copy and paste a field (#1571): a new field of its own, with its own name and value, made of
/// copies of widgets `widgets` (indices in [`Field::widgets`]; every widget when empty), placed
/// on `page` (0-based) and moved by `offset` in user space. Type, flags, options, value,
/// appearance and actions come along; a signature's value doesn't. The name is the first free
/// one after the original's ("Check Box1" → "Check Box2"). Returns it.
pub fn paste_field(doc: &mut Document, name: &str, widgets: &[usize], page: usize, offset: [f64; 2]) -> Result<String, FormError> {
    let all = fields(doc);
    let source = all.iter().find(|field| field.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let page_ref =
        crate::read::walk_pages(doc).nth(page).ok_or_else(|| FormError::Invalid(format!("page {} does not exist", page.saturating_add(1))))?;
    if offset.iter().any(|value| !value.is_finite()) {
        return invalid("the offset must be a finite number");
    }
    let picked = pick_widgets(source, widgets)?;
    // Validate every destination rectangle before copying any appearance streams.
    let mut placements = Vec::with_capacity(picked.len());
    for widget in &picked {
        let rect = translated(widget.rect, offset);
        if rect.iter().any(|value| !value.is_finite()) {
            return invalid("the offset moves the field out of range");
        }
        placements.push(Place { page: page_ref, rect });
    }

    let object = doc.get(source.obj);
    let empty = Dict::new();
    let original = object.as_dict().unwrap_or(&empty);
    let (mut field, moved) = field_half(doc, source, original, &picked);
    let signature = field.name(b"FT") == Some(b"Sig");
    let name = free_name(&all, &top_names(doc), copy_base(&source.name));
    field.set(b"T".to_vec(), PdfString::text(&name));
    let children =
        picked.into_iter().zip(placements).map(|(widget, place)| widget_half(doc, source, original, widget, signature, &moved, place)).collect();
    let form = ensure_form(doc)?;
    let top = attach(doc, page_ref, field, children)?;
    add_to_fields(doc, form, top)?;
    if signature {
        redraw_field(doc, &name)?;
    }

    let mut order = super::tree::list_of(doc, form, b"CO");
    if order.iter().any(|entry| entry.as_ref() == Some(source.obj)) {
        order.push(Object::Ref(top));
        doc.update_dict(form, |dict| dict.set(b"CO".to_vec(), Object::Array(order)))?;
    }
    Ok(name)
}

#[derive(Clone, Copy)]
struct Place {
    page: ObjRef,
    rect: [f64; 4],
}

fn translated([x0, y0, x1, y1]: [f64; 4], [dx, dy]: [f64; 2]) -> [f64; 4] {
    [x0 + dx, y0 + dy, x1 + dx, y1 + dy]
}

/// The widgets of `f` at `widgets` (each once), or every widget when `widgets` is empty.
fn pick_widgets<'a>(f: &'a Field, widgets: &[usize]) -> Result<Vec<&'a Widget>, FormError> {
    let mut picked = Vec::new();
    if widgets.is_empty() {
        picked.extend(&f.widgets);
    } else {
        let mut seen = std::collections::HashSet::new();
        for &index in widgets {
            let widget = f.widgets.get(index).ok_or_else(|| FormError::Invalid(format!("{} has no widget {index}", f.name)))?;
            if seen.insert(widget.obj) {
                picked.push(widget);
            }
        }
    }
    if picked.is_empty() { invalid(format!("{} has no widget", f.name)) } else { Ok(picked) }
}

/// The copy's field dictionary, without `/T`, and how its buttons' `/Opt` positions moved.
fn field_half(doc: &Document, source: &Field, own: &Dict, picked: &[&Widget]) -> (Dict, HashMap<usize, usize>) {
    let mut copy = Dict::new();
    for (name, value) in own.iter().filter(|(name, _)| !COPY_DROPS.contains(&name.as_slice()) && !WIDGET_KEYS.contains(&name.as_slice())) {
        copy.set(name.clone(), value.clone());
    }
    for (name, value) in inherited(doc, source.obj).iter() {
        copy.set(name.clone(), value.clone());
    }
    if copy.name(b"FT") == Some(b"Sig") {
        for key in [b"V".as_slice(), b"Lock"] {
            copy.remove(key);
        }
    }
    if !matches!(source.kind, FieldKind::Radio | FieldKind::CheckBox) {
        return (copy, HashMap::new());
    }

    off_unless_copied(doc, picked, &mut copy, b"DV");
    let positions = copy_opt(doc, source, picked, &mut copy);
    if source.kind == FieldKind::Radio {
        let active: std::collections::HashSet<_> =
            picked.iter().filter_map(|widget| widget.state.as_deref().filter(|state| widget.on_state.as_deref() == Some(*state))).collect();
        if !source.value.iter().any(|state| active.contains(state.as_str())) {
            copy.set(b"V".to_vec(), Object::name("Off"));
        }
    }
    (copy, positions)
}

/// Sets the button field's `key` (`/DV`) to `Off` when it names an on state none of the copied
/// widgets has, so resetting the copy never asks for a button it lacks.
fn off_unless_copied(doc: &Document, copied: &[&Widget], field: &mut Dict, key: &[u8]) {
    let Some(source) = field.get(key).map(|candidate| doc.resolve(candidate)) else { return };
    let Some(name) = source.as_name().filter(|&name| name != b"Off") else { return };
    let kept = copied.iter().filter_map(|widget| widget.on_state.as_deref()).any(|state| crate::name_bytes(state) == name);
    if !kept {
        field.set(key.to_vec(), Object::name("Off"));
    }
}

/// A check box or radio group's /Opt holds one export value per widget: the copied ones'.
/// When its on states are named after those positions (/0, /1 ...), the copies' are renamed
/// after their new ones, and a value naming a button left behind is off. Returns the moves.
fn copy_opt(doc: &Document, f: &Field, picked: &[&Widget], field: &mut Dict) -> HashMap<usize, usize> {
    let options = field.get(b"Opt").map(|raw| doc.resolve(raw));
    let Some(options) = options.as_deref().and_then(Object::as_array).filter(|options| options.len() == f.widgets.len()) else {
        return HashMap::new();
    };

    let mut positions = HashMap::with_capacity(f.widgets.len());
    let mut numbered = true;
    for (index, widget) in f.widgets.iter().enumerate() {
        positions.entry(widget.obj).or_insert(index);
        numbered &= widget.on_state.as_deref().and_then(|name| opt_position(name.as_bytes())) == Some(index);
    }
    let mut chosen = Vec::with_capacity(picked.len());
    let mut moved = HashMap::new();
    for widget in picked {
        if let Some(&old) = positions.get(&widget.obj) {
            if numbered {
                moved.insert(old, chosen.len());
            }
            chosen.push(options[old].clone());
        }
    }
    field.set(b"Opt".to_vec(), Object::Array(chosen));
    if numbered {
        for key in [b"V".as_slice(), b"DV"] {
            let value = field.get(key).map(|raw| doc.resolve(raw));
            if let Some(old) = value.as_deref().and_then(Object::as_name).and_then(opt_position) {
                let new = moved.get(&old).map_or_else(|| b"Off".to_vec(), |index| index.to_string().into_bytes());
                field.set(key.to_vec(), Object::Name(new));
            }
        }
    }
    moved
}

/// The copy of widget `w`, placed by `place`, with a look of its own.
fn widget_half(doc: &mut Document, f: &Field, own: &Dict, w: &Widget, signature: bool, moved: &HashMap<usize, usize>, place: Place) -> Dict {
    let mut d = if w.obj == f.obj {
        let mut d = Dict::new();
        for k in WIDGET_KEYS {
            if let Some(v) = own.get(k) {
                d.set(k.to_vec(), v.clone());
            }
        }
        d
    } else {
        doc.get(w.obj).as_dict().cloned().unwrap_or_default()
    };
    for k in COPY_DROPS {
        d.remove(k);
    }
    // The signer's visible signature isn't the copy's: the caller redraws it blank.
    if signature {
        d.remove(b"AP");
        d.remove(b"AS");
    }
    renumber_states(doc, &mut d, moved);
    own_look(doc, &mut d);
    d.set(b"P".to_vec(), Object::Ref(place.page));
    d.set(b"Rect".to_vec(), Object::Array(place.rect.map(Object::Real).to_vec()));
    d
}

/// Adds the copy to the document and to `page_ref`'s annotations. Returns its top object.
fn attach(doc: &mut Document, page: ObjRef, mut field: Dict, children: Vec<Dict>) -> Result<ObjRef, FormError> {
    if let [widget] = children.as_slice() {
        let actions = merged_triggers(doc, &field, widget);
        for (key, entry) in widget.iter() {
            field.set(key.clone(), entry.clone());
        }
        if let Some(actions) = actions {
            field.set(b"AA".to_vec(), Object::Dict(actions));
        }
        let top = doc.add(Object::Dict(field));
        add_to_page(doc, page, top)?;
        return Ok(top);
    }

    let parent = doc.add(Object::Dict(field));
    let mut annotations = Vec::with_capacity(children.len());
    for mut widget in children {
        widget.set(b"Parent".to_vec(), Object::Ref(parent));
        annotations.push(Object::Ref(doc.add(Object::Dict(widget))));
    }
    super::tree::append_annotations(doc, page, &annotations)?;
    doc.update_dict(parent, |dict| dict.set(b"Kids".to_vec(), Object::Array(annotations)))?;
    Ok(parent)
}

/// The field's and its single widget's `/AA` in one dictionary, for a copy where the two
/// become one: the field's triggers (`K`, `F`, `V`, `C`) and the widget's (`E`, `X`, ...) use
/// different keys, so both are kept, the widget's winning a key both have. `None` unless both
/// have one.
fn merged_triggers(doc: &Document, field: &Dict, widget: &Dict) -> Option<Dict> {
    let parent = doc.resolve(field.get(b"AA")?);
    let widget = doc.resolve(widget.get(b"AA")?);
    let mut output = parent.as_dict()?.clone();
    for (key, current) in widget.as_dict()?.iter() {
        output.set(key.clone(), current.clone());
    }
    Some(output)
}
