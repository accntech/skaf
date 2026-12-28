//! Checkboxes and radio buttons named alike share one field and its value (ISO 32000-2
//! §12.7.5.2). Each widget's on-state controls its appearance. A checkbox may additionally
//! have an export string in the field's /Opt array.

use std::collections::{HashMap, HashSet};

use super::lifecycle::{drop_from_calculation_order, split_merged, split_triggers};
use super::tree::{ancestor_sets, detach, list_of};
use super::{Dict, Document, Field, FieldKind, FormError, ObjRef, Object, invalid};

/// The keys a field that is also its own widget sheds when it becomes only a widget. Its `/AA`
/// keeps only the widget's own triggers.
const FIELD_ONLY_KEYS: [&[u8]; 15] = [b"T", b"FT", b"Kids", b"Ff", b"V", b"DV", b"Opt", b"TU", b"TM", b"MaxLen", b"Q", b"DS", b"RV", b"TI", b"I"];

/// Whether `field` holds or inherits `/Opt`, which its buttons' export values index (ISO 32000-2 §12.7.5.2).
fn has_opt(doc: &Document, field: ObjRef) -> bool {
    let object = doc.get(field);
    let own = object.as_dict().and_then(|dict| dict.get(b"Opt")).map(|entry| doc.resolve(entry));
    match own.as_deref() {
        None | Some(Object::Null) => ancestor_sets(doc, field, b"Opt"),
        Some(_) => true,
    }
}

/// Refuse what [`join_button_group`] can't do, before anything is written.
pub(super) fn check_join(doc: &Document, source: &Field, destination: &Field) -> Result<(), FormError> {
    for field in [source, destination] {
        let reason = if has_opt(doc, field.obj) {
            match field.kind {
                FieldKind::Radio => Some("lists its export values in /Opt, so its buttons can't move between groups"),
                _ if field.options.len() != field.widgets.len() => Some("has a different number of export values and widgets"),
                _ => None,
            }
        } else {
            None
        };
        if let Some(reason) = reason.or_else(|| field.widgets.is_empty().then_some("has no button")) {
            return invalid(format!("{} {reason}", field.name));
        }
    }
    if destination.locked() {
        return invalid(format!("{} is locked: unlock it first", destination.name));
    }
    Ok(())
}

struct JoinedChoices {
    /// Appearance state for each incoming widget, in its existing order.
    states: Vec<Option<String>>,
    /// Combined export values in the final /Kids order, when either checkbox field has /Opt.
    options: Option<Vec<Object>>,
}

fn joined_choices(f: &Field, target: &Field) -> Result<JoinedChoices, FormError> {
    let explicit = !f.options.is_empty();
    let with_exports = f.kind == FieldKind::CheckBox && (explicit || !target.options.is_empty());
    let mut occupied: HashSet<&str> = target.widgets.iter().filter_map(|widget| widget.on_state.as_deref()).collect();
    let mut target_exports = HashMap::new();
    let mut exports = with_exports.then(|| Vec::with_capacity(target.widgets.len() + f.widgets.len()));
    let mut reserved: HashSet<&str> = occupied.iter().copied().collect();
    reserved.extend(f.widgets.iter().filter_map(|widget| widget.on_state.as_deref()));
    if let Some(exports) = exports.as_mut() {
        for (index, widget) in target.widgets.iter().enumerate() {
            let (Some(export), Some(on)) = (target.export_of(index), widget.on_state.as_deref()) else {
                return invalid(format!("{} has a checkbox without an on state", target.name));
            };
            exports.push(Object::String(super::PdfString::text(export)));
            target_exports.insert(export, on);
            reserved.insert(export);
        }
        reserved.extend(f.options.iter().map(|(export, _)| export.as_str()));
    }

    // Fresh state names cannot coincide with a state already present in either field.
    let max_candidate = reserved.len().saturating_add(f.widgets.len()).saturating_add(1);
    let mut fresh = (1..=max_candidate).map(|i| format!("Choice{i}")).filter(|name| !reserved.contains(name.as_str()));
    let mut states: Vec<Option<String>> = Vec::with_capacity(f.widgets.len());
    let mut by_export: HashMap<&str, usize> = HashMap::new();
    for (index, widget) in f.widgets.iter().enumerate() {
        let Some(old) = widget.on_state.as_deref() else {
            if with_exports {
                return invalid(format!("{} has a checkbox without an on state", f.name));
            }
            states.push(None);
            continue;
        };
        let export = f.export_of(index).unwrap_or(old);
        let existing = target_exports.get(export).copied();
        let on = match by_export.entry(export) {
            std::collections::hash_map::Entry::Occupied(occ) => states[*occ.get()].clone().unwrap_or_default(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(states.len());
                if let Some(existing) = existing.filter(|_| explicit) {
                    existing.to_owned()
                } else if occupied.contains(old) || target_exports.contains_key(old) {
                    fresh.next().ok_or_else(|| FormError::Invalid(format!("no free button state for {old}")))?
                } else {
                    occupied.insert(old);
                    old.to_owned()
                }
            }
        };
        if let Some(exports) = exports.as_mut() {
            exports.push(Object::String(super::PdfString::text(if !explicit && existing.is_some() { &on } else { export })));
        }
        states.push(Some(on));
    }
    Ok(JoinedChoices { states, options: exports })
}

