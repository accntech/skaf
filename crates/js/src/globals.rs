use super::document::{
    get_field, get_nth_field_name, get_template, noop, num_fields, page_num_get, page_num_set, print, reset_form, spawn_page_from_template,
    submit_form, template_object,
};
use super::format::{printd, printf, printx, scand};
use super::host::{arg, error, function, host, s, strings, text, text_line};
use super::model::{DISPLAY_HIDDEN, DISPLAY_NO_PRINT, DISPLAY_NO_VIEW, DISPLAY_VISIBLE, Event, Panel, Request};
use super::{
    Arc, Attribute, Context, JsArray, JsObject, JsResult, JsString, JsValue, Message, MessageButtons, MessageIcon, NativeFunction, ObjectInitializer,
    Source, js_string,
};

// ── app, util, console ──────────────────────────────────────────────────────────────────────

/// A message argument: a string, or an object with `cMsg`, cut to a message's length.
fn message(v: &JsValue, key: &str, ctx: &mut Context) -> JsResult<String> {
    let input = if let Some(params) = named_params(v, key, ctx)? { params.get(JsString::from(key), ctx)? } else { return text_line(v, ctx) };
    text_line(&input, ctx)
}

/// `v` as a method's single object of named parameters: an object (not an array or function)
/// that has `key`, the parameter every such call names. Any other value, a `new String(…)` or a
/// caught `Error` included, is the first positional argument, read as text.
fn named_params(v: &JsValue, key: &str, ctx: &mut Context) -> JsResult<Option<JsObject>> {
    let Some(object) = v.as_object().filter(|obj| !obj.is_callable() && !obj.is_array()) else { return Ok(None) };
    Ok(object.has_property(JsString::from(key), ctx)?.then_some(object))
}

/// A message's title: `v` as text cut to a message's length, `None` when it is missing or empty.
fn title(v: &JsValue, ctx: &mut Context) -> JsResult<Option<String>> {
    Ok(Some(text_line(v, ctx)?).filter(|t| !t.is_empty()))
}

/// An icon or buttons number: `v` as a number, `None` when it is missing or isn't one (a value
/// that can't be converted counts as missing, so a bad argument never stops the message).
fn code(v: &JsValue, ctx: &mut Context) -> Option<f64> {
    if v.is_undefined() || v.is_null() {
        return None;
    }
    v.to_number(ctx).ok()
}

/// `app.alert`'s message: `(cMsg, nIcon, nType, cTitle)`, or one object with those keys (as
/// the JavaScript for Acrobat API Reference allows for every method with named parameters).
pub(crate) fn alert_message(args: &[JsValue], ctx: &mut Context) -> JsResult<Message> {
    let options = named_params(&arg(args, 0), "cMsg", ctx)?;
    let mut read = |i, key| match &options {
        Some(obj) => obj.get(JsString::from(key), ctx),
        None => Ok(arg(args, i)),
    };
    let message = read(0, "cMsg")?;
    let icon = read(1, "nIcon")?;
    let buttons = read(2, "nType")?;
    let heading = read(3, "cTitle")?;
    decode_message([message, heading, icon, buttons], ctx)
}

/// `xfa.host.messageBox`'s message: `(message, title, icon, buttons)`, as the XFA
/// specification orders them.
pub(crate) fn message_box_message(args: &[JsValue], ctx: &mut Context) -> JsResult<Message> {
    decode_message(std::array::from_fn(|at| arg(args, at)), ctx)
}

fn decode_message([body, heading, icon, buttons]: [JsValue; 4], ctx: &mut Context) -> JsResult<Message> {
    Ok(Message {
        text: text_line(&body, ctx)?,
        title: title(&heading, ctx)?,
        icon: MessageIcon::from_code(code(&icon, ctx)),
        buttons: MessageButtons::from_code(code(&buttons, ctx)),
    })
}

/// `app.alert(cMsg, nIcon, nType, cTitle)`: records the message with its title, icon and buttons,
/// given in that order or as one object with those keys, and returns the button picked (1 OK,
/// 2 Cancel, 3 No, 4 Yes). Where nobody can be asked (the web build, a script run outside a
/// document's session), that is the buttons' safe default, as when the dialog is closed.
fn alert(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let message = alert_message(args, ctx)?;
    let buttons = message.buttons;
    if crate::interaction::has_host() {
        host(ctx)?.borrow_mut().alert(message.clone());
        let choice = crate::interaction::ask(crate::interaction::Prompt::Alert(message))?;
        buttons.reply(choice.as_deref()).map(|button| i32::from(button).into()).ok_or_else(|| error("invalid alert response"))
    } else {
        host(ctx)?.borrow_mut().alert(message);
        Ok(i32::from(buttons.safe_default()).into())
    }
}

