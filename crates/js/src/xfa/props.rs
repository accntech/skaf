//! Property objects for XFA scripts: `this.border.fill.color.value`, `this.ui.oneOfChild`,
//! `this.validate.nullTest`, `getElement`, `isPropertySpecified` and the rest.
//!
//! XFA 3.3 ch. 3, "Properties vs. Children" (p. 78): a property is always there for a script,
//! whether the template writes it or not; one the template leaves out reads as its default
//! ("Property Defaults", p. 598; ch. 17 gives each) where forms read it, else as an empty value
//! that compares as "" and never throws, and `isPropertySpecified` says which is which. The
//! defaults here are the ones the property reads of 367 public forms need; more are added as
//! forms need them. The template's properties come in shared ([`XfaProps`] behind an `Arc`, never copied
//! per script); a property object is a Proxy naming its node and its path from there
//! (`border#0/edge#1/color#0`), so defaults need no storage. What a script writes is kept in
//! the run's overlay ([`super::XHost::prop_writes`]) and read back by later reads in the same
//! run; it changes nothing on the form yet.

use std::collections::HashMap;

use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::JsProxy;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsString, JsValue, NativeFunction, js_string};

use super::host::host;
use super::nodes::node_object;
use super::{XHost, XfaKind};
use crate::host::text_line;
use crate::{arg, error, function, s, text};

/// One property element of a template object, as the template writes it: its tag, attributes,
/// text (elements that hold text, such as `picture`, `toolTip` or a `message`'s `text`) and its
/// own property elements.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XfaProp {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub text: Option<std::sync::Arc<str>>,
    pub children: Vec<XfaProp>,
}

/// A template object's own attributes and its property elements.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XfaProps {
    pub attrs: Vec<(String, String)>,
    pub elements: Vec<XfaProp>,
}

/// Deepest property path a script may name below an object (`ui > textEdit > border > edge >
/// color` is 5); deeper reads get an object that takes anything and holds nothing.
const MAX_PATH: usize = 8;
/// Most occurrences `getElement` reaches of a property the spec lets occur any number of times
/// (a `message`'s `text`), past those the template has.
const MAX_MULTI: usize = 64;
/// Most attributes a script may write to one property in a run (the spec's elements have at most
/// 20); past it more are left out and noted.
pub(crate) const MAX_WRITTEN_ATTRS: usize = 64;
/// Most properties one SOM expression resolves to (`row[*].border.edge[*]` over many rows):
/// past it the rest are left out.
const MAX_RESOLVED: usize = 4_096;
/// Most bytes of edges and corners copied in one run when a script reaches sides a border
/// doesn't list ([`XHost::instantiate`]): a field's whole border is under 2 KiB, so this is
/// thousands of fields' worth. Kept apart from the run's text budget, which is for what a
/// script writes.
pub(crate) const MAX_COPIED: usize = 8 << 20;

/// A node's members read from its properties: `mandatory`, the validation messages and the
/// colour shorthands, members of a field or draw that forms use in place of the property paths.
pub(crate) const NODE_MEMBERS: &[&str] =
    &["mandatory", "validationMessage", "formatMessage", "mandatoryMessage", "fillColor", "fontColor", "borderColor"];

// Choices for captions and items, each decided in one place:
// - which `<items>` a field's `items` reaches when it has a shown and a saved list:
//   [`FIELD_ITEMS_INDEX`];
// - `items.nodes` lists the entries as the template lists them ([`list_entries`]). The list
//   state `HNode::items` is the hook for Baya PDF's choice-list methods (`addItem`,
//   `clearItems`, from the Series 1 work, not on main yet), which will set it; nothing sets it
//   until then, so reads follow the template;
// - `caption.className` and `caption.value.oneOfChild.className`: the element's tag
//   ([`tag_of`]) and the value's content, `text` when the template gives none ([`schema`]);
// - `items` on a field with no `<items>`: an items object with no entries ([`list_count`]).
// Readers' results agree with each of these.

/// Which `<items>` element a field's `items` names when it has more than one (a shown and a
/// saved list): the first in the template, as a name in a SOM expression reaches the first of
/// its occurrences (XFA 3.3 p. 758 allows two).
pub(crate) const FIELD_ITEMS_INDEX: usize = 0;

/// The path of the property `name` a node reaches by name (`this.border`, `this.items`).
pub(crate) fn node_prop_path(name: &str) -> String {
    join("", name, if name == "items" { FIELD_ITEMS_INDEX } else { 0 })
}

/// The properties of an object scripts reach by name (`this.border`); `value` is the field's
/// value at the node, not its value element.
pub(crate) const NODE_PROPS: &[&str] = &[
    "border",
    "ui",
    "font",
    "margin",
    "para",
    "assist",
    "validate",
    "format",
    "occur",
    "break",
    "breakBefore",
    "breakAfter",
    "bind",
    "desc",
    "extras",
    "keep",
    "caption",
    "items",
    "calculate",
];

/// What the spec says of one property element that scripts lean on: the attributes forms read
/// with their defaults, its own properties with how often each may occur, its one-of properties
/// with the default one, and whether its text is its value. Only the defaults forms are known to
/// read are here; other unspecified attributes read as empty, and more are added as forms need
/// them.
struct Schema {
    attrs: &'static [(&'static str, &'static str)],
    props: &'static [(&'static str, usize)],
    one_of: &'static [&'static str],
    one_of_default: Option<&'static str>,
    content: bool,
}

