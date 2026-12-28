use std::sync::Arc;

use super::host::{HNode, XHost, host};
use super::model::{MAX_ADDED, MAX_DEPTH, MAX_NODES, XfaEffect};
use super::nodes::{instances, node_object};
use super::{Attribute, Context, JsResult, JsValue, NativeFunction, ObjectInitializer, arg, function, js_string, s};

pub(super) fn list_object(ctx: &mut Context, items: &[usize]) -> JsResult<JsValue> {
    let length = items.len();
    let ids = boa_engine::gc::Gc::new(items.to_vec());
    let item = NativeFunction::from_copy_closure_with_captures(
        |_, args, ids, ctx| {
            let value = arg(args, 0).to_number(ctx)?;
            if value.is_finite()
                && value >= 0.0
                && let Some(&id) = ids.get(value as usize)
            {
                return node_object(ctx, id);
            }
            Ok(JsValue::null())
        },
        ids,
    );
    let item = function(ctx, item);
    Ok(ObjectInitializer::new(ctx)
        .property(js_string!("length"), length as f64, Attribute::READONLY)
        .property(js_string!("item"), item, Attribute::all())
        .build()
        .into())
}

#[derive(Clone, Copy)]
enum InstanceAction {
    Add,
    Remove,
    Count,
    Resize,
    Move,
}

/// Bind the instance manager to a Rust-owned parent/name pair shared by its methods.
pub(super) fn instance_manager(ctx: &mut Context, parent: usize, name: &str) -> JsResult<JsValue> {
    let (min, max) = {
        let h = host(ctx)?.borrow();
        super::nodes::named_children(&h, parent, name).next().and_then(|id| h.nodes.get(id)).map_or((0, None), |n| (n.occur_min, n.occur_max))
    };
    let key = boa_engine::gc::Gc::new((parent, name.to_owned()));
    let mut bind = |action: InstanceAction| {
        let native = NativeFunction::from_copy_closure_with_captures(
            move |_, args, key, ctx| {
                let (parent, name) = &**key;
                match action {
                    InstanceAction::Add => {
                        let new = host(ctx)?.borrow_mut().add_instance(*parent, name);
                        return new.map_or_else(|| Ok(JsValue::null()), |id| node_object(ctx, id));
                    }
                    InstanceAction::Count => {
                        let h = host(ctx)?.borrow();
                        return Ok((super::nodes::named_children(&h, *parent, name).count() as f64).into());
                    }
                    InstanceAction::Resize | InstanceAction::Remove => {
                        let n = arg(args, 0).to_number(ctx)?;
                        if n.is_finite() && n >= 0.0 {
                            let mut h = host(ctx)?.borrow_mut();
                            if matches!(action, InstanceAction::Resize) {
                                h.set_instances(*parent, name, n as usize);
                            } else {
                                h.remove_instance(*parent, name, n as usize);
                            }
                        }
                    }
                    InstanceAction::Move => {}
                }
                Ok(JsValue::undefined())
            },
            key.clone(),
        );
        function(ctx, native)
    };
    let getter = bind(InstanceAction::Count);
    let setter = bind(InstanceAction::Resize);
    let methods = [
        ("addInstance", InstanceAction::Add),
        ("insertInstance", InstanceAction::Add),
        ("removeInstance", InstanceAction::Remove),
        ("setInstances", InstanceAction::Resize),
        ("moveInstance", InstanceAction::Move),
    ]
    .map(|(name, action)| (name, bind(action)));
    let mut manager = ObjectInitializer::new(ctx);
    manager.property(js_string!("min"), min as f64, Attribute::READONLY).property(
        js_string!("max"),
        max.map_or(-1.0, |v| v as f64),
        Attribute::READONLY,
    );
    for (name, method) in methods {
        manager.property(boa_engine::JsString::from(name), method, Attribute::all());
    }
    manager.property(js_string!("className"), s("instanceManager"), Attribute::READONLY).accessor(
        js_string!("count"),
        Some(getter),
        Some(setter),
        Attribute::CONFIGURABLE,
    );
    Ok(manager.build().into())
}

/// Re-derive the SOM of `idx` and everything under it from its parent and index.
fn renumber(h: &mut XHost, idx: usize, depth: usize) {
    let mut stack = vec![(idx, depth)];
    while let Some((id, level)) = stack.pop() {
        if level > MAX_DEPTH {
            continue;
        }
        let Some(node) = h.nodes.get(id) else { continue };
        let parent = node.parent.and_then(|up| h.nodes.get(up)).map_or("", |n| n.som.as_ref());
        let som = child_som(parent.to_owned(), &node.name, node.index);
        stack.extend(node.children.iter().rev().map(|&child| (child, level + 1)));
        h.nodes[id].som = som.into();
    }
}

/// The SOM of instance `index` of the node `name` under a parent at `parent_som`.
fn child_som(parent_som: String, name: &str, index: usize) -> String {
    use std::fmt::Write;
    let mut path = parent_som;
    if !name.is_empty() && !name.starts_with('#') {
        if !path.is_empty() {
            path.push('.');
        }
        let _ = write!(path, "{name}[{index}]");
    }
    path
}

/// Bytes a copy of `src`'s subtree keeps: a node, its name and its SOM (the copy's SOMs differ
/// in their indices only) for every node [`clone_subtree`] copies.
fn subtree_size(h: &XHost, root: usize) -> (usize, usize) {
    let mut count = 0usize;
    let mut bytes = 0usize;
    let mut pending = vec![(root, 0usize)];
    while let Some((id, depth)) = pending.pop() {
        let Some(node) = h.nodes.get(id) else {
            continue;
        };
        count += 1;
        bytes = bytes.saturating_add(std::mem::size_of::<HNode>()).saturating_add(node.name.len()).saturating_add(node.som.len());
        if depth < MAX_DEPTH {
            pending.extend(
                node.children
                    .iter()
                    .copied()
                    .filter(|&child| h.nodes.get(child).is_some_and(|c| !c.gone && (!c.repeatable || c.index == 0)))
                    .map(|id| (id, depth + 1)),
            );
        }
    }
    (count, bytes)
}

