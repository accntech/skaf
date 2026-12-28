//! Prototypes (XFA 3.3, chapter 6, "Prototypes"): an element with `use` or `usehref` inherits
//! the attributes, data content and children of the element it names, and overrides what it
//! declares itself. Designer's style sheets work this way: a field names its style, and its
//! size, border, font and caption placement are the style's.
//!
//! [`expand`] writes the template again with every reference resolved, so the parser reads
//! plain elements. Prototypes are resolved once, when the template is loaded, as the
//! specification says ("Prototypes", the note before "Defining Prototypes").
//!
//! Rules ("Overriding Prototype Properties"): every attribute but `id`, `name`, `use` and
//! `usehref` is inherited unless the element has its own; the prototype's data content is
//! inherited unless the element has non-empty content of its own; children are matched by
//! class and then by position among that class, and a matched prototype child is in turn the
//! prototype of the element's child. A `ui` or `value` holds one alternative (one widget, one
//! kind of content), so the nearest layer's choice is kept and only that one is merged; rich
//! text (`exData`) is content and is taken whole from the nearest layer that has any.
//!
//! Only references into the same template are followed: `usehref` with no document (or the
//! legacy `.`), as `#id` or `#som(expression)`, and `use` as `#id` or a SOM expression. A
//! reference to another document, to nothing, or back into itself is left out, with a warning.
//! The SOM subset is the one Designer writes: `$template.#subform.styles.Heading[1]`, each
//! step a name or a `#class` with an optional index, looking through `proto` elements and
//! nameless subforms.

use std::collections::{HashMap, HashSet};

use crate::xml::{Node, NodeId};

/// Deepest element nesting written. A prototype may contain a reference to an element that
/// contains it (Example 6.8): such loops are cut, and this bounds what remains.
const MAX_DEPTH: usize = 256;
/// Most layers (an element and the prototypes it inherits from) merged into one element.
const MAX_LAYERS: usize = 32;
/// Most bytes written: at least `MIN_OUTPUT`, at most `GROWTH` times the template and never
/// more than `MAX_OUTPUT`. Each reference repeats its prototype, so a hostile template could
/// otherwise grow without bound.
const MAX_OUTPUT: usize = 64 << 20;
const MIN_OUTPUT: usize = 1 << 20;
const GROWTH: usize = 4;
/// Longest SOM expression evaluated, in bytes. Designer writes some tens of bytes
/// (`$template.#subform.designer__stylesheet.Heading[1]`); a longer one names nothing.
const MAX_SOM: usize = 1_024;
/// Most elements looked at to resolve all SOM references together.
const MAX_SEARCH: usize = 2_000_000;
/// Most children, attributes and namespaces looked at to merge all the layers together. Each
/// reference looks through its prototype's children again, also those that write nothing
/// (`proto`, and the `ui` and `value` alternatives not chosen), so the output budget alone does
/// not bound this. Real forms cost one unit for every 5.5 to 36 bytes written (the largest
/// measured, a 14 MB template, costs 2.5 million), so writing as much as the 64 MB output
/// budget allows costs some 12 million: this keeps a margin of five over that, and stops a
/// hostile template after about a second.
const MAX_WORK: usize = 64_000_000;
/// The namespace the `xml` prefix is always bound to.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The template written again with its prototype references resolved (`None` when it has
/// none, or when resolving them would pass a budget: the template is then read as it is), and
/// the warnings for what was left out.
pub(crate) fn expand(template: Node) -> (Option<String>, Vec<String>) {
    if !template
        .descendants()
        .filter(|n| n.is_element())
        .any(|node| ["use", "usehref"].into_iter().any(|key| node.attribute(key).is_some_and(|s| !s.trim().is_empty())))
    {
        return (None, Vec::new());
    }
    let limit = template.range().len().saturating_mul(GROWTH).clamp(MIN_OUTPUT, MAX_OUTPUT);
    let mut w = Writer {
        template,
        out: String::new(),
        limit,
        failed: None,
        ids: None,
        refs: HashMap::new(),
        soms: HashMap::new(),
        search: MAX_SEARCH,
        work: MAX_WORK,
        child_counts: HashMap::new(),
        active: HashMap::new(),
        missing: false,
        external: false,
        looped: false,
        layers_cut: false,
    };
    w.element(&[template], &Scope::new(), 0);
    let mut warnings: Vec<_> = [
        (w.external, "a prototype reference (usehref) points to another document; it is not followed"),
        (w.missing, "a prototype reference (use or usehref) names nothing of its kind in the template; the element is read without it"),
        (w.looped, "a prototype reference leads back to itself; the loop is cut there"),
    ]
    .into_iter()
    .filter(|(present, _)| *present)
    .map(|(_, msg)| msg.to_owned())
    .collect();
    if w.layers_cut {
        warnings.push(format!("a chain of prototypes is longer than {MAX_LAYERS}; the farthest are left out"));
    }
    let output = if let Some(reason) = w.failed {
        warnings.push(format!("the template's prototypes {reason}; it is read without resolving them"));
        None
    } else {
        Some(w.out)
    };
    (output, warnings)
}

