use super::globals::{recalculate, relayout};
use super::host::{HNode, XHost, host};
use super::instances::{instance_manager, list_object};
use super::model::{MAX_DEPTH, XfaEffect};
use super::props;
use super::{Context, JsObject, JsResult, JsValue, NativeFunction, arg, as_number, clip, error, function, s, text};

// ── node objects ────────────────────────────────────────────────────────────────────────────

const IDX: &str = "__xfaNode";

pub(super) fn node_index(target: &JsValue, ctx: &mut Context) -> JsResult<usize> {
    let object = target.as_object().ok_or_else(|| error("not an XFA node"))?;
    props::index_of(&object, IDX, "not an XFA node", ctx)
}

/// A Proxy standing for node `idx`.
pub(super) fn node_object(ctx: &mut Context, idx: usize) -> JsResult<JsValue> {
    let target = props::tagged_target(ctx, IDX, idx, None);
    props::proxy(ctx, target, node_get, node_set, Some(node_has))
}

/// An object that takes any property read or write without complaint (`this.border.fill…`,
/// `this.fillColor = …`): what a script sets there changes nothing here.
pub(super) fn sink(ctx: &mut Context) -> JsResult<JsValue> {
    let target = JsObject::with_object_proto(ctx.intrinsics());
    props::proxy(ctx, target, sink_get, sink_set, None)
}

fn sink_get(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let value = args.get(1);
    if value.is_some_and(|v| v.as_symbol().is_some()) {
        return Ok(JsValue::undefined());
    }
    if let Some(value) = value
        && matches!(text(value, ctx)?.as_str(), "toString" | "value" | "valueOf")
    {
        return Ok(s(""));
    }
    sink(ctx)
}

fn sink_set(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(true))
}

fn node_has(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(true))
}

fn value_js(h: &HNode) -> JsValue {
    match (h.value.as_str(), h.numeric) {
        ("", _) => JsValue::null(),
        (v, true) => as_number(v).map_or_else(|| s(v), JsValue::from),
        (v, false) => s(v),
    }
}

pub(crate) fn named_children<'a>(h: &'a XHost, parent: usize, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    h.nodes
        .get(parent)
        .into_iter()
        .flat_map(|p| p.children.iter().copied())
        .filter(move |&id| h.nodes.get(id).is_some_and(|node| !node.gone && node.name.as_ref() == name))
}

pub(crate) fn child_named(h: &XHost, parent: usize, name: &str) -> Option<usize> {
    named_children(h, parent, name).next()
}

pub(crate) fn instances(h: &XHost, parent: usize, name: &str) -> Vec<usize> {
    named_children(h, parent, name).collect()
}

pub(crate) fn resolve_som(h: &XHost, from: usize, expr: &str) -> Vec<usize> {
    let mut rest = expr.trim();
    let prefixes = [("$form", 0), ("xfa.form", 0), ("$record", 0), ("xfa.datasets.data", 0), ("xfa.record", 0), ("$", from), ("this", from)];
    let mut current = vec![from];
    for (prefix, start) in prefixes {
        if let Some(tail) = rest.strip_prefix(prefix)
            && (tail.is_empty() || tail.starts_with(['.', '[']))
        {
            current[0] = start;
            rest = tail;
            break;
        }
    }
    let mut unique = std::collections::HashSet::new();
    let mut next = Vec::new();
    for step in 0..MAX_DEPTH {
        if rest.is_empty() || current.is_empty() {
            break;
        }
        let descendant = rest.starts_with("..");
        rest = rest.trim_start_matches('.');
        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        let name = rest[..end].trim();
        rest = &rest[end..];
        let mut selector = None;
        if let Some(indices) = rest.strip_prefix('[') {
            let (index, tail) = indices.split_once(']').unwrap_or((indices, ""));
            selector = Some(index.trim());
            rest = tail;
        }
        unique.clear();
        next.clear();
        let mut push = |id| {
            if unique.insert(id) {
                next.push(id);
            }
        };
        for &id in &current {
            if name.is_empty() {
                continue;
            }
            if name == "parent" {
                if let Some(parent) = h.nodes.get(id).and_then(|n| n.parent) {
                    push(parent);
                }
                continue;
            }
            let mut owner = id;
            if !descendant && step == 0 {
                for _ in 0..MAX_DEPTH {
                    if child_named(h, owner, name).is_some() {
                        break;
                    }
                    let Some(parent) = h.nodes.get(owner).and_then(|n| n.parent) else {
                        break;
                    };
                    owner = parent;
                }
            }
            fn select(found: impl Iterator<Item = usize>, selector: Option<&str>, push: &mut impl FnMut(usize)) {
                let mut found = found;
                if selector == Some("*") {
                    found.for_each(push);
                } else if let Ok(index) = selector.unwrap_or("0").parse::<usize>()
                    && let Some(id) = found.nth(index)
                {
                    push(id);
                }
            }
            if descendant {
                select(descendants_named(h, id, name, 0).into_iter(), selector, &mut push);
            } else {
                select(named_children(h, owner, name), selector, &mut push);
            }
        }
        std::mem::swap(&mut current, &mut next);
    }
    current
}