/// A copy of `src`'s subtree (values cleared) under `parent`, returning the copy's index.
fn clone_subtree(h: &mut XHost, src: usize, parent: Option<usize>, depth: usize) -> Option<usize> {
    // Insert parents before descendants, then freeze the accumulated child IDs.
    // The index in links is the destination ID minus the original node count.
    let first = h.nodes.len();
    let mut links: Vec<Vec<usize>> = Vec::new();
    let mut stack = vec![(src, parent, depth)];
    while let Some((id, parent, level)) = stack.pop() {
        if level > MAX_DEPTH || h.nodes.len() >= MAX_NODES {
            continue;
        }
        let Some(n) = h.nodes.get(id) else { continue };
        let destination = h.nodes.len();
        let copy = HNode {
            name: n.name.clone(),
            som: "".into(),
            kind: n.kind,
            value: String::new(),
            numeric: n.numeric,
            presence: n.presence.clone(),
            access: n.access.clone(),
            repeatable: n.repeatable,
            occur_min: n.occur_min,
            occur_max: n.occur_max,
            index: n.index,
            parent,
            children: Arc::from([]),
            gone: false,
            formatted: None,
            props: n.props.clone(),
            items: None,
        };
        if level < MAX_DEPTH {
            stack.extend(
                n.children
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&child| h.nodes.get(child).is_some_and(|v| !v.gone && (!v.repeatable || v.index == 0)))
                    .map(|child| (child, Some(destination), level + 1)),
            );
        }
        if let Some(slot) = parent.and_then(|p| p.checked_sub(first)) {
            links[slot].push(destination);
        }
        links.push(Vec::new());
        h.nodes.push(copy);
    }
    if links.is_empty() {
        return None;
    }
    for (copy, children) in h.nodes[first..].iter_mut().zip(links) {
        copy.children = children.into();
    }
    Some(first)
}

impl XHost {
    /// A new instance of the subform `name` under `parent`, after the last one; `None` when the
    /// subform doesn't repeat, is at its maximum, or the run added its limit.
    pub(crate) fn add_instance(&mut self, parent: usize, name: &str) -> Option<usize> {
        if self.added >= MAX_ADDED {
            return None;
        }
        let group = instances(self, parent, name);
        let original = *group.first()?;
        let tail = *group.last()?;
        let template = self.nodes.get(original)?;
        if !template.repeatable || template.occur_max.is_some_and(|limit| group.len() >= limit) {
            return None;
        }
        let som = child_som(self.nodes.get(parent)?.som.to_string(), &template.name, group.len());
        let (slots, bytes) = subtree_size(self, original);
        if slots > MAX_NODES.saturating_sub(self.nodes.len()) || self.nodes.len() >= MAX_NODES {
            return None;
        }
        if !self.reserve(&XfaEffect::AddInstance { som: String::new() }, bytes.saturating_add(som.len())) {
            return None;
        }
        let id = clone_subtree(self, original, Some(parent), 0)?;
        self.nodes[id].index = group.len();
        let previous = &self.nodes[parent].children;
        let split = previous.iter().position(|&id| id == tail).map_or(previous.len(), |p| p + 1);
        let updated: Vec<_> = previous[..split].iter().copied().chain(std::iter::once(id)).chain(previous[split..].iter().copied()).collect();
        self.nodes[parent].children = updated.into();
        renumber(self, id, 0);
        self.added += 1;
        self.record(XfaEffect::AddInstance { som });
        Some(id)
    }

    /// Add or remove instances of the subform `name` under `parent` until there are `want`.
    /// Bounded: adding stops at the cap or the maximum, removing at the floor, and a step that
    /// changes nothing ends the loop.
    pub(crate) fn set_instances(&mut self, parent: usize, name: &str, want: usize) {
        let want = want.min(MAX_ADDED);
        let have = instances(self, parent, name).len();
        if have < want {
            for _ in have..want {
                if self.add_instance(parent, name).is_none() {
                    break;
                }
            }
        } else {
            for index in (want..have).rev().take(MAX_ADDED + 1) {
                if !self.remove_at(parent, name, index) {
                    break;
                }
            }
        }
    }

    /// Remove instance `i` of the subform `name` under `parent` (never below the minimum, or
    /// below one).
    pub(crate) fn remove_instance(&mut self, parent: usize, name: &str, i: usize) {
        self.remove_at(parent, name, i);
    }

    fn remove_at(&mut self, parent: usize, name: &str, i: usize) -> bool {
        let h = self;
        let live = instances(h, parent, name);
        let Some(&gone) = live.get(i) else { return false };
        let min = h.nodes.get(gone).map_or(0, |n| n.occur_min).max(1);
        if live.len() <= min {
            return false;
        }
        let som = h.nodes.get(gone).map(|n| n.som.to_string()).unwrap_or_default();
        if !h.reserve(&XfaEffect::RemoveInstance { som: String::new() }, som.len()) {
            return false;
        }
        if let Some(n) = h.nodes.get_mut(gone) {
            n.gone = true;
        }
        // Later instances move down one.
        for (k, &inst) in live.iter().enumerate().skip(i + 1) {
            if let Some(n) = h.nodes.get_mut(inst) {
                n.index = k - 1;
            }
            renumber(h, inst, 0);
        }
        h.record(XfaEffect::RemoveInstance { som });
        true
    }
}