/// Namespace bindings in scope where an element is written: URI by prefix (`None` for the
/// default namespace).
type Scope<'a> = HashMap<Option<&'a str>, &'a str>;

struct Writer<'a> {
    template: Node<'a>,
    out: String,
    limit: usize,
    /// Why expanding stopped, for the warning.
    failed: Option<String>,
    /// The template's elements by `id`, built on the first `#id` reference.
    ids: Option<HashMap<&'a str, Node<'a>>>,
    /// The prototype each element names, once resolved: a prototype shared by many elements
    /// is reached again from each of them, and its reference (of any length) is read once.
    refs: HashMap<NodeId, Option<Node<'a>>>,
    /// SOM references already resolved, by their text.
    soms: HashMap<&'a str, Option<Node<'a>>>,
    /// Elements left to look at for SOM references.
    search: usize,
    /// Children, attributes and namespaces left to look at while merging layers.
    work: usize,
    child_counts: HashMap<NodeId, usize>,
    /// The elements being written around the current one: inheriting from one is a loop.
    active: HashMap<NodeId, u32>,
    missing: bool,
    external: bool,
    looped: bool,
    layers_cut: bool,
}

fn child_count(node: Node<'_>, work: usize, cache: &mut HashMap<NodeId, usize>) -> usize {
    let cutoff = work.saturating_add(1);
    if let Some(count) = cache.get(&node.id()) {
        return cutoff.min(*count);
    }
    let count = node.child_count();
    if count < cutoff && cache.len() < 4096 {
        cache.insert(node.id(), count);
    }
    count.min(cutoff)
}

fn escape(s: &str, attribute: bool, out: &mut String) {
    let mut rest = s;
    while let Some(at) = rest.find(|ch| matches!(ch, '&' | '<' | '>') || attribute && matches!(ch, '"' | '\n' | '\r' | '\t')) {
        out.push_str(&rest[..at]);
        let tail = &rest.as_bytes()[at..];
        out.push_str(match tail[0] {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\n' => "&#10;",
            b'\r' => "&#13;",
            _ => "&#9;",
        });
        rest = &rest[at + 1..];
    }
    out.push_str(rest);
}

/// Containers a SOM step looks through: they have no name of their own.
fn transparent(n: Node) -> bool {
    n.tag_name().name() == "proto" || n.tag_name().name() == "subform" && n.attribute("name").is_none_or(str::is_empty)
}

/// Does `n` have content of its own: non-blank text, or (`elements`) any child element?
fn has_content(n: &Node, elements: bool) -> bool {
    n.children().any(|child| {
        if child.is_element() { elements } else { child.is_text() && child.text().unwrap_or_default().chars().any(|ch| !ch.is_whitespace()) }
    })
}

/// In a `ui` or a `value`, is `c` one of the alternatives of which only one is meant?
fn alternative(tag: &str, c: &Node) -> bool {
    c.is_element() && (tag == "value" || tag == "ui" && !matches!(c.tag_name().name(), "picture" | "extras"))
}

