//! The form as scripts see it (XFA 3.3 part 6): the instance tree with values and presence, the
//! events a template declares, the presence overrides scripts make (kept in the PDF so they
//! survive undo and reopening), and laying the form out again after scripts changed it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, Object, PdfString};

use crate::data::{DataNode, data_path, parse_datasets};
use crate::model::{Access, Field, Node, Presence, Props, Script, SomIndices, Template};
use crate::{Report, XfaError};

/// Private key on the AcroForm: presence scripts set, by SOM path.
pub const OVERRIDES_KEY: &[u8] = b"PCXfaOverrides";

const MAX_DEPTH: usize = 64;
const MAX_EVENTS: usize = 20_000;
/// Most `/Fields` and `/Kids` entries [`fields_by_som`] looks at in all: fields already read, and
/// entries that are not references, included.
const MAX_FIELD_STEPS: usize = 1 << 20;
/// Most bytes of values and event text retained: each instance of a repeated subform holds its
/// own copy. The allowance is as large as the XFA packets can hold.
pub(crate) const MAX_LIVE_FORM_BYTES: usize = 64 << 20;
/// Most objects of the live form built (the scripting engine's snapshot holds as many):
/// nested repeating subforms multiply, so the walk stops here and says so.
pub const MAX_FORM_NODES: usize = 200_000;
const MAX_OVERRIDES: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Subform,
    Field,
    ExclGroup,
    Draw,
    Area,
}

/// One object of the live form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormNode {
    pub name: String,
    pub som: String,
    pub kind: Option<NodeKind>,
    pub value: String,
    pub numeric: bool,
    pub presence: String,
    pub access: String,
    pub repeatable: bool,
    pub occur_min: usize,
    pub occur_max: Option<usize>,
    pub index: usize,
    pub children: Vec<FormNode>,
    /// Fields: the display picture (see [`Field::display_picture`]), for `formattedValue`.
    pub display_picture: Option<String>,
    /// The object's attributes and property elements as the template gives them, for scripts to
    /// read: shared with the template and every other instance of the object, never copied.
    pub props: Arc<Props>,
}

/// A script the template runs for an event of one node instance.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptEvent {
    pub som: String,
    /// `initialize`, `calculate`, `validate`, `click`, `change`, `exit`, …
    pub activity: String,
    pub script: String,
    pub formcalc: bool,
    /// Validate scripts: the message shown when they fail.
    pub message: Option<String>,
}

/// The live form as [`form_tree`] builds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveForm {
    /// The root subform's instance tree.
    pub root: FormNode,
    /// Every scripted event, in document order.
    pub events: Vec<ScriptEvent>,
    /// A limit on nodes, events, or retained value and event bytes was reached.
    /// Over-budget values are omitted and over-budget events are not recorded.
    pub truncated: bool,
}

/// What scripts changed about the template's objects, by SOM path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    pub presence: BTreeMap<String, String>,
    pub access: BTreeMap<String, String>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.presence.is_empty() && self.access.is_empty()
    }
}

fn presence_name(p: Presence) -> &'static str {
    match p {
        Presence::Visible => "visible",
        Presence::Invisible => "invisible",
        Presence::Hidden => "hidden",
        Presence::Inactive => "inactive",
    }
}

fn access_name(a: Access) -> &'static str {
    match a {
        Access::Open => "open",
        Access::ReadOnly => "readOnly",
        Access::Protected => "protected",
        Access::NonInteractive => "nonInteractive",
    }
}

fn acroform(doc: &Document) -> Option<(Option<craft_pdf::cos::ObjRef>, Dict)> {
    let catalog = doc.get(doc.root()?);
    let reference = catalog.as_dict()?.get(b"AcroForm")?;
    let form = doc.resolve(reference);
    Some((reference.as_ref(), form.as_dict()?.clone()))
}

/// The overrides the document carries.
pub fn overrides(doc: &Document) -> Overrides {
    let retained = acroform(doc).and_then(|(_, form)| form.get(OVERRIDES_KEY).map(|v| doc.resolve(v)));
    let read = |key: &[u8]| {
        let values = retained.as_deref().and_then(Object::as_dict).and_then(|d| d.get(key)).map(|v| doc.resolve(v));
        values
            .as_deref()
            .and_then(Object::as_dict)
            .into_iter()
            .flat_map(|d| d.iter())
            .take(MAX_OVERRIDES)
            .filter_map(|(k, v)| Some((String::from_utf8_lossy(k).into_owned(), v.as_string()?.to_text())))
            .collect()
    };
    Overrides { presence: read(b"Presence"), access: read(b"Access") }
}

