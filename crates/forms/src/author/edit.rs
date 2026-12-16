use super::join::{check_join, join_button_group};
use super::look::{BorderStyle, da_string, patch_da, patch_widget_look, redraw_widgets};
use super::tree::{ancestor_sets, attach, check_place, child_named, clash, detach, ensure_form, inherited, name_parts, own_inherited};
use super::{Dict, Document, Field, FieldKind, FieldProps, FormError, MIN_FIELD_SIDE, ObjRef, Object, PdfString, fields, flags, invalid};

/// Re-point a choice field's `/I`, positions in `/Opt`, at the new list `exports` after `/Opt` was
/// replaced (ISO 32000-2 §12.7.5.4): the positions of the selected `values` still offered. `kept`
/// are the old `/I` positions carried into the new list, which tell apart options sharing an
/// export value; a selected value none of them covers takes its first position, by `set_value`'s
/// rule. Returns them.
fn repoint_selection(d: &mut Dict, values: &[String], exports: &[String], kept: &[usize]) -> Vec<usize> {
    let selected: std::collections::HashSet<_> = values.iter().map(String::as_str).collect();
    let mut covered = std::collections::HashSet::new();
    let mut positions = std::collections::BTreeSet::new();
    for &index in kept {
        if let Some(export) = exports.get(index)
            && selected.contains(export.as_str())
        {
            covered.insert(export.as_str());
            positions.insert(index);
        }
    }
    for (index, export) in exports.iter().enumerate() {
        if selected.contains(export.as_str()) && covered.insert(export.as_str()) {
            positions.insert(index);
        }
    }
    let indices: Vec<_> = positions.into_iter().collect();
    if indices.is_empty() {
        d.remove(b"I");
    } else {
        d.set(b"I".to_vec(), Object::Array(indices.iter().map(|&index| Object::Int(i64::try_from(index).unwrap_or(i64::MAX))).collect()));
    }
    indices
}

/// The positions in `/Opt` that a choice field's `/I` holds, those below `count`.
fn selected_indices(doc: &Document, field: ObjRef, count: usize) -> Vec<usize> {
    let object = doc.get(field);
    let Some(raw) = object.as_dict().and_then(|field| field.get(b"I")) else { return Vec::new() };
    let indirect = raw.as_ref().map(|_| doc.resolve(raw));
    indirect
        .as_deref()
        .unwrap_or(raw)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let index = usize::try_from(entry.as_int()?).ok()?;
            (index < count).then_some(index)
        })
        .collect()
}

/// The items (export value, display text) "Sort items" orders: the new `props.options`, or else
/// the field's own, whose selection, `/I` included, moves with them.
fn items_to_sort<'a>(doc: &Document, field: &'a Field, props: &'a FieldProps) -> (Vec<(&'a str, &'a str)>, Vec<usize>) {
    if let Some(overrides) = props.options.as_ref() {
        return (overrides.iter().map(|item| (item.as_str(), item.as_str())).collect(), Vec::new());
    }
    let selection = selected_indices(doc, field.obj, field.options.len());
    let items = field.options.iter().map(|(export, label)| (export.as_str(), label.as_str())).collect();
    (items, selection)
}

/// Sort a choice field's items (export value, display text) by display text, ignoring case, and
/// write them as `/Opt`; export values stay with their items. Returns the export values in their
/// new order and the `old` positions carried through the sort.
fn write_sorted_opt(d: &mut Dict, items: &[(&str, &str)], old: &[usize]) -> (Vec<String>, Vec<usize>) {
    let mut order: Vec<_> = items.iter().enumerate().map(|(index, (_, display))| (display.to_lowercase(), index)).collect();
    order.sort_unstable();
    let mut reverse = vec![0; items.len()];
    let mut output = Vec::with_capacity(items.len());
    let mut exports = Vec::with_capacity(items.len());
    for (new, (_, previous)) in order.into_iter().enumerate() {
        reverse[previous] = new;
        let (export, display) = items[previous];
        output.push(crate::choice_item(export, display));
        exports.push(export.to_owned());
    }
    d.set(b"Opt".to_vec(), Object::Array(output));
    let carried = old.iter().filter_map(|&index| reverse.get(index).copied()).collect();
    (exports, carried)
}

