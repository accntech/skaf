use super::host::{
    FieldKey, arg, charge, colour, error, function, host, inspect_field, kind_of, s, strings, text, text_bytes, text_line, value_for, value_of,
    with_field, write, write_value,
};
use super::model::{DISPLAY_HIDDEN, DISPLAY_VISIBLE, FieldType, Request};
use super::{Attribute, Context, JsArray, JsObject, JsResult, JsString, JsValue, NativeFunction, ObjectInitializer, js_string};

/// Resolve public name lookups to their first matching object, preserving ordinary getField behavior.
pub(crate) fn field_object(ctx: &mut Context, name: &str) -> JsObject {
    let field = host(ctx).ok().and_then(|h| h.borrow().fields.iter().find(|f| f.name == name).map(|f| (f.object_id, f.instance_id)));
    let (id, token) = field.unwrap_or_default();
    cached_field(ctx, name, id, token)
}

pub(crate) fn field_object_by_id(ctx: &mut Context, name: &str, id: Option<u64>) -> JsObject {
    let token = host(ctx)
        .ok()
        .and_then(|h| h.borrow().fields.iter().find(|f| f.object_id == id && (id.is_some() || f.name == name)).map(|f| f.instance_id))
        .unwrap_or_default();
    cached_field(ctx, name, id, token)
}

fn cached_field(ctx: &mut Context, name: &str, id: Option<u64>, token: u64) -> JsObject {
    let key = crate::host::field_cache_key(name, id, token);
    if let Some(object) = host(ctx).ok().and_then(|h| h.borrow().objects.get(&key).cloned()) {
        return object;
    }
    let object = field_object_new(ctx, name, id, token);
    if let Ok(h) = host(ctx)
        && h.borrow().field_keys.contains_key(&key)
    {
        h.borrow_mut().objects.insert(key, object.clone());
    }
    object
}
type FieldMethod = fn(&JsValue, &[JsValue], &FieldKey, &mut Context) -> JsResult<JsValue>;
const METHODS: &[(&str, usize, FieldMethod)] = &[
    ("getItemAt", 2, get_item_at),
    ("isBoxChecked", 1, is_checked),
    ("checkThisBox", 2, check_box),
    ("setFocus", 0, focus),
    ("setAction", 2, set_action),
    ("setItems", 1, set_items),
    ("buttonGetIcon", 1, crate::icons::get),
    ("buttonSetIcon", 2, crate::icons::set),
    ("buttonGetCaption", 1, get_caption),
    ("buttonSetCaption", 2, set_caption),
];

fn normal_face(argument: Option<&JsValue>, ctx: &mut Context) -> JsResult<()> {
    if let Some(v) = argument
        && v.to_number(ctx)? != 0.0
    {
        return Err(error("only the normal button face (0) is supported"));
    }
    Ok(())
}

fn get_caption(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    with_field(ctx, key, |field, ctx| {
        if field.kind != FieldType::Button {
            return Err(error(format!("{} is not a push button", field.name)));
        }
        normal_face(args.first(), ctx)?;
        Ok(s(field.caption.as_deref().unwrap_or_default()))
    })?
}

fn set_caption(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    if kind_of(ctx, key)? != FieldType::Button {
        return Err(error("buttonSetCaption is only available on push buttons"));
    }
    let Some(raw) = args.first() else {
        return Err(error("buttonSetCaption requires a caption argument"));
    };
    let label = text_line(raw, ctx)?;
    normal_face(args.get(1), ctx)?;
    if host(ctx)?.borrow().event_name == "Format" {
        return Err(error("buttonSetCaption is not available in a Format event"));
    }
    charge(ctx, key, |field| field.caption.as_ref().map_or(0, String::len), label.len())?;
    write(ctx, key, move |field| {
        // Widget zero can already have the requested label while a sibling differs.
        field.caption_written = true;
        field.caption = Some(label);
    })?;
    Ok(JsValue::undefined())
}

