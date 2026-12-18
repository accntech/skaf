use super::copy::COPY_DROPS;
use super::look::redraw_field;
use super::tree::{add_to_page, attach, clash, detach, ensure_form, free_name, inherited, list_of, name_parts, top_names};
use super::{
    Dict, Document, Field, FieldKind, FormError, MIN_FIELD_SIDE, NewField, ObjRef, Object, PdfString, Widget, appearance, fields, flags, invalid,
    page_refs, rgb,
};

fn widget_dict(page: ObjRef, rect: [f64; 4]) -> Dict {
    let mut colors = Dict::new();
    for (key, gray) in [(b"BC", 0.55), (b"BG", 1.0)] {
        colors.set(key.to_vec(), rgb([gray; 3]));
    }
    let mut border = Dict::new();
    border.set(b"W".to_vec(), Object::Int(1));
    border.set(b"S".to_vec(), Object::name("S"));
    let mut widget = Dict::new();
    for (key, value) in [
        (b"Type".as_slice(), Object::name("Annot")),
        (b"Subtype".as_slice(), Object::name("Widget")),
        (b"Rect".as_slice(), Object::Array(rect.map(Object::Real).to_vec())),
        (b"P".as_slice(), Object::Ref(page)),
        (b"F".as_slice(), Object::Int(4)),
        (b"MK".as_slice(), Object::Dict(colors)),
        (b"BS".as_slice(), Object::Dict(border)),
    ] {
        widget.set(key.to_vec(), value);
    }
    widget
}

/// Add a field on `page` (0-based) in `rect` (user space). Returns its full name.
pub fn add_field(doc: &mut Document, page: usize, rect: [f64; 4], kind: &NewField, name: Option<&str>) -> Result<String, FormError> {
    let target = page_refs(doc).into_iter().nth(page).ok_or_else(|| FormError::Invalid(format!("page {} does not exist", page.saturating_add(1))))?;
    let [x0, y0, x1, y1] = rect;
    let bounds = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
    let usable = bounds.into_iter().all(f64::is_finite) && (0..2).all(|axis| bounds[axis + 2] - bounds[axis] >= MIN_FIELD_SIDE);
    if !usable {
        return invalid("the field is too small");
    }

    let known = fields(doc);
    let radio = match kind {
        NewField::Radio { group, export } => Some((group.as_deref(), export.as_str())),
        _ => None,
    };
    let requested = name.or_else(|| radio.and_then(|(group, _)| group));
    let full_name =
        requested.map(str::trim).filter(|name| !name.is_empty()).map_or_else(|| free_name(&known, &top_names(doc), kind.base_name()), str::to_owned);
    let path = name_parts(&full_name)?;
    let existing = radio.and_then(|(group, _)| {
        let group = group?;
        known.iter().find(|field| field.kind == FieldKind::Radio && field.name == group)
    });
    if existing.is_none()
        && let Some(conflicting) = known.iter().find_map(|field| clash(&full_name, &field.name))
    {
        return invalid(conflicting);
    }
    if let Some(group) = existing.filter(|field| field.locked()) {
        return invalid(format!("{} is locked: unlock it first", group.name));
    }

    let initial = new_widget(target, bounds, kind)?;
    let form = ensure_form(doc)?;
    let widget = doc.add(Object::Dict(initial));
    let name = if let Some((_, export)) = radio {
        let group = if let Some(existing) = existing {
            existing.obj
        } else {
            let group = doc.add(Object::Dict(radio_root()));
            attach(doc, form, group, &path)?;
            group
        };
        append_radio_widget(doc, group, widget, page, bounds, export, existing)?;
        existing.map_or(full_name.clone(), |field| field.name.clone())
    } else {
        attach(doc, form, widget, &path)?;
        full_name
    };
    add_to_page(doc, target, widget)?;
    if radio.is_none() {
        redraw_field(doc, &name)?;
    }
    Ok(name)
}

const RADIO_DEFAULT_APPEARANCE: &str = "/ZaDb 0 Tf 0 g";

