use std::{collections::BTreeSet, path::Path};

use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
};
use serde::Deserialize;
use serde_json::{Value, json};

const STYLE: &[u8] = b"SkafStandaloneAddedStyle";
const TEXT: &[u8] = b"SkafStandaloneAddedText";
const IMAGE: &[u8] = b"SkafStandaloneAddedImage";

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "content_list",
        "content_update",
        "content_delete",
        "content_copy",
        "text_edit",
        "text_edit_layout",
        "text_replace",
    ]
}

pub(crate) fn is_read(name: &str) -> bool {
    matches!(name, "content_list" | "text_edit_layout")
}

pub(crate) fn tools() -> Vec<Value> {
    let number = json!({"type":"number"});
    let point = |n| json!({"type":"array","items":number,"minItems":n,"maxItems":n});
    let index = json!({"type":"integer","minimum":1});
    let boolean = json!({"type":"boolean"});
    let properties = json!({"doc":index,"page":index,"index":index});
    let mut update = crate::automation::content::added_text::schema();
    let update_fields = update.as_object_mut().expect("schema properties");
    for key in ["at", "width"] {
        update_fields.remove(key);
    }
    update["text"] = json!({"type":"string"});
    update["index"] = index.clone();
    update["rotate"] = json!({"type":"integer"});
    update["flip_h"] = boolean.clone();
    update["flip_v"] = boolean;
    update["crop"] = json!({"type":"array","minItems":4,"maxItems":4,
        "items":{"type":"number","minimum":0,"maximum":0.95}});
    update["image"] = json!({"type":"string"});
    let mut tools = vec![
        entry(
            "content_list",
            "List the added text and pictures in the document.",
            &["doc"],
            json!({"doc":index}),
        ),
        entry(
            "content_update",
            "Edit an added text box or picture.",
            &["doc", "page", "index"],
            update,
        ),
        entry(
            "content_delete",
            "Delete an added item.",
            &["doc", "page", "index"],
            properties,
        ),
        entry(
            "content_copy",
            "Copy an added text box or picture.",
            &["doc", "page", "index"],
            json!({"doc":index,"page":index,"index":index,"to_doc":index,"to_page":index,"at":point(2)}),
        ),
    ];
    tools.extend(text_tools());
    tools
}

fn entry(name: &str, description: &str, required: &[&str], properties: Value) -> Value {
    let command = match name {
        "text_edit" | "text_edit_layout" => Some("edit.edit_text"),
        "text_replace" => Some("edit.replace"),
        _ => None,
    };
    json!({"name":name,"description":description,"read_only":is_read(name),"command":command,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,
            "properties":properties}})
}

struct ObjectChange {
    id: ObjectId,
    before: Option<Object>,
    after: Option<Object>,
}

pub(crate) struct Change {
    label: &'static str,
    max_id: u32,
    objects: Vec<ObjectChange>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        pdf.max_id = pdf.max_id.max(self.max_id);
        for change in &self.objects {
            let value = if forward {
                &change.after
            } else {
                &change.before
            };
            if let Some(value) = value {
                pdf.objects.insert(change.id, value.clone());
            } else {
                pdf.objects.remove(&change.id);
            }
        }
        Ok(())
    }
}

pub(crate) fn query(name: &str, pdf: &Document, args: Value) -> Result<Value, String> {
    if name == "text_edit_layout" {
        return edit_source(pdf, args, true).map(|(value, _)| value);
    }
    if name != "content_list" {
        return Err(format!("unknown content query {name}"));
    }
    let mut list = Vec::new();
    for (page, id) in pdf.get_pages() {
        for mut item in items(pdf, id)? {
            let position = item.index;
            let entry = item
                .style
                .as_object_mut()
                .ok_or("invalid added content style")?;
            entry.remove("align");
            entry.remove("aligns");
            entry.remove("color");
            entry.remove("resource");
            entry.remove("rotate");
            entry.remove("flip_h");
            entry.remove("flip_v");
            entry.remove("crop");
            if let Some(Value::String(font)) = entry.get_mut("font") {
                font.make_ascii_lowercase();
                if let Some(first) = font.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
            }
            item.style["index"] = json!(position);
            item.style["page"] = json!(page);
            list.push(item.style);
        }
    }
    Ok(json!({"count":list.len(),"items":list}))
}

#[derive(Deserialize)]
struct Target {
    doc: u32,
    page: u32,
    index: u32,
}
struct Item {
    index: u32,
    stream: Object,
    style: Value,
}