fn get_item_at(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    with_field(ctx, key, |field, ctx| {
        let requested = arg(args, 0).to_number(ctx)?;
        let options = &field.options;
        let position = if requested < 0.0 { options.len().saturating_sub(1) } else { requested as usize };
        let Some((value, label)) = options.get(position) else {
            return Err(error(format!("{} has no item {position}", field.name)));
        };
        Ok(s(if args.get(1).is_some_and(|v| !v.to_boolean()) { label } else { value }))
    })?
}

fn is_checked(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    with_field(ctx, key, |field, ctx| {
        let widget = arg(args, 0).to_number(ctx)? as usize;
        let choice = field.options.get(widget).zip(field.value.first());
        Ok(choice.is_some_and(|((export, _), selected)| export == selected).into())
    })?
}

fn check_box(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    let selected = with_field(ctx, key, |field, ctx| -> JsResult<String> {
        let slot = arg(args, 0).to_number(ctx)? as usize;
        match field.options.get(slot) {
            Some((value, _)) => Ok(value.clone()),
            None => Err(error(format!("{} has no widget {slot}", field.name))),
        }
    })??;
    let clear = args.get(1).is_some_and(|flag| !flag.to_boolean());
    write(ctx, key, move |field| {
        if !clear || field.value.first() == Some(&selected) {
            field.value.clear();
        }
        if !clear {
            field.value.push(selected);
        }
    })?;
    Ok(JsValue::undefined())
}

fn focus(_: &JsValue, _: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    let request = inspect_field(ctx, key, |field| {
        let name = field.name.clone();
        if let Some(object_id) = field.object_id { Request::FocusField { name, object_id } } else { Request::Focus(name) }
    })?;
    host(ctx)?.borrow_mut().request(request);
    Ok(JsValue::undefined())
}

fn set_action(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    let trigger = text(&arg(args, 0), ctx)?;
    let Some(&event) = SET_ACTION_TRIGGERS.iter().find(|&&candidate| candidate == trigger) else {
        let names = SET_ACTION_TRIGGERS.join(", ");
        return Err(error(format!("setAction: unknown trigger {trigger:?}; use one of {names}")));
    };
    let source = text(&arg(args, 1), ctx)?;
    if let Some(reason) = crate::run::refuse(&source) {
        return Err(error(format!("setAction: {reason}")));
    }
    charge(ctx, key, |field| field.actions.iter().find(|(name, _)| name == event).map_or(0, |(_, old)| old.len()), source.len())?;
    write(ctx, key, move |field| {
        let actions = &mut field.actions;
        if let Some(old) = actions.iter().position(|(name, _)| name == event) {
            actions.remove(old);
        }
        actions.push((trigger, source));
    })?;
    Ok(JsValue::undefined())
}

fn option_pair(item: JsValue, ctx: &mut Context) -> JsResult<(String, String)> {
    let Some(array) = item.as_object().filter(JsObject::is_array) else {
        let single = text(&item, ctx)?;
        return Ok((single.clone(), single));
    };
    let pair = JsArray::from_object(array)?;
    let label = text(&pair.get(0, ctx)?, ctx)?;
    let raw = pair.get(1, ctx)?;
    let value = if raw.is_undefined() { label.clone() } else { text(&raw, ctx)? };
    Ok((value, label))
}

fn set_items(_: &JsValue, args: &[JsValue], key: &FieldKey, ctx: &mut Context) -> JsResult<JsValue> {
    inspect_field(ctx, key, |field| match field.kind {
        FieldType::ComboBox | FieldType::ListBox => Ok(()),
        _ => Err(error(format!("setItems: {} is not a combo box or list box", field.name))),
    })??;
    let Some(input) = args.first().and_then(JsValue::as_object).filter(JsObject::is_array) else {
        return Err(error("setItems needs an array of items"));
    };
    let list = JsArray::from_object(input)?;
    let count = list.length(ctx)?;
    if count > MAX_ITEMS as u64 {
        return Err(error(format!("setItems: at most {MAX_ITEMS} items")));
    }
    let mut options = Vec::with_capacity(count as usize);
    let mut left = MAX_ITEM_BYTES;
    for slot in 0..count {
        let pair = option_pair(list.get(slot, ctx)?, ctx)?;
        left = left.checked_sub(pair.0.len()).and_then(|n| n.checked_sub(pair.1.len())).ok_or_else(|| error("setItems: the items are too long"))?;
        options.push(pair);
    }
    charge(ctx, key, |field| field.options.iter().map(|(a, b)| a.len() + b.len()).sum(), MAX_ITEM_BYTES - left)?;
    write(ctx, key, move |field| {
        if !field.value.is_empty() {
            let allowed: std::collections::HashSet<_> = options.iter().map(|(value, _)| value.as_str()).collect();
            field.value.retain(|value| allowed.contains(value.as_str()));
        }
        if field.value.is_empty()
            && let Some((first, _)) = options.first()
        {
            field.value.push(first.clone());
        }
        field.options = options;
    })?;
    Ok(JsValue::undefined())
}