/// Visit descendants in document order. A matching node terminates its branch.
pub(crate) fn descendants_named(h: &XHost, from: usize, name: &str, depth: usize) -> Vec<usize> {
    let mut matches = Vec::new();
    let Some(root) = h.nodes.get(from).filter(|_| depth <= MAX_DEPTH) else {
        return matches;
    };
    let mut path = vec![root.children.iter()];
    while let Some(children) = path.last_mut() {
        let Some(&index) = children.next() else {
            path.pop();
            continue;
        };
        let Some(node) = h.nodes.get(index).filter(|node| !node.gone) else {
            continue;
        };
        if node.name.as_ref() == name {
            matches.push(index);
        } else if path.len() <= MAX_DEPTH - depth && !node.children.is_empty() {
            path.push(node.children.iter());
        }
    }
    matches
}

/// A property read on a form node's Proxy: its value (and `formattedValue` as its picture shows
/// it), attributes, relatives, methods, instance managers and children by name.
fn node_get(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let idx = node_index(&arg(args, 0), ctx)?;
    let key = arg(args, 1);
    if key.as_symbol().is_some() {
        return Ok(JsValue::undefined());
    }
    let key = text(&key, ctx)?;
    let snapshot = host(ctx)?.borrow().nodes.clone();
    let Some(node) = snapshot.get(idx) else {
        return Ok(JsValue::undefined());
    };
    let parent = node.parent;
    let name = node.name.as_ref();
    // A child named like one of the members read from the properties comes first, as for the
    // properties themselves (XFA 3.3 p. 99).
    let shadowing = if props::NODE_MEMBERS.contains(&key.as_str()) { child_named(&host(ctx)?.borrow(), idx, &key) } else { None };
    if let Some(c) = shadowing {
        return node_object(ctx, c);
    }
    Ok(match key.as_str() {
        IDX => JsValue::from(idx as f64),
        "rawValue" | "value" => value_js(node),
        "formattedValue" => s(node.formatted.as_deref().unwrap_or(&node.value)),
        "name" => s(name),
        "somExpression" => s(&node.som),
        "className" => s(node.kind.class_name()),
        "index" | "instanceIndex" => JsValue::from(node.index as f64),
        "presence" => s(&node.presence),
        "access" => s(&node.access),
        "isNull" => JsValue::from(node.value.is_empty()),
        "mandatory" => s(&props::node_mandatory(&host(ctx)?.borrow(), idx)),
        "fillColor" | "fontColor" | "borderColor" => {
            let path = props::shorthand_color(&key).unwrap_or_default();
            s(&props::node_color(&host(ctx)?.borrow(), idx, path))
        }
        "validationMessage" | "formatMessage" | "mandatoryMessage" => {
            let test = props::message_test(&key).unwrap_or_default();
            s(&props::node_message(&host(ctx)?.borrow(), idx, test))
        }
        "parent" => match parent {
            Some(p) => node_object(ctx, p)?,
            None => JsValue::null(),
        },
        "nodes" => {
            let live: Vec<usize> = {
                let h = host(ctx)?.borrow();
                node.children.iter().copied().filter(|&c| h.nodes.get(c).is_some_and(|n| !n.gone)).collect()
            };
            list_object(ctx, &live)?
        }
        "all" => {
            let live = match parent {
                Some(p) => instances(&host(ctx)?.borrow(), p, name),
                None => vec![idx],
            };
            list_object(ctx, &live)?
        }
        "instanceManager" => match parent {
            Some(p) => instance_manager(ctx, p, name)?,
            None => JsValue::undefined(),
        },
        "resolveNode" => resolver(ctx, idx, false)?,
        "resolveNodes" => resolver(ctx, idx, true)?,
        "recalculate" => function(ctx, NativeFunction::from_fn_ptr(recalculate)).into(),
        "remerge" => function(ctx, NativeFunction::from_fn_ptr(relayout)).into(),
        "getAttribute" => node_method(ctx, idx, props::get_attribute),
        "getElement" => node_method(ctx, idx, props::get_element),
        "isPropertySpecified" => node_method(ctx, idx, props::is_property_specified),
        "setAttribute" | "execEvent" | "execInitialize" | "execCalculate" | "execValidate" | "setElement" | "loadXML" | "saveXML" | "clone" => {
            function(ctx, NativeFunction::from_fn_ptr(noop)).into()
        }
        "toString" | "valueOf" | "toJSON" => function(ctx, NativeFunction::from_fn_ptr(node_to_string)).into(),
        "length" => JsValue::undefined(),
        other => {
            let h = host(ctx)?.borrow();
            if let Some(repeated) = other.strip_prefix('_') {
                let found = child_named(&h, idx, repeated).is_some();
                drop(h);
                return if found { instance_manager(ctx, idx, repeated) } else { Ok(JsValue::undefined()) };
            }
            let explicit = other.strip_prefix('#').filter(|key| props::NODE_PROPS.contains(key));
            let child = if explicit.is_some() { None } else { child_named(&h, idx, other) };
            drop(h);
            if let Some(id) = child {
                return node_object(ctx, id);
            }
            let property = explicit.unwrap_or(other);
            if props::NODE_PROPS.contains(&property) {
                props::prop_object(ctx, idx, &props::node_prop_path(property))?
            } else if SINK_MEMBERS.contains(&other) {
                sink(ctx)?
            } else {
                JsValue::undefined()
            }
        }
    })
}

