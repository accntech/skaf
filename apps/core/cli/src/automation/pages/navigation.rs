use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Dictionary, Document, Object, ObjectId, content::Content, decode_text_string};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pdf::Summary;

const TOOLS: &[&str] = &[
    "bookmark_list",
    "link_list",
    "page_templates",
    "page_images",
];
const WALK_LIMIT: usize = 10_000;
const OUTLINE_DEPTH: usize = 33;

pub(crate) fn names() -> &'static [&'static str] {
    TOOLS
}

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let mut entries: Vec<_> = [
        ("bookmark_list", "Read the outline, including local destinations and presentation settings.",
         json!({"doc":doc,"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":1000}})),
        ("link_list", "Read the interactive link annotations and their page coordinates.",
         json!({"doc":doc,"text_links":{"type":"boolean"},"text_links_from":{"type":"integer","minimum":1}})),
        ("page_templates", "List the named visible and hidden page templates.", json!({"doc":doc})),
    ].into_iter().map(|(name, description, properties)| json!({
        "name":name,"command":null,"read_only":true,"description":description,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":["doc"]}
    })).collect();
    entries.push(
        json!({"name":"page_images","command":"edit.edit_text","read_only":true,
        "description":"Describe raster and Form placements on a page.",
        "input_schema":{"type":"object","additionalProperties":false,
            "properties":{"doc":doc,"page":doc},"required":["doc","page"]}}),
    );
    entries
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutlineOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    #[serde(default)]
    text_links: bool,
    text_links_from: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentOption {
    #[serde(rename = "doc")]
    _doc: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageOption {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
}

pub(crate) fn execute(name: &str, args: Value, pdf: &Document) -> Result<Value, String> {
    let view = Navigation {
        inspect: Summary { document: pdf },
        pages: pdf
            .get_pages()
            .into_iter()
            .map(|(number, id)| (id, number))
            .collect(),
        catalog: pdf.catalog().map_err(|error| error.to_string())?,
    };
    match name {
        "bookmark_list" => {
            view.bookmarks(serde_json::from_value(args).map_err(|error| error.to_string())?)
        }
        "link_list" => view.links(serde_json::from_value(args).map_err(|error| error.to_string())?),
        "page_templates" => {
            let _: DocumentOption =
                serde_json::from_value(args).map_err(|error| error.to_string())?;
            view.templates()
        }
        "page_images" => {
            let options: PageOption =
                serde_json::from_value(args).map_err(|error| error.to_string())?;
            view.images(options.page)
        }
        _ => Err(format!("unknown navigation tool {name:?}")),
    }
}

struct Navigation<'a> {
    inspect: Summary<'a>,
    pages: BTreeMap<ObjectId, u32>,
    catalog: &'a Dictionary,
}