fn field_object_new(ctx: &mut Context, name: &str, id: Option<u64>, token: u64) -> JsObject {
    let n = (JsString::from(name), id, token);
    let rw = Attribute::CONFIGURABLE | Attribute::ENUMERABLE;
    // The owning Doc is the realm itself, not a snapshot of its current metadata.
    // Keep this back-reference non-enumerable so JSON.stringify(field) does not
    // recurse through its document. See the Acrobat API Reference, Field.doc.
    let document = ctx.global_object();
    let accessors = FIELD_PROPERTIES.map(|(property, writable)| {
        let getter = function(ctx, NativeFunction::from_copy_closure_with_captures(move |_, _, key, c| read_property(property, key, c), n.clone()));
        let setter = writable.then(|| {
            function(ctx, NativeFunction::from_copy_closure_with_captures(move |_, args, key, c| write_property(property, key, args, c), n.clone()))
        });
        (JsString::from(property), getter, setter)
    });
    let mut object = ObjectInitializer::new(ctx);
    object.property(js_string!("doc"), document, Attribute::READONLY);
    for (property, getter, setter) in accessors {
        object.accessor(property, Some(getter), setter, rw);
    }
    for &(method, arity, callback) in METHODS {
        object.function(NativeFunction::from_copy_closure_with_captures(callback, n.clone()), JsString::from(method), arity);
    }
    object.build()
}

const FIELD_PROPERTIES: [(&str, bool); 21] = [
    ("value", true),
    ("valueAsString", false),
    ("defaultValue", false),
    ("type", false),
    ("name", false),
    ("readonly", true),
    ("required", true),
    ("display", true),
    ("hidden", true),
    ("numItems", false),
    ("charLimit", false),
    ("exportValues", false),
    ("currentValueIndices", false),
    ("textColor", true),
    ("fillColor", true),
    ("textSize", true),
    ("lineWidth", true),
    ("borderStyle", true),
    ("userName", true),
    ("strokeColor", true),
    ("rect", true),
];

fn read_property(property: &str, key: &FieldKey, c: &mut Context) -> JsResult<JsValue> {
    super::host::with_field(c, key, |f, c| match property {
        "value" => value_of(f, c),
        "valueAsString" => match f.kind {
            FieldType::CheckBox | FieldType::RadioButton => s(f.value.first().map_or("Off", String::as_str)),
            _ => s(&f.value.join(",")),
        },
        "defaultValue" => s(f.default.first().map_or("", String::as_str)),
        "type" => s(f.kind.name()),
        "name" => s(&f.name),
        "readonly" => f.readonly.into(),
        "required" => f.required.into(),
        "display" => f.display.into(),
        "hidden" => (f.display == DISPLAY_HIDDEN).into(),
        "numItems" => (f.options.len() as f64).into(),
        "charLimit" => (f.char_limit.unwrap_or(0) as f64).into(),
        "exportValues" => JsArray::from_iter(f.options.iter().map(|o| s(&o.0)), c).into(),
        "currentValueIndices" => {
            let selected: std::collections::HashSet<_> = f.value.iter().collect();
            let mut found = f.options.iter().enumerate().filter(|(_, o)| selected.contains(&o.0)).map(|(i, _)| JsValue::from(i as f64)).peekable();
            match found.next() {
                Some(first) if found.peek().is_none() => first,
                first => JsArray::from_iter(first.into_iter().chain(found), c).into(),
            }
        }
        "textColor" => colour(f.text_color.as_deref(), c),
        "fillColor" => colour(f.fill_color.as_deref(), c),
        "strokeColor" => colour(f.stroke_color.as_deref(), c),
        "textSize" => f.text_size.into(),
        "lineWidth" => f.line_width.into(),
        "borderStyle" => s(&f.border_style),
        "userName" => s(&f.user_name),
        "rect" => f.rect.map_or_else(JsValue::undefined, |r| JsArray::from_iter(r.map(JsValue::from), c).into()),
        _ => JsValue::undefined(),
    })
}

