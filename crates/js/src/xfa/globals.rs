use std::collections::HashSet;

use super::host::host;
use super::instances::instance_manager;
use super::model::{MAX_DEPTH, XfaDoc, XfaEffect, XfaEvent, reset_names};
use super::nodes::{node_index, node_object, noop, resolve_som, resolver, sink};
use super::{
    Attribute, Context, JsResult, JsString, JsValue, NativeFunction, ObjectInitializer, arg, data_object, function, js_string, platform, printd,
    printf, printx, s, scand, text,
};

// ── xfa.host, xfa.layout, xfa.event, app, console ───────────────────────────────────────────

/// Records effect `e` on the host, against the run's limits, as [`XHost::push`] does.
fn effect(ctx: &mut Context, e: XfaEffect) -> JsResult<JsValue> {
    host(ctx)?.borrow_mut().push(e);
    Ok(JsValue::undefined())
}

/// `event.target.exportDataObject(…)`: the document asks to open or save an attached file.
fn export_data_object(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (name, open) = data_object(args, ctx)?;
    effect(ctx, XfaEffect::OpenAttachment { name, open })
}

/// `app.runtimeHighlight`: whether the viewer highlights form fields.
fn runtime_highlight(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.highlight))
}

/// `app.runtimeHighlight = on`: asks the viewer to highlight form fields, or to stop.
fn set_runtime_highlight(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let enabled = args.first().is_some_and(JsValue::to_boolean);
    host(ctx)?.borrow_mut().highlight(enabled);
    Ok(JsValue::undefined())
}

/// Shows message box `m` and returns the button picked ([`XHost::message_box`]).
fn show(ctx: &mut Context, m: crate::Message) -> JsResult<JsValue> {
    let reply = host(ctx)?.borrow_mut().message_box(m).map_err(super::error)?;
    Ok(JsValue::from(f64::from(reply)))
}

/// `xfa.host.messageBox(message, title, icon, buttons)`: shows the message with its title,
/// icon and buttons, its text and title cut to [`MAX_LINE`] characters, and returns the button
/// picked: 1 OK, 2 Cancel, 3 No, 4 Yes.
fn message_box(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = crate::globals::message_box_message(args, ctx)?;
    show(ctx, m)
}

/// `app.alert(cMsg, nIcon, nType, cTitle)` in an XFA form's script: the same message box, its
/// arguments in `app.alert`'s order (or one object with those keys).
fn app_alert(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let m = crate::globals::alert_message(args, ctx)?;
    show(ctx, m)
}

/// `xfa.host.resetData(names)`: asks to reset the comma-separated fields, or every field when
/// the list is empty.
fn reset_data(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let list = text(&arg(args, 0), ctx)?;
    effect(ctx, XfaEffect::ResetData(reset_names(&list)))
}

/// `xfa.host.print(…)`: asks to print; its arguments are ignored.
fn print(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    effect(ctx, XfaEffect::Print)
}

/// `xfa.host.beep()` and `app.beep()`: ask to beep.
fn beep(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    effect(ctx, XfaEffect::Beep)
}

/// `xfa.host.gotoURL(url)` and `app.launchURL(url)`: ask to open the URL.
fn goto_url(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let u = text(&arg(args, 0), ctx)?;
    effect(ctx, XfaEffect::LaunchUrl(u))
}

/// `xfa.host.setFocus(target)`: asks to focus the node, given as a node object or as a SOM
/// expression resolved from the current node; an expression that names no node is passed on
/// as written.
fn set_focus(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let target = arg(args, 0);
    let index = target.as_object().and_then(|_| node_index(&target, ctx).ok());
    let som = if let Some(id) = index {
        host(ctx)?.borrow().nodes.get(id).map(|n| n.som.to_string()).unwrap_or_default()
    } else {
        let original = text(&target, ctx)?;
        let h = host(ctx)?.borrow();
        resolve_som(&h, h.current, &original).into_iter().next().and_then(|id| h.nodes.get(id)).map_or(original, |n| n.som.to_string())
    };
    effect(ctx, XfaEffect::SetFocus(som))
}

/// `app.execMenuItem(name)`: the effect for the request the shared menu table gives the name
/// (Save opens Save As too); an unknown name does nothing.
fn exec_menu_item(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let request = crate::menu_item(&text(&arg(args, 0), ctx)?);
    let action = match request {
        Some(crate::Request::SaveAs) => XfaEffect::SaveAs,
        Some(crate::Request::Print) => XfaEffect::Print,
        Some(crate::Request::ShowPanel(panel)) => XfaEffect::ShowPanel(panel),
        _ => return Ok(JsValue::undefined()),
    };
    effect(ctx, action)
}

/// `recalculate(…)` on a node or on `xfa`: records a request to recalculate the form.
pub(super) fn recalculate(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    effect(ctx, XfaEffect::Recalculate)
}