/// Store `ov` in the document (none: the key is removed).
pub fn set_overrides(doc: &mut Document, ov: &Overrides) -> Result<(), XfaError> {
    let Some((root, (id, mut form))) = doc.root().zip(acroform(doc)) else { return Ok(()) };
    let mut encoded = Dict::new();
    for (key, entries) in [(b"Access".as_slice(), &ov.access), (b"Presence", &ov.presence)] {
        if entries.is_empty() {
            continue;
        }
        let mut values = Dict::new();
        entries.iter().take(MAX_OVERRIDES).for_each(|(name, text)| values.set(name.as_bytes().to_vec(), Object::String(PdfString::text(text))));
        encoded.set(key.to_vec(), Object::Dict(values));
    }
    if encoded.is_empty() {
        form.remove(OVERRIDES_KEY);
    } else {
        form.set(OVERRIDES_KEY.to_vec(), Object::Dict(encoded));
    }
    if let Some(id) = id {
        doc.set(id, Object::Dict(form));
    } else {
        doc.update_dict(root, |d| d.set(b"AcroForm".to_vec(), Object::Dict(form)))?;
    }
    Ok(())
}

pub(crate) fn child_som(parent: &str, name: Option<&str>, index: usize) -> String {
    use std::fmt::Write;
    let Some(label) = name else { return parent.into() };
    let mut path = String::with_capacity(parent.len() + label.len() + 6);
    path.push_str(parent);
    if !parent.is_empty() {
        path.push('.');
    }
    let _ = write!(path, "{label}[{index}]");
    path
}

struct Walker<'a> {
    /// For data paths (areas are not data scopes).
    tpl: &'a Template,
    data: Option<&'a DataNode>,
    ov: &'a Overrides,
    events: Vec<ScriptEvent>,
    /// Remaining allowance for owned node values and event text.
    bytes_left: usize,
    /// Objects built so far.
    nodes: usize,
    truncated: bool,
}