fn write_property(property: &str, key: &FieldKey, args: &[JsValue], c: &mut Context) -> JsResult<JsValue> {
    let value = arg(args, 0);
    match property {
        "value" => {
            let values = value_for(kind_of(c, key)?, strings(&value, c)?);
            charge(c, key, |f| text_bytes(&f.value), text_bytes(&values))?;
            write_value(c, key, values)?;
        }
        "readonly" | "required" | "hidden" => {
            let flag = value.to_boolean();
            write(c, key, |f| match property {
                "readonly" => f.readonly = flag,
                "required" => f.required = flag,
                _ => f.display = if flag { DISPLAY_HIDDEN } else { DISPLAY_VISIBLE },
            })?;
        }
        "display" => {
            let code = (value.to_number(c)? as i32).clamp(0, 3);
            write(c, key, |f| f.display = code)?;
        }
        "textColor" | "fillColor" | "strokeColor" => {
            let parts = strings(&value, c)?;
            charge(
                c,
                key,
                |f| {
                    match property {
                        "textColor" => &f.text_color,
                        "fillColor" => &f.fill_color,
                        _ => &f.stroke_color,
                    }
                    .as_deref()
                    .map_or(0, text_bytes)
                },
                text_bytes(&parts),
            )?;
            write(c, key, |f| {
                *(match property {
                    "textColor" => &mut f.text_color,
                    "fillColor" => &mut f.fill_color,
                    _ => &mut f.stroke_color,
                }) = Some(parts.into())
            })?;
        }
        "textSize" | "lineWidth" => {
            let number = value.to_number(c)?;
            let max = if property == "textSize" { 300.0 } else { 12.0 };
            if !(0.0..=max).contains(&number) {
                return Err(error(format!("{property} must be between 0 and {max}")));
            }
            write(c, key, |f| if property == "textSize" { f.text_size = number } else { f.line_width = number })?;
        }
        "borderStyle" => {
            let style = text(&value, c)?;
            if !matches!(style.as_str(), "solid" | "dashed" | "beveled" | "inset" | "underline") {
                return Err(error("unsupported borderStyle"));
            }
            write(c, key, |f| f.border_style = style)?;
        }
        "userName" => {
            let name = super::host::text_with_budget(&value, c, 4096, "userName is too long")?;
            write(c, key, |f| f.user_name = name)?;
        }
        "rect" => {
            let object = value.as_object().ok_or_else(|| error("rect needs an array"))?;
            let array = JsArray::from_object(object)?;
            if array.length(c)? != 4 {
                return Err(error("rect needs four coordinates"));
            }
            let mut coords = [0.0; 4];
            for (i, coord) in coords.iter_mut().enumerate() {
                *coord = array.get(i as u32, c)?.to_number(c)?;
                if !(-1e7..=1e7).contains(coord) {
                    return Err(error("rect coordinates are out of range"));
                }
            }
            if coords[0] > coords[2] || coords[1] < coords[3] {
                return Err(error("rect must use left, top, right, bottom order"));
            }
            write(c, key, |f| f.rect = Some(coords))?;
        }
        _ => return Err(error("unknown writable field property")),
    }
    Ok(JsValue::undefined())
}

