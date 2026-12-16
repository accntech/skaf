use super::{Dict, Document, HashSet, ObjRef, Object, Op, Scope};

impl Scope<'_> {
    /// Is this optional-content reference (an OCG or OCMD) hidden?
    fn layer_hidden(&mut self, doc: &Document, object: &Object) -> bool {
        if !self.layers_enabled {
            return false;
        }
        let reference = object.as_ref();
        if let Some(reference) = reference {
            if self.hidden_layers.contains(&reference) {
                return true;
            }
            if let Some(&hidden) = self.ocmd_cache.get(&reference) {
                return hidden;
            }
        }
        let result = crate::read_value(doc, object, |value| {
            let membership = value.as_dict().filter(|d| has_type(doc, d, b"OCMD"))?;
            let mut off_members = Vec::new();
            let mut on = 0;
            if let Some(groups) = membership.get(b"OCGs") {
                crate::read_value(doc, groups, |group_set| {
                    let mut count = |reference| {
                        if self.hidden_layers.contains(&reference) {
                            off_members.push(reference);
                        } else {
                            on += 1;
                        }
                    };
                    if let Object::Array(values) = group_set {
                        values.iter().filter_map(Object::as_ref).for_each(count);
                    } else if let Some(reference) = groups.as_ref() {
                        count(reference);
                    }
                });
            }
            let mut hidden = !off_members.is_empty();
            if let Some(expression) = membership.get(b"VE") {
                let mut walk = Visibility::new(doc, &self.hidden_layers);
                match walk.evaluate(expression, 0) {
                    Some(visible) => {
                        hidden = !visible;
                        if visible {
                            self.retained_off_layers.extend(walk.off_groups);
                        }
                    }
                    None => {
                        hidden |= Visibility::new(doc, &self.hidden_layers).mentions_hidden(expression, 0);
                        if !hidden {
                            self.retained_off_layers.extend(&self.hidden_layers);
                        }
                    }
                }
            } else if on + off_members.len() != 0 {
                let default = Object::name("AnyOn");
                hidden = crate::read_value(doc, membership.get(b"P").unwrap_or(&default), |policy| match policy.as_name() {
                    Some(b"AnyOn") => on == 0,
                    Some(b"AllOn") => !off_members.is_empty(),
                    Some(b"AnyOff") => off_members.is_empty(),
                    Some(b"AllOff") => on != 0,
                    _ => hidden,
                });
            }
            if !hidden {
                self.retained_off_layers.extend(off_members);
            }
            Some(hidden)
        });
        if let Some((reference, hidden)) = reference.zip(result) {
            self.ocmd_cache.insert(reference, hidden);
        }
        result.unwrap_or(false)
    }

    pub(super) fn xobject_layer_hidden(&mut self, doc: &Document, xobject: ObjRef, oc: &Object) -> bool {
        if oc.as_ref().is_some() {
            return self.layer_hidden(doc, oc);
        }
        if let Some(&hidden) = self.xobject_oc_cache.get(&xobject) {
            return hidden;
        }
        let hidden = self.layer_hidden(doc, oc);
        self.xobject_oc_cache.insert(xobject, hidden);
        hidden
    }
}

struct Visibility<'a> {
    doc: &'a Document,
    disabled: &'a HashSet<ObjRef>,
    off_groups: HashSet<ObjRef>,
    active: HashSet<ObjRef>,
    left: usize,
}

impl<'a> Visibility<'a> {
    fn new(doc: &'a Document, disabled: &'a HashSet<ObjRef>) -> Self {
        Self { doc, disabled, off_groups: HashSet::new(), active: HashSet::new(), left: 4096 }
    }

    fn with_node<T>(&mut self, expression: &Object, depth: usize, visit: impl FnOnce(&mut Self, &Object, Option<ObjRef>) -> Option<T>) -> Option<T> {
        if depth > 64 || self.left == 0 {
            return None;
        }
        self.left -= 1;
        let reference = expression.as_ref();
        if reference.is_some_and(|r| !self.active.insert(r)) {
            return None;
        }
        // A referenced alias has no independent group identity in the default configuration.
        let resolved = reference.map(|reference| self.doc.get(reference));
        let node = resolved.as_deref().unwrap_or(expression);
        let value = if matches!(node, Object::Ref(_)) { None } else { visit(self, node, reference) };
        if let Some(reference) = reference {
            self.active.remove(&reference);
        }
        value
    }

    fn evaluate(&mut self, expression: &Object, depth: usize) -> Option<bool> {
        self.with_node(expression, depth, |walk, value, reference| match value {
            Object::Dict(dict) if has_type(walk.doc, dict, b"OCG") => {
                let reference = reference?;
                if walk.disabled.contains(&reference) {
                    walk.off_groups.insert(reference);
                    Some(false)
                } else {
                    Some(true)
                }
            }
            Object::Array(values) if values.len() <= 4097 => {
                let [Object::Name(name), first, rest @ ..] = values.as_slice() else { return None };
                let mut visible = walk.evaluate(first, depth + 1)?;
                match name.as_slice() {
                    b"And" => {
                        for value in rest {
                            visible &= walk.evaluate(value, depth + 1)?;
                        }
                    }
                    b"Or" => {
                        for value in rest {
                            visible |= walk.evaluate(value, depth + 1)?;
                        }
                    }
                    b"Not" if rest.is_empty() => visible = !visible,
                    _ => return None,
                }
                Some(visible)
            }
            _ => None,
        })
    }

    fn mentions_hidden(&mut self, expression: &Object, depth: usize) -> bool {
        if expression.as_ref().is_some_and(|reference| self.disabled.contains(&reference)) {
            return true;
        }
        self.with_node(expression, depth, |walk, value, reference| {
            Some(match value {
                Object::Array(values) => values.iter().any(|value| walk.mentions_hidden(value, depth + 1)),
                Object::Dict(dict) => !has_type(walk.doc, dict, b"OCG") || reference.is_none(),
                _ => false,
            })
        })
        .unwrap_or(true)
    }
}

/// Remove marked-content blocks of hidden layers (`/OC /name BDC … EMC`, nested blocks
/// included). Returns the remaining operators and how many blocks went.
pub(super) fn strip_hidden_layers(doc: &Document, scope: &mut Scope<'_>, mut ops: Vec<Op>, props: &Dict) -> (Vec<Op>, usize) {
    let mut marked = Vec::new();
    let mut hidden_depth = 0;
    let mut removed = 0;
    ops.retain(|op| match op.op.as_slice() {
        b"BDC" | b"BMC" => {
            let hidden = op.is("BDC")
                && op.name_back(1) == Some(b"OC")
                && match op.back(0) {
                    Some(Object::Name(name)) => props.get(name).is_some_and(|value| scope.layer_hidden(doc, value)),
                    Some(value) => scope.layer_hidden(doc, value),
                    None => false,
                };
            if hidden {
                removed += usize::from(hidden_depth == 0);
                hidden_depth += 1;
            }
            marked.push(hidden);
            hidden_depth == 0
        }
        b"EMC" => {
            let keep = hidden_depth == 0;
            if marked.pop() == Some(true) {
                hidden_depth -= 1;
            }
            keep
        }
        _ => hidden_depth == 0,
    });
    (ops, removed)
}

/// Is this dictionary's `/Type` the given name? An indirect `/Type` is followed, as a viewer
/// follows it: a group or membership dictionary must not escape classification through one.
fn has_type(doc: &Document, d: &Dict, name: &[u8]) -> bool {
    d.get(b"Type").is_some_and(|t| crate::resolve_chain(doc, t).as_name() == Some(name))
}