const fn schema_of(attrs: &'static [(&'static str, &'static str)], props: &'static [(&'static str, usize)]) -> Schema {
    Schema { attrs, props, one_of: &[], one_of_default: None, content: false }
}

const TEXT_ONLY: Schema = Schema { content: true, ..schema_of(&[], &[]) };

impl Schema {
    /// Type alternatives are mutually exclusive. The default child is also a valid
    /// choice in the absence of an explicitly stored child.
    const fn choices(self, default: &'static str, tags: &'static [&'static str]) -> Self {
        Self { one_of: tags, one_of_default: Some(default), ..self }
    }
}

/// A colour property only: edges, corners and the fill types.
const COLOR: &[(&str, usize)] = &[("color", 1)];
/// `presence`, where an element has it (default `visible`).
const PRESENCE: &[(&str, &str)] = &[("presence", "visible")];

/// The schema of the element `tag` (XFA 3.3 ch. 17, page cited at each).
fn schema(tag: &str) -> Option<Schema> {
    Some(match tag {
        // p. 629
        "border" => schema_of(PRESENCE, &[("corner", 4), ("edge", 4), ("fill", 1), ("margin", 1)]),
        // p. 687 (and "The default edge color is black"): an edge past those listed is a
        // default one of its own, so all its attributes have their defaults here.
        "edge" => schema_of(&[("cap", "square"), ("presence", "visible"), ("stroke", "solid"), ("thickness", "0.5pt")], COLOR),
        // p. 663 ("The default color for a corner [is] black")
        "corner" => schema_of(
            &[("inverted", "0"), ("join", "square"), ("presence", "visible"), ("radius", "0in"), ("stroke", "solid"), ("thickness", "0.5pt")],
            COLOR,
        ),
        // p. 734: without a fill-type child "the type defaults to solid".
        "fill" => schema_of(PRESENCE, COLOR).choices("solid", &["linear", "pattern", "radial", "solid", "stipple"]),
        // p. 655; the default value depends on where the colour is, see `default_attr`.
        "color" => schema_of(&[("value", "0,0,0")], &[]),
        // p. 770, p. 820, p. 806, p. 839
        "linear" => schema_of(&[("type", "toRight")], COLOR),
        "radial" => schema_of(&[("type", "toEdge")], COLOR),
        "pattern" => schema_of(&[("type", "crossHatch")], COLOR),
        "stipple" => schema_of(&[], COLOR),
        // pp. 741-744: typeface "The default is Courier".
        "font" => schema_of(&[("size", "10pt"), ("typeface", "Courier"), ("weight", "normal")], &[("fill", 1)]),
        // p. 800
        "para" => schema_of(&[("hAlign", "left"), ("vAlign", "top")], &[]),
        // p. 776
        "margin" => schema_of(&[("bottomInset", "0in"), ("leftInset", "0in"), ("rightInset", "0in"), ("topInset", "0in")], &[]),
        // p. 877. Without a widget "the application default applies" (p. 186's example): a
        // text edit, as the layout draws such a field.
        "ui" => schema_of(&[], &[("picture", 1)]).choices(
            "textEdit",
            &[
                "barcode",
                "button",
                "checkButton",
                "choiceList",
                "dateTimeEdit",
                "defaultUi",
                "imageEdit",
                "numericEdit",
                "passwordEdit",
                "signature",
                "textEdit",
            ],
        ),
        // The widgets' own border and margin: p. 650, 652, 669, 753, 784, 804, 832, 865.
        "checkButton" | "choiceList" | "imageEdit" | "passwordEdit" | "signature" => schema_of(&[], &[("border", 1), ("margin", 1)]),
        // The edit widgets also have a comb (p. 669, 784, 865).
        "dateTimeEdit" | "numericEdit" | "textEdit" => schema_of(&[], &[("border", 1), ("comb", 1), ("margin", 1)]),
        // p. 657: numberOfCells "The default for this attribute is 0."
        "comb" => schema_of(&[("numberOfCells", "0")], &[]),
        // p. 880 (the defaults are spelled out on p. 881)
        "validate" => schema_of(
            &[("formatTest", "warning"), ("nullTest", "disabled"), ("scriptTest", "error")],
            &[("message", 1), ("picture", 1), ("script", 1)],
        ),
        // pp. 641-642; override depends on whether there is a `<calculate>`, see `default_attr`.
        "calculate" => schema_of(&[], &[("extras", 1), ("message", 1), ("script", 1)]),
        // p. 782: any number of texts.
        "message" => schema_of(&[], &[("text", MAX_MULTI)]),
        // p. 863, p. 808, p. 872, p. 837, p. 827
        "text" | "picture" | "toolTip" | "speak" | "script" => TEXT_ONLY,
        // A value's content elements and a list's entries hold their value as text (p. 882,
        // p. 758); a rich text's is its words.
        "integer" | "decimal" | "float" | "date" | "time" | "dateTime" | "boolean" | "exData" => TEXT_ONLY,
        // p. 643: a label, its own value, font, para and margin.
        "caption" => {
            schema_of(&[("placement", "left"), ("presence", "visible"), ("reserve", "-1")], &[("font", 1), ("margin", 1), ("para", 1), ("value", 1)])
        }
        // p. 758: its entries are children, listed by `nodes`.
        "items" => schema_of(&[("presence", "visible"), ("save", "0")], &[]),
        // p. 786
        "occur" => schema_of(&[("initial", "1"), ("max", "1"), ("min", "1")], &[]),
        // p. 632
        "break" => schema_of(&[("after", "auto"), ("before", "auto")], &[]),
        // p. 623
        "bind" => schema_of(&[("match", "once"), ("ref", "")], &[("picture", 1)]),
        // pp. 762-763; intact depends on the container, see `default_attr`.
        "keep" => schema_of(&[("next", "none"), ("previous", "none")], &[]),
        // p. 609
        "assist" => schema_of(&[], &[("speak", 1), ("toolTip", 1)]),
        // p. 745
        "format" => schema_of(&[], &[("picture", 1)]),
        // p. 882: the content is one of these; a field's holds text unless it says otherwise.
        "value" => schema_of(&[], &[]).choices(
            "text",
            &["arc", "boolean", "date", "dateTime", "decimal", "exData", "float", "image", "integer", "line", "rectangle", "text", "time"],
        ),
        _ => return None,
    })
}

/// The steps of a property path (`border#0/edge#1`), as (tag, occurrence); none for the node.
fn steps(path: &str) -> impl DoubleEndedIterator<Item = (&str, usize)> {
    path.split('/').filter_map(|p| p.rsplit_once('#')).map(|(tag, index)| (tag, index.parse().unwrap_or(0)))
}

/// `path` with the step `tag#index` added.
fn join(path: &str, tag: &str, index: usize) -> String {
    if path.is_empty() { format!("{tag}#{index}") } else { format!("{path}/{tag}#{index}") }
}

/// The tag of the property `path` names, empty for the node itself.
fn tag_of(path: &str) -> &str {
    steps(path).next_back().map_or("", |(t, _)| t)
}

/// Whether `tag` under an element tagged `parent` is one of a border's four sides: an edge or
/// a corner (a border has four of each, XFA 3.3 p. 629, and so has a rectangle, p. 818).
fn is_side(parent: &str, tag: &str) -> bool {
    matches!(tag, "edge" | "corner") && matches!(parent, "border" | "rectangle")
}

/// Whether a script made anything at `path` or under it in this run.
fn made(h: &XHost, node: usize, path: &str) -> bool {
    h.prop_writes
        .get(&node)
        .is_some_and(|writes| writes.contains_key(path) || writes.keys().any(|key| key.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'))))
}

/// The element a read of `path` reads: `path` itself, except that an edge or corner the border
/// doesn't list, and no script has made, reads as the one drawn on that side
/// ([`drawn_index`]), what the template and this run's writes say of that one included, so a
/// read shows what is drawn without copying anything. `None` past a border's fourth edge or
/// corner, however many the template lists: a border has four sides, and the layout draws the
/// first four.
fn read_path(h: &XHost, node: usize, path: &str) -> Option<String> {
    use std::fmt::Write;
    let mut template = h.nodes.get(node).map_or(&[][..], |n| n.props.elements.as_slice());
    let mut raw = String::new();
    let mut resolved = String::new();
    let mut parent = "";
    for (tag, requested) in steps(path) {
        if !raw.is_empty() {
            raw.push('/');
            resolved.push('/');
        }
        let _ = write!(raw, "{tag}#{requested}");
        let mut effective = requested;
        if is_side(parent, tag) {
            if requested >= 4 {
                return None;
            }
            let listed = template.iter().filter(|p| p.tag == tag).count();
            if requested >= listed
                && let Some(index) = drawn_index(listed, requested)
                && !made(h, node, &raw)
            {
                effective = index;
            }
        }
        let _ = write!(resolved, "{tag}#{effective}");
        template = template.iter().filter(|p| p.tag == tag).nth(effective).map_or(&[], |p| p.children.as_slice());
        parent = tag;
    }
    Some(resolved)
}

/// The template's element at exactly `path` under node `node`, when the template has it.
fn template_prop_at<'a>(h: &'a XHost, node: usize, path: &str) -> Option<&'a XfaProp> {
    let mut path = steps(path);
    let (tag, index) = path.next()?;
    let root = h.nodes.get(node)?.props.elements.iter().filter(|n| n.tag == tag).nth(index)?;
    path.try_fold(root, |parent, (tag, index)| parent.children.iter().filter(|c| c.tag == tag).nth(index))
}

/// The template's element a read of `path` reads ([`read_path`]), when the template has it.
fn template_prop<'a>(h: &'a XHost, node: usize, path: &str) -> Option<&'a XfaProp> {
    template_prop_at(h, node, &read_path(h, node, path)?)
}

/// What a script wrote in this run to the property a read of `path` reads ([`read_path`]).
fn written<'a>(h: &'a XHost, node: usize, path: &str) -> Option<&'a PropWrite> {
    h.prop_writes.get(&node)?.get(&read_path(h, node, path)?)
}

fn template_parts<'a>(h: &'a XHost, node: usize, path: &str) -> (&'a [XfaProp], &'a [(String, String)]) {
    if path.is_empty() {
        if let Some(root) = h.nodes.get(node) {
            return (&root.props.elements, &root.props.attrs);
        }
    } else if let Some(child) = template_prop(h, node, path) {
        return (&child.children, &child.attrs);
    }
    (&[], &[])
}

/// The template's elements directly under `path` (the node's own when `path` is empty).
fn template_children<'a>(h: &'a XHost, node: usize, path: &str) -> &'a [XfaProp] {
    template_parts(h, node, path).0
}

