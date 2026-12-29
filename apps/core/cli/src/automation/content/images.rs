//! Operate on individual placements, never overwrite a shared image resource.
use crate::{
    automation::{document::assembly::Part, pages::navigation},
    pdf::Summary,
};
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Cursor,
    path::{Path, PathBuf},
};

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string"});
    let coords = |n| json!({"type":"array","items":{"type":"number"},"minItems":n,"maxItems":n});
    [
 ("image_hit","Find the image placements under a point.","edit.edit_text",true,json!(["doc","page","point"]),json!({"doc":id,"page":id,"point":coords(2)})),
 ("image_save","Extract the selected raster at its original resolution.","edit.edit_text",false,json!(["doc","page","image","path"]),json!({"doc":id,"page":id,"image":id,"path":text})),
 ("doc_export_all_images","Extract each selected page's raster resources.","export.all_images",false,json!(["doc","folder"]),json!({"doc":id,"folder":text,"min_size":{"type":"integer","minimum":0},"pages":{"type":"array","minItems":1,"items":id}})),
 ("image_edit","Change one image placement without changing other uses of its resource.","edit.edit_text",false,json!(["doc","page","image","action"]),json!({
 "doc":id,"page":id,"image":id,"path":text,"action":{"type":"string","enum":["move","crop","rotate","rotate_by","transform","flip_horizontal","flip_vertical","replace","delete","bring_to_front","send_to_back","bring_forward","send_backward","remove_crop","ungroup","opacity"]},
 "rect":coords(4),"matrix":coords(6),"degrees":{"type":"number"},"quarters":{"type":"integer"},"opacity":{"type":"number","minimum":0,"maximum":1}}))
 ].into_iter().map(|(name,description,command,read_only,required,properties)|json!({"name":name,"description":description,"command":command,"read_only":read_only,"input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}})).collect()
}
fn placements(pdf: &Document, page: u32) -> Result<Vec<Value>, String> {
    let mut result = navigation::execute("page_images", json!({"doc":1,"page":page}), pdf)?;
    let Value::Array(rows) = result["images"].take() else {
        return Err("invalid image list".into());
    };
    Ok(rows)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    point: [f64; 2],
}
pub(crate) fn hit(pdf: &Document, args: Value) -> Result<Value, String> {
    let Point {
        page,
        point: [x, y],
        ..
    } = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let mut images = vec![];
    for row in placements(pdf, page)?.into_iter().rev() {
        if let Ok([l, t, r, b]) = serde_json::from_value::<[f64; 4]>(row["visible_rect"].clone())
            && x >= l
            && x <= r
            && y >= t
            && y <= b
        {
            images.push(row["image"].clone());
        }
    }
    Ok(json!({"page":page,"images":images}))
}
fn image_stream<'a>(pdf: &'a Document, page: u32, row: &Value) -> Result<&'a Stream, String> {
    let id = *pdf.get_pages().get(&page).ok_or("no such page")?;
    if row["kind"] != "image" {
        return Err("the selection is not a raster image".into());
    }
    let inspect = Summary { document: pdf };
    let name = row["name"].as_str().ok_or("missing image name")?;
    inspect
        .inherited(id, b"Resources")
        .and_then(|v| v.as_dict().ok())
        .and_then(|r| inspect.dictionary(r, b"XObject"))
        .and_then(|d| inspect.value(d, name.as_bytes()))
        .and_then(|v| v.as_stream().ok())
        .ok_or_else(|| "image resource is missing".into())
}