fn page_id(pdf: &Document, page: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

fn items(pdf: &Document, page: ObjectId) -> Result<Vec<Item>, String> {
    let mut added = Vec::new();
    for stream in streams(pdf, page)? {
        if let Some(index) = crate::automation::pages::edit::added_item_index(pdf, &stream) {
            let data = pdf
                .dereference(&stream)
                .map_err(|e| e.to_string())?
                .1
                .as_stream()
                .map_err(|e| e.to_string())?
                .dict
                .get(STYLE)
                .and_then(Object::as_str)
                .map_err(|_| "the added item lacks editable appearance metadata")?;
            let style = serde_json::from_slice(data).map_err(|e| e.to_string())?;
            added.push(Item {
                index,
                stream,
                style,
            });
        }
    }
    Ok(added)
}

fn streams(pdf: &Document, page: ObjectId) -> Result<Vec<Object>, String> {
    let dict = pdf.get_dictionary(page).map_err(|e| e.to_string())?;
    match dict.get(b"Contents") {
        Ok(value) => match pdf.dereference(value).map_err(|e| e.to_string())?.1 {
            Object::Array(values) => Ok(values.clone()),
            Object::Stream(_) => Ok(vec![value.clone()]),
            Object::Null => Ok(Vec::new()),
            _ => Err("invalid page content stream".into()),
        },
        Err(lopdf::Error::DictKey(_)) => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Value, Change), String> {
    if name == "text_edit" || name == "text_replace" {
        let (result, change) = if name == "text_edit" {
            edit_source(pdf, args, false)?
        } else {
            replace_source(pdf, args)?
        };
        change.apply(pdf, true)?;
        return Ok((result, change));
    }
    let target: Target = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
    let page = page_id(pdf, target.page)?;
    let item = items(pdf, page)?
        .into_iter()
        .find(|item| item.index == target.index)
        .ok_or_else(|| format!("no added item {} on page {}", target.index, target.page))?;
    let mut draft = pdf.clone();
    let mut result = json!({});
    let label = match name {
        "content_delete" => {
            remove(&mut draft, page, &item, true)?;
            "Delete content"
        }
        "content_update" => {
            update(&mut draft, page, &target, item, args, read)?;
            "Edit content"
        }
        "content_copy" => {
            result = copy(&mut draft, &target, item, args)?;
            "Paste"
        }
        _ => return Err(format!("unknown content edit {name}")),
    };
    let change = object_changes(pdf, &draft, label);
    change.apply(pdf, true)?;
    Ok((result, change))
}

fn object_changes(pdf: &Document, draft: &Document, label: &'static str) -> Change {
    let ids: BTreeSet<_> = pdf
        .objects
        .keys()
        .chain(draft.objects.keys())
        .copied()
        .collect();
    Change {
        label,
        max_id: draft.max_id,
        objects: ids
            .into_iter()
            .filter_map(|id| {
                let before = pdf.objects.get(&id);
                let after = draft.objects.get(&id);
                (before != after).then(|| ObjectChange {
                    id,
                    before: before.cloned(),
                    after: after.cloned(),
                })
            })
            .collect(),
    }
}

fn remove(pdf: &mut Document, page: ObjectId, item: &Item, renumber: bool) -> Result<(), String> {
    let mut contents = streams(pdf, page)?;
    let position = contents
        .iter()
        .position(|stream| stream == &item.stream)
        .ok_or("added drawing disappeared")?;
    contents.remove(position);
    if renumber {
        for stream in &mut contents[position..] {
            if let Some(index) = crate::automation::pages::edit::added_item_index(pdf, stream) {
                *stream = reindex(pdf, stream, index - 1)?;
            }
        }
    }
    pdf.get_dictionary_mut(page)
        .map_err(|e| e.to_string())?
        .set("Contents", contents);
    Ok(())
}

fn reindex(pdf: &mut Document, stream: &Object, index: u32) -> Result<Object, String> {
    let mut drawing = pdf
        .dereference(stream)
        .map_err(|e| e.to_string())?
        .1
        .as_stream()
        .map_err(|e| e.to_string())?
        .clone();
    let marker = if drawing.dict.has(TEXT) { TEXT } else { IMAGE };
    drawing.dict.set(marker, i64::from(index));
    Ok(Object::Reference(pdf.add_object(drawing)))
}

fn replace_stream(
    pdf: &mut Document,
    page: ObjectId,
    old: &Object,
    new: &Object,
) -> Result<(), String> {
    let mut contents = streams(pdf, page)?;
    let slot = contents
        .iter()
        .position(|stream| stream == old)
        .ok_or("added drawing disappeared")?;
    let mut slot = slot;
    if let Some(appended) = contents.iter().rposition(|stream| stream == new)
        && slot != appended
    {
        contents.remove(appended);
        if appended < slot {
            slot -= 1;
        }
    }
    contents[slot] = new.clone();
    pdf.get_dictionary_mut(page)
        .map_err(|e| e.to_string())?
        .set("Contents", contents);
    Ok(())
}

const TEXT_STYLE: &[&str] = &[
    "text",
    "font",
    "size",
    "bold",
    "italic",
    "color",
    "gray",
    "cmyk",
    "align",
    "aligns",
    "char_spacing",
];
const IMAGE_STYLE: &[&str] = &["rotate", "flip_h", "flip_v", "crop", "image"];

fn update(
    pdf: &mut Document,
    page: ObjectId,
    target: &Target,
    item: Item,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let mut style = item.style.clone();
    if let Some(rect) = args.get("rect") {
        style["rect"] = rect.clone();
    }
    if style["type"] == "text" {
        if IMAGE_STYLE.iter().any(|key| args.get(key).is_some()) {
            return Err("image options require an added picture".into());
        }
        if ["color", "gray", "cmyk"]
            .iter()
            .any(|key| args.get(key).is_some())
        {
            let fields = style.as_object_mut().ok_or("invalid text style")?;
            for key in ["color", "gray", "cmyk"] {
                fields.remove(key);
            }
        }
        merge_fields(&mut style, &args, TEXT_STYLE);
        let new = add_text(pdf, target.doc, target.page, &style)?;
        let indexed = reindex(pdf, &new, item.index)?;
        replace_stream(pdf, page, &new, &indexed)?;
        replace_stream(pdf, page, &item.stream, &indexed)?;
    } else {
        if TEXT_STYLE.iter().any(|key| args.get(key).is_some()) {
            return Err("text options require an added text box".into());
        }
        if let Some(file) = args.get("image") {
            let path = file.as_str().ok_or("invalid replacement picture path")?;
            let (result, _) = crate::automation::pages::edit::change(
                "page_add_image",
                pdf,
                json!({"doc":target.doc,"page":target.page,"path":path,"rect":style["rect"]}),
                read,
            )?;
            let index = result["index"].as_u64().ok_or("new picture has no index")? as u32;
            let next = items(pdf, page)?
                .into_iter()
                .find(|item| item.index == index)
                .ok_or("new picture disappeared")?;
            style["resource"] = next.style["resource"].clone();
            remove(pdf, page, &next, false)?;
        }
        if let Some(turns) = args.get("rotate") {
            let new = turns
                .as_i64()
                .filter(|value| value % 90 == 0)
                .ok_or("rotate needs a multiple of 90")?;
            style["rotate"] = json!(
                (style["rotate"].as_i64().unwrap_or(0) + new.rem_euclid(360)).rem_euclid(360)
            );
        }
        for key in ["flip_h", "flip_v"] {
            if args[key].as_bool() == Some(true) {
                style[key] = json!(!style[key].as_bool().unwrap_or(false));
            }
        }
        merge_fields(&mut style, &args, &["crop"]);
        let next = image_drawing(pdf, page, item.index, style)?;
        replace_stream(pdf, page, &item.stream, &next)?;
    }
    Ok(())
}

fn merge_fields(dest: &mut Value, source: &Value, keys: &[&str]) {
    for &key in keys {
        if let Some(value) = source.get(key) {
            dest[key] = value.clone();
        }
    }
}

fn add_text(pdf: &mut Document, doc: u32, page: u32, style: &Value) -> Result<Object, String> {
    let mut args = json!({"doc":doc,"page":page,"rect":style["rect"]});
    merge_fields(&mut args, style, TEXT_STYLE);
    let (index, _) = crate::automation::content::added_text::add(pdf, args)?;
    items(pdf, page_id(pdf, page)?)?
        .into_iter()
        .find(|item| item.index as usize == index)
        .map(|item| item.stream)
        .ok_or_else(|| "new text drawing disappeared".into())
}

fn copy(pdf: &mut Document, target: &Target, item: Item, args: Value) -> Result<Value, String> {
    if args["to_doc"]
        .as_u64()
        .is_some_and(|doc| doc != u64::from(target.doc))
    {
        return Err("copying added items across open documents is unsupported".into());
    }
    let to_page = args
        .get("to_page")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or(target.page);
    let source_page = page_id(pdf, target.page)?;
    let dest_page = page_id(pdf, to_page)?;
    let sibling_items = items(pdf, dest_page)?;
    let rect = rect(&item.style["rect"])?;
    let at = if let Some(at) = args.get("at") {
        serde_json::from_value::<[f32; 2]>(at.clone()).map_err(|e| e.to_string())?
    } else if source_page == dest_page {
        let delta = 18.0
            * sibling_items
                .iter()
                .filter(|sibling| {
                    let mut appearance = sibling.style.clone();
                    appearance["rect"] = item.style["rect"].clone();
                    appearance == item.style
                })
                .count()
                .max(1) as f32;
        [rect[0] + delta, rect[1] + delta]
    } else {
        [rect[0], rect[1]]
    };
    let [width, height] = dimensions(pdf, dest_page)?;
    let w = rect[2] - rect[0];
    let h = rect[3] - rect[1];
    let left = at[0].clamp(0.0, (width - w).max(0.0));
    let top = at[1].clamp(0.0, (height - h).max(0.0));
    let mut style = item.style;
    style["rect"] = json!([left, top, left + w, top + h]);
    if style["type"] == "text" {
        add_text(pdf, target.doc, to_page, &style)?;
    } else {
        if source_page != dest_page {
            let resources = resources(pdf, source_page)?;
            let xobjects = resources
                .get_deref(b"XObject", pdf)
                .and_then(Object::as_dict)
                .map_err(|error| error.to_string())?;
            let picture = xobjects
                .get(resource(&style)?.as_bytes())
                .map_err(|error| error.to_string())?
                .clone();
            style["resource"] = json!(register_picture(pdf, dest_page, picture)?);
        }
        let index = sibling_items
            .last()
            .map_or(0, |item| item.index)
            .checked_add(1)
            .ok_or("too many added items")?;
        let stream = image_drawing(pdf, dest_page, index, style)?;
        let mut contents = streams(pdf, dest_page)?;
        if !contents.is_empty() {
            let start = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
            let end = pdf.add_object(Stream::new(Dictionary::new(), b"Q\n".to_vec()));
            contents.insert(0, Object::Reference(start));
            contents.push(Object::Reference(end));
        }
        contents.push(stream);
        pdf.get_dictionary_mut(dest_page)
            .map_err(|e| e.to_string())?
            .set("Contents", contents);
    }
    let copied = items(pdf, dest_page)?
        .pop()
        .ok_or("pasted drawing disappeared")?;
    Ok(json!({"page":to_page,"index":copied.index,"rect":copied.style["rect"]}))
}

fn rect(value: &Value) -> Result<[f32; 4], String> {
    let bounds: [f32; 4] = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if bounds
        .iter()
        .any(|value| !value.is_finite() || value.abs() > 100_000.0)
        || bounds[0] >= bounds[2]
        || bounds[1] >= bounds[3]
    {
        return Err("invalid added item bounds".into());
    }
    Ok(bounds)
}

fn dimensions(pdf: &Document, page: ObjectId) -> Result<[f32; 2], String> {
    let summary = crate::pdf::Summary { document: pdf };
    let media = summary
        .inherited(page, b"MediaBox")
        .and_then(|obj| obj.as_array().ok())
        .ok_or("page has no media rectangle")?;
    let [left, bottom, right, top] = media.as_slice() else {
        return Err("invalid page size".into());
    };
    let parse = |obj: &Object| obj.as_float().map_err(|e| e.to_string());
    let [width, height] = [parse(right)? - parse(left)?, parse(top)? - parse(bottom)?];
    if width <= 0.0
        || height <= 0.0
        || parse(left)? != 0.0
        || parse(bottom)? != 0.0
        || summary
            .inherited(page, b"CropBox")
            .is_some_and(|crop| crop.as_array().ok() != Some(media))
        || summary
            .inherited(page, b"Rotate")
            .is_some_and(|rotate| rotate.as_i64().map(|r| r.rem_euclid(360)).ok() != Some(0))
        || summary
            .inherited(page, b"UserUnit")
            .is_some_and(|unit| unit.as_float().ok() != Some(1.0))
    {
        return Err(
            "added items require an unrotated page with an unshifted, uncropped media box".into(),
        );
    }
    Ok([width, height])
}

fn resources(pdf: &Document, page: ObjectId) -> Result<Dictionary, String> {
    crate::pdf::Summary { document: pdf }
        .inherited(page, b"Resources")
        .map_or_else(
            || Ok(Dictionary::new()),
            |obj| obj.as_dict().cloned().map_err(|e| e.to_string()),
        )
}

fn register_picture(pdf: &mut Document, page: ObjectId, picture: Object) -> Result<String, String> {
    let mut resources = resources(pdf, page)?;
    let mut pictures = match resources.get_deref(b"XObject", pdf) {
        Ok(value) => value.as_dict().map_err(|e| e.to_string())?.clone(),
        Err(lopdf::Error::DictKey(_)) => Dictionary::new(),
        Err(error) => return Err(error.to_string()),
    };
    let id = (1..=20_000)
        .map(|i| format!("SkafStandaloneImage{i}"))
        .find(|candidate| !pictures.has(candidate.as_bytes()))
        .ok_or("image resource limit exceeded")?;
    pictures.set(id.as_bytes(), picture);
    resources.set("XObject", pictures);
    pdf.get_dictionary_mut(page)
        .map_err(|e| e.to_string())?
        .set("Resources", resources);
    Ok(id)
}

fn resource(style: &Value) -> Result<&str, String> {
    style["resource"]
        .as_str()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "added picture has no resource".into())
}

fn image_drawing(
    pdf: &mut Document,
    page: ObjectId,
    index: u32,
    style: Value,
) -> Result<Object, String> {
    let [_, height] = dimensions(pdf, page)?;
    let [left, top, right, bottom] = rect(&style["rect"])?;
    let [crop_left, crop_bottom, crop_right, crop_top]: [f32; 4] =
        serde_json::from_value(style["crop"].clone()).map_err(|e| e.to_string())?;
    let width_fraction = 1.0 - crop_left - crop_right;
    let height_fraction = 1.0 - crop_bottom - crop_top;
    if [crop_left, crop_bottom, crop_right, crop_top]
        .iter()
        .any(|v| !(0.0..=0.95).contains(v))
        || width_fraction < 0.049_999
        || height_fraction < 0.049_999
    {
        return Err("image crop must leave at least five percent on each axis".into());
    }
    let transform =
        |values: [f32; 6]| Operation::new("cm", values.into_iter().map(Object::Real).collect());
    let rotation = match style["rotate"].as_i64().unwrap_or(0) {
        0 => [1., 0., 0., 1., 0., 0.],
        90 => [0., 1., -1., 0., 1., 0.],
        180 => [-1., 0., 0., -1., 1., 1.],
        270 => [0., -1., 1., 0., 0., 1.],
        _ => return Err("invalid image rotation".into()),
    };
    let flip_x = if style["flip_h"] == true { -1.0 } else { 1.0 };
    let flip_y = if style["flip_v"] == true { -1.0 } else { 1.0 };
    let drawing = Content {
        operations: vec![
            Operation::new("q", vec![]),
            transform([right - left, 0.0, 0.0, bottom - top, left, height - bottom]),
            Operation::new("re", vec![0.into(), 0.into(), 1.into(), 1.into()]),
            Operation::new("W", vec![]),
            Operation::new("n", vec![]),
            transform([
                flip_x,
                0.0,
                0.0,
                flip_y,
                (1.0 - flip_x) * 0.5,
                (1.0 - flip_y) * 0.5,
            ]),
            transform(rotation),
            transform([
                1.0 / width_fraction,
                0.0,
                0.0,
                1.0 / height_fraction,
                -crop_left / width_fraction,
                -crop_bottom / height_fraction,
            ]),
            Operation::new(
                "Do",
                vec![Object::Name(resource(&style)?.as_bytes().to_vec())],
            ),
            Operation::new("Q", vec![]),
        ],
    }
    .encode()
    .map_err(|e| e.to_string())?;
    let mut metadata = Dictionary::new();
    metadata.set(IMAGE, i64::from(index));
    metadata.set(STYLE, Object::string_literal(style.to_string()));
    Ok(Object::Reference(
        pdf.add_object(Stream::new(metadata, drawing)),
    ))
}

fn text_tools() -> Vec<Value> {
    let n = json!({"type":"number"});
    let pos = json!({"type":"integer","minimum":1});
    let boolean = json!({"type":"boolean"});
    let string = json!({"type":"string"});
    let base = json!({"doc":pos,"page":pos,"paragraph":pos,"size":n,"text":string,"width":n,"font_resource":string,
        "ranges":{"type":"array","items":{"type":"object"},"maxItems":1024}});
    let mut edit = base.clone();
    edit["line"] = pos.clone();
    edit["size"] = json!({"type":"number","exclusiveMinimum":0});
    let font = json!({"type":"string","enum":["helvetica","times","courier"]});
    for key in ["bold", "italic", "underline"] {
        edit[key] = boolean.clone();
    }
    for key in [
        "char_spacing",
        "scale",
        "dx",
        "dy",
        "line_spacing",
        "paragraph_spacing",
    ] {
        edit[key] = n.clone();
    }
    edit["font"] = font.clone();
    edit["color"] = string.clone();
    edit["align"] = json!({"type":"string","enum":["left","center","right","justify"]});
    edit["aligns"] = json!({"type":"array","maxItems":4096,"items":{"type":"string",
        "enum":["left","center","right","justify","inherit"]}});
    edit["ranges"]["items"] = json!({"type":"object","required":["range"],"properties":{
        "range":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"integer","minimum":0}},
        "font":font,"font_resource":string,"bold":boolean,"italic":boolean,"underline":boolean,
        "char_spacing":n,"color":string,"scale":n,"size":edit["size"]
    }});
    vec![
        entry(
            "text_edit",
            "Replace the text of a line or paragraph.",
            &["doc", "page"],
            edit,
        ),
        entry(
            "text_edit_layout",
            "Preview the geometry of edited text.",
            &["doc", "page", "paragraph"],
            base,
        ),
        entry(
            "text_replace",
            "Find and replace text across selected pages.",
            &["doc", "find", "replace"],
            json!({"doc":pos,"find":{"type":"string","minLength":1},"replace":string,"all":boolean,
                "case_sensitive":boolean,"whole_words":boolean,"pages":{"type":"array","minItems":1,"items":pos}}),
        ),
    ]
}