/// The triggers `field.setAction` takes (Acrobat JavaScript reference, Field.setAction).
const SET_ACTION_TRIGGERS: [&str; 10] =
    ["MouseUp", "MouseDown", "MouseEnter", "MouseExit", "OnFocus", "OnBlur", "Keystroke", "Validate", "Calculate", "Format"];
/// Most items one `setItems` call takes, and most bytes of their texts and export values: a
/// script must not grow a field without bound.
const MAX_ITEMS: usize = 10_000;
const MAX_ITEM_BYTES: usize = 1 << 20;

// ── the document (global object) ────────────────────────────────────────────────────────────

pub(crate) fn get_field(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = text(&arg(args, 0), ctx)?;
    let snapshot = host(ctx)?.borrow().fields.clone();
    let mut child = None;
    for field in snapshot.iter() {
        if field.name == name {
            return Ok(cached_field(ctx, &field.name, field.object_id, field.instance_id).into());
        }
        if child.is_none() && field.name.strip_prefix(&name).is_some_and(|rest| rest.starts_with('.')) {
            child = Some(field);
        }
    }
    Ok(child.map_or_else(JsValue::null, |f| cached_field(ctx, &f.name, f.object_id, f.instance_id).into()))
}

pub(crate) fn get_nth_field_name(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let index = arg(args, 0).to_number(ctx)? as usize;
    Ok(host(ctx)?.borrow().fields.get(index).map_or_else(JsValue::null, |field| s(&field.name)))
}

pub(crate) fn reset_form(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    {
        let mut h = host(ctx)?.borrow_mut();
        if h.reset_calls >= crate::MAX_RESET_CALLS {
            h.reset_limit_exceeded = true;
            return Err(error("reset call limit exceeded"));
        }
        h.reset_calls = h.reset_calls.saturating_add(1);
    }
    let names = strings(&arg(args, 0), ctx)?;
    let mut h = host(ctx)?.borrow_mut();
    if !h.request(Request::Reset(names)) {
        return Ok(JsValue::undefined());
    }
    let super::host::Host { fields, changed, requests, .. } = &mut *h;
    let Some(Request::Reset(names)) = requests.last() else {
        return Ok(JsValue::undefined());
    };
    let selected: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
    for i in 0..fields.len() {
        let field = &fields[i];
        if !field.default_known || matches!(field.kind, FieldType::Button | FieldType::Signature) {
            continue;
        }
        let matches = selected.is_empty()
            || selected.contains(field.name.as_str())
            || field.name.match_indices('.').any(|(end, _)| selected.contains(&field.name[..end]));
        if matches {
            let live = &mut std::sync::Arc::make_mut(fields)[i];
            live.value.clone_from(&live.default);
            changed.insert(i);
        }
    }
    Ok(JsValue::undefined())
}

pub(crate) fn print(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    host(ctx)?.borrow_mut().request(Request::Print);
    Ok(JsValue::undefined())
}

pub(crate) fn submit_form(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let first = arg(args, 0);
    let url = if let Some(obj) = first.as_object().filter(|o| !o.is_array()) { obj.get(js_string!("cURL"), ctx)? } else { first };
    let url = super::host::text_line(&url, ctx)?;
    host(ctx)?.borrow_mut().request(Request::Submit(url));
    Ok(JsValue::undefined())
}

pub(crate) fn noop(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::undefined())
}

pub(crate) fn num_fields(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().fields.len() as f64))
}

pub(crate) fn page_num_get(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.page as f64))
}

pub(crate) fn page_num_set(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let requested = arg(args, 0).to_number(ctx)? as usize;
    host(ctx)?.borrow_mut().go_to_page(requested);
    Ok(JsValue::undefined())
}

// ── page templates (#1429) ──────────────────────────────────────────────────────────────────