/// The template's elements directly under `path` that a script reaches: a border's edges and
/// corners past the fourth are left out ([`read_path`]).
fn reachable_children<'a>(h: &'a XHost, node: usize, path: &'a str) -> impl Iterator<Item = (String, &'a XfaProp)> + 'a {
    let tag = tag_of(path);
    let mut counts = HashMap::new();
    template_children(h, node, path).iter().filter_map(move |child| {
        let index = counts.entry(&child.tag).or_insert(0);
        let current = *index;
        *index += 1;
        (!is_side(tag, &child.tag) || current < 4).then(|| (join(path, &child.tag, current), child))
    })
}

/// The template's attributes at `path` (the node's own when `path` is empty).
fn template_attrs<'a>(h: &'a XHost, node: usize, path: &str) -> &'a [(String, String)] {
    template_parts(h, node, path).1
}

/// The default of attribute `name` of the property at `path`. A colour's depends on where it
/// is: a border's fill is white ("If a fill element is provided but it has no child color
/// element the color defaults to white", p. 734), a font's fill black (text "is drawn with a
/// solid black fill", p. 734), edges and corners black (p. 687, p. 663). A `keep`'s `intact` depends
/// on its container (p. 762): `contentArea` for a draw and for a subform laid out positioned
/// (its default layout, p. 841, p. 845) or as a row, `none` for a field and a flowing or table subform.
fn default_attr(h: &XHost, node: usize, path: &str, name: &str) -> Option<&'static str> {
    let mut ancestry = steps(path).map(|(tag, _)| tag);
    let first = ancestry.next()?;
    let second = ancestry.next();
    if second.is_none() {
        match (first, name) {
            ("border", "presence") if template_prop(h, node, path).is_none() => return Some("hidden"),
            ("calculate", "override") => return Some(if template_prop(h, node, path).is_none() { "disabled" } else { "error" }),
            ("keep", "intact") => {
                let container = h.nodes.get(node)?;
                let flows = container
                    .props
                    .attrs
                    .iter()
                    .find(|(k, _)| k == "layout")
                    .is_some_and(|(_, v)| !matches!(v.as_str(), "position" | "row" | "rl-row"));
                return Some(match container.kind {
                    XfaKind::Draw => "contentArea",
                    XfaKind::Subform if !flows => "contentArea",
                    _ => "none",
                });
            }
            _ => {}
        }
    }
    let mut last = [None, None, Some(first)];
    for tag in second.into_iter().chain(ancestry) {
        last.rotate_left(1);
        last[2] = Some(tag);
    }
    if let ([Some(parent), Some("fill"), Some("color")], "value") = (last, name)
        && parent != "font"
    {
        return Some("255,255,255");
    }
    schema(last[2]?)?.attrs.iter().find_map(|&(key, value)| (key == name).then_some(value))
}

/// What a script wrote to one property in this run.
#[derive(Default)]
pub(crate) struct PropWrite {
    attrs: Vec<(String, String)>,
    text: Option<String>,
}

/// The attribute `name` of the property at `path`, if anything gives it: this run's write, the
/// template, the spec's default.
fn attr(h: &XHost, node: usize, path: &str, name: &str) -> Option<String> {
    let find = |attrs: &[(String, String)]| attrs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());
    written(h, node, path)
        .and_then(|w| find(&w.attrs))
        .or_else(|| find(template_attrs(h, node, path)))
        .or_else(|| default_attr(h, node, path, name).map(str::to_owned))
}

/// The text of the property at `path`: this run's write, else the template's, else empty.
fn content(h: &XHost, node: usize, path: &str) -> String {
    written(h, node, path)
        .and_then(|w| w.text.clone())
        .or_else(|| list_entry(h, node, path))
        .or_else(|| template_prop(h, node, path)?.text.as_deref().map(str::to_owned))
        .unwrap_or_default()
}

/// One `<items>` list's entries, each its tag and its text, as a script's list methods will
/// leave them (see `HNode::items`, which nothing sets yet).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ItemList {
    pub(crate) entries: Vec<(String, String)>,
}

/// The entries of the field's `<items>` number `list` (the first is the one the list shows),
/// from the list state (`HNode::items`, which nothing sets yet), else as the template lists
/// them.
pub(crate) fn list_entries(h: &XHost, node: usize, list: usize) -> Vec<(String, String)> {
    let Some(field) = h.nodes.get(node) else { return Vec::new() };
    match &field.items {
        Some(state) => state.get(list).map(|l| l.entries.clone()).unwrap_or_default(),
        None => field
            .props
            .elements
            .iter()
            .filter(|p| p.tag == "items")
            .nth(list)
            .into_iter()
            .flat_map(|p| &p.children)
            .map(|entry| (entry.tag.clone(), entry.text.as_deref().unwrap_or_default().to_string()))
            .collect(),
    }
}

/// How many `<items>` lists the field has: the list state's, else the template's.
fn list_count(h: &XHost, node: usize) -> usize {
    let Some(entry) = h.nodes.get(node) else { return 0 };
    entry.items.as_ref().map_or_else(|| entry.props.elements.iter().filter(|c| c.tag == "items").count(), Vec::len)
}

/// The text of the list entry at `path` (`items#0/text#2`) when there is a list state; `None`
/// for any other path, or while the lists are as the template lists them.
fn list_entry(h: &XHost, node: usize, path: &str) -> Option<String> {
    let lists = h.nodes.get(node)?.items.as_ref()?;
    let mut path = steps(path);
    let (Some(("items", list)), Some((tag, nth)), None) = (path.next(), path.next(), path.next()) else { return None };
    lists.get(list)?.entries.iter().filter(|(kind, _)| kind == tag).nth(nth).map(|(_, value)| value.clone())
}

/// The paths of the entries of the list at `path` (`items#1`), as [`list_entries`] gives them.
fn list_paths(h: &XHost, node: usize, path: &str) -> Option<Vec<String>> {
    let mut parts = steps(path);
    let (Some(("items", list)), None) = (parts.next(), parts.next()) else {
        return None;
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    Some(
        list_entries(h, node, list)
            .into_iter()
            .map(|(tag, _)| {
                let n = seen.entry(tag.clone()).or_insert(0);
                let at = *n;
                *n = n.saturating_add(1);
                join(path, &tag, at)
            })
            .collect(),
    )
}

/// Whether `name` is a property of the element `tag` scripts reach: one the spec gives it, or
/// one the template writes. The node itself (`tag` empty) has [`NODE_PROPS`].
fn is_child_prop(h: &XHost, node: usize, path: &str, name: &str) -> bool {
    if template_children(h, node, path).iter().any(|p| p.tag == name) {
        return true;
    }
    if path.is_empty() {
        return NODE_PROPS.contains(&name);
    }
    let Some(rule) = schema(tag_of(path)) else { return false };
    rule.props.iter().any(|(tag, _)| *tag == name) || (rule.one_of.contains(&name) && one_of_child(h, node, path) == Some(name))
}

/// Whether `name` is an attribute of the property at `path`.
fn is_attr(h: &XHost, node: usize, path: &str, name: &str) -> bool {
    attr(h, node, path, name).is_some() || matches!(name, "id" | "use" | "usehref")
}

/// The value a property object stands for in comparisons and text: its text when it holds text
/// (`picture`, `toolTip`), else its `value` attribute (`color`), else empty.
fn content_property(path: &str) -> bool {
    schema(tag_of(path)).is_some_and(|rule| rule.content)
}
fn value_of(h: &XHost, node: usize, path: &str) -> String {
    if content_property(path) { content(h, node, path) } else { attr(h, node, path, "value").unwrap_or_default() }
}

/// Where a property's `rawValue` is: its own text (an element that holds text), the text of
/// the first element under it that holds text (a `desc`'s first `text`), or else its `value`
/// attribute (a `color`).
fn raw_source<'p>(h: &XHost, node: usize, path: &'p str) -> (std::borrow::Cow<'p, str>, Option<&'static str>) {
    if content_property(path) {
        return (path.into(), None);
    }
    let kids = template_children(h, node, path);
    if let Some((index, child)) = kids.iter().enumerate().find(|(_, kid)| kid.text.is_some()) {
        let count = kids[..index].iter().filter(|other| other.tag == child.tag).count();
        (join(path, &child.tag, count).into(), None)
    } else {
        (path.into(), Some("value"))
    }
}

