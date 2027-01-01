use std::collections::{BTreeMap, BTreeSet};

use lopdf::content::{Content, Operation};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream, decode_text_string, dictionary, text_string,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

const MAX_NODES: usize = 20_000;
const MAX_DEPTH: usize = 64;
const MAX_CONTENT: usize = 16 * 1024 * 1024;

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "accessibility_fix",
        "accessibility_set_alt",
        "accessibility_set_tag_property",
        "accessibility_mark_tag_artifact",
        "accessibility_move_tag",
        "accessibility_layout_table_to_blocks",
        "accessibility_mark_untagged_artifact",
        "accessibility_autotag_apply",
        "accessibility_autotag_form_fields",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let n = json!({"type":"integer","minimum":1});
    let generation = json!({"type":"integer","minimum":0,"maximum":65535});
    let string = json!({"type":"string"});
    let target = json!({"doc":n,"object":n,"generation":generation});
    let required = json!(["doc", "object", "generation"]);
    let pages = json!({"type":"array","minItems":1,"items":n});
    [
        ("accessibility_autotag_preview","Suggest tags for text blocks on a page.",None,true,json!({"doc":n,"page":n}),json!(["doc","page"])),
        ("accessibility_autotag_apply","Add page structure for a text-only document.",None,false,json!({"doc":n}),json!(["doc"])),
        ("accessibility_autotag_form_fields","Associate existing form widgets with new structure tags.",Some("a11y.autotag_fields"),false,json!({"doc":n}),json!(["doc"])),
        ("accessibility_fix","Update a document accessibility setting.",None,false,
         json!({"doc":n,"rule":{"type":"string","enum":["primary-language","title","tab-order"]},"value":string}),json!(["doc","rule"])),
        ("accessibility_set_alt","Describe a figure or make it decorative.",Some("a11y.alt_text"),false,
         json!({"doc":n,"figure":n,"alt":string,"decorative":{"type":"boolean"}}),json!(["doc","figure"])),
        ("accessibility_set_tag_property","Change one value on a reachable structure element.",None,false,
         json!({"doc":n,"object":n,"generation":generation,"property":{"type":"string","enum":["type","title","actual_text","alternate_text","language","summary","scope"]},"value":string}),json!(["doc","object","generation","property"])),
        ("accessibility_mark_tag_artifact","Remove a leaf structure element and mark its page content decorative.",None,false,
         target.clone(),required.clone()),
        ("accessibility_move_tag","Move a tag before or after its sibling.",None,false,
         json!({"doc":n,"object":n,"generation":generation,"anchor":n,"anchor_generation":generation,"placement":{"type":"string","enum":["before","after"]}}),
         json!(["doc","object","generation","anchor","anchor_generation","placement"])),
        ("accessibility_layout_table_to_blocks","Change layout-table tags to plain structure blocks.",None,false,target.clone(),required.clone()),
        ("accessibility_mark_untagged_artifact","Mark paint outside structure as decorative on already tagged pages.",None,false,
         json!({"doc":n,"pages":pages}),json!(["doc"])),
        ("accessibility_tag_content","List page content directly associated with a structure element.",Some("a11y.tags"),true,target,required),
        ("accessibility_find_untagged","Inspect page content, annotations and form widgets for missing tags.",Some("a11y.find_untagged"),true,
         json!({"doc":n,"pages":pages}),json!(["doc"])),
    ].into_iter().map(|(name,description,command,read_only,properties,required)|json!({
        "name":name,"description":description,"command":command,"read_only":read_only,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    #[serde(rename = "doc")]
    doc: usize,
    object: u32,
    generation: u16,
}
impl Id {
    fn id(&self) -> ObjectId {
        (self.object, self.generation)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Property {
    doc: usize,
    object: u32,
    generation: u16,
    property: String,
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Figure {
    doc: usize,
    figure: u32,
    alt: Option<String>,
    #[serde(default)]
    decorative: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    doc: usize,
    object: u32,
    generation: u16,
    anchor: u32,
    anchor_generation: u16,
    placement: Placement,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Placement {
    Before,
    After,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fix {
    doc: usize,
    rule: String,
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pages {
    doc: usize,
    pages: Option<Vec<u32>>,
}

struct ObjectUpdate {
    id: ObjectId,
    old: Option<Object>,
    new: Option<Object>,
}

pub(crate) struct Change {
    label: &'static str,
    objects: Vec<ObjectUpdate>,
    old_info: Option<Object>,
    new_info: Option<Object>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for update in &self.objects {
            let value = if forward { &update.new } else { &update.old };
            if let Some(value) = value {
                pdf.objects.insert(update.id, value.clone());
                pdf.max_id = pdf.max_id.max(update.id.0);
            } else {
                pdf.objects.remove(&update.id);
            }
        }
        if self.old_info != self.new_info {
            let value = if forward {
                &self.new_info
            } else {
                &self.old_info
            };
            if let Some(value) = value {
                pdf.trailer.set("Info", value.clone());
            } else {
                pdf.trailer.remove(b"Info");
            }
        }
        Ok(())
    }

    fn between(pdf: &Document, new: &Document, label: &'static str) -> Option<Self> {
        let mut ids: BTreeSet<_> = pdf.objects.keys().copied().collect();
        ids.extend(new.objects.keys().copied());
        let objects: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let old = pdf.objects.get(&id);
                let new = new.objects.get(&id);
                (old != new).then(|| ObjectUpdate {
                    id,
                    old: old.cloned(),
                    new: new.cloned(),
                })
            })
            .collect();
        let old_info = pdf.trailer.get(b"Info").ok().cloned();
        let new_info = new.trailer.get(b"Info").ok().cloned();
        (!objects.is_empty() || old_info != new_info).then_some(Self {
            label,
            objects,
            old_info,
            new_info,
        })
    }
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(string_error)
}
fn string_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn change(
    tool: &str,
    pdf: &mut Document,
    name: &str,
    args: Value,
) -> Result<(Value, Option<Change>), String> {
    let mut working = pdf.clone();
    let (label, result) = match tool {
        "accessibility_autotag_apply" => {
            let args: DocumentArg = parse(args)?;
            ("Automatically tag text", autotag(&mut working, args.doc)?)
        }
        "accessibility_autotag_form_fields" => {
            let _: DocumentArg = parse(args)?;
            ("Tag form fields", autotag_fields(&mut working)?)
        }
        "accessibility_fix" => fix(&mut working, name, parse(args)?)?,
        "accessibility_set_alt" => {
            let args: Figure = parse(args)?;
            let tree = Tree::read(&working)?;
            let id = tree
                .tags
                .iter()
                .find(|(id, tag)| id.0 == args.figure && tag.role == b"Figure")
                .map(|(&id, _)| id)
                .ok_or("figure is not reachable in the structure tree")?;
            let label = if args.decorative {
                retire(&mut working, id, true)?;
                "Mark figure as decorative"
            } else {
                set_text(
                    working.get_dictionary_mut(id).map_err(string_error)?,
                    b"Alt",
                    args.alt,
                );
                "Set alternate text"
            };
            (label, figures(&working, args.doc)?)
        }
        "accessibility_set_tag_property" => {
            let args: Property = parse(args)?;
            set_property(&mut working, &args)?;
            ("Change tag properties", tags(&working, args.doc)?)
        }
        "accessibility_mark_tag_artifact" => {
            let args: Id = parse(args)?;
            retire(&mut working, args.id(), false)?;
            ("Mark content as artifact", tags(&working, args.doc)?)
        }
        "accessibility_move_tag" => {
            let args: Move = parse(args)?;
            move_tag(&mut working, &args)?;
            ("Move object", tags(&working, args.doc)?)
        }
        "accessibility_layout_table_to_blocks" => {
            let args: Id = parse(args)?;
            table_to_blocks(&mut working, args.id())?;
            ("Change tag properties", tags(&working, args.doc)?)
        }
        "accessibility_mark_untagged_artifact" => {
            let args: Pages = parse(args)?;
            (
                "Treat untagged content as artifacts",
                mark_untagged(&mut working, args.pages)?,
            )
        }
        _ => return Err(format!("unknown structure tool {tool:?}")),
    };
    let change = Change::between(pdf, &working, label);
    *pdf = working;
    Ok((result, change))
}

fn tags(pdf: &Document, doc: usize) -> Result<Value, String> {
    crate::automation::analysis::accessibility::inspect(
        "accessibility_tags",
        pdf,
        json!({"doc":doc,"limit":1000}),
    )
}
fn figures(pdf: &Document, doc: usize) -> Result<Value, String> {
    crate::automation::analysis::accessibility::inspect(
        "accessibility_figures",
        pdf,
        json!({"doc":doc}),
    )
}

pub(crate) fn find_untagged(pdf: &Document, args: Value) -> Result<Value, String> {
    let args: Pages = parse(args)?;
    let mut selection = json!({"doc":args.doc,"rules":["tagged-content","tagged-annotations","tagged-form-fields"]});
    if let Some(pages) = args.pages {
        selection["pages"] = json!(pages);
    }
    crate::automation::analysis::accessibility::inspect("accessibility_check", pdf, selection)
}

fn deref<'a>(pdf: &'a Document, object: &'a Object) -> Result<&'a Object, String> {
    match object {
        Object::Reference(id) => pdf.get_object(*id).map_err(string_error),
        _ => Ok(object),
    }
}
fn dictionary_entry<'a>(
    pdf: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Result<&'a Dictionary, String> {
    deref(pdf, dict.get(key).map_err(string_error)?)?
        .as_dict()
        .map_err(string_error)
}
fn text(dict: &Dictionary, pdf: &Document, key: &[u8]) -> Option<String> {
    decode_text_string(deref(pdf, dict.get(key).ok()?).ok()?).ok()
}
fn set_text(dict: &mut Dictionary, key: &[u8], value: Option<String>) {
    if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
        dict.set(key, text_string(&value));
    } else {
        dict.remove(key);
    }
}

fn fix(pdf: &mut Document, name: &str, args: Fix) -> Result<(&'static str, Value), String> {
    let label = match args.rule.as_str() {
        "primary-language" => {
            let value = args
                .value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or("provide a document language such as en-US")?;
            pdf.catalog_mut()
                .map_err(string_error)?
                .set("Lang", text_string(value));
            "Change initial view"
        }
        "title" => {
            let mut info = dictionary_entry(pdf, &pdf.trailer, b"Info")
                .cloned()
                .unwrap_or_default();
            let title = args
                .value
                .filter(|value| !value.trim().is_empty())
                .or_else(|| text(&info, pdf, b"Title"))
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| name.to_owned());
            set_text(&mut info, b"Title", Some(title));
            if let Ok(id) = pdf.trailer.get(b"Info").and_then(Object::as_reference) {
                pdf.objects.insert(id, info.into());
            } else {
                let id = pdf.add_object(info);
                pdf.trailer.set("Info", id);
            }
            let mut viewer = dictionary_entry(
                pdf,
                pdf.catalog().map_err(string_error)?,
                b"ViewerPreferences",
            )
            .cloned()
            .unwrap_or_default();
            viewer.set("DisplayDocTitle", true);
            pdf.catalog_mut()
                .map_err(string_error)?
                .set("ViewerPreferences", viewer);
            "Set document title"
        }
        "tab-order" => {
            for page in pdf.get_pages().into_values() {
                pdf.get_dictionary_mut(page)
                    .map_err(string_error)?
                    .set("Tabs", "S");
            }
            "Set tab order"
        }
        _ => return Err(format!("rule {:?} has no automatic correction", args.rule)),
    };
    let audit = crate::automation::analysis::accessibility::inspect(
        "accessibility_check",
        pdf,
        json!({"doc":args.doc,"rules":[args.rule]}),
    )?;
    let status = audit["results"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["rule"] == args.rule)
        .map(|entry| entry["status"].clone())
        .ok_or("could not verify the repaired rule")?;
    Ok((label, json!({"rule":args.rule,"status":status})))
}

#[derive(Clone)]
struct Tag {
    parent: Option<ObjectId>,
    role: Vec<u8>,
    page: Option<ObjectId>,
}

struct Tree {
    root: Option<ObjectId>,
    tags: BTreeMap<ObjectId, Tag>,
}

impl Tree {
    fn read(pdf: &Document) -> Result<Self, String> {
        let mut tree = Tree {
            root: None,
            tags: BTreeMap::new(),
        };
        let Ok(root) = pdf.catalog().map_err(string_error)?.get(b"StructTreeRoot") else {
            return Ok(tree);
        };
        tree.root = root.as_reference().ok();
        let root = deref(pdf, root)?.as_dict().map_err(string_error)?;
        let role_map = dictionary_entry(pdf, root, b"RoleMap").ok();
        if let Ok(kids) = root.get(b"K") {
            let mut walk = Walk {
                pdf,
                role_map,
                count: 0,
                tags: &mut tree.tags,
            };
            walk.kids(kids, tree.root, None, 0)?;
        }
        Ok(tree)
    }

    fn tag(&self, id: ObjectId) -> Result<&Tag, String> {
        self.tags
            .get(&id)
            .ok_or_else(|| format!("structure object {} {} is not reachable", id.0, id.1))
    }

    fn claims(&self, pdf: &Document, page: ObjectId) -> Result<BTreeSet<i64>, String> {
        let mut claims = BTreeSet::new();
        for (&id, tag) in &self.tags {
            let node = pdf.get_dictionary(id).map_err(string_error)?;
            let refs = direct_content(pdf, node, tag.page, false)?;
            claims.extend(
                refs.into_iter()
                    .filter_map(|(pg, mcid)| (pg == page).then_some(mcid)),
            );
        }
        Ok(claims)
    }
}

struct Walk<'a, 'tree> {
    pdf: &'a Document,
    role_map: Option<&'a Dictionary>,
    count: usize,
    tags: &'tree mut BTreeMap<ObjectId, Tag>,
}

impl Walk<'_, '_> {
    fn kids(
        &mut self,
        object: &Object,
        parent: Option<ObjectId>,
        page: Option<ObjectId>,
        depth: usize,
    ) -> Result<(), String> {
        self.count += 1;
        if self.count > MAX_NODES || depth > MAX_DEPTH {
            return Err("structure exceeds traversal limits".into());
        }
        let value = deref(self.pdf, object)?;
        if let Ok(array) = value.as_array() {
            for kid in array {
                self.kids(kid, parent, page, depth + 1)?;
            }
        } else if let Ok(node) = value.as_dict()
            && let Ok(role) = node.get(b"S").and_then(Object::as_name)
        {
            let id = object.as_reference().ok();
            let role = effective_role(self.role_map, role)?;
            let page = node.get(b"Pg").and_then(Object::as_reference).ok().or(page);
            if let Some(id) = id
                && self.tags.insert(id, Tag { parent, page, role }).is_some()
            {
                return Err("structure tag occurs more than once".into());
            }
            if let Ok(kids) = node.get(b"K") {
                self.kids(kids, id, page, depth + 1)?;
            }
        }
        Ok(())
    }
}

fn effective_role<'a>(map: Option<&'a Dictionary>, mut role: &'a [u8]) -> Result<Vec<u8>, String> {
    if let Some(map) = map {
        let mut seen = BTreeSet::new();
        while let Ok(next) = map.get(role).and_then(Object::as_name) {
            if !seen.insert(role) || seen.len() > MAX_DEPTH {
                return Err("cyclic structure role map".into());
            }
            role = next;
        }
    }
    Ok(role.to_vec())
}

fn set_property(pdf: &mut Document, args: &Property) -> Result<(), String> {
    let id = (args.object, args.generation);
    let tree = Tree::read(pdf)?;
    let tag = tree.tag(id)?;
    let value = args.value.clone();
    match args.property.as_str() {
        "scope" | "summary" => {
            let (role, key) = if args.property == "scope" {
                (b"TH".as_slice(), b"Scope".as_slice())
            } else {
                (b"Table".as_slice(), b"Summary".as_slice())
            };
            if tag.role != role {
                return Err(format!(
                    "{} applies to {} elements",
                    args.property,
                    String::from_utf8_lossy(role)
                ));
            }
            let mut attributes = attributes(pdf, id)?;
            let current = attributes.iter().position(|attribute| {
                attribute.get(b"O").and_then(Object::as_name).ok() == Some(b"Table".as_slice())
            });
            let index = current.unwrap_or(attributes.len());
            if current.is_none() {
                attributes.push(dictionary! {"O"=>"Table"});
            }
            if args.property == "scope" {
                if let Some(value) = value.as_deref().filter(|value| !value.trim().is_empty()) {
                    if !matches!(value, "Row" | "Column" | "Both") {
                        return Err("scope must be Row, Column, or Both".into());
                    }
                    attributes[index].set(key, Object::Name(value.as_bytes().to_vec()));
                } else {
                    attributes[index].remove(key);
                }
            } else {
                set_text(&mut attributes[index], key, value);
            }
            write_attributes(pdf, id, attributes)?;
        }
        "type" => {
            let value = value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty() && !value.contains('\0'))
                .ok_or("tag type requires a PDF name")?;
            pdf.get_dictionary_mut(id)
                .map_err(string_error)?
                .set("S", Object::Name(value.as_bytes().to_vec()));
        }
        key => {
            let key = match key {
                "title" => b"T".as_slice(),
                "actual_text" => b"ActualText",
                "alternate_text" => b"Alt",
                "language" => b"Lang",
                _ => return Err("unknown tag property".into()),
            };
            set_text(
                pdf.get_dictionary_mut(id).map_err(string_error)?,
                key,
                value,
            );
        }
    }
    Ok(())
}