fn radio_root() -> Dict {
    [
        (b"FT".as_slice(), Object::name("Btn")),
        (b"Ff", Object::Int(i64::from(flags::RADIO | flags::NO_TOGGLE_TO_OFF))),
        (b"V", Object::name("Off")),
        (b"DA", Object::String(PdfString::literal(RADIO_DEFAULT_APPEARANCE.as_bytes().to_vec()))),
        (b"Kids", Object::Array(Vec::new())),
    ]
    .into_iter()
    .map(|(key, entry)| (key.to_vec(), entry))
    .collect()
}

fn append_radio_widget(
    doc: &mut Document,
    group: ObjRef,
    widget: ObjRef,
    page: usize,
    rect: [f64; 4],
    export: &str,
    existing: Option<&Field>,
) -> Result<(), FormError> {
    if let Some(existing) = existing
        && let [only] = existing.widgets.as_slice()
        && only.obj == group
    {
        split_merged(doc, existing, only)?;
    }
    let mut kids = list_of(doc, group, b"Kids");
    if let Some(existing) = existing {
        // A widget can be associated through its /Parent even when omitted from /Kids.
        // Keep the reader's existing widget order so any /Opt entries keep their meaning.
        for widget in &existing.widgets {
            if widget.obj != group && !kids.iter().any(|entry| entry.as_ref() == Some(widget.obj)) {
                kids.push(Object::Ref(widget.obj));
            }
        }
    }
    kids.push(Object::Ref(widget));
    let options = existing.and_then(Field::button_exports).map(|options| {
        options.iter().map(|(value, _)| value.as_str()).chain(std::iter::once(export)).map(|value| Object::String(PdfString::text(value))).collect()
    });
    doc.update_dict(group, |dict| {
        dict.set(b"Kids".to_vec(), Object::Array(kids));
        if let Some(options) = options {
            dict.set(b"Opt".to_vec(), Object::Array(options));
        }
    })?;
    doc.update_dict(widget, |dict| dict.set(b"Parent".to_vec(), Object::Ref(group)))?;
    let drawing = Widget {
        obj: widget,
        page: Some(page),
        rect,
        on_state: Some(export.to_owned()),
        state: Some("Off".into()),
        tab: usize::MAX,
        locked: false,
        hidden: false,
        read_only: false,
        rotation: 0,
        caption: None,
        mouse_up_script: None,
        mouse_down: false,
        list: None,
        round: true,
    };
    let da = existing.map_or(RADIO_DEFAULT_APPEARANCE, |field| field.da.as_str());
    let ap = appearance::check_box_states(doc, &drawing, FieldKind::Radio, export, da);
    doc.update_dict(widget, |dict| dict.set(b"AP".to_vec(), Object::Dict(ap)))?;
    Ok(())
}

/// The part of a new widget determined by its field kind. The caller handles
/// attaching it to the field tree and painting its appearance.
fn new_widget(page: ObjRef, rect: [f64; 4], kind: &NewField) -> Result<Dict, FormError> {
    let mut widget = widget_dict(page, rect);
    match kind {
        NewField::Text { .. } | NewField::Signature => {}
        NewField::Comb { cells } => {
            let Ok(limit @ 1..) = i64::try_from(*cells) else {
                return invalid("a comb of characters needs a positive character limit");
            };
            widget.set(b"MaxLen".to_vec(), Object::Int(limit));
        }
        NewField::Date => {
            let mut actions = Dict::new();
            for (key, source) in [(b"F".as_slice(), "AFDate_FormatEx(\"mm/dd/yyyy\");"), (b"K", "AFDate_KeystrokeEx(\"mm/dd/yyyy\");")] {
                actions.set(key.to_vec(), inline_script(source));
            }
            widget.set(b"AA".to_vec(), Object::Dict(actions));
        }
        NewField::CheckBox => {
            widget.set(b"V".to_vec(), Object::name("Off"));
            widget.set(b"AS".to_vec(), Object::name("Off"));
        }
        NewField::Radio { export, .. } => {
            if export.trim().is_empty() || export == "Off" {
                return invalid("a radio button needs an export value other than Off");
            }
            widget.set(b"AS".to_vec(), Object::name("Off"));
            widget.set(appearance::ROUND_RADIO_KEY.to_vec(), Object::Bool(true));
            return Ok(widget);
        }
        NewField::Combo { options, .. } | NewField::List { options, .. } => {
            widget.set(b"Opt".to_vec(), Object::Array(options.iter().map(|option| Object::String(PdfString::text(option))).collect()));
        }
        NewField::Button { caption } => {
            let mut look = widget.get(b"MK").and_then(Object::as_dict).cloned().unwrap_or_default();
            look.set(b"BG".to_vec(), rgb([0.86, 0.86, 0.86]));
            look.set(b"CA".to_vec(), PdfString::text(caption));
            widget.set(b"MK".to_vec(), Object::Dict(look));
        }
        NewField::Image => {
            let mut look = widget.get(b"MK").and_then(Object::as_dict).cloned().unwrap_or_default();
            look.remove(b"BC");
            look.remove(b"BG");
            look.set(b"TP".to_vec(), Object::Int(1));
            widget.set(b"MK".to_vec(), Object::Dict(look));
            widget.set(b"A".to_vec(), inline_script("event.target.buttonImportIcon();"));
        }
    }
    let (_, field_type, da, flags) = kind.description();
    if let Some(field_type) = field_type {
        widget.set(b"FT".to_vec(), Object::name(field_type));
    }
    if let Some(da) = da {
        widget.set(b"DA".to_vec(), PdfString::literal(da.as_bytes().to_vec()));
    }
    if let Some(flags) = flags {
        widget.set(b"Ff".to_vec(), Object::Int(i64::from(flags)));
    }
    Ok(widget)
}