fn request(ctx: &mut Context, action: Request) -> JsResult<JsValue> {
    host(ctx)?.borrow_mut().request(action);
    Ok(JsValue::undefined())
}

/// `app.beep()`: queues a request to beep.
fn beep(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    request(ctx, Request::Beep)
}

/// `app.runtimeHighlight`: whether the viewer highlights form fields.
fn runtime_highlight(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.runtime_highlight))
}

/// `app.runtimeHighlight = on`: asks the viewer to highlight form fields, or to stop. Later reads
/// in the script see the new setting.
fn set_runtime_highlight(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    host(ctx)?.borrow_mut().highlight(args.first().is_some_and(JsValue::to_boolean));
    Ok(JsValue::undefined())
}

/// `app.launchURL(cURL)`: queues a request to open the URL, given as a string or as an object
/// with `cURL`.
fn launch_url(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let u = message(&arg(args, 0), "cURL", ctx)?;
    request(ctx, Request::LaunchUrl(u))
}

/// `app.openDoc(cPath, oDoc)` or `app.openDoc({cPath, oDoc, cFS})`: queues a request to open
/// the local file `cPath`, relative to this document. Only this document may be the base and
/// only the local file system is supported; other options are refused. The viewer asks the
/// user first, so no document object can be returned: the call answers null (#2081).
fn open_doc(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let missing = |v: &JsValue| v.is_undefined() || v.is_null();
    let current = ctx.global_object();
    let valid_base = |v: &JsValue| missing(v) || v.as_object().is_some_and(|base| JsObject::equals(&base, &current));
    let first = arg(args, 0);
    let options = first.as_object().filter(|o| !o.is_array() && !o.is_callable());
    let path = if let Some(options) = options {
        if args.iter().skip(1).any(|value| !missing(value)) {
            return Err(error("unsupported openDoc options"));
        }
        let fs = options.get(js_string!("cFS"), ctx)?;
        let base = options.get(js_string!("oDoc"), ctx)?;
        if !text(&fs, ctx)?.is_empty() || !valid_base(&base) {
            return Err(error("openDoc supports only the current document's local file system"));
        }
        options.get(js_string!("cPath"), ctx)?
    } else {
        if !valid_base(&arg(args, 1)) || args.iter().skip(2).any(|value| !missing(value)) {
            return Err(error("unsupported openDoc options"));
        }
        first
    };
    let path = crate::host::text_with_budget(&path, ctx, 4096, "invalid openDoc path")?;
    if path.is_empty() {
        return Err(error("invalid openDoc path"));
    }
    let mut host = host(ctx)?.borrow_mut();
    if host.calculate_depth == 0 {
        host.request(Request::OpenDoc(path));
    } else {
        host.print(format!("A field script asked to open the document {path}; only a button, a link or the console may open another document"));
    }
    Ok(JsValue::null())
}

/// The attached file `exportDataObject` names, and whether to open it: from an object
/// (`{cName, nLaunch}`) or from the arguments (`cName, cDIPath, bAllowAuth, nLaunch`). `nLaunch`
/// 1 and 2 open the file; 0 (the default) and any other value save it.
pub(crate) fn data_object(args: &[JsValue], ctx: &mut Context) -> JsResult<(String, bool)> {
    let first = arg(args, 0);
    let named = first.as_object().filter(|o| !o.is_callable() && !o.is_array());
    let read = |i, key, ctx: &mut Context| match &named {
        Some(object) => object.get(JsString::from(key), ctx),
        None => Ok(arg(args, i)),
    };
    let name = text_line(&read(0, "cName", ctx)?, ctx)?;
    if name.is_empty() {
        return Err(error("exportDataObject needs cName, the attached file's name"));
    }
    let launch = read(3, "nLaunch", ctx)?;
    Ok((name, !launch.is_null() && !launch.is_undefined() && matches!(launch.to_number(ctx)?, 1.0 | 2.0)))
}