/// `rawValue` of a property: read from where [`raw_source`] says, as a script last set it or as
/// the template gives it.
fn raw_value(h: &XHost, node: usize, path: &str) -> String {
    let (source, key) = raw_source(h, node, path);
    key.map_or_else(|| content(h, node, &source), |attr_name| attr(h, node, &source, attr_name).unwrap_or_default())
}

/// Whether `name` is one of the element's one-of properties but not the one it has (a value's
/// `exData` when it holds text).
fn is_other_one_of(h: &XHost, node: usize, path: &str, name: &str) -> bool {
    schema(tag_of(path)).is_some_and(|s| s.one_of.contains(&name)) && one_of_child(h, node, path) != Some(name)
}

/// The one-of child of the property at `path` (a `ui`'s widget, a `fill`'s type): the one the
/// template gives, else the spec's default; `None` when the element has no one-of properties.
fn one_of_child<'a>(h: &'a XHost, node: usize, path: &str) -> Option<&'a str> {
    let rule = schema(tag_of(path))?;
    if rule.one_of.is_empty() {
        return None;
    }
    template_children(h, node, path).iter().map(|p| p.tag.as_str()).find(|tag| rule.one_of.contains(tag)).or(rule.one_of_default)
}

/// `isPropertySpecified(name)`: the template writes the attribute or property `name` here, or
/// this run's script set it.
fn specified(h: &XHost, node: usize, path: &str, name: &str) -> bool {
    if let Some(local) = written(h, node, path)
        && local.attrs.iter().any(|(attr, _)| attr == name)
    {
        return true;
    }
    if template_attrs(h, node, path).iter().any(|(attr, _)| attr == name) || template_children(h, node, path).iter().any(|child| child.tag == name) {
        return true;
    }
    h.prop_writes.get(&node).is_some_and(|paths| {
        paths.keys().any(|descendant| {
            let relative =
                if path.is_empty() { Some(descendant.as_str()) } else { descendant.strip_prefix(path).and_then(|tail| tail.strip_prefix('/')) };
            relative.and_then(|relative| relative.strip_prefix(name)).is_some_and(|tail| tail.starts_with('#'))
        })
    })
}

/// How many of the property `name` `getElement` may reach under `path`: what the template has,
/// or as many as the spec lets occur.
fn occurrences(h: &XHost, node: usize, path: &str, name: &str) -> usize {
    // A field's lists: the list state's, else the template's.
    let given = if path.is_empty() && name == "items" {
        list_count(h, node)
    } else {
        let count = template_children(h, node, path).iter().filter(|child| child.tag == name).count();
        if is_side(tag_of(path), name) { count.min(4) } else { count }
    };
    let permitted = if path.is_empty() {
        usize::from(NODE_PROPS.contains(&name))
    } else if let Some(definition) = schema(tag_of(path)) {
        definition
            .props
            .iter()
            .find_map(|(kind, limit)| (*kind == name).then_some(*limit))
            .unwrap_or_else(|| usize::from(definition.one_of.contains(&name) && one_of_child(h, node, path) == Some(name)))
    } else {
        0
    };
    given.max(permitted)
}

/// The path of the element under `path` whose `name` attribute is `name` (a `desc`'s or
/// `message`'s named `text`, an `extras`' named value): the template's, else one a script named
/// so in this run.
fn named_child(h: &XHost, node: usize, path: &str, name: &str) -> Option<String> {
    let mut ordinals = HashMap::new();
    let template = template_children(h, node, path).iter().find_map(|child| {
        let ordinal = ordinals.entry(child.tag.as_str()).or_insert(0usize);
        let address = join(path, &child.tag, *ordinal);
        *ordinal += 1;
        let mut attrs = written(h, node, &address).into_iter().flat_map(|record| &record.attrs).chain(&child.attrs);
        attrs.find(|(key, _)| key == "name").and_then(|(_, current)| (current == name).then_some(address))
    });
    template.or_else(|| {
        let updates = h.prop_writes.get(&node)?;
        updates
            .iter()
            .filter_map(|(address, update)| {
                let parent = address.rsplit_once('/').map_or("", |(up, _)| up);
                (parent == path && update.attrs.iter().any(|(k, v)| k == "name" && v == name) && template_prop(h, node, address).is_none())
                    .then_some(address)
            })
            .min()
            .cloned()
    })
}

/// Whether anything under `path` has a `name` attribute, in the template or as a script set it:
/// only then is a key looked up as a child's name.
fn has_named_children(h: &XHost, node: usize, path: &str) -> bool {
    let mut attributes = template_children(h, node, path).iter().map(|p| &p.attrs).chain(
        h.prop_writes
            .get(&node)
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.rsplit_once('/').map_or("", |(parent, _)| parent) == path)
            .map(|(_, write)| &write.attrs),
    );
    attributes.any(|attrs| attrs.iter().any(|(name, _)| name == "name"))
}

/// The SOM expression of the property at `path` of the node at `som`
/// (`form1[0].f[0].border[0].edge[1]`).
fn som_of(som: &str, path: &str) -> String {
    use std::fmt::Write;
    let mut out = som.to_owned();
    for (tag, index) in steps(path) {
        let _ = write!(out, ".{tag}[{index}]");
    }
    out
}

/// The properties a relative SOM expression names from the property at `path`: steps
/// separated by dots, each a name (a child of that name, else the property of that class),
/// `#class`, with `[n]` or `[*]`; [`MAX_PATH`] steps at most.
fn resolve(h: &XHost, node: usize, path: &str, expr: &str) -> Vec<String> {
    let mut current = vec![path.to_owned()];
    let mut next = Vec::new();
    for part in expr.split('.').map(str::trim).filter(|s| !s.is_empty()).take(MAX_PATH) {
        let (name, subscript) = part.split_once('[').map_or((part, "0"), |(name, index)| (name, index.trim_end_matches(']').trim()));
        let all = subscript == "*";
        let index = if all {
            0
        } else {
            let Ok(i) = subscript.parse::<usize>() else {
                return Vec::new();
            };
            i
        };
        next.clear();
        for path in &current {
            if steps(path).count() >= MAX_PATH {
                continue;
            }
            let room = MAX_RESOLVED - next.len();
            let mut found = 0;
            let mut accept = |item: String| {
                if (all || found == index) && next.len() < MAX_RESOLVED {
                    next.push(item);
                }
                found += 1;
            };
            let class = name.strip_prefix('#');
            let mut matched = false;
            if class.is_none() && name != "oneOfChild" {
                for (child, props) in reachable_children(h, node, path) {
                    if name == "*" || props.attrs.iter().find(|(key, _)| key == "name").is_some_and(|(_, v)| v == name) {
                        matched = true;
                        accept(child);
                    }
                }
            }
            if !matched {
                if matches!(name, "oneOfChild" | "*") {
                    if let Some(tag) = one_of_child(h, node, path) {
                        accept(join(path, tag, 0));
                    }
                } else {
                    let tag = class.unwrap_or(name);
                    let count = if all && path.is_empty() && tag == "items" {
                        list_count(h, node)
                    } else if all {
                        let count = template_children(h, node, path).iter().filter(|p| p.tag == tag).count();
                        if is_side(tag_of(path), tag) { count.min(4) } else { count }
                    } else {
                        occurrences(h, node, path, tag)
                    }
                    .min(MAX_MULTI);
                    if all {
                        next.extend((0..count.min(room)).map(|i| join(path, tag, i)));
                    } else if index < count {
                        next.push(join(path, tag, index));
                    }
                }
            }
            if next.len() == MAX_RESOLVED {
                break;
            }
        }
        std::mem::swap(&mut current, &mut next);
        if current.is_empty() {
            break;
        }
    }
    current
}

