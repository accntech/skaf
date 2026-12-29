use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_PAGES: usize = 10_000;
const IMAGE_MARKER: &[u8] = b"SkafStandaloneAddedImage";

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "page_delete",
        "page_move",
        "page_reverse",
        "page_insert_blank",
        "page_duplicate",
        "page_insert_file",
        "page_replace",
        "page_template_spawn",
        "page_template_set_hidden",
        "page_add_image",
        "page_enhance_scan",
        "page_enhance_camera",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let pages = json!({"type":"array","minItems":1,"items":id});
    [
        ("page_delete", "Remove selected pages.", Some("page.delete"), json!(["doc","pages"]), json!({"doc":id,"pages":pages})),
        ("page_move", "Move selected pages to a new position.", None, json!(["doc","pages","to"]), json!({"doc":id,"pages":pages,"to":id})),
        ("page_reverse", "Reverse the selected pages in their existing positions.", Some("page.reverse"), json!(["doc"]), json!({"doc":id,"pages":pages})),
        ("page_insert_blank", "Insert a blank page at a specified position.", Some("page.insert_blank"), json!(["doc","at"]), json!({"doc":id,"at":id,"width":{"type":"number"},"height":{"type":"number"}})),
        ("page_duplicate", "Create copies of the selected pages.", Some("page.duplicate"), json!(["doc","pages"]), json!({"doc":id,"pages":pages,"at":id})),
        ("page_insert_file", "Insert pages from a PDF file.", Some("page.insert"), json!(["doc","path","at"]), json!({"doc":id,"pages":pages,"at":id,"path":{"type":"string"}})),
        ("page_replace", "Replace selected pages with pages from a PDF file.", Some("page.replace"), json!(["doc","pages","path"]), json!({"doc":id,"pages":pages,"from_pages":pages,"path":{"type":"string"}})),
        ("page_extract", "Extract selected pages into a file or a new document.", Some("page.extract"), json!(["doc","pages"]), json!({"doc":id,"pages":pages,"out":{"type":"string"},"out_dir":{"type":"string"},"delete":{"type":"boolean"},"open":{"type":"boolean"},"separate":{"type":"boolean"}})),
        ("page_template_spawn", "Copy a template into the document's page order.", None, json!(["doc","name"]), json!({"doc":id,"name":{"type":"string"},"at":id,"rename":{"type":"boolean"}})),
        ("page_template_set_hidden", "Show or hide a named page template.", None, json!(["doc","name","hidden"]), json!({"doc":id,"name":{"type":"string"},"hidden":{"type":"boolean"}})),
        ("page_add_image", "Place a raster image on a page.", Some("edit.image"), json!(["doc","page","path"]), json!({"doc":id,"page":id,"path":{"type":"string"},"rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}}})),
        ("page_enhance_scan", "Clean raster scans on the selected pages.", Some("ocr.enhance"), json!(["doc"]), json!({"doc":id,"pages":pages,"level":{"type":"integer","minimum":0,"maximum":100},"despeckle":{"type":"boolean"},"edge_shadows":{"type":"boolean"}})),
        ("page_enhance_camera", "Rectify a page photograph and apply a color mode.", Some("ocr.enhance_camera"), json!(["doc","page"]), json!({"doc":id,"page":id,"level":{"type":"integer","minimum":0,"maximum":100},"mode":{"type":"string","enum":["original","colour","greyscale","bw"]},"corners":{"type":"array","minItems":8,"maxItems":8,"items":{"type":"number"}}})),
    ].into_iter().map(|(name, description, command, required, properties)| json!({
        "name":name,"description":description,"command":command,"read_only":false,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    #[serde(rename = "doc")]
    _doc: u32,
    pages: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OptionalSelection {
    #[serde(rename = "doc")]
    _doc: u32,
    pages: Option<Vec<usize>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    #[serde(rename = "doc")]
    _doc: u32,
    pages: Vec<usize>,
    to: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Blank {
    #[serde(rename = "doc")]
    _doc: u32,
    at: usize,
    width: Option<f32>,
    height: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Duplicate {
    #[serde(rename = "doc")]
    _doc: u32,
    pages: Vec<usize>,
    at: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InsertFile {
    #[serde(rename = "doc")]
    _doc: u32,
    path: PathBuf,
    at: usize,
    pages: Option<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    #[serde(rename = "doc")]
    _doc: u32,
    path: PathBuf,
    pages: Vec<usize>,
    from_pages: Option<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtractArguments {
    doc: u32,
    pages: Vec<u32>,
    out: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    open: Option<bool>,
    #[serde(default)]
    separate: bool,
    #[serde(default)]
    delete: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpawnTemplate {
    #[serde(rename = "doc")]
    _doc: u32,
    name: String,
    at: Option<usize>,
    #[serde(rename = "rename")]
    _rename: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HideTemplate {
    #[serde(rename = "doc")]
    _doc: u32,
    name: String,
    hidden: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddImage {
    #[serde(rename = "doc")]
    _doc: u32,
    page: usize,
    path: PathBuf,
    rect: Option<[f32; 4]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scan {
    #[serde(rename = "doc")]
    _doc: u32,
    pages: Option<Vec<usize>>,
    level: Option<u8>,
    despeckle: Option<bool>,
    edge_shadows: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum CameraMode {
    Original,
    #[default]
    Colour,
    Greyscale,
    Bw,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Camera {
    #[serde(rename = "doc")]
    _doc: u32,
    page: usize,
    level: Option<u8>,
    #[serde(default)]
    mode: CameraMode,
    corners: Option<[f32; 8]>,
}

pub(crate) struct Extract {
    pub(crate) docs: Vec<(Option<PathBuf>, Document)>,
    pub(crate) open: bool,
    pub(crate) delete: Option<Change>,
    pub(crate) name: String,
    pub(crate) separate: bool,
}

pub(crate) struct Change {
    label: String,
    objects: Vec<ObjectChange>,
    max_id: u32,
}

struct ObjectChange {
    id: ObjectId,
    before: Option<Object>,
    after: Option<Object>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for change in &self.objects {
            if let Some(object) = if forward {
                &change.after
            } else {
                &change.before
            } {
                pdf.objects.insert(change.id, object.clone());
            } else {
                pdf.objects.remove(&change.id);
            }
        }
        pdf.max_id = pdf.max_id.max(self.max_id);
        Ok(())
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Value, Change), String> {
    let mut order: Vec<_> = pdf.get_pages().into_values().collect();
    let count = order.len();
    if !(1..=MAX_PAGES).contains(&count) {
        return Err(format!("page edits need between 1 and {MAX_PAGES} pages"));
    }
    let root = pdf
        .catalog()
        .and_then(|catalog| catalog.get(b"Pages"))
        .and_then(Object::as_reference)
        .map_err(|error| error.to_string())?;
    let mut updates = BTreeMap::new();
    let mut max_id = pdf.max_id;
    let mut deleted = BTreeSet::new();
    let mut inserted_label = None;
    let mut extras = json!({});
    let label = match name {
        "page_delete" => {
            let selected = indices(&decode::<Selection>(args)?.pages, count)?;
            if selected.len() == count {
                return Err("Removing every page would leave an empty PDF".into());
            }
            for &index in selected.iter().rev() {
                deleted.insert(order.remove(index));
            }
            if selected.len() == 1 {
                "Delete page"
            } else {
                "Delete pages"
            }
        }
        "page_move" => {
            let args: Move = decode(args)?;
            let selected = indices(&args.pages, count)?;
            let at = position("to", args.to, count)?;
            let moved: Vec<_> = selected
                .iter()
                .rev()
                .map(|&index| order.remove(index))
                .collect();
            let at = at.min(order.len());
            order.splice(at..at, moved.into_iter().rev());
            if selected.len() == 1 {
                "Move page"
            } else {
                "Move pages"
            }
        }
        "page_reverse" => {
            let args: OptionalSelection = decode(args)?;
            if let Some(pages) = args.pages {
                let selected = indices(&pages, count)?;
                for (&left, &right) in selected
                    .iter()
                    .zip(selected.iter().rev())
                    .take(selected.len() / 2)
                {
                    order.swap(left, right);
                }
            } else {
                order.reverse();
            }
            "Reverse pages"
        }
        "page_insert_blank" => {
            let args: Blank = decode(args)?;
            let at = position("at", args.at, count)?;
            if count == MAX_PAGES {
                return Err("page limit exceeded".into());
            }
            let summary = crate::pdf::Summary { document: pdf };
            let [width, height] = summary
                .dimensions(order[at.saturating_sub(1)])
                .ok_or("cannot derive blank page size from the surrounding page")?;
            let [width, height] = [args.width.unwrap_or(width), args.height.unwrap_or(height)];
            if !(3.0..=14_400.0).contains(&width) || !(3.0..=14_400.0).contains(&height) {
                return Err("invalid page size".into());
            }
            let id = allocate(&mut max_id)?;
            updates.insert(
                id,
                Some(Object::Dictionary(dictionary! {
                    "Type" => "Page", "Parent" => root, "Rotate" => 0,
                    "MediaBox" => vec![0.into(), 0.into(), width.into(), height.into()],
                    "CropBox" => vec![0.into(), 0.into(), width.into(), height.into()],
                    "Resources" => Dictionary::new(),
                })),
            );
            order.insert(at, id);
            "Insert blank page"
        }
        "page_duplicate" => {
            let args: Duplicate = decode(args)?;
            let selected = indices(&args.pages, count)?;
            let at = match args.at {
                Some(at) => position("at", at, count)?,
                None => selected.last().copied().ok_or("select at least one page")? + 1,
            };
            if selected.len() > MAX_PAGES - count {
                return Err("page limit exceeded".into());
            }
            let mut duplicates = Vec::new();
            for index in selected {
                duplicates.push(copy_page(
                    pdf,
                    order[index],
                    root,
                    &mut max_id,
                    &mut updates,
                )?);
            }
            order.splice(at..at, duplicates);
            "Duplicate pages"
        }
        "page_insert_file" => {
            let args: InsertFile = decode(args)?;
            let at = position("at", args.at, count)?;
            let source = load_source(&read, &args.path)?;
            let selection = args
                .pages
                .unwrap_or_else(|| source.get_pages().into_keys().collect());
            if selection.is_empty() || selection.len() > MAX_PAGES - count {
                return Err("page limit exceeded or empty source selection".into());
            }
            let inserted = import(&source, &selection, root, &mut max_id, &mut updates)?;
            order.splice(at..at, inserted);
            let name = args
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("PDF");
            inserted_label = Some(format!("Insert pages from {name}"));
            ""
        }
        "page_replace" => {
            let args: Replace = decode(args)?;
            let selected = indices(&args.pages, count)?;
            let source = load_source(&read, &args.path)?;
            let from = args.from_pages.unwrap_or_else(|| {
                source
                    .get_pages()
                    .into_keys()
                    .take(selected.len())
                    .collect()
            });
            if from.len() != selected.len() {
                return Err(format!(
                    "received {} source pages for {} replacement slots",
                    from.len(),
                    selected.len()
                ));
            }
            let replacements = import(&source, &from, root, &mut max_id, &mut updates)?;
            for (index, replacement) in selected.into_iter().zip(replacements) {
                deleted.insert(std::mem::replace(&mut order[index], replacement));
            }
            "Replace pages"
        }
        "page_template_spawn" => {
            let args: SpawnTemplate = decode(args)?;
            if count == MAX_PAGES {
                return Err("page limit exceeded".into());
            }
            let at = args
                .at
                .map(|at| position("at", at, count))
                .transpose()?
                .unwrap_or(count);
            let templates = Templates::read(pdf)?;
            let id = templates.find(&args.name)?.2;
            let copy = copy_page(pdf, id, root, &mut max_id, &mut updates)?;
            order.insert(at, copy);
            inserted_label = Some(format!("Add a page from template {}", args.name));
            ""
        }
        "page_template_set_hidden" => {
            let args: HideTemplate = decode(args)?;
            let templates = Templates::read(pdf)?;
            templates.set_hidden(pdf, &args.name, args.hidden, &mut updates)?;
            let id = templates.find(&args.name)?.2;
            if args.hidden && order.contains(&id) {
                if count == 1 {
                    return Err("Removing every page would leave an empty PDF".into());
                }
                order.retain(|page| *page != id);
            } else if !args.hidden && !order.contains(&id) {
                if count == MAX_PAGES {
                    return Err("page limit exceeded".into());
                }
                order.push(id);
            }
            inserted_label = Some(format!(
                "{} template {}",
                if args.hidden { "Hide" } else { "Show" },
                args.name
            ));
            ""
        }
        "page_add_image" => {
            let args: AddImage = decode(args)?;
            let index = args
                .page
                .checked_sub(1)
                .filter(|&index| index < count)
                .ok_or_else(|| format!("page {} does not exist", args.page))?;
            extras = place_image(
                pdf,
                order[index],
                root,
                args,
                &read,
                &mut max_id,
                &mut updates,
            )?;
            "Add image"
        }
        "page_enhance_scan" => {
            let args = decode(args)?;
            extras = enhance_scan(pdf, &order, args, &mut max_id, &mut updates)?;
            "Enhance scanned file"
        }
        "page_enhance_camera" => {
            let args: Camera = decode(args)?;
            let index = args
                .page
                .checked_sub(1)
                .filter(|&index| index < count)
                .ok_or_else(|| format!("page {} does not exist", args.page))?;
            extras = enhance_camera(pdf, order[index], args, &mut max_id, &mut updates)?;
            "Enhance camera image"
        }
        _ => return Err(format!("unknown tool {name:?}")),
    };

    // Retain the catalog and page object IDs. Materialize inherited entries
    // before flattening the page tree so reordering nested trees is lossless.
    if !matches!(
        name,
        "page_add_image" | "page_enhance_scan" | "page_enhance_camera"
    ) {
        let mut root_dictionary = pdf
            .get_dictionary(root)
            .map_err(|error| error.to_string())?
            .clone();
        root_dictionary.set(
            "Kids",
            order
                .iter()
                .copied()
                .map(Object::Reference)
                .collect::<Vec<_>>(),
        );
        root_dictionary.set("Count", order.len() as i64);
        updates.insert(root, Some(Object::Dictionary(root_dictionary)));
        for id in order {
            if updates.contains_key(&id) {
                continue;
            }
            let new = reparent(pdf, id, root)?;
            updates.insert(id, Some(Object::Dictionary(new)));
        }
    }
    for &id in &deleted {
        let dictionary = pdf.get_dictionary(id).map_err(|error| error.to_string())?;
        if dictionary.has(b"StructParents")
            || pdf
                .get_page_annotations(id)
                .map_err(|error| error.to_string())?
                .iter()
                .any(|annotation| {
                    annotation
                        .get(b"Subtype")
                        .and_then(Object::as_name)
                        .is_ok_and(|subtype| subtype == b"Widget")
                })
        {
            return Err(
                "deleting pages with form fields or tagged structure is not supported".into(),
            );
        }
        updates.insert(id, None);
    }
    let result = Change {
        label: inserted_label.unwrap_or_else(|| label.into()),
        max_id,
        objects: updates
            .into_iter()
            .filter_map(|(id, after)| {
                let before = pdf.objects.get(&id).cloned();
                (before != after).then_some(ObjectChange { id, before, after })
            })
            .collect(),
    };
    if !deleted.is_empty() {
        let mut validation = pdf.clone();
        result.apply(&mut validation, true)?;
        let reachable: BTreeSet<_> = validation.traverse_objects(|_| {}).into_iter().collect();
        if !deleted.is_disjoint(&reachable) {
            return Err("a selected page is referenced elsewhere in the document".into());
        }
    }
    result.apply(pdf, true)?;
    Ok((extras, result))
}

pub(crate) fn added_item_index(pdf: &Document, object: &Object) -> Option<u32> {
    let stream = pdf.dereference(object).ok()?.1.as_stream().ok()?;
    let number = stream
        .dict
        .get(IMAGE_MARKER)
        .or_else(|_| stream.dict.get(b"SkafStandaloneAddedText"))
        .ok()?
        .as_i64()
        .ok()?;
    u32::try_from(number).ok().filter(|index| *index > 0)
}

struct RasterPage {
    page: ObjectId,
    name: Vec<u8>,
    size: [f32; 2],
    rgb: image::RgbImage,
    resources: Dictionary,
    xobjects: Dictionary,
}

pub(crate) fn is_full_scan(pdf: &Document, page: ObjectId) -> Result<bool, String> {
    Ok(full_raster(pdf, page)?.is_some())
}

fn full_raster(pdf: &Document, page: ObjectId) -> Result<Option<RasterPage>, String> {
    const MAX_PIXELS: u64 = 12_000_000;
    let mut operators = Content {
        operations: Vec::new(),
    };
    let mut length = 0;
    for id in pdf.get_page_contents(page) {
        let stream = pdf
            .get_object(id)
            .and_then(Object::as_stream)
            .map_err(|error| error.to_string())?;
        let decoded = stream
            .get_plain_content_with_limit(128 * 1024 - length)
            .map_err(|error| error.to_string())?;
        length += decoded.len();
        if length > 128 * 1024 {
            return Err("page raster drawing exceeds the inspection limit".into());
        }
        let page_content = Content::decode(&decoded).map_err(|error| error.to_string())?;
        operators.operations.extend(page_content.operations);
    }
    let name = match operators.operations.as_slice() {
        [push, transform, draw, pop]
            if push.operator == "q"
                && pop.operator == "Q"
                && transform.operator == "cm"
                && draw.operator == "Do" =>
        {
            let [name] = draw.operands.as_slice() else {
                return Ok(None);
            };
            let name = name.as_name().map_err(|error| error.to_string())?.to_vec();
            let [width, shear_x, shear_y, height, left, bottom] = transform.operands.as_slice()
            else {
                return Ok(None);
            };
            let inspect = crate::pdf::Summary { document: pdf };
            let [page_w, page_h] = inspect.dimensions(page).ok_or("invalid raster page size")?;
            let Some(media) = inspect
                .inherited(page, b"MediaBox")
                .and_then(|value| value.as_array().ok())
            else {
                return Ok(None);
            };
            let equal = |value: &Object, expected: f32| {
                value
                    .as_float()
                    .is_ok_and(|actual| (actual - expected).abs() < 0.01)
            };
            let [x0, y0, x1, y1] = media.as_slice() else {
                return Ok(None);
            };
            if !equal(x0, 0.0)
                || !equal(y0, 0.0)
                || !equal(x1, page_w)
                || !equal(y1, page_h)
                || !equal(width, page_w)
                || !equal(height, page_h)
                || [shear_x, shear_y, left, bottom]
                    .iter()
                    .any(|value| !equal(value, 0.0))
                || inspect.inherited(page, b"Rotate").is_some_and(|value| {
                    value.as_i64().ok().map(|angle| angle.rem_euclid(360)) != Some(0)
                })
                || inspect
                    .inherited(page, b"CropBox")
                    .is_some_and(|value| value.as_array().ok() != Some(media))
            {
                return Ok(None);
            }
            (name, [page_w, page_h])
        }
        _ => return Ok(None),
    };
    let (name, size) = name;
    let inspect = crate::pdf::Summary { document: pdf };
    let resources = inspect
        .inherited(page, b"Resources")
        .and_then(|value| value.as_dict().ok())
        .ok_or("missing raster page resources")?
        .clone();
    let xobjects = resources
        .get_deref(b"XObject", pdf)
        .and_then(Object::as_dict)
        .map_err(|error| error.to_string())?
        .clone();
    let source = xobjects
        .get_deref(&name, pdf)
        .and_then(Object::as_stream)
        .map_err(|error| error.to_string())?;
    let dictionary = &source.dict;
    if dictionary.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image")
        || dictionary
            .get(b"BitsPerComponent")
            .and_then(Object::as_i64)
            .ok()
            != Some(8)
        || [b"SMask".as_slice(), b"Mask", b"Decode", b"ImageMask"]
            .iter()
            .any(|key| dictionary.has(key))
    {
        return Err("raster enhancement requires an opaque 8-bit grayscale or RGB source".into());
    }
    let side = |key: &[u8]| {
        dictionary
            .get(key)
            .and_then(Object::as_i64)
            .ok()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| value > 0)
            .ok_or_else(|| String::from("invalid raster dimensions"))
    };
    let (width, height) = (side(b"Width")?, side(b"Height")?);
    let count = u64::from(width) * u64::from(height);
    if count > MAX_PIXELS {
        return Err("page raster exceeds the enhancement pixel limit".into());
    }
    let channels = match dictionary.get(b"ColorSpace").and_then(Object::as_name).ok() {
        Some(b"DeviceRGB") => 3,
        Some(b"DeviceGray") => 1,
        _ => return Err("unsupported raster color space".into()),
    };
    let bytes = source
        .get_plain_content_with_limit((count * channels) as usize)
        .map_err(|error| error.to_string())?;
    if bytes.len() != (count * channels) as usize {
        return Err("raster image length does not match its declared dimensions".into());
    }
    let rgb = if channels == 3 {
        image::RgbImage::from_raw(width, height, bytes).ok_or("invalid RGB raster")?
    } else {
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([bytes[(y * width + x) as usize]; 3])
        })
    };
    Ok(Some(RasterPage {
        page,
        name,
        size,
        rgb,
        resources,
        xobjects,
    }))
}

fn enhance_scan(
    pdf: &Document,
    order: &[ObjectId],
    args: Scan,
    max_id: &mut u32,
    updates: &mut BTreeMap<ObjectId, Option<Object>>,
) -> Result<Value, String> {
    let level = args.level.unwrap_or(50);
    if level > 100 {
        return Err("invalid scan enhancement level".into());
    }
    let selected = args
        .pages
        .map(|pages| indices(&pages, order.len()))
        .transpose()?
        .unwrap_or_else(|| (0..order.len()).collect());
    let mut not_scanned = Vec::new();
    let mut pages_cleaned = Vec::new();
    let mut skipped = Vec::new();
    let mut pixels = 0u64;
    for index in selected {
        match full_raster(pdf, order[index]) {
            Ok(None) => not_scanned.push(index + 1),
            Err(reason) => skipped.push(json!({"pages":[index+1],"reason":reason})),
            Ok(Some(mut raster)) => {
                pixels += u64::from(raster.rgb.width()) * u64::from(raster.rgb.height());
                if pixels > 48_000_000 {
                    return Err("selected images exceed the scan enhancement pixel budget".into());
                }
                let original = raster.rgb.clone();
                clean(
                    &mut raster.rgb,
                    level,
                    args.despeckle.unwrap_or(false),
                    args.edge_shadows.unwrap_or(false),
                );
                if raster.rgb == original {
                    skipped.push(
                        json!({"name":String::from_utf8_lossy(&raster.name),"pages":[index+1],
                        "reason":"The selected scan adjustments leave the image unchanged"}),
                    );
                } else {
                    publish_raster(pdf, raster, None, max_id, updates)?;
                    pages_cleaned.push(index + 1);
                }
            }
        }
    }
    Ok(
        json!({"images":pages_cleaned.len(),"pages_cleaned":pages_cleaned,"not_scanned":not_scanned,"skipped":skipped}),
    )
}

fn enhance_camera(
    pdf: &Document,
    page: ObjectId,
    args: Camera,
    max_id: &mut u32,
    updates: &mut BTreeMap<ObjectId, Option<Object>>,
) -> Result<Value, String> {
    let corners = args.corners.ok_or(
        "automatic camera edge detection is unavailable: pass `corners` [x1, y1, x2, y2, x3, y3, x4, y4]",
    )?;
    let [
        left,
        top,
        right,
        top_right,
        right_bottom,
        bottom,
        left_bottom,
        bottom_left,
    ] = corners;
    let level = args.level.unwrap_or(50);
    if level > 100
        || [
            (top, top_right),
            (right, right_bottom),
            (left, left_bottom),
            (bottom, bottom_left),
        ]
        .iter()
        .any(|(a, b)| !(a - b).abs().is_finite() || (a - b).abs() > 0.01)
    {
        return Err(
            "camera enhancement currently requires an axis-aligned rectangular corner selection"
                .into(),
        );
    }
    let mut raster = full_raster(pdf, page)?
        .ok_or("camera enhancement requires a single image covering the page")?;
    if left < 0.0
        || top < 0.0
        || right > raster.size[0]
        || bottom > raster.size[1]
        || !(left < right && top < bottom)
    {
        return Err("camera corners are outside the page or enclose no image".into());
    }
    let dimensions = [right - left, bottom - top];
    let x = |value: f32| (value * raster.rgb.width() as f32 / raster.size[0]).round() as u32;
    let y = |value: f32| (value * raster.rgb.height() as f32 / raster.size[1]).round() as u32;
    let (x0, y0, x1, y1) = (x(left), y(top), x(right), y(bottom));
    if x0 >= x1 || y0 >= y1 {
        return Err("camera selection encloses no raster pixels".into());
    }
    raster.rgb = image::imageops::crop_imm(&raster.rgb, x0, y0, x1 - x0, y1 - y0).to_image();
    match args.mode {
        CameraMode::Original => {}
        CameraMode::Colour => clean(&mut raster.rgb, level, false, false),
        CameraMode::Greyscale | CameraMode::Bw => {
            for pixel in raster.rgb.pixels_mut() {
                let [r, g, b] = pixel.0;
                let grey = (u16::from(r) * 77 + u16::from(g) * 150 + u16::from(b) * 29) >> 8;
                let channel = if matches!(args.mode, CameraMode::Bw) {
                    if grey >= 128 + u16::from(level) / 2 {
                        255
                    } else {
                        0
                    }
                } else {
                    grey as u8
                };
                *pixel = image::Rgb([channel; 3]);
            }
        }
    }
    publish_raster(pdf, raster, Some(dimensions), max_id, updates)?;
    Ok(json!({"corners":corners,"detected":false}))
}

fn clean(image: &mut image::RgbImage, level: u8, despeckle: bool, edge_shadows: bool) {
    if level == 0 && !despeckle && !edge_shadows {
        return;
    }
    let (width, height) = image.dimensions();
    // Lift midtone paper toward white while anchoring dark text and the white point.
    let level = f32::from(level) / 100.0;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let edge = x.min(width - 1 - x).min(y.min(height - 1 - y));
        let lift = level
            * if edge_shadows && edge < width.min(height) / 12 {
                0.9
            } else {
                0.65
            };
        for channel in &mut pixel.0 {
            let value = f32::from(*channel) / 255.0;
            *channel = ((value + lift * value * value * (1.0 - value)) * 255.0).round() as u8;
        }
    }
    if despeckle && width >= 3 && height >= 3 {
        let source = image.clone();
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let current = source.get_pixel(x, y);
                let neighbours = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
                if current.0.iter().all(|&value| value < 70)
                    && neighbours
                        .iter()
                        .all(|&(x, y)| source.get_pixel(x, y).0.iter().all(|&value| value > 210))
                {
                    *image.get_pixel_mut(x, y) = image::Rgb([255; 3]);
                }
            }
        }
    }
}

fn publish_raster(
    pdf: &Document,
    mut raster: RasterPage,
    crop: Option<[f32; 2]>,
    max_id: &mut u32,
    updates: &mut BTreeMap<ObjectId, Option<Object>>,
) -> Result<(), String> {
    let mut page = pdf
        .get_dictionary(raster.page)
        .map_err(|error| error.to_string())?
        .clone();
    let (width, height) = raster.rgb.dimensions();
    let image_id = allocate(max_id)?;
    let mut stream = Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8,
            "Width"=>i64::from(width),"Height"=>i64::from(height),
        },
        raster.rgb.into_raw(),
    );
    stream.compress().map_err(|error| error.to_string())?;
    raster.xobjects.set(raster.name.as_slice(), image_id);
    raster.resources.set("XObject", raster.xobjects);
    page.set("Resources", raster.resources);
    updates.insert(image_id, Some(Object::Stream(stream)));
    if let Some([width, height]) = crop {
        let drawing = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![
                        width.into(),
                        0.into(),
                        0.into(),
                        height.into(),
                        0.into(),
                        0.into(),
                    ],
                ),
                Operation::new("Do", vec![Object::Name(raster.name)]),
                Operation::new("Q", vec![]),
            ],
        }
        .encode()
        .map_err(|error| error.to_string())?;
        let content = allocate(max_id)?;
        updates.insert(
            content,
            Some(Object::Stream(Stream::new(Dictionary::new(), drawing))),
        );
        page.set("Contents", content);
        for name in ["MediaBox", "CropBox", "BleedBox", "TrimBox", "ArtBox"] {
            page.set(name, vec![0.into(), 0.into(), width.into(), height.into()]);
        }
    }
    updates.insert(raster.page, Some(Object::Dictionary(page)));
    Ok(())
}

fn place_image(
    pdf: &Document,
    page: ObjectId,
    root: ObjectId,
    args: AddImage,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
    max_id: &mut u32,
    updates: &mut BTreeMap<ObjectId, Option<Object>>,
) -> Result<Value, String> {
    let inspect = crate::pdf::Summary { document: pdf };
    let media = inspect
        .inherited(page, b"MediaBox")
        .and_then(|value| value.as_array().ok())
        .ok_or("page_add_image: invalid media box")?;
    let coordinates = media
        .iter()
        .map(Object::as_float)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let [0.0, 0.0, width, height] = *coordinates.as_slice() else {
        return Err("page_add_image requires an unshifted page".into());
    };
    if width <= 0.0
        || height <= 0.0
        || inspect
            .inherited(page, b"Rotate")
            .is_some_and(|value| value.as_i64().ok().map(|n| n.rem_euclid(360)) != Some(0))
        || inspect
            .inherited(page, b"UserUnit")
            .is_some_and(|value| value.as_float().ok() != Some(1.0))
        || inspect
            .inherited(page, b"CropBox")
            .is_some_and(|value| value.as_array().ok() != Some(media))
    {
        return Err("page_add_image requires an unrotated, uncropped page".into());
    }
    let source = crate::automation::document::create::make(
        json!({"from":"images","paths":[args.path],"page_size":[14400,14400],"page_turn":false}),
        read,
    )?
    .0;
    let mut scratch = Document::new();
    scratch.max_id = *max_id;
    let imported = crate::pdf::assembly::transfer_pages(&mut scratch, &source, &[1], root)?[0];
    let mut disposable = scratch.get_page_contents(imported);
    let picture = {
        let imported_page = scratch
            .get_dictionary(imported)
            .map_err(|e| e.to_string())?;
        let resource = imported_page
            .get_deref(b"Resources", &scratch)
            .and_then(Object::as_dict)
            .map_err(|e| e.to_string())?;
        let objects = resource
            .get_deref(b"XObject", &scratch)
            .and_then(Object::as_dict)
            .map_err(|e| e.to_string())?;
        objects
            .get(b"Im1")
            .and_then(Object::as_reference)
            .map_err(|e| e.to_string())?
    };
    let image = scratch
        .get_object(picture)
        .and_then(Object::as_stream)
        .map_err(|e| e.to_string())?;
    let natural = (
        image
            .dict
            .get(b"Width")
            .and_then(Object::as_float)
            .map_err(|e| e.to_string())?,
        image
            .dict
            .get(b"Height")
            .and_then(Object::as_float)
            .map_err(|e| e.to_string())?,
    );
    let rect = args
        .rect
        .map(|[left, top, right, bottom]| {
            [
                left.min(right),
                top.min(bottom),
                left.max(right),
                top.max(bottom),
            ]
        })
        .unwrap_or_else(|| {
            let scale = (width / natural.0).min(height / natural.1).min(1.0);
            let (w, h) = (natural.0 * scale, natural.1 * scale);
            [
                (width - w) / 2.0,
                (height - h) / 2.0,
                (width + w) / 2.0,
                (height + h) / 2.0,
            ]
        });
    if rect
        .iter()
        .any(|value| !value.is_finite() || value.abs() > 100_000.0)
        || rect[0] >= rect[2]
        || rect[1] >= rect[3]
    {
        return Err("page_add_image: invalid rectangle".into());
    }
    let original = pdf.get_dictionary(page).map_err(|e| e.to_string())?;
    let mut resources = match inspect.inherited(page, b"Resources") {
        Some(value) => value.as_dict().map_err(|e| e.to_string())?.clone(),
        None => Dictionary::new(),
    };
    let mut xobjects = match resources.get_deref(b"XObject", pdf) {
        Ok(value) => value.as_dict().map_err(|e| e.to_string())?.clone(),
        Err(lopdf::Error::DictKey(_)) => Dictionary::new(),
        Err(error) => return Err(error.to_string()),
    };
    let identifier = (1..=20_000)
        .map(|n| format!("SkafStandaloneImage{n}"))
        .find(|value| !xobjects.has(value.as_bytes()))
        .ok_or("image resource limit exceeded")?;
    xobjects.set(identifier.as_bytes(), picture);
    resources.set("XObject", xobjects);
    let mut streams = match original.get(b"Contents").ok() {
        None | Some(Object::Null) => Vec::new(),
        Some(value) => match pdf.dereference(value).map_err(|e| e.to_string())?.1 {
            Object::Array(values) if values.iter().all(|value| value.as_reference().is_ok()) => {
                values.clone()
            }
            Object::Stream(_) if value.as_reference().is_ok() => vec![value.clone()],
            _ => return Err("unsupported page content representation".into()),
        },
    };
    let index = streams
        .iter()
        .filter_map(|stream| added_item_index(pdf, stream))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("too many added objects")?;
    let drawing = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new(
                "cm",
                vec![
                    (rect[2] - rect[0]).into(),
                    0.into(),
                    0.into(),
                    (rect[3] - rect[1]).into(),
                    rect[0].into(),
                    (height - rect[3]).into(),
                ],
            ),
            Operation::new("Do", vec![Object::Name(identifier.as_bytes().to_vec())]),
            Operation::new("Q", vec![]),
        ],
    }
    .encode()
    .map_err(|e| e.to_string())?;
    disposable.push(imported);
    for object in disposable {
        scratch.objects.remove(&object);
    }
    *max_id = scratch.max_id;
    if !streams.is_empty() {
        let first = allocate(max_id)?;
        let last = allocate(max_id)?;
        updates.insert(
            first,
            Some(Object::Stream(Stream::new(
                Dictionary::new(),
                b"q\n".to_vec(),
            ))),
        );
        updates.insert(
            last,
            Some(Object::Stream(Stream::new(
                Dictionary::new(),
                b"Q\n".to_vec(),
            ))),
        );
        streams.insert(0, Object::Reference(first));
        streams.push(Object::Reference(last));
    }
    let drawing_id = allocate(max_id)?;
    updates.insert(
        drawing_id,
        Some(Object::Stream(Stream::new(
            dictionary! {
                IMAGE_MARKER => i64::from(index),
                "SkafStandaloneAddedStyle" => Object::string_literal(
                    json!({"type":"image","rect":rect,"rotate":0,"flip_h":false,"flip_v":false,
                        "crop":[0,0,0,0],"resource":identifier}).to_string(),
                ),
            },
            drawing,
        ))),
    );
    streams.push(Object::Reference(drawing_id));
    updates.extend(
        scratch
            .objects
            .into_iter()
            .map(|(id, object)| (id, Some(object))),
    );
    let mut replacement = original.clone();
    replacement.set("Contents", streams);
    replacement.set("Resources", resources);
    updates.insert(page, Some(Object::Dictionary(replacement)));
    Ok(json!({"index":index,"rect":rect}))
}

pub(crate) fn extract_selection(
    pdf: &Document,
    args: Value,
    display_name: &str,
) -> Result<Extract, String> {
    let args: ExtractArguments = decode(args)?;
    if args.pages.is_empty() || args.pages.len() > MAX_PAGES {
        return Err("invalid page selection".into());
    }
    let open = !args.separate && args.open.unwrap_or(args.out.is_none());
    let docs = if args.separate {
        let directory = args.out_dir.ok_or("separate files need out_dir")?;
        let stem = Path::new(display_name)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("document");
        args.pages
            .iter()
            .map(|&number| {
                let file = directory.join(format!("{stem}-page{number}.pdf"));
                Ok((
                    Some(file),
                    crate::pdf::assembly::extract_pages(pdf, &[number])?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?
    } else {
        vec![(
            args.out,
            crate::pdf::assembly::extract_pages(pdf, &args.pages)?,
        )]
    };
    let delete = if args.delete {
        let (_, change) = change(
            "page_delete",
            &mut pdf.clone(),
            json!({"doc":args.doc,"pages":args.pages}),
            |_| Err(String::from("unsupported input")),
        )?;
        Some(change)
    } else {
        None
    };
    Ok(Extract {
        docs,
        open,
        delete,
        name: format!("{display_name} (extract)"),
        separate: args.separate,
    })
}

fn load_source(
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
    path: &Path,
) -> Result<Document, String> {
    crate::pdf::parse_unencrypted(&read(path)?, &path.display().to_string())
}

fn import(
    source: &Document,
    selection: &[u32],
    root: ObjectId,
    max_id: &mut u32,
    updates: &mut BTreeMap<ObjectId, Option<Object>>,
) -> Result<Vec<ObjectId>, String> {
    let mut scratch = Document::new();
    scratch.max_id = *max_id;
    let ids = crate::pdf::assembly::transfer_pages(&mut scratch, source, selection, root)?;
    *max_id = scratch.max_id;
    updates.extend(
        scratch
            .objects
            .into_iter()
            .map(|(id, object)| (id, Some(object))),
    );
    Ok(ids)
}

struct Templates {
    catalog: ObjectId,
    names: Dictionary,
    visible: BTreeMap<Vec<u8>, (Object, ObjectId)>,
    hidden: BTreeMap<Vec<u8>, (Object, ObjectId)>,
}

impl Templates {
    fn read(pdf: &Document) -> Result<Self, String> {
        let catalog = pdf
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .map_err(|e| e.to_string())?;
        let dictionary = pdf.get_dictionary(catalog).map_err(|e| e.to_string())?;
        let names = match dictionary.get_deref(b"Names", pdf) {
            Ok(Object::Dictionary(names)) => names.clone(),
            _ => return Err("the document has no page templates".into()),
        };
        let visible = Self::tree(pdf, &names, b"Pages")?;
        let hidden = Self::tree(pdf, &names, b"Templates")?;
        Ok(Self {
            catalog,
            names,
            visible,
            hidden,
        })
    }

    fn tree(
        pdf: &Document,
        names: &Dictionary,
        key: &[u8],
    ) -> Result<BTreeMap<Vec<u8>, (Object, ObjectId)>, String> {
        let mut entries = BTreeMap::new();
        let Ok(first) = names.get(key) else {
            return Ok(entries);
        };
        let mut pending = vec![first];
        let mut seen = BTreeSet::new();
        let mut nodes = 0;
        while let Some(node) = pending.pop() {
            nodes += 1;
            if nodes > MAX_PAGES || entries.len() > MAX_PAGES {
                return Err("template name tree exceeds the supported size".into());
            }
            if let Ok(reference) = node.as_reference()
                && !seen.insert(reference)
            {
                return Err("cyclic template name tree".into());
            }
            let node = pdf
                .dereference(node)
                .and_then(|(_, value)| value.as_dict())
                .map_err(|e| e.to_string())?;
            if let Ok(pair_values) = node.get_deref(b"Names", pdf) {
                let pairs = pair_values.as_array().map_err(|e| e.to_string())?;
                let (pairs, remainder) = pairs.as_chunks::<2>();
                if !remainder.is_empty() {
                    return Err("invalid template name tree pairs".into());
                }
                for [name, page] in pairs {
                    let bytes = name.as_str().map_err(|e| e.to_string())?.to_vec();
                    let page = page.as_reference().map_err(|e| e.to_string())?;
                    if entries.insert(bytes, (name.clone(), page)).is_some() {
                        return Err("duplicate template name".into());
                    }
                }
            }
            if let Ok(kids) = node.get_deref(b"Kids", pdf) {
                pending.extend(kids.as_array().map_err(|e| e.to_string())?);
            }
        }
        Ok(entries)
    }

    fn find(&self, name: &str) -> Result<(bool, Vec<u8>, ObjectId), String> {
        for (hidden, entries) in [(true, &self.hidden), (false, &self.visible)] {
            for (key, (value, id)) in entries {
                if lopdf::decode_text_string(value).is_ok_and(|title| title == name) {
                    return Ok((hidden, key.clone(), *id));
                }
            }
        }
        Err(format!("unknown page template {name:?}"))
    }

    fn set_hidden(
        &self,
        pdf: &Document,
        name: &str,
        hidden: bool,
        updates: &mut BTreeMap<ObjectId, Option<Object>>,
    ) -> Result<(), String> {
        let (was_hidden, key, _) = self.find(name)?;
        if was_hidden == hidden {
            return Ok(());
        }
        let mut visible = self.visible.clone();
        let mut concealed = self.hidden.clone();
        let (source, destination) = if hidden {
            (&mut visible, &mut concealed)
        } else {
            (&mut concealed, &mut visible)
        };
        let value = source.remove(&key).ok_or("missing named template")?;
        if destination.insert(key, value).is_some() {
            return Err("duplicate template name across visible and hidden groups".into());
        }
        let mut names = self.names.clone();
        for (key, entries) in [("Pages", visible), ("Templates", concealed)] {
            if entries.is_empty() {
                names.remove(key.as_bytes());
            } else {
                let names_array: Vec<_> = entries
                    .into_values()
                    .flat_map(|(name, id)| [name, Object::Reference(id)])
                    .collect();
                names.set(key, dictionary! { "Names" => names_array });
            }
        }
        let mut catalog = pdf
            .get_dictionary(self.catalog)
            .map_err(|e| e.to_string())?
            .clone();
        catalog.set("Names", names);
        updates.insert(self.catalog, Some(Object::Dictionary(catalog)));
        Ok(())
    }
}

fn copy_page(
    pdf: &Document,
    page: ObjectId,
    root: ObjectId,
    max_id: &mut u32,
    updates: &mut BTreeMap<ObjectId, Option<Object>>,
) -> Result<ObjectId, String> {
    let mut copy = reparent(pdf, page, root)?;
    if copy.has(b"StructParents") || copy.has(b"Annots") {
        return Err(
            "copying pages with annotations, form fields, or tagged structure is not supported"
                .into(),
        );
    }
    if let Ok(contents) = copy.get(b"Contents") {
        if let Object::Array(parts) = pdf
            .dereference(contents)
            .map_err(|error| error.to_string())?
            .1
            && parts.iter().any(|part| part.as_reference().is_err())
        {
            return Err("unsupported source page contents array".into());
        }
        let streams = pdf.get_page_contents(page);
        if streams.is_empty() && !matches!(contents, Object::Null | Object::Array(_)) {
            return Err("invalid source page contents".into());
        }
        let references = streams
            .into_iter()
            .map(|old| {
                let stream = pdf.get_object(old).map_err(|error| error.to_string())?;
                if !matches!(stream, Object::Stream(_)) {
                    return Err("invalid source page content stream".into());
                }
                let new = allocate(max_id)?;
                updates.insert(new, Some(stream.clone()));
                Ok(Object::Reference(new))
            })
            .collect::<Result<Vec<_>, String>>()?;
        copy.set("Contents", references);
    }
    let id = allocate(max_id)?;
    updates.insert(id, Some(Object::Dictionary(copy)));
    Ok(id)
}

fn allocate(max_id: &mut u32) -> Result<ObjectId, String> {
    *max_id = max_id
        .checked_add(1)
        .ok_or("PDF object ID limit exceeded")?;
    Ok((*max_id, 0))
}

fn reparent(pdf: &Document, page: ObjectId, root: ObjectId) -> Result<Dictionary, String> {
    let mut dictionary = pdf
        .get_dictionary(page)
        .map_err(|error| error.to_string())?
        .clone();
    let mut cursor = page;
    for _ in 0..64 {
        let ancestor = pdf
            .get_dictionary(cursor)
            .map_err(|error| error.to_string())?;
        for key in ["Resources", "MediaBox", "CropBox", "Rotate"] {
            if !dictionary.has(key.as_bytes())
                && let Ok(value) = ancestor.get(key.as_bytes())
            {
                dictionary.set(key, value.clone());
            }
        }
        if cursor == root {
            dictionary.set("Parent", root);
            return Ok(dictionary);
        }
        if !ancestor.has(b"Parent") && dictionary.has(b"MediaBox") {
            if !dictionary.has(b"CropBox") {
                let media = dictionary
                    .get(b"MediaBox")
                    .map_err(|e| e.to_string())?
                    .clone();
                dictionary.set("CropBox", media);
            }
            if !dictionary.has(b"Rotate") {
                dictionary.set("Rotate", 0);
            }
            if !dictionary.has(b"Resources") {
                dictionary.set("Resources", Dictionary::new());
            }
            dictionary.set("Parent", root);
            return Ok(dictionary);
        }
        cursor = ancestor
            .get(b"Parent")
            .and_then(Object::as_reference)
            .map_err(|error| error.to_string())?;
    }
    Err("PDF page tree nesting limit exceeded".into())
}

fn indices(pages: &[usize], count: usize) -> Result<Vec<usize>, String> {
    if pages.is_empty() || pages.len() > MAX_PAGES {
        return Err("invalid page selection".into());
    }
    pages
        .iter()
        .map(|&page| {
            if (1..=count).contains(&page) {
                Ok(page - 1)
            } else {
                Err(format!(
                    "page {page} is out of range: the document has {count} pages"
                ))
            }
        })
        .collect::<Result<BTreeSet<_>, _>>()
        .map(|set| set.into_iter().collect())
}

fn position(name: &str, page: usize, count: usize) -> Result<usize, String> {
    if !(1..=count + 1).contains(&page) {
        return Err(format!(
            "{name} must be between 1 and {} (the document has {count} pages)",
            count + 1
        ));
    }
    Ok(page - 1)
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}