/// Move the widgets of `f` to `target`. The destination keeps its value, defaults and
/// field properties. Prepare the new appearances before detaching anything from the tree.
pub(super) fn join_button_group(doc: &mut Document, f: &Field, target: &Field) -> Result<(), FormError> {
    let JoinedChoices { states, options } = joined_choices(f, target)?;
    let selected = target.value.first().filter(|value| target.widgets.iter().any(|widget| widget.on_state.as_ref() == Some(*value)));
    let mut incoming = Vec::with_capacity(f.widgets.len());
    for (widget, state) in f.widgets.iter().zip(states) {
        let mut dict = doc.get(widget.obj).as_dict().cloned().unwrap_or_default();
        if widget.obj == f.obj {
            drop_field_keys(doc, &mut dict);
        }
        let old = widget.on_state.as_deref();
        let desired = state.as_deref();
        let final_state = match (old, desired) {
            (Some(old), Some(new)) if old != new => {
                if rename_state(doc, &mut dict, old, new) {
                    Some(new)
                } else if f.kind == FieldKind::CheckBox {
                    return invalid(format!("the checkbox appearance for {old} could not be renamed"));
                } else {
                    Some(old)
                }
            }
            _ => desired,
        };
        let bytes = final_state.filter(|state| selected.is_some_and(|selected| state == selected)).map_or_else(|| b"Off".to_vec(), crate::name_bytes);
        dict.set(b"AS".to_vec(), Object::Name(bytes));
        dict.set(b"Parent".to_vec(), Object::Ref(target.obj));
        incoming.push((widget.obj, Object::Dict(dict)));
    }

    if let [only] = target.widgets.as_slice()
        && only.obj == target.obj
    {
        split_merged(doc, target, only)?;
    }
    detach(doc, f.obj)?;
    drop_from_calculation_order(doc, |reference| reference == f.obj)?;

    let mut children = list_of(doc, target.obj, b"Kids");
    children.extend(incoming.iter().map(|(reference, _)| Object::Ref(*reference)));
    for (reference, value) in incoming {
        doc.set(reference, value);
    }
    doc.update_dict(target.obj, |dict| {
        dict.set(b"Kids".to_vec(), Object::Array(children));
        if let Some(options) = options {
            dict.set(b"Opt".to_vec(), Object::Array(options));
        }
    })?;
    Ok(())
}

fn drop_field_keys(doc: &Document, dict: &mut Dict) {
    for key in FIELD_ONLY_KEYS {
        dict.remove(key);
    }
    let aa = dict.get(b"AA").map(|value| doc.resolve(value));
    if let Some(actions) = aa.as_deref().and_then(Object::as_dict) {
        if let (Some(widget), _) = split_triggers(actions) {
            dict.set(b"AA".to_vec(), Object::Dict(widget));
        } else {
            dict.remove(b"AA");
        }
    }
}

/// Rename the appearance state `old` to `new` in the widget dictionary `d` (`/AP` `/N`, `/D`,
/// `/R`). A shared `/AP` or state dictionary is copied into `d` rather than renamed for its other
/// users. Whether `/N` had the state: when it didn't, nothing is changed.
fn rename_state(doc: &Document, d: &mut Dict, old: &str, new: &str) -> bool {
    let mut changed = false;
    let old = crate::name_bytes(old);
    let new = crate::name_bytes(new);
    let Some(source) = d.get(b"AP").map(|value| doc.resolve(value)) else { return false };
    let Some(appearances) = source.as_dict() else { return false };
    let mut output = appearances.clone();
    for key in [b"N".as_slice(), b"D", b"R"] {
        let states = appearances.get(key).map(|value| doc.resolve(value));
        let picked = states.as_deref().and_then(Object::as_dict).filter(|dict| dict.contains(&old));
        if let Some(states) = picked {
            let mut renamed = states.clone();
            if let Some(value) = renamed.remove(&old) {
                renamed.set(new.clone(), value);
                output.set(key.to_vec(), Object::Dict(renamed));
                changed = true;
            }
        } else if key == b"N" {
            return false;
        }
    }
    if changed {
        d.set(b"AP".to_vec(), Object::Dict(output));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_opt_ignores_null_and_detects_inherited_opt() {
        let mut doc = Document::new_empty();
        let mut parent = Dict::new();
        parent.set(b"Opt".to_vec(), Object::Array(vec![]));
        let parent_ref = doc.add(Object::Dict(parent));

        let mut f_null = Dict::new();
        f_null.set(b"Opt".to_vec(), Object::Null);
        let f_null_ref = doc.add(Object::Dict(f_null));
        assert!(!has_opt(&doc, f_null_ref));

        let mut f_inherited = Dict::new();
        f_inherited.set(b"Parent".to_vec(), Object::Ref(parent_ref));
        let f_inherited_ref = doc.add(Object::Dict(f_inherited));
        assert!(has_opt(&doc, f_inherited_ref));
    }
}
