use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::Deserialize;
use serde_json::{Value, json};

const ADDED_STYLE: &[u8] = b"SkafStandaloneAddedStyle";
const PASTED_STYLE: &[u8] = b"SkafStandalonePastedObject";
const ADDED_TEXT: &[u8] = b"SkafStandaloneAddedText";
const ADDED_IMAGE: &[u8] = b"SkafStandaloneAddedImage";
const PAGE_LIMIT: usize = 16 * 1024 * 1024;
const OBJECT_LIMIT: usize = 20_000;
const BYTE_LIMIT: usize = 256 * 1024 * 1024;

pub(crate) fn names() -> &'static [&'static str] {
    &["object_list", "object_copy", "object_move", "object_paste"]
}

pub(crate) fn tools() -> Vec<Value> {
    let i = json!({"type":"integer","minimum":1});
    let page = json!({"doc":i,"page":i});
    let mut select = page.clone();
    select["all"] = json!({"type":"boolean"});
    select["generation"] = json!({"type":"integer","minimum":0});
    select["objects"] = json!({"type":"array","minItems":1,"maxItems":1000,"uniqueItems":true,
    "items":{"type":"object","additionalProperties":false,"required":["kind","index"],"properties":{
        "kind":{"type":"string","enum":["added","text","image"]},"index":i
    }}});
    let mut copy = select.clone();
    copy["cut"] = json!({"type":"boolean"});
    let mut movement = select;
    movement["offset"] =
        json!({"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"}});
    vec![
        tool(
            "object_list",
            "List editable page objects and their geometry.",
            true,
            &["doc", "page"],
            page.clone(),
        ),
        tool(
            "object_copy",
            "Copy or cut selected page objects to the session clipboard.",
            false,
            &["doc", "page"],
            copy,
        ),
        tool(
            "object_move",
            "Translate selected page objects.",
            false,
            &["doc", "page", "offset"],
            movement,
        ),
        tool(
            "object_paste",
            "Paste the session clipboard onto a page.",
            false,
            &["doc", "page"],
            page,
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    read_only: bool,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"read_only":read_only,"command":null,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Added,
    Text,
    Image,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    kind: Kind,
    index: u32,
}

struct Item {
    key: Key,
    category: Kind,
    rect: [f32; 4],
    text: Option<String>,
    stream: usize,
    span: Range<usize>,
}

struct Source {
    raw: Stream,
    ops: Vec<Operation>,
}

struct Page {
    id: ObjectId,
    height: f32,
    width: f32,
    sources: Vec<Source>,
    original: Vec<Object>,
    resources: Dictionary,
    items: Vec<Item>,
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|error| error.to_string())
}

#[derive(Deserialize)]
struct PageArgs {
    doc: u64,
    page: u32,
}

#[derive(Deserialize)]
struct Selection {
    #[serde(flatten)]
    page: PageArgs,
    all: Option<bool>,
    objects: Option<Vec<Key>>,
    generation: Option<u64>,
    cut: Option<bool>,
    offset: Option<[f32; 2]>,
}

pub(crate) fn list(pdf: &Document, args: Value, generation: u64) -> Result<Value, String> {
    let args: PageArgs = decode(args)?;
    let page = inspect(pdf, args.page)?;
    let list:Vec<_>=page.items.iter().map(|item|{
        json!({"kind":item.key.kind,"index":item.key.index,"type":item.category,"rect":item.rect,"text":item.text})
    }).collect();
    Ok(json!({"count":list.len(),"page":args.page,"objects":list,"generation":generation}))
}