fn inline_script(source: &str) -> Object {
    crate::javascript_dictionary(PdfString::literal(source.as_bytes().to_vec()))
}

/// Delete a field: its widgets leave their pages and the field leaves the form.
pub fn delete_field(doc: &mut Document, name: &str) -> Result<(), FormError> {
    let f = fields(doc).into_iter().find(|f| f.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    delete_found_field(doc, f)
}

/// [`delete_field`] for the field object `obj`, when separate fields share one name.
pub fn delete_field_object(doc: &mut Document, obj: ObjRef) -> Result<(), FormError> {
    let f = fields(doc).into_iter().find(|f| f.obj == obj).ok_or_else(|| FormError::NoSuchField(format!("{obj:?}")))?;
    delete_found_field(doc, f)
}

/// Delete widget `widget` (an index into the field's widgets) of the field `name`, keeping the
/// field and its other widgets: one radio button of a group, or one copy of a duplicated field,
/// as Acrobat's Prepare Form deletes the selected one (#4609). A field with one widget is deleted
/// whole. A per-widget `/Opt` entry goes with its widget, and a check box or radio group that was
/// on through the deleted widget alone turns off.
pub fn delete_widget(doc: &mut Document, name: &str, widget: usize) -> Result<(), FormError> {
    let field = fields(doc).into_iter().find(|f| f.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let deleted = field.widgets.get(widget).ok_or_else(|| FormError::Invalid(format!("{name} has no widget {}", widget.saturating_add(1))))?;
    if field.widgets.len() < 2 || deleted.obj == field.obj {
        return delete_found_field(doc, field);
    }

    let reference = deleted.obj;
    drop_from_pages(doc, &[reference].into_iter().collect())?;
    detach(doc, reference)?;
    drop_from_calculation_order(doc, |entry| entry == reference)?;

    let object = doc.get(field.obj);
    let Some(dict) = object.as_dict() else { return Ok(()) };
    let mut changes = Vec::with_capacity(4);
    if let Some(children) = dict.get(b"Kids").map(|raw| doc.resolve(raw))
        && let Some(children) = children.as_array().filter(|children| children.iter().any(|child| child.as_ref() == Some(reference)))
    {
        changes.push((b"Kids".as_slice(), Object::Array(children.iter().filter(|child| child.as_ref() != Some(reference)).cloned().collect())));
    }
    if matches!(field.kind, FieldKind::CheckBox | FieldKind::Radio)
        && field.options.len() == field.widgets.len()
        && let Some(options) = dict.get(b"Opt").map(|raw| doc.resolve(raw))
        && let Some(options) = options.as_array().filter(|options| options.len() == field.widgets.len())
    {
        changes.push((b"Opt", Object::Array(options[..widget].iter().chain(&options[widget + 1..]).cloned().collect())));
    }

    if let Some(on) = deleted.on_state.as_deref() {
        let mut remains_visible = false;
        let mut can_reappear = false;
        for other in field.widgets[..widget].iter().chain(&field.widgets[widget + 1..]) {
            remains_visible |= other.state.as_deref() == Some(on);
            can_reappear |= other.on_state.as_deref() == Some(on);
        }
        if !remains_visible && dict.contains(b"V") && field.value.iter().any(|value| value == on) {
            changes.push((b"V", Object::name("Off")));
        }
        if !can_reappear && dict.get(b"DV").is_some_and(|value| doc.resolve(value).as_name() == Some(on.as_bytes())) {
            changes.push((b"DV", Object::name("Off")));
        }
    }
    if !changes.is_empty() {
        doc.update_dict(field.obj, |dict| {
            for (key, value) in changes {
                dict.set(key.to_vec(), value);
            }
        })?;
    }
    Ok(())
}

fn delete_found_field(doc: &mut Document, field: Field) -> Result<(), FormError> {
    let mut remove: std::collections::HashSet<_> = field.widgets.into_iter().map(|widget| widget.obj).collect();
    let mut parent = doc.get(field.obj).as_dict().and_then(|dict| dict.reference(b"Parent"));
    detach(doc, field.obj)?;

    // Once a parent has no children it is itself a terminal field. Remove that chain as
    // part of the same edit so hidden parents do not retain inheritable values.
    let mut empty = std::collections::HashSet::new();
    for _ in 0..64 {
        let Some(candidate) = parent.filter(|candidate| empty.insert(*candidate)) else { break };
        let object = doc.get(candidate);
        let Some(dict) = object.as_dict() else { break };
        let children = dict.get(b"Kids").map(|raw| doc.resolve(raw));
        if !children.as_deref().and_then(Object::as_array).is_some_and(Vec::is_empty) {
            break;
        }
        remove.insert(candidate);
        parent = dict.reference(b"Parent");
        detach(doc, candidate)?;
    }
    drop_from_pages(doc, &remove)?;
    drop_from_calculation_order(doc, |reference| reference == field.obj || remove.contains(&reference))
}

/// Take these annotations off the pages listing them.
fn drop_from_pages(doc: &mut Document, widgets: &std::collections::HashSet<ObjRef>) -> Result<(), FormError> {
    if widgets.is_empty() {
        return Ok(());
    }
    for page in page_refs(doc) {
        let object = doc.get(page);
        let Some(raw) = object.as_dict().and_then(|dict| dict.get(b"Annots")) else { continue };
        let indirect = raw.as_ref();
        let resolved = indirect.map(|_| doc.resolve(raw));
        let Some(list) = resolved.as_deref().unwrap_or(raw).as_array() else { continue };
        let remove = |item: &Object| item.as_ref().is_some_and(|reference| widgets.contains(&reference));
        let Some(first) = list.iter().position(remove) else { continue };
        let saved = list[..first].iter().chain(list[first + 1..].iter().filter(|item| !remove(item))).cloned().collect();
        let updated = Object::Array(saved);
        if let Some(reference) = indirect.filter(|&reference| doc.get(reference).as_array().is_some()) {
            doc.set(reference, updated);
        } else {
            doc.update_dict(page, |dict| dict.set(b"Annots".to_vec(), updated))?;
        }
    }
    Ok(())
}

/// Remove the `/CO` entries `gone` matches, whether the form and the array are held directly or
/// by reference.
pub(super) fn drop_from_calculation_order(doc: &mut Document, gone: impl Fn(ObjRef) -> bool) -> Result<(), FormError> {
    let Some(root) = doc.root() else { return Ok(()) };
    let catalog = doc.get(root);
    let Some(raw) = catalog.as_dict().and_then(|dict| dict.get(b"AcroForm")) else { return Ok(()) };
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    let Some(form) = resolved.as_deref().unwrap_or(raw).as_dict() else { return Ok(()) };
    let Some(entry) = form.get(b"CO") else { return Ok(()) };

    let referenced = entry.as_ref().map(|_| doc.resolve(entry));
    let Some(order) = referenced.as_deref().unwrap_or(entry).as_array() else { return Ok(()) };
    let replacement: Vec<_> = order.iter().filter(|object| !object.as_ref().is_some_and(&gone)).cloned().collect();
    if replacement.len() != order.len() {
        replace_calculation_order(doc, root, form, raw.as_ref(), entry.as_ref(), replacement)?;
    }
    Ok(())
}

fn replace_calculation_order(
    doc: &mut Document,
    root: ObjRef,
    form: &Dict,
    form_ref: Option<ObjRef>,
    order_ref: Option<ObjRef>,
    replacement: Vec<Object>,
) -> Result<(), FormError> {
    let value = Object::Array(replacement);
    if let Some(order_ref) = order_ref.filter(|&r| doc.get(r).as_array().is_some()) {
        doc.set(order_ref, value);
    } else if let Some(form_ref) = form_ref {
        doc.update_dict(form_ref, |dict| dict.set(b"CO".to_vec(), value))?;
    } else {
        let mut updated = form.clone();
        updated.set(b"CO".to_vec(), value);
        doc.update_dict(root, |dict| dict.set(b"AcroForm".to_vec(), Object::Dict(updated)))?;
    }
    Ok(())
}

/// Widget-only keys: they stay with each widget when a merged field is split.
pub(super) const WIDGET_KEYS: [&[u8]; 14] =
    [b"Type", b"Subtype", b"Rect", b"P", b"AP", b"AS", b"MK", b"F", b"BS", b"Border", b"H", b"StructParent", b"A", appearance::ROUND_RADIO_KEY];

/// The `/AA` triggers of a widget annotation (ISO 32000-2 §12.6.3, Table 197). The rest (`K`,
/// `F`, `V`, `C`, Table 199) belong to the field.
const WIDGET_TRIGGERS: [&[u8]; 10] = [b"E", b"X", b"D", b"U", b"Fo", b"Bl", b"PO", b"PC", b"PV", b"PI"];

/// Split additional-actions dictionary `aa` into the widget's triggers and the field's.
/// An empty half is `None`.
pub(super) fn split_triggers(actions: &Dict) -> (Option<Dict>, Option<Dict>) {
    let (widget, field) = actions.iter().fold((Dict::new(), Dict::new()), |(mut widget, mut field), (key, value)| {
        let owner = if WIDGET_TRIGGERS.contains(&key.as_slice()) { &mut widget } else { &mut field };
        owner.set(key.clone(), value.clone());
        (widget, field)
    });
    ((!widget.is_empty()).then_some(widget), (!field.is_empty()).then_some(field))
}

/// Copy one widget into a new, independently named field on a page.
///
/// The field's current value and properties are copied, but the new field has its own value and
/// its own appearance streams. Radio groups and signature fields require special handling and are
/// not supported here.
pub fn copy_field(doc: &mut Document, name: &str, widget: usize, page: usize, rect: [f64; 4], new_name: &str) -> Result<(), FormError> {
    let all = fields(doc);
    let source = all.iter().find(|field| field.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let model = copyable_widget(source, widget)?;
    let page = crate::read::walk_pages(doc).nth(page).ok_or_else(|| FormError::Invalid(format!("page {} does not exist", page.saturating_add(1))))?;
    let sides = [rect[2] - rect[0], rect[3] - rect[1]];
    if rect.iter().any(|coordinate| !coordinate.is_finite()) || sides.iter().any(|&side| !side.is_finite() || side < MIN_FIELD_SIDE) {
        return invalid("the field is too small");
    }
    let parts = name_parts(new_name)?;
    if let Some(conflict) = all.iter().find_map(|field| clash(new_name, &field.name)) {
        return invalid(conflict);
    }

    let mut copy = copy_source(doc, source, model)?;
    prepare_grid_widget(doc, source, widget, &mut copy);
    copy.set(b"P".to_vec(), Object::Ref(page));
    copy.set(b"Rect".to_vec(), Object::Array(rect.map(Object::Real).to_vec()));
    let keeps_drawing =
        copy.get(b"AP").is_some_and(|raw| matches!(doc.resolve(raw).as_ref(), Object::Dict(appearances) if appearances.contains(b"N")));

    let owner = ensure_form(doc)?;
    let reference = doc.add(Object::Dict(copy));
    attach(doc, owner, reference, &parts)?;
    add_to_page(doc, page, reference)?;
    if !keeps_drawing {
        redraw_field(doc, new_name)?;
    }
    Ok(())
}

fn prepare_grid_widget(doc: &mut Document, source: &Field, widget: usize, copy: &mut Dict) {
    for key in COPY_DROPS {
        copy.remove(key);
    }
    if source.kind == FieldKind::CheckBox && copy.contains(b"Opt") {
        if source.options.len() == source.widgets.len()
            && let Some((export, _)) = source.options.get(widget)
        {
            copy.set(b"Opt".to_vec(), Object::Array(vec![Object::String(PdfString::text(export))]));
        } else {
            copy.remove(b"Opt");
        }
    }
    super::copy::own_look(doc, copy);
}

/// The widget `widget` of `f`, when [`copy_field`] can copy it: a text field, or a check box
/// whose widgets all have one on state and one export value. A widget without an on state
/// counts as a different value.
pub fn copyable_widget(field: &Field, index: usize) -> Result<&Widget, FormError> {
    match field.kind {
        FieldKind::Text => {}
        FieldKind::CheckBox => {
            if let [first, rest @ ..] = field.widgets.as_slice()
                && !rest.is_empty()
            {
                let initial_state = first.on_state.as_deref();
                let initial_export = field.export_of(0);
                let compatible = initial_state.is_some()
                    && rest
                        .iter()
                        .enumerate()
                        .all(|(offset, widget)| widget.on_state.as_deref() == initial_state && field.export_of(offset + 1) == initial_export);
                if !compatible {
                    return invalid("a check box whose widgets export different values cannot yet be copied into a grid");
                }
            }
        }
        _ => return invalid("only text fields and check boxes can be copied into a grid"),
    }
    field.widgets.get(index).ok_or_else(|| FormError::Invalid(format!("{} has no widget {}", field.name, index.saturating_add(1))))
}

/// The field dictionary of `f` with what it inherits and, when the widget `w` is separate, the
/// widget's own entries merged in: one merged field/widget dictionary for the copy.
fn copy_source(doc: &Document, field: &Field, widget: &Widget) -> Result<Dict, FormError> {
    let source = doc.get(field.obj);
    let mut copy = source.as_dict().cloned().ok_or_else(|| FormError::Invalid("field is not a dictionary".into()))?;
    for (key, value) in inherited(doc, field.obj).iter() {
        copy.set(key.clone(), value.clone());
    }
    if widget.obj == field.obj {
        return Ok(copy);
    }

    let annotation = doc.get(widget.obj);
    let annotation = annotation.as_dict().ok_or_else(|| FormError::Invalid("widget is not a dictionary".into()))?;
    for (key, value) in annotation.iter() {
        let key_bytes = key.as_slice();
        if !matches!(key_bytes, b"AA" | b"Ff") && !COPY_DROPS.contains(&key_bytes) && !copy.contains(key_bytes) {
            copy.set(key.clone(), value.clone());
        }
    }
    for key in WIDGET_KEYS.into_iter().chain([b"DA".as_slice()]) {
        if let Some(value) = annotation.get(key) {
            copy.set(key.to_vec(), value.clone());
        }
    }
    if widget.read_only {
        let current = copy.get(b"Ff").and_then(|raw| doc.resolve(raw).as_int()).unwrap_or_default();
        copy.set(b"Ff".to_vec(), Object::Int(current | i64::from(flags::READ_ONLY)));
    }

    let field_actions = copy.get(b"AA").map(|raw| doc.resolve(raw));
    let widget_actions = annotation.get(b"AA").map(|raw| doc.resolve(raw));
    let mut actions = field_actions.as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
    if let Some(widget_actions) = widget_actions.as_deref().and_then(Object::as_dict) {
        for (key, value) in widget_actions.iter() {
            actions.set(key.clone(), value.clone());
        }
    }
    if !actions.is_empty() {
        copy.set(b"AA".to_vec(), Object::Dict(actions));
    }
    Ok(copy)
}

/// Duplicate a field onto other pages (Acrobat: right-click a field ▸ Duplicate): each page
/// gets a widget at the same place, belonging to the same field, so they share one value.
/// A field that is its own widget is first split into a field and a widget kid. Returns how
/// many widgets were added (pages that already have one are skipped).
pub fn duplicate_field(doc: &mut Document, name: &str, pages: &[usize]) -> Result<usize, FormError> {
    let field = fields(doc).into_iter().find(|field| field.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let model = field.widgets.first().ok_or_else(|| FormError::Invalid(format!("{name} has no widget")))?;
    let document_pages = page_refs(doc);
    let occupied: std::collections::HashSet<_> = field.widgets.iter().filter_map(|widget| widget.page).collect();
    let mut destinations = Vec::with_capacity(pages.len());
    for &page in pages {
        let reference = document_pages.get(page).ok_or_else(|| FormError::Invalid(format!("page {} does not exist", page.saturating_add(1))))?;
        if !occupied.contains(&page) {
            destinations.push(*reference);
        }
    }
    if destinations.is_empty() {
        return Ok(0);
    }

    let model_ref = if model.obj == field.obj { split_merged(doc, &field, model)? } else { model.obj };
    let object = doc.get(model_ref);
    let mut template = object.as_dict().cloned().unwrap_or_default();
    template.set(b"Parent".to_vec(), Object::Ref(field.obj));
    template.remove(b"StructParent");

    let mut kids = super::tree::list_of(doc, field.obj, b"Kids");
    kids.reserve(destinations.len());
    let count = destinations.len();
    for page in destinations {
        let mut widget = template.clone();
        widget.set(b"P".to_vec(), Object::Ref(page));
        let reference = doc.add(Object::Dict(widget));
        add_to_page(doc, page, reference)?;
        kids.push(Object::Ref(reference));
    }
    doc.update_dict(field.obj, |dict| dict.set(b"Kids".to_vec(), Object::Array(kids)))?;
    redraw_field(doc, name)?;
    Ok(count)
}

/// Split field `f`, which is also its only widget `model`, into a field and one widget kid that
/// takes the widget's keys and its place in the page's `/Annots`. Returns the kid.
pub(super) fn split_merged(doc: &mut Document, field: &Field, model: &Widget) -> Result<ObjRef, FormError> {
    let old = doc.get(field.obj);
    let Some(mut parent) = old.as_dict().cloned() else {
        return invalid("field is not a dictionary");
    };
    let mut widget = Dict::new();
    for key in WIDGET_KEYS {
        if let Some(value) = parent.remove(key) {
            widget.set(key.to_vec(), value);
        }
    }
    if let Some(actions) = parent.get(b"AA").map(|value| doc.resolve(value))
        && let Some(actions) = actions.as_dict()
    {
        let (for_widget, for_field) = split_triggers(actions);
        if let Some(aa) = for_widget {
            widget.set(b"AA".to_vec(), Object::Dict(aa));
        }
        if let Some(aa) = for_field {
            parent.set(b"AA".to_vec(), Object::Dict(aa));
        } else {
            parent.remove(b"AA");
        }
    }
    widget.set(b"Parent".to_vec(), Object::Ref(field.obj));
    let reference = doc.add(Object::Dict(widget));
    parent.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(reference)]));
    doc.update_dict(field.obj, |dict| *dict = parent)?;

    if let Some(page) = model.page.and_then(|page| crate::read::walk_pages(doc).nth(page)) {
        let container = doc.get(page);
        if let Some(raw) = container.as_dict().and_then(|dict| dict.get(b"Annots")) {
            let update = |mut entries: Vec<Object>| {
                for entry in &mut entries {
                    if entry.as_ref() == Some(field.obj) {
                        *entry = Object::Ref(reference);
                    }
                }
                Object::Array(entries)
            };
            match raw {
                Object::Ref(array) => {
                    let entries = doc.get(*array).as_array().cloned().unwrap_or_default();
                    doc.set(*array, update(entries));
                }
                Object::Array(entries) => doc.update_dict(page, |dict| dict.set(b"Annots".to_vec(), update(entries.clone())))?,
                _ => {}
            }
        }
    }
    Ok(reference)
}