fn attribute_objects(pdf: &Document, id: ObjectId) -> Result<Vec<Object>, String> {
    let node = pdf.get_dictionary(id).map_err(string_error)?;
    let Ok(raw) = node.get(b"A") else {
        return Ok(Vec::new());
    };
    let values = match deref(pdf, raw)? {
        Object::Array(array) => array.clone(),
        Object::Dictionary(_) => vec![raw.clone()],
        _ => return Err("malformed attribute object".into()),
    };
    if values.len() > MAX_NODES {
        return Err("attribute array exceeds limit".into());
    }
    Ok(values)
}

fn attributes(pdf: &Document, id: ObjectId) -> Result<Vec<Dictionary>, String> {
    attribute_objects(pdf, id)?
        .iter()
        .map(|item| deref(pdf, item).and_then(|item| item.as_dict().cloned().map_err(string_error)))
        .collect()
}

fn write_attributes(
    pdf: &mut Document,
    id: ObjectId,
    attributes: Vec<Dictionary>,
) -> Result<(), String> {
    write_attribute_objects(
        pdf,
        id,
        attributes.into_iter().map(Object::Dictionary).collect(),
    )
}

fn write_attribute_objects(
    pdf: &mut Document,
    id: ObjectId,
    mut attributes: Vec<Object>,
) -> Result<(), String> {
    let node = pdf.get_dictionary_mut(id).map_err(string_error)?;
    match attributes.len() {
        0 => {
            node.remove(b"A");
        }
        1 => node.set("A", attributes.pop().ok_or("missing structure attribute")?),
        _ => node.set("A", Object::Array(attributes)),
    }
    Ok(())
}