impl Walker<'_> {
    /// Count one more object; false once the budget is spent.
    fn take(&mut self) -> bool {
        let available = self.nodes < MAX_FORM_NODES;
        self.truncated |= !available;
        self.nodes += usize::from(available);
        available
    }

    fn charge_bytes(&mut self, bytes: usize) -> bool {
        let available = self.bytes_left >= bytes;
        if available {
            self.bytes_left -= bytes;
        } else {
            self.truncated = true;
        }
        available
    }

    fn keep_value(&mut self, value: String) -> String {
        if self.charge_bytes(value.len()) { value } else { String::new() }
    }

    /// Record the scripts of the object at `som` as events, within the event count and shared byte allowance.
    fn push_events(&mut self, som: &str, scripts: &[Script], calculate: Option<&Script>, validate: Option<&Script>, message: Option<&str>) {
        if self.events.len() >= MAX_EVENTS {
            self.truncated = true;
            return;
        }
        let implicit = [calculate.map(|script| (script, "calculate", None)), validate.map(|script| (script, "validate", message))];
        let declared = scripts.iter().map(|s| (s, s.activity.as_str(), None));
        for (script, name, note) in declared.chain(implicit.into_iter().flatten()).filter(|(script, ..)| !script.text.trim().is_empty()) {
            let cost = [som.len(), script.text.len(), name.len(), note.map_or(0, str::len)].into_iter().fold(0usize, usize::saturating_add);
            if self.events.len() == MAX_EVENTS || !self.charge_bytes(cost) {
                self.truncated = true;
                break;
            }
            self.events.push(ScriptEvent {
                som: som.into(),
                activity: name.into(),
                script: script.text.clone(),
                formcalc: script.formcalc,
                message: note.map(String::from),
            });
        }
    }

    /// The presence of the object named `name` at `som`: a script's, or else the template's. An
    /// unnamed object shares its parent's SOM path, so a presence set there is not its own.
    fn presence(&self, name: Option<&str>, som: &str, p: Presence) -> String {
        name.and_then(|_| self.ov.presence.get(som)).cloned().unwrap_or_else(|| presence_name(p).to_string())
    }

    /// The access of the object at `som`: a script's, or else the template's `a`.
    fn access(&self, som: &str, a: Access) -> String {
        self.ov.access.get(som).cloned().unwrap_or_else(|| access_name(a).to_string())
    }

    /// The live node of field `f`, child `index` of `parent_som`, with its scripts recorded. In an
    /// exclusion group (`radio` is the group's selected value) its value is its on value when picked,
    /// else empty; elsewhere it is its data value (as saved, as scripts read it) or its template default.
    fn field(&mut self, f: &Field, parent_som: &str, index: usize, radio: Option<&str>) -> FormNode {
        let label = f.common.name.as_deref().unwrap_or("field");
        let som = child_som(parent_som, Some(label), index);
        let value = match radio {
            Some(selected) => f.items.first().filter(|on| on.as_str() == selected).cloned().unwrap_or_default(),
            None => Self::plain_field_value(self.tpl, self.data, f, &som),
        };
        let value = self.keep_value(value);
        self.push_events(&som, &f.scripts, f.calculate.as_ref(), f.validate.as_ref(), f.validate_message.as_deref());
        FormNode {
            name: label.into(),
            presence: self.presence(Some(label), &som, f.common.presence),
            access: self.access(&som, f.access),
            som,
            kind: Some(NodeKind::Field),
            value,
            numeric: f.numeric,
            occur_min: 1,
            occur_max: Some(1),
            index,
            display_picture: f.display_picture.clone(),
            props: Arc::clone(&f.common.props),
            ..Default::default()
        }
    }

    /// A value the data holds as scripts read it: a date the field's data picture writes in
    /// another form (`20261018`) is the ISO date (`2026-10-18`) another viewer gives scripts as
    /// `rawValue`. Other values, and dates that don't match the picture, are as they are.
    fn as_scripts_read(f: &Field, v: &str) -> String {
        crate::data::data_to_iso(v, crate::data::data_date_letters(f).as_deref())
    }

    /// What [`Self::field`] gives a field outside an exclusion group: its data value (as saved,
    /// as scripts read it) or its template default.
    fn plain_field_value(tpl: &Template, data: Option<&DataNode>, f: &Field, som: &str) -> String {
        if let Some(value) = data.and_then(|record| record.value_at(&data_path(tpl, som))).as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return f.saved_value(&Self::as_scripts_read(f, value));
        }
        f.value.plain().as_deref().map(str::trim).map(|value| f.saved_value(value)).unwrap_or_default()
    }

    fn subforms(&mut self, sf: &crate::model::Subform, parent: &str, depth: usize, first: usize, out: &mut Vec<FormNode>) {
        let common = &sf.common;
        for offset in 0..crate::layout::subform_instances(self.tpl, self.data, sf, parent) {
            if offset > 0 && !self.take() {
                break;
            }
            let index = first.saturating_add(offset);
            let name = common.name.as_deref();
            let som = child_som(parent, name, index);
            self.push_events(&som, &sf.scripts, None, None, None);
            let children = self.children(&sf.children, &som, depth + 1);
            out.push(FormNode {
                name: name.unwrap_or("#subform").into(),
                presence: self.presence(name, &som, common.presence),
                som,
                kind: Some(NodeKind::Subform),
                access: "open".into(),
                repeatable: sf.occur.max != Some(1),
                occur_min: sf.occur.min,
                occur_max: sf.occur.max,
                index,
                children,
                props: Arc::clone(&common.props),
                ..Default::default()
            });
        }
    }

    /// The live nodes of `nodes`, the children of `parent_som`, with their scripts recorded: one per
    /// instance of a repeating subform (what the data holds, else its initial count). Nothing past
    /// [`MAX_DEPTH`] is built, and building stops once the object budget is spent.
    fn children(&mut self, nodes: &[Node], parent_som: &str, depth: usize) -> Vec<FormNode> {
        let mut result = Vec::new();
        if depth > MAX_DEPTH {
            return result;
        }
        let siblings = SomIndices::of(nodes);
        for (position, node) in nodes.iter().enumerate() {
            if !self.take() {
                break;
            }
            let index = siblings.at(position);
            let common = node.common();
            let name = common.name.as_deref();
            let (kind, fallback) = match node {
                Node::Subform(sf) => {
                    self.subforms(sf, parent_som, depth, index, &mut result);
                    continue;
                }
                Node::Field(field) => {
                    result.push(self.field(field, parent_som, index, None));
                    continue;
                }
                Node::Area(_) => (NodeKind::Area, "#area"),
                Node::Draw(_) => (NodeKind::Draw, "draw"),
                Node::ExclGroup(_) => (NodeKind::ExclGroup, "group"),
            };
            let group = kind == NodeKind::ExclGroup;
            let som = child_som(parent_som, name.or(group.then_some(fallback)), index);
            let mut entry = FormNode {
                name: name.unwrap_or(fallback).to_owned(),
                kind: Some(kind),
                presence: self.presence(if group { Some(fallback) } else { name }, &som, common.presence),
                som,
                access: "open".into(),
                occur_min: 1,
                occur_max: Some(1),
                props: Arc::clone(&common.props),
                index,
                ..FormNode::default()
            };
            match node {
                Node::Area(area) => entry.children = self.children(&area.children, &entry.som, depth + 1),
                Node::Draw(draw) => entry.value = self.keep_value(draw.value.plain().unwrap_or_default()),
                Node::ExclGroup(group) => {
                    self.push_events(&entry.som, &group.scripts, None, None, None);
                    let selected = self.data.and_then(|d| d.text_at(&data_path(self.tpl, &entry.som))).unwrap_or_default();
                    let selected = selected.trim();
                    let indices = SomIndices::from_names(group.fields.iter().map(|field| field.common.name.as_deref()));
                    for (position, field) in group.fields.iter().enumerate() {
                        if !self.take() {
                            break;
                        }
                        entry.children.push(self.field(field, &entry.som, indices.at(position), Some(selected)));
                    }
                    entry.value = self.keep_value(selected.to_owned());
                }
                Node::Field(_) | Node::Subform(_) => continue,
            }
            result.push(entry);
        }
        result
    }
}