/// Build /Opt before modifying the document, preserving appearance states and selection.
fn button_export_options(field: &Field, index: usize, replacement: &str) -> Result<Vec<Object>, FormError> {
    if !matches!(field.kind, FieldKind::CheckBox | FieldKind::Radio) {
        return invalid("only check boxes and radio buttons have an export value");
    }
    match replacement {
        "" | "Off" => return invalid("export value must be non-empty, at most 4096 bytes, and not Off"),
        value if value.len() > 4096 => return invalid("export value must be non-empty, at most 4096 bytes, and not Off"),
        _ => {}
    }
    let widget = field.widgets.get(index).ok_or_else(|| FormError::Invalid("button widget index is out of range".into()))?;
    let missing = || FormError::Invalid("button has no on appearance state".into());
    let appearance = widget.on_state.as_deref().ok_or_else(missing)?;
    if !field.options.is_empty() && field.options.len() != field.widgets.len() {
        return invalid("button export options do not match its widgets");
    }
    let previous = field.export_of(index);
    field
        .widgets
        .iter()
        .enumerate()
        .map(|(index, widget)| {
            let export = field.export_of(index).ok_or_else(missing)?;
            let on = widget.on_state.as_deref();
            let updated = match on {
                Some(on) if on == appearance && previous == Some(export) => replacement,
                Some(on) if on == appearance => return invalid("widgets with the same appearance state have conflicting export values"),
                _ if on == Some(replacement) || export == replacement => return invalid("export value conflicts with another button choice"),
                _ => export,
            };
            Ok(Object::String(PdfString::text(updated)))
        })
        .collect()
}

/// The `/AA /C` action that stores `c`; `None` when it stores no calculation. A custom script is
/// the author's own text, so it is written as a text string, as `set_field_script` writes it, and
/// a letter outside ASCII reads the same in every viewer. The AF calls are written as they are.
fn calculate_action(calculation: &crate::af::Calculate) -> Option<Object> {
    let source = crate::af::calculate_js(calculation)?;
    let script =
        if matches!(calculation, crate::af::Calculate::Custom(_)) { PdfString::text(&source) } else { PdfString::literal(source.into_bytes()) };
    Some(crate::javascript_dictionary(script))
}

/// Change a field's properties (General and Options tabs) and redraw it.
pub fn set_props(doc: &mut Document, name: &str, props: &FieldProps) -> Result<String, FormError> {
    set_props_target(doc, name, None, props)
}

/// An exact script target can share its name with another field.
pub(crate) fn set_props_object(doc: &mut Document, name: &str, object: ObjRef, props: &FieldProps) -> Result<String, FormError> {
    set_props_target(doc, name, Some(object), props)
}

fn set_props_target(doc: &mut Document, name: &str, object: Option<ObjRef>, props: &FieldProps) -> Result<String, FormError> {
    validate_property_values(props)?;
    let all = fields(doc);
    let field = all
        .iter()
        .find(|field| field.name == name && object.is_none_or(|obj| field.obj == obj))
        .ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let exports = props.export_value.as_ref().map(|(index, value)| button_export_options(field, *index, value)).transpose()?;
    check_widgets(field, props, name)?;
    let lock_only = props == &(FieldProps { locked: props.locked, ..FieldProps::default() });
    if field.locked() && props.locked != Some(false) && !lock_only {
        return invalid(format!("{name} is locked: unlock it first"));
    }
    if props == &(FieldProps { export_value: props.export_value.clone(), ..FieldProps::default() })
        && let Some(options) = exports
    {
        doc.update_dict(field.obj, |dict| dict.set(b"Opt".to_vec(), Object::Array(options)))?;
        return Ok(name.to_owned());
    }

    if let Some(locked) = props.locked {
        for widget in &field.widgets {
            let object = doc.get(widget.obj);
            let flag = object.as_dict().and_then(|dict| dict.get(b"F")).and_then(|value| doc.resolve(value).as_int()).unwrap_or(0);
            let flag = (flag & !128) | (i64::from(locked) * 128);
            doc.update_dict(widget.obj, |dict| dict.set(b"F".to_vec(), Object::Int(flag)))?;
        }
        if lock_only {
            return Ok(name.to_owned());
        }
    }
    if let Some(actions) = &props.actions {
        crate::set_field_actions(doc, name, actions)?;
    }

    let (renamed, group) = rename_field(doc, &all, field, name, props)?;
    let size = props.font_size.unwrap_or_else(|| crate::appearance::parse_da(&field.da).size);
    let patch = props.appearance.unwrap_or_default();
    let da = if let Some(look) = &props.look { da_string(look.font, size, look.text) } else { patch_da(&field.da, props.font_size, &patch) };
    if props.look.is_some() || patch.font.is_some() {
        ensure_form(doc)?;
    }
    let updated_flags = checked_flags(field, props)?;
    let selection = write_field_properties(doc, field, props, exports, updated_flags, &da)?;
    if props.appearance.is_some() || (props.font_size.is_some() && props.look.is_none()) {
        let patch_da_override = props.font_size.is_some() || patch.font.is_some() || patch.text.is_some();
        for widget in &field.widgets {
            patch_widget_look(doc, widget, &patch)?;
            if widget.obj != field.obj && patch_da_override {
                let object = doc.get(widget.obj);
                let previous =
                    object.as_dict().and_then(|dict| dict.get(b"DA")).and_then(|value| doc.resolve(value).as_string().map(|text| text.to_text()));
                if let Some(previous) = previous {
                    let da = patch_da(&previous, props.font_size, &patch);
                    doc.update_dict(widget.obj, |dict| dict.set(b"DA".to_vec(), PdfString::literal(da.into_bytes())))?;
                }
            }
        }
    }
    apply_widget_style_props(doc, field, name, props)?;
    write_field_scripts(doc, field, props)?;
    let only = apply_late_widget_props(doc, field, props, &da)?;
    scroll_list(doc, field.obj, selection)?;
    redraw_or_join(doc, field, name, &renamed, group.as_ref(), only)?;
    if props.calculate.is_some() {
        crate::recalculate(doc)?;
    }
    Ok(renamed)
}