/// A Template object (`this.getTemplate(name)`): its `name`, whether it is `hidden` (setting it
/// shows or hides the template's page), and `spawn` to add a page from it.
pub(crate) fn template_object(ctx: &mut Context, name: &str) -> JsObject {
    let name = boa_engine::gc::Gc::new(name.to_owned());
    let getter = NativeFunction::from_copy_closure_with_captures(|_, _, name, _| Ok(s(name)), name.clone());
    let hidden = NativeFunction::from_copy_closure_with_captures(
        |_, _, name, ctx| {
            let h = host(ctx)?.borrow();
            Ok(h.doc.templates.iter().find(|(n, _)| n == name.as_str()).is_some_and(|entry| entry.1).into())
        },
        name.clone(),
    );
    let update = NativeFunction::from_copy_closure_with_captures(
        |_, args, name, ctx| {
            let hide = arg(args, 0).to_boolean();
            let mut h = host(ctx)?.borrow_mut();
            if let Some(entry) = h.doc.templates.iter_mut().find(|(n, _)| n == name.as_str()) {
                entry.1 = hide;
            }
            h.request(Request::SetTemplateHidden { name: name.to_string(), hidden: hide });
            Ok(JsValue::undefined())
        },
        name.clone(),
    );
    let spawn = NativeFunction::from_copy_closure_with_captures(
        |_, args, name, ctx| {
            let action = spawn_request(name.to_string(), args, 0, ctx)?;
            host(ctx)?.borrow_mut().request(action);
            Ok(JsValue::null())
        },
        name,
    );
    let [read_name, read_hidden, write_hidden] = [getter, hidden, update].map(|native| function(ctx, native));
    let flags = Attribute::CONFIGURABLE | Attribute::ENUMERABLE;
    ObjectInitializer::new(ctx)
        .accessor(js_string!("name"), Some(read_name), None, flags)
        .accessor(js_string!("hidden"), Some(read_hidden), Some(write_hidden), flags)
        .function(spawn, js_string!("spawn"), 4)
        .build()
}

/// The request for a page from template `name`, from `spawn`'s arguments starting at `first`:
/// `(nPage, bRename, bOverlay)` or one object holding them. As in Acrobat, the page is 0 unless
/// given, and the fields are renamed and the page laid over unless asked otherwise.
fn spawn_request(name: String, args: &[JsValue], first: usize, ctx: &mut Context) -> JsResult<Request> {
    let positional = args.get(first..).unwrap_or_default();
    let options = positional.first().and_then(JsValue::as_object).filter(|o| !o.is_array());
    let mut read = |key: &str, i| match &options {
        Some(options) => options.get(JsString::from(key), ctx),
        None => Ok(arg(positional, i)),
    };
    let page = read("nPage", 0)?;
    let rename = read("bRename", 1)?;
    let overlay = read("bOverlay", 2)?;
    // Rust saturates float-to-usize casts, including infinities and NaN.
    let page = if page.is_undefined() { 0 } else { page.to_number(ctx)? as usize };
    Ok(Request::SpawnTemplate {
        name,
        page,
        rename: rename.is_undefined() || rename.to_boolean(),
        overlay: overlay.is_undefined() || overlay.to_boolean(),
    })
}

/// `this.getTemplate(cName)`: the Template object, or `null` when there is none of that name.
pub(crate) fn get_template(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = text(&arg(args, 0), ctx)?;
    Ok(if has_template(ctx, &name)? { template_object(ctx, &name).into() } else { JsValue::null() })
}

/// `this.spawnPageFromTemplate(cTemplate, nPage, bRename, bOverlay)`: the older way to spawn.
pub(crate) fn spawn_page_from_template(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let template = arg(args, 0);
    let named = template.as_object().filter(|obj| !obj.is_array());
    let first = usize::from(named.is_none());
    let template = if let Some(obj) = named { obj.get(js_string!("cTemplate"), ctx)? } else { template };
    let key = text(&template, ctx)?;
    if !has_template(ctx, &key)? {
        return Err(error(format!("there is no template named {key}")));
    }
    let action = spawn_request(key, args, first, ctx)?;
    host(ctx)?.borrow_mut().request(action);
    Ok(JsValue::null())
}

fn has_template(ctx: &Context, name: &str) -> JsResult<bool> {
    Ok(host(ctx)?.borrow().doc.templates.iter().any(|(key, _)| key == name))
}