/// `this.exportDataObject(…)`: asks the viewer to open or save an attached file.
fn export_data_object(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, open) = data_object(args, ctx)?;
    request(ctx, Request::OpenAttachment { name, open })
}

/// What `app.execMenuItem(name)` asks for, for the menu items forms use: the side panels, Print
/// and Save As. Other items do nothing.
pub(crate) fn menu_item(name: &str) -> Option<Request> {
    Some(match name {
        "ShowHideFileAttachment" => Request::ShowPanel(Panel::Attachments),
        "ShowHideBookmarks" => Request::ShowPanel(Panel::Bookmarks),
        "ShowHideThumbnails" => Request::ShowPanel(Panel::Pages),
        "ShowHideSignatures" => Request::ShowPanel(Panel::Signatures),
        "ShowHideOptCont" => Request::ShowPanel(Panel::Layers),
        "Print" => Request::Print,
        // Save opens Save As too, as it always has for XFA forms' buttons: a click on a form
        // never overwrites the file unasked.
        "SaveAs" | "Save" => Request::SaveAs,
        _ => return None,
    })
}

/// `app.execMenuItem(name)`: queues the request [`menu_item`] gives for the name (Save opens
/// Save As too); an unknown name does nothing.
fn exec_menu_item(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    match menu_item(&text(&arg(args, 0), ctx)?) {
        Some(action) => request(ctx, action),
        None => Ok(JsValue::undefined()),
    }
}

/// Return a page box in Acrobat's rotated-user-space order: left, top, right, bottom.
fn get_page_box(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    const NAMES: [&str; 5] = ["Media", "Crop", "Bleed", "Trim", "Art"];
    let which = if let Some(value) = args.first().filter(|v| !v.is_undefined()) {
        let name = value.as_string().ok_or_else(|| error("getPageBox box name must be a string"))?.to_std_string_escaped();
        let base = name.strip_suffix("Box").unwrap_or(&name);
        NAMES.iter().position(|&n| n == base).ok_or_else(|| error("getPageBox box name must be Media, Crop, Trim, Bleed, or Art"))?
    } else {
        1
    };
    let page = match args.get(1).filter(|v| !v.is_undefined()) {
        None => 0,
        Some(value) => value
            .as_number()
            .filter(|n| (0.0..usize::MAX as f64).contains(n) && n.fract() == 0.0)
            .ok_or_else(|| error("getPageBox page must be a non-negative in-range integer"))? as usize,
    };
    let rotated = {
        let h = host(ctx)?.borrow();
        let boxes = h.doc.page_boxes.get(page).ok_or_else(|| error("getPageBox page is outside the document"))?;
        crate::rotate_rect(boxes[which], boxes[1], h.doc.page_rotations.get(page).copied().unwrap_or_default())
    };
    if !rotated.iter().all(|value| value.is_finite()) {
        return Err(error("getPageBox returned non-finite coordinates"));
    }
    Ok(JsArray::from_iter(rotated.into_iter().map(JsValue::from), ctx).into())
}

/// Write a bounded line to the script console.
fn println(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = text_line(&arg(args, 0), ctx)?;
    host(ctx)?.borrow_mut().print(m);
    Ok(JsValue::undefined())
}

fn console_clear(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    host(ctx)?.borrow_mut().console.clear();
    Ok(JsValue::undefined())
}

/// Recalculate fields in the document's `/CO` order against the writes already made by this
/// script. A call made while that pass is running (a calculate script that calls
/// `calculateNow()`, which forms made in Acrobat do) does nothing: the pass already under way
/// computes every field, and starting another would only recurse.
fn calculate_now(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let calculations = {
        let mut state = host(ctx)?.borrow_mut();
        if state.calculation_limit_exceeded {
            return Err(error("script calculation work limit exceeded"));
        }
        if state.calculate_depth != 0 {
            return Ok(JsValue::undefined());
        }
        state.calculate_depth = 1;
        std::mem::take(&mut state.calculations)
    };
    let run = (|| {
        let outer = ctx.global_object().get(js_string!("event"), ctx)?;
        let result = calculations.iter().try_for_each(|(index, script)| calculate_field(ctx, *index, script));
        let restored = ctx.global_object().set(js_string!("event"), outer, true, ctx);
        result.and(restored).map(|_| JsValue::undefined())
    })();
    let mut state = host(ctx)?.borrow_mut();
    state.calculate_depth = 0;
    state.calculations = calculations;
    run
}