/// A SOM expression from node `from` that runs into an object's properties
/// (`resolveNode("ui.#textEdit")`, `xfa.resolveNode("form1.page.f.border.edge[1]")`): the
/// objects the longest leading part names (each instance of `row[*]`), and the properties the
/// rest names from each, as (node, path). A child named as the property comes first, for each
/// object on its own: where one has such a child, what the rest names from it is listed in
/// place, as (child, "") (`row[*].border` with a field `border` in one row and only the property
/// in another). Empty when no part of it names a property, or the expression has more than
/// [`super::model::MAX_DEPTH`] steps.
pub(crate) fn resolve_into_props(h: &XHost, from: usize, expr: &str) -> Vec<(usize, String)> {
    let expression = expr.trim();
    if expression.bytes().filter(|&b| b == b'.').take(super::model::MAX_DEPTH).count() >= super::model::MAX_DEPTH {
        return Vec::new();
    }
    let boundaries = expression.rmatch_indices('.').map(|(i, _)| i + 1).chain(std::iter::once(0));
    for start in boundaries {
        let suffix = &expression[start..];
        let segment = suffix.split('.').next().unwrap_or_default().trim();
        let selector = segment.split('[').next().unwrap_or_default();
        let key = selector.strip_prefix('#').unwrap_or(selector);
        if key != "value" && !NODE_PROPS.contains(&key) {
            continue;
        }
        let anchors = if start == 0 { vec![from] } else { super::resolve_som(h, from, &expression[..start - 1]) };
        let mut matches = Vec::new();
        for anchor in anchors {
            let Some(node) = h.nodes.get(anchor) else { continue };
            if !is_child_prop(h, anchor, "", key) || (key == "value" && node.kind == XfaKind::Draw) {
                continue;
            }
            let available = MAX_RESOLVED - matches.len();
            if !selector.starts_with('#') && node.children.iter().any(|id| h.nodes.get(*id).is_some_and(|n| !n.gone && n.name.as_ref() == key)) {
                matches.extend(super::resolve_som(h, anchor, suffix).into_iter().take(available).map(|id| (id, String::new())));
            } else {
                matches.extend(resolve(h, anchor, "", suffix).into_iter().take(available).map(|path| (anchor, path)));
            }
            if matches.len() == MAX_RESOLVED {
                break;
            }
        }
        if matches.iter().any(|(_, path)| !path.is_empty()) {
            return matches;
        }
    }
    Vec::new()
}

/// `resolveNode(som)` on a property: the first property the expression names, or null.
fn resolve_one(_: &JsValue, args: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    resolve_relative(args, r, ctx, false)
}

/// Resolve a SOM relative to this property and instantiate the returned paths in order.
fn resolve_many(_: &JsValue, args: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    resolve_relative(args, r, ctx, true)
}

fn resolve_relative(args: &[JsValue], r: &JsObject, ctx: &mut Context, many: bool) -> JsResult<JsValue> {
    let (id, parent) = prop_ref(r, ctx)?;
    let query = text_line(&arg(args, 0), ctx)?;
    let mut h = host(ctx)?.borrow_mut();
    let mut paths = resolve(&h, id, &parent, &query).into_iter();
    if many {
        let entries = paths
            .filter(|p| *p != parent)
            .map(|p| {
                h.instantiate(id, &p);
                (id, p)
            })
            .collect();
        drop(h);
        list_object(ctx, entries)
    } else if let Some(path) = paths.next().filter(|p| *p != parent) {
        h.instantiate(id, &path);
        drop(h);
        prop_object(ctx, id, &path)
    } else {
        Ok(JsValue::null())
    }
}

/// A validation's messages are the `text`s of its `message`, named for the test they report
/// (XFA 3.3 p. 782): what a node's `validationMessage`, `formatMessage` and `mandatoryMessage`
/// read and write.
pub(crate) fn message_test(member: &str) -> Option<&'static str> {
    match member {
        "validationMessage" => Some("scriptTest"),
        "formatMessage" => Some("formatTest"),
        "mandatoryMessage" => Some("nullTest"),
        _ => None,
    }
}

/// A validation's message list.
const MESSAGE: &str = "validate#0/message#0";

/// The text that holds the validation message for `test` of node `node`: the message's text
/// of that name, else its one text when that has no name ("If the message element contains a
/// single un-named text element, the message it contains is used for all messages issued by
/// the enclosing validate element", XFA 3.3 p. 782).
fn message_texts(h: &XHost, node: usize) -> impl Iterator<Item = &XfaProp> {
    template_children(h, node, MESSAGE).iter().filter(|p| p.tag == "text")
}
fn message_path(h: &XHost, node: usize, test: &str) -> Option<String> {
    named_child(h, node, MESSAGE, test).or_else(|| {
        let mut texts = message_texts(h, node);
        texts.next()?;
        if texts.next().is_some() {
            return None;
        }
        let single = join(MESSAGE, "text", 0);
        attr(h, node, &single, "name").is_none_or(|name| name.is_empty()).then_some(single)
    })
}

/// The tests a validation reports, in the order their added message texts take after the
/// template's.
const TESTS: [&str; 3] = ["scriptTest", "formatTest", "nullTest"];

/// Where a message text named for `test` goes when it is added: after the template's texts,
/// one place for each test.
fn message_slot(h: &XHost, node: usize, test: &str) -> String {
    let given = message_texts(h, node).count();
    let slot = TESTS.iter().position(|t| *t == test).unwrap_or(0);
    join(MESSAGE, "text", given.saturating_add(slot))
}

/// The validation message for `test` of node `node` (see [`message_path`]), as a script last
/// set it or as the template gives it, else empty.
pub(crate) fn node_message(h: &XHost, node: usize, test: &str) -> String {
    message_path(h, node, test).map(|p| content(h, node, &p)).unwrap_or_default()
}

/// `mandatory`: the validation's `nullTest` (XFA 3.3 p. 880), `disabled` when the template
/// gives none.
pub(crate) fn node_mandatory(h: &XHost, node: usize) -> String {
    attr(h, node, "validate#0", "nullTest").unwrap_or_default()
}

/// The colour property behind a node's `fillColor`, `fontColor` or `borderColor` shorthand:
/// the border's fill colour, the font's fill colour and the first edge's colour.
pub(crate) fn shorthand_color(member: &str) -> Option<&'static str> {
    match member {
        "fillColor" => Some("border#0/fill#0/color#0"),
        "fontColor" => Some("font#0/fill#0/color#0"),
        "borderColor" => Some("border#0/edge#0/color#0"),
        _ => None,
    }
}

/// A node's colour shorthand read: the colour's `value` (see [`shorthand_color`]), with its
/// default where the template has none.
pub(crate) fn node_color(h: &XHost, node: usize, path: &str) -> String {
    attr(h, node, path, "value").unwrap_or_default()
}

/// Which of the `listed` edges (or corners) a border draws on side `index` when it lists fewer
/// than four. XFA 3.3 p. 38 says the last one listed is reused for the rest; readers draw a
/// side not listed from the edge or corner on the same side instead, and reads follow them:
/// one serves every side, two alternate (0, 1, 0, 1), three reuse the second for the fourth
/// (0, 1, 2, 1). `None` past the four sides, and when none is
/// listed (the side is a default one). The layout picks edges and corners with the same
/// pattern (`drawn_side` in `baya_pdf_xfa`, which this crate doesn't depend on); tests on both
/// sides pin it.
fn drawn_index(listed: usize, index: usize) -> Option<usize> {
    const SIDES: [[usize; 4]; 4] = [[0, 0, 0, 0], [0, 1, 0, 1], [0, 1, 2, 1], [0, 1, 2, 3]];
    SIDES.get(listed.min(4).checked_sub(1)?)?.get(index).copied()
}