fn raw_children(pdf: &Document, id: ObjectId) -> Result<Vec<Object>, String> {
    let dictionary = pdf.get_dictionary(id).map_err(string_error)?;
    let Ok(children) = dictionary.get(b"K") else {
        return Ok(Vec::new());
    };
    match deref(pdf, children)? {
        Object::Array(values) => Ok(values.clone()),
        _ => Ok(vec![children.clone()]),
    }
}

fn move_tag(pdf: &mut Document, args: &Move) -> Result<(), String> {
    let tree = Tree::read(pdf)?;
    let source = (args.object, args.generation);
    let anchor = (args.anchor, args.anchor_generation);
    let parent = tree
        .tag(source)?
        .parent
        .ok_or("tag falls under an inline parent")?;
    if source == anchor || tree.tag(anchor)?.parent != Some(parent) {
        return Err("move requires two direct sibling tags".into());
    }
    let node = pdf.get_dictionary(parent).map_err(string_error)?;
    let mut children = deref(pdf, node.get(b"K").map_err(string_error)?)?
        .as_array()
        .map_err(string_error)?
        .clone();
    let before = children.clone();
    let has = |node: &Object, id: ObjectId| node.as_reference().ok() == Some(id);
    let start = children
        .iter()
        .position(|node| has(node, source))
        .ok_or("tag is not a direct sibling")?;
    let item = children.remove(start);
    let at = children
        .iter()
        .position(|node| has(node, anchor))
        .ok_or("anchor is not a direct sibling")?;
    children.insert(
        at + usize::from(matches!(args.placement, Placement::After)),
        item,
    );
    if children == before {
        return Err("tag is already in the requested position".into());
    }
    pdf.get_dictionary_mut(parent)
        .map_err(string_error)?
        .set("K", Object::Array(children));
    Ok(())
}

fn table_to_blocks(pdf: &mut Document, id: ObjectId) -> Result<(), String> {
    let tree = Tree::read(pdf)?;
    if tree.tag(id)?.role != b"Table" {
        return Err("structure element is not a table".into());
    }
    let mut pending = vec![id];
    while let Some(current) = pending.pop() {
        let tag = tree.tag(current)?;
        let children = raw_children(pdf, current)?;
        let child_ids: Vec<_> = children
            .iter()
            .filter_map(|item| item.as_reference().ok())
            .filter(|id| tree.tags.contains_key(id))
            .collect();
        let replacement = match tag.role.as_slice() {
            b"Table" | b"THead" | b"TBody" | b"TFoot" | b"TR" => {
                if children.iter().any(|value| {
                    deref(pdf, value)
                        .is_ok_and(|value| value.as_dict().is_ok_and(|node| node.has(b"S")))
                        && value.as_reference().is_err()
                }) {
                    return Err("layout-table editing requires indirect structural children".into());
                }
                pending.extend(
                    child_ids
                        .iter()
                        .copied()
                        .filter(|next| tree.tags[next].role != b"Table"),
                );
                "Div"
            }
            b"TH" | b"TD" | b"Caption" => {
                if child_ids.is_empty() {
                    "P"
                } else {
                    "Div"
                }
            }
            _ => continue,
        };
        let mut attrs = attribute_objects(pdf, current)?;
        let mut i = 0;
        while i < attrs.len() {
            let item = deref(pdf, &attrs[i])?;
            if item
                .as_dict()
                .is_ok_and(|attr| attr.get(b"O").and_then(Object::as_name).ok() == Some(b"Table"))
            {
                attrs.remove(i);
                if attrs.get(i).is_some_and(|value| value.as_i64().is_ok()) {
                    attrs.remove(i);
                }
            } else {
                i += 1;
            }
        }
        pdf.get_dictionary_mut(current)
            .map_err(string_error)?
            .set("S", replacement);
        write_attribute_objects(pdf, current, attrs)?;
    }
    Ok(())
}

fn direct_content(
    pdf: &Document,
    node: &Dictionary,
    page: Option<ObjectId>,
    strict: bool,
) -> Result<Vec<(ObjectId, i64)>, String> {
    let mut children = Vec::new();
    if let Ok(kids) = node.get(b"K") {
        let resolved = deref(pdf, kids)?;
        if let Ok(array) = resolved.as_array() {
            children.extend(array.iter());
        } else {
            children.push(kids);
        }
    }
    if children.len() > MAX_NODES {
        return Err("too many marked-content references".into());
    }
    let mut result = Vec::new();
    for item in children {
        let item = deref(pdf, item)?;
        let (target, mcid) = match item {
            Object::Integer(mcid) => (page, Some(*mcid)),
            Object::Dictionary(mcr)
                if mcr.get(b"Type").and_then(Object::as_name).ok() == Some(b"MCR")
                    && !mcr.has(b"Stm") =>
            {
                let target = mcr.get(b"Pg").and_then(Object::as_reference).ok().or(page);
                if strict && target != page {
                    return Err("tag references marked content on a different page".into());
                }
                (target, mcr.get(b"MCID").and_then(Object::as_i64).ok())
            }
            _ if strict => {
                return Err(
                    "tag also owns structural children, objects, or form-stream content".into(),
                );
            }
            _ => continue,
        };
        if let (Some(page), Some(mcid)) = (target, mcid)
            && mcid >= 0
        {
            result.push((page, mcid));
        } else if strict {
            return Err("invalid marked-content reference".into());
        }
    }
    Ok(result)
}