impl<'a> Navigation<'a> {
    fn resolve(&self, value: &'a Object) -> Option<&'a Object> {
        self.inspect
            .document
            .dereference(value)
            .ok()
            .map(|(_, resolved)| resolved)
    }

    fn bookmarks(&self, options: OutlineOptions) -> Result<Value, String> {
        let offset = options.offset.unwrap_or(0);
        let limit = options.limit.unwrap_or(100);
        if !(1..=1000).contains(&limit) {
            return Err(String::from("limit must be from 1 to 1000"));
        }
        let first = self
            .inspect
            .dictionary(self.catalog, b"Outlines")
            .and_then(|tree| tree.get(b"First").ok());
        let mut found = Vec::new();
        let mut pending = Vec::new();
        if let Some(first) = first {
            pending.push((first, vec![1]));
        }
        let mut seen = BTreeSet::new();
        let mut truncated = false;
        while let Some((entry, path)) = pending.pop() {
            if !seen.insert(std::ptr::from_ref(
                self.resolve(entry).ok_or("invalid bookmark reference")?,
            )) {
                return Err(String::from("bookmark_list: outline has a repeated node"));
            }
            if seen.len() > WALK_LIMIT {
                return Err(String::from(
                    "bookmark_list: outline traversal limit exceeded",
                ));
            }
            let dictionary = self
                .resolve(entry)
                .and_then(|entry| entry.as_dict().ok())
                .ok_or("invalid bookmark node")?;
            if let Ok(next) = dictionary.get(b"Next") {
                let mut sibling = path.clone();
                *sibling.last_mut().ok_or("bookmark path is empty")? += 1;
                pending.push((next, sibling));
            }
            if let Ok(child) = dictionary.get(b"First") {
                if path.len() < OUTLINE_DEPTH {
                    let mut child_path = path.clone();
                    child_path.push(1);
                    pending.push((child, child_path));
                } else {
                    truncated = true;
                }
            }
            found.push((path, dictionary));
        }

        let end = offset.saturating_add(limit).min(found.len());
        let mut tree = Vec::<OutlineEntry>::new();
        for (path, dictionary) in found.iter().take(end).skip(offset) {
            tree.push(OutlineEntry {
                path: path.clone(),
                value: self.bookmark(path, dictionary)?,
                children: Vec::new(),
            });
        }
        let mut roots = Vec::<OutlineEntry>::new();
        while let Some(row) = tree.pop() {
            let parent_path = &row.path[..row.path.len() - 1];
            match tree.iter_mut().rev().find(|item| item.path == parent_path) {
                Some(parent) => parent.children.push(row),
                None => roots.push(row),
            }
        }
        roots.reverse();
        Ok(
            json!({"bookmarks":roots.into_iter().map(OutlineEntry::into_json).collect::<Vec<_>>(),
            "next":(end < found.len()).then_some(end),"truncated":truncated}),
        )
    }

    fn bookmark(&self, path: &[u32], entry: &'a Dictionary) -> Result<Value, String> {
        let local = self.local_destination(entry)?;
        let flags = self
            .inspect
            .value(entry, b"F")
            .and_then(|flags| flags.as_i64().ok())
            .unwrap_or(0);
        let mut result = json!({"path":path,"title":self.inspect.string(entry,b"Title").unwrap_or_default(),
            "page":local.as_ref().map(|item|item.page),
            "open":self.inspect.value(entry,b"Count").and_then(|count|count.as_i64().ok()).is_some_and(|count|count>0)});
        if let Some(destination) = local {
            result["destination"] = destination.view;
        }
        if flags & 1 != 0 {
            result["italic"] = json!(true);
        }
        if flags & 2 != 0 {
            result["bold"] = json!(true);
        }
        if let Some(color) = self
            .inspect
            .value(entry, b"C")
            .and_then(|value| value.as_array().ok())
        {
            let channels = color.iter().filter_map(number).collect::<Vec<_>>();
            if channels.len() == 3 && channels != [0.0, 0.0, 0.0] {
                result["color"] = json!(channels);
            }
        }
        Ok(result)
    }

    fn links(&self, options: LinkOptions) -> Result<Value, String> {
        let mut links = Vec::new();
        let mut pages: Vec<_> = self.pages.iter().collect();
        pages.sort_unstable_by_key(|(_, number)| **number);
        let base = self
            .inspect
            .dictionary(self.catalog, b"URI")
            .and_then(|uri| self.inspect.string(uri, b"Base"));

        for (&id, &page) in pages {
            let annotations = self
                .inspect
                .document
                .get_page_annotations(id)
                .map_err(|error| error.to_string())?;
            let mut geometry = None;
            for (index, annotation) in annotations.into_iter().enumerate() {
                if self
                    .inspect
                    .value(annotation, b"Subtype")
                    .and_then(|value| value.as_name().ok())
                    != Some(b"Link")
                {
                    continue;
                }
                if geometry.is_none() {
                    geometry = Some(Geometry::read(&self.inspect, id)?);
                }
                let geometry = geometry.as_ref().ok_or("page geometry is unavailable")?;
                let rect = self
                    .inspect
                    .value(annotation, b"Rect")
                    .and_then(rectangle)
                    .ok_or("link has no valid rectangle")?;
                if annotation.has(b"OC") {
                    return Err(String::from(
                        "link_list: layer-dependent link visibility is unavailable",
                    ));
                }
                let width = self
                    .inspect
                    .dictionary(annotation, b"BS")
                    .and_then(|style| self.inspect.value(style, b"W"))
                    .and_then(number)
                    .or_else(|| {
                        self.inspect
                            .value(annotation, b"Border")?
                            .as_array()
                            .ok()?
                            .get(2)
                            .and_then(number)
                    });
                let visible = width.is_none_or(|width| width > 0.0);
                let mut value = json!({"page":page,"index":index+1,"rect":geometry.rect(rect),"visible":visible});
                if let Some(quads) = self
                    .inspect
                    .value(annotation, b"QuadPoints")
                    .and_then(|value| value.as_array().ok())
                {
                    let areas: Vec<_> = quads
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .filter_map(|quad| {
                            let bounds = quad_bounds(quad)?;
                            Some(geometry.rect(bounds))
                        })
                        .collect();
                    if !areas.is_empty() {
                        value["active_areas"] = json!(areas);
                    }
                }
                if let Some(destination) = self.local_destination(annotation)? {
                    value["to_page"] = json!(destination.page);
                    value["destination"] = destination.view;
                    value["zoom"] = destination.zoom;
                } else if let Some(action) = self.inspect.dictionary(annotation, b"A") {
                    match self
                        .inspect
                        .value(action, b"S")
                        .and_then(|kind| kind.as_name().ok())
                    {
                        Some(b"URI") => {
                            if let Some(uri) = self.inspect.string(action, b"URI") {
                                if url::Url::parse(&uri).is_err()
                                    && let Some(resolved) = base
                                        .as_deref()
                                        .and_then(|base| url::Url::parse(base).ok())
                                        .and_then(|base| base.join(&uri).ok())
                                {
                                    value["resolved_url"] = json!(resolved.as_str());
                                }
                                value["url"] = json!(uri);
                            }
                        }
                        Some(action) => value["other"] = json!(String::from_utf8_lossy(action)),
                        None => value["other"] = json!("no action"),
                    }
                } else {
                    value["other"] = json!("no action");
                }
                links.push(value);
                if links.len() > WALK_LIMIT {
                    return Err(String::from("link_list: annotation limit exceeded"));
                }
            }
        }
        let mut response = json!({"count":links.len(),"links":links});
        if options.text_links {
            let start = options.text_links_from.unwrap_or(1);
            let total = u32::try_from(self.pages.len()).map_err(|_| "too many PDF pages")?;
            if !(1..=total).contains(&start) {
                return Err(format!("text_links_from must be a page from 1 to {total}"));
            }
            let end = total.min(start.saturating_add(99));
            for page in start..=end {
                let text = self
                    .inspect
                    .document
                    .extract_text(&[page])
                    .map_err(|error| error.to_string())?
                    .to_ascii_lowercase();
                if ["http", "mailto:", "www.", "@"]
                    .iter()
                    .any(|marker| text.contains(marker))
                {
                    return Err(String::from(
                        "link_list: text link geometry is not available for this document",
                    ));
                }
            }
            response["text_links"] = json!([]);
            if end < total {
                response["text_links_next_page"] = json!(end + 1);
            }
        }
        Ok(response)
    }

    fn local_destination(&self, dictionary: &'a Dictionary) -> Result<Option<Destination>, String> {
        let target = dictionary.get(b"Dest").ok().or_else(|| {
            let action = self.inspect.dictionary(dictionary, b"A")?;
            if self.inspect.value(action, b"S")?.as_name().ok()? == b"GoTo" {
                action.get(b"D").ok()
            } else {
                None
            }
        });
        self.resolve_destination(target)
    }

    fn resolve_destination(
        &self,
        target: Option<&'a Object>,
    ) -> Result<Option<Destination>, String> {
        let Some(target) = target.and_then(|value| self.resolve(value)) else {
            return Ok(None);
        };
        let target = match target {
            Object::Name(identifier) | Object::String(identifier, _) => {
                let names = self.inspect.dictionary(self.catalog, b"Names");
                let modern = names.and_then(|names| self.inspect.dictionary(names, b"Dests"));
                let legacy = self
                    .inspect
                    .dictionary(self.catalog, b"Dests")
                    .and_then(|map| map.get(identifier).ok());
                if let Some(value) = legacy.and_then(|value| self.resolve(value)) {
                    value
                } else if let Some(tree) = modern {
                    let entries = self.name_tree(tree)?;
                    let Some((_, value)) = entries.into_iter().find(|(name, _)| name == identifier)
                    else {
                        return Ok(None);
                    };
                    value
                } else {
                    return Ok(None);
                }
            }
            target => target,
        };
        let target = target
            .as_dict()
            .ok()
            .and_then(|dictionary| self.inspect.value(dictionary, b"D"))
            .unwrap_or(target);
        let Ok(items) = target.as_array() else {
            return Ok(None);
        };
        let Some(id) = items.first().and_then(|item| item.as_reference().ok()) else {
            return Ok(None);
        };
        let Some(&page) = self.pages.get(&id) else {
            return Ok(None);
        };
        let Some(fit) = items.get(1).and_then(|item| item.as_name().ok()) else {
            return Ok(None);
        };
        let arg = |index| items.get(index).and_then(number);
        let geom = Geometry::read(&self.inspect, id)?;
        let (view, zoom) = match fit {
            b"Fit" => (json!({"fit":"Fit"}), json!("fit_page")),
            b"FitB" => (json!({"fit":"Fit"}), json!("fit_visible")),
            b"XYZ" => {
                let [left, top] = geom.point(arg(2), arg(3));
                let zoom = arg(4).filter(|zoom| *zoom > 0.0);
                (
                    json!({"fit":"XYZ","left":left,"top":top,"zoom":zoom}),
                    zoom.map_or(json!("inherit"), |zoom| json!(zoom * 100.0)),
                )
            }
            b"FitH" | b"FitBH" | b"FitV" | b"FitBV" => {
                let horizontal = matches!(fit, b"FitH" | b"FitBH");
                let [left, top] = if horizontal {
                    geom.point(None, arg(2))
                } else {
                    geom.point(arg(2), None)
                };
                let horizontal = horizontal != (geom.rotation % 180 == 90);
                let (fit, zoom) = if horizontal {
                    ("FitH", "fit_width")
                } else {
                    ("FitV", "fit_height")
                };
                (json!({"fit":fit,"left":left,"top":top}), json!(zoom))
            }
            b"FitR" => {
                let Some(rect) = items.get(2..6).and_then(numbers4) else {
                    return Err(String::from("invalid FitR destination"));
                };
                (
                    json!({"fit":"FitR","rect":geom.rect(rect)}),
                    json!("fit_page"),
                )
            }
            _ => return Err(String::from("unsupported link destination view")),
        };
        Ok(Some(Destination { page, view, zoom }))
    }

    fn templates(&self) -> Result<Value, String> {
        let mut templates = Vec::new();
        if let Some(names) = self.inspect.dictionary(self.catalog, b"Names") {
            for (key, hidden) in [
                (b"Templates".as_slice(), true),
                (b"Pages".as_slice(), false),
            ] {
                if let Some(tree) = self.inspect.dictionary(names, key) {
                    for (name, _) in self.name_tree(tree)? {
                        let name = decode_text_string(&Object::string_literal(name))
                            .map_err(|error| error.to_string())?;
                        templates.push(json!({"name":name,"hidden":hidden}));
                    }
                }
            }
        }
        Ok(json!({"templates":templates}))
    }

    fn images(&self, page: u32) -> Result<Value, String> {
        let doc = self.inspect.document;
        let id = doc
            .get_pages()
            .get(&page)
            .copied()
            .ok_or_else(|| format!("page must be from 1 to {}", self.pages.len()))?;
        let resources = self
            .inspect
            .inherited(id, b"Resources")
            .and_then(|object| object.as_dict().ok());
        let bytes = doc
            .get_page_content_with_limit(id, 32 * 1024 * 1024)
            .map_err(|error| error.to_string())?;
        let content = Content::decode(&bytes).map_err(|error| error.to_string())?;
        let geometry = Geometry::read(&self.inspect, id)?;
        let mut stack = Vec::new();
        let mut state = Placement::default();
        let mut images = Vec::new();
        for op in content.operations {
            match op.operator.as_str() {
                "q" => {
                    if stack.len() >= 128 {
                        return Err(String::from("page graphics stack is too deep"));
                    }
                    stack.push(state);
                }
                "Q" => state = stack.pop().ok_or("unbalanced page graphics stack")?,
                "cm" => {
                    let matrix =
                        Affine::read(&op.operands).ok_or("invalid image placement matrix")?;
                    state.matrix = state.matrix.compose(matrix);
                }
                "W" | "W*" => state.unsupported_clip = true,
                "gs" => {
                    let name = op
                        .operands
                        .first()
                        .and_then(|name| name.as_name().ok())
                        .ok_or("invalid graphics state name")?;
                    let entry = resources
                        .and_then(|res| self.inspect.dictionary(res, b"ExtGState"))
                        .and_then(|states| self.inspect.dictionary(states, name))
                        .ok_or("unknown page graphics state")?;
                    if let Some(alpha) = self.inspect.value(entry, b"ca").and_then(number) {
                        state.opacity = alpha;
                    }
                }
                "BI" | "ID" | "EI" => {
                    return Err(String::from("page_images: inline images are not supported"));
                }
                "Do" => {
                    if state.unsupported_clip {
                        return Err(String::from(
                            "page_images: custom path clipping is not supported",
                        ));
                    }
                    let name = op
                        .operands
                        .first()
                        .and_then(|name| name.as_name().ok())
                        .ok_or("invalid artwork name")?;
                    let stream = resources
                        .and_then(|res| self.inspect.dictionary(res, b"XObject"))
                        .and_then(|objects| self.inspect.value(objects, name))
                        .and_then(|value| value.as_stream().ok())
                        .ok_or("unknown artwork resource")?;
                    if stream.dict.has(b"OC") {
                        return Err(String::from(
                            "page_images: layer-dependent artwork is not supported",
                        ));
                    }
                    let (kind, pixels, bounds, matrix) = match self
                        .inspect
                        .value(&stream.dict, b"Subtype")
                        .and_then(|object| object.as_name().ok())
                    {
                        Some(b"Image") => {
                            let size = |key| {
                                self.inspect
                                    .value(&stream.dict, key)
                                    .and_then(|object| object.as_i64().ok())
                                    .filter(|size| *size > 0)
                            };
                            (
                                "image",
                                [
                                    size(b"Width").ok_or("invalid image width")?,
                                    size(b"Height").ok_or("invalid image height")?,
                                ],
                                [0., 0., 1., 1.],
                                state.matrix,
                            )
                        }
                        Some(b"Form") => {
                            let bounds = self
                                .inspect
                                .value(&stream.dict, b"BBox")
                                .and_then(rectangle)
                                .ok_or("invalid Form bounds")?;
                            let form_matrix = match self.inspect.value(&stream.dict, b"Matrix") {
                                Some(object) => Affine::read(
                                    object.as_array().map_err(|error| error.to_string())?,
                                )
                                .ok_or("invalid Form matrix")?,
                                None => Affine::IDENTITY,
                            };
                            ("form", [0, 0], bounds, state.matrix.compose(form_matrix))
                        }
                        _ => return Err(String::from("page_images: unsupported artwork resource")),
                    };
                    let rect = geometry.rect(matrix.bounds(bounds));
                    let display = geometry.rect(geometry.crop);
                    let visible = [
                        rect[0].max(display[0]),
                        rect[1].max(display[1]),
                        rect[2].min(display[2]),
                        rect[3].min(display[3]),
                    ];
                    let visible_rect =
                        (visible[2] > visible[0] && visible[3] > visible[1]).then_some(visible);
                    if images.len() >= WALK_LIMIT {
                        return Err(String::from("page_images: placement limit exceeded"));
                    }
                    images.push(json!({"image":images.len()+1,"kind":kind,"name":String::from_utf8_lossy(name),"pixels":pixels,
                        "rect":rect,"visible_rect":visible_rect,"opacity":state.opacity,"has_editor_crop":false}));
                }
                _ => {}
            }
        }
        Ok(json!({"page":page,"count":images.len(),"images":images}))
    }

    fn name_tree(&self, root: &'a Dictionary) -> Result<Vec<(Vec<u8>, &'a Object)>, String> {
        let mut entries = Vec::new();
        let mut pending = vec![root];
        let mut seen = BTreeSet::new();
        while let Some(node) = pending.pop() {
            if !seen.insert(std::ptr::from_ref(node)) || seen.len() > WALK_LIMIT {
                return Err(String::from("invalid or excessive PDF name tree"));
            }
            if let Some(names) = self
                .inspect
                .value(node, b"Names")
                .and_then(|names| names.as_array().ok())
            {
                if entries.len().saturating_add(names.len() / 2) > WALK_LIMIT {
                    return Err(String::from("PDF name tree limit exceeded"));
                }
                for [key, value] in names.as_chunks::<2>().0 {
                    if let Ok(key) = key.as_str()
                        && let Some(value) = self.resolve(value)
                    {
                        entries.push((key.to_vec(), value));
                    }
                }
            }
            if let Some(kids) = self
                .inspect
                .value(node, b"Kids")
                .and_then(|kids| kids.as_array().ok())
            {
                if pending.len().saturating_add(kids.len()) > WALK_LIMIT {
                    return Err(String::from("PDF name tree limit exceeded"));
                }
                pending.extend(kids.iter().rev().filter_map(|child| {
                    self.resolve(child).and_then(|child| child.as_dict().ok())
                }));
            }
        }
        Ok(entries)
    }
}

struct OutlineEntry {
    path: Vec<u32>,
    value: Value,
    children: Vec<Self>,
}

impl OutlineEntry {
    fn into_json(mut self) -> Value {
        self.children.reverse();
        self.value["children"] = json!(
            self.children
                .into_iter()
                .map(Self::into_json)
                .collect::<Vec<_>>()
        );
        self.value
    }
}

struct Destination {
    page: u32,
    view: Value,
    zoom: Value,
}

fn number(value: &Object) -> Option<f64> {
    value
        .as_float()
        .ok()
        .map(f64::from)
        .filter(|value| value.is_finite())
}

fn numbers4(values: &[Object]) -> Option<[f64; 4]> {
    let [a, b, c, d] = values else {
        return None;
    };
    Some([number(a)?, number(b)?, number(c)?, number(d)?])
}

fn rectangle(value: &Object) -> Option<[f64; 4]> {
    let [a, b, c, d] = numbers4(value.as_array().ok()?)?;
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

fn quad_bounds(quad: &[Object; 8]) -> Option<[f64; 4]> {
    let [a, b, c, d, e, f, g, h] = quad;
    let xs = [number(a)?, number(c)?, number(e)?, number(g)?];
    let ys = [number(b)?, number(d)?, number(f)?, number(h)?];
    Some([
        xs.into_iter().reduce(f64::min)?,
        ys.into_iter().reduce(f64::min)?,
        xs.into_iter().reduce(f64::max)?,
        ys.into_iter().reduce(f64::max)?,
    ])
}

struct Geometry {
    crop: [f64; 4],
    rotation: i64,
    unit: f64,
}

impl Geometry {
    fn read(inspect: &Summary<'_>, page: ObjectId) -> Result<Self, String> {
        let media = inspect
            .inherited(page, b"MediaBox")
            .and_then(rectangle)
            .ok_or("page has no valid media box")?;
        let crop = inspect
            .inherited(page, b"CropBox")
            .and_then(rectangle)
            .unwrap_or(media);
        let crop = [
            crop[0].max(media[0]),
            crop[1].max(media[1]),
            crop[2].min(media[2]),
            crop[3].min(media[3]),
        ];
        let rotation = inspect
            .inherited(page, b"Rotate")
            .and_then(|value| value.as_i64().ok())
            .unwrap_or(0)
            .rem_euclid(360);
        if rotation % 90 != 0 {
            return Err(String::from(
                "page rotation must be a multiple of 90 degrees",
            ));
        }
        let unit = inspect
            .inherited(page, b"UserUnit")
            .and_then(number)
            .filter(|n| *n > 0.0)
            .unwrap_or(1.0);
        Ok(Self {
            crop,
            rotation,
            unit,
        })
    }

    fn point(&self, x: Option<f64>, y: Option<f64>) -> [Option<f64>; 2] {
        let [l, b, r, t] = self.crop;
        let [x, y] = match self.rotation {
            90 => [y.map(|y| y - b), x.map(|x| x - l)],
            180 => [x.map(|x| r - x), y.map(|y| y - b)],
            270 => [y.map(|y| t - y), x.map(|x| r - x)],
            _ => [x.map(|x| x - l), y.map(|y| t - y)],
        };
        [x.map(|x| x * self.unit), y.map(|y| y * self.unit)]
    }

    fn rect(&self, [left, bottom, right, top]: [f64; 4]) -> [f64; 4] {
        let [x1, y1] = self
            .point(Some(left), Some(bottom))
            .map(Option::unwrap_or_default);
        let [x2, y2] = self
            .point(Some(right), Some(top))
            .map(Option::unwrap_or_default);
        [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)]
    }
}

#[derive(Clone, Copy)]
struct Placement {
    matrix: Affine,
    opacity: f64,
    unsupported_clip: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            matrix: Affine::IDENTITY,
            opacity: 1.0,
            unsupported_clip: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Affine([f64; 6]);

impl Affine {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn read(values: &[Object]) -> Option<Self> {
        let [a, b, c, d, e, f] = values else {
            return None;
        };
        Some(Self([
            number(a)?,
            number(b)?,
            number(c)?,
            number(d)?,
            number(e)?,
            number(f)?,
        ]))
    }