impl<'a> Writer<'a> {
    /// The element `n` names as its prototype. `usehref` wins over `use` when both are set.
    fn reference(&mut self, n: Node<'a>) -> Option<Node<'a>> {
        let id = n.id();
        let cached = self.refs.get(&id).copied();
        self.lookup(
            cached,
            |s| s.find_reference(n),
            |s, result| {
                s.refs.insert(id, result);
            },
        )
    }

    fn lookup(
        &mut self,
        cached: Option<Option<Node<'a>>>,
        resolve: impl FnOnce(&mut Self) -> Option<Node<'a>>,
        store: impl FnOnce(&mut Self, Option<Node<'a>>),
    ) -> Option<Node<'a>> {
        if let Some(found) = cached {
            return found;
        }
        let result = resolve(self);
        if self.failed.is_none() {
            store(self, result);
        }
        result
    }
    fn find_reference(&mut self, n: Node<'a>) -> Option<Node<'a>> {
        let attr = |key| n.attribute(key).map(str::trim).filter(|value| !value.is_empty());
        let target = match (attr("usehref"), attr("use")) {
            (Some(link), _) => {
                let Some((_, fragment)) = link.split_once('#').filter(|(doc, _)| matches!(doc.trim(), "" | ".")) else {
                    self.external = true;
                    return None;
                };
                let fragment = fragment.trim();
                if let Some(expr) = fragment.strip_prefix("som(").and_then(|e| e.strip_suffix(')')) {
                    self.som(expr.trim())
                } else {
                    self.by_id(fragment)
                }
            }
            (None, Some(local)) => {
                if let Some(id) = local.strip_prefix('#') {
                    self.by_id(id.trim())
                } else {
                    self.som(local).or_else(|| self.by_id(local))
                }
            }
            (None, None) => return None,
        };
        if self.failed.is_some() {
            return None;
        }
        if target == Some(n) {
            self.looped = true;
            return None;
        }
        let prototype = target.filter(|target| target.tag_name().name() == n.tag_name().name());
        self.missing |= prototype.is_none();
        prototype
    }

    fn by_id(&mut self, id: &str) -> Option<Node<'a>> {
        let index = self.ids.get_or_insert_with(|| {
            let mut by = HashMap::new();
            for (key, node) in self.template.descendants().filter_map(|n| n.attribute("id").map(|id| (id, n))) {
                by.entry(key).or_insert(node);
            }
            by
        });
        index.get(id).copied()
    }

    /// A SOM expression from the template down, such as `$template.#subform.styles.Heading[1]`.
    fn som(&mut self, expr: &'a str) -> Option<Node<'a>> {
        if expr.len() > MAX_SOM {
            return None;
        }
        let cached = self.soms.get(expr).copied();
        self.lookup(
            cached,
            |s| s.resolve(expr),
            |s, result| {
                s.soms.insert(expr, result);
            },
        )
    }

    fn resolve(&mut self, expr: &str) -> Option<Node<'a>> {
        let mut start = true;
        let mut current = self.template;
        for component in expr.split('.').map(str::trim) {
            if start && matches!(component, "$template" | "template" | "template[0]" | "xfa" | "$xfa" | "xfa[0]") {
                continue;
            }
            start = false;
            let (label, nth) = if let Some((label, index)) = component.split_once('[') {
                (label.trim(), index.strip_suffix(']')?.trim().parse::<usize>().ok()?)
            } else {
                (component, 0)
            };
            if matches!(label, "" | "#") {
                return None;
            }
            current = self.nth_child(current, label, nth)?;
        }
        (!start).then_some(current)
    }

    fn nth_child(&mut self, at: Node<'a>, label: &str, mut nth: usize) -> Option<Node<'a>> {
        let mut open = vec![at.children()];
        let class = label.strip_prefix('#');
        while let Some(level) = open.last_mut() {
            let Some(child) = level.find(Node::is_element) else {
                open.pop();
                continue;
            };
            if self.search == 0 {
                self.failed = Some(format!("need more than {MAX_SEARCH} elements looked at to resolve their SOM references"));
                return None;
            }
            self.search -= 1;
            let found = match class {
                Some(tag) => child.tag_name().name() == tag,
                None => child.attribute("name") == Some(label),
            };
            if found {
                if nth == 0 {
                    return Some(child);
                }
                nth -= 1;
            } else if transparent(child) && open.len() <= MAX_DEPTH {
                open.push(child.children());
            }
        }
        None
    }

    /// `n` and the prototypes it inherits from, nearest first.
    fn chain(&mut self, n: Node<'a>, layers: &mut Vec<Node<'a>>) {
        let initial = layers.len();
        let mut next = Some(n);
        while let Some(node) = next {
            layers.push(node);
            next = self.reference(node);
            if let Some(parent) = next {
                if self.active.contains_key(&parent.id()) || layers[initial..].contains(&parent) {
                    self.looped = true;
                    return;
                }
                if layers.len() >= MAX_LAYERS {
                    self.layers_cut = true;
                    return;
                }
            }
        }
    }

    /// Take `n` from the work budget; past it, expanding stops.
    fn charge(&mut self, n: usize) -> bool {
        if n <= self.work {
            self.work -= n;
            return true;
        }
        self.work = 0;
        self.failed.get_or_insert_with(|| format!("need more than {MAX_WORK} children, attributes and namespaces looked at to merge them"));
        false
    }

    /// Write the namespace bindings `layers` have that differ from those in `scope` around their
    /// element, by prefix, and return the scope inside it: the nearest layer's binding of a prefix
    /// wins, and a prefix bound around the element to another URI is bound again here (an XHTML
    /// `body` inside a template whose default namespace is XFA's).
    fn namespaces(&mut self, layers: &[Node<'a>], scope: &Scope<'a>) -> Scope<'a> {
        let mut inside = scope.clone();
        let mut chosen = HashSet::new();
        for binding in layers.iter().flat_map(|n| n.namespaces()) {
            let prefix = binding.name();
            if prefix == Some("xml") || !chosen.insert(prefix) {
                continue;
            }
            let uri = binding.uri();
            if inside.insert(prefix, uri) == Some(uri) {
                continue;
            }
            self.out.push_str(" xmlns");
            if let Some(name) = prefix {
                self.out.push(':');
                self.out.push_str(name);
            }
            self.out.push_str(r#"=""#);
            escape(uri, true, &mut self.out);
            self.out.push('"');
        }
        inside
    }

    /// Write the attributes of the element `layers` make, inside the namespace scope `inner`.
    fn attributes(&mut self, layers: &[Node<'a>], inner: &Scope<'a>) {
        let mut present = HashSet::new();
        let mut assigned = HashMap::<&str, String>::new();
        let mut serial = 0usize;
        for (i, node) in layers.iter().enumerate() {
            for attr in node.attributes() {
                let (uri, local) = (attr.namespace(), attr.name());
                if (i != 0 && matches!(local, "id" | "name"))
                    || (uri.is_none() && matches!(local, "use" | "usehref"))
                    || !present.insert((uri, local))
                {
                    continue;
                }
                let prefix = match uri {
                    None => None,
                    Some(XML_NS) => Some("xml"),
                    Some(uri) => Some(match node.lookup_prefix(uri).filter(|p| !p.is_empty() && inner.get(&Some(*p)) == Some(&uri)) {
                        Some(prefix) => prefix,
                        None => assigned
                            .entry(uri)
                            .or_insert_with(|| {
                                let prefix = loop {
                                    let candidate = format!("ns{serial}");
                                    serial += 1;
                                    if !inner.contains_key(&Some(candidate.as_str())) {
                                        break candidate;
                                    }
                                };
                                self.out.push_str(" xmlns:");
                                self.out.push_str(&prefix);
                                self.out.push_str("=\"");
                                escape(uri, true, &mut self.out);
                                self.out.push('"');
                                prefix
                            })
                            .as_str(),
                    }),
                };
                self.out.push(' ');
                if let Some(prefix) = prefix {
                    self.out.push_str(prefix);
                    self.out.push(':');
                }
                self.out.push_str(local);
                self.out.push_str("=\"");
                escape(attr.value(), true, &mut self.out);
                self.out.push('"');
            }
        }
    }

    /// Write the element that `stack` makes together: `stack[0]` over `stack[1]` over …, each
    /// an element of the same class. `scope` holds the namespaces already declared around it.
    fn element(&mut self, stack: &[Node<'a>], scope: &Scope<'a>, depth: usize) {
        if self.failed.is_some() {
            return;
        }
        if depth > MAX_DEPTH {
            self.failed = Some(format!("nest deeper than {MAX_DEPTH} elements"));
            return;
        }
        let mut layers = Vec::new();
        for &node in stack {
            self.chain(node, &mut layers);
            if layers.len() >= MAX_LAYERS || self.failed.is_some() {
                break;
            }
        }
        let Some(&top) = layers.first() else { return };
        let cost = layers.iter().fold(scope.len().saturating_add(layers.len()), |cost, node| {
            cost.saturating_add(child_count(*node, self.work, &mut self.child_counts))
                .saturating_add(node.attributes().len())
                .saturating_add(node.namespaces().len())
        });
        if self.failed.is_some() || !self.charge(cost) {
            return;
        }
        for node in &layers {
            *self.active.entry(node.id()).or_default() += 1;
        }
        let tag = top.tag_name();
        let prefix = tag.namespace().and_then(|uri| top.lookup_prefix(uri)).filter(|p| !p.is_empty());
        let name = prefix.map_or_else(|| tag.name().to_string(), |p| format!("{p}:{}", tag.name()));
        self.out.push('<');
        self.out.push_str(&name);
        let mut inside = self.namespaces(&layers, scope);
        if tag.namespace().is_none() && inside.get(&None).is_some_and(|s| !s.is_empty()) {
            self.out.push_str(" xmlns=\"\"");
            inside.insert(None, "");
        }
        self.attributes(&layers, &inside);
        self.out.push('>');
        let keep = if tag.name() == "exData" { layers.iter().position(|l| has_content(l, true)).map(|i| i + 1) } else { None };
        self.children(tag.name(), &layers[..keep.unwrap_or(layers.len())], &inside, depth + 1);
        self.out.push_str("</");
        self.out.push_str(&name);
        self.out.push('>');
        if self.out.len() > self.limit && self.failed.is_none() {
            self.failed = Some(format!("would make it larger than {} MB", self.limit >> 20));
        }
        for node in layers {
            if let std::collections::hash_map::Entry::Occupied(mut entry) = self.active.entry(node.id()) {
                *entry.get_mut() -= 1;
                if *entry.get() == 0 {
                    entry.remove();
                }
            }
        }
    }

    fn children(&mut self, tag: &str, layers: &[Node<'a>], scope: &Scope<'a>, depth: usize) {
        let text_from = layers.iter().position(|node| has_content(node, false)).unwrap_or(0);
        let chosen = if matches!(tag, "ui" | "value") {
            layers.iter().flat_map(|l| l.children()).find(|c| alternative(tag, c)).map(|c| c.tag_name().name())
        } else {
            None
        };
        let draw = |n: Node| n.is_element() && n.tag_name().name() != "proto" && (!alternative(tag, &n) || chosen == Some(n.tag_name().name()));
        if let [node] = layers {
            for child in node.children() {
                if self.failed.is_some() || self.out.len() > self.limit {
                    break;
                }
                if child.is_text() {
                    escape(child.text().unwrap_or_default(), false, &mut self.out);
                } else if draw(child) {
                    self.element(&[child], scope, depth);
                }
            }
            return;
        }
        // The first occurrence fixes output order. Store the other layers of that child in the same slot.
        enum Child<'b> {
            Text(&'b str),
            Element(Vec<Node<'b>>),
        }
        let mut slots = Vec::new();
        let mut table = HashMap::new();
        for (level, layer) in layers.iter().enumerate() {
            let mut ranks = HashMap::<&str, usize>::new();
            for child in layer.children() {
                if level == text_from && child.is_text() {
                    slots.push(Child::Text(child.text().unwrap_or_default()));
                } else if draw(child) {
                    let name = child.tag_name().name();
                    let rank = ranks.entry(name).or_default();
                    let slot = *table.entry((name, *rank)).or_insert_with(|| {
                        slots.push(Child::Element(Vec::new()));
                        slots.len() - 1
                    });
                    *rank += 1;
                    if let Child::Element(stack) = &mut slots[slot] {
                        stack.push(child);
                    }
                }
            }
        }
        for slot in slots {
            if self.failed.is_some() || self.out.len() > self.limit {
                break;
            }
            match slot {
                Child::Text(text) => escape(text, false, &mut self.out),
                Child::Element(stack) => self.element(&stack, scope, depth),
            }
        }
    }
}

#[cfg(test)]
mod tests;