/// The live form: the root subform's instance tree (values from `data`, presence and access
/// from the template and `ov`) and every scripted event, in document order, within
/// [`MAX_FORM_NODES`] objects.
pub fn form_tree(tpl: &Template, data: Option<&DataNode>, ov: &Overrides) -> LiveForm {
    form_tree_paged(tpl, data, ov, &HashMap::new())
}

/// [`form_tree`] for a laid-out form whose page areas made `uses` pages each, by name
/// ([`page_area_uses`]): the master content of each of those pages is a node of its own
/// (`master[0]`, `master[1]`, …), as the layout names its fields, so a button repeated on every
/// page runs its click script as itself. A page area not in `uses` gets one node.
pub fn form_tree_paged(tpl: &Template, data: Option<&DataNode>, ov: &Overrides, uses: &HashMap<String, usize>) -> LiveForm {
    form_tree_with_byte_limit(tpl, data, ov, uses, MAX_LIVE_FORM_BYTES)
}

pub(crate) fn form_tree_with_byte_limit(
    tpl: &Template,
    data: Option<&DataNode>,
    ov: &Overrides,
    uses: &HashMap<String, usize>,
    bytes_left: usize,
) -> LiveForm {
    let mut walker = Walker { tpl, data, ov, events: Vec::new(), bytes_left, nodes: 0, truncated: false };
    let mut roots = Vec::new();
    if walker.take() {
        walker.subforms(&tpl.root, "", 0, 0, &mut roots);
    }
    let mut root = roots.pop().unwrap_or_default();
    if let Some(set) = &tpl.root.page_set {
        walker.add_masters(&mut root, &set.areas, uses);
    }
    LiveForm { root, events: walker.events, truncated: walker.truncated }
}

impl Walker<'_> {
    /// Master fields use the same indexed paths as page layout. Repeated names
    /// cannot uniquely identify a template, so expand only the unambiguous ones.
    fn add_masters(&mut self, root: &mut FormNode, areas: &[crate::model::PageArea], uses: &HashMap<String, usize>) {
        let mut copies = HashMap::new();
        for label in areas.iter().filter_map(|a| a.name.as_deref()) {
            if let Some(&count) = uses.get(label).filter(|&&v| v > 1) {
                copies.entry(label).and_modify(|n| *n = 1).or_insert(count.min(crate::layout::MAX_PAGES));
            }
        }
        for (position, area) in areas.iter().enumerate().filter(|(_, a)| !a.items.is_empty()) {
            let named = area.name.as_deref();
            let name = named.unwrap_or("#pageArea");
            let repeat = named.and_then(|n| copies.get(n)).copied().unwrap_or(1);
            for index in 0..repeat {
                if !self.take() {
                    return;
                }
                let som = child_som("", Some(name), if named.is_some() { index } else { position });
                let children = self.children(&area.items, &som, 1);
                if children.is_empty() {
                    break;
                }
                root.children.push(FormNode {
                    kind: Some(NodeKind::Area),
                    name: name.to_owned(),
                    index,
                    som,
                    children,
                    presence: presence_name(Presence::Visible).into(),
                    access: access_name(Access::Open).into(),
                    occur_min: 1,
                    occur_max: Some(1),
                    ..FormNode::default()
                });
            }
        }
    }
}