fn node_set(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let idx = node_index(&arg(args, 0), ctx)?;
    let key = arg(args, 1);
    if key.as_symbol().is_some() {
        return Ok(JsValue::from(true));
    }
    let key = text(&key, ctx)?;
    let value = text(&arg(args, 2), ctx)?;
    let mut h = host(ctx)?.borrow_mut();
    let Some(node) = h.nodes.get(idx) else { return Ok(true.into()) };
    match key.as_str() {
        "rawValue" | "value" | "formattedValue" => {
            h.set_value(idx, value);
        }
        "presence" if matches!(value.as_str(), "hidden" | "invisible" | "inactive" | "visible") => {
            let som = node.som.to_string();
            h.set_state(idx, XfaEffect::SetPresence { som, presence: value });
        }
        "access" if matches!(value.as_str(), "open" | "readOnly" | "protected" | "nonInteractive") => {
            let som = node.som.to_string();
            h.set_state(idx, XfaEffect::SetAccess { som, access: value });
        }
        field if props::NODE_MEMBERS.contains(&field) && child_named(&h, idx, field).is_some() => {}
        "mandatory" | "validationMessage" | "formatMessage" | "mandatoryMessage" => h.set_validation(idx, &key, clip(value)),
        "fillColor" | "fontColor" | "borderColor" => h.set_color(idx, &key, clip(value)),
        _ => {}
    }
    Ok(JsValue::from(true))
}

fn node_to_string(this: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let idx = node_index(this, ctx)?;
    Ok(host(ctx)?.borrow().nodes.get(idx).map_or_else(|| s(""), |node| s(&node.value)))
}

/// Node members not modelled yet: a read gives an object that takes any read or write
/// ([`sink`]) unless a child has the name.
const SINK_MEMBERS: &[&str] = &[
    "h",
    "w",
    "x",
    "y",
    "minH",
    "maxH",
    "minW",
    "maxW",
    "layout",
    "model",
    "oneOfChild",
    "locale",
    "relevant",
    "colSpan",
    "dataNode",
    "defaultValue",
    "editValue",
    "selectedIndex",
    "event",
    "traversal",
];

/// The node method `f` bound to node `idx`.
fn node_method(ctx: &mut Context, idx: usize, f: fn(&JsValue, &[JsValue], &JsObject, &mut Context) -> JsResult<JsValue>) -> JsValue {
    let target = props::node_ref(ctx, idx);
    props::method(ctx, &target, f)
}

pub(super) fn noop(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::undefined())
}

/// `resolveNode(som)` / `resolveNodes(som)` bound to node `from`.
pub(super) fn resolver(ctx: &mut Context, from: usize, many: bool) -> JsResult<JsValue> {
    let resolve = NativeFunction::from_copy_closure(move |_, args, ctx| {
        let expression = text(&arg(args, 0), ctx)?;
        let properties = props::resolve_into_props(&host(ctx)?.borrow(), from, &expression);
        if properties.is_empty() {
            let hits = resolve_som(&host(ctx)?.borrow(), from, &expression);
            return if many {
                list_object(ctx, &hits)
            } else {
                hits.into_iter().next().map_or_else(|| Ok(JsValue::null()), |id| node_object(ctx, id))
            };
        }
        let count = if many { properties.len() } else { 1 };
        {
            let mut h = host(ctx)?.borrow_mut();
            for (id, path) in &properties[..count] {
                if !path.is_empty() {
                    h.instantiate(*id, path);
                }
            }
        }
        if many {
            return props::list_object(ctx, properties);
        }
        let (id, path) = &properties[0];
        if path.is_empty() { node_object(ctx, *id) } else { props::prop_object(ctx, *id, path) }
    });
    Ok(function(ctx, resolve).into())
}