struct SourceRow {
    span: std::ops::RangeInclusive<usize>,
    font: Vec<u8>,
    text: String,
    size: f32,
    x: f32,
    y: f32,
}

fn source_rows(pdf: &Document, page: ObjectId) -> Result<(Content, Vec<SourceRow>), String> {
    let fonts = pdf.get_page_fonts(page).map_err(|e| e.to_string())?;
    let raw = pdf
        .get_page_content_with_limit(page, 16 * 1024 * 1024)
        .map_err(|e| e.to_string())?;
    let content = Content::decode(&raw).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    let mut start = None;
    for (index, op) in content.operations.iter().enumerate() {
        match op.operator.as_str() {
            "BT" => start = Some(index),
            "ET" => {
                if let Some(first) = start.take() {
                    let body = &content.operations[first + 1..index];
                    if let Some(row) = source_row(body, first..=index, &fonts) {
                        rows.push(row);
                    } else if body
                        .iter()
                        .any(|op| matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\""))
                    {
                        return Err(
                            "page contains text outside supported simple Courier rows".into()
                        );
                    }
                }
            }
            "cm" | "gs" | "Do" | "W" | "W*" => {
                return Err("page contains transformed, grouped or clipped content".into());
            }
            _ => {}
        }
    }
    rows.sort_by(|a, b| b.y.total_cmp(&a.y).then(a.x.total_cmp(&b.x)));
    Ok((content, rows))
}