fn calculate_field(ctx: &mut Context, index: usize, source: &str) -> JsResult<()> {
    let event = {
        let mut state = host(ctx)?.borrow_mut();
        let Some(field) = state.fields.get(index) else {
            return Ok(());
        };
        let mut event = Event::field("Calculate", &field.name, field.value.first().map_or("", String::as_str));
        event.target_id = field.object_id;
        if state.calculation_limit_exceeded || state.calculation_evaluations >= super::run::MAX_CALCULATE_STEPS {
            state.calculation_limit_exceeded = true;
            return Err(error("script calculation work limit exceeded"));
        }
        state.calculation_evaluations += 1;
        if let Some(why) = super::run::refuse(source) {
            state.calculation_limit_exceeded = true;
            return Err(error(why));
        }
        event
    };
    let (object, store) = event_object(ctx, &event)?;
    ctx.global_object().set(js_string!("event"), object.clone(), true, ctx)?;
    let checkpoint = {
        let state = host(ctx)?.borrow();
        (state.fields.clone(), state.changed.clone(), state.formatted.clone())
    };
    if let Err(failure) = ctx.eval(Source::from_bytes(source)) {
        let mut state = host(ctx)?.borrow_mut();
        if failure.as_engine().is_some() || state.reset_limit_exceeded || state.calculation_limit_exceeded {
            return Err(failure);
        }
        (state.fields, state.changed, state.formatted) = checkpoint;
        state.print(format!("Calculate {}: {failure}", event.target.as_deref().unwrap_or_default()));
        return Ok(());
    }
    drop(checkpoint);
    if host(ctx)?.borrow().calculation_limit_exceeded {
        return Err(error("script calculation work limit exceeded"));
    }
    if object.get(js_string!("rc"), ctx)?.to_boolean() && store.get(js_string!("set"), ctx)?.to_boolean() {
        let raw = object.get(js_string!("value"), ctx)?;
        let text = text(&raw, ctx)?;
        let mut state = host(ctx)?.borrow_mut();
        if let Some(field) = Arc::make_mut(&mut state.fields).get_mut(index) {
            super::host::set_value(field, vec![text]);
            state.changed.insert(index);
            state.formatted.insert(index);
        }
    }
    Ok(())
}

/// Acrobat's built-in calculation helper, used by the scripts written by its Calculate tab.
/// `AFSimple_Calculate(op, names)`, with the semantics of the native Simple calculation
/// (`baya_pdf_forms::af::calculate`), so a total read right after `calculateNow()` is the one the
/// commit path writes: a name also stands for every field under it (`b` sums `b.c` and `b.d`),
/// each field counts its first value, and values are read as `AFMakeNumber` reads typed text
/// (currency, `%`, group separators, a comma decimal separator), anything else counting as 0.
fn af_simple_calculate(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let operation = text(&arg(args, 0), ctx)?;
    let selectors = strings(&arg(args, 1), ctx)?;
    let fields = {
        let mut host = host(ctx)?.borrow_mut();
        let per_field = selectors.iter().fold(selectors.len(), |work, name| work.saturating_add(name.len()));
        host.calculation_work = host.calculation_work.saturating_add(per_field.saturating_mul(host.fields.len()));
        if host.calculation_work > 1 << 24 {
            host.calculation_limit_exceeded = true;
            return Err(error("calculation field lookup exceeds its work limit"));
        }
        host.fields.clone()
    };
    if !matches!(operation.as_str(), "PRD" | "SUM" | "AVG" | "MIN" | "MAX") {
        return Ok(s("0"));
    }
    let mut values = std::collections::HashMap::new();
    let mut accumulator = None;
    let mut count = 0usize;
    for selector in &selectors {
        for (id, field) in fields.iter().enumerate() {
            let Some(rest) = field.name.strip_prefix(selector) else { continue };
            if !(rest.is_empty() || rest.starts_with('.')) {
                continue;
            }
            let Some(text) = field.value.first() else { continue };
            let parse = || make_number(text).unwrap_or(0.0);
            let value = if selectors.len() == 1 { parse() } else { *values.entry(id).or_insert_with(parse) };
            accumulator = Some(match (accumulator, operation.as_str()) {
                (None, _) => value,
                (Some(prior), "PRD") => prior * value,
                (Some(prior), "MIN") => f64::min(prior, value),
                (Some(prior), "MAX") => f64::max(prior, value),
                (Some(prior), _) => prior + value,
            });
            count += 1;
        }
    }
    let mut result = accumulator.unwrap_or(0.0);
    if operation == "AVG" && count > 0 {
        result /= count as f64;
    }
    Ok(if result.is_finite() { s(&js_number(result)) } else { s("0") })
}

