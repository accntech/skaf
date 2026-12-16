//! Tab order of a laid-out form, from the template's `<traversal>` links.
//!
//! What Tab does, as measured black-box in another viewer with a synthetic form:
//! - Without links, a positioned container's children go in rows, top to bottom, then left to
//!   right; a flowed container's go in document order.
//! - A `next` link is followed. Entering a container goes to its `first` link, or else to its
//!   first child. An object that isn't a stop (a draw, or a hidden, invisible or protected
//!   field) passes Tab on by its own link or the default order.
//! - After a container's last child, Tab goes to the container's `next` link, or else on in
//!   the default order after the container.
//! - Read-only fields are stops; hidden, invisible and protected ones are not.
//! - A container that isn't shown is passed over whole, as if it weren't there: a link to it is
//!   ignored (Tab goes on in the default order from the object that had the link), and its own
//!   links are never followed.
//! - Once the chain ends, or comes back to an object it has passed, the stops it never reached
//!   follow in the default order, each going on by its own links.
//!
//! The order is applied by writing each page's widgets in it: the pages have no `/Tabs`, so
//! viewers tab in annotation order.

use std::collections::HashMap;

use crate::data::DataNode;
use crate::layout::{Item, Page, subform_instances};
use crate::model::{Access, Common, Field, Layout, Node, Presence, Subform, Template};

/// Most objects the order is worked out for; a larger form keeps the layout's order.
const MAX_NODES: usize = 200_000;
/// Deepest nesting followed, as in the layout.
const MAX_DEPTH: usize = 64;
/// Most `.`-separated parts a traversal reference may have.
const MAX_REF_PARTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Class {
    Subform,
    Area,
    ExclGroup,
    Field,
    Draw,
}

impl Class {
    /// The class a `#class` reference names.
    fn named(name: &str) -> Option<Class> {
        Some(match name {
            "subform" | "subformSet" => Class::Subform,
            "area" => Class::Area,
            "exclGroup" => Class::ExclGroup,
            "field" => Class::Field,
            "draw" => Class::Draw,
            _ => return None,
        })
    }

    /// Subforms, areas and radio groups hold other objects.
    fn is_container(self) -> bool {
        matches!(self, Class::Subform | Class::Area | Class::ExclGroup)
    }
}

/// One object of the form (a repeating subform once per instance).
struct TNode<'t> {
    class: Class,
    source: &'t Common,
    parent: Option<usize>,
    /// Children in document order (what SOM indices count).
    kids: Vec<usize>,
    /// Children in the default Tab order.
    tab: Vec<usize>,
    /// This object's place in its parent's `tab`.
    place: usize,
    /// Top, then left, in its parent's coordinates (positioned containers sort by it).
    at: (f64, f64),
    /// Shown, with every container above it: a container that isn't is passed over whole.
    shown: bool,
    /// The laid-out widget (page, item) a field stops at.
    stop: Option<(usize, usize)>,
}

/// A container's children as SOM paths see them: unnamed containers are see-through.
#[derive(Default)]
struct SomIndex<'t> {
    by_name: HashMap<&'t str, Vec<usize>>,
    by_class: HashMap<Class, Vec<usize>>,
}

struct Tree<'t> {
    nodes: Vec<TNode<'t>>,
    /// The laid-out widgets by SOM path, in layout order; each is claimed once.
    widgets: HashMap<String, Vec<(usize, usize)>>,
    /// The template and data the layout counted repeating subforms' instances with.
    tpl: &'t Template,
    data: Option<&'t DataNode>,
    /// SOM indices of the containers references were resolved in.
    som: HashMap<usize, SomIndex<'t>>,
    too_big: bool,
}

use crate::script::child_som as with_som;

/// The SOM index of each of `names` among the same-named ones before it (0 when unnamed).
fn numbered<'t, T: 't>(items: &'t [T], name: impl Fn(&'t T) -> Option<&'t str>) -> impl Iterator<Item = (&'t T, usize)> {
    let mut counts = HashMap::<&str, usize>::new();
    items.iter().map(move |item| {
        let index = name(item).map_or(0, |key| {
            let next = counts.entry(key).or_default();
            let index = *next;
            *next += 1;
            index
        });
        (item, index)
    })
}