fn inspect(pdf: &Document, page: u32) -> Result<Page, String> {
    let id = *pdf
        .get_pages()
        .get(&page)
        .ok_or_else(|| format!("page {page} does not exist"))?;
    let info = crate::pdf::Summary { document: pdf };
    let box_values = info
        .inherited(id, b"MediaBox")
        .and_then(|o| o.as_array().ok())
        .ok_or("page has no media box")?;
    let [x, y, width, height] = numbers(box_values).ok_or("invalid media box")?;
    if x != 0.
        || y != 0.
        || width <= 0.
        || height <= 0.
        || info
            .inherited(id, b"CropBox")
            .is_some_and(|o| o.as_array().ok() != Some(box_values))
        || info
            .inherited(id, b"Rotate")
            .is_some_and(|o| o.as_i64().ok().map(|a| a.rem_euclid(360)) != Some(0))
        || info
            .inherited(id, b"UserUnit")
            .is_some_and(|o| o.as_float().ok() != Some(1.0))
    {
        return Err("object positioning requires a plain unrotated, uncropped page".into());
    }
    let resources = info.inherited(id, b"Resources").map_or_else(
        || Ok(Dictionary::new()),
        |o| o.as_dict().cloned().map_err(show),
    )?;
    let page_dict = pdf.get_dictionary(id).map_err(show)?;
    let original = match page_dict.get(b"Contents") {
        Ok(contents) => match pdf.dereference(contents).map_err(show)?.1 {
            Object::Array(values) => values.clone(),
            Object::Stream(_) => vec![contents.clone()],
            Object::Null => Vec::new(),
            _ => return Err("invalid page streams".into()),
        },
        Err(_) => Vec::new(),
    };
    let fonts = resource_dict(pdf, &resources, b"Font")?;
    let pictures = resource_dict(pdf, &resources, b"XObject")?;
    let mut sources = Vec::new();
    let mut items = Vec::new();
    let mut size = 0;
    let (mut text_index, mut image_index) = (0u32, 0u32);
    let mut graphics_depth = 0u32;
    for stream in &original {
        let raw = pdf
            .dereference(stream)
            .and_then(|(_, o)| o.as_stream())
            .map_err(show)?
            .clone();
        let data = raw
            .get_plain_content_with_limit(PAGE_LIMIT - size)
            .map_err(show)?;
        size = size
            .checked_add(data.len())
            .filter(|size| *size <= PAGE_LIMIT)
            .ok_or("page content limit exceeded")?;
        let ops = Content::decode(&data).map_err(show)?.operations;
        let stream = sources.len();
        if let Ok(style) = raw
            .dict
            .get(ADDED_STYLE)
            .or_else(|_| raw.dict.get(PASTED_STYLE))
        {
            let style: Value =
                serde_json::from_slice(style.as_str().map_err(show)?).map_err(show)?;
            let rect = decode(style["rect"].clone())?;
            let text = style["text"].as_str().map(str::to_owned);
            let category = if style["type"] == "text" {
                Kind::Text
            } else {
                Kind::Image
            };
            let key = if let Ok(index) = raw
                .dict
                .get(ADDED_TEXT)
                .or_else(|_| raw.dict.get(ADDED_IMAGE))
                .and_then(Object::as_i64)
            {
                if category == Kind::Text {
                    text_index += 1;
                } else {
                    image_index += 1;
                }
                Key {
                    kind: Kind::Added,
                    index: u32::try_from(index).map_err(show)?,
                }
            } else {
                next_key(category, &mut text_index, &mut image_index)
            };
            if !balanced(&ops) {
                return Err("marked object drawing contains an unsupported operator".into());
            }
            items.push(Item {
                key,
                category,
                rect,
                text,
                stream,
                span: 0..ops.len(),
            });
        } else {
            let mut pos = 0;
            while let Some(op) = ops.get(pos) {
                let left = &ops[pos..];
                if op.operator == "BT" {
                    let end = left
                        .iter()
                        .position(|op| op.operator == "ET")
                        .ok_or("unterminated text object")?
                        + 1;
                    let (rect, text) = text_geometry(pdf, &fonts, &left[..end], height)?;
                    let key = next_key(Kind::Text, &mut text_index, &mut image_index);
                    items.push(Item {
                        key,
                        category: Kind::Text,
                        rect,
                        text: Some(text),
                        stream,
                        span: pos..pos + end,
                    });
                    pos += end;
                } else if let [first, matrix, draw, last, ..] = left
                    && first.operator == "q"
                    && matrix.operator == "cm"
                    && draw.operator == "Do"
                    && last.operator == "Q"
                {
                    let rect = picture_geometry(pdf, &pictures, matrix, draw, height)?;
                    let key = next_key(Kind::Image, &mut text_index, &mut image_index);
                    items.push(Item {
                        key,
                        category: Kind::Image,
                        rect,
                        text: None,
                        stream,
                        span: pos..pos + 4,
                    });
                    pos += 4;
                } else {
                    match op.operator.as_str() {
                        "q" => {
                            graphics_depth = graphics_depth
                                .checked_add(1)
                                .ok_or("graphics stack overflow")?
                        }
                        "Q" => {
                            graphics_depth = graphics_depth
                                .checked_sub(1)
                                .ok_or("unbalanced graphics stack")?
                        }
                        _ => {
                            return Err(format!(
                                "unsupported object drawing operator {}",
                                op.operator
                            ));
                        }
                    }
                    pos += 1;
                }
            }
        }
        sources.push(Source { raw, ops });
    }
    if graphics_depth != 0 {
        return Err("unbalanced graphics stack".into());
    }
    items.sort_by_key(|item| item.key);
    Ok(Page {
        id,
        height,
        width,
        sources,
        original,
        resources,
        items,
    })
}