fn validate_property_values(props: &FieldProps) -> Result<(), FormError> {
    if props.font_size.is_some_and(|size| !size.is_finite() || size < 0.0) {
        return invalid("font size must be a finite, non-negative number");
    }
    if let Some(patch) = &props.appearance {
        if props.look.is_some() {
            return invalid("give an appearance patch or a complete look, not both");
        }
        patch.validate()?;
    }
    if let Some(crate::af::Calculate::Notation(source)) = &props.calculate
        && !crate::af::notation_storable(source)
    {
        return invalid(crate::af::NOTATION_NOT_STORABLE);
    }
    Ok(())
}

fn check_widgets(field: &Field, props: &FieldProps, name: &str) -> Result<(), FormError> {
    if props.export_value.is_some() && props.options.is_some() {
        return invalid("give export_value or options, not both");
    }
    if (props.caption.is_some() || props.caption_all.is_some()) && field.kind != FieldKind::PushButton {
        return invalid("only push buttons have a caption");
    }
    if let Some((index, _)) = &props.caption
        && field.widgets.get(*index).is_none()
    {
        return invalid(format!("{name} has no widget {}", index.saturating_add(1)));
    }
    if props.caption_all.is_some() {
        if field.widgets.is_empty() {
            return invalid(format!("{name} has no widgets"));
        }
        if props.caption.is_some() {
            return invalid("give a field caption or a widget caption, not both");
        }
    }
    if let Some(rotation) = props.rotation {
        check_rotation(field, name, rotation)?;
    }
    Ok(())
}

fn checked_flags(field: &Field, props: &FieldProps) -> Result<u32, FormError> {
    let text = field.kind == FieldKind::Text;
    let settings =
        [(flags::READ_ONLY, props.read_only), (flags::REQUIRED, props.required), (flags::MULTILINE, if text { props.multiline } else { None })]
            .into_iter()
            .filter_map(|(flag, value)| value.map(|value| (flag, value)))
            .chain(props.flags.iter().copied());
    let mut updated = settings.fold(field.flags, |before, (flag, on)| if on { before | flag } else { before & !flag });
    if text && updated & flags::COMB != 0 {
        if props.max_len.unwrap_or(field.max_len).is_none_or(|limit| limit == 0) {
            return invalid("a comb of characters needs a character limit");
        }
        updated &= !(flags::MULTILINE | flags::PASSWORD | flags::FILE_SELECT);
    }
    if props.quadding.is_some_and(|alignment| !(0..=2).contains(&alignment)) {
        return invalid("alignment is 0 (left), 1 (centre) or 2 (right)");
    }
    if props.options.as_ref().is_some_and(Vec::is_empty) && matches!(field.kind, FieldKind::Combo | FieldKind::List) {
        return invalid("a list needs at least one option");
    }
    if props.check_style.is_some() && !matches!(field.kind, FieldKind::CheckBox | FieldKind::Radio) {
        return invalid("only check boxes and radio buttons have a check style");
    }
    Ok(updated)
}