impl<'t> Tree<'t> {
    /// An empty tree knowing the widgets laid out on `pages`, from `tpl` with `data`.
    fn new(tpl: &'t Template, data: Option<&'t DataNode>, pages: &[Page]) -> Tree<'t> {
        let mut widgets = HashMap::<String, Vec<_>>::new();
        for (p, page) in pages.iter().enumerate().rev() {
            for (i, item) in page.items.iter().enumerate().rev() {
                if let Item::Widget(widget) = item {
                    widgets.entry(widget.som.clone()).or_default().push((p, i));
                }
            }
        }
        Tree { widgets, nodes: vec![], tpl, data, som: HashMap::new(), too_big: false }
    }

    /// Add one object under `parent`; `None` once the tree is full.
    fn push(&mut self, class: Class, c: &'t Common, parent: Option<usize>, shown: bool) -> Option<usize> {
        let id = self.nodes.len();
        if id >= MAX_NODES {
            self.too_big = true;
            return None;
        }
        if let Some(index) = parent {
            self.nodes.get_mut(index)?.kids.push(id);
        }
        let (left, top) = c.top_left(c.w.unwrap_or_default(), c.h.unwrap_or_default());
        self.nodes.push(TNode { class, source: c, parent, kids: vec![], tab: vec![], place: 0, at: (top, left), shown, stop: None });
        Some(id)
    }

    /// How many instances of `sf` under the container at `parent_som` the layout made, counted
    /// as it counts them (one for a subform that isn't shown, which it doesn't lay out).
    fn instances(&self, sf: &Subform, parent_som: &str, shown: bool) -> usize {
        if shown { subform_instances(self.tpl, self.data, sf, parent_som) } else { 1 }
    }

    /// Add `node` (each instance of a repeating subform) and everything in it, under `parent`
    /// whose SOM path is `parent_som`; `sib` is the node's SOM index there, as the layout counts.
    fn add(&mut self, node: &'t Node, parent: Option<usize>, parent_som: &str, sib: usize, shown: bool, depth: usize) {
        if depth > MAX_DEPTH || self.too_big {
            return;
        }
        let common = node.common();
        let visible = shown && common.presence == Presence::Visible;
        let (class, positioned, copies, children) = match node {
            Node::Draw(_) => {
                self.push(Class::Draw, common, parent, visible);
                return;
            }
            Node::Field(f) => {
                if let Some(container) = parent {
                    self.add_field(f, container, parent_som, sib, visible);
                }
                return;
            }
            Node::ExclGroup(group) => (Class::ExclGroup, group.layout == Layout::Positioned, 1, &[][..]),
            Node::Area(a) => (Class::Area, true, 1, &a.children[..]),
            Node::Subform(sf) => (Class::Subform, sf.layout == Layout::Positioned, self.instances(sf, parent_som, visible), &sf.children[..]),
        };
        for index in sib..sib.saturating_add(copies) {
            let Some(id) = self.push(class, common, parent, visible) else { break };
            let path = with_som(parent_som, common.name.as_deref(), index);
            for (child, ix) in numbered(children, |child| child.common().name.as_deref()) {
                self.add(child, Some(id), &path, ix, visible, depth + 1);
                if self.too_big {
                    return;
                }
            }
            if let Node::ExclGroup(group) = node {
                for (field, ix) in numbered(&group.fields, |f| f.common.name.as_deref()) {
                    self.add_field(field, id, &path, ix, visible);
                    if self.too_big {
                        return;
                    }
                }
            }
            self.order(id, positioned);
        }
    }

    /// Add field `f` and claim the widget the layout made for it, a stop unless it is protected.
    fn add_field(&mut self, f: &'t Field, parent: usize, parent_som: &str, sib: usize, shown: bool) {
        let common = &f.common;
        let visible = shown && common.presence == Presence::Visible;
        if let Some(id) = self.push(Class::Field, common, Some(parent), visible)
            && visible
        {
            let name = common.name.as_deref().unwrap_or("field");
            let address = with_som(parent_som, Some(name), sib);
            if let Some(widget) = self.widgets.get_mut(&address).and_then(Vec::pop)
                && f.access != Access::Protected
            {
                self.nodes[id].stop = Some(widget);
            }
        }
    }

    /// Put `id`'s children in the default Tab order: rows then columns in a positioned
    /// container, document order in a flowed one.
    fn order(&mut self, id: usize, positioned: bool) {
        let mut order = self.nodes[id].kids.clone();
        if positioned {
            order.sort_by(|&a, &b| {
                let (ya, xa) = self.nodes[a].at;
                let (yb, xb) = self.nodes[b].at;
                ya.total_cmp(&yb).then_with(|| xa.total_cmp(&xb))
            });
        }
        for (index, &child) in order.iter().enumerate() {
            self.nodes[child].place = index;
        }
        self.nodes[id].tab = order;
    }

    fn som_index(&mut self, id: usize) -> &SomIndex<'t> {
        let nodes = &self.nodes;
        self.som.entry(id).or_insert_with(|| {
            let mut lookup = SomIndex::default();
            let mut frames = vec![nodes[id].kids.iter()];
            while let Some(frame) = frames.last_mut() {
                let Some(&k) = frame.next() else {
                    frames.pop();
                    continue;
                };
                let node = &nodes[k];
                if let Some(name) = node.source.name.as_deref() {
                    lookup.by_name.entry(name).or_default().push(k);
                } else if node.class.is_container() {
                    frames.push(node.kids.iter());
                    continue;
                }
                lookup.by_class.entry(node.class).or_default().push(k);
            }
            lookup
        })
    }

    /// The child of `id` that one part of a SOM reference (`name[2]`, `#draw[0]`, `name`) names.
    fn pick(&mut self, id: usize, part: &str) -> Option<usize> {
        let (head, nth) =
            if let Some((head, tail)) = part.split_once('[') { (head, tail.strip_suffix(']')?.trim().parse::<usize>().ok()?) } else { (part, 0) };
        let index = self.som_index(id);
        let ids = if let Some(class) = head.strip_prefix('#') { index.by_class.get(&Class::named(class)?)? } else { index.by_name.get(head)? };
        ids.get(nth).copied()
    }

    fn resolve(&mut self, mut scope: usize, reference: &str) -> Option<usize> {
        let mut parts = reference.split('.').map(str::trim);
        let head = parts.next()?;
        if parts.clone().take(MAX_REF_PARTS).count() >= MAX_REF_PARTS {
            return None;
        }
        let anchor = loop {
            if let Some(anchor) = self.pick(scope, head) {
                break anchor;
            }
            scope = self.nodes[scope].parent?;
        };
        parts.try_fold(anchor, |parent, child| self.pick(parent, child))
    }

    /// Whether Tab passes over `id` whole, as if it weren't there: a container not shown.
    fn skipped(&self, id: usize) -> bool {
        self.nodes.get(id).is_some_and(|n| n.class.is_container() && !n.shown)
    }

    /// The first of `id`'s children from place `from` on, in the default order, that Tab
    /// doesn't pass over.
    fn kid_from(&self, id: usize, from: usize) -> Option<usize> {
        self.nodes.get(id)?.tab.get(from..)?.iter().copied().find(|k| !self.skipped(*k))
    }

    /// Where a link from `id` goes: nowhere when it names nothing or something Tab passes over.
    fn target(&mut self, id: usize, reference: &str) -> Option<usize> {
        self.resolve(id, reference).filter(|t| !self.skipped(*t))
    }

    /// Where Tab goes after `id` (after everything inside it, for a container): its `next`
    /// link, else its next sibling in the default order, else on after its parent.
    fn after(&mut self, mut id: usize) -> Option<usize> {
        for _ in 0..=MAX_DEPTH + 1 {
            let node = self.nodes.get(id)?;
            let (next, parent, place) = (node.source.traversal.next.as_deref(), node.parent, node.place);
            if let Some(t) = next.and_then(|r| self.target(id, r)) {
                return Some(t);
            }
            let p = parent?;
            if let Some(s) = self.kid_from(p, place.saturating_add(1)) {
                return Some(s);
            }
            id = p;
        }
        None
    }

    /// Follow Tab from `start` until the chain ends or comes back, adding the stops it reaches.
    fn chain(&mut self, start: usize, passed: &mut [bool], out: &mut Vec<(usize, usize)>) {
        let mut id = start;
        loop {
            if std::mem::replace(&mut passed[id], true) {
                break;
            }
            let node = &self.nodes[id];
            let entry = if node.class.is_container() && node.shown {
                node.source.traversal.first.as_deref().and_then(|path| self.target(id, path)).or_else(|| self.kid_from(id, 0))
            } else {
                out.extend(node.stop);
                None
            };
            let Some(next) = entry.or_else(|| self.after(id)) else { break };
            id = next;
        }
    }

    /// The stops in the default order: shown containers' children in their Tab order.
    fn default_stops(&self, root: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = vec![std::slice::from_ref(&root).iter()];
        while let Some(walk) = stack.last_mut() {
            let Some(&id) = walk.next() else {
                stack.pop();
                continue;
            };
            if let Some(node) = self.nodes.get(id) {
                if node.stop.is_some() {
                    out.push(id);
                }
                if node.shown && node.class.is_container() {
                    stack.push(node.tab.iter());
                }
            }
        }
        out
    }
}