/// Does the template declare any script (an event, calculation or validation)? Forms without
/// one need no live form and run nothing.
fn scripts_matching(template: &Template, focus: bool) -> bool {
    let active = |s: &Script| !s.text.trim().is_empty();
    let field_matches = |f: &Field| {
        f.scripts.iter().any(|s| active(s) && (!focus || matches!(s.activity.as_str(), "enter" | "exit")))
            || !focus && f.calculate.iter().chain(&f.validate).any(active)
    };
    if !focus && template.root.scripts.iter().any(active) {
        return true;
    }
    let mut todo = vec![(template.root.children.as_slice(), 1)];
    if let Some(set) = &template.root.page_set {
        todo.extend(set.areas.iter().map(|area| (area.items.as_slice(), 1)));
    }
    while let Some((nodes, depth)) = todo.pop() {
        if depth > MAX_DEPTH {
            continue;
        }
        for node in nodes {
            match node {
                Node::Field(f) if field_matches(f) => return true,
                Node::ExclGroup(g) if (!focus && g.scripts.iter().any(active)) || g.fields.iter().any(field_matches) => return true,
                Node::Subform(sf) => {
                    if !focus && sf.scripts.iter().any(active) {
                        return true;
                    }
                    todo.push((&sf.children, depth + 1));
                }
                Node::Area(a) => todo.push((&a.children, depth + 1)),
                _ => {}
            }
        }
    }
    false
}

pub fn has_scripts(tpl: &Template) -> bool {
    scripts_matching(tpl, false)
}
pub fn has_focus_scripts(tpl: &Template) -> bool {
    scripts_matching(tpl, true)
}

/// Set the presence `ov` gives each of `nodes` (children of `parent_som`) and their descendants,
/// down to [`MAX_DEPTH`], and the access it gives a field outside an exclusion group. An unnamed
/// draw, area or subform shares its parent's SOM path, so it takes no override of its own.
pub(crate) fn apply_overrides_to(nodes: &mut [Node], parent_som: &str, ov: &Overrides, depth: usize) {
    if ov.is_empty() || depth > MAX_DEPTH {
        return;
    }
    let order = SomIndices::of(nodes);
    for (position, node) in nodes.iter_mut().enumerate() {
        let (properties, fallback) = match node {
            Node::Draw(draw) => (&mut draw.common, None),
            Node::Area(area) => (&mut area.common, None),
            Node::Subform(form) => (&mut form.common, None),
            Node::ExclGroup(group) => (&mut group.common, Some("group")),
            Node::Field(field) => (&mut field.common, Some("field")),
        };
        let label = properties.name.as_deref().or(fallback);
        let path = label.map(|name| child_som(parent_som, Some(name), order.at(position)));
        if let Some(value) = path.as_ref().and_then(|key| ov.presence.get(key)) {
            properties.presence = Presence::parse(Some(value));
        }
        let key = path.as_deref().unwrap_or(parent_som);
        let children = match node {
            Node::Subform(form) => &mut form.children,
            Node::Area(area) => &mut area.children,
            Node::Draw(_) => continue,
            Node::Field(field) => {
                if let Some(mode) = ov.access.get(key) {
                    field.access = crate::parse::parse_access(Some(mode)).unwrap_or(Access::Open);
                }
                continue;
            }
            Node::ExclGroup(group) => {
                if ov.presence.is_empty() {
                    continue;
                }
                let members = SomIndices::from_names(group.fields.iter().map(|f| f.common.name.as_deref()));
                for (i, member) in group.fields.iter_mut().enumerate() {
                    let name = member.common.name.as_deref().unwrap_or("field");
                    let path = child_som(key, Some(name), members.at(i));
                    if let Some(mode) = ov.presence.get(&path) {
                        member.common.presence = Presence::parse(Some(mode));
                    }
                }
                continue;
            }
        };
        apply_overrides_to(children, key, ov, depth + 1);
    }
}

/// The template with `ov` applied to its objects (instance 0 of each; scripts that hide one
/// instance of a repeating subform hide them all). Page-master content is left as it is: a page
/// area makes many pages, each with its own SOM path, so `ov` is applied to it page by page as
/// the pages are laid out ([`crate::layout::layout_with_overrides`]).
pub fn apply_overrides(tpl: &Template, ov: &Overrides) -> Template {
    let mut out = tpl.clone();
    if !ov.is_empty() {
        let mut root = Node::Subform(Box::new(out.root));
        apply_overrides_to(std::slice::from_mut(&mut root), "", ov, 0);
        out.root = match root {
            Node::Subform(root) => *root,
            _ => crate::model::Subform::default(),
        };
    }
    out
}