/// `xfa.layout.relayout()`, `relayoutPageArea()` and `remerge()`: record a request to lay the
/// form out again.
pub(super) fn relayout(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    effect(ctx, XfaEffect::Relayout)
}

/// `console.println(…)`: adds the line, cut to [`MAX_LINE`] characters, to the run's console
/// output.
fn console_println(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let line = crate::host::text_line(&arg(args, 0), ctx)?;
    host(ctx)?.borrow_mut().print(line);
    Ok(JsValue::undefined())
}

/// `xfa.host.response(…)` and `app.response(…)`: always return `null`, as for a canceled dialog.
fn response(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

/// `xfa.layout.page(…)`: the current page, 1-based, whatever the argument.
fn layout_page(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.page as f64 + 1.0))
}

/// `xfa.layout.absPage(…)`: the current page, 0-based, whatever the argument.
fn layout_page0(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.page as f64))
}

/// `xfa.layout.pageCount()` and `absPageCount()`: the document's page count.
fn layout_page_count(_: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(host(ctx)?.borrow().doc.page_count as f64))
}

/// The `xfa.layout` measures `h`, `w`, `x`, `y` and `pageSpan`: always 0.
fn zero(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(0.0))
}

/// `xfa.resolveNode(som)`, or `xfa.resolveNodes(som)` when `many`, resolving from the node the
/// script runs on.
fn xfa_resolve(ctx: &mut Context, many: bool) -> JsResult<JsValue> {
    let current = host(ctx)?.borrow().current;
    resolver(ctx, current, many)
}

/// The bare `event`'s `name` and `type` for an XFA `activity`. The activities that are field
/// events in the public JavaScript API reference for PDF forms take that field event's name and
/// the type `Field`: a click is `Mouse Up`, a change `Keystroke` and an exit `Blur` (all three
/// measured on a synthetic form in another viewer), and enter, mouseDown, mouseUp, mouseEnter,
/// mouseExit, calculate and validate the reference's `Focus`, `Mouse Down`, `Mouse Up`,
/// `Mouse Enter`, `Mouse Exit`, `Calculate` and `Validate`. Any other activity (initialize, ready, docReady, preSign, …) has
/// no field event there: it keeps its XFA name and has no type.
pub(super) fn field_event(activity: &str) -> (&str, Option<&'static str>) {
    let name = match activity {
        "click" => "Mouse Up",
        "change" => "Keystroke",
        "exit" => "Blur",
        "enter" => "Focus",
        "mouseDown" => "Mouse Down",
        "mouseUp" => "Mouse Up",
        "mouseEnter" => "Mouse Enter",
        "mouseExit" => "Mouse Exit",
        "calculate" => "Calculate",
        "validate" => "Validate",
        _ => return (activity, None),
    };
    (name, Some("Field"))
}

type Method = (&'static str, usize, fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>);

fn methods(object: &mut ObjectInitializer<'_>, entries: &[Method]) {
    for &(name, arity, call) in entries {
        object.function(NativeFunction::from_fn_ptr(call), JsString::from(name), arity);
    }
}

fn properties(object: &mut ObjectInitializer<'_>, entries: impl IntoIterator<Item = (&'static str, JsValue, Attribute)>) {
    for (name, value, flags) in entries {
        object.property(JsString::from(name), value, flags);
    }
}