fn resource_dict(pdf: &Document, resources: &Dictionary, key: &[u8]) -> Result<Dictionary, String> {
    match resources.get_deref(key, pdf) {
        Ok(object) => object.as_dict().cloned().map_err(show),
        Err(lopdf::Error::DictKey(_)) => Ok(Dictionary::new()),
        Err(error) => Err(show(error)),
    }
}

fn next_key(kind: Kind, text: &mut u32, image: &mut u32) -> Key {
    let index = if kind == Kind::Text { text } else { image };
    *index += 1;
    Key {
        kind,
        index: *index,
    }
}

fn show(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn numbers<const N: usize>(values: &[Object]) -> Option<[f32; N]> {
    if values.len() != N {
        return None;
    }
    let mut array = [0.; N];
    for (slot, value) in array.iter_mut().zip(values) {
        *slot = value.as_float().ok().filter(|n| n.is_finite())?;
    }
    Some(array)
}

fn text_geometry(
    pdf: &Document,
    fonts: &Dictionary,
    ops: &[Operation],
    height: f32,
) -> Result<([f32; 4], String), String> {
    let [_, tf, at, showing, _] = ops else {
        return Err("source objects require simple text rows".into());
    };
    if tf.operator != "Tf" || showing.operator != "Tj" {
        return Err("source objects require simple text rows".into());
    }
    let font_name = tf
        .operands
        .first()
        .and_then(|o| o.as_name().ok())
        .ok_or("invalid text font")?;
    let font = fonts
        .get_deref(font_name, pdf)
        .and_then(Object::as_dict)
        .map_err(show)?;
    if font.get(b"BaseFont").and_then(Object::as_name).ok() != Some(b"Courier")
        || font.has(b"ToUnicode")
        || font.has(b"Widths")
        || font
            .get(b"Encoding")
            .is_ok_and(|o| o.as_name().ok() != Some(b"WinAnsiEncoding"))
    {
        return Err("object selection currently supports directly painted Courier text".into());
    }
    let size = tf
        .operands
        .get(1)
        .and_then(|o| o.as_float().ok())
        .filter(|n| n.is_finite() && *n > 0.)
        .ok_or("invalid text size")?;
    let [x, y] = match at.operator.as_str() {
        "Td" => numbers(&at.operands).ok_or("invalid text offset")?,
        "Tm" => {
            let [a, b, c, d, x, y] = numbers(&at.operands).ok_or("invalid text matrix")?;
            if [a, b, c, d] != [1., 0., 0., 1.] {
                return Err("transformed or vertical text cannot be moved".into());
            }
            [x, y]
        }
        _ => return Err("unsupported text placement".into()),
    };
    let raw = showing
        .operands
        .first()
        .and_then(|o| o.as_str().ok())
        .ok_or("invalid text string")?;
    let text = Document::decode_text(&lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding"), raw)
        .map_err(show)?;
    let bottom = height - y;
    Ok((
        [
            x,
            bottom - 0.9 * size,
            x + raw.len() as f32 * 0.6 * size,
            bottom + 0.25 * size,
        ],
        text,
    ))
}

fn picture_geometry(
    pdf: &Document,
    objects: &Dictionary,
    matrix: &Operation,
    draw: &Operation,
    height: f32,
) -> Result<[f32; 4], String> {
    let name = draw
        .operands
        .first()
        .and_then(|o| o.as_name().ok())
        .ok_or("invalid picture reference")?;
    let picture = objects
        .get_deref(name, pdf)
        .and_then(Object::as_stream)
        .map_err(show)?;
    let bounds = match picture
        .dict
        .get(b"Subtype")
        .and_then(Object::as_name)
        .map_err(show)?
    {
        b"Image" => [0., 0., 1., 1.],
        b"Form" => {
            if picture.dict.get(b"Matrix").is_ok()
                || picture.dict.has(b"Group")
                || picture.dict.has(b"OC")
            {
                return Err("form artwork has unsupported transformation or draw state".into());
            }
            let values = picture
                .dict
                .get(b"BBox")
                .and_then(Object::as_array)
                .map_err(show)?;
            numbers(values).ok_or("invalid form bounds")?
        }
        _ => return Err("unsupported artwork type".into()),
    };
    let [a, b, c, d, e, f] = numbers(&matrix.operands).ok_or("invalid artwork matrix")?;
    let coordinates = [
        [bounds[0], bounds[1]],
        [bounds[2], bounds[1]],
        [bounds[0], bounds[3]],
        [bounds[2], bounds[3]],
    ];
    let mut result = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for [x, y] in coordinates {
        let x_out = a * x + c * y + e;
        let y_out = height - (b * x + d * y + f);
        result = [
            result[0].min(x_out),
            result[1].min(y_out),
            result[2].max(x_out),
            result[3].max(y_out),
        ];
    }
    if result.iter().any(|v| !v.is_finite()) {
        return Err("invalid transformed artwork bounds".into());
    }
    Ok(result)
}

fn balanced(ops: &[Operation]) -> bool {
    let mut stack = 0;
    for op in ops {
        match op.operator.as_str() {
            "q" => stack += 1,
            "Q" => {
                stack -= 1;
                if stack < 0 {
                    return false;
                }
            }
            "cm" | "Do" | "BT" | "ET" | "Tf" | "Tj" | "Tm" | "Td" | "Tc" | "Tw" | "Tz" | "re"
            | "W" | "n" | "g" | "rg" | "k" => {}
            _ => return false,
        }
    }
    stack == 0
}

fn selected<'a>(
    page: &'a Page,
    args: &Selection,
    generation: u64,
) -> Result<Vec<&'a Item>, String> {
    if args.generation.is_some_and(|value| value != generation) {
        return Err("Refresh the object selection with object_list after a document change".into());
    }
    let selection = match (args.all == Some(true), args.objects.as_deref()) {
        (true, None) => page.items.iter().collect(),
        (false, Some(objects)) => {
            let wanted: BTreeSet<_> = objects.iter().copied().collect();
            if wanted.len() != objects.len() {
                return Err("choose each object at most once".into());
            }
            let selected: Vec<_> = page
                .items
                .iter()
                .filter(|item| wanted.contains(&item.key))
                .collect();
            if selected.len() != wanted.len() {
                return Err("selected page object does not exist".into());
            }
            selected
        }
        _ => return Err("select objects or pass all: true".into()),
    };
    if !(1..=1000).contains(&selection.len()) {
        return Err("select between 1 and 1000 objects".into());
    }
    Ok(selection)
}