/// `AFMakeNumber`'s reading of typed text, as `baya_pdf_forms::af::make_number` has it: currency
/// symbols, spaces, `'` and `%` ignored, `(7)` negative, and a comma the decimal separator when
/// it comes last (`1.234,56`) or is not followed by exactly three digits.
fn make_number(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Ok(value) = s.parse::<f64>() {
        return value.is_finite().then_some(value);
    }
    let t: String = s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '$' | '€' | '£' | '¥' | '\'' | '%')).collect();
    if t.is_empty() {
        return None;
    }
    let neg = t.starts_with('(') && t.ends_with(')');
    let t = t.trim_start_matches('(').trim_end_matches(')');
    let normalized = match (t.rfind(','), t.rfind('.')) {
        (Some(c), Some(d)) if c > d => t.replace('.', "").replace(',', "."),
        (Some(c), None) if t.len() - c - 1 != 3 => t.replace(',', "."),
        _ => t.replace(',', ""),
    };
    let v: f64 = normalized.parse().ok()?;
    v.is_finite().then_some(if neg { -v } else { v })
}

/// A number as JavaScript prints it (integers without a fraction), as the native calculation
/// writes it.
fn js_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") }
}

/// The `color` object: each named color (`transparent`, `black`, `red`, `cyan`, `gray`, …) as
/// an array of its color space (`T`, `G`, `RGB` or `CMYK`) followed by its components.
fn color_object(ctx: &mut Context) -> JsObject {
    const COLORS: [(&str, &str, &[f64]); 12] = [
        ("transparent", "T", &[]),
        ("black", "G", &[0.]),
        ("white", "G", &[1.]),
        ("red", "RGB", &[1., 0., 0.]),
        ("green", "RGB", &[0., 1., 0.]),
        ("blue", "RGB", &[0., 0., 1.]),
        ("cyan", "CMYK", &[1., 0., 0., 0.]),
        ("magenta", "CMYK", &[0., 1., 0., 0.]),
        ("yellow", "CMYK", &[0., 0., 1., 0.]),
        ("dkGray", "G", &[0.25]),
        ("gray", "G", &[0.5]),
        ("ltGray", "G", &[0.75]),
    ];
    let colors = COLORS.map(|(name, space, values)| {
        let items = std::iter::once(s(space)).chain(values.iter().copied().map(JsValue::from));
        (name, JsArray::from_iter(items, ctx))
    });
    let mut object = ObjectInitializer::new(ctx);
    for (name, array) in colors {
        object.property(JsString::from(name), array, Attribute::all());
    }
    object.build()
}

/// The XFA version scripts see as `xfa_version`.
const XFA_VERSION: f64 = 3.5;

/// Read the current zoom percentage, defaulting unset snapshots to actual size.
fn zoom_get(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let z = host(ctx)?.borrow().doc.zoom;
    Ok(JsValue::from(if z > 0.0 { z } else { 100.0 }))
}
/// Validate the requested percentage, update its live value and queue a native viewer zoom request.
fn zoom_set(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let percent = arg(args, 0).to_number(ctx)?;
    if (1.0..=6400.0).contains(&percent) {
        let mut state = host(ctx)?.borrow_mut();
        if state.request(Request::Zoom(percent)) {
            state.doc.zoom = percent;
        }
        return Ok(JsValue::undefined());
    }
    Err(error("zoom must be between 1 and 6400"))
}
/// Read the current page count after page insertion/deletion without resetting script globals.
fn num_pages_get(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.num_pages as f64))
}

/// Read the current file name, including a completed Save As in this retained realm.
fn document_file_name_get(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(s(&host(ctx)?.borrow().doc.file_name))
}

/// Build the information object from the current snapshot, omitting metadata removed by edits.
fn document_info_get(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let info = host(ctx)?.borrow().doc.info.iter().map(|(key, value)| (JsString::from(key.as_str()), s(value))).collect::<Vec<_>>();
    let mut output = ObjectInitializer::new(ctx);
    for (key, value) in info {
        output.property(key, value, Attribute::all());
    }
    Ok(output.build().into())
}