pub(crate) fn raster(stream: &Stream) -> Result<DynamicImage, String> {
    let d = &stream.dict;
    let side = |k: &[u8]| {
        d.get(k)
            .and_then(Object::as_i64)
            .ok()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|n| *n > 0)
            .ok_or("invalid image dimension")
    };
    let (w, h) = (side(b"Width")?, side(b"Height")?);
    let pixels = u64::from(w) * u64::from(h);
    if pixels > 16_000_000
        || d.has(b"Mask")
        || d.has(b"Decode")
        || d.has(b"ImageMask")
        || side(b"BitsPerComponent")? != 8
    {
        return Err("unsupported sample format, mask, or image dimensions".into());
    }
    let rgb = match d.get(b"ColorSpace").and_then(Object::as_name).ok() {
        Some(b"DeviceRGB") => true,
        Some(b"DeviceGray") => false,
        _ => return Err("unsupported image color space".into()),
    };
    if d.get(b"Filter").and_then(Object::as_name).ok() == Some(b"DCTDecode") {
        let mut decoder = ImageReader::with_format(Cursor::new(&stream.content), ImageFormat::Jpeg);
        let mut limits = Limits::default();
        limits.max_image_width = Some(w);
        limits.max_image_height = Some(h);
        limits.max_alloc = Some(128 * 1024 * 1024);
        decoder.limits(limits);
        let image = decoder.decode().map_err(|e| e.to_string())?;
        if image.width() != w || image.height() != h {
            return Err("JPEG dimensions disagree with the PDF".into());
        }
        return Ok(image);
    }
    let bytes = stream
        .get_plain_content_with_limit(pixels as usize * if rgb { 3 } else { 1 })
        .map_err(|e| e.to_string())?;
    if rgb {
        image::RgbImage::from_raw(w, h, bytes).map(DynamicImage::ImageRgb8)
    } else {
        image::GrayImage::from_raw(w, h, bytes).map(DynamicImage::ImageLuma8)
    }
    .ok_or_else(|| "invalid raster sample count".into())
}
fn extract(pdf: &Document, page: u32, row: &Value) -> Result<Vec<u8>, String> {
    let stream = image_stream(pdf, page, row)?;
    let mut image = raster(stream)?;
    if stream.dict.has(b"SMask") {
        let mask = stream
            .dict
            .get_deref(b"SMask", pdf)
            .and_then(Object::as_stream)
            .map_err(|e| e.to_string())?;
        let alpha = raster(mask)?.into_luma8();
        let mut rgba = image.into_rgba8();
        if rgba.dimensions() != alpha.dimensions() {
            return Err("mask dimensions differ from the image".into());
        }
        for (pixel, opacity) in rgba.pixels_mut().zip(alpha.pixels()) {
            pixel[3] = opacity[0];
        }
        image = DynamicImage::ImageRgba8(rgba);
    }
    let mut writer = Cursor::new(Vec::new());
    image
        .write_to(&mut writer, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(writer.into_inner())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    image: usize,
    path: PathBuf,
}
pub(crate) fn save(pdf: &Document, args: Value) -> Result<(PathBuf, Vec<u8>), String> {
    let args: Save = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let rows = placements(pdf, args.page)?;
    let row = rows
        .get(args.image.wrapping_sub(1))
        .ok_or("invalid image number")?;
    Ok((args.path, extract(pdf, args.page, row)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct All {
    #[serde(rename = "doc")]
    _doc: usize,
    folder: PathBuf,
    pages: Option<Vec<u32>>,
    min_size: Option<u64>,
}
pub(crate) fn all(
    pdf: &Document,
    name: &str,
    args: Value,
) -> Result<(PathBuf, Vec<Part>, Vec<Value>), String> {
    let args: All = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let pages = pdf.get_pages();
    let selected: BTreeSet<_> = args
        .pages
        .unwrap_or_else(|| pages.keys().copied().collect())
        .into_iter()
        .collect();
    if selected.is_empty()
        || selected.len() > 10000
        || selected.iter().any(|n| !pages.contains_key(n))
    {
        return Err("invalid page selection".into());
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Document");
    let mut parts = Vec::new();
    let mut skipped = Vec::new();
    let mut remaining = 128 * 1024 * 1024usize;
    for page in selected {
        let mut seen = BTreeSet::new();
        let mut index = 0;
        for row in placements(pdf, page)? {
            if row["kind"] != "image" || !seen.insert(row["name"].to_string()) {
                continue;
            }
            let width = row["pixels"][0].as_u64().ok_or("missing width")?;
            let height = row["pixels"][1].as_u64().ok_or("missing height")?;
            if width.min(height) < args.min_size.unwrap_or(0) {
                continue;
            }
            if parts.len() + skipped.len() >= 10000 {
                return Err("too many image outputs".into());
            }
            match extract(pdf, page, &row) {
                Ok(bytes) => {
                    index += 1;
                    remaining = remaining
                        .checked_sub(bytes.len())
                        .ok_or("image output budget exceeded")?;
                    let path = args
                        .folder
                        .join(format!("{stem}_Page_{page}_Image_{index:04}.png"));
                    parts.push(Part {
                        path,
                        bytes,
                        metadata: json!({"page":page,"width":width,"height":height}),
                    });
                }
                Err(reason) => {
                    skipped.push(json!({"page":page,"image":row["image"],"reason":reason}))
                }
            }
        }
    }
    Ok((args.folder, parts, skipped))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    image: usize,
    action: String,
    degrees: Option<f64>,
    quarters: Option<i32>,
    matrix: Option<[f64; 6]>,
    rect: Option<[f64; 4]>,
    opacity: Option<f32>,
    path: Option<PathBuf>,
}

pub(crate) struct Change {
    page: ObjectId,
    before: Dictionary,
    after: Dictionary,
    label: &'static str,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        *pdf.get_dictionary_mut(self.page)
            .map_err(|e| e.to_string())? = if forward { &self.after } else { &self.before }.clone();
        Ok(())
    }
}

type Matrix = [f64; 6];
fn multiply([a, b, c, d, e, f]: Matrix, [g, h, i, j, k, l]: Matrix) -> Matrix {
    [
        a * g + c * h,
        b * g + d * h,
        a * i + c * j,
        b * i + d * j,
        a * k + c * l + e,
        b * k + d * l + f,
    ]
}
fn translate(x: f64, y: f64) -> Matrix {
    [1., 0., 0., 1., x, y]
}
fn transform(args: &Edit, original: Matrix, height: f64) -> Result<(Matrix, &'static str), String> {
    let [a, b, c, d, e, f] = original;
    let (cx, cy) = (e + (a + c) * 0.5, f + (b + d) * 0.5);
    let (linear, label) = match args.action.as_str() {
        "move" => {
            let [l, t, r, b] = args.rect.ok_or("move requires a rectangle")?;
            if l >= r || t >= b {
                return Err("invalid destination rectangle".into());
            }
            return Ok(([r - l, 0., 0., b - t, l, height - b], "Move image"));
        }
        "transform" => {
            let flip = [1., 0., 0., -1., 0., height];
            let local = multiply(multiply(flip, args.matrix.ok_or("missing matrix")?), flip);
            return Ok((multiply(local, original), "Transform image"));
        }
        "rotate" | "rotate_by" => {
            let degrees = if args.action == "rotate" {
                f64::from(args.quarters.unwrap_or(1)) * 90.
            } else {
                args.degrees.ok_or("missing degrees")?
            };
            let (s, c) = match degrees.rem_euclid(360.) {
                0. => (0., 1.),
                90. => (-1., 0.),
                180. => (0., -1.),
                270. => (1., 0.),
                _ => (-degrees).to_radians().sin_cos(),
            };
            ([c, s, -s, c, 0., 0.], "Rotate image")
        }
        "flip_horizontal" => ([-1., 0., 0., 1., 0., 0.], "Flip image"),
        "flip_vertical" => ([1., 0., 0., -1., 0., 0.], "Flip image"),
        _ => return Err("unsupported placement operation".into()),
    };
    let around = multiply(multiply(translate(cx, cy), linear), translate(-cx, -cy));
    Ok((multiply(around, original), label))
}

pub(crate) fn edit(
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<Change, String> {
    let args: Edit = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let page = *pdf.get_pages().get(&args.page).ok_or("no such page")?;
    let rows = placements(pdf, args.page)?;
    let row = rows
        .get(args.image.wrapping_sub(1))
        .ok_or("invalid image number")?;
    let _ = image_stream(pdf, args.page, row)?;
    let inspect = Summary { document: pdf };
    let media = inspect
        .inherited(page, b"MediaBox")
        .and_then(|v| v.as_array().ok())
        .ok_or("missing page bounds")?;
    if media.len() != 4
        || media[0].as_float().ok() != Some(0.)
        || media[1].as_float().ok() != Some(0.)
        || inspect
            .inherited(page, b"CropBox")
            .is_some_and(|v| v.as_array().ok() != Some(media))
        || inspect
            .inherited(page, b"Rotate")
            .is_some_and(|v| v.as_i64().ok() != Some(0))
        || inspect
            .inherited(page, b"UserUnit")
            .is_some_and(|v| v.as_float().ok() != Some(1.))
    {
        return Err("image editing requires an unrotated page with default coordinates".into());
    }
    let height = f64::from(media[3].as_float().map_err(|e| e.to_string())?);
    let before = pdf.get_dictionary(page).map_err(|e| e.to_string())?.clone();
    let mut after = before.clone();
    let mut resources = inspect
        .inherited(page, b"Resources")
        .and_then(|r| r.as_dict().ok())
        .cloned()
        .ok_or("missing resources")?;
    let mut contents = pdf.get_page_contents(page);
    let mut placement = 0;
    let mut remaining = 32 * 1024 * 1024usize;
    for index in 0..contents.len() {
        let mut stream = pdf
            .get_object(contents[index])
            .and_then(Object::as_stream)
            .map_err(|e| e.to_string())?
            .clone();
        let data = stream
            .get_plain_content_with_limit(remaining)
            .map_err(|e| e.to_string())?;
        remaining = remaining
            .checked_sub(data.len())
            .ok_or("drawing stream exceeds edit limit")?;
        let mut content = Content::decode(&data).map_err(|e| e.to_string())?;
        let ops = &mut content.operations;
        let Some(at) = ops.iter().position(|op| {
            if op.operator != "Do" {
                return false;
            }
            placement += 1;
            placement == args.image
        }) else {
            continue;
        };
        let cm = at
            .checked_sub(if at > 0 && ops[at - 1].operator == "gs" {
                2
            } else {
                1
            })
            .ok_or("missing image matrix")?;
        if cm == 0
            || ops[cm - 1].operator != "q"
            || ops[cm].operator != "cm"
            || ops.get(at + 1).is_none_or(|op| op.operator != "Q")
            || ops[..cm - 1]
                .iter()
                .any(|op| !matches!(op.operator.as_str(), "q" | "Q" | "cm" | "Do" | "gs"))
            || ops[..cm - 1]
                .iter()
                .try_fold(0usize, |level, op| match op.operator.as_str() {
                    "q" => Some(level + 1),
                    "Q" => level.checked_sub(1),
                    "cm" | "gs" if level == 0 => None,
                    _ => Some(level),
                })
                != Some(0)
        {
            return Err("this placement is not isolated from surrounding artwork".into());
        }
        let label = match args.action.as_str() {
            "delete" => {
                ops.drain(cm - 1..=at + 1);
                "Delete image"
            }
            "opacity" | "replace" => {
                let opacity = args.action == "opacity";
                let category = if opacity { "ExtGState" } else { "XObject" };
                let mut group = resources
                    .get_deref(category.as_bytes(), pdf)
                    .and_then(Object::as_dict)
                    .cloned()
                    .unwrap_or_default();
                let key = (1..=10000)
                    .map(|n| format!("SkafResource{n}"))
                    .find(|key| !group.has(key.as_bytes()))
                    .ok_or("too many resources")?;
                let label = if opacity {
                    let alpha = args
                        .opacity
                        .filter(|a| (0.0..=1.).contains(a))
                        .ok_or("opacity must be between zero and one")?;
                    group.set(
                        key.as_bytes().to_vec(),
                        dictionary! {"Type"=>"ExtGState","ca"=>alpha,"CA"=>alpha},
                    );
                    let op = Operation::new("gs", vec![Object::Name(key.into_bytes())]);
                    if at == cm + 1 {
                        ops.insert(at, op)
                    } else {
                        ops[at - 1] = op;
                    }
                    "Set opacity"
                } else {
                    let data = read(args.path.as_deref().ok_or("replace requires a path")?)?;
                    let (replacement, _) = crate::automation::document::create::make(
                        json!({"from":"images","paths":["replacement"]}),
                        |_| Ok(data.clone()),
                    )?;
                    let rows = placements(&replacement, 1)?;
                    let mut image =
                        image_stream(&replacement, 1, rows.first().ok_or("invalid replacement")?)?
                            .clone();
                    if let Ok(mask) = image.dict.get_deref(b"SMask", &replacement).cloned() {
                        image.dict.set("SMask", pdf.add_object(mask));
                    }
                    group.set(key.as_bytes().to_vec(), pdf.add_object(image));
                    ops[at].operands = vec![Object::Name(key.into_bytes())];
                    "Replace image"
                };
                resources.set(category, group);
                after.set("Resources", resources);
                label
            }
            _ => {
                let values = ops[cm]
                    .operands
                    .iter()
                    .map(|v| v.as_float().map(f64::from))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                let (matrix, label) = transform(
                    &args,
                    values.try_into().map_err(|_| "invalid matrix")?,
                    height,
                )?;
                if matrix.iter().any(|v| !v.is_finite() || v.abs() > 1e7)
                    || (matrix[0] * matrix[3] - matrix[1] * matrix[2]).abs() < 1e-10
                {
                    return Err("invalid image transform".into());
                }
                ops[cm].operands = matrix.map(|v| Object::from(v as f32)).to_vec();
                label
            }
        };
        stream.set_plain_content(content.encode().map_err(|e| e.to_string())?);
        contents[index] = pdf.add_object(stream);
        after.set(
            "Contents",
            contents
                .into_iter()
                .map(Object::Reference)
                .collect::<Vec<_>>(),
        );
        let change = Change {
            page,
            before,
            after,
            label,
        };
        change.apply(pdf, true)?;
        return Ok(change);
    }
    Err("image placement not found".into())
}