/// Stage the attributes and text needed to materialize one border side. Charge each
/// destination before adding it to the batch so an over-budget copy cannot be applied partially.
fn copy_side(h: &XHost, node: usize, from: &str, to: &str) -> Option<(usize, Vec<(String, PropWrite)>)> {
    let root = template_prop(h, node, from)?;
    let mut room = MAX_COPIED.checked_sub(h.copied)?;
    let initial = room;
    let mut output = Vec::new();
    let mut stage = |path: String, relative: &str, attrs: Vec<(String, String)>, text: Option<String>| -> Option<()> {
        let fields = attrs.iter().fold(0usize, |n, (k, v)| n.saturating_add(k.len()).saturating_add(v.len()));
        let size = to.len().saturating_add(relative.len()).saturating_add(fields).saturating_add(text.as_ref().map_or(0, String::len));
        room = room.checked_sub(size)?;
        output.push((path, PropWrite { attrs, text }));
        Some(())
    };
    let mut stack = vec![(root, from.to_owned(), String::new(), 0)];
    while let Some((element, source, below, depth)) = stack.pop() {
        let mut attrs = element.attrs.clone();
        if let Some(overlay) = written(h, node, &source) {
            for (key, value) in &overlay.attrs {
                if let Some((_, old)) = attrs.iter_mut().find(|(k, _)| k == key) {
                    old.clone_from(value)
                } else {
                    attrs.push((key.clone(), value.clone()));
                }
            }
        }
        let value = content(h, node, &source);
        let path = if below.is_empty() { to.to_owned() } else { format!("{to}/{below}") };
        stage(path, &below, attrs, (!value.is_empty()).then_some(value))?;
        if depth >= MAX_PATH {
            continue;
        }
        let mut counts = HashMap::new();
        let first = stack.len();
        for child in &element.children {
            let index = counts.entry(&child.tag).or_insert(0);
            stack.push((child, join(&source, &child.tag, *index), join(&below, &child.tag, *index), depth + 1));
            *index += 1;
        }
        stack[first..].reverse();
    }
    if let Some(writes) = h.prop_writes.get(&node) {
        let prefix = format!("{from}/");
        for (key, write) in writes {
            if let Some(relative) = key.strip_prefix(&prefix)
                && steps(key).count() <= MAX_PATH
                && template_prop(h, node, key).is_none()
            {
                stage(format!("{to}/{relative}"), relative, write.attrs.clone(), write.text.clone())?;
            }
        }
    }
    Some((initial - room, output))
}

impl XHost {
    /// Materialize each omitted border side on this path from the template side it mirrors.
    pub(crate) fn instantiate(&mut self, node: usize, path: &str) {
        let mut parent = String::new();
        for (tag, index) in steps(path) {
            let child = join(&parent, tag, index);
            if is_side(tag_of(&parent), tag) && !made(self, node, &child) {
                let count = template_children(self, node, &parent).iter().filter(|p| p.tag == tag).count();
                if index >= count
                    && let Some(original) = drawn_index(count, index)
                    && let Some((size, writes)) = copy_side(self, node, &join(&parent, tag, original), &child)
                {
                    self.copied += size;
                    for (path, write) in writes {
                        for (key, value) in write.attrs {
                            self.put_prop(node, &path, Some(&key), value);
                        }
                        if let Some(text) = write.text {
                            self.put_prop(node, &path, None, text);
                        }
                    }
                }
            }
            parent = child;
        }
    }

    /// A node's colour shorthand (`member`) set: kept for later reads in this run, with no effect
    /// yet. `borderColor` colours all four edges, making the ones the border doesn't list first
    /// (as copies of the edge drawn there, see [`XHost::instantiate`]). Reads come from edge 0.
    pub(crate) fn set_color(&mut self, node: usize, member: &str, value: String) {
        const EDGES: [&str; 4] = ["border#0/edge#0/color#0", "border#0/edge#1/color#0", "border#0/edge#2/color#0", "border#0/edge#3/color#0"];
        let Some(path) = shorthand_color(member) else { return };
        if member == "borderColor" {
            for edge in &EDGES[..3] {
                self.write_prop(node, edge, Some("value"), value.clone());
            }
            self.write_prop(node, EDGES[3], Some("value"), value);
        } else {
            self.write_prop(node, path, Some("value"), value);
        }
    }

    /// `mandatory`, `validationMessage`, `formatMessage` or `mandatoryMessage` set on node
    /// `node`: kept for later reads in this run (`mandatory` only to `disabled`, `error` or
    /// `warning`), with no effect yet.
    pub(crate) fn set_validation(&mut self, node: usize, member: &str, value: String) {
        if let Some(test) = message_test(member) {
            self.set_message(node, test, value);
        } else if member == "mandatory" && ["error", "warning", "disabled"].contains(&value.as_str()) {
            self.write_prop(node, "validate#0", Some("nullTest"), value);
        }
    }

    /// Set the message for `test`, as readers do: the text named for that test (as the
    /// template or a script named it), else a single unnamed text (which then reads the same
    /// for every test), else a text of that name added after the template's.
    fn set_message(&mut self, node: usize, test: &str, value: String) {
        if let Some(existing) = message_path(self, node, test) {
            self.write_prop(node, &existing, None, value);
            return;
        }
        let path = message_slot(self, node, test);
        self.write_prop(node, &path, Some("name"), test.into());
        self.write_prop(node, &path, None, value);
    }

    /// Keep what a script wrote to the property at `path` of node `node` (an attribute, or its
    /// text when `name` is `None`) for later reads in this run, within the run's text budget;
    /// an edge or corner the border doesn't list is made first ([`XHost::instantiate`]).
    fn write_prop(&mut self, node: usize, path: &str, name: Option<&str>, value: String) {
        self.instantiate(node, path);
        self.store_prop(node, path, name, value);
    }

    /// [`XHost::write_prop`] at exactly `path`, without making anything first.
    fn store_prop(&mut self, node: usize, path: &str, name: Option<&str>, value: String) {
        if !self.attr_room(node, path, name) {
            return;
        }
        let size = [path.len(), value.len(), name.map_or(0, str::len)].into_iter().fold(0usize, usize::saturating_add);
        if self.room(size) {
            self.put_prop(node, path, name, value);
        }
    }

    /// Whether the property at `path` can take the attribute `name` (one it has, or a new one
    /// within [`MAX_WRITTEN_ATTRS`]); a drop is counted when not.
    fn attr_room(&mut self, node: usize, path: &str, name: Option<&str>) -> bool {
        let Some((name, write)) = name.zip(self.prop_writes.get(&node).and_then(|paths| paths.get(path))) else { return true };
        if write.attrs.len() < MAX_WRITTEN_ATTRS || write.attrs.iter().any(|(k, _)| k == name) {
            return true;
        }
        self.dropped_prop_writes = self.dropped_prop_writes.saturating_add(1);
        false
    }

    /// Keep `value` at `path`, its bytes already charged.
    fn put_prop(&mut self, node: usize, path: &str, name: Option<&str>, value: String) {
        let props = self.prop_writes.entry(node).or_default();
        let write = match props.get_mut(path) {
            Some(property) => property,
            None => props.entry(path.to_owned()).or_default(),
        };
        if let Some(attr) = name {
            if let Some(found) = write.attrs.iter_mut().find(|(key, _)| key == attr) {
                found.1 = value;
            } else {
                write.attrs.push((attr.to_owned(), value));
            }
        } else {
            write.text = Some(value);
        }
    }
}

/// The overlay: what a script wrote, by node, then by property path.
pub(crate) type PropWrites = HashMap<usize, HashMap<String, PropWrite>>;

// ── property objects ────────────────────────────────────────────────────────────────────────

const NODE: &str = "__xfaPropNode";
const PATH: &str = "__xfaPropPath";

pub(super) fn proxy(
    ctx: &mut Context,
    target: JsObject,
    get: boa_engine::native_function::NativeFunctionPointer,
    set: boa_engine::native_function::NativeFunctionPointer,
    has: Option<boa_engine::native_function::NativeFunctionPointer>,
) -> JsResult<JsValue> {
    let handler = JsProxy::builder(target).get(get).set(set);
    let handler = if let Some(has) = has { handler.has(has) } else { handler };
    handler.build(ctx).map(Into::into)
}

pub(super) fn tagged_target(ctx: &mut Context, index_key: &str, node: usize, path: Option<&str>) -> JsObject {
    let mut object = ObjectInitializer::new(ctx);
    object.property(JsString::from(index_key), JsValue::from(node as f64), Attribute::READONLY);
    if let Some(path) = path {
        object.property(JsString::from(PATH), s(path), Attribute::READONLY);
    }
    object.build()
}

fn reference(ctx: &mut Context, node: usize, path: &str) -> JsObject {
    tagged_target(ctx, NODE, node, Some(path))
}

/// A Proxy standing for the property at `path` of node `node`; past [`MAX_PATH`] steps, an
/// object that takes anything.
pub(crate) fn prop_object(ctx: &mut Context, node: usize, path: &str) -> JsResult<JsValue> {
    if steps(path).nth(MAX_PATH).is_some() {
        return empty(ctx);
    }
    let target = reference(ctx, node, path);
    proxy(ctx, target, prop_get, prop_set, Some(prop_has))
}