/// Install the host API once; live document properties continue reading each job's snapshot.
pub(crate) fn install(ctx: &mut Context) -> JsResult<()> {
    type Native = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;
    type Method = (&'static str, usize, Native);

    const DOCUMENT: &[Method] = &[
        ("getField", 1, get_field),
        ("getNthFieldName", 1, get_nth_field_name),
        ("resetForm", 1, reset_form),
        ("print", 1, print),
        ("submitForm", 1, submit_form),
        ("mailDoc", 1, noop),
        ("calculateNow", 0, calculate_now),
        ("getPageBox", 2, get_page_box),
        ("AFSimple_Calculate", 2, af_simple_calculate),
        ("syncAnnotScan", 0, noop),
        ("dirty", 0, noop),
        ("getTemplate", 1, get_template),
        ("spawnPageFromTemplate", 5, spawn_page_from_template),
        ("exportDataObject", 4, export_data_object),
        ("getOCGs", 1, crate::ocg::get_ocgs),
    ];
    const APP: &[Method] = &[
        ("alert", 1, alert),
        ("beep", 0, beep),
        ("response", 1, crate::interaction::response),
        ("launchURL", 2, launch_url),
        ("popUpMenuEx", 0, crate::interaction::popup_menu),
        ("openDoc", 1, open_doc),
        ("execMenuItem", 1, exec_menu_item),
        ("setTimeOut", 2, crate::timers::set_time_out),
        ("setInterval", 2, crate::timers::set_interval),
        ("clearTimeOut", 1, crate::timers::clear),
        ("clearInterval", 1, crate::timers::clear),
    ];
    const UTIL: &[Method] = &[("printf", 1, printf), ("printd", 2, printd), ("printx", 2, printx), ("scand", 2, scand)];
    const CONSOLE: &[Method] = &[("println", 1, println), ("show", 0, noop), ("hide", 0, noop), ("clear", 0, console_clear)];
    for &(name, arity, callback) in DOCUMENT {
        ctx.register_global_callable(JsString::from(name), arity, NativeFunction::from_fn_ptr(callback))?;
    }

    let rw = Attribute::CONFIGURABLE;
    let mut border = ObjectInitializer::new(ctx);
    for (key, label) in [("s", "solid"), ("d", "dashed"), ("b", "beveled"), ("i", "inset"), ("u", "underline")] {
        border.property(JsString::from(key), s(label), Attribute::all());
    }
    let border = border.build();
    ctx.register_global_property(js_string!("border"), border, rw)?;
    let properties: &[(&str, Native, Option<Native>)] = &[
        ("zoom", zoom_get, Some(zoom_set)),
        ("numFields", num_fields, None),
        ("pageNum", page_num_get, Some(page_num_set)),
        ("numPages", num_pages_get, None),
        ("documentFileName", document_file_name_get, None),
        ("info", document_info_get, None),
    ];
    let global = ctx.global_object();
    for &(key, read, write) in properties {
        let get = function(ctx, NativeFunction::from_fn_ptr(read));
        let mut descriptor = boa_engine::property::PropertyDescriptor::builder().configurable(true).get(get);
        if let Some(write) = write {
            descriptor = descriptor.set(function(ctx, NativeFunction::from_fn_ptr(write)));
        }
        global.define_property_or_throw(JsString::from(key), descriptor, ctx)?;
    }
    let (names, xfa) = {
        let h = host(ctx)?.borrow();
        (h.doc.templates.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(), h.doc.xfa)
    };
    let templates: Vec<JsValue> = names.into_iter().map(|name| template_object(ctx, &name).into()).collect();
    let array = JsArray::from_iter(templates, ctx);
    ctx.register_global_property(js_string!("templates"), array, rw)?;
    ctx.register_global_property(js_string!("xfa_version"), XFA_VERSION, rw)?;
    if xfa {
        ctx.register_global_property(js_string!("xfa_installed"), true, rw)?;
    }

    for (name, methods) in [("app", APP), ("util", UTIL), ("console", CONSOLE)] {
        let highlight = (name == "app").then(|| {
            (function(ctx, NativeFunction::from_fn_ptr(runtime_highlight)), function(ctx, NativeFunction::from_fn_ptr(set_runtime_highlight)))
        });
        let mut object = ObjectInitializer::new(ctx);
        if let Some((getter, setter)) = highlight {
            object.accessor(js_string!("runtimeHighlight"), Some(getter), Some(setter), rw);
        }
        for &(method, arity, callback) in methods {
            object.function(NativeFunction::from_fn_ptr(callback), JsString::from(method), arity);
        }
        if name == "app" {
            for (key, value) in [
                ("viewerType", s("Exchange-Pro")),
                ("viewerVariation", s("Full")),
                ("viewerVersion", 24.0.into()),
                ("formsVersion", 24.0.into()),
                ("platform", s(platform())),
                ("language", s("ENU")),
            ] {
                object.property(JsString::from(key), value, Attribute::READONLY);
            }
        }
        let api = object.build();
        ctx.register_global_property(JsString::from(name), api, rw)?;
    }
    let mut display = ObjectInitializer::new(ctx);
    for (key, value) in [("visible", DISPLAY_VISIBLE), ("hidden", DISPLAY_HIDDEN), ("noPrint", DISPLAY_NO_PRINT), ("noView", DISPLAY_NO_VIEW)] {
        display.property(JsString::from(key), value, Attribute::READONLY);
    }
    let display = display.build();
    ctx.register_global_property(js_string!("display"), display, rw)?;
    let color = color_object(ctx);
    ctx.register_global_property(js_string!("color"), color, rw)?;
    crate::source::install(ctx)?;
    Ok(())
}

pub(crate) fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "MAC"
    } else if cfg!(target_os = "windows") {
        "WIN"
    } else {
        "UNIX"
    }
}