pub(crate) struct Change {
    label: &'static str,
    max: u32,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        pdf.max_id = pdf.max_id.max(self.max);
        for (id, original, draft) in &self.objects {
            if let Some(value) = if forward { draft } else { original } {
                pdf.objects.insert(*id, value.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        Ok(())
    }
}

fn commit(pdf: &mut Document, draft: &Document, label: &'static str) -> Result<Change, String> {
    let keys: BTreeSet<_> = pdf
        .objects
        .keys()
        .chain(draft.objects.keys())
        .copied()
        .collect();
    let edit = Change {
        label,
        max: draft.max_id,
        objects: keys
            .into_iter()
            .filter_map(|id| {
                let old = pdf.objects.get(&id);
                let new = draft.objects.get(&id);
                (old != new).then(|| (id, old.cloned(), new.cloned()))
            })
            .collect(),
    };
    edit.apply(pdf, true)?;
    Ok(edit)
}

pub(crate) fn move_objects(
    pdf: &mut Document,
    args: Value,
    generation: u64,
) -> Result<(Value, Change), String> {
    let args: Selection = decode(args)?;
    let offset = args
        .offset
        .filter(|pair| {
            pair.iter().all(|n| n.is_finite() && n.abs() < 100_000.) && *pair != [0., 0.]
        })
        .ok_or("Specify a finite offset that moves the selection")?;
    let page = inspect(pdf, args.page.page)?;
    let items = selected(&page, &args, generation)?;
    let count = items.len();
    let draft = change_page(pdf, &page, &items, Some(offset))?;
    let change = commit(
        pdf,
        &draft,
        if count == 1 {
            "Move object"
        } else {
            "Move objects"
        },
    )?;
    Ok((json!({"moved":count}), change))
}

fn change_page(
    pdf: &Document,
    page: &Page,
    items: &[&Item],
    offset: Option<[f32; 2]>,
) -> Result<Document, String> {
    let mut draft = pdf.clone();
    let mut contents = page.original.clone();
    for (i, source) in page.sources.iter().enumerate() {
        let mut selected: Vec<_> = items
            .iter()
            .filter(|item| item.stream == i)
            .copied()
            .collect();
        let added = source.raw.dict.has(ADDED_STYLE);
        let added_index = source
            .raw
            .dict
            .get(ADDED_TEXT)
            .or_else(|_| source.raw.dict.get(ADDED_IMAGE))
            .and_then(Object::as_i64)
            .ok();
        let removed_before = added_index.map_or(0, |index| {
            items
                .iter()
                .filter(|item| item.key.kind == Kind::Added && i64::from(item.key.index) < index)
                .count()
        }) as i64;
        if selected.is_empty() && (!added || removed_before == 0 || offset.is_some()) {
            continue;
        }
        selected.sort_by_key(|item| std::cmp::Reverse(item.span.start));
        let mut stream = source.raw.clone();
        let mut output = source.ops.clone();
        if let Some(delta) = offset {
            for item in selected {
                let ops = translate(&output[item.span.clone()], delta)?;
                output.splice(item.span.clone(), ops);
            }
            for key in [ADDED_STYLE, PASTED_STYLE] {
                if let Ok(object) = stream.dict.get(key) {
                    let mut meta: Value =
                        serde_json::from_slice(object.as_str().map_err(show)?).map_err(show)?;
                    let rect: [f32; 4] = decode(meta["rect"].clone())?;
                    meta["rect"] = json!(shift(rect, delta));
                    stream
                        .dict
                        .set(key, Object::string_literal(meta.to_string()));
                }
            }
        } else {
            for item in selected {
                output.drain(item.span.clone());
            }
            if added && removed_before > 0 {
                for key in [ADDED_TEXT, ADDED_IMAGE] {
                    if stream.dict.has(key) {
                        stream
                            .dict
                            .set(key, added_index.unwrap_or_default() - removed_before);
                    }
                }
            }
        }
        if output.is_empty() && offset.is_none() {
            contents[i] = Object::Null;
        } else {
            stream.set_plain_content(Content { operations: output }.encode().map_err(show)?);
            contents[i] = Object::Reference(draft.add_object(stream));
        }
    }
    contents.retain(|object| !matches!(object, Object::Null));
    draft
        .get_dictionary_mut(page.id)
        .map_err(show)?
        .set("Contents", contents);
    Ok(draft)
}

fn shift(rect: [f32; 4], [dx, dy]: [f32; 2]) -> [f32; 4] {
    [rect[0] + dx, rect[1] + dy, rect[2] + dx, rect[3] + dy]
}

fn translate(ops: &[Operation], [dx, dy]: [f32; 2]) -> Result<Vec<Operation>, String> {
    let mut output = ops.to_vec();
    if let [first, _, position, _, _] = output.as_mut_slice()
        && first.operator == "BT"
        && (position.operator == "Td" || position.operator == "Tm")
    {
        shift_operands(position, dx, -dy)?;
    } else if let [push, matrix, _, pop] = output.as_mut_slice()
        && push.operator == "q"
        && matrix.operator == "cm"
        && pop.operator == "Q"
    {
        shift_operands(matrix, dx, -dy)?;
    } else if dx != 0. || dy != 0. {
        output.insert(
            0,
            Operation::new(
                "cm",
                vec![
                    1.into(),
                    0.into(),
                    0.into(),
                    1.into(),
                    dx.into(),
                    (-dy).into(),
                ],
            ),
        );
        output.insert(0, Operation::new("q", vec![]));
        output.push(Operation::new("Q", vec![]));
    }
    Ok(output)
}

fn shift_operands(op: &mut Operation, dx: f32, dy: f32) -> Result<(), String> {
    if op.operands.len() < 2 {
        return Err("invalid object position".into());
    }
    let i = op.operands.len() - 2;
    let x = op.operands[i].as_float().map_err(show)? + dx;
    let y = op.operands[i + 1].as_float().map_err(show)? + dy;
    if !x.is_finite() || !y.is_finite() {
        return Err("invalid translated position".into());
    }
    op.operands[i] = x.into();
    op.operands[i + 1] = y.into();
    Ok(())
}

struct Fragment {
    category: Kind,
    rect: [f32; 4],
    text: Option<String>,
    operations: Vec<Operation>,
}

pub(crate) struct Clipboard {
    doc: u64,
    page: u32,
    completed: u32,
    resources: Dictionary,
    source: Document,
    fragments: Vec<Fragment>,
}

pub(crate) fn copy(
    pdf: &mut Document,
    args: Value,
    generation: u64,
) -> Result<(Value, Clipboard, Option<Change>), String> {
    let args: Selection = decode(args)?;
    let page = inspect(pdf, args.page.page)?;
    let selected = selected(&page, &args, generation)?;
    let text = selected
        .iter()
        .filter_map(|item| item.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    let mut copy = Clipboard {
        doc: args.page.doc,
        page: args.page.page,
        completed: 0,
        resources: Dictionary::new(),
        source: Document::with_version("1.7"),
        fragments: Vec::new(),
    };
    let mut resources = Dictionary::new();
    for item in selected.iter().copied() {
        let operations = page.sources[item.stream].ops[item.span.clone()].to_vec();
        for op in &operations {
            if let Some(group) = resource_group(op) {
                let key = op
                    .operands
                    .first()
                    .and_then(|o| o.as_name().ok())
                    .ok_or("invalid object resource name")?;
                let category = resource_dict(pdf, &page.resources, group)?;
                let used = category.get(key).map_err(show)?.clone();
                let mut destination = resource_dict(pdf, &resources, group)?;
                destination.set(key, used);
                resources.set(group, destination);
            }
        }
        copy.fragments.push(Fragment {
            category: item.category,
            rect: item.rect,
            text: item.text.clone(),
            operations,
        });
    }
    copy.resources = Importer::new(pdf, &mut copy.source).dictionary(&resources, 0)?;
    let change = if args.cut == Some(true) {
        let draft = change_page(pdf, &page, &selected, None)?;
        let label = match selected.as_slice() {
            [one] if one.key.kind == Kind::Added => "Delete content",
            [one] if one.key.kind == Kind::Text => "Delete text",
            [_] => "Delete object",
            _ => "Delete objects",
        };
        Some(commit(pdf, &draft, label)?)
    } else {
        None
    };
    Ok((json!({"copied":selected.len(),"text":text}), copy, change))
}

fn resource_group(op: &Operation) -> Option<&'static [u8]> {
    match op.operator.as_str() {
        "Tf" => Some(b"Font"),
        "Do" => Some(b"XObject"),
        _ => None,
    }
}

pub(crate) fn paste(
    pdf: &mut Document,
    args: Value,
    clipboard: &mut Clipboard,
) -> Result<(Value, Change), String> {
    let args: PageArgs = decode(args)?;
    let page = inspect(pdf, args.page)?;
    let mut draft = pdf.clone();
    let mut joined = page.resources.clone();
    let mut names = BTreeMap::new();
    let mut importer = Importer::new(&clipboard.source, &mut draft);
    for (category, objects) in clipboard.resources.iter() {
        let mut destination = resource_dict(pdf, &joined, category)?;
        for (name, object) in objects.as_dict().map_err(show)?.iter() {
            let new = (1..=OBJECT_LIMIT)
                .map(|n| format!("SkafPaste{n}").into_bytes())
                .find(|candidate| !destination.has(candidate))
                .ok_or("paste resource limit exceeded")?;
            destination.set(new.clone(), importer.object(object, 0)?);
            names.insert((category.as_slice(), name.as_slice()), new);
        }
        joined.set(category.as_slice(), destination);
    }
    let on_origin = args.doc == clipboard.doc && args.page == clipboard.page;
    let offset = if on_origin {
        18.0 * clipboard.completed.saturating_add(1) as f32
    } else {
        0.0
    };
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for entry in &clipboard.fragments {
        let rect = entry.rect;
        bounds = [
            bounds[0].min(rect[0]),
            bounds[1].min(rect[1]),
            bounds[2].max(rect[2]),
            bounds[3].max(rect[3]),
        ];
    }
    let shifted = shift(bounds, [offset, offset]);
    let offset = if shifted[0] < 0.
        || shifted[1] < 0.
        || shifted[2] > page.width
        || shifted[3] > page.height
    {
        [
            (page.width - bounds[0] - bounds[2]) * 0.5,
            (page.height - bounds[1] - bounds[3]) * 0.5,
        ]
    } else {
        [offset, offset]
    };
    let mut streams = page.original.clone();
    for entry in &clipboard.fragments {
        let mut ops = entry.operations.clone();
        for op in &mut ops {
            if let Some(category) = resource_group(op) {
                let name = op.operands[0].as_name().map_err(show)?;
                let new = names
                    .get(&(category, name))
                    .ok_or("missing copied resource")?;
                op.operands[0] = Object::Name(new.clone());
            }
        }
        let operations = translate(&ops, offset)?;
        let bytes = Content { operations }.encode().map_err(show)?;
        let style =
            json!({"type":entry.category,"rect":shift(entry.rect,offset),"text":entry.text});
        let stream = draft.add_object(Stream::new(
            dictionary! {PASTED_STYLE=>Object::string_literal(style.to_string())},
            bytes,
        ));
        streams.push(Object::Reference(stream));
    }
    let target = draft.get_dictionary_mut(page.id).map_err(show)?;
    target.set("Contents", streams);
    target.set("Resources", joined);
    let change = commit(pdf, &draft, "Paste")?;
    if on_origin {
        clipboard.completed = clipboard.completed.saturating_add(1);
    }
    Ok((json!({"pasted":clipboard.fragments.len()}), change))
}

struct Importer<'a> {
    source: &'a Document,
    target: &'a mut Document,
    mapped: BTreeMap<ObjectId, ObjectId>,
    bytes: usize,
}

impl<'a> Importer<'a> {
    fn new(source: &'a Document, target: &'a mut Document) -> Self {
        Self {
            source,
            target,
            mapped: BTreeMap::new(),
            bytes: 0,
        }
    }