fn write_field_properties(
    doc: &mut Document,
    field: &Field,
    props: &FieldProps,
    exports: Option<Vec<Object>>,
    flags: u32,
    da: &str,
) -> Result<Option<(Vec<usize>, usize)>, FormError> {
    let choice = matches!(field.kind, FieldKind::Combo | FieldKind::List);
    let button = matches!(field.kind, FieldKind::CheckBox | FieldKind::Radio);
    let sorted = (choice && flags & crate::flags::SORT != 0).then(|| items_to_sort(doc, field, props));
    let inherited_default = props.default_value == Some(None) && ancestor_sets(doc, field.obj, b"DV");
    let inherited_limit = props.max_len == Some(None) && ancestor_sets(doc, field.obj, b"MaxLen");
    let tooltip = props.tooltip.as_ref().map(|text| (!text.is_empty()).then(|| Object::String(PdfString::text(text))));
    let limit = props.max_len.map(|limit| limit.map(|limit| Object::Int(limit as i64)).or_else(|| inherited_limit.then_some(Object::Int(0))));
    let default = props.default_value.as_ref().map(|value| {
        if button {
            value.as_deref().or_else(|| inherited_default.then_some("Off")).map(|value| Object::Name(crate::name_bytes(value)))
        } else {
            value.as_deref().or_else(|| inherited_default.then_some("")).map(|value| Object::String(PdfString::text(value)))
        }
    });
    let appearance =
        (props.font_size.is_some() || props.look.is_some() || props.appearance.is_some_and(|patch| patch.font.is_some() || patch.text.is_some()))
            .then(|| Some(Object::String(PdfString::literal(da.as_bytes().to_vec()))));
    let mut selection = None;
    doc.update_dict(field.obj, |dict| {
        dict.set(b"Ff".to_vec(), Object::Int(i64::from(flags)));
        for (key, property) in [(b"TU".as_slice(), tooltip), (b"MaxLen", limit)] {
            edit_entry(dict, key, property);
        }
        if let Some(options) = exports {
            dict.set(b"Opt".to_vec(), Object::Array(options));
        }
        if let Some(options) = &props.options {
            dict.set(b"Opt".to_vec(), Object::Array(options.iter().map(|value| Object::String(PdfString::text(value))).collect()));
        }
        if let Some((items, old)) = sorted {
            let (exports, kept) = write_sorted_opt(dict, &items, &old);
            selection = Some((repoint_selection(dict, &field.value, &exports, &kept), exports.len()));
        } else if choice && let Some(options) = &props.options {
            selection = Some((repoint_selection(dict, &field.value, options, &[]), options.len()));
        }
        for (key, property) in [(b"Q".as_slice(), props.quadding.map(|value| Some(Object::Int(value)))), (b"DV", default), (b"DA", appearance)] {
            edit_entry(dict, key, property);
        }
    })?;
    Ok(selection)
}

fn edit_entry(dict: &mut Dict, key: &[u8], entry: Option<Option<Object>>) {
    match entry {
        Some(Some(value)) => dict.set(key.to_vec(), value),
        Some(None) => {
            dict.remove(key);
        }
        None => {}
    }
}

fn standard_script(source: String) -> Object {
    let mut action = Dict::new();
    action.set(b"S".to_vec(), Object::name("JavaScript"));
    action.set(b"JS".to_vec(), PdfString::literal(source.into_bytes()));
    Object::Dict(action)
}