struct PageStream {
    id: ObjectId,
    stream: Stream,
    operations: Vec<Operation>,
}

fn page_streams(pdf: &Document, page: ObjectId) -> Result<Vec<PageStream>, String> {
    let page = pdf.get_dictionary(page).map_err(string_error)?;
    let Ok(contents) = page.get(b"Contents") else {
        return Ok(Vec::new());
    };
    let entries = match deref(pdf, contents)? {
        Object::Array(streams) => streams.as_slice(),
        Object::Null => return Ok(Vec::new()),
        Object::Stream(_) => std::slice::from_ref(contents),
        _ => return Err("page contents has the wrong object type".into()),
    };
    if entries.len() > MAX_NODES {
        return Err("page has too many streams".into());
    }
    let mut streams = Vec::new();
    let mut budget = MAX_CONTENT;
    for value in entries {
        let id = value.as_reference().map_err(string_error)?;
        let stream = pdf
            .get_object(id)
            .and_then(Object::as_stream)
            .map_err(string_error)?;
        let bytes = if stream.dict.has(b"Filter") {
            stream
                .decompressed_content_with_limit(budget)
                .map_err(string_error)?
        } else {
            if stream.content.len() > budget {
                return Err("page content exceeds decoding limit".into());
            }
            stream.content.clone()
        };
        budget = budget
            .checked_sub(bytes.len())
            .ok_or("page content exceeds decoding limit")?;
        let operations = Content::decode(&bytes).map_err(string_error)?.operations;
        if operations
            .iter()
            .any(|operation| matches!(operation.operator.as_str(), "BI" | "ID" | "EI"))
        {
            return Err("inline image streams require separate review before editing".into());
        }
        streams.push(PageStream {
            id,
            stream: stream.clone(),
            operations,
        });
    }
    Ok(streams)
}

fn replace_streams(
    pdf: &mut Document,
    page: ObjectId,
    streams: Vec<(PageStream, Option<Vec<Operation>>)>,
) -> Result<(), String> {
    if !streams.iter().any(|(_, edit)| edit.is_some()) {
        return Ok(());
    }
    let mut refs = Vec::new();
    for (mut original, edited) in streams {
        if let Some(operations) = edited {
            let content = Content { operations }.encode().map_err(string_error)?;
            original.stream.set_plain_content(content);
            refs.push(Object::Reference(pdf.add_object(original.stream)));
        } else {
            refs.push(Object::Reference(original.id));
        }
    }
    let contents = if refs.len() == 1 {
        refs.pop().ok_or("missing page content stream")?
    } else {
        Object::Array(refs)
    };
    pdf.get_dictionary_mut(page)
        .map_err(string_error)?
        .set("Contents", contents);
    Ok(())
}

fn property<'a>(pdf: &'a Document, page: ObjectId, key: &[u8], name: &[u8]) -> Option<&'a Object> {
    let (direct, upper) = pdf.get_page_resources(page).ok()?;
    direct
        .into_iter()
        .chain(
            upper
                .into_iter()
                .filter_map(|id| pdf.get_dictionary(id).ok()),
        )
        .find_map(|resources| dictionary_entry(pdf, resources, key).ok()?.get(name).ok())
}

fn marked_id(pdf: &Document, page: ObjectId, op: &Operation) -> Option<i64> {
    let value = op.operands.get(1)?;
    let value = if let Ok(name) = value.as_name() {
        property(pdf, page, b"Properties", name)?
    } else {
        value
    };
    deref(pdf, value)
        .ok()?
        .as_dict()
        .ok()?
        .get(b"MCID")
        .ok()?
        .as_i64()
        .ok()
}

fn artifact_open() -> Operation {
    Operation::new("BMC", vec![Object::Name(b"Artifact".to_vec())])
}

fn retire(pdf: &mut Document, id: ObjectId, allow_empty: bool) -> Result<(), String> {
    let tree = Tree::read(pdf)?;
    let tag = tree.tag(id)?;
    let parent = tag.parent.ok_or("tag has no editable indirect parent")?;
    let target = pdf.get_dictionary(id).map_err(string_error)?;
    let refs = direct_content(pdf, target, tag.page, true)?;
    if !allow_empty && refs.is_empty() {
        return Err("tag has no direct page content".into());
    }
    let mut children = raw_children(pdf, parent)?;
    let index = children
        .iter()
        .position(|child| child.as_reference().ok() == Some(id))
        .ok_or("tag is not a direct child")?;
    children.remove(index);
    if let Some(&(page, _)) = refs.first() {
        if !pdf.get_pages().values().any(|id| *id == page) {
            return Err("marked-content page is missing".into());
        }
        let requested: BTreeSet<_> = refs.iter().map(|(_, mcid)| *mcid).collect();
        if requested.len() != refs.len() {
            return Err("duplicate marked-content reference".into());
        }
        let mut found = BTreeSet::new();
        let mut edits = Vec::new();
        let mut depth = 0usize;
        for stream in page_streams(pdf, page)? {
            let mut updated = None;
            for (i, op) in stream.operations.iter().enumerate() {
                match op.operator.as_str() {
                    "BDC" | "BMC" => {
                        depth += 1;
                        if depth > MAX_DEPTH {
                            return Err("marked content exceeds nesting limit".into());
                        }
                        if let Some(mcid) = marked_id(pdf, page, op)
                            && requested.contains(&mcid)
                        {
                            if !found.insert(mcid) {
                                return Err("marked-content id occurs multiple times".into());
                            }
                            updated.get_or_insert_with(|| stream.operations.clone())[i] =
                                artifact_open();
                        }
                    }
                    "EMC" => {
                        depth = depth.checked_sub(1).ok_or("unpaired marked content")?;
                    }
                    _ => {}
                }
            }
            edits.push((stream, updated));
        }
        if depth != 0 || requested != found {
            return Err("could not locate all marked content in the page streams".into());
        }
        if let Some(root) = tree.root
            && let Ok(key) = pdf
                .get_dictionary(page)
                .and_then(|node| node.get(b"StructParents"))
                .and_then(Object::as_i64)
            && let Ok(parent_tree) = pdf
                .get_dictionary(root)
                .and_then(|dict| dict.get(b"ParentTree"))
                .cloned()
        {
            let mut budget = MAX_NODES;
            if let Some(next) =
                unlink_parent_tree(pdf, &parent_tree, key, &requested, id, 0, &mut budget)?
            {
                pdf.get_dictionary_mut(root)
                    .map_err(string_error)?
                    .set("ParentTree", next);
            }
        }
        replace_streams(pdf, page, edits)?;
    }
    let parent = pdf.get_dictionary_mut(parent).map_err(string_error)?;
    if children.is_empty() {
        parent.remove(b"K");
    } else {
        parent.set("K", Object::Array(children));
    }
    Ok(())
}