/// The generated fields of the AcroForm by SOM path: `som → (field name, is a radio group)`.
pub fn fields_by_som(doc: &Document) -> HashMap<String, String> {
    field_objects_by_som(doc).into_iter().map(|(som, (name, _))| (som, name)).collect()
}

/// Resolve each generated SOM path to its AcroForm name and exact field dictionary.
pub fn field_objects_by_som(doc: &Document) -> HashMap<String, (String, craft_pdf::cos::ObjRef)> {
    let mut result = HashMap::new();
    let Some((_, form)) = acroform(doc) else { return result };
    let Some(fields) = form.get(b"Fields") else { return result };
    let mut open = vec![(doc.resolve(fields), 0usize, String::new())];
    let mut seen = HashMap::<u32, usize>::new();
    let mut work = MAX_FIELD_STEPS;
    while !open.is_empty() && work > 0 && result.len() <= 100_000 {
        let depth = open.len() - 1;
        let Some((array, index, prefix)) = open.last_mut() else { break };
        let Some(object) = array.as_array().and_then(|a| a.get(*index)) else {
            open.pop();
            continue;
        };
        *index += 1;
        work -= 1;
        let Some(id) = object.as_ref() else { continue };
        if depth > MAX_DEPTH || seen.get(&id.num).is_some_and(|&old| old <= depth) {
            continue;
        }
        seen.insert(id.num, depth);
        let field = doc.get(id);
        let Some(dictionary) = field.as_dict() else { continue };
        let text = |key: &[u8]| doc.resolve(dictionary.get(key)?).as_string().map(PdfString::to_text);
        let label = text(b"T");
        let mut full = prefix.clone();
        if let Some(label) = label {
            if !full.is_empty() {
                full.push('.');
            }
            full.push_str(&label);
            if let Some(som) = text(crate::pdf::SOM_KEY) {
                result.insert(som, (full.clone(), id));
            }
        }
        if let Some(children) = dictionary.get(b"Kids") {
            open.push((doc.resolve(children), 0, full));
        }
    }
    result
}

/// What a reset gives the field or exclusion group at `som` in the data: its template default
/// as saved (a choice list's item value, not its shown text, as [`Field::saved_value`] gives
/// it), or nothing when it has none. A group's default is the on value of the first of its
/// buttons whose own default is that on value. `None` for an object a reset restores no value
/// of: not a field or group of the template, or a button, signature or picture field.
pub fn reset_default(tpl: &Template, som: &str) -> Option<String> {
    use crate::model::Ui;
    let value = match crate::data::template_object(tpl, som)? {
        Node::Field(f) if !matches!(f.ui, Ui::Button | Ui::Signature | Ui::ImageEdit) => {
            f.value.plain().map(|v| f.saved_value(v.trim())).unwrap_or_default()
        }
        Node::ExclGroup(g) => {
            let on = g
                .fields
                .iter()
                .filter_map(|f| Some((f.items.first()?.trim(), f.value.plain()?)))
                .find(|(on, value)| !on.is_empty() && *on == value.trim());
            on.map_or_else(String::new, |(on, _)| on.to_owned())
        }
        _ => return None,
    };
    Some(value)
}

/// How many pages the layout made from each named page area of `tpl`: the master content of the
/// n-th page from area `master` is `master[n-1]`. Each page the layout wrote names its area
/// ([`crate::AREA_KEY`]), so a page whose master fields are all hidden still counts; a file laid
/// out before pages were named shows it by its generated fields. Areas neither shows are left out
/// (one page's worth, to [`form_tree_paged`]).
pub fn page_area_uses(doc: &Document, tpl: &Template) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    let Some(masters) = &tpl.root.page_set else { return counts };
    let known = masters
        .areas
        .iter()
        .filter_map(|area| area.name.as_deref())
        .filter(|&name| Some(name) != tpl.root.common.name.as_deref())
        .collect::<std::collections::HashSet<_>>();
    if known.is_empty() {
        return counts;
    }
    let pages = doc.root().and_then(|id| doc.get(id).as_dict()?.get(b"Pages").map(|v| doc.resolve(v)));
    let list = pages.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"Kids")).map(|v| doc.resolve(v));
    for id in list.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref).take(crate::layout::MAX_PAGES) {
        let object = doc.get(id);
        let name = object.as_dict().and_then(|d| d.get(crate::AREA_KEY)).and_then(Object::as_string).map(PdfString::to_text);
        if let Some(name) = name.filter(|name| known.contains(name.as_str())) {
            *counts.entry(name).or_insert(0) += 1;
        }
    }
    for path in fields_by_som(doc).keys() {
        let part = path.split_once('.').map_or(path.as_str(), |(p, _)| p);
        let Some((name, num)) = part.strip_suffix(']').and_then(|s| s.split_once('[')) else { continue };
        if known.contains(name)
            && let Ok(index) = num.parse::<usize>()
        {
            let n = index.saturating_add(1).min(crate::layout::MAX_PAGES);
            let count = counts.entry(name.to_owned()).or_insert(n);
            *count = (*count).max(n);
        }
    }
    counts
}