fn source_row(
    operations: &[Operation],
    span: std::ops::RangeInclusive<usize>,
    fonts: &std::collections::BTreeMap<Vec<u8>, &Dictionary>,
) -> Option<SourceRow> {
    let [tf, position, show] = operations else {
        return None;
    };
    if tf.operator != "Tf" || show.operator != "Tj" {
        return None;
    }
    let font = tf.operands.first()?.as_name().ok()?;
    let size = tf.operands.get(1)?.as_float().ok()?;
    let face = fonts.get(font)?;
    if face.get(b"BaseFont").ok()?.as_name().ok()? != b"Courier"
        || face.has(b"ToUnicode")
        || face.has(b"Widths")
        || face
            .get(b"Encoding")
            .is_ok_and(|value| value.as_name().ok() != Some(b"WinAnsiEncoding"))
        || size <= 0.0
        || !size.is_finite()
    {
        return None;
    }
    let numbers = position
        .operands
        .iter()
        .map(Object::as_float)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let (x, y) = match (position.operator.as_str(), numbers.as_slice()) {
        ("Td", [x, y]) | ("Tm", [1.0, 0.0, 0.0, 1.0, x, y]) => (*x, *y),
        _ => return None,
    };
    let raw = show.operands.first()?.as_str().ok()?;
    let text = std::str::from_utf8(raw).ok()?;
    if !text.bytes().all(|byte| matches!(byte, 32..=126)) || !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(SourceRow {
        span,
        font: font.to_vec(),
        text: text.into(),
        size,
        x,
        y,
    })
}

