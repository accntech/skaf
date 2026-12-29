use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string, dictionary, text_string};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::pdf::Summary;

const MAX_DEPTH: usize = 33;
const MAX_NODES: usize = 100_000;
const MAX_JSON: usize = 16 * 1024 * 1024;
type Position = Vec<usize>;

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "bookmark_add",
        "bookmark_rename",
        "bookmark_delete",
        "bookmark_move",
        "bookmark_set_page",
        "bookmark_set_style",
        "bookmark_import",
        "bookmark_from_structure",
        "bookmark_from_text_styles",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let path = json!({"type":"array","items":id});
    let title = json!({"type":"string","minLength":1});
    let coord = json!({"type":"number","minimum":-1000000,"maximum":1000000});
    let bool_schema = json!({"type":"boolean"});
    [
        ("bookmark_add","Create a page bookmark.",json!(["doc","title","page"]),
            json!({"doc":id,"title":title,"page":id,"top":coord,"left":coord,"parent":path,"position":id})),
        ("bookmark_rename","Change a bookmark title.",json!(["doc","path","title"]),
            json!({"doc":id,"path":path,"title":title})),
        ("bookmark_delete","Delete a bookmark and its descendants.",json!(["doc","path"]),json!({"doc":id,"path":path})),
        ("bookmark_move","Move an outline branch to a new position.",json!(["doc","path"]),
            json!({"doc":id,"path":path,"parent":path,"position":id})),
        ("bookmark_set_page","Change the destination page of a bookmark.",json!(["doc","path","page"]),
            json!({"doc":id,"path":path,"page":id})),
        ("bookmark_set_style","Set the color and font emphasis of a bookmark.",json!(["doc","path"]),
            json!({"doc":id,"path":path,"bold":bool_schema,"italic":bool_schema,
             "color":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":0,"maximum":1}}})),
        ("bookmark_export","Export an outline or an individual branch as JSON.",json!(["doc"]),
            json!({"doc":id,"path":path,"out":{"type":"string"}})),
        ("bookmark_import","Import an outline from JSON.",json!(["doc"]),
            json!({"doc":id,"bookmarks":{"type":"array","minItems":1,"items":{"type":"object"}},
                "file":{"type":"string"},"parent":path,"position":id,"replace":bool_schema})),
        ("bookmark_copy","Copy all or part of an outline between documents.",json!(["doc","from"]),
            json!({"doc":id,"from":id,"parent":path,"path":path,"position":id,"replace":bool_schema})),
        ("bookmark_suggest","Propose a bookmark tree from document headings.",json!(["doc"]),json!({"doc":id})),
        ("bookmark_from_structure","Build bookmarks from tagged document headings.",json!(["doc"]),json!({"doc":id})),
        ("bookmark_from_text_styles","Build bookmarks from selected heading styles.",json!(["doc","levels"]),
            json!({"doc":id,"levels":{"type":"array","minItems":1,"maxItems":9,"items":{"type":"object",
                "required":["font","size"],"properties":{"font":{"type":"string","minLength":1},
                 "size":{"type":"number","exclusiveMinimum":0},"bold":bool_schema,"italic":bool_schema}}}})),
    ].into_iter().map(|(name,description,required,properties)|json!({
        "name":name,"description":description,"read_only":name=="bookmark_suggest","command":null,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    #[serde(rename = "doc")]
    _doc: usize,
    title: String,
    page: u32,
    top: Option<f32>,
    left: Option<f32>,
    parent: Option<Position>,
    position: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    #[serde(rename = "doc")]
    _doc: usize,
    path: Position,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Select {
    #[serde(rename = "doc")]
    _doc: usize,
    path: Position,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    #[serde(rename = "doc")]
    _doc: usize,
    path: Position,
    parent: Option<Position>,
    position: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(rename = "doc")]
    _doc: usize,
    path: Position,
    page: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Style {
    #[serde(rename = "doc")]
    _doc: usize,
    path: Position,
    color: Option<[f32; 3]>,
    bold: Option<bool>,
    italic: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Out {
    #[serde(rename = "doc")]
    _doc: usize,
    path: Option<Position>,
    out: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct In {
    #[serde(rename = "doc")]
    _doc: usize,
    bookmarks: Option<Vec<Portable>>,
    file: Option<PathBuf>,
    parent: Option<Position>,
    position: Option<usize>,
    #[serde(default)]
    replace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Copy {
    #[serde(rename = "doc")]
    _doc: usize,
    #[serde(rename = "from")]
    _from: usize,
    path: Option<Position>,
    parent: Option<Position>,
    position: Option<usize>,
    #[serde(default)]
    replace: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Portable {
    title: String,
    page: Option<u32>,
    #[serde(default)]
    open: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    children: Vec<Portable>,
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<View>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "is_false")]
    bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    italic: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct View {
    #[serde(rename = "type")]
    kind: String,
    values: Vec<Option<f32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportFile {
    bookmarks: Vec<Portable>,
    #[serde(default)]
    truncated: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone)]
struct Node {
    fields: Dictionary,
    open: bool,
    children: Vec<Node>,
}

struct Outline {
    catalog: ObjectId,
    old: Option<Object>,
    fields: Dictionary,
    nodes: Vec<Node>,
    truncated: bool,
}

pub(crate) struct Change {
    label: &'static str,
    catalog: ObjectId,
    old: Option<Object>,
    new: Option<ObjectId>,
    objects: Vec<(ObjectId, Object)>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        let catalog = pdf
            .get_dictionary_mut(self.catalog)
            .map_err(|e| e.to_string())?;
        if forward {
            if let Some(id) = self.new {
                catalog.set("Outlines", id);
            } else {
                catalog.remove(b"Outlines");
            }
            pdf.objects.extend(self.objects.iter().cloned());
        } else {
            if let Some(previous) = &self.old {
                catalog.set("Outlines", previous.clone());
            } else {
                catalog.remove(b"Outlines");
            }
            for (id, _) in &self.objects {
                pdf.objects.remove(id);
            }
        }
        Ok(())
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Value, Change), String> {
    let outline = Outline::read(pdf)?;
    if outline.truncated {
        return Err("the existing outline exceeds the editable bookmark depth".into());
    }
    let mut outline = outline;
    let label = match name {
        "bookmark_add" => {
            let args: Add = decode(args)?;
            let page = page_id(pdf, args.page)?;
            let (left, top) = destination_point(pdf, page, args.left, args.top)?;
            let mut node = Node::with_title(valid_title(&args.title)?);
            set_destination(&mut node, page, "XYZ", &[left, top, None]);
            insert(
                &mut outline.nodes,
                args.parent.as_deref(),
                args.position,
                vec![node],
            )?;
            "Add bookmark"
        }
        "bookmark_rename" => {
            let args: Rename = decode(args)?;
            node_mut(&mut outline.nodes, &args.path)?
                .fields
                .set("Title", text_string(valid_title(&args.title)?));
            "Rename bookmark"
        }
        "bookmark_delete" => {
            let args: Select = decode(args)?;
            remove(&mut outline.nodes, &args.path)?;
            "Delete bookmark"
        }
        "bookmark_move" => {
            let args: Move = decode(args)?;
            let mut parent = args.parent.unwrap_or_default();
            if parent.starts_with(&args.path) {
                return Err("a bookmark cannot move into itself or its descendants".into());
            }
            let (&index, siblings) = args
                .path
                .split_last()
                .ok_or("bookmark path must not be empty")?;
            if parent.len() > siblings.len()
                && parent.starts_with(siblings)
                && parent[siblings.len()] > index
            {
                parent[siblings.len()] -= 1;
            }
            let branch = remove(&mut outline.nodes, &args.path)?;
            insert(
                &mut outline.nodes,
                Some(&parent),
                args.position,
                vec![branch],
            )?;
            "Move bookmark"
        }
        "bookmark_set_page" => {
            let args: Page = decode(args)?;
            let page = page_id(pdf, args.page)?;
            let node = node_mut(&mut outline.nodes, &args.path)?;
            set_destination(node, page, "XYZ", &[None, None, None]);
            "Set bookmark destination"
        }
        "bookmark_set_style" => {
            let args: Style = decode(args)?;
            let node = node_mut(&mut outline.nodes, &args.path)?;
            if let Some(color) = args.color {
                apply_color(node, color)?;
            }
            let mut flags = node
                .fields
                .get(b"F")
                .and_then(Object::as_i64)
                .unwrap_or_default();
            for (value, bit) in [(args.bold, 2), (args.italic, 1)] {
                if let Some(value) = value {
                    if value {
                        flags |= bit;
                    } else {
                        flags &= !bit;
                    }
                }
            }
            if flags == 0 {
                node.fields.remove(b"F");
            } else {
                node.fields.set("F", flags);
            }
            "Style"
        }
        "bookmark_import" => {
            let args: In = decode(args)?;
            let (nodes, truncated) = match (args.bookmarks, args.file) {
                (Some(nodes), None) => (nodes, false),
                (None, Some(path)) => {
                    let bytes = read(&path)?;
                    if bytes.len() > MAX_JSON {
                        return Err("bookmark file exceeds 16 MiB".into());
                    }
                    let file: ExportFile =
                        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                    (file.bookmarks, file.truncated)
                }
                _ => return Err("give exactly one of bookmarks and file".into()),
            };
            return import(
                pdf,
                outline,
                nodes,
                Placement {
                    parent: args.parent,
                    position: args.position,
                    replace: args.replace,
                },
                truncated,
            );
        }
        "bookmark_from_structure" | "bookmark_from_text_styles" => {
            return build_headings(pdf, outline, name, args);
        }
        _ => return Err(format!("unknown tool {name:?}")),
    };
    finish(pdf, outline, label, json!({}))
}

pub(crate) fn copy(
    from: &Document,
    to: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let args: Copy = decode(args)?;
    let outline = Outline::read(from)?;
    let nodes = portable_selection(from, &outline.nodes, args.path.as_deref())?;
    let target = Outline::read(to)?;
    if target.truncated {
        return Err("the destination outline exceeds the editable bookmark depth".into());
    }
    import(
        to,
        target,
        nodes,
        Placement {
            parent: args.parent,
            position: args.position,
            replace: args.replace,
        },
        outline.truncated,
    )
}

pub(crate) fn export(
    pdf: &Document,
    args: Value,
) -> Result<(Option<PathBuf>, Vec<u8>, Value), String> {
    let args: Out = decode(args)?;
    let outline = Outline::read(pdf)?;
    let nodes = portable_selection(pdf, &outline.nodes, args.path.as_deref())?;
    let mut result = json!({"bookmarks":nodes,"truncated":outline.truncated});
    let bytes = if args.out.is_some() {
        if !outline.truncated {
            result
                .as_object_mut()
                .ok_or("expected a bookmark report")?
                .remove("truncated");
        }
        let mut bytes = serde_json::to_vec_pretty(&result).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_JSON {
            return Err("bookmark export exceeds 16 MiB".into());
        }
        bytes.push(b'\n');
        result["truncated"] = json!(outline.truncated);
        bytes
    } else {
        Vec::new()
    };
    Ok((args.out, bytes, result))
}

struct Placement {
    parent: Option<Position>,
    position: Option<usize>,
    replace: bool,
}

fn import(
    pdf: &mut Document,
    mut outline: Outline,
    nodes: Vec<Portable>,
    placement: Placement,
    truncated: bool,
) -> Result<(Value, Change), String> {
    if nodes.is_empty() {
        return Err("no bookmarks to import".into());
    }
    let parent = placement.parent.as_deref().unwrap_or_default();
    if placement.replace && !parent.is_empty() {
        return Err("replace cannot be used with a parent bookmark".into());
    }
    let mut path = Vec::new();
    let mut unmapped = Vec::new();
    let pages = pdf.get_pages();
    let mut visited = 0;
    let branch = from_portable(
        nodes,
        &pages,
        parent.len(),
        &mut path,
        &mut unmapped,
        &mut visited,
    )?;
    if placement.replace {
        outline.nodes = branch;
    } else {
        insert(&mut outline.nodes, Some(parent), placement.position, branch)?;
    }
    finish(
        pdf,
        outline,
        "Import bookmarks",
        json!({"unmapped":unmapped,"truncated":truncated}),
    )
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| e.to_string())
}

fn valid_title(title: &str) -> Result<&str, String> {
    let title = title.trim();
    if title.is_empty() || title.len() > MAX_JSON {
        return Err("invalid bookmark title".into());
    }
    Ok(title)
}

fn page_id(pdf: &Document, page: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

fn pick(path: &[usize]) -> Result<(usize, &[usize]), String> {
    let (&index, tail) = path
        .split_first()
        .ok_or("bookmark path must not be empty")?;
    let index = index
        .checked_sub(1)
        .ok_or("bookmark positions are 1-based")?;
    Ok((index, tail))
}

fn node<'a>(nodes: &'a [Node], path: &[usize]) -> Result<&'a Node, String> {
    let (index, tail) = pick(path)?;
    let current = nodes.get(index).ok_or("bookmark path does not exist")?;
    if tail.is_empty() {
        Ok(current)
    } else {
        node(&current.children, tail)
    }
}

fn node_mut<'a>(nodes: &'a mut [Node], path: &[usize]) -> Result<&'a mut Node, String> {
    let (index, tail) = pick(path)?;
    let current = nodes.get_mut(index).ok_or("bookmark path does not exist")?;
    if tail.is_empty() {
        Ok(current)
    } else {
        node_mut(&mut current.children, tail)
    }
}

fn insert(
    nodes: &mut Vec<Node>,
    parent: Option<&[usize]>,
    position: Option<usize>,
    branch: Vec<Node>,
) -> Result<(), String> {
    let siblings = if let Some(path) = parent.filter(|path| !path.is_empty()) {
        let parent = node_mut(nodes, path)?;
        parent.open = true;
        &mut parent.children
    } else {
        nodes
    };
    let index = match position {
        Some(position) => position
            .checked_sub(1)
            .ok_or("bookmark position must be positive")?
            .min(siblings.len()),
        None => siblings.len(),
    };
    siblings.splice(index..index, branch);
    Ok(())
}

fn remove(nodes: &mut Vec<Node>, path: &[usize]) -> Result<Node, String> {
    let (index, tail) = pick(path)?;
    if index >= nodes.len() {
        return Err("bookmark path does not exist".into());
    }
    if tail.is_empty() {
        return Ok(nodes.remove(index));
    }
    let parent = &mut nodes[index];
    let removed = remove(&mut parent.children, tail)?;
    if parent.children.is_empty() {
        parent.open = false;
    }
    Ok(removed)
}

impl Node {
    fn with_title(title: &str) -> Self {
        Self {
            fields: dictionary! {"Title"=>text_string(title)},
            open: false,
            children: Vec::new(),
        }
    }
}

impl Outline {
    fn read(pdf: &Document) -> Result<Self, String> {
        let catalog = pdf
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .map_err(|e| e.to_string())?;
        let root = pdf.get_dictionary(catalog).map_err(|e| e.to_string())?;
        let old = root.get(b"Outlines").ok().cloned();
        let mut truncated = false;
        let mut visited = BTreeSet::new();
        let (fields, nodes) = match &old {
            None | Some(Object::Null) => (dictionary! {"Type"=>"Outlines"}, Vec::new()),
            Some(outline) => {
                let (_, object) = pdf.dereference(outline).map_err(|e| e.to_string())?;
                let mut fields = object
                    .as_dict()
                    .map_err(|_| "invalid outline dictionary")?
                    .clone();
                let first = fields.get(b"First").ok().cloned();
                let siblings = read_siblings(pdf, first, 1, &mut visited, &mut truncated)?;
                for key in [b"First".as_slice(), b"Last", b"Count"] {
                    fields.remove(key);
                }
                (fields, siblings)
            }
        };
        Ok(Self {
            catalog,
            old,
            fields,
            nodes,
            truncated,
        })
    }
}

fn read_siblings(
    pdf: &Document,
    mut first: Option<Object>,
    depth: usize,
    visited: &mut BTreeSet<ObjectId>,
    truncated: &mut bool,
) -> Result<Vec<Node>, String> {
    let mut nodes = Vec::new();
    while let Some(item) = first.take().filter(|value| !matches!(value, Object::Null)) {
        if depth > MAX_DEPTH {
            *truncated = true;
            break;
        }
        let (id, obj) = pdf.dereference(&item).map_err(|e| e.to_string())?;
        let id = id.ok_or("expected an indirect bookmark node")?;
        if !visited.insert(id) {
            return Err("cyclic or shared bookmark entry".into());
        }
        if visited.len() > MAX_NODES {
            return Err("bookmark tree exceeds 100000 entries".into());
        }
        let mut fields = obj.as_dict().map_err(|_| "invalid bookmark node")?.clone();
        first = fields.get(b"Next").ok().cloned();
        let open = fields
            .get(b"Count")
            .and_then(Object::as_i64)
            .unwrap_or_default()
            > 0;
        let children = read_siblings(
            pdf,
            fields.get(b"First").ok().cloned(),
            depth + 1,
            visited,
            truncated,
        )?;
        for key in [
            b"First".as_slice(),
            b"Last",
            b"Prev",
            b"Next",
            b"Count",
            b"Parent",
        ] {
            fields.remove(key);
        }
        nodes.push(Node {
            fields,
            open,
            children,
        });
    }
    Ok(nodes)
}

fn finish(
    pdf: &mut Document,
    outline: Outline,
    label: &'static str,
    extras: Value,
) -> Result<(Value, Change), String> {
    validate_tree(&outline.nodes, 1, &mut 0)?;
    let mut objects = Vec::new();
    let new = if outline.nodes.is_empty() {
        None
    } else {
        let root = pdf.new_object_id();
        let (ids, visible) = build_siblings(pdf, outline.nodes, root, &mut objects);
        let mut fields = outline.fields;
        fields.set("First", ids[0]);
        fields.set("Last", ids[ids.len() - 1]);
        fields.set("Count", visible as i64);
        objects.push((root, Object::Dictionary(fields)));
        Some(root)
    };
    let change = Change {
        label,
        catalog: outline.catalog,
        old: outline.old,
        new,
        objects,
    };
    change.apply(pdf, true)?;
    Ok((extras, change))
}

fn validate_tree(nodes: &[Node], depth: usize, count: &mut usize) -> Result<(), String> {
    if !nodes.is_empty() && depth > MAX_DEPTH {
        return Err("bookmark depth exceeds 33 levels".into());
    }
    *count += nodes.len();
    if *count > MAX_NODES {
        return Err("bookmark tree exceeds 100000 entries".into());
    }
    for node in nodes {
        validate_tree(&node.children, depth + 1, count)?;
    }
    Ok(())
}

fn build_siblings(
    pdf: &mut Document,
    nodes: Vec<Node>,
    parent: ObjectId,
    objects: &mut Vec<(ObjectId, Object)>,
) -> (Vec<ObjectId>, usize) {
    let ids: Vec<_> = (0..nodes.len()).map(|_| pdf.new_object_id()).collect();
    let mut visible = nodes.len();
    for (index, node) in nodes.into_iter().enumerate() {
        let id = ids[index];
        let mut fields = node.fields;
        fields.set("Parent", parent);
        if index > 0 {
            fields.set("Prev", ids[index - 1]);
        }
        if let Some(next) = ids.get(index + 1) {
            fields.set("Next", *next);
        }
        if !node.children.is_empty() {
            let (children, count) = build_siblings(pdf, node.children, id, objects);
            fields.set("First", children[0]);
            fields.set("Last", children[children.len() - 1]);
            fields.set(
                "Count",
                if node.open {
                    count as i64
                } else {
                    -(count as i64)
                },
            );
            if node.open {
                visible += count;
            }
        }
        objects.push((id, Object::Dictionary(fields)));
    }
    (ids, visible)
}

fn from_portable(
    nodes: Vec<Portable>,
    pages: &BTreeMap<u32, ObjectId>,
    depth: usize,
    path: &mut Position,
    unmapped: &mut Vec<Position>,
    visited: &mut usize,
) -> Result<Vec<Node>, String> {
    if !nodes.is_empty() && depth >= MAX_DEPTH {
        return Err("bookmark depth exceeds 33 levels".into());
    }
    *visited += nodes.len();
    if *visited > MAX_NODES {
        return Err("bookmark import exceeds 100000 entries".into());
    }
    let mut result = Vec::new();
    for (offset, portable) in nodes.into_iter().enumerate() {
        path.push(offset + 1);
        if portable.title.len() > MAX_JSON {
            return Err("bookmark title exceeds the input limit".into());
        }
        let mut current = Node::with_title(&portable.title);
        if let Some(view) = portable.view.as_ref() {
            validate_view(view)?;
        }
        if let Some(number) = portable.page {
            if number == 0 {
                return Err("bookmark page must be positive".into());
            }
            if let Some(page) = pages.get(&number) {
                if let Some(view) = portable.view {
                    set_destination(&mut current, *page, &view.kind, &view.values);
                } else {
                    set_destination(&mut current, *page, "XYZ", &[None, None, None]);
                }
            } else {
                unmapped.push(path.clone());
            }
        }
        if let Some(color) = portable.color {
            apply_color(&mut current, color)?;
        }
        let flags = i64::from(portable.bold) * 2 + i64::from(portable.italic);
        if flags > 0 {
            current.fields.set("F", flags);
        }
        current.children =
            from_portable(portable.children, pages, depth + 1, path, unmapped, visited)?;
        current.open = portable.open && !current.children.is_empty();
        result.push(current);
        path.pop();
    }
    Ok(result)
}

fn validate_view(view: &View) -> Result<(), String> {
    let count = match view.kind.as_str() {
        "Fit" | "FitB" => 0,
        "FitH" | "FitV" | "FitBH" | "FitBV" => 1,
        "XYZ" => 3,
        "FitR" => 4,
        _ => return Err("unknown bookmark destination view".into()),
    };
    if view.values.len() != count || view.values.iter().flatten().any(|value| !value.is_finite()) {
        return Err(format!("{} requires {count} destination values", view.kind));
    }
    Ok(())
}

fn apply_color(node: &mut Node, color: [f32; 3]) -> Result<(), String> {
    if color.iter().any(|n| !(0.0..=1.0).contains(n)) {
        return Err("bookmark color channels must be between 0 and 1".into());
    }
    if color == [0.0; 3] {
        node.fields.remove(b"C");
    } else {
        node.fields.set("C", color.map(Object::from).to_vec());
    }
    Ok(())
}

fn set_destination(node: &mut Node, page: ObjectId, kind: &str, values: &[Option<f32>]) {
    let mut dest = vec![
        Object::Reference(page),
        Object::Name(kind.as_bytes().to_vec()),
    ];
    dest.extend(
        values
            .iter()
            .map(|value| value.map_or(Object::Null, Object::from)),
    );
    node.fields.remove(b"A");
    node.fields.set("Dest", dest);
}

fn portable_selection(
    pdf: &Document,
    nodes: &[Node],
    path: Option<&[usize]>,
) -> Result<Vec<Portable>, String> {
    let numbers = pdf
        .get_pages()
        .into_iter()
        .map(|(number, id)| (id, number))
        .collect::<BTreeMap<_, _>>();
    let chosen = if let Some(path) = path.filter(|path| !path.is_empty()) {
        std::slice::from_ref(node(nodes, path)?)
    } else {
        nodes
    };
    portable_nodes(pdf, chosen, &numbers)
}

fn portable_nodes(
    pdf: &Document,
    nodes: &[Node],
    pages: &BTreeMap<ObjectId, u32>,
) -> Result<Vec<Portable>, String> {
    nodes
        .iter()
        .map(|node| {
            let fields = &node.fields;
            let title = lookup(pdf, fields, b"Title")
                .and_then(|value| decode_text_string(value).ok())
                .unwrap_or_default();
            let color = lookup(pdf, fields, b"C")
                .and_then(|value| value.as_array().ok())
                .and_then(|value| {
                    value
                        .iter()
                        .map(|n| n.as_float().ok())
                        .collect::<Option<Vec<_>>>()?
                        .try_into()
                        .ok()
                })
                .filter(|color| *color != [0.0f32; 3]);
            let flags = lookup(pdf, fields, b"F")
                .and_then(|value| value.as_i64().ok())
                .unwrap_or_default();
            let dest = lookup(pdf, fields, b"Dest").or_else(|| {
                let action = lookup(pdf, fields, b"A")?.as_dict().ok()?;
                (lookup(pdf, action, b"S")?.as_name().ok()? == b"GoTo").then_some(())?;
                lookup(pdf, action, b"D")
            });
            let dest = dest.and_then(|value| match value {
                Object::Name(name) | Object::String(name, _) => named(pdf, name),
                other => Some(other),
            });
            let dest = dest.and_then(|value| {
                if let Ok(dictionary) = value.as_dict() {
                    lookup(pdf, dictionary, b"D")
                } else {
                    Some(value)
                }
            });
            let args = dest.and_then(|value| value.as_array().ok());
            let page = args
                .and_then(|array| array.first()?.as_reference().ok())
                .and_then(|id| pages.get(&id).copied());
            let view = if page.is_some() {
                let array = args.ok_or("page requires a destination array")?;
                let kind = array
                    .get(1)
                    .and_then(|object| object.as_name().ok())
                    .ok_or("invalid bookmark destination type")?;
                let kind = String::from_utf8_lossy(kind).into_owned();
                let values = array
                    .iter()
                    .skip(2)
                    .map(|object| {
                        if matches!(object, Object::Null) {
                            Ok(None)
                        } else {
                            object
                                .as_float()
                                .map(Some)
                                .map_err(|_| "invalid bookmark destination value")
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let value = View { kind, values };
                validate_view(&value)?;
                Some(value)
            } else {
                None
            };
            Ok(Portable {
                title,
                page,
                open: node.open && !node.children.is_empty(),
                children: portable_nodes(pdf, &node.children, pages)?,
                view,
                color,
                bold: flags & 2 != 0,
                italic: flags & 1 != 0,
            })
        })
        .collect()
}

fn lookup<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    pdf.dereference(dictionary.get(key).ok()?)
        .ok()
        .map(|(_, object)| object)
}

fn named<'a>(pdf: &'a Document, name: &[u8]) -> Option<&'a Object> {
    let catalog = pdf.catalog().ok()?;
    if let Some(result) = lookup(pdf, catalog, b"Dests")
        .and_then(|d| d.as_dict().ok())
        .and_then(|d| lookup(pdf, d, name))
    {
        return Some(result);
    }
    let names = lookup(pdf, catalog, b"Names")?.as_dict().ok()?;
    let tree = lookup(pdf, names, b"Dests")?.as_dict().ok()?;
    let mut pending = vec![tree];
    let mut seen = BTreeSet::new();
    let mut pairs = 0usize;
    while let Some(dictionary) = pending.pop() {
        if !seen.insert(std::ptr::from_ref(dictionary)) {
            continue;
        }
        if seen.len() > MAX_NODES {
            return None;
        }
        if let Some(array) =
            lookup(pdf, dictionary, b"Names").and_then(|object| object.as_array().ok())
        {
            pairs += array.len() / 2;
            if pairs > MAX_NODES {
                return None;
            }
            for [key, value] in array.as_chunks::<2>().0 {
                let key = match key {
                    Object::Name(key) | Object::String(key, _) => key,
                    _ => continue,
                };
                if key == name {
                    return pdf.dereference(value).ok().map(|(_, object)| object);
                }
            }
        }
        if let Some(children) =
            lookup(pdf, dictionary, b"Kids").and_then(|object| object.as_array().ok())
        {
            if pending.len() + children.len() > MAX_NODES {
                return None;
            }
            pending.extend(
                children
                    .iter()
                    .filter_map(|object| pdf.dereference(object).ok()?.1.as_dict().ok()),
            );
        }
    }
    None
}

fn destination_point(
    pdf: &Document,
    page: ObjectId,
    left: Option<f32>,
    top: Option<f32>,
) -> Result<(Option<f32>, Option<f32>), String> {
    if [left, top]
        .into_iter()
        .flatten()
        .any(|coordinate| !(-1_000_000.0..=1_000_000.0).contains(&coordinate))
    {
        return Err("bookmark coordinate exceeds its supported range".into());
    }
    if left.is_none() && top.is_none() {
        return Ok((None, None));
    }
    let inspect = Summary { document: pdf };
    let bounds = |key| -> Option<[f32; 4]> {
        let [x, y, r, t] = inspect.inherited(page, key)?.as_array().ok()?.as_slice() else {
            return None;
        };
        let (x, y, r, t) = (
            x.as_float().ok()?,
            y.as_float().ok()?,
            r.as_float().ok()?,
            t.as_float().ok()?,
        );
        Some([x.min(r), y.min(t), x.max(r), y.max(t)])
    };
    let media = bounds(b"MediaBox").ok_or("page has no valid media box")?;
    let crop = bounds(b"CropBox").unwrap_or(media);
    let [l, b, r, t] = [
        media[0].max(crop[0]),
        media[1].max(crop[1]),
        media[2].min(crop[2]),
        media[3].min(crop[3]),
    ];
    let unit = inspect
        .inherited(page, b"UserUnit")
        .and_then(|value| value.as_float().ok())
        .filter(|n| *n > 0.0)
        .unwrap_or(1.0);
    let left = left.map(|left| left / unit);
    let top = top.map(|top| top / unit);
    let rotation = inspect
        .inherited(page, b"Rotate")
        .and_then(|value| value.as_i64().ok())
        .unwrap_or(0);
    let output = match rotation.rem_euclid(360) {
        0 => (left.map(|x| l + x), top.map(|y| t - y)),
        90 => (top.map(|y| l + y), left.map(|x| b + x)),
        180 => (left.map(|x| r - x), top.map(|y| b + y)),
        270 => (top.map(|y| r - y), left.map(|x| t - x)),
        _ => return Err("unsupported bookmark page rotation".into()),
    };
    if [output.0, output.1]
        .into_iter()
        .flatten()
        .any(|coordinate| !coordinate.is_finite())
    {
        return Err("bookmark destination coordinate is invalid".into());
    }
    Ok(output)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocSelection {
    doc: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StyleSelection {
    doc: usize,
    levels: Vec<HeadingStyle>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeadingStyle {
    font: String,
    size: f32,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
}

#[derive(Deserialize)]
struct TextHeadingCandidate {
    text: String,
    rect: [f32; 4],
    size: f32,
    font: String,
}

struct Heading {
    level: usize,
    node: Portable,
}

pub(crate) fn suggest(pdf: &Document, args: Value) -> Result<Value, String> {
    let params: DocSelection = decode(args)?;
    let structure = structure_headings(pdf)?;
    let pages = pdf.get_pages().len();
    let (result, read, source, truncated) = if structure.is_empty() {
        let (layout, read, truncated) = layout_headings(pdf, params.doc, None)?;
        (layout, read, "layout", truncated)
    } else {
        (structure, pages, "structure", false)
    };
    let headings = result.len();
    let mut output = json!({"source":source,"bookmarks":nest(result),"headings":headings,
        "pages":pages,"pages_read":read,"truncated":truncated});
    if headings == 0 {
        output["note"] = json!(
            "No headings were identified. Inspect text_styles, then choose levels with bookmark_from_text_styles."
        );
    }
    Ok(output)
}

fn build_headings(
    pdf: &mut Document,
    mut outline: Outline,
    tool: &str,
    args: Value,
) -> Result<(Value, Change), String> {
    let (doc, flat, label) = if tool == "bookmark_from_structure" {
        let params: DocSelection = decode(args)?;
        let flat = structure_headings(pdf)?;
        if flat.is_empty() {
            return Err("No heading tags were available for bookmark creation".into());
        }
        (params.doc, flat, "New bookmarks from structure")
    } else {
        let params: StyleSelection = decode(args)?;
        if params.levels.is_empty()
            || params.levels.len() > 9
            || params
                .levels
                .iter()
                .any(|style| style.font.is_empty() || !style.size.is_finite() || style.size <= 0.0)
        {
            return Err("give between 1 and 9 valid heading styles".into());
        }
        let (flat, _, truncated) = layout_headings(pdf, params.doc, Some(&params.levels))?;
        if truncated {
            return Err("could not read all candidate heading text".into());
        }
        if flat.is_empty() {
            return Err("no headings match the selected styles".into());
        }
        (params.doc, flat, "Create bookmarks from styled text")
    };
    let parent = Portable {
        title: "Untitled".into(),
        page: None,
        open: true,
        children: nest(flat),
        view: None,
        color: None,
        bold: false,
        italic: false,
    };
    let mut branch = from_portable(
        vec![parent],
        &pdf.get_pages(),
        0,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut 0,
    )?;
    outline.nodes.splice(0..0, branch.drain(..));
    let (_, change) = finish(pdf, outline, label, json!({}))?;
    match crate::automation::pages::navigation::execute("bookmark_list", json!({"doc":doc}), pdf) {
        Ok(preview) => Ok((preview, change)),
        Err(error) => {
            change.apply(pdf, false)?;
            Err(error)
        }
    }
}

fn preview_heading(title: String, page: u32, view: Option<View>, level: usize) -> Heading {
    Heading {
        level,
        node: Portable {
            title,
            page: Some(page),
            open: true,
            children: Vec::new(),
            view,
            color: None,
            bold: false,
            italic: false,
        },
    }
}

fn nest(flat: Vec<Heading>) -> Vec<Portable> {
    let mut stack: Vec<Heading> = Vec::new();
    let mut roots = Vec::new();
    fn append(stack: &mut Vec<Heading>, roots: &mut Vec<Portable>) {
        if let Some(heading) = stack.pop() {
            if let Some(parent) = stack.last_mut() {
                parent.node.children.push(heading.node);
            } else {
                roots.push(heading.node);
            }
        }
    }
    for heading in flat {
        while stack
            .last()
            .is_some_and(|previous| previous.level >= heading.level)
        {
            append(&mut stack, &mut roots);
        }
        stack.push(heading);
    }
    while !stack.is_empty() {
        append(&mut stack, &mut roots);
    }
    roots
}

fn layout_headings(
    pdf: &Document,
    doc: usize,
    selected: Option<&[HeadingStyle]>,
) -> Result<(Vec<Heading>, usize, bool), String> {
    let pages = pdf.get_pages();
    let mut read = 0;
    let mut truncated = pages.len() > 5000;
    let mut candidates = Vec::new();
    let mut sizes = BTreeMap::new();
    let mut text_total = 0usize;
    for (number, id) in pages.into_iter().take(5000) {
        let result = crate::automation::content::text::execute(
            "text_lines",
            json!({"doc":doc,"page":number}),
            pdf,
        );
        let Ok(result) = result else {
            truncated = true;
            continue;
        };
        let lines: Vec<TextHeadingCandidate> = decode(result["lines"].clone())?;
        read += 1;
        for line in &lines {
            let length = line.text.trim().len();
            text_total = text_total.saturating_add(length);
            if text_total > MAX_JSON {
                return Err("heading text exceeds the supported size limit".into());
            }
            *sizes.entry(line.size.to_bits()).or_insert(0usize) += length;
        }
        candidates.push((number, id, lines));
    }
    let body = sizes
        .iter()
        .max_by_key(|(size, weight)| (**weight, std::cmp::Reverse(**size)))
        .map_or(0.0, |(size, _)| f32::from_bits(*size));
    let mut larger: Vec<_> = sizes
        .keys()
        .map(|size| f32::from_bits(*size))
        .filter(|size| *size > body + 0.25)
        .collect();
    larger.sort_by(|a, b| b.total_cmp(a));
    let title_level = |line: &TextHeadingCandidate| {
        if let Some(styles) = selected {
            styles
                .iter()
                .position(|style| {
                    !style.bold
                        && !style.italic
                        && style.font == line.font
                        && (style.size - line.size).abs() <= 0.25
                })
                .map(|index| index + 1)
        } else {
            larger
                .iter()
                .position(|size| (*size - line.size).abs() <= 0.25)
                .map(|index| index + 1)
        }
    };
    let mut output: Vec<Heading> = Vec::new();
    for (page, id, lines) in candidates {
        let mut previous = None::<(usize, f32)>;
        for line in lines {
            let text = line.text.trim();
            let caption = text.to_ascii_lowercase();
            let qualifying = title_level(&line).filter(|_| {
                !text.is_empty()
                    && text.chars().count() <= 160
                    && (selected.is_some()
                        || (!caption.starts_with("figure ") && !caption.starts_with("table ")))
            });
            let Some(level) = qualifying else {
                previous = None;
                continue;
            };
            if previous.is_some_and(|(previous_level, top)| {
                previous_level == level
                    && line.rect[1] >= top
                    && line.rect[1] - top <= line.size * 1.35
            }) {
                if let Some(last) = output.last_mut() {
                    last.node.title.push(' ');
                    last.node.title.push_str(text);
                }
            } else {
                if output.len() == 10_000 {
                    return Ok((output, read, true));
                }
                let (left, top) = destination_point(pdf, id, None, Some(line.rect[1]))?;
                output.push(preview_heading(
                    text.to_owned(),
                    page,
                    Some(View {
                        kind: "XYZ".into(),
                        values: vec![left, top, None],
                    }),
                    level,
                ));
            }
            previous = Some((level, line.rect[1]));
        }
    }
    Ok((output, read, truncated))
}

fn structure_headings(pdf: &Document) -> Result<Vec<Heading>, String> {
    let catalog = pdf.catalog().map_err(|error| error.to_string())?;
    let Some(root) = lookup(pdf, catalog, b"StructTreeRoot").and_then(|value| value.as_dict().ok())
    else {
        return Ok(Vec::new());
    };
    let roles = lookup(pdf, root, b"RoleMap").and_then(|value| value.as_dict().ok());
    let available = pdf
        .get_pages()
        .into_iter()
        .map(|(number, id)| (id, number))
        .collect();
    let mut scan = StructureScan {
        pdf,
        roles,
        available,
        seen: BTreeSet::new(),
        cache: BTreeMap::new(),
        cached_bytes: 0,
        output: Vec::new(),
        visited: 0,
    };
    if let Ok(children) = root.get(b"K") {
        scan.walk(children, None, 1)?;
    }
    Ok(scan.output)
}

struct StructureScan<'a> {
    pdf: &'a Document,
    roles: Option<&'a Dictionary>,
    available: BTreeMap<ObjectId, u32>,
    seen: BTreeSet<ObjectId>,
    cache: BTreeMap<ObjectId, BTreeMap<i64, String>>,
    cached_bytes: usize,
    output: Vec<Heading>,
    visited: usize,
}

impl StructureScan<'_> {
    fn walk(
        &mut self,
        value: &Object,
        inherited_page: Option<ObjectId>,
        depth: usize,
    ) -> Result<(), String> {
        self.visited += 1;
        if self.visited > MAX_NODES || depth > 64 {
            return Err("document structure traversal limit exceeded".into());
        }
        let (id, value) = self
            .pdf
            .dereference(value)
            .map_err(|error| error.to_string())?;
        if id.is_some_and(|id| !self.seen.insert(id)) {
            return Err("cyclic or shared structure entry".into());
        }
        if let Ok(children) = value.as_array() {
            for child in children {
                self.walk(child, inherited_page, depth + 1)?;
            }
            return Ok(());
        }
        let Ok(dictionary) = value.as_dict() else {
            return Ok(());
        };
        let page = dictionary
            .get(b"Pg")
            .and_then(Object::as_reference)
            .ok()
            .or(inherited_page);
        let role = lookup(self.pdf, dictionary, b"S").and_then(|object| object.as_name().ok());
        let actual = role.and_then(|role| {
            self.roles
                .and_then(|map| lookup(self.pdf, map, role))
                .and_then(|name| name.as_name().ok())
                .or(Some(role))
        });
        let level = match actual {
            Some(b"H" | b"H1") => Some(1),
            Some(b"H2") => Some(2),
            Some(b"H3") => Some(3),
            Some(b"H4") => Some(4),
            Some(b"H5") => Some(5),
            Some(b"H6") => Some(6),
            _ => None,
        };
        if let Some(level) = level {
            let mut pieces = Vec::new();
            if let Ok(children) = dictionary.get(b"K") {
                self.heading_text(children, page, 0, &mut pieces)?;
            }
            if let Some(&(page_id, _)) = pieces.first() {
                let number = *self
                    .available
                    .get(&page_id)
                    .ok_or("tagged heading points to an unknown page")?;
                let actual = lookup(self.pdf, dictionary, b"ActualText")
                    .and_then(|text| decode_text_string(text).ok());
                let text = actual.unwrap_or_else(|| {
                    pieces
                        .into_iter()
                        .map(|(_, text)| text)
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !text.is_empty() {
                    if self.output.len() >= 10_000 {
                        return Err("too many tagged headings".into());
                    }
                    self.output.push(preview_heading(text, number, None, level));
                }
            }
        } else if let Ok(children) = dictionary.get(b"K") {
            self.walk(children, page, depth + 1)?;
        }
        Ok(())
    }
    fn heading_text(
        &mut self,
        value: &Object,
        page: Option<ObjectId>,
        depth: usize,
        out: &mut Vec<(ObjectId, String)>,
    ) -> Result<(), String> {
        self.visited += 1;
        if depth > 32 || self.visited > MAX_NODES {
            return Err("tagged heading traversal limit exceeded".into());
        }
        let (_, value) = self
            .pdf
            .dereference(value)
            .map_err(|error| error.to_string())?;
        match value {
            Object::Integer(id) => self.push_mark(page, *id, out)?,
            Object::Array(children) => {
                for child in children {
                    self.heading_text(child, page, depth + 1, out)?;
                }
            }
            Object::Dictionary(dictionary) => {
                let page = dictionary
                    .get(b"Pg")
                    .and_then(Object::as_reference)
                    .ok()
                    .or(page);
                if let Ok(id) = dictionary.get(b"MCID").and_then(Object::as_i64) {
                    if dictionary.has(b"Stm") {
                        return Err("tagged text in form streams is unsupported".into());
                    }
                    self.push_mark(page, id, out)?;
                } else if let Ok(k) = dictionary.get(b"K") {
                    self.heading_text(k, page, depth + 1, out)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn push_mark(
        &mut self,
        page: Option<ObjectId>,
        id: i64,
        out: &mut Vec<(ObjectId, String)>,
    ) -> Result<(), String> {
        let page = page.ok_or("tagged heading does not identify its page")?;
        let at_capacity = self.cache.len() >= 5000;
        if let std::collections::btree_map::Entry::Vacant(entry) = self.cache.entry(page) {
            if at_capacity {
                return Err("too many pages of tagged headings".into());
            }
            let marks = marked_text(self.pdf, page)?;
            self.cached_bytes += marks.values().map(String::len).sum::<usize>();
            if self.cached_bytes > MAX_JSON {
                return Err("tagged text exceeds the supported document size".into());
            }
            entry.insert(marks);
        }
        if let Some(text) = self.cache.get(&page).and_then(|entries| entries.get(&id)) {
            out.push((page, text.clone()));
        }
        Ok(())
    }
}

fn marked_text(pdf: &Document, page: ObjectId) -> Result<BTreeMap<i64, String>, String> {
    use lopdf::content::Content;
    let bytes = pdf
        .get_page_content_with_limit(page, 4 * 1024 * 1024)
        .map_err(|error| error.to_string())?;
    let content = Content::decode(&bytes).map_err(|error| error.to_string())?;
    let fonts = pdf
        .get_page_fonts(page)
        .map_err(|error| error.to_string())?;
    let mut supported_font = false;
    let mut stack = Vec::new();
    let mut output = BTreeMap::<i64, String>::new();
    for operation in content.operations {
        let operands = &operation.operands;
        match operation.operator.as_str() {
            "BDC" => stack.push(
                operands
                    .get(1)
                    .and_then(|object| object.as_dict().ok())
                    .and_then(|properties| properties.get(b"MCID").ok()?.as_i64().ok()),
            ),
            "BMC" => stack.push(None),
            "EMC" => {
                stack.pop();
            }
            "Tf" => {
                supported_font = operands
                    .first()
                    .and_then(|name| name.as_name().ok())
                    .and_then(|name| fonts.get(name))
                    .is_some_and(|font| {
                        font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type1")
                            && !font.has(b"ToUnicode")
                            && !matches!(font.get(b"Encoding"), Ok(Object::Dictionary(_)))
                    });
            }
            "Tj" | "TJ" | "'" | "\"" => {
                if let Some(id) = stack.iter().rev().flatten().next() {
                    if !supported_font {
                        return Err("tagged heading font encoding is unsupported".into());
                    }
                    if let Some(last) = operands.last() {
                        let mut strings = Vec::new();
                        match last {
                            Object::Array(items) => strings
                                .extend(items.iter().filter(|object| object.as_str().is_ok())),
                            object => strings.push(object),
                        }
                        for string in strings {
                            let bytes = string
                                .as_str()
                                .map_err(|_| "invalid tagged heading text operand")?;
                            if !bytes.is_ascii() {
                                return Err("non-ASCII tagged heading text is unsupported".into());
                            }
                            let decoded =
                                std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
                            let text = output.entry(*id).or_default();
                            if text.len() + decoded.len() > MAX_JSON {
                                return Err("tagged heading text exceeds the size limit".into());
                            }
                            text.push_str(decoded);
                        }
                    }
                }
            }
            "Do" if stack.iter().any(Option::is_some) => {
                return Err("tagged form content is unsupported".into());
            }
            _ => {}
        }
        if stack.len() > 64 {
            return Err("marked content nesting limit exceeded".into());
        }
    }
    Ok(output)
}
