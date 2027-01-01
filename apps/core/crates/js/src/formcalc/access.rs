use super::ast::{Expr, Idx};
use super::value::{Val, num_text, parse_num};
#[cfg(not(target_arch = "wasm32"))]
use super::{CLOCK_EVERY, Execution};
use super::{
    HNode, HashSet, Interp, LIST_TOO_LONG, MAX_LIST, MAX_PARSE_DEPTH, MAX_STEPS, R, RAN_TOO_LONG, child_named, descendants_named, instances,
    resolve_som,
};

impl Interp<'_> {
    pub(super) fn step(&mut self) -> R<()> {
        self.charge(1)
    }

    /// `n` units of work done (a step per statement or expression, more for work on long
    /// strings and lists).
    pub(super) fn charge(&mut self, n: u64) -> R<()> {
        #[cfg(not(target_arch = "wasm32"))]
        let check_time = n >= CLOCK_EVERY - self.steps % CLOCK_EVERY;
        self.steps = self.steps.saturating_add(n);
        if self.steps > MAX_STEPS {
            return Err(RAN_TOO_LONG.into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if check_time
            && let Some(deadline) = self.deadline.as_ref()
            && std::time::Instant::now() > deadline.at
        {
            self.execution = Execution::Abandoned { limit: deadline.limit };
            return Err(RAN_TOO_LONG.into());
        }
        Ok(())
    }

    /// `more` nodes into `out`, each once, never past [`MAX_LIST`]. Every node visited costs a
    /// step, kept or not, and the call itself one more: a search that matches nothing still
    /// costs work when it is repeated over a long list.
    pub(super) fn gather(&mut self, out: &mut Vec<usize>, seen: &mut HashSet<usize>, more: impl IntoIterator<Item = usize>) -> R<()> {
        self.step()?;
        for node in more {
            self.step()?;
            if !seen.insert(node) {
                continue;
            }
            if out.len() == MAX_LIST {
                return Err(LIST_TOO_LONG.into());
            }
            out.push(node);
        }
        Ok(())
    }

    /// The nodes of `v`, each once.
    pub(super) fn nodes_list(&self, v: &Val) -> Vec<usize> {
        let mut nodes = self.nodes_of(v);
        let mut seen = HashSet::new();
        nodes.retain(|&index| seen.insert(index));
        nodes
    }

    pub(super) fn node(&self, i: usize) -> Option<&HNode> {
        self.h.nodes.get(i).filter(|n| !n.gone)
    }

    // ── coercions

    /// A node's value as a FormCalc value.
    fn node_value(&self, i: usize) -> Val {
        let Some(node) = self.node(i).filter(|node| !node.value.is_empty()) else { return Val::Null };
        let numeric = node.numeric.then(|| parse_num(&node.value)).flatten();
        numeric.map_or_else(|| Val::Str(node.value.clone()), Val::Num)
    }

    /// What copying `v` (or the values it stands for) costs, in steps: one per 256 bytes, so
    /// copying long strings over and over runs out of steps even where there is no clock
    /// (wasm). A form object counts its value; a list its items too.
    pub(super) fn cost(&self, v: &Val) -> u64 {
        let bytes = |item: &Val| match item {
            Val::Str(text) => text.len(),
            Val::Node(id) => self.node(*id).map_or(0, |n| n.value.len()),
            Val::List(items) => items.len().saturating_mul(16),
            _ => 0,
        };
        let mut size = bytes(v);
        if let Val::List(items) = v {
            let mut levels = vec![items.iter()];
            while let Some(children) = levels.last_mut() {
                if let Some(item) = children.next() {
                    size = size.saturating_add(bytes(item));
                    if let Val::List(nested) = item {
                        levels.push(nested.iter());
                    }
                } else {
                    levels.pop();
                }
            }
        }
        (size / 256) as u64
    }

    /// [`Self::deref`], charged for the copy.
    pub(super) fn take(&mut self, v: Val) -> R<Val> {
        self.charge(self.cost(&v))?;
        Ok(self.deref(v))
    }

    /// Objects become their values; lists of objects become lists of values.
    pub(super) fn deref(&self, mut value: Val) -> Val {
        fn replace(ctx: &Interp<'_>, value: &mut Val) {
            match value {
                Val::Node(id) => *value = ctx.node_value(*id),
                Val::List(items) => items.iter_mut().for_each(|item| replace(ctx, item)),
                _ => {}
            }
        }
        replace(self, &mut value);
        value
    }

    pub(super) fn to_num(&self, v: &Val) -> f64 {
        let Some(v) = first_scalar(v) else {
            return 0.0;
        };
        match v {
            Val::Num(n) => *n,
            Val::Str(text) => parse_num(text).unwrap_or(0.0),
            Val::Node(id) => self.node(*id).and_then(|node| parse_num(&node.value)).unwrap_or(0.0),
            _ => 0.0,
        }
    }

    pub(super) fn to_str(&self, v: &Val) -> String {
        match first_scalar(v) {
            Some(Val::Num(n)) => num_text(*n),
            Some(Val::Str(text)) => text.clone(),
            Some(Val::Node(id)) => {
                let Some(node) = self.node(*id) else {
                    return String::new();
                };
                if node.numeric
                    && let Some(n) = parse_num(&node.value)
                {
                    num_text(n)
                } else {
                    node.value.clone()
                }
            }
            Some(Val::Host) => "host".into(),
            Some(Val::Layout) => "layout".into(),
            Some(Val::Event) => "event".into(),
            Some(Val::Xfa) => "xfa".into(),
            Some(Val::Im(..)) => "instanceManager".into(),
            _ => String::new(),
        }
    }

    pub(super) fn truthy(&self, v: &Val) -> bool {
        match v {
            Val::Null => false,
            Val::Num(n) => *n != 0.0 && !n.is_nan(),
            Val::Str(s) => parse_num(s).is_some_and(|n| n != 0.0),
            Val::Node(i) => self.node(*i).and_then(|node| parse_num(&node.value)).is_some_and(|n| n != 0.0),
            Val::List(items) => !items.is_empty(),
            _ => true,
        }
    }

    pub(super) fn is_null(&self, v: &Val) -> bool {
        match v {
            Val::Null => true,
            Val::Node(i) => self.node(*i).is_none_or(|n| n.value.is_empty()),
            Val::List(items) => items.is_empty(),
            _ => false,
        }
    }

    // ── scopes

    fn lookup(&self, name: &str) -> Option<Val> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
    }

    pub(super) fn set_var(&mut self, name: &str, v: Val) -> bool {
        match self.scopes.iter_mut().rev().find_map(|scope| scope.get_mut(name)) {
            Some(slot) => {
                *slot = v;
                true
            }
            None => false,
        }
    }

    pub(super) fn declare(&mut self, name: &str, v: Val) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name.to_string(), v);
        }
    }

    // ── accessors

    /// The objects an identifier names from the current node: `$`, the special objects, an
    /// instance manager (`_name`), a variable, or a form object by name (children first, then
    /// the containing subforms).
    pub(super) fn ident(&self, name: &str) -> R<Val> {
        if let Some(local) = self.lookup(name) {
            return Ok(local);
        }
        let current = self.h.current;
        let special = match name.to_ascii_lowercase().as_str() {
            "$" | "this" => Some(Val::Node(current)),
            "$host" => Some(Val::Host),
            "$layout" => Some(Val::Layout),
            "$event" => Some(Val::Event),
            "$form" | "$data" | "$dataset" | "$datasets" => Some(Val::Node(0)),
            "$record" => Some(Val::Node(usize::from(self.node(1).is_some()))),
            "$template" | "$xfa" | "xfa" => Some(Val::Xfa),
            _ => None,
        };
        if let Some(value) = special {
            return Ok(value);
        }
        let query = name.strip_prefix('_').unwrap_or(name);
        let found = resolve_som(self.h, current, query);
        if query != name {
            return found
                .first()
                .and_then(|id| self.node(*id)?.parent)
                .map(|p| Val::Im(p, query.to_owned()))
                .ok_or_else(|| format!("unknown instance manager {name}"));
        }
        if found.is_empty() {
            return Err(format!("unknown name {name}"));
        }
        Ok(node_selection(found.into_iter()))
    }

    /// Every object a value stands for.
    pub(super) fn nodes_of(&self, v: &Val) -> Vec<usize> {
        let mut out = Vec::new();
        let mut path = vec![std::slice::from_ref(v).iter()];
        while let Some(siblings) = path.last_mut() {
            match siblings.next() {
                Some(Val::Node(index)) => out.push(*index),
                Some(Val::List(items)) => path.push(items.iter()),
                Some(_) => {}
                None => {
                    path.pop();
                }
            }
        }
        out
    }

    pub(super) fn member(&mut self, base: Val, name: &str) -> R<Val> {
        if let Val::Node(id) = base {
            return self.node_member(id, name);
        }
        if let Val::List(items) = base {
            let mut selected = Vec::new();
            let mut seen = HashSet::new();
            for value in items {
                match self.member(value, name)? {
                    Val::List(values) => {
                        for item in values {
                            self.list_push(&mut selected, &mut seen, item)?
                        }
                    }
                    Val::Null => {}
                    single => self.list_push(&mut selected, &mut seen, single)?,
                }
            }
            return Ok(match selected.len() {
                0 => Val::Null,
                1 => selected.swap_remove(0),
                _ => Val::List(selected),
            });
        }
        let key = name.to_ascii_lowercase();
        Ok(match (&base, key.as_str()) {
            (Val::Host, "numpages") => Val::Num(self.h.doc.page_count as f64),
            (Val::Host, "currentpage") => Val::Num(self.h.doc.page as f64),
            (Val::Host, "name") => Val::Str("Acrobat".into()),
            (Val::Host, "apptype") => Val::Str("Exchange-Pro".into()),
            (Val::Host, "version") => Val::Str("11".into()),
            (Val::Host, "variation") => Val::Str("Full".into()),
            (Val::Host, "language") => Val::Str("en".into()),
            (Val::Host, "platform") => Val::Str(crate::platform().into()),
            (Val::Host, "title") => Val::Str(self.h.doc.file_name.clone()),
            (Val::Host, "calculationsenabled" | "validationsenabled") => Val::Num(1.0),
            (Val::Event, "name") => Val::Str(self.event.activity.clone()),
            (Val::Event, "newtext" | "fulltext") => Val::Str(self.event.new_text.clone()),
            (Val::Event, "prevtext") => Val::Str(self.event.prev_text.clone()),
            (Val::Event, "change") => Val::Str(String::new()),
            (Val::Event, "target") => Val::Node(self.h.current),
            (Val::Event, "selstart" | "selend" | "cancelaction" | "reenter" | "shift" | "modifier" | "keydown" | "commitkey") => Val::Num(0.0),
            (Val::Xfa, "form" | "datasets" | "data") => Val::Node(0),
            (Val::Xfa, "record") => Val::Node(if self.node(1).is_some() { 1 } else { 0 }),
            (Val::Xfa, "host") => Val::Host,
            (Val::Xfa, "layout") => Val::Layout,
            (Val::Xfa, "event") => Val::Event,
            (Val::Im(parent, child), property @ ("count" | "min" | "max")) => {
                let mut live = crate::xfa::named_children(self.h, *parent, child);
                let n = match property {
                    "count" => live.count() as f64,
                    "min" => live.next().and_then(|id| self.node(id)).map_or(0.0, |n| n.occur_min as f64),
                    _ => live.next().and_then(|id| self.node(id)?.occur_max).map_or(-1.0, |max| max as f64),
                };
                Val::Num(n)
            }
            (Val::Im(..), "classname") => Val::Str("instanceManager".into()),
            (Val::Null, _) => return Err(format!("no object to take {name} from")),
            (Val::Num(_) | Val::Str(_), _) => return Err(format!("{} has no property {name}", self.to_str(&base))),
            _ => Val::Sink,
        })
    }

    /// `v` onto `out`: a node only once, never past [`MAX_LIST`]. A duplicate costs its step
    /// too: `all` on a list of same-named siblings makes one for every pair.
    fn list_push(&mut self, out: &mut Vec<Val>, seen: &mut HashSet<usize>, v: Val) -> R<()> {
        self.step()?;
        if matches!(&v,Val::Node(id) if !seen.insert(*id)) {
            return Ok(());
        }
        if out.len() >= MAX_LIST {
            return Err(LIST_TOO_LONG.into());
        }
        out.push(v);
        Ok(())
    }

    /// Property `name` of form object `i` as FormCalc reads it: its value, attributes,
    /// relatives and children by name.
    fn node_member(&mut self, i: usize, name: &str) -> R<Val> {
        let Some(n) = self.node(i) else { return Ok(Val::Null) };
        let label = match name {
            "name" => Some(n.name.as_ref()),
            "somExpression" => Some(n.som.as_ref()),
            "className" => Some(n.kind.class_name()),
            "access" => Some(n.access.as_ref()),
            "presence" => Some(n.presence.as_ref()),
            "mandatory" => Some("disabled"),
            "formattedValue" => n.formatted.as_deref(),
            _ => None,
        };
        if let Some(text) = label {
            return Ok(Val::Str(text.into()));
        }
        Ok(match name {
            "rawValue" | "value" | "formattedValue" => self.node_value(i),
            "index" | "instanceIndex" => Val::Num(n.index as f64),
            "isNull" => Val::Num(f64::from(n.value.is_empty())),
            "parent" => n.parent.map_or(Val::Null, Val::Node),
            "nodes" => Val::List(n.children.iter().filter_map(|&id| self.node(id).map(|_| Val::Node(id))).collect()),
            "all" => {
                n.parent.map_or_else(|| Val::Node(i), |parent| Val::List(instances(self.h, parent, &n.name).into_iter().map(Val::Node).collect()))
            }
            "instanceManager" => n.parent.map_or(Val::Null, |parent| Val::Im(parent, n.name.to_string())),
            "border" | "ui" | "font" | "caption" | "fillColor" | "borderColor" | "fontColor" | "margin" | "para" | "assist" | "validate"
            | "format" | "items" | "bind" | "keep" | "h" | "w" | "x" | "y" | "minH" | "maxH" | "minW" | "maxW" | "layout" | "model"
            | "oneOfChild" | "locale" | "relevant" | "colSpan" | "dataNode" | "defaultValue" | "editValue" | "selectedIndex" | "event"
            | "calculate" | "traversal" | "extras" | "desc" => Val::Sink,
            other => {
                if let Some(child) = other.strip_prefix('_') {
                    return Ok(if child_named(self.h, i, child).is_some() { Val::Im(i, child.to_string()) } else { Val::Null });
                }
                node_selection(crate::xfa::named_children(self.h, i, other))
            }
        })
    }

    /// `base[n]` / `base[*]`: all the instances the last step named, then one or all.
    pub(super) fn index(&mut self, base: &Expr, idx: &Idx) -> R<Val> {
        let all = self.all_of(base)?;
        let position = match idx {
            Idx::All => return Ok(Val::List(all.into_iter().map(Val::Node).collect())),
            Idx::Abs(expression) => {
                let index = self.eval(expression)?;
                let number = self.to_num(&index);
                (number.is_finite() && number >= 0.0).then_some(number as usize)
            }
            Idx::Rel(offset) => {
                let current = self.h.current;
                let origin = all.iter().position(|&id| self.encloses(id, current)).unwrap_or_default();
                isize::try_from(*offset).ok().and_then(|delta| origin.checked_add_signed(delta))
            }
        };
        Ok(position.and_then(|i| all.get(i)).copied().map_or(Val::Null, Val::Node))
    }

    /// Whether `node` is `inner` or one of its containers.
    fn encloses(&self, node: usize, inner: usize) -> bool {
        std::iter::successors(Some(inner), |id| self.h.nodes.get(*id)?.parent).take(MAX_PARSE_DEPTH).any(|id| id == node)
    }

    /// Every instance an accessor names (`Row` → all rows, not just the first), each once.
    pub(super) fn all_of(&mut self, e: &Expr) -> R<Vec<usize>> {
        let mut matches = Vec::new();
        let mut visited = HashSet::new();
        match e {
            Expr::Member(parent, name) | Expr::Descend(parent, name) => {
                let base = self.eval(parent)?;
                let direct = matches!(e, Expr::Member(..));
                for id in self.nodes_list(&base) {
                    let hits = if direct { instances(self.h, id, name) } else { descendants_named(self.h, id, name, 0) };
                    self.gather(&mut matches, &mut visited, hits)?;
                }
                if direct && matches.is_empty() {
                    let property = self.member(base, name)?;
                    return Ok(self.nodes_list(&property));
                }
            }
            Expr::Ident(name) if !name.starts_with('$') && !name.eq_ignore_ascii_case("xfa") && !self.scopes.iter().any(|s| s.contains_key(name)) => {
                for id in resolve_som(self.h, self.h.current, name) {
                    if let Some((parent, name)) = self.node(id).and_then(|node| Some((node.parent?, &node.name))) {
                        let group = instances(self.h, parent, name);
                        self.gather(&mut matches, &mut visited, group)?;
                    } else {
                        self.gather(&mut matches, &mut visited, std::iter::once(id))?;
                    }
                }
            }
            _ => {
                let result = self.eval(e)?;
                return Ok(self.nodes_list(&result));
            }
        }
        Ok(matches)
    }
}

fn first_scalar(mut value: &Val) -> Option<&Val> {
    while let Val::List(items) = value {
        value = items.first()?;
    }
    Some(value)
}

pub(super) fn node_selection(mut ids: impl Iterator<Item = usize>) -> Val {
    let Some(first) = ids.next() else { return Val::Null };
    let Some(second) = ids.next() else { return Val::Node(first) };
    Val::List([first, second].into_iter().chain(ids).map(Val::Node).collect())
}