fn write_field_scripts(doc: &mut Document, field: &Field, props: &FieldProps) -> Result<(), FormError> {
    if props.format.is_none() && props.validate.is_none() && props.calculate.is_none() {
        return Ok(());
    }
    if !matches!(field.kind, FieldKind::Text | FieldKind::Combo) {
        return invalid("only text fields and drop-down lists have format, validate and calculate scripts");
    }
    let object = doc.get(field.obj);
    let mut actions = object.as_dict().and_then(|dict| dict.get(b"AA")).and_then(|value| doc.resolve(value).as_dict().cloned()).unwrap_or_default();
    if let Some(format) = &props.format {
        actions.remove(b"F");
        actions.remove(b"K");
        if let Some((display, input)) = crate::af::format_js(format) {
            if !display.is_empty() {
                actions.set(b"F".to_vec(), standard_script(display));
            }
            actions.set(b"K".to_vec(), standard_script(input));
        }
    }
    if let Some(validate) = &props.validate {
        actions.remove(b"V");
        if let Some(source) = crate::af::validate_js(validate) {
            actions.set(b"V".to_vec(), standard_script(source));
        }
    }
    if let Some(calculate) = &props.calculate {
        actions.remove(b"C");
        let action = calculate_action(calculate);
        let calculated = action.is_some();
        if let Some(action) = action {
            actions.set(b"C".to_vec(), action);
        }
        crate::calc_order::keep_listed(doc, field.obj, calculated)?;
    }
    let entry = (!actions.is_empty()).then_some(Object::Dict(actions));
    doc.update_dict(field.obj, |dict| edit_entry(dict, b"AA", Some(entry)))?;
    Ok(())
}

/// Apply a new name from `props`: rename the field, move it under the parents a full name
/// names, or, for a radio button named after another radio group, pick that group to join.
/// Returns the field's new full name and the group it joins.
fn rename_field(doc: &mut Document, all: &[Field], field: &Field, name: &str, props: &FieldProps) -> Result<(String, Option<Field>), FormError> {
    let Some(request) = props.name.as_deref().map(str::trim).filter(|name| *name != field.name) else {
        return Ok((name.to_owned(), None));
    };

    let parent = field.name.rsplit_once('.').map(|(parent, _)| parent);
    let local = match (parent, request.rsplit_once('.')) {
        (Some(current), Some((target, terminal))) if current == target => terminal,
        _ => request,
    };
    let full = match parent.filter(|_| !local.contains('.')) {
        Some(parent) => format!("{parent}.{local}"),
        None => local.to_owned(),
    };
    let others = || all.iter().filter(|candidate| candidate.obj != field.obj);
    let join = matches!(field.kind, FieldKind::CheckBox | FieldKind::Radio)
        .then(|| others().find(|candidate| candidate.kind == field.kind && candidate.name == full))
        .flatten();

    if let Some(target) = join {
        check_join(doc, field, target)?;
    } else {
        let plan = if local.contains('.') {
            Some(name_parts(local)?)
        } else if local.is_empty() {
            return invalid("field names can't be empty");
        } else {
            None
        };
        if let Some(why) = others().find_map(|candidate| clash(&full, &candidate.name)) {
            return invalid(why);
        }

        let form = ensure_form(doc)?;
        match plan {
            Some(parts) => {
                let inherited = inherited(doc, field.obj);
                check_place(doc, form, field.obj, &parts, &inherited)?;
                own_inherited(doc, field.obj, &inherited)?;
                detach(doc, field.obj)?;
                attach(doc, form, field.obj, &parts)?;
            }
            None => {
                let dictionary_parent = doc.get(field.obj).as_dict().and_then(|dict| dict.reference(b"Parent"));
                if child_named(doc, form, dictionary_parent, local).is_some_and(|obj| obj != field.obj) {
                    return invalid(format!("a field named {full:?} already exists"));
                }
                doc.update_dict(field.obj, |dict| dict.set(b"T".to_vec(), PdfString::text(local)))?;
            }
        }
    }

    if all.iter().filter(|candidate| candidate.name == field.name).take(2).count() == 1 {
        rename_in_calculations(doc, all, &field.name, &full)?;
    }
    Ok((full, join.cloned()))
}