pub(super) fn index_of(target: &JsObject, key: &str, reason: &str, ctx: &mut Context) -> JsResult<usize> {
    let index = target.get(JsString::from(key), ctx)?.to_number(ctx)?;
    (index.is_finite() && index >= 0.).then_some(index as usize).ok_or_else(|| error(reason))
}

/// The node and path a property object (or its Proxy target) stands for.
fn prop_ref(o: &JsObject, ctx: &mut Context) -> JsResult<(usize, String)> {
    let node = index_of(o, NODE, "not an XFA property", ctx)?;
    let raw = o.get(JsString::from(PATH), ctx)?;
    Ok((node, text(&raw, ctx)?))
}

/// A reference object for a node's own methods: the node and an empty path.
pub(crate) fn node_ref(ctx: &mut Context, node: usize) -> JsObject {
    reference(ctx, node, "")
}

/// A method bound to the property (or node) `r` stands for.
pub(super) fn method(ctx: &mut Context, r: &JsObject, f: fn(&JsValue, &[JsValue], &JsObject, &mut Context) -> JsResult<JsValue>) -> JsValue {
    function(ctx, NativeFunction::from_copy_closure_with_captures(f, r.clone())).into()
}

/// What a property object gives for an attribute or property it neither has nor has a default
/// for here: an object that converts to "" (so comparisons with a string are false and nothing
/// throws), answers its methods emptily, gives itself again for anything else and takes writes
/// without keeping them.
fn empty(ctx: &mut Context) -> JsResult<JsValue> {
    let target = JsObject::with_object_proto(ctx.intrinsics());
    proxy(ctx, target, empty_get, empty_set, Some(prop_has))
}

fn empty_get(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg(args, 1);
    if key.as_symbol().is_some() {
        return Ok(JsValue::undefined());
    }
    let key = text(&key, ctx)?;
    let answer = match key.as_str() {
        "toString" | "valueOf" | "toJSON" | "getAttribute" => NativeFunction::from_fn_ptr(no_xml),
        "getElement" | "setAttribute" => NativeFunction::from_copy_closure(|_, _, _| Ok(JsValue::null())),
        "isPropertySpecified" => NativeFunction::from_copy_closure(|_, _, _| Ok(false.into())),
        "value" | "className" | "name" => return Ok(s("")),
        "length" | "then" => return Ok(JsValue::undefined()),
        _ => return empty(ctx),
    };
    Ok(function(ctx, answer).into())
}

fn empty_set(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(true))
}

fn no_effect(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::undefined())
}

fn no_xml(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(s(""))
}

/// `name in property`: true for every name a read answers, which is all of them (a property
/// reads its default, anything else reads as an empty value), except a fill type the fill
/// doesn't have, whose read fails (see [`prop_get`]): `"pattern" in fill` is false on a solid
/// fill, so a script can test before it reads.
fn prop_has(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg(args, 1);
    if key.as_symbol().is_some() {
        return Ok(true.into());
    }
    let Some(target) = arg(args, 0).as_object() else { return Ok(true.into()) };
    let key = text(&key, ctx)?;
    let denied = match prop_ref(&target, ctx) {
        Ok((id, path)) if tag_of(&path) == "fill" => is_other_one_of(&host(ctx)?.borrow(), id, &path, key.strip_prefix('#').unwrap_or(&key)),
        _ => false,
    };
    Ok((!denied).into())
}

/// A read on a property object: its class, one-of child, relatives, methods, attributes (with
/// the spec's defaults) and properties (present or default).
fn prop_get(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg(args, 1);
    if key.as_symbol().is_some() {
        return Ok(JsValue::undefined());
    }
    let key = text(&key, ctx)?;
    let t = arg(args, 0).as_object().ok_or_else(|| error("not an XFA property"))?.clone();
    let (node, path) = prop_ref(&t, ctx)?;
    type Callback = fn(&JsValue, &[JsValue], &JsObject, &mut Context) -> JsResult<JsValue>;
    let callback: Option<Callback> = match key.as_str() {
        "getElement" => Some(get_element),
        "getAttribute" => Some(get_attribute),
        "setAttribute" => Some(set_attribute),
        "isPropertySpecified" => Some(is_property_specified),
        "resolveNode" => Some(resolve_one),
        "resolveNodes" => Some(resolve_many),
        "toString" | "valueOf" | "toJSON" => Some(prop_to_string),
        _ => None,
    };
    if let Some(f) = callback {
        return Ok(method(ctx, &t, f));
    }
    match key.as_str() {
        NODE => return Ok((node as f64).into()),
        PATH => return Ok(s(&path)),
        "className" => return Ok(s(tag_of(&path))),
        "nodes" => return nodes_object(ctx, node, &path),
        "somExpression" => {
            let som = host(ctx)?.borrow().nodes.get(node).map(|n| n.som.clone()).unwrap_or_default();
            return Ok(s(&som_of(&som, &path)));
        }
        "length" | "then" => return Ok(JsValue::undefined()),
        // Loading and saving XML (a rich text's `exData.loadXML`) is not modelled yet: the
        // call changes nothing, and saving gives empty text.
        "loadXML" => return Ok(function(ctx, NativeFunction::from_fn_ptr(no_effect)).into()),
        "saveXML" => return Ok(function(ctx, NativeFunction::from_fn_ptr(no_xml)).into()),
        "parent" => {
            return match path.rsplit_once('/') {
                Some((up, _)) => prop_object(ctx, node, up),
                None => node_object(ctx, node),
            };
        }
        _ => {}
    }
    let selected = select_property(&host(ctx)?.borrow(), node, &path, &key);
    match selected {
        Selected::Value(value) => Ok(value),
        Selected::Child(child) => prop_object(ctx, node, &child),
        Selected::Unspecified => empty(ctx),
        Selected::MissingMessage => Err(error(format!("the validation's message has no text named {key}"))),
        Selected::WrongFill => Err(general_error(ctx, "operation failed")),
    }
}

enum Selected {
    Value(JsValue),
    Child(String),
    Unspecified,
    MissingMessage,
    WrongFill,
}

fn explicit_child(h: &XHost, node: usize, path: &str, name: &str) -> Option<String> {
    if name.starts_with('#') || !has_named_children(h, node, path) { None } else { named_child(h, node, path, name) }
}

fn select_property(h: &XHost, node: usize, path: &str, key: &str) -> Selected {
    if let Some(child) = explicit_child(h, node, path, key) {
        return Selected::Child(child);
    }
    let tag = tag_of(path);
    let class_name = key.strip_prefix('#').unwrap_or(key);
    let nested = |child: &str| Selected::Child(join(path, child, 0));
    let null = || Selected::Value(JsValue::null());
    match key {
        _ if tag == "message" && TESTS.contains(&key) => Selected::MissingMessage,
        "oneOfChild" => one_of_child(h, node, path).map_or_else(null, nested),
        "value" if is_child_prop(h, node, path, key) => nested(key),
        "value" => Selected::Value(s(&value_of(h, node, path))),
        _ if is_other_one_of(h, node, path, class_name) => {
            if tag == "fill" {
                Selected::WrongFill
            } else {
                null()
            }
        }
        "rawValue" => Selected::Value(s(&raw_value(h, node, path))),
        _ if key == "name" || is_attr(h, node, path, key) => Selected::Value(s(&attr(h, node, path, key).unwrap_or_default())),
        _ if is_child_prop(h, node, path, key) => nested(key),
        _ if class_name != key && is_child_prop(h, node, path, class_name) => nested(class_name),
        _ => Selected::Unspecified,
    }
}

/// An error a script can catch, named `GeneralError` as the object model's own failures are.
fn general_error(ctx: &mut Context, message: &str) -> JsError {
    let object = JsNativeError::error().with_message(message.to_owned()).into_opaque(ctx);
    let name =
        boa_engine::property::PropertyDescriptor::builder().value(js_string!("GeneralError")).writable(true).enumerable(true).configurable(true);
    let _ = object.define_property_or_throw(js_string!("name"), name, ctx);
    JsError::from_opaque(object.into())
}