/// Lay the form out again from its template, data and overrides, replacing the pages and the
/// generated fields (a script added a row or hid a subform).
pub fn rerender(doc: &mut Document, tpl: &Template) -> Result<Report, XfaError> {
    let root = doc.root().ok_or(XfaError::NotXfa)?;
    let packets = crate::read_packets(doc)?.ok_or(XfaError::NotXfa)?;
    let data = parse_datasets(&packets.xdp);
    let changes = overrides(doc);
    let altered = (!changes.is_empty()).then(|| apply_overrides(tpl, &changes));
    let form = crate::layout::layout_with_overrides(altered.as_ref().unwrap_or(tpl), data.as_ref(), &changes)?;
    if form.pages.is_empty() {
        return Err(XfaError::Malformed("the template laid out to no pages".into()));
    }
    let original = acroform(doc).and_then(|(_, dict)| dict.get(b"Fields").map(|entry| doc.resolve(entry)));
    let generated: std::collections::HashSet<_> = original
        .as_deref()
        .and_then(Object::as_array)
        .into_iter()
        .flatten()
        .filter_map(Object::as_ref)
        .filter(|&id| doc.get(id).as_dict().is_some_and(|dict| [crate::pdf::SOM_KEY, crate::pdf::NODE_KEY].iter().any(|key| dict.contains(key))))
        .collect();
    let written = crate::pdf::write_form(doc, &form)?;
    if !generated.is_empty()
        && let Some((target, mut dict)) = acroform(doc)
    {
        let current = dict.get(b"Fields").map(|v| doc.resolve(v));
        let keep = current
            .as_deref()
            .and_then(Object::as_array)
            .into_iter()
            .flatten()
            .filter(|value| value.as_ref().is_none_or(|id| !generated.contains(&id)))
            .cloned()
            .collect();
        dict.set(b"Fields".to_vec(), Object::Array(keep));
        if let Some(id) = target {
            doc.set(id, Object::Dict(dict));
        } else {
            doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(dict)))?;
        }
        for id in generated {
            discard_generated(doc, id);
        }
    }
    let mut warnings = form.warnings;
    warnings.extend(written.warnings);
    if written.usage_rights {
        warnings.push(crate::pdf::USAGE_RIGHTS_REMOVED.to_owned());
    }
    warnings.dedup();
    Ok(Report { pages: written.pages, fields: written.fields, warnings, template_bytes: packets.xdp.len() })
}

fn discard_generated(doc: &mut Document, id: craft_pdf::cos::ObjRef) {
    fn protected(dict: &Dict) -> bool {
        dict.contains(crate::pdf::NODE_KEY) || dict.name(b"FT") == Some(b"Sig")
    }
    fn free_appearance(doc: &mut Document, dict: &Dict) {
        let normal = dict.get(b"AP").and_then(|ap| doc.resolve(ap).as_dict()?.get(b"N")?.as_ref());
        if let Some(id) = normal.filter(|id| doc.is_edited(id.num)) {
            doc.free(id);
        }
    }
    let object = doc.get(id);
    let Some(dict) = object.as_dict().filter(|dict| !protected(dict)) else { return };
    let kids = dict.get(b"Kids").map(|v| doc.resolve(v));
    free_appearance(doc, dict);
    for child in kids.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref) {
        let object = doc.get(child);
        if let Some(dict) = object.as_dict() {
            if protected(dict) {
                continue;
            }
            free_appearance(doc, dict);
        }
        if doc.is_edited(child.num) {
            doc.free(child);
        }
    }
    if doc.is_edited(id.num) {
        doc.free(id);
    }
}

/// The parsed template of a document's XFA packets.
pub fn template_of(doc: &Document) -> Result<Template, XfaError> {
    let source = crate::read_packets(doc)?.ok_or(XfaError::NotXfa)?;
    crate::read_template(doc, &source.xdp).map(|(template, ..)| template)
}

/// Whether the template field at `som` is multiline text without a fixed height.
/// A change to its value can require a new layout, including new continuation pages.
pub fn field_grows_with_text(tpl: &Template, som: &str) -> bool {
    crate::data::template_field(tpl, som).is_some_and(Field::grows_with_text)
}