fn apply_widget_style_props(doc: &mut Document, f: &Field, name: &str, props: &FieldProps) -> Result<(), FormError> {
    if let Some(look) = props.look.as_ref() {
        let mut border = Dict::new();
        border.set(b"W".to_vec(), Object::Real(look.width.clamp(0.0, 12.0)));
        border.set(b"S".to_vec(), Object::name(look.style.code()));
        if look.style == BorderStyle::Dashed {
            border.set(b"D".to_vec(), Object::Array(vec![Object::Int(3)]));
        }
        let colors = [(b"BC".as_slice(), look.border), (b"BG".as_slice(), look.fill)]
            .map(|(key, color)| (key, color.map(|values| Object::Array(values.map(|value| Object::Real(value.clamp(0.0, 1.0))).to_vec()))));
        for widget in &f.widgets {
            let mut mk = copy_widget_mk(doc, widget.obj);
            for (key, color) in &colors {
                if let Some(color) = color {
                    mk.set(key.to_vec(), color.clone());
                } else {
                    mk.remove(key);
                }
            }
            doc.update_dict(widget.obj, |dict| {
                dict.set(b"MK".to_vec(), Object::Dict(mk));
                dict.set(b"BS".to_vec(), Object::Dict(border.clone()));
            })?;
        }
    }

    if let Some(style) = props.check_style {
        let mark = Object::String(PdfString::text(style.code()));
        for widget in &f.widgets {
            update_widget_mk(doc, widget.obj, |mk| mk.set(b"CA".to_vec(), mark.clone()))?;
        }
    }
    if let Some((index, [x0, y0, x1, y1])) = props.rect {
        let widget = f.widgets.get(index).ok_or_else(|| FormError::Invalid(format!("{name} has no widget {}", index.saturating_add(1))))?;
        let rect = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
        if rect.iter().any(|value| !value.is_finite()) || rect[2] - rect[0] < MIN_FIELD_SIDE || rect[3] - rect[1] < MIN_FIELD_SIDE {
            return invalid("the field is too small");
        }
        let rect = Object::Array(rect.map(Object::Real).to_vec());
        doc.update_dict(widget.obj, |dict| dict.set(b"Rect".to_vec(), rect))?;
    }
    Ok(())
}

fn copy_widget_mk(doc: &Document, widget: ObjRef) -> Dict {
    let widget = doc.get(widget);
    let Some(raw) = widget.as_dict().and_then(|dict| dict.get(b"MK")) else { return Dict::new() };
    if raw.as_ref().is_some() { doc.resolve(raw).as_dict().cloned().unwrap_or_default() } else { raw.as_dict().cloned().unwrap_or_default() }
}

fn update_widget_mk(doc: &mut Document, widget: ObjRef, update: impl FnOnce(&mut Dict)) -> Result<(), FormError> {
    let mut mk = copy_widget_mk(doc, widget);
    update(&mut mk);
    doc.update_dict(widget, |dict| {
        if mk.is_empty() {
            dict.remove(b"MK");
        } else {
            dict.set(b"MK".to_vec(), Object::Dict(mk));
        }
    })?;
    Ok(())
}

/// Redraw the edited widgets. A button joining another group (`join`) is redrawn under its
/// old name `name` first; then its buttons move, and only they are redrawn as `new_name`, so the
/// group's own buttons keep their appearances.
fn redraw_or_join(
    doc: &mut Document,
    source: &Field,
    name: &str,
    new_name: &str,
    join: Option<&Field>,
    only: Option<usize>,
) -> Result<(), FormError> {
    let Some(group) = join else {
        return super::look::redraw_widgets_target(doc, new_name, Some(source.obj), only);
    };
    redraw_widgets(doc, name, only)?;
    let edited = fields(doc).into_iter().find(|field| field.obj == source.obj).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    join_button_group(doc, &edited, group)?;

    let moved: std::collections::HashSet<_> = source.widgets.iter().map(|widget| widget.obj).collect();
    if let Some(group) = fields(doc).into_iter().find(|field| field.name == new_name) {
        for (index, widget) in group.widgets.iter().enumerate() {
            if moved.contains(&widget.obj) {
                super::look::redraw_widgets_of(doc, &group, Some(index))?;
            }
        }
    }
    Ok(())
}

/// A list box scrolls, as for a new value, so its first row is still an option and the
/// selection is in view. Its rows are measured with the edited font size and rectangle.
fn scroll_list(doc: &mut Document, field: ObjRef, list_picked: Option<(Vec<usize>, usize)>) -> Result<(), FormError> {
    let Some((picked, count)) = list_picked else { return Ok(()) };
    let Some(snapshot) = fields(doc).into_iter().find(|candidate| candidate.obj == field) else { return Ok(()) };
    crate::values::write_scroll(doc, field, crate::values::list_scroll(&snapshot, &picked, count))?;
    crate::values::scroll_widgets(doc, &snapshot, &picked, count)
}

/// Whether `set_props` can turn widget `wi` of `f` to `rot`: 0, 90, 180 or 270 degrees, of a
/// widget the field has.
fn check_rotation(f: &Field, name: &str, (widget, rotation): (usize, i64)) -> Result<(), FormError> {
    match rotation {
        0 | 90 | 180 | 270 if widget < f.widgets.len() => Ok(()),
        0 | 90 | 180 | 270 => invalid(format!("{name} has no widget {}", widget.saturating_add(1))),
        _ => invalid("rotation must be 0, 90, 180 or 270 degrees"),
    }
}