fn source_rect(row: &SourceRow, height: f32) -> [f32; 4] {
    let baseline = height - row.y;
    [
        row.x,
        baseline - 0.9 * row.size,
        row.x + 0.6 * row.size * row.text.len() as f32,
        baseline + 0.25 * row.size,
    ]
}

struct Draft<'a> {
    rows: Vec<&'a str>,
    size: f32,
    spacing: f32,
    x: f32,
    y: f32,
    width: f32,
    alignment: &'a str,
}

fn draft_rows(text: &str, advance: f32, width: f32) -> Vec<&str> {
    let mut rows = Vec::new();
    for mut line in text.lines() {
        line = line.trim();
        while !line.is_empty() && line.len() as f32 * advance > width {
            let limit = (width / advance).floor().max(0.0) as usize;
            let wrapping_space = line
                .as_bytes()
                .iter()
                .enumerate()
                .skip(1)
                .take(limit)
                .filter(|(_, byte)| **byte == b' ')
                .map(|(index, _)| index)
                .next_back()
                .or_else(|| line.find(' '))
                .unwrap_or(line.len());
            rows.push(line[..wrapping_space].trim_end());
            line = line[wrapping_space..].trim_start();
        }
        if !line.is_empty() {
            rows.push(line);
        }
    }
    rows
}