/// Write each page's widgets in the template's Tab order. Widgets the order doesn't place
/// (protected fields, master pages, a header row repeated after a page break) keep their
/// places; so does everything when the form is too large to work out.
pub(crate) fn order_widgets(root: &Node, tpl: &Template, data: Option<&DataNode>, pages: &mut [Page]) {
    let mut tree = Tree::new(tpl, data, pages);
    tree.add(root, None, "", 0, true, 0);
    if tree.too_big || tree.nodes.is_empty() {
        return;
    }
    let mut passed = vec![false; tree.nodes.len()];
    let mut order: Vec<(usize, usize)> = Vec::new();
    tree.chain(0, &mut passed, &mut order);
    for s in tree.default_stops(0) {
        if !passed.get(s).copied().unwrap_or(true) {
            tree.chain(s, &mut passed, &mut order);
        }
    }
    let mut by_page = vec![Vec::new(); pages.len()];
    for (page, slot) in order {
        by_page[page].push(slot);
    }
    for (page, wanted) in pages.iter_mut().zip(by_page) {
        if wanted.is_sorted() {
            continue;
        }
        let mut slots = wanted.clone();
        slots.sort_unstable();
        // Move the widgets out once, retaining their original identities in the map.
        let mut picked: HashMap<_, _> = HashMap::with_capacity(slots.len());
        let mut items = std::mem::take(&mut page.items).into_iter().map(Some).collect::<Vec<_>>();
        for &slot in &slots {
            if let Some(widget) = items[slot].take() {
                picked.insert(slot, widget);
            }
        }
        for (slot, original) in slots.into_iter().zip(wanted) {
            items[slot] = picked.remove(&original);
        }
        page.items = items.into_iter().flatten().collect();
    }
}