fn apply_late_widget_props(doc: &mut Document, field: &Field, props: &FieldProps, new_da: &str) -> Result<Option<usize>, FormError> {
    if props.look.is_some() {
        let default_appearance = Object::String(PdfString::literal(new_da.as_bytes().to_vec()));
        for widget in field.widgets.iter().filter(|widget| widget.obj != field.obj) {
            doc.update_dict(widget.obj, |dict| {
                if dict.contains(b"DA") {
                    dict.set(b"DA".to_vec(), default_appearance.clone());
                }
            })?;
        }
    }

    // The widget's rectangle stays fixed; rotation affects only the drawing in that box.
    if let Some((widget, rotation)) = props.rotation.and_then(|(index, rotation)| Some((field.widgets.get(index)?, rotation))) {
        update_widget_mk(doc, widget.obj, |mk| {
            if rotation == 0 {
                mk.remove(b"R");
            } else {
                mk.set(b"R".to_vec(), Object::Int(rotation));
            }
        })?;
    }

    for (widget, caption) in props.caption.iter().filter_map(|(index, caption)| Some((field.widgets.get(*index)?, caption))) {
        update_widget_mk(doc, widget.obj, |mk| mk.set(b"CA".to_vec(), PdfString::text(caption)))?;
    }
    if let Some(caption) = &props.caption_all {
        let value = Object::String(PdfString::text(caption));
        for widget in &field.widgets {
            update_widget_mk(doc, widget.obj, |mk| mk.set(b"CA".to_vec(), value.clone()))?;
        }
    }

    let only_caption = FieldProps { caption: props.caption.clone(), ..FieldProps::default() };
    Ok(if props == &only_caption { props.caption.as_ref().map(|(index, _)| *index) } else { None })
}

/// Name field `old` `new` in each field's Calculate script that reads it
/// ([`crate::af::rename_in_calculation`]). Script streams share one budget, as a reading of the
/// form's scripts does, however many fields name the same stream; past it, a script is left as
/// it is, like one that won't decode. A Calculate action several fields share by reference is
/// read and rewritten once, in place, so they all read the new name.
fn rename_in_calculations(doc: &mut Document, fields: &[Field], old: &str, new: &str) -> Result<(), FormError> {
    let mut budget = crate::script_budget();
    let mut visited = std::collections::HashSet::new();
    for field in fields {
        let actions = |reference| {
            let owner = doc.get(reference);
            let entries = owner.as_dict().and_then(|dict| dict.get(b"AA")).map(|value| doc.resolve(value))?;
            entries.as_dict().is_some().then_some((reference, entries))
        };
        let selected = actions(field.obj).or_else(|| match field.widgets.as_slice() {
            [widget] => actions(widget.obj),
            _ => None,
        });
        let Some((owner, entries)) = selected else { continue };
        let Some(additional) = entries.as_dict() else { continue };
        let Some(raw_action) = additional.get(b"C") else { continue };
        let reference = raw_action.as_ref();
        if reference.is_some_and(|reference| !visited.insert(reference)) {
            continue;
        }

        let object = reference.map(|_| doc.resolve(raw_action));
        let Some(action) = object.as_deref().unwrap_or(raw_action).as_dict() else { continue };
        let Some(script) = action.get(b"JS").map(|value| doc.resolve(value)) else { continue };
        let source = match script.as_ref() {
            Object::String(text) => text.to_text(),
            Object::Stream(stream) => {
                // A replacement must not write lossy UTF-8 into an undecodable script.
                let Some(text) = budget.decode(stream).ok().and_then(|bytes| String::from_utf8(bytes).ok()) else { continue };
                text
            }
            _ => continue,
        };
        let Some(updated) = crate::af::rename_in_calculation(&source, old, new) else { continue };
        if let Some(reference) = reference {
            doc.update_dict(reference, |dict| dict.set(b"JS".to_vec(), PdfString::text(&updated)))?;
        } else {
            let mut rewritten = action.clone();
            rewritten.set(b"JS".to_vec(), PdfString::text(&updated));
            let mut additional = additional.clone();
            additional.set(b"C".to_vec(), Object::Dict(rewritten));
            doc.update_dict(owner, |dict| dict.set(b"AA".to_vec(), Object::Dict(additional)))?;
        }
    }
    Ok(())
}