fn draft_operations(row: &SourceRow, draft: &Draft<'_>) -> Vec<Operation> {
    if draft.rows.is_empty() {
        return Vec::new();
    }
    let mut operations = Vec::new();
    for (index, text) in draft.rows.iter().enumerate() {
        let leftover = (draft.width - 0.6 * draft.size * text.len() as f32).max(0.0);
        let offset = match draft.alignment {
            "right" => leftover,
            "center" => leftover / 2.0,
            _ => 0.0,
        };
        operations.extend([
            Operation::new("BT", vec![]),
            Operation::new(
                "Tf",
                vec![Object::Name(row.font.clone()), draft.size.into()],
            ),
            Operation::new(
                "Td",
                vec![
                    (draft.x + offset).into(),
                    (draft.y - index as f32 * draft.spacing).into(),
                ],
            ),
            Operation::new("Tj", vec![Object::string_literal(text.as_bytes())]),
            Operation::new("ET", vec![]),
        ]);
    }
    operations
}

fn edit_source(pdf: &Document, args: Value, preview: bool) -> Result<(Value, Change), String> {
    let page_number = args["page"]
        .as_u64()
        .and_then(|num| u32::try_from(num).ok())
        .ok_or("invalid page")?;
    let page = page_id(pdf, page_number)?;
    let [_, height] = dimensions(pdf, page)?;
    let (mut content, rows) = source_rows(pdf, page)?;
    let line = args["line"].as_u64();
    let paragraph = args["paragraph"].as_u64();
    if line.is_some() == paragraph.is_some() {
        return Err("select one line or paragraph".into());
    }
    if paragraph.is_some() && rows.len() > 1 {
        return Err("source paragraph grouping requires one editable row".into());
    }
    let index = line.or(paragraph).unwrap_or(0);
    let row = rows
        .get((index.saturating_sub(1)) as usize)
        .filter(|_| index > 0)
        .ok_or("no such text row")?;
    if [
        "font_resource",
        "ranges",
        "bold",
        "italic",
        "color",
        "underline",
        "char_spacing",
        "scale",
        "aligns",
        "paragraph_spacing",
    ]
    .iter()
    .any(|key| args.get(key).is_some())
        || args.get("font").is_some_and(|font| font != "courier")
        || args["align"] == "justify"
        || (line.is_some()
            && ["width", "size", "dx", "dy", "line_spacing", "align"]
                .iter()
                .any(|key| args.get(key).is_some()))
    {
        return Err("this source text edit supports single-style Courier size, width, alignment and position".into());
    }
    let text = args["text"].as_str().unwrap_or(&row.text);
    if text.len() > 256 * 1024
        || !text.bytes().all(|byte| matches!(byte, b'\n' | 32..=126))
        || (line.is_some() && text.contains('\n'))
    {
        return Err("this Courier edit supports printable ASCII and paragraph line breaks".into());
    }
    let original = source_rect(row, height);
    let number = |key: &str, fallback: f32| args[key].as_f64().map_or(fallback, |v| v as f32);
    let size = number("size", row.size);
    let width = number("width", original[2] - original[0]).max(0.01);
    let spacing = size * number("line_spacing", 1.2);
    let x = row.x + number("dx", 0.);
    let y = row.y + number("dy", 0.);
    if !(0.01..=500.0).contains(&size)
        || !(0.01..=100_000.0).contains(&width)
        || !(0.01..=10_000.0).contains(&spacing)
        || [x, y]
            .iter()
            .any(|coord| !coord.is_finite() || coord.abs() > 100_000.)
    {
        return Err("invalid text edit geometry".into());
    }
    let wrapped = if line.is_some() {
        vec![text]
    } else {
        draft_rows(text, size * 0.6, width)
    };
    let wrapped: Vec<_> = wrapped
        .into_iter()
        .filter(|row| !row.trim().is_empty())
        .collect();
    let draft = Draft {
        rows: wrapped,
        size,
        spacing,
        x,
        y,
        width,
        alignment: args["align"].as_str().unwrap_or("left"),
    };
    if preview {
        let draft_rect = (!draft.rows.is_empty()).then(|| {
            let width = draft.rows.iter().map(|s| s.len()).max().unwrap_or(0) as f32 * size * 0.6;
            [
                x,
                height - y - size * 0.9,
                x + width,
                height - y + size * 0.25 + (draft.rows.len() - 1) as f32 * spacing,
            ]
        });
        let overflow = draft_rect.is_some_and(|rect| {
            rect[0] < original[0] - 0.01
                || rect[1] < original[1] - 0.01
                || rect[2] > original[2] + 0.01
                || rect[3] > original[3] + 0.01
        });
        return Ok((
            json!({"page":page_number,"paragraph":index,"source_rect":original,"draft_rect":draft_rect,
            "overflow":overflow,"embedded_fonts":[]}),
            object_changes(pdf, pdf, "Edit text"),
        ));
    }
    let mut next = pdf.clone();
    content
        .operations
        .splice(row.span.clone(), draft_operations(row, &draft));
    set_source(&mut next, page, content)?;
    let result = if line.is_some() {
        if draft.rows.is_empty() {
            json!({})
        } else {
            json!({"line":{"font":"Courier","index":index,"text":text}})
        }
    } else {
        json!({"paragraph":{"font":"Courier","lines":draft.rows.len(),"text":text}})
    };
    Ok((result, object_changes(pdf, &next, "Edit text")))
}