/// Names on a property object that are its methods and relatives, never attributes.
const RESERVED: &[&str] = &[
    NODE,
    PATH,
    "className",
    "oneOfChild",
    "parent",
    "nodes",
    "getElement",
    "isPropertySpecified",
    "getAttribute",
    "setAttribute",
    "resolveNode",
    "resolveNodes",
    "somExpression",
    "toString",
    "valueOf",
    "toJSON",
    "rawValue",
    "loadXML",
    "saveXML",
    "length",
    "then",
];

/// A write on a property object: its `value` (its text, or its `value` attribute) or an
/// attribute is kept for later reads in this run (a name the spec doesn't give it too, as the
/// form may know better); a property's name, or a method's, is ignored.
fn prop_set(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg(args, 1);
    if key.as_symbol().is_some() {
        return Ok(JsValue::from(true));
    }
    let key = text(&key, ctx)?;
    let t = arg(args, 0).as_object().ok_or_else(|| error("not an XFA property"))?.clone();
    let (node, path) = prop_ref(&t, ctx)?;
    let value = text_line(&arg(args, 2), ctx)?;
    let mut h = host(ctx)?.borrow_mut();
    if !path.is_empty() {
        if let Some(child) = explicit_child(&h, node, &path, &key) {
            h.write_raw(node, &child, value);
        } else if key == "rawValue" {
            h.write_raw(node, &path, value);
        } else if key == "value" && schema(tag_of(&path)).is_some_and(|descriptor| descriptor.content) {
            h.write_prop(node, &path, None, value);
        } else if !RESERVED.contains(&key.as_str()) && !is_child_prop(&h, node, &path, &key) {
            h.write_prop(node, &path, Some(&key), value);
        }
    }
    Ok(JsValue::from(true))
}

impl XHost {
    /// Set the `rawValue` of the property at `path`, where [`raw_value`] reads it from.
    fn write_raw(&mut self, node: usize, path: &str, value: String) {
        let (target, attribute) = raw_source(self, node, path);
        self.write_prop(node, &target, attribute, value);
    }
}

/// `toString()` / `valueOf()`: see [`value_of`].
fn prop_to_string(_: &JsValue, _: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    let (node, path) = prop_ref(r, ctx)?;
    let v = value_of(&host(ctx)?.borrow(), node, &path);
    Ok(s(&v))
}

/// `getElement(name[, index])`: occurrence `index` (0 when left out) of the property `name`,
/// present or default; null for an occurrence the template doesn't have and the spec doesn't
/// allow, or a name that is no property here.
pub(crate) fn get_element(_: &JsValue, args: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    let (node, path) = prop_ref(r, ctx)?;
    let name = text(&arg(args, 0), ctx)?;
    let position = match args.get(1).filter(|v| !v.is_undefined()) {
        Some(value) => value.to_number(ctx)?,
        None => 0.0,
    };
    if name.is_empty() || name.contains(['/', '#']) || !position.is_finite() || position < 0.0 {
        return Ok(JsValue::null());
    }
    let index = position as usize;
    let mut h = host(ctx)?.borrow_mut();
    if index >= occurrences(&h, node, &path, &name) {
        return Ok(JsValue::null());
    }
    let child = join(&path, &name, index);
    h.instantiate(node, &child);
    drop(h);
    prop_object(ctx, node, &child)
}

/// `isPropertySpecified(name)`: see [`specified`]. On a node, its own attributes count too.
pub(crate) fn is_property_specified(_: &JsValue, args: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    let (node, path) = prop_ref(r, ctx)?;
    let name = text(&arg(args, 0), ctx)?;
    let yes = specified(&host(ctx)?.borrow(), node, &path, &name);
    Ok(JsValue::from(yes))
}

/// `getAttribute(name)`: the attribute's value (this run's write, the template's, the
/// default), empty when there is none. On a node, its name, presence and access as they are now.
pub(crate) fn get_attribute(_: &JsValue, args: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    let (node, path) = prop_ref(r, ctx)?;
    let name = text(&arg(args, 0), ctx)?;
    let h = host(ctx)?.borrow();
    if !path.is_empty() {
        return Ok(s(&attr(&h, node, &path, &name).unwrap_or_default()));
    }
    if let Some(n) = h.nodes.get(node) {
        match name.as_str() {
            "name" => return Ok(s(&n.name)),
            "presence" => return Ok(s(&n.presence)),
            "access" => return Ok(s(&n.access)),
            _ => {}
        }
    }
    Ok(template_attrs(&h, node, &path).iter().find(|(key, _)| *key == name).map_or_else(|| s(""), |(_, value)| s(value)))
}

/// `setAttribute(value, name)` on a property: kept for later reads in this run.
fn set_attribute(_: &JsValue, args: &[JsValue], r: &JsObject, ctx: &mut Context) -> JsResult<JsValue> {
    let (node, path) = prop_ref(r, ctx)?;
    let data = text_line(&arg(args, 0), ctx)?;
    let attribute = text(&arg(args, 1), ctx)?;
    if let (false, false) = (path.is_empty(), attribute.is_empty()) {
        let mut state = host(ctx)?.borrow_mut();
        state.write_prop(node, &path, Some(&attribute), data);
    }
    Ok(JsValue::undefined())
}

/// `nodes` of a property object: the property elements the template writes under it.
fn nodes_object(ctx: &mut Context, node: usize, path: &str) -> JsResult<JsValue> {
    let h = host(ctx)?.borrow();
    let paths = match list_paths(&h, node, path) {
        Some(paths) => paths.into_iter().map(|path| (node, path)).collect(),
        None => reachable_children(&h, node, path).map(|(path, _)| (node, path)).collect(),
    };
    drop(h);
    list_object(ctx, paths)
}

/// A list of the properties at `items` (node, path), with `length`, `item(i)` and
/// `namedItem(name)` (the first whose `name` attribute is `name`, else whose class is).
pub(crate) fn list_object(ctx: &mut Context, items: Vec<(usize, String)>) -> JsResult<JsValue> {
    let len = items.len();
    type Items = boa_engine::gc::Gc<Vec<(usize, String)>>;
    let key = Items::new(items);
    fn resolve(entry: Option<&(usize, String)>, ctx: &mut Context) -> JsResult<JsValue> {
        match entry {
            Some((id, path)) if path.is_empty() => super::nodes::node_object(ctx, *id),
            Some((id, path)) => prop_object(ctx, *id, path),
            None => Ok(JsValue::null()),
        }
    }
    fn item(_: &JsValue, args: &[JsValue], items: &Items, ctx: &mut Context) -> JsResult<JsValue> {
        let n = arg(args, 0).to_number(ctx)?;
        if !n.is_finite() || n < 0.0 {
            return Ok(JsValue::null());
        }
        resolve(items.get(n as usize), ctx)
    }
    fn named_item(_: &JsValue, args: &[JsValue], items: &Items, ctx: &mut Context) -> JsResult<JsValue> {
        let name = text(&arg(args, 0), ctx)?;
        let entry = {
            let h = host(ctx)?.borrow();
            let mut class_match = None;
            let mut named = None;
            for entry in items.iter() {
                let (index, path) = entry;
                let found = if path.is_empty() {
                    h.nodes.get(*index).is_some_and(|n| n.name.as_ref() == name)
                } else {
                    attr(&h, *index, path, "name").is_some_and(|v| v == name)
                };
                if found {
                    named = Some(entry);
                    break;
                }
                if class_match.is_none() && !path.is_empty() && tag_of(path) == name {
                    class_match = Some(entry);
                }
            }
            named.or(class_match)
        };
        resolve(entry, ctx)
    }
    let item_fn = function(ctx, NativeFunction::from_copy_closure_with_captures(item, key.clone()));
    let named = function(ctx, NativeFunction::from_copy_closure_with_captures(named_item, key));
    Ok(ObjectInitializer::new(ctx)
        .property(js_string!("length"), JsValue::from(len as f64), Attribute::READONLY)
        .property(js_string!("item"), item_fn, Attribute::all())
        .property(js_string!("namedItem"), named, Attribute::all())
        .build()
        .into())
}

#[cfg(test)]
#[path = "props_tests.rs"]
mod tests;