/// The `event` object for `e`, and the store behind its `value`: `value` holds what the script
/// reads and writes, and `set` turns true once the script assigns `event.value`, even the value it
/// already had. The store is out of the script's reach.
pub(crate) fn event_object(ctx: &mut Context, e: &Event) -> JsResult<(JsObject, JsObject)> {
    let store = ObjectInitializer::new(ctx)
        .property(js_string!("value"), s(&e.value), Attribute::all())
        .property(js_string!("set"), false, Attribute::all())
        .build();
    let value_access = [false, true].map(|write| {
        function(
            ctx,
            NativeFunction::from_copy_closure_with_captures(
                move |_, args, store, ctx| {
                    if write {
                        store.set(js_string!("value"), arg(args, 0), false, ctx)?;
                        store.set(js_string!("set"), true, false, ctx)?;
                        Ok(JsValue::undefined())
                    } else {
                        store.get(js_string!("value"), ctx)
                    }
                },
                store.clone(),
            ),
        )
    });
    let [read, write] = value_access;
    let mut target_flags = Attribute::all();
    let target = match (e.target.as_deref(), e.target_id) {
        (Some(name), Some(id)) => crate::document::field_object_by_id(ctx, name, Some(id)).into(),
        (Some(name), None) => crate::document::field_object(ctx, name).into(),
        (None, _) if matches!(e.kind.as_str(), "Doc" | "Page" | "Link") && !(e.kind == "Doc" && e.name == "Console") => {
            target_flags = Attribute::WRITABLE | Attribute::CONFIGURABLE;
            ctx.global_object().into()
        }
        _ => JsValue::null(),
    };
    let change = s(&e.change);
    let mut event = ObjectInitializer::new(ctx);
    event.property(js_string!("name"), s(&e.name), Attribute::all()).property(js_string!("type"), s(&e.kind), Attribute::all()).accessor(
        js_string!("value"),
        Some(read),
        Some(write),
        Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
    );
    for (key, value, flags) in [
        ("change", change.clone(), Attribute::all()),
        ("changeEx", change, Attribute::all()),
        ("willCommit", e.will_commit.into(), Attribute::all()),
        ("rc", true.into(), Attribute::all()),
        ("target", target, target_flags),
        ("targetName", s(e.target.as_deref().unwrap_or_default()), Attribute::all()),
        ("selStart", 0.into(), Attribute::all()),
        ("selEnd", 0.into(), Attribute::all()),
        ("commitKey", 0.into(), Attribute::all()),
        ("modifier", false.into(), Attribute::all()),
        ("shift", false.into(), Attribute::all()),
    ] {
        event.property(JsString::from(key), value, flags);
    }
    Ok((event.build(), store))
}