fn set_source(pdf: &mut Document, page: ObjectId, content: Content) -> Result<(), String> {
    let raw = content.encode().map_err(|e| e.to_string())?;
    let stream = pdf.add_object(Stream::new(Dictionary::new(), raw));
    pdf.get_dictionary_mut(page)
        .map_err(|e| e.to_string())?
        .set("Contents", stream);
    Ok(())
}

fn replace_source(pdf: &Document, args: Value) -> Result<(Value, Change), String> {
    let pages = pdf.get_pages();
    let selected: BTreeSet<u32> = args
        .get("pages")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| pages.keys().copied().collect());
    if selected.is_empty() || selected.iter().any(|page| !pages.contains_key(page)) {
        return Err("invalid search pages".into());
    }
    let sensitive = args["case_sensitive"] == true;
    let whole = args["whole_words"] == true;
    let all = args["all"] != false;
    let find = args["find"].as_str().ok_or("missing search text")?;
    let replace = args["replace"].as_str().ok_or("missing replacement text")?;
    let needle = matching(find, sensitive).0.trim().to_owned();
    if needle.is_empty() || needle.len() > 256 * 1024 || replace.len() > 256 * 1024 {
        return Err("invalid search or replacement".into());
    }
    let mut output = pdf.clone();
    let mut changed = Vec::new();
    let mut replaced = 0usize;
    let mut skipped = std::collections::BTreeMap::<&str, usize>::new();
    let mut refusals = Vec::new();
    'pages: for number in selected {
        let page = pages[&number];
        let [width, _] = dimensions(pdf, page)?;
        let Ok((mut content, rows)) = source_rows(pdf, page) else {
            match pdf.extract_text_with_limit(&[number], 16 * 1024 * 1024) {
                Ok(body) => {
                    let count = matches_in(&body, &needle, sensitive, whole).len();
                    if count > 0 {
                        *skipped.entry("not_editable").or_default() += if all { count } else { 1 };
                    }
                    if count > 0 && !all {
                        break;
                    }
                }
                Err(error) => {
                    *skipped.entry("refused").or_default() += 1;
                    refusals.push(format!("page {number}: {error}"));
                }
            }
            continue;
        };
        let mut edits = Vec::new();
        let mut stopped = false;
        for row in &rows {
            let mut ranges = matches_in(&row.text, &needle, sensitive, whole);
            if ranges.is_empty() {
                continue;
            }
            if !all {
                ranges.truncate(1);
                stopped = true;
            }
            if !replace.bytes().all(|byte| matches!(byte, b'\n' | 32..=126)) {
                *skipped.entry("missing_glyphs").or_default() += ranges.len();
                if stopped {
                    break;
                }
                continue;
            }
            let mut text = row.text.clone();
            let candidate_count = ranges.len();
            for range in ranges.into_iter().rev() {
                text.replace_range(range, replace);
            }
            if text.len() > 256 * 1024 {
                return Err("rewritten text exceeds 256 KiB".into());
            }
            replaced += candidate_count;
            if text != row.text {
                let span = row.span.clone();
                let draft = Draft {
                    rows: draft_rows(&text, row.size * 0.6, width - row.x),
                    size: row.size,
                    spacing: row.size * 1.2,
                    x: row.x,
                    y: row.y,
                    width: width - row.x,
                    alignment: "left",
                };
                edits.push((span, draft_operations(row, &draft)));
            }
            if stopped {
                break;
            }
        }
        if !edits.is_empty() {
            edits.sort_by_key(|edit| std::cmp::Reverse(*edit.0.start()));
            for (span, operations) in edits {
                content.operations.splice(span, operations);
            }
            set_source(&mut output, page, content)?;
            changed.push(number);
        }
        if stopped {
            break 'pages;
        }
    }
    let mut result = json!({"pages":changed,"replaced":replaced,"changed":!changed.is_empty(),
        "skipped":skipped.values().sum::<usize>(),"skipped_by":skipped});
    if !refusals.is_empty() {
        result["refusals"] = json!(refusals);
    }
    Ok((
        result,
        object_changes(pdf, &output, if all { "Replace all" } else { "Edit text" }),
    ))
}