fn unlink_parent_tree(
    pdf: &mut Document,
    node: &Object,
    key: i64,
    ids: &BTreeSet<i64>,
    owner: ObjectId,
    depth: usize,
    budget: &mut usize,
) -> Result<Option<Object>, String> {
    *budget = budget
        .checked_sub(1)
        .ok_or("parent tree exceeds object limit")?;
    if depth > MAX_DEPTH {
        return Err("parent tree exceeds depth limit".into());
    }
    let mut dictionary = deref(pdf, node)?.as_dict().map_err(string_error)?.clone();
    let mut changed = false;
    if let Ok(nums) = dictionary.get(b"Nums") {
        let mut nums = deref(pdf, nums)?.as_array().map_err(string_error)?.clone();
        for pair in nums.as_chunks_mut::<2>().0 {
            if pair[0].as_i64().ok() == Some(key) {
                let mut entries = deref(pdf, &pair[1])?
                    .as_array()
                    .map_err(string_error)?
                    .clone();
                for &mcid in ids {
                    let index = usize::try_from(mcid).map_err(string_error)?;
                    if let Some(value) = entries.get_mut(index)
                        && value.as_reference().ok() == Some(owner)
                    {
                        *value = Object::Null;
                        changed = true;
                    }
                }
                if changed {
                    pair[1] = Object::Array(entries);
                    break;
                }
            }
        }
        if changed {
            dictionary.set("Nums", nums);
        }
    }
    if !changed && let Ok(kids) = dictionary.get(b"Kids") {
        let mut kids = deref(pdf, kids)?.as_array().map_err(string_error)?.clone();
        for child in &mut kids {
            if let Some(next) = unlink_parent_tree(pdf, child, key, ids, owner, depth + 1, budget)?
            {
                *child = next;
                changed = true;
                break;
            }
        }
        if changed {
            dictionary.set("Kids", kids);
        }
    }
    if !changed {
        return Ok(None);
    }
    if let Ok(id) = node.as_reference() {
        pdf.objects.insert(id, dictionary.into());
        Ok(Some(node.clone()))
    } else {
        Ok(Some(Object::Dictionary(dictionary)))
    }
}

pub(crate) fn tag_content(pdf: &Document, args: Value) -> Result<Value, String> {
    let args: Id = parse(args)?;
    let id = args.id();
    let tree = Tree::read(pdf)?;
    let tag = tree.tag(id)?;
    let numbers: BTreeMap<_, _> = pdf
        .get_pages()
        .into_iter()
        .map(|(number, id)| (id, number))
        .collect();
    let node = pdf.get_dictionary(id).map_err(string_error)?;
    let mut texts = BTreeMap::new();
    let mut result = Vec::new();
    for (page, mcid) in direct_content(pdf, node, tag.page, false)? {
        let Some(number) = numbers.get(&page) else {
            continue;
        };
        if let std::collections::btree_map::Entry::Vacant(entry) = texts.entry(page) {
            entry.insert(marked_texts(pdf, page)?);
        }
        let text = texts[&page].get(&mcid).map(String::as_str).unwrap_or("");
        result.push(json!({"page":number,"mcid":mcid,"text":text}));
    }
    Ok(json!({"count":result.len(),"content":result}))
}