    fn compose(self, other: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = other.0;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }

    fn bounds(self, [left, bottom, right, top]: [f64; 4]) -> [f64; 4] {
        let [a, b, c, d, e, f] = self.0;
        let corners = [[left, bottom], [left, top], [right, bottom], [right, top]];
        corners.into_iter().fold(
            [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            |bounds, [x, y]| {
                let x_transformed = a * x + c * y + e;
                let y_transformed = b * x + d * y + f;
                [
                    bounds[0].min(x_transformed),
                    bounds[1].min(y_transformed),
                    bounds[2].max(x_transformed),
                    bounds[3].max(y_transformed),
                ]
            },
        )
    }
}

pub(crate) fn open_destination(pdf: &Document) -> Result<Value, String> {
    let catalog = pdf.catalog().map_err(|e| e.to_string())?;
    let inspect = Summary { document: pdf };
    let Some(mut target) = inspect.value(catalog, b"OpenAction") else {
        return Ok(Value::Null);
    };
    if let Ok(action) = target.as_dict() {
        if action.get(b"S").and_then(Object::as_name).ok() != Some(b"GoTo") {
            return Ok(Value::Null);
        }
        target = action.get(b"D").map_err(|e| e.to_string())?;
    }
    let navigation = Navigation {
        inspect,
        pages: pdf.get_pages().into_iter().map(|(n, id)| (id, n)).collect(),
        catalog,
    };
    Ok(navigation
        .resolve_destination(Some(target))?
        .map_or(Value::Null, |d| json!({"page":d.page,"destination":d.view})))
}