fn matching(text: &str, sensitive: bool) -> (String, Vec<std::ops::Range<usize>>) {
    let mut normalized = String::new();
    let mut source = Vec::<std::ops::Range<usize>>::new();
    for (index, ch) in text.char_indices() {
        let end = index + ch.len_utf8();
        if ch.is_whitespace() && normalized.ends_with(' ') {
            if let Some(last) = source.last_mut() {
                last.end = end;
            }
            continue;
        }
        let next = if ch.is_whitespace() {
            " ".into()
        } else if sensitive {
            ch.to_string()
        } else {
            ch.to_lowercase().collect::<String>()
        };
        source.extend(std::iter::repeat_n(index..end, next.len()));
        normalized.push_str(&next);
    }
    (normalized, source)
}

fn matches_in(
    text: &str,
    needle: &str,
    sensitive: bool,
    whole: bool,
) -> Vec<std::ops::Range<usize>> {
    let (normalized, source) = matching(text, sensitive);
    normalized
        .match_indices(needle)
        .filter_map(|(offset, chunk)| {
            let range = source[offset].start..source[offset + chunk.len() - 1].end;
            (!whole
                || (!text[..range.start].ends_with(char::is_alphanumeric)
                    && !text[range.end..].starts_with(char::is_alphanumeric)))
            .then_some(range)
        })
        .collect()
}