/// Is the field at `som` embedded in rich text (a floating field, XFA 3.3 p. 1222)? Its value
/// is shown in that text, so a new one needs the form laid out again. A page area's fields count
/// too, and so does any field bound to the same data as an embedded one.
pub fn field_is_embedded(tpl: &Template, som: &str) -> bool {
    !tpl.embedded_paths.is_empty() && path_is_embedded(tpl, &data_path(tpl, som))
}

/// The fields rich text embeds, by the SOM path the layout gives them (a repeating subform's
/// first instance), with their template defaults: what a reset gives a floating field that has
/// no widget of its own.
pub fn embedded_fields(tpl: &Template) -> Vec<(String, String)> {
    if tpl.embedded.is_empty() {
        return Vec::new();
    }
    crate::data::fields_with_ids(tpl)
        .into_iter()
        .filter_map(|(id, path, field)| tpl.embedded.contains(id).then(|| (path, field.value.plain().unwrap_or_default())))
        .collect()
}

/// Does `path` hold the data of a field embedded in rich text, in any instance of a repeating
/// subform? See [`field_is_embedded`].
pub fn path_is_embedded(tpl: &Template, path: &crate::DataPath) -> bool {
    !tpl.embedded_paths.is_empty() && tpl.embedded_paths.contains(&path.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>())
}

/// Give the field at `som` in `live`, and every other field bound to the same data node (a
/// field inside an area shares its node with one outside, since areas are left out of data
/// paths), the value [`form_tree`] would give it from `data` now, so a value change needs no
/// rebuild of the tree. The walk follows the data path only (through areas and unnamed
/// containers, which have no data segment), so it costs the depth, not the form. `None`: a
/// node bound there is not a plain field the tree can refresh alone (a radio button, an
/// exclusion group, an object the template doesn't have): rebuild the tree.
pub fn refresh_value(live: &mut FormNode, tpl: &Template, data: Option<&DataNode>, som: &str) -> Option<bool> {
    fn update(nodes: &mut [FormNode], path: &[(String, usize)], tpl: &Template, data: Option<&DataNode>, depth: usize) -> Option<bool> {
        let ((name, index), tail) = path.split_first()?;
        let mut changed = false;
        if depth > MAX_DEPTH {
            return Some(false);
        }
        for node in nodes {
            if node.kind == Some(NodeKind::Area) || node.kind == Some(NodeKind::Subform) && node.name.starts_with('#') {
                changed |= update(&mut node.children, path, tpl, data, depth + 1)?;
            } else if node.index == *index && node.name == *name {
                if !tail.is_empty() {
                    changed |= update(&mut node.children, tail, tpl, data, depth + 1)?;
                } else if node.kind == Some(NodeKind::Field) {
                    let field = crate::data::template_field(tpl, &node.som)?;
                    let next = Walker::plain_field_value(tpl, data, field, &node.som);
                    if next != node.value {
                        node.value = next;
                        changed = true;
                    }
                } else {
                    return None;
                }
            }
        }
        Some(changed)
    }
    crate::data::template_field(tpl, som)?;
    let path = data_path(tpl, som);
    let ((name, index), descend) = path.split_first()?;
    if name != &live.name || index != &live.index {
        return Some(false);
    }
    update(&mut live.children, descend, tpl, data, 0)
}

/// The data tree of a document's datasets packet.
pub fn data_of(doc: &Document) -> Option<DataNode> {
    crate::read_packets(doc).ok().flatten().and_then(|p| parse_datasets(&p.xdp))
}

#[cfg(test)]
mod master_tests {
    use super::*;

    #[test]
    fn repeated_master_and_its_child_each_consume_a_node() {
        let (tpl, _) = crate::parse::parse(
            r#"<template><subform><pageSet><pageArea name="header">
            <draw name="label"/></pageArea></pageSet></subform></template>"#,
        )
        .unwrap();
        let areas = &tpl.root.page_set.as_ref().unwrap().areas;
        let mut root = FormNode::default();
        let mut walker = Walker {
            tpl: &tpl,
            data: None,
            ov: &Overrides::default(),
            events: vec![],
            bytes_left: MAX_LIVE_FORM_BYTES,
            nodes: MAX_FORM_NODES - 3,
            truncated: false,
        };
        walker.add_masters(&mut root, areas, &HashMap::from([("header".into(), 2)]));
        assert!(walker.truncated);
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].children[0].som, "header[0].label[0]");
    }
}