fn marked_texts(pdf: &Document, page: ObjectId) -> Result<BTreeMap<i64, String>, String> {
    let fonts = pdf.get_page_fonts(page).map_err(string_error)?;
    let mut encoding = None;
    let mut text = BTreeMap::<i64, String>::new();
    let mut scopes = Vec::new();
    for stream in page_streams(pdf, page)? {
        for op in stream.operations {
            match op.operator.as_str() {
                "BDC" | "BMC" => {
                    if scopes.len() >= MAX_DEPTH {
                        return Err("marked content exceeds nesting limit".into());
                    }
                    scopes.push(marked_id(pdf, page, &op));
                }
                "EMC" => {
                    scopes.pop().ok_or("unpaired marked content")?;
                }
                "Tf" => {
                    encoding = op
                        .operands
                        .first()
                        .and_then(|font| font.as_name().ok())
                        .and_then(|name| fonts.get(name))
                        .and_then(|font| font.get_font_encoding_with_limit(pdf, MAX_CONTENT).ok());
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    if let Some(mcid) = scopes.iter().rev().find_map(|id| *id) {
                        let destination = text.entry(mcid).or_default();
                        let mut fragments = Vec::new();
                        if let Some(last) = op.operands.last() {
                            if let Ok(parts) = last.as_array() {
                                fragments
                                    .extend(parts.iter().filter_map(|value| value.as_str().ok()));
                            } else if let Ok(bytes) = last.as_str() {
                                fragments.push(bytes);
                            }
                        }
                        if matches!(op.operator.as_str(), "'" | "\"") && !destination.is_empty() {
                            destination.push(' ');
                        }
                        for bytes in fragments {
                            let decoded = encoding
                                .as_ref()
                                .and_then(|encoding| Document::decode_text(encoding, bytes).ok())
                                .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned());
                            destination.push_str(&decoded);
                        }
                    }
                }
                "T*" | "Td" | "TD" | "Tm" => {
                    if let Some(mcid) = scopes.iter().rev().find_map(|id| *id) {
                        let destination = text.entry(mcid).or_default();
                        if !destination.is_empty() && !destination.ends_with(' ') {
                            destination.push(' ');
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if !scopes.is_empty() {
        return Err("unpaired marked content".into());
    }
    for value in text.values_mut() {
        *value = value.trim().to_owned();
    }
    Ok(text)
}

#[derive(Default)]
struct Plan {
    ranges: Vec<ArtifactRange>,
    items: usize,
    unmanaged: bool,
}

struct ArtifactRange {
    operations: std::ops::Range<usize>,
    partition: usize,
}

impl Plan {
    fn add(&mut self, start: usize, end: usize, partition: usize) {
        self.items += 1;
        if let Some(last) = self.ranges.last_mut()
            && last.partition == partition
        {
            last.operations.end = end + 1;
        } else {
            self.ranges.push(ArtifactRange {
                operations: start..end + 1,
                partition,
            });
        }
    }
}

enum ArtifactText {
    Outside,
    Open {
        start: usize,
        partition: usize,
        eligible: bool,
        paint: TextPaint,
    },
}

enum TextPaint {
    Empty,
    Painted,
}

enum ArtifactPath {
    Empty,
    Building { start: usize, partition: usize },
}

fn artifact_plan(
    pdf: &Document,
    page: ObjectId,
    stream: &PageStream,
    claims: &BTreeSet<i64>,
) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let mut scopes = Vec::new();
    let mut partition = 0;
    let mut text = ArtifactText::Outside;
    let mut path = ArtifactPath::Empty;
    for (index, op) in stream.operations.iter().enumerate() {
        match op.operator.as_str() {
            "BMC" | "BDC" => {
                if scopes.len() >= MAX_DEPTH {
                    return Err("marked content exceeds nesting limit".into());
                }
                let marker = marked_id(pdf, page, op);
                let artifact =
                    op.operands.first().and_then(|value| value.as_name().ok()) == Some(b"Artifact");
                let owned = artifact || marker.is_some_and(|id| claims.contains(&id));
                plan.unmanaged |= marker.is_some() && !owned;
                scopes.push(owned);
                partition += 1;
            }
            "EMC" => {
                scopes.pop().ok_or("unpaired marked content")?;
                partition += 1;
            }
            "BT" => {
                if !matches!(text, ArtifactText::Outside) {
                    return Err("nested text objects".into());
                }
                text = ArtifactText::Open {
                    start: index,
                    partition,
                    eligible: scopes.is_empty(),
                    paint: TextPaint::Empty,
                };
            }
            "Tj" | "TJ" | "'" | "\"" => {
                if let ArtifactText::Open { paint, .. } = &mut text {
                    *paint = TextPaint::Painted;
                }
            }
            "ET" => {
                let ArtifactText::Open {
                    start,
                    partition: part,
                    eligible,
                    paint,
                } = std::mem::replace(&mut text, ArtifactText::Outside)
                else {
                    return Err("unpaired text object".into());
                };
                if eligible && part == partition && matches!(paint, TextPaint::Painted) {
                    plan.add(start, index, part);
                }
            }
            "m" | "l" | "c" | "v" | "y" | "h" | "re" | "W" | "W*" => {
                if matches!(path, ArtifactPath::Empty) {
                    path = ArtifactPath::Building {
                        start: index,
                        partition,
                    };
                }
            }
            "n" => {
                path = ArtifactPath::Empty;
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                if let ArtifactPath::Building {
                    start,
                    partition: part,
                } = std::mem::replace(&mut path, ArtifactPath::Empty)
                    && scopes.is_empty()
                    && part == partition
                {
                    plan.add(start, index, part);
                }
            }
            "Do" if scopes.is_empty() => {
                let name = op
                    .operands
                    .first()
                    .and_then(|name| name.as_name().ok())
                    .ok_or("unresolved page object")?;
                let object =
                    property(pdf, page, b"XObject", name).ok_or("unresolved page object")?;
                let stream = deref(pdf, object)?.as_stream().map_err(string_error)?;
                if stream.dict.has(b"StructParent") {
                    continue;
                }
                if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form") {
                    plan.unmanaged = true;
                    partition += 1;
                } else {
                    plan.add(index, index, partition);
                }
            }
            "sh" if scopes.is_empty() => plan.add(index, index, partition),
            _ => {}
        }
    }
    if !scopes.is_empty()
        || !matches!(text, ArtifactText::Outside)
        || !matches!(path, ArtifactPath::Empty)
    {
        return Err("content boundaries are unpaired within a stream".into());
    }
    Ok(plan)
}

fn wrap(mut operations: Vec<Operation>, ranges: &[ArtifactRange]) -> Vec<Operation> {
    for range in ranges.iter().rev().map(|entry| &entry.operations) {
        operations.insert(range.end, Operation::new("EMC", Vec::new()));
        operations.insert(range.start, artifact_open());
    }
    operations
}

fn mark_untagged(pdf: &mut Document, selection: Option<Vec<u32>>) -> Result<Value, String> {
    let pages = pdf.get_pages();
    let selected: BTreeSet<_> = if let Some(selection) = selection {
        if selection.is_empty() || selection.iter().any(|num| !pages.contains_key(num)) {
            return Err("selected page is out of range".into());
        }
        selection.into_iter().collect()
    } else {
        pages.keys().copied().collect()
    };
    let tree = Tree::read(pdf)?;
    let mut updated = Vec::new();
    let mut skipped = Vec::new();
    let mut notes = Vec::new();
    let mut total_items = 0;
    let mut total_sequences = 0;
    for number in selected {
        let page = pages[&number];
        let claims = tree.claims(pdf, page)?;
        if claims.is_empty()
            && !pdf
                .get_dictionary(page)
                .map_err(string_error)?
                .has(b"StructParents")
        {
            skipped.push(json!({"page":number,"reason":"the page has no tags"}));
            continue;
        }
        let planned = page_streams(pdf, page).and_then(|streams| {
            streams
                .into_iter()
                .map(|stream| {
                    let plan = artifact_plan(pdf, page, &stream, &claims)?;
                    Ok((stream, plan))
                })
                .collect::<Result<Vec<_>, String>>()
        });
        let plans = match planned {
            Ok(plans) => plans,
            Err(reason) => {
                skipped.push(json!({"page":number,"reason":reason}));
                continue;
            }
        };
        let items = plans.iter().map(|(_, plan)| plan.items).sum::<usize>();
        let sequences = plans
            .iter()
            .map(|(_, plan)| plan.ranges.len())
            .sum::<usize>();
        if plans.iter().any(|(_, plan)| plan.unmanaged) {
            notes.push(format!("Page {number} includes unresolved marked content or forms. Those objects were left for review."));
        }
        if items != 0 {
            let edits = plans
                .into_iter()
                .map(|(stream, plan)| {
                    let edit = (!plan.ranges.is_empty())
                        .then(|| wrap(stream.operations.clone(), &plan.ranges));
                    (stream, edit)
                })
                .collect();
            replace_streams(pdf, page, edits)?;
            updated.push(json!({"page":number,"items":items,"sequences":sequences}));
            total_items += items;
            total_sequences += sequences;
        }
    }
    if total_items != 0 {
        notes.push(format!("Marked {total_items} painted items as artifacts. Provide tags for any items that convey information."));
    }
    Ok(
        json!({"changed":total_items!=0,"items":total_items,"sequences":total_sequences,
        "notes":notes,"pages":updated,"skipped":skipped}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentArg {
    doc: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewArg {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
}

#[derive(Clone)]
struct TextBlock {
    first: usize,
    last: usize,
    text: String,
    size: f32,
    bold: bool,
    rect: Option<[f32; 4]>,
}

#[derive(Default)]
struct TextPage {
    blocks: Vec<TextBlock>,
    graphics: usize,
    images: usize,
    marked: bool,
}

enum TextObject {
    Outside,
    Inside(OpenTextBlock),
}

struct OpenTextBlock {
    block: TextBlock,
    line: [f32; 2],
    cursor: [f32; 2],
}

impl OpenTextBlock {
    fn move_line(&mut self, delta: [f32; 2]) {
        self.line[0] += delta[0];
        self.line[1] += delta[1];
        self.cursor = self.line;
    }

    fn next_line(&mut self, leading: f32) {
        self.line[1] -= leading;
        self.cursor = self.line;
    }
}

#[derive(Default)]
enum TextVisibility {
    #[default]
    Painted,
    Invisible,
}

#[derive(Default)]
struct TextParameters<'a> {
    leading: f32,
    size: f32,
    bold: bool,
    encoding: Option<lopdf::Encoding<'a>>,
    visibility: TextVisibility,
}

fn text_blocks(
    pdf: &Document,
    page: ObjectId,
    operations: &[Operation],
) -> Result<TextPage, String> {
    let fonts = pdf.get_page_fonts(page).map_err(string_error)?;
    let mut result = TextPage::default();
    let mut text = TextObject::Outside;
    let mut parameters = TextParameters::default();
    for (index, op) in operations.iter().enumerate() {
        let number = |index: usize| {
            op.operands
                .get(index)
                .and_then(|value| value.as_float().ok())
                .filter(|value| value.is_finite())
                .ok_or("invalid numeric operand in a text object")
        };
        match op.operator.as_str() {
            "BT" => {
                if matches!(text, TextObject::Inside(_)) {
                    return Err("text objects are nested".into());
                }
                text = TextObject::Inside(OpenTextBlock {
                    block: TextBlock {
                        first: index,
                        last: index,
                        text: String::new(),
                        size: 0.,
                        bold: false,
                        rect: None,
                    },
                    line: [0., 0.],
                    cursor: [0., 0.],
                });
            }
            "ET" => {
                let TextObject::Inside(OpenTextBlock {
                    block: mut current, ..
                }) = std::mem::replace(&mut text, TextObject::Outside)
                else {
                    return Err("text object ends without an opening operator".into());
                };
                current.last = index;
                if !current.text.trim().is_empty() {
                    result.blocks.push(current);
                }
            }
            "Tf" => {
                if let Some(font) = op
                    .operands
                    .first()
                    .and_then(|value| value.as_name().ok())
                    .and_then(|font| fonts.get(font))
                {
                    let name = font
                        .get(b"BaseFont")
                        .and_then(Object::as_name)
                        .ok()
                        .unwrap_or_default();
                    parameters.bold = name.windows(4).any(|w| w.eq_ignore_ascii_case(b"bold"));
                    parameters.encoding = font.get_font_encoding_with_limit(pdf, MAX_CONTENT).ok();
                } else {
                    parameters.encoding = None;
                    parameters.bold = false;
                }
                parameters.size = number(1)?.abs();
            }
            "Tm" => {
                let line = [number(4)?, number(5)?];
                if let TextObject::Inside(current) = &mut text {
                    current.line = line;
                    current.cursor = line;
                }
            }
            "TD" | "Td" => {
                let y = number(1)?;
                let x = number(0)?;
                if let TextObject::Inside(current) = &mut text {
                    current.move_line([x, y]);
                }
                if op.operator == "TD" {
                    parameters.leading = -y;
                }
            }
            "TL" => parameters.leading = number(0)?,
            "T*" => {
                if let TextObject::Inside(current) = &mut text {
                    current.next_line(parameters.leading);
                }
            }
            "Tr" => {
                parameters.visibility = if number(0)? == 3. {
                    TextVisibility::Invisible
                } else {
                    TextVisibility::Painted
                };
            }
            "Tj" | "TJ" | "'" | "\"" => {
                let TextObject::Inside(current) = &mut text else {
                    return Err("text painting occurs outside a text object".into());
                };
                if matches!(parameters.visibility, TextVisibility::Invisible) {
                    continue;
                }
                if matches!(op.operator.as_str(), "'" | "\"") {
                    current.next_line(parameters.leading);
                }
                let mut bytes = Vec::new();
                if let Some(value) = op.operands.last() {
                    match value {
                        Object::String(data, _) => bytes.extend_from_slice(data),
                        Object::Array(data) => {
                            for item in data {
                                if let Ok(bytes_in_item) = item.as_str() {
                                    bytes.extend_from_slice(bytes_in_item);
                                } else if item.as_float().is_ok_and(|adjust| adjust < -200.) {
                                    bytes.push(b' ');
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if bytes.is_empty() {
                    continue;
                }
                let value = if let Some(encoding) = &parameters.encoding {
                    Document::decode_text(encoding, &bytes).map_err(string_error)?
                } else {
                    String::from_utf8(bytes).map_err(string_error)?
                };
                if !current.block.text.is_empty() {
                    current.block.text.push(' ');
                }
                current.block.text.push_str(&value);
                if parameters.size > current.block.size {
                    current.block.size = parameters.size;
                    current.block.bold = parameters.bold;
                }
                let advance = value
                    .chars()
                    .map(|ch| match ch {
                        ' ' | '.' | ',' | 'i' | 'j' | 'l' => 0.3_f32,
                        'm' | 'w' | 'M' | 'W' | '@' => 0.86,
                        'A'..='Z' => 0.68,
                        _ => 0.53,
                    })
                    .sum::<f32>()
                    * parameters.size;
                let rect = [
                    current.cursor[0],
                    current.cursor[1] - parameters.size * 0.25,
                    current.cursor[0] + advance,
                    current.cursor[1] + parameters.size * 0.9,
                ];
                current.block.rect = Some(current.block.rect.map_or(rect, |old| union(old, rect)));
                current.cursor[0] += advance;
            }
            "BDC" | "BMC" | "EMC" => result.marked = true,
            "Do" => {
                let subtype = op
                    .operands
                    .first()
                    .and_then(|object| object.as_name().ok())
                    .and_then(|name| property(pdf, page, b"XObject", name))
                    .and_then(|value| deref(pdf, value).ok())
                    .and_then(|obj| obj.as_stream().ok())
                    .and_then(|stream| stream.dict.get(b"Subtype").and_then(Object::as_name).ok());
                if subtype == Some(b"Image") {
                    result.images += 1;
                } else {
                    result.graphics += 1;
                }
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "sh" => result.graphics += 1,
            _ => {}
        }
    }
    if matches!(text, TextObject::Inside(_)) {
        return Err("text object is missing its end operator".into());
    }
    Ok(result)
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn role_sizes<'a>(blocks: impl Iterator<Item = &'a TextBlock>) -> (f32, Vec<f32>) {
    let mut body_sizes = BTreeMap::<u32, usize>::new();
    for block in blocks {
        let key = (block.size * 10.).round() as u32;
        *body_sizes.entry(key).or_default() += block.text.split_whitespace().count();
    }
    let body = body_sizes
        .iter()
        .max_by_key(|(size, count)| (**count, std::cmp::Reverse(**size)))
        .map_or(0., |(size, _)| *size as f32 / 10.);
    let headings = body_sizes
        .into_keys()
        .rev()
        .map(|size| size as f32 / 10.)
        .filter(|size| *size >= body * 1.15 && *size > body)
        .take(6)
        .collect();
    (body, headings)
}

fn proposed_role(block: &TextBlock, body: f32, headings: &[f32]) -> &'static str {
    const HEADINGS: [&str; 6] = ["H1", "H2", "H3", "H4", "H5", "H6"];
    if let Some(rank) = headings
        .iter()
        .position(|size| (*size - block.size).abs() < 0.1)
    {
        return HEADINGS[rank];
    }
    if block.bold && body > 0. && block.size > body && block.text.split_whitespace().count() <= 16 {
        return HEADINGS[headings.len().min(5)];
    }
    "P"
}

pub(crate) fn preview(pdf: &Document, args: Value) -> Result<Value, String> {
    let args: PreviewArg = parse(args)?;
    let page = *pdf
        .get_pages()
        .get(&args.page)
        .ok_or("page number is out of range")?;
    let mut blocks = Vec::<TextBlock>::new();
    let mut images = 0;
    for stream in page_streams(pdf, page)? {
        let data = text_blocks(pdf, page, &stream.operations)?;
        images += data.images;
        for block in data.blocks {
            let merged = blocks.last_mut().filter(|last| {
                let same_style = (last.size - block.size).abs() < 0.1 && last.bold == block.bold;
                same_style
                    && last.rect.zip(block.rect).is_some_and(|(a, b)| {
                        (a[0] - b[0]).abs() <= block.size && (a[1] - b[1]).abs() <= block.size * 2.
                    })
            });
            if let Some(last) = merged {
                last.text.push(' ');
                last.text.push_str(&block.text);
                last.rect = last.rect.zip(block.rect).map(|(a, b)| union(a, b));
            } else {
                blocks.push(block);
            }
        }
    }
    let (body, headings) = role_sizes(blocks.iter());
    let candidates:Vec<_>=blocks.iter().map(|block|{
        let role=proposed_role(block,body,&headings);
        let text:String=block.text.chars().take(300).collect();
        let reason=if role=="P"{"Visible text needs a semantic role review."}else{"Text size and weight suggest a heading."};
        json!({"bbox_user_space":block.rect,"bold":block.bold,"font_size":block.size,"needs_review":true,
            "reason":reason,"text_truncated":text.len()!=block.text.len(),"text":text,"type":role})
    }).collect();
    Ok(
        json!({"candidates":candidates,"existing_structure":pdf.catalog().map_err(string_error)?.has(b"StructTreeRoot"),
        "note":"Review candidate roles and verify that graphics, tables, lists, and annotations have appropriate tags.",
        "page":args.page,"unclassified_images":images,"unclassified_text_blocks":0}),
    )
}

struct TagRoot {
    root: ObjectId,
    document: ObjectId,
    children: Vec<Object>,
    nums: Vec<Object>,
}

impl TagRoot {
    fn new(pdf: &mut Document) -> Result<Self, String> {
        if pdf.catalog().map_err(string_error)?.has(b"StructTreeRoot") {
            return Err("existing structure requires review before adding automatic tags".into());
        }
        Ok(Self {
            root: pdf.new_object_id(),
            document: pdf.new_object_id(),
            children: Vec::new(),
            nums: Vec::new(),
        })
    }

    fn finish(self, pdf: &mut Document) -> Result<(), String> {
        let next = u32::try_from(self.nums.len() / 2).map_err(string_error)?;
        let parent_tree = pdf.add_object(dictionary! {"Nums"=>self.nums});
        pdf.objects.insert(
            self.document,
            dictionary! {"Type"=>"StructElem","S"=>"Document",
            "P"=>self.root,"K"=>self.children}
            .into(),
        );
        pdf.objects.insert(
            self.root,
            dictionary! {"Type"=>"StructTreeRoot","K"=>self.document,
            "ParentTree"=>parent_tree,"ParentTreeNextKey"=>next}
            .into(),
        );
        let mut marked = dictionary_entry(pdf, pdf.catalog().map_err(string_error)?, b"MarkInfo")
            .cloned()
            .unwrap_or_default();
        marked.set("Marked", true);
        let catalog = pdf.catalog_mut().map_err(string_error)?;
        catalog.set("MarkInfo", marked);
        catalog.set("StructTreeRoot", self.root);
        Ok(())
    }
}

struct AutoPage {
    number: u32,
    page: ObjectId,
    bounds: [f32; 4],
    streams: Vec<(PageStream, Vec<TextBlock>)>,
}

fn page_bounds(pdf: &Document, page: ObjectId) -> Result<[f32; 4], String> {
    let inspect = crate::pdf::Summary { document: pdf };
    let bbox = inspect
        .inherited(page, b"CropBox")
        .or_else(|| inspect.inherited(page, b"MediaBox"))
        .ok_or("page lacks bounds")?;
    let values = bbox
        .as_array()
        .map_err(string_error)?
        .iter()
        .map(Object::as_float)
        .collect::<Result<Vec<_>, _>>()
        .map_err(string_error)?;
    values
        .try_into()
        .map_err(|_| "page bounds do not contain four coordinates".into())
}

fn autotag(pdf: &mut Document, doc: usize) -> Result<Value, String> {
    let mut root = TagRoot::new(pdf)?;
    if pdf.catalog().map_err(string_error)?.has(b"AcroForm") {
        return Err("interactive forms require separate tagging".into());
    }
    let mut planned = Vec::new();
    let mut count = 0;
    for (number, page) in pdf.get_pages() {
        let dictionary = pdf.get_dictionary(page).map_err(string_error)?;
        if dictionary.has(b"StructParents") || dictionary.has(b"StructParent") {
            return Err("existing page structure requires review".into());
        }
        if !annotation_references(pdf, page)?.is_empty() {
            return Err("page annotations require separate tagging".into());
        }
        let bounds = page_bounds(pdf, page)?;
        let mut streams = Vec::new();
        for stream in page_streams(pdf, page)? {
            let analyzed = text_blocks(pdf, page, &stream.operations)?;
            if analyzed.graphics > 0 || analyzed.images > 0 || analyzed.marked {
                return Err(format!(
                    "page {number} includes graphics or marked content requiring separate review"
                ));
            }
            count += analyzed.blocks.len();
            if count > MAX_NODES {
                return Err("automatic tagging exceeds the document object budget".into());
            }
            streams.push((stream, analyzed.blocks));
        }
        planned.push(AutoPage {
            number,
            page,
            bounds,
            streams,
        });
    }
    if count == 0 {
        return Err("no visible text objects were found to tag".into());
    }
    let (body, headings) = role_sizes(
        planned
            .iter()
            .flat_map(|page| page.streams.iter())
            .flat_map(|(_, blocks)| blocks.iter()),
    );
    let mut repeated = BTreeMap::<(bool, String), BTreeSet<u32>>::new();
    let increment = |block: &TextBlock, bounds: [f32; 4]| -> Option<(bool, String)> {
        let rect = block.rect?;
        let height = bounds[3] - bounds[1];
        let top = rect[3] >= bounds[3] - 0.1 * height;
        let bottom = rect[1] <= bounds[1] + 0.1 * height;
        if !top && !bottom {
            return None;
        }
        let text = block.text.trim();
        let key = if text.chars().all(|ch| ch.is_ascii_digit()) {
            String::from("#")
        } else {
            text.to_owned()
        };
        Some((top, key))
    };
    for page in &planned {
        for block in page.streams.iter().flat_map(|(_, blocks)| blocks.iter()) {
            if let Some(key) = increment(block, page.bounds) {
                repeated.entry(key).or_default().insert(page.number);
            }
        }
    }
    let min_repeats = (planned.len() / 2 + 1).max(3);
    let mut running = Vec::new();
    for planned in planned {
        let mut links = Vec::new();
        let mut streams = Vec::new();
        for (stream, blocks) in planned.streams {
            let mut inserts = Vec::new();
            for block in blocks {
                let artifact = increment(&block, planned.bounds).filter(|key| {
                    repeated
                        .get(key)
                        .is_some_and(|pages| pages.len() >= min_repeats)
                });
                let mark = if let Some((top, _)) = artifact {
                    running.push(json!({"page":planned.number,"text":block.text,"type":if top{"header"}else{"footer"}}));
                    Operation::new(
                        "BDC",
                        vec![
                            Object::Name(b"Artifact".to_vec()),
                            dictionary! {"Type"=>"Pagination"}.into(),
                        ],
                    )
                } else {
                    let mcid = u32::try_from(links.len()).map_err(string_error)?;
                    let role = proposed_role(&block, body, &headings);
                    let tag=pdf.add_object(dictionary!{"Type"=>"StructElem","S"=>role,"P"=>root.document,"Pg"=>planned.page,"K"=>mcid});
                    root.children.push(tag.into());
                    links.push(Object::Reference(tag));
                    Operation::new(
                        "BDC",
                        vec![
                            Object::Name(role.as_bytes().to_vec()),
                            dictionary! {"MCID"=>mcid}.into(),
                        ],
                    )
                };
                inserts.push((block.first, block.last, mark));
            }
            let edited = if inserts.is_empty() {
                None
            } else {
                let mut ops = stream.operations.clone();
                for (first, last, mark) in inserts.into_iter().rev() {
                    ops.insert(last + 1, Operation::new("EMC", Vec::new()));
                    ops.insert(first, mark);
                }
                Some(ops)
            };
            streams.push((stream, edited));
        }
        if !links.is_empty() {
            let key = u32::try_from(root.nums.len() / 2).map_err(string_error)?;
            pdf.get_dictionary_mut(planned.page)
                .map_err(string_error)?
                .set("StructParents", key);
            root.nums.extend([key.into(), Object::Array(links)]);
        }
        replace_streams(pdf, planned.page, streams)?;
    }
    let count = root.children.len() + 1;
    root.finish(pdf)?;
    let output = tags(pdf, doc)?;
    Ok(
        json!({"count":count,"tags":output["tags"],"running_count":running.len(),
        "running_text":running,"note":"The automatic roles are suggestions. Review the headings, reading order, and pagination artifacts."}),
    )
}

fn annotation_references(pdf: &Document, page: ObjectId) -> Result<Vec<Object>, String> {
    let node = pdf.get_dictionary(page).map_err(string_error)?;
    let Ok(annots) = node.get(b"Annots") else {
        return Ok(Vec::new());
    };
    let entries = deref(pdf, annots)?;
    if entries.is_null() {
        return Ok(Vec::new());
    }
    Ok(entries.as_array().map_err(string_error)?.clone())
}

fn autotag_fields(pdf: &mut Document) -> Result<Value, String> {
    let mut root = TagRoot::new(pdf)?;
    dictionary_entry(pdf, pdf.catalog().map_err(string_error)?, b"AcroForm")?;
    let mut widgets = BTreeSet::new();
    for (number, page) in pdf.get_pages() {
        for annotation in annotation_references(pdf, page)? {
            let dictionary = deref(pdf, &annotation)?.as_dict().map_err(string_error)?;
            if dictionary.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Widget") {
                continue;
            }
            let widget = annotation.as_reference().map_err(string_error)?;
            if !widgets.insert(widget) {
                return Err(format!(
                    "widget appears more than once, including on page {number}"
                ));
            }
            if dictionary.has(b"StructParent") {
                return Err("widget already has a structure parent".into());
            }
            if widgets.len() > MAX_NODES {
                return Err("too many widgets to tag".into());
            }
            let key = u32::try_from(root.nums.len() / 2).map_err(string_error)?;
            let tag = pdf.add_object(
                dictionary! {"Type"=>"StructElem","S"=>"Form","P"=>root.document,"Pg"=>page,
                "K"=>dictionary!{"Type"=>"OBJR","Pg"=>page,"Obj"=>widget}},
            );
            pdf.get_dictionary_mut(widget)
                .map_err(string_error)?
                .set("StructParent", key);
            root.children.push(Object::Reference(tag));
            root.nums.extend([key.into(), Object::Reference(tag)]);
        }
    }
    if widgets.is_empty() {
        return Err("no page widgets were found to tag".into());
    }
    root.finish(pdf)?;
    Ok(json!({"status":"passed","remaining_findings":0,
        "note":"This operation added tags for form widgets. Review page text, figures, links, and reading order separately."}))
}