/// Defines the globals for one script on node `current`: `xfa` (`form`, `host`, `layout`, `event`,
/// `resolveNode` and more; `xfa.event`'s target is that node and its name the activity), a
/// separate global `event` named as [`field_event`] gives, whose target is a document offering
/// `numPages` and `exportDataObject`, `app`, `console`, `util`, and the nodes in scope by name,
/// with `_name` for each repeatable one's instance manager.
pub(super) fn install(ctx: &mut Context, event: &XfaEvent, doc: &XfaDoc, current: usize) -> JsResult<()> {
    let rw = Attribute::CONFIGURABLE;
    let form = node_object(ctx, 0)?;
    let this_node = node_object(ctx, current)?;
    let host_obj = {
        let mut object = ObjectInitializer::new(ctx);
        methods(
            &mut object,
            &[
                ("messageBox", 4, message_box),
                ("resetData", 1, reset_data),
                ("print", 8, print),
                ("beep", 1, beep),
                ("gotoURL", 2, goto_url),
                ("setFocus", 1, set_focus),
                ("response", 4, response),
                ("openList", 1, noop),
                ("exportData", 2, noop),
                ("importData", 1, noop),
                ("pageDown", 0, noop),
                ("pageUp", 0, noop),
                ("getFocus", 0, noop),
            ],
        );
        properties(
            &mut object,
            [
                ("currentPage", JsValue::from(doc.page as f64), rw),
                ("numPages", JsValue::from(doc.page_count as f64), rw),
                ("name", s("Acrobat"), Attribute::READONLY),
                ("appType", s("Exchange-Pro"), Attribute::READONLY),
                ("version", s("11"), Attribute::READONLY),
                ("variation", s("Full"), Attribute::READONLY),
                ("language", s("en"), Attribute::READONLY),
                ("platform", s(platform()), Attribute::READONLY),
                ("calculationsEnabled", JsValue::from(true), rw),
                ("validationsEnabled", JsValue::from(true), rw),
                ("title", s(&doc.file_name), rw),
            ],
        );
        object.build()
    };
    let layout = {
        let mut object = ObjectInitializer::new(ctx);
        methods(
            &mut object,
            &[
                ("page", 1, layout_page),
                ("absPage", 1, layout_page0),
                ("pageCount", 0, layout_page_count),
                ("absPageCount", 0, layout_page_count),
                ("sheet", 1, layout_page0),
                ("sheetCount", 0, layout_page_count),
                ("relayout", 0, relayout),
                ("relayoutPageArea", 0, relayout),
                ("h", 2, zero),
                ("w", 2, zero),
                ("x", 2, zero),
                ("y", 2, zero),
                ("pageSpan", 1, zero),
            ],
        );
        properties(&mut object, [("ready", JsValue::from(true), Attribute::READONLY)]);
        object.build()
    };
    // Two event objects: `xfa.event`, named by the activity, whose target is the form node the
    // event happened on, and the bare `event` another viewer gives XFA scripts, named as the
    // matching field event ([`field_event`]), whose target is the document
    // (`event.target.exportDataObject(…)` is how forms open their attached files). The
    // document's `numPages` reads the count `xfa.layout.pageCount()` gives, through the same
    // function.
    let page_count = function(ctx, NativeFunction::from_fn_ptr(layout_page_count));
    let acrobat_doc = {
        let mut object = ObjectInitializer::new(ctx);
        methods(&mut object, &[("exportDataObject", 4, export_data_object)]);
        object.accessor(js_string!("numPages"), Some(page_count), None, rw);
        object.build()
    };
    let event_object = |ctx: &mut Context, name: &str, kind: Option<&str>, target: JsValue| {
        let mut o = ObjectInitializer::new(ctx);
        let attrs = Attribute::all();
        properties(
            &mut o,
            [
                ("name", s(name), attrs),
                ("newText", s(&event.new_text), attrs),
                ("prevText", s(&event.prev_text), attrs),
                ("fullText", s(&event.new_text), attrs),
                ("change", s(""), attrs),
                ("target", target, attrs),
            ],
        );
        properties(&mut o, ["selStart", "selEnd"].map(|name| (name, 0.into(), attrs)));
        properties(&mut o, ["cancelAction", "reenter", "shift", "modifier", "keyDown"].map(|name| (name, false.into(), attrs)));
        properties(&mut o, [("commitKey", 0.into(), attrs)]);
        methods(&mut o, &[("emit", 0, noop), ("reset", 0, noop)]);
        if let Some(label) = kind {
            properties(&mut o, [("type", s(label), attrs)]);
        }
        o.build()
    };
    let ev = event_object(ctx, &event.activity, None, this_node.clone());
    let (name, kind) = field_event(&event.activity);
    let acrobat_ev = event_object(ctx, name, kind, acrobat_doc.into());
    let datasets = ObjectInitializer::new(ctx).property(js_string!("data"), form.clone(), rw).build();
    let template = sink(ctx)?;
    let resolve_one = xfa_resolve(ctx, false)?;
    let resolve_many = xfa_resolve(ctx, true)?;
    let xfa = {
        let mut object = ObjectInitializer::new(ctx);
        properties(
            &mut object,
            [
                ("form", form.clone(), rw),
                ("host", (host_obj).into(), rw),
                ("layout", (layout).into(), rw),
                ("event", (ev.clone()).into(), rw),
                ("datasets", (datasets).into(), rw),
                ("record", form.clone(), rw),
                ("template", template, rw),
                ("resolveNode", resolve_one, rw),
                ("resolveNodes", resolve_many, rw),
            ],
        );
        methods(&mut object, &[("recalculate", 1, recalculate), ("remerge", 0, relayout)]);
        object.build()
    };
    ctx.register_global_property(js_string!("xfa"), xfa, rw)?;
    ctx.register_global_property(js_string!("event"), acrobat_ev, rw)?;
    ctx.register_global_property(js_string!("__xfa_this"), this_node, rw)?;
    let highlight_get = function(ctx, NativeFunction::from_fn_ptr(runtime_highlight));
    let highlight_set = function(ctx, NativeFunction::from_fn_ptr(set_runtime_highlight));
    let app = {
        let mut object = ObjectInitializer::new(ctx);
        object.accessor(js_string!("runtimeHighlight"), Some(highlight_get), Some(highlight_set), rw);
        methods(
            &mut object,
            &[
                ("alert", 4, app_alert),
                ("beep", 1, beep),
                ("response", 1, response),
                ("launchURL", 2, goto_url),
                ("execMenuItem", 1, exec_menu_item),
                ("setTimeOut", 2, noop),
                ("setInterval", 2, noop),
                ("clearTimeOut", 1, noop),
                ("clearInterval", 1, noop),
            ],
        );
        properties(
            &mut object,
            [
                ("viewerType", s("Exchange-Pro"), Attribute::READONLY),
                ("viewerVariation", s("Full"), Attribute::READONLY),
                ("viewerVersion", JsValue::from(24.0), Attribute::READONLY),
                ("platform", s(platform()), Attribute::READONLY),
                ("language", s("ENU"), Attribute::READONLY),
            ],
        );
        object.build()
    };
    ctx.register_global_property(js_string!("app"), app, rw)?;
    let console = {
        let mut object = ObjectInitializer::new(ctx);
        methods(&mut object, &[("println", 1, console_println), ("show", 0, noop), ("hide", 0, noop), ("clear", 0, noop)]);
        object.build()
    };
    ctx.register_global_property(js_string!("console"), console, rw)?;
    let util = {
        let mut object = ObjectInitializer::new(ctx);
        methods(&mut object, &[("printf", 1, printf), ("printd", 2, printd), ("printx", 2, printx), ("scand", 2, scand)]);
        object.build()
    };
    ctx.register_global_property(js_string!("util"), util, rw)?;
    // Unqualified names: the current node's children, its siblings, then each ancestor's
    // children, the nearest first. Instance managers as `_name`.
    let snapshot = host(ctx)?.borrow().nodes.clone();
    let scopes = std::iter::successors(Some(current), |id| snapshot.get(*id)?.parent).take(MAX_DEPTH + 1);
    // Names that stay what JavaScript (or this host) means by them: a field called `Date`
    // is reached as `this.parent.Date` or by resolveNode.
    const RESERVED: &[&str] = &[
        "xfa",
        "event",
        "app",
        "console",
        "util",
        "this",
        "__xfa_this",
        "__xfa_src",
        "eval",
        "arguments",
        "globalThis",
        "window",
        "undefined",
        "NaN",
        "Infinity",
        "Object",
        "Function",
        "Array",
        "Number",
        "String",
        "Boolean",
        "Symbol",
        "Date",
        "RegExp",
        "Error",
        "TypeError",
        "RangeError",
        "SyntaxError",
        "Math",
        "JSON",
        "Map",
        "Set",
        "WeakMap",
        "WeakSet",
        "Promise",
        "Proxy",
        "Reflect",
        "parseInt",
        "parseFloat",
        "isNaN",
        "isFinite",
        "encodeURIComponent",
        "decodeURIComponent",
        "encodeURI",
        "decodeURI",
        "escape",
        "unescape",
        "BigInt",
        "ArrayBuffer",
        "DataView",
        "Intl",
    ];
    let mut defined: HashSet<std::sync::Arc<str>> = HashSet::new();
    let reserved = |name: &str| RESERVED.contains(&name);
    for scope in scopes {
        let Some(parent) = snapshot.get(scope) else {
            continue;
        };
        for &child in parent.children.iter() {
            let Some(node) = snapshot.get(child) else {
                continue;
            };
            let name = node.name.as_ref();
            if !is_identifier(name) || reserved(name) || !defined.insert(node.name.clone()) {
                continue;
            }
            let obj = node_object(ctx, child)?;
            ctx.register_global_property(JsString::from(name), obj, rw)?;
            if node.repeatable && !node.gone {
                let alias: std::sync::Arc<str> = format!("_{name}").into();
                if !reserved(&alias) && defined.insert(alias.clone()) {
                    let manager = instance_manager(ctx, scope, name)?;
                    ctx.register_global_property(JsString::from(alias.as_ref()), manager, rw)?;
                }
            }
        }
    }
    Ok(())
}

/// A name a script can write bare. JavaScript names take any Unicode letter, and forms name
/// fields in their own language (`Prénom`); these are the letters the FormCalc lexer accepts.
fn is_identifier(name: &str) -> bool {
    const KEYWORDS: &[&str] =
        &["const", "else", "false", "for", "function", "if", "let", "new", "null", "return", "true", "typeof", "undefined", "var", "while"];
    !name.is_empty()
        && name.chars().enumerate().all(|(i, ch)| matches!(ch, '_' | '$') || if i == 0 { ch.is_alphabetic() } else { ch.is_alphanumeric() })
        && KEYWORDS.binary_search(&name).is_err()
}