    fn dictionary(&mut self, source: &Dictionary, depth: usize) -> Result<Dictionary, String> {
        let mut output = Dictionary::new();
        for (key, value) in source.iter() {
            self.account(key.len())?;
            output.set(key.as_slice(), self.object(value, depth + 1)?);
        }
        Ok(output)
    }

    fn account(&mut self, bytes: usize) -> Result<(), String> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|total| *total <= BYTE_LIMIT)
            .ok_or("clipboard exceeds 256 MiB")?;
        Ok(())
    }

    fn object(&mut self, object: &Object, depth: usize) -> Result<Object, String> {
        if depth > 100 {
            return Err("clipboard resource nesting exceeds 100 levels".into());
        }
        self.account(16)?;
        match object {
            Object::Reference(source) => {
                if let Some(&id) = self.mapped.get(source) {
                    return Ok(Object::Reference(id));
                }
                if self.mapped.len() >= OBJECT_LIMIT {
                    return Err("clipboard exceeds 20,000 resources".into());
                }
                let target = self.target.new_object_id();
                self.mapped.insert(*source, target);
                let resource = self.source.get_object(*source).map_err(show)?;
                let copied = self.object(resource, depth + 1)?;
                self.target.set_object(target, copied);
                Ok(Object::Reference(target))
            }
            Object::Array(values) => Ok(Object::Array(
                values
                    .iter()
                    .map(|value| self.object(value, depth + 1))
                    .collect::<Result<_, _>>()?,
            )),
            Object::Dictionary(dict) => Ok(Object::Dictionary(self.dictionary(dict, depth + 1)?)),
            Object::Stream(stream) => {
                if stream.dict.has(b"F") || stream.dict.has(b"FFilter") {
                    return Err("external stream data cannot be copied".into());
                }
                self.account(stream.content.len())?;
                Ok(Object::Stream(Stream::new(
                    self.dictionary(&stream.dict, depth + 1)?,
                    stream.content.clone(),
                )))
            }
            Object::String(bytes, _) | Object::Name(bytes) => {
                self.account(bytes.len())?;
                Ok(object.clone())
            }
            _ => Ok(object.clone()),
        }
    }
}
