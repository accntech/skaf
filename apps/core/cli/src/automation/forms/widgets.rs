use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    path::Path,
};

use image::{
    ImageDecoder, ImageEncoder, ImageFormat, ImageReader, RgbaImage, codecs::png::PngEncoder,
};
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary, text_string,
};
use serde_json::{Value, json};

const FILL_SIGN: &[u8] = b"SkafStandaloneFillSign";
const SIGN_IMAGE: &[u8] = b"SkafStandaloneSignatureImage";

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "fill_sign_add",
        "comment_image_preview",
        "stamp_custom",
        "form_set_image",
        "form_detect_fields",
    ]
}

pub(crate) fn is_read(name: &str, args: &Value) -> bool {
    name == "comment_image_preview" || (name == "form_detect_fields" && args["add"] == false)
}

pub(crate) fn tools() -> Vec<Value> {
    let i = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let num = json!({"type":"number"});
    let point = |n| json!({"type":"array","items":num,"minItems":n,"maxItems":n});
    let author = json!({"type":"string","default":"User"});
    vec![
        tool(
            "fill_sign_add",
            "Add text, drawn marks or a visible signature to a page.",
            Some("sign.fill.text"),
            false,
            &["doc", "page", "type", "at"],
            json!({"doc":i,"page":i,"type":{"type":"string",
                "enum":["text","check","cross","dot","line","date","signature","initials"]},"at":point(2),
                "author":author,"border":{"type":"number","minimum":0,"maximum":12},"border_color":text,
                "border_shape":{"type":"string","enum":["rectangle","oval","circle"]},"color":text,
                "font_size":{"type":"number","minimum":4,"maximum":300},"format":text,"language":text,"path":text,
                "scan":flag,"sensitivity":{"type":"integer","minimum":0,"maximum":100},"text":{"type":"string","minLength":1}}),
        ),
        tool(
            "comment_image_preview",
            "Get a signature appearance layer without editing.",
            None,
            true,
            &["doc"],
            json!({"doc":i,"dpi":{"type":"number","default":96,"minimum":1,"maximum":600},"id":text,
                "index":i,"layer":{"type":"string","default":"background","enum":["background","image"]},"page":i}),
        ),
        tool(
            "stamp_custom",
            "Stamp a local image or a PDF page.",
            Some("comment.stamp"),
            false,
            &["doc", "page", "path"],
            json!({"doc":i,"page":i,"path":text,"author":author,"at":point(2),"rect":point(4),"file_page":i,
                "name":text,"line":{"type":"string","maxLength":200}}),
        ),
        tool(
            "form_set_image",
            "Set an AcroForm widget appearance from a local image.",
            None,
            false,
            &["doc", "field", "path"],
            json!({"doc":i,"field":text,"path":text,"field_id":{"type":"integer","minimum":0,"maximum":281474976710655u64}}),
        ),
        tool(
            "form_detect_fields",
            "Locate printed blanks and add AcroForm fields.",
            Some("form.detect"),
            false,
            &["doc"],
            json!({"doc":i,"pages":{"type":"array","minItems":1,"items":i},"add":flag}),
        ),
    ]
}

fn tool(
    name: &str,
    description: &str,
    command: Option<&str>,
    read: bool,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"command":command,"read_only":read,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

pub(crate) struct Change {
    label: String,
    max: u32,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        pdf.max_id = pdf.max_id.max(self.max);
        for (id, before, after) in &self.objects {
            if let Some(value) = if forward { after } else { before } {
                pdf.objects.insert(*id, value.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        Ok(())
    }
}

fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
    date: Option<String>,
) -> Result<(Value, Change), String> {
    let mut working = pdf.clone();
    let (result, label) = match name {
        "fill_sign_add" => fill_sign(&mut working, &args, read, date)?,
        "stamp_custom" => {
            stamp(&mut working, &args, read)?;
            (json!({}), "Add stamp".into())
        }
        "form_set_image" => (json!({}), set_image(&mut working, &args, read)?),
        "form_detect_fields" => (detect(&mut working, &args, true)?, "Detect fields".into()),
        _ => return Err(format!("unknown widget action {name}")),
    };
    let ids: BTreeSet<_> = pdf
        .objects
        .keys()
        .chain(working.objects.keys())
        .copied()
        .collect();
    let change = Change {
        label,
        max: working.max_id,
        objects: ids
            .into_iter()
            .filter_map(|id| {
                let before = pdf.objects.get(&id);
                let after = working.objects.get(&id);
                (before != after).then(|| (id, before.cloned(), after.cloned()))
            })
            .collect(),
    };
    change.apply(pdf, true)?;
    Ok((result, change))
}

pub(crate) fn query(name: &str, pdf: &Document, args: Value) -> Result<Value, String> {
    if name == "form_detect_fields" {
        return detect(&mut pdf.clone(), &args, false);
    }
    Err(format!("unknown widget query {name}"))
}

fn get<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(args[key].clone()).map_err(|e| format!("{key}: {e}"))
}

fn text(args: &Value, key: &str) -> Result<String, String> {
    get::<String>(args, key)
}

fn page(pdf: &Document, page: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

fn floats<const N: usize>(values: &[Object]) -> Result<[f32; N], String> {
    if values.len() != N {
        return Err("invalid PDF coordinates".into());
    }
    let mut result = [0.; N];
    for (slot, value) in result.iter_mut().zip(values) {
        *slot = value.as_float().map_err(explain)?;
    }
    if result.iter().any(|v| !v.is_finite()) {
        return Err("invalid PDF coordinate".into());
    }
    Ok(result)
}

fn bounds(pdf: &Document, id: ObjectId) -> Result<[f32; 4], String> {
    let inspect = crate::pdf::Summary { document: pdf };
    let values = inspect
        .inherited(id, b"CropBox")
        .or_else(|| inspect.inherited(id, b"MediaBox"))
        .and_then(|o| o.as_array().ok())
        .ok_or("page has no bounds")?;
    let rect: [f32; 4] = floats(values)?;
    if rect[0] >= rect[2]
        || rect[1] >= rect[3]
        || inspect
            .inherited(id, b"Rotate")
            .is_some_and(|rotation| rotation.as_i64().ok().map(|a| a.rem_euclid(360)) != Some(0))
        || inspect
            .inherited(id, b"UserUnit")
            .is_some_and(|o| o.as_float().ok() != Some(1.0))
    {
        return Err("widget positioning requires an unrotated page in PDF points".into());
    }
    Ok(rect)
}

fn real<const N: usize>(numbers: [f32; N]) -> Vec<Object> {
    numbers.into_iter().map(Object::from).collect()
}

fn displayed_to_native([x0, y0, x1, y1]: [f32; 4], bounds: [f32; 4]) -> [f32; 4] {
    [
        bounds[0] + x0,
        bounds[3] - y1,
        bounds[0] + x1,
        bounds[3] - y0,
    ]
}

fn native_to_display([x0, y0, x1, y1]: [f32; 4], bounds: [f32; 4]) -> [f32; 4] {
    [
        x0 - bounds[0],
        bounds[3] - y1,
        x1 - bounds[0],
        bounds[3] - y0,
    ]
}

fn position(args: &Value) -> Result<[f32; 2], String> {
    let at: [f32; 2] = get(args, "at")?;
    if at.iter().any(|v| !v.is_finite() || v.abs() > 100_000.) {
        return Err("invalid annotation coordinates".into());
    }
    Ok(at)
}

fn form(
    pdf: &mut Document,
    width: f32,
    height: f32,
    resources: Dictionary,
    stream: Vec<u8>,
) -> ObjectId {
    pdf.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form","FormType"=>1,
        "BBox"=>real([0.,0.,width,height]),"Resources"=>resources},
        stream,
    ))
}

fn annots(pdf: &Document, page: ObjectId) -> Result<Vec<Object>, String> {
    match pdf
        .get_dictionary(page)
        .map_err(explain)?
        .get_deref(b"Annots", pdf)
    {
        Ok(value) => value.as_array().cloned().map_err(explain),
        Err(lopdf::Error::DictKey(_)) => Ok(Vec::new()),
        Err(error) => Err(explain(error)),
    }
}

fn annotation(
    pdf: &mut Document,
    page: ObjectId,
    display: [f32; 4],
    kind: &str,
    author: &str,
    ap: ObjectId,
) -> Result<Dictionary, String> {
    Ok(
        dictionary! {"Type"=>"Annot","Subtype"=>Object::Name(kind.as_bytes().to_vec()),"P"=>page,
        "Rect"=>real(displayed_to_native(display,bounds(pdf,page)?)),"F"=>4,"T"=>text_string(author),
        "NM"=>text_string(&uuid::Uuid::new_v4().to_string()),
        "M"=>Object::string_literal(chrono::Local::now().format("D:%Y%m%d%H%M%S%:z").to_string()),
        "AP"=>dictionary!{"N"=>ap}},
    )
}

fn append_annotation(
    pdf: &mut Document,
    page: ObjectId,
    annotation: Dictionary,
) -> Result<(), String> {
    let mut entries = annots(pdf, page)?;
    let object = pdf.add_object(annotation);
    entries.push(Object::Reference(object));
    pdf.get_dictionary_mut(page)
        .map_err(explain)?
        .set("Annots", entries);
    Ok(())
}

fn read_image(bytes: &[u8], signature: bool) -> Result<(RgbaImage, ImageFormat), String> {
    if signature && bytes.len() > 4 * 1024 * 1024 {
        return Err("signature image exceeds 4 MiB".into());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(explain)?;
    let kind = reader.format().ok_or("unrecognized image file")?;
    if signature && !matches!(kind, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err("use a PNG or JPEG signature image".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(explain)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 32_000_000 {
        return Err("image exceeds 32 megapixels".into());
    }
    let mut image = image::DynamicImage::from_decoder(decoder)
        .map_err(explain)?
        .to_rgba8();
    if signature && u64::from(w) * u64::from(h) > 4_000_000 {
        let scale = (4_000_000.0 / (w as f64 * h as f64)).sqrt();
        image = image::imageops::resize(
            &image,
            (w as f64 * scale).floor().max(1.0) as u32,
            (h as f64 * scale).floor().max(1.0) as u32,
            image::imageops::FilterType::Lanczos3,
        );
    }
    Ok((image, kind))
}

fn picture(pdf: &mut Document, image: &RgbaImage) -> Result<ObjectId, String> {
    let (w, h) = image.dimensions();
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    let mut alpha = Vec::with_capacity(w as usize * h as usize);
    for pixel in image.pixels() {
        rgb.extend_from_slice(&pixel.0[..3]);
        alpha.push(pixel[3]);
    }
    let meta = |space| dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>w,"Height"=>h,"ColorSpace"=>space,"BitsPerComponent"=>8};
    let mut colors = meta("DeviceRGB");
    if alpha.iter().any(|a| *a != 255) {
        let mut mask = Stream::new(meta("DeviceGray"), alpha);
        mask.compress().map_err(explain)?;
        colors.set("SMask", pdf.add_object(mask));
    }
    let mut image = Stream::new(colors, rgb);
    image.compress().map_err(explain)?;
    Ok(pdf.add_object(image))
}

fn fit(image: [f32; 2], width: f32, height: f32) -> [f32; 4] {
    let factor = (width / image[0]).min(height / image[1]);
    let [w, h] = [image[0] * factor, image[1] * factor];
    [(width - w) * 0.5, (height - h) * 0.5, w, h]
}

fn picture_form(
    pdf: &mut Document,
    picture: ObjectId,
    size: [f32; 2],
    width: f32,
    height: f32,
    source_units: bool,
) -> ObjectId {
    let [x, y, w, h] = fit(size, width, height);
    let (sx, sy) = if source_units {
        (w / size[0], h / size[1])
    } else {
        (w, h)
    };
    form(
        pdf,
        width,
        height,
        dictionary! {"XObject"=>dictionary!{"Picture"=>picture}},
        format!("q {sx:.5} 0 0 {sy:.5} {x:.5} {y:.5} cm /Picture Do Q\n").into_bytes(),
    )
}

fn color(value: Option<&str>) -> Result<[f32; 3], String> {
    let hex = match value.unwrap_or("black").to_ascii_lowercase().as_str() {
        "black" => 0x000000,
        "white" => 0xffffff,
        "red" => 0xff0000,
        "blue" => 0x0000ff,
        "yellow" => 0xffff00,
        "green" => 0x008000,
        "orange" => 0xffa500,
        "purple" => 0x800080,
        "pink" => 0xffc0cb,
        "gray" | "grey" => 0x808080,
        value if value.starts_with('#') && value.len() == 7 => {
            u32::from_str_radix(&value[1..], 16).map_err(explain)?
        }
        _ => return Err("invalid color".into()),
    };
    Ok([
        (hex >> 16) as f32 / 255.,
        ((hex >> 8) & 255) as f32 / 255.,
        (hex & 255) as f32 / 255.,
    ])
}

fn approx_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| match c {
            ' ' | '.' | ',' | 'i' | 'l' | 'I' | '!' | ':' | ';' => 0.278,
            'm' | 'w' | 'M' | 'W' => 0.833,
            'A'..='Z' => 0.667,
            '0'..='9' => 0.556,
            _ => 0.556,
        })
        .sum::<f32>()
        * size
}

fn ellipse(w: f32, h: f32) -> String {
    let (x, y) = (w * 0.5, h * 0.5);
    let (a, b) = (x * 0.5522848, y * 0.5522848);
    format!(
        "{w} {y} m {w} {} {} {h} {x} {h} c {} {h} 0 {} 0 {y} c 0 {} {} 0 {x} 0 c {} 0 {w} {} {w} {y} c h",
        y + b,
        x + a,
        x - a,
        y + b,
        y - b,
        x - a,
        x + a,
        y - b
    )
}

fn display_text(
    pdf: &mut Document,
    value: &str,
    size: f32,
    color: [f32; 3],
    (border, border_color, shape): (f32, [f32; 3], &str),
    signature: bool,
) -> Result<(ObjectId, [f32; 2], bool), String> {
    let encoded = lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding");
    let mut warning = false;
    let mut output = String::new();
    for ch in value.chars() {
        let code = ch.to_string();
        let bytes = Document::encode_text(&encoded, &code);
        if Document::decode_text(&encoded, &bytes).ok().as_deref() == Some(&code) && ch != '\0' {
            output.push(ch);
        } else {
            if signature || ('\u{e00}'..='\u{e7f}').contains(&ch) {
                return Err("the selected annotation font cannot draw these characters".into());
            }
            output.push('?');
            warning = true;
        }
    }
    let [mut width, mut height] = [
        approx_width(&output, size) + 8. + 2. * border,
        size + 8. + 2. * border,
    ];
    if shape == "circle" && border > 0. {
        width = width.max(height);
        height = width;
    }
    let font = pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1",
    "BaseFont"=>if signature {"Times-Italic"} else {"Helvetica"},"Encoding"=>"WinAnsiEncoding"});
    let [r, g, b] = color;
    let mut draw = Vec::new();
    if border > 0. {
        let [r, g, b] = border_color;
        let w = (width - border).max(0.);
        let h = (height - border).max(0.);
        let shift = border * 0.5;
        let edge = if shape == "rectangle" {
            format!("0 0 {w} {h} re")
        } else {
            ellipse(w, h)
        };
        draw.extend(
            format!("q 1 0 0 1 {shift} {shift} cm {r} {g} {b} RG {border} w {edge} S Q\n").bytes(),
        );
    }
    let content = Content {
        operations: vec![
            Operation::new("rg", real([r, g, b])),
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"Body".to_vec()), size.into()]),
            Operation::new(
                "Td",
                real([4. + border, (height - size) * 0.5 + 0.18 * size]),
            ),
            Operation::new(
                "Tj",
                vec![Object::string_literal(Document::encode_text(
                    &encoded, &output,
                ))],
            ),
            Operation::new("ET", vec![]),
        ],
    };
    draw.extend(content.encode().map_err(explain)?);
    Ok((
        form(
            pdf,
            width,
            height,
            dictionary! {"Font"=>dictionary!{"Body"=>font}},
            draw,
        ),
        [width, height],
        warning,
    ))
}

fn fill_sign(
    pdf: &mut Document,
    args: &Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
    date: Option<String>,
) -> Result<(Value, String), String> {
    let page = page(pdf, get(args, "page")?)?;
    let [x, y] = position(args)?;
    let kind = args["type"].as_str().ok_or("missing fill and sign type")?;
    let author = args["author"].as_str().unwrap_or("User");
    let [r, g, b] = color(args["color"].as_str())?;
    let mut picture_id = None;
    let mut annotation_text = None;
    let mut warnings = Vec::new();
    let (ap, rect, label, subtype) = match kind {
        "text" | "date" => {
            let value = if kind == "date" {
                date.ok_or("date text was not formatted")?
            } else {
                text(args, "text")?
            };
            if value.is_empty() || value.len() > 16_384 {
                return Err("invalid annotation text".into());
            }
            let size = args["font_size"].as_f64().unwrap_or(10.) as f32;
            let border = args["border"].as_f64().unwrap_or(0.) as f32;
            if !(4.0..=300.).contains(&size) || !(0.0..=12.).contains(&border) {
                return Err("invalid font size or border".into());
            }
            let border_color = args["border_color"]
                .as_str()
                .map(|value| color(Some(value)))
                .transpose()?
                .unwrap_or([r, g, b]);
            let shape = args["border_shape"].as_str().unwrap_or("rectangle");
            let (ap, [w, h], warning) = display_text(
                pdf,
                &value,
                size,
                [r, g, b],
                (border, border_color, shape),
                false,
            )?;
            if warning {
                warnings.push("Some characters could not be drawn and appear as '?'.");
            }
            annotation_text = Some(value);
            (ap, [x, y, x + w, y + h], "Add text", "FreeText")
        }
        "signature" | "initials" => {
            let height = if kind == "initials" { 24. } else { 32. };
            let (ap, w, h) = if let Some(path) = args["path"].as_str() {
                if args["text"].is_string() {
                    return Err("pass either a signature image or text".into());
                }
                let (mut image, _) = read_image(&read(Path::new(path))?, true)?;
                if args["scan"] == true {
                    image = scan_signature(&image, args["sensitivity"].as_u64().unwrap_or(50))?;
                }
                let pixels = [image.width() as f32, image.height() as f32];
                let ratio = (150. / pixels[0]).min(height / pixels[1]);
                let (w, h) = (pixels[0] * ratio, pixels[1] * ratio);
                let id = picture(pdf, &image)?;
                picture_id = Some(id);
                annotation_text = Some(if kind == "initials" {
                    "Initials".into()
                } else {
                    "Signature".into()
                });
                (picture_form(pdf, id, pixels, w, h, false), w, h)
            } else {
                let value = text(args, "text")?;
                if value.trim().is_empty() || value.len() > 1024 {
                    return Err("invalid signature text".into());
                }
                let (ap, [w, h], _) = display_text(
                    pdf,
                    &value,
                    height - 8.,
                    [r, g, b],
                    (0., [0.; 3], "rectangle"),
                    true,
                )?;
                (ap, w, h)
            };
            (
                ap,
                [x, y - h * 0.5, x + w, y + h * 0.5],
                "Add signature",
                "Stamp",
            )
        }
        "check" | "cross" | "dot" | "line" => {
            let (w, h, stroke, label) = match kind {
                "check" => (
                    12.,
                    12.,
                    "1.7 w 2 6 m 5 3 l 10 10 l S".to_owned(),
                    "Add checkmark",
                ),
                "cross" => (
                    12.,
                    12.,
                    "1.5 w 2 2 m 10 10 l 2 10 m 10 2 l S".to_owned(),
                    "Add cross",
                ),
                "dot" => (
                    12.,
                    12.,
                    format!("q 1 0 0 1 4 4 cm {} f Q", ellipse(4., 4.)),
                    "Add dot",
                ),
                _ => (36., 4., "1.3 w 0 2 m 36 2 l S".to_owned(), "Add line"),
            };
            let data = format!("q {r} {g} {b} rg {r} {g} {b} RG {stroke} Q\n").into_bytes();
            (
                form(pdf, w, h, Dictionary::new(), data),
                [x - w * 0.5, y - h * 0.5, x + w * 0.5, y + h * 0.5],
                label,
                "Stamp",
            )
        }
        _ => return Err("invalid fill and sign type".into()),
    };
    let mut annot = annotation(pdf, page, rect, subtype, author, ap)?;
    annot.set(FILL_SIGN, true);
    if subtype == "FreeText" {
        annot.set("IT", "FreeTextTypeWriter");
        annot.set(
            "DA",
            Object::string_literal(format!(
                "/Helv {} Tf {r} {g} {b} rg",
                args["font_size"].as_f64().unwrap_or(10.)
            )),
        );
    }
    if let Some(image) = picture_id {
        annot.set(SIGN_IMAGE, image);
    } else {
        annot.set("C", real([r, g, b]));
    }
    if let Some(value) = annotation_text {
        annot.set("Contents", text_string(&value));
    }
    append_annotation(pdf, page, annot)?;
    Ok((
        if warnings.is_empty() {
            json!({})
        } else {
            json!({"warnings":warnings})
        },
        label.into(),
    ))
}

fn scan_signature(image: &RgbaImage, sensitivity: u64) -> Result<RgbaImage, String> {
    if sensitivity > 100 {
        return Err("signature sensitivity must be within 0–100".into());
    }
    let level = 185. + sensitivity as f32 * 0.45;
    let (w, h) = image.dimensions();
    let mut result = RgbaImage::new(w, h);
    let mut bounds = [w, h, 0, 0];
    for (x, y, pixel) in image.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        let luma = 0.21 * r as f32 + 0.72 * g as f32 + 0.07 * b as f32;
        if luma < level && a > 0 {
            let alpha = ((level - luma) / level * 255.).round() as u8;
            result.put_pixel(x, y, image::Rgba([r, g, b, alpha.min(a)]));
            if alpha >= 35 {
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + 1),
                    bounds[3].max(y + 1),
                ];
            }
        }
    }
    if bounds[0] >= bounds[2] || bounds[1] >= bounds[3] {
        return Err("no visible signature ink was found".into());
    }
    Ok(image::imageops::crop_imm(
        &result,
        bounds[0],
        bounds[1],
        bounds[2] - bounds[0],
        bounds[3] - bounds[1],
    )
    .to_image())
}

fn stamp(
    pdf: &mut Document,
    args: &Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let page_id = page(pdf, get(args, "page")?)?;
    let path = text(args, "path")?;
    let bytes = read(Path::new(&path))?;
    let (image, size, units) = if bytes.starts_with(b"%PDF-") {
        let source = Document::load_mem(&bytes).map_err(explain)?;
        if source.is_encrypted() {
            return Err("encrypted stamp PDFs are unsupported".into());
        }
        let file_page = args["file_page"].as_u64().unwrap_or(1);
        let (page_num, source_id) = (
            u32::try_from(file_page).map_err(explain)?,
            page(&source, u32::try_from(file_page).map_err(explain)?)?,
        );
        let [left, bottom, right, top] = bounds(&source, source_id)?;
        let content = source
            .get_page_content_with_limit(source_id, 16 * 1024 * 1024)
            .map_err(explain)?;
        let pages_root = pdf
            .catalog()
            .and_then(|cat| cat.get(b"Pages"))
            .and_then(Object::as_reference)
            .map_err(explain)?;
        let id = crate::pdf::assembly::transfer_pages(pdf, &source, &[page_num], pages_root)?[0];
        let prepared = pdf.get_dictionary(id).map_err(explain)?;
        let resources = prepared
            .get_deref(b"Resources", pdf)
            .and_then(Object::as_dict)
            .cloned()
            .map_err(explain)?;
        let size = [right - left, top - bottom];
        let mut stream = format!("q 1 0 0 1 {} {} cm\n", -left, -bottom).into_bytes();
        stream.extend(content);
        stream.extend_from_slice(b"\nQ\n");
        let stencil = form(pdf, size[0], size[1], resources, stream);
        pdf.objects.remove(&id);
        (stencil, size, true)
    } else {
        let (image, _) = read_image(&bytes, false)?;
        let size = [image.width() as f32, image.height() as f32];
        (picture(pdf, &image)?, size, false)
    };
    let (left, top, w, h) = if args["rect"].is_array() && args["at"].is_null() {
        let [x, y, x1, y1]: [f32; 4] = get(args, "rect")?;
        let (w, h) = (x1 - x, y1 - y);
        if !(1.0..=14_400.).contains(&w)
            || !(1.0..=14_400.).contains(&h)
            || [x, y].iter().any(|v| !v.is_finite() || v.abs() > 100_000.)
        {
            return Err("invalid stamp rectangle".into());
        }
        (x, y, w, h)
    } else if args["at"].is_array() && args["rect"].is_null() {
        let [x, y] = position(args)?;
        let scale = (200. / size[0].max(size[1])).min(1.);
        let [w, h] = [size[0] * scale, size[1] * scale];
        (x - w * 0.5, y - h * 0.5, w, h)
    } else {
        return Err("pass one stamp position: at or rect".into());
    };
    let author = args["author"].as_str().unwrap_or("User");
    let label = args["name"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            Path::new(&path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "Stamp".into());
    let [cx, cy, sw, sh] = fit(size, w, h);
    let mut width = sw;
    let mut height = sh;
    let appearance = if let Some(line) = args["line"].as_str() {
        if line.chars().count() > 200 {
            return Err("stamp caption exceeds 200 characters".into());
        }
        let now = chrono::Local::now();
        let text = line
            .replace("{name}", author)
            .replace("{date}", &now.format("%x").to_string())
            .replace("{time}", &now.format("%H:%M").to_string());
        let (caption, [cw, ch], _) =
            display_text(pdf, &text, 8., [0.; 3], (0., [0.; 3], "rectangle"), false)?;
        width = w.min(cw.max(sw));
        height = sh + ch;
        let output_scale = (width / sw).min(1.);
        let picture_width = sw * output_scale;
        let picture_height = sh * output_scale;
        height -= sh - picture_height;
        let (sx, sy) = if units {
            (picture_width / size[0], picture_height / size[1])
        } else {
            (picture_width, picture_height)
        };
        let x = (width - picture_width) * 0.5;
        let cap = (width / cw).min(1.0);
        let drawing = format!(
            "q {sx} 0 0 {sy} {x} {ch} cm /Picture Do Q\nq {cap} 0 0 1 0 0 cm /Caption Do Q\n"
        );
        form(
            pdf,
            width,
            height,
            dictionary! {"XObject"=>dictionary!{"Picture"=>image,"Caption"=>caption}},
            drawing.into_bytes(),
        )
    } else {
        picture_form(pdf, image, size, sw, sh, units)
    };
    let left = left + cx + (sw - width) * 0.5;
    let top = top + cy + (sh - height) * 0.5;
    let mut annot = annotation(
        pdf,
        page_id,
        [left, top, left + width, top + height],
        "Stamp",
        author,
        appearance,
    )?;
    annot.set("Contents", text_string(&label));
    append_annotation(pdf, page_id, annot)
}

fn set_image(
    pdf: &mut Document,
    args: &Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    let field = text(args, "field")?;
    let (_, widgets) =
        crate::automation::forms::widget_ids(pdf, &field, args["field_id"].as_u64())?;
    let fields = crate::automation::forms::list(pdf)?;
    let target = fields
        .iter()
        .find(|value| {
            value["name"] == field
                && args["field_id"]
                    .as_u64()
                    .is_none_or(|id| value["field_id"] == id)
        })
        .ok_or("unknown image field")?;
    if target["type"] != "button" && target["type"] != "image" {
        return Err("the selected field is not a button or image field".into());
    }
    if target["read_only"] == true {
        return Err("the image field is read-only".into());
    }
    let (pixels, _) = read_image(&read(Path::new(&text(args, "path")?))?, false)?;
    let size = [pixels.width() as f32, pixels.height() as f32];
    let image = picture(pdf, &pixels)?;
    let icon = picture_form(pdf, image, size, size[0], size[1], false);
    for widget in widgets {
        let object = pdf.get_dictionary(widget).map_err(explain)?;
        let [x, y, right, top] = floats(
            object
                .get(b"Rect")
                .and_then(Object::as_array)
                .map_err(explain)?,
        )?;
        let (width, height) = (right - x, top - y);
        if width <= 0. || height <= 0. {
            return Err("invalid image field bounds".into());
        }
        let mut mk = object
            .get_deref(b"MK", pdf)
            .ok()
            .and_then(|value| value.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        let ap = picture_form(pdf, image, size, width, height, false);
        mk.set("I", icon);
        mk.set("TP", 1);
        let object = pdf.get_dictionary_mut(widget).map_err(explain)?;
        object.set("MK", mk);
        object.set("AP", dictionary! {"N"=>ap});
    }
    Ok(format!("Set the image of {field}"))
}

pub(crate) fn preview(
    pdf: &Document,
    args: Value,
    render: impl FnOnce(&Document, u32, f32) -> Result<(Vec<u8>, u32, u32), String>,
) -> Result<(Value, Vec<u8>), String> {
    let (page_no, index, object, annot) = selected_annotation(pdf, &args)?;
    let page_id = page(pdf, page_no)?;
    let layer = args["layer"].as_str().unwrap_or("background");
    let dpi = args["dpi"].as_f64().unwrap_or(96.) as f32;
    if !(1.0..=600.).contains(&dpi) {
        return Err("invalid preview DPI".into());
    }
    let image = annot
        .get_deref(SIGN_IMAGE, pdf)
        .and_then(Object::as_stream)
        .map_err(|_| "the selected comment is not an image signature or initials")?;
    let native = floats(
        annot
            .get(b"Rect")
            .and_then(Object::as_array)
            .map_err(explain)?,
    )?;
    let rect = native_to_display(native, bounds(pdf, page_id)?);
    let opacity = annot.get(b"CA").and_then(Object::as_float).unwrap_or(1.);
    let (bytes, w, h) = match layer {
        "background" => {
            let mut temporary = pdf.clone();
            let mut entries = annots(pdf, page_id)?;
            entries.remove(object);
            temporary
                .get_dictionary_mut(page_id)
                .map_err(explain)?
                .set("Annots", entries);
            render(&temporary, page_no, dpi)?
        }
        "image" => {
            let pixels = signature_pixels(pdf, image)?;
            let mut bytes = Vec::new();
            let (w, h) = pixels.dimensions();
            PngEncoder::new(&mut bytes)
                .write_image(pixels.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .map_err(explain)?;
            (bytes, w, h)
        }
        _ => return Err("invalid annotation preview layer".into()),
    };
    Ok((
        json!({"page":page_no,"index":index,"layer":layer,"dpi":dpi,"rect":rect,"rotation":0,
        "image_rotation":0,"opacity":opacity,"width":w,"height":h}),
        bytes,
    ))
}

fn selected_annotation<'a>(
    pdf: &'a Document,
    args: &Value,
) -> Result<(u32, usize, usize, &'a Dictionary), String> {
    if let Some(id) = args["id"].as_str() {
        let mut matches = Vec::new();
        for (page_no, page) in pdf.get_pages() {
            for (index, entry) in annots(pdf, page)?.into_iter().enumerate() {
                let Some(reference) = entry.as_reference().ok() else {
                    continue;
                };
                let Ok(annot) = pdf.get_dictionary(reference) else {
                    continue;
                };
                if annot
                    .get(b"NM")
                    .ok()
                    .and_then(|value| lopdf::decode_text_string(value).ok())
                    .as_deref()
                    == Some(id)
                {
                    matches.push((page_no, index + 1, index, annot));
                }
            }
        }
        return match matches.as_slice() {
            [value] => Ok(*value),
            [] => Err("no comment has that id".into()),
            _ => Err("more than one comment has that id; pass page and index".into()),
        };
    }
    let page_no = get::<u32>(args, "page")?;
    let index = get::<usize>(args, "index")?;
    let page = page(pdf, page_no)?;
    let object = index.checked_sub(1).ok_or("invalid comment index")?;
    let entries = annots(pdf, page)?;
    let reference = entries
        .get(object)
        .ok_or("comment index not present")?
        .as_reference()
        .map_err(explain)?;
    Ok((
        page_no,
        index,
        object,
        pdf.get_dictionary(reference).map_err(explain)?,
    ))
}

fn signature_pixels(pdf: &Document, stream: &Stream) -> Result<RgbaImage, String> {
    let dimension = |key| {
        stream
            .dict
            .get(key)
            .and_then(Object::as_i64)
            .ok()
            .and_then(|value| u32::try_from(value).ok())
    };
    let (w, h) = (
        dimension(b"Width").ok_or("missing image width")?,
        dimension(b"Height").ok_or("missing image height")?,
    );
    let count = (w as usize)
        .checked_mul(h as usize)
        .filter(|&count| count <= 4_000_000)
        .ok_or("signature image exceeds its pixel budget")?;
    let rgb = stream
        .get_plain_content_with_limit(count * 3)
        .map_err(explain)?;
    if rgb.len() != count * 3 {
        return Err("invalid signature color plane".into());
    }
    let alpha = if let Ok(mask) = stream
        .dict
        .get_deref(b"SMask", pdf)
        .and_then(Object::as_stream)
    {
        let alpha = mask.get_plain_content_with_limit(count).map_err(explain)?;
        if alpha.len() != count {
            return Err("invalid signature alpha plane".into());
        }
        alpha
    } else {
        vec![255; count]
    };
    let pixels = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(alpha)
        .flat_map(|(rgb, a)| [rgb[0], rgb[1], rgb[2], a])
        .collect();
    RgbaImage::from_raw(w, h, pixels).ok_or_else(|| "invalid embedded signature".into())
}

struct PrintLabel {
    x: f32,
    y: f32,
    size: f32,
    text: String,
    width: f32,
}

struct Proposal {
    rect: [f32; 4],
    name: String,
    kind: &'static str,
}

fn detection_page(pdf: &Document, id: ObjectId) -> Result<Vec<Proposal>, String> {
    let bytes = pdf
        .get_page_content_with_limit(id, 16 * 1024 * 1024)
        .map_err(explain)?;
    let content = Content::decode(&bytes).map_err(explain)?;
    let fonts = pdf.get_page_fonts(id).map_err(explain)?;
    let mut labels = Vec::new();
    let mut shapes = Vec::<[f32; 4]>::new();
    let mut lines = Vec::<[f32; 3]>::new();
    let (mut x, mut y, mut size, mut courier) = (0., 0., 0., false);
    let mut from = None::<[f32; 2]>;
    let mut pending = Vec::new();
    for op in content.operations {
        match op.operator.as_str() {
            "BT" => {
                x = 0.;
                y = 0.;
            }
            "Tf" => {
                let font = op
                    .operands
                    .first()
                    .and_then(|value| value.as_name().ok())
                    .and_then(|key| fonts.get(key))
                    .and_then(|dict| dict.get(b"BaseFont").and_then(Object::as_name).ok());
                courier = font == Some(b"Courier");
                size = op
                    .operands
                    .get(1)
                    .and_then(|value| value.as_float().ok())
                    .unwrap_or_default();
            }
            "Td" => {
                let [dx, dy] = floats(&op.operands)?;
                x += dx;
                y += dy;
            }
            "Tm" => {
                let [a, b, c, d, px, py] = floats(&op.operands)?;
                if [a, b, c, d] != [1., 0., 0., 1.] {
                    return Err("transformed printed text detection is unavailable".into());
                }
                x = px;
                y = py;
            }
            "Tj" if size > 0. => {
                let bytes = op
                    .operands
                    .first()
                    .and_then(|o| o.as_str().ok())
                    .ok_or("invalid printed form label")?;
                let value = Document::decode_text(
                    &lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding"),
                    bytes,
                )
                .map_err(explain)?;
                let width = if courier {
                    size * 0.6 * value.chars().count() as f32
                } else {
                    approx_width(&value, size)
                };
                labels.push(PrintLabel {
                    x,
                    y,
                    size,
                    text: value,
                    width,
                });
            }
            "m" => from = Some(floats(&op.operands)?),
            "l" => {
                let [bx, by] = floats(&op.operands)?;
                if let Some([ax, ay]) = from
                    && (by - ay).abs() < 0.2
                    && (bx - ax).abs() >= 35.
                {
                    pending.push([ax.min(bx), ay, (ax - bx).abs(), 0.0]);
                }
                from = Some([bx, by]);
            }
            "re" => pending.push(floats(&op.operands)?),
            "S" | "s" | "B" | "b" | "B*" | "b*" => {
                for shape in pending.drain(..) {
                    if shape[3] == 0. {
                        lines.push([shape[0], shape[1], shape[2]]);
                    } else {
                        shapes.push(shape);
                    }
                }
                from = None;
            }
            "n" | "f" | "f*" => {
                pending.clear();
                from = None;
            }
            "cm" => {
                let numbers: [f32; 6] = floats(&op.operands)?;
                if numbers != [1., 0., 0., 1., 0., 0.] {
                    return Err("transformed form detection is unavailable".into());
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    let label_for = |left: f32, baseline: f32, right: bool| {
        labels
            .iter()
            .filter(|label| {
                (label.y - baseline).abs() <= 8.0
                    && if right {
                        label.x >= left && label.x - left <= 70.
                    } else {
                        label.x + label.width <= left + 3. && left - label.x - label.width < 80.
                    }
            })
            .min_by(|a, b| {
                let distance = |label: &PrintLabel| {
                    (if right {
                        label.x - left
                    } else {
                        left - label.x - label.width
                    })
                    .abs()
                };
                distance(a).total_cmp(&distance(b))
            })
            .map(|label| tidy_label(&label.text))
            .filter(|name| !name.is_empty())
    };
    for label in &labels {
        let Some(begin) = label.text.find("___") else {
            continue;
        };
        let prefix = &label.text[..begin];
        let span = label.text[begin..]
            .bytes()
            .take_while(|&byte| byte == b'_')
            .count();
        let advance = label.width / (label.text.chars().count().max(1) as f32);
        let x = label.x + prefix.chars().count() as f32 * advance;
        let name = tidy_label(prefix);
        let kind = if name.to_lowercase().contains("signature") {
            "signature"
        } else {
            "text"
        };
        found.push(Proposal {
            name,
            kind,
            rect: [
                x,
                label.y - label.size * 0.2,
                x + span as f32 * advance,
                label.y + label.size * 1.2,
            ],
        });
    }
    for [x, y, width] in lines {
        let name = label_for(x, y, false).unwrap_or_default();
        let kind = if name.to_lowercase().contains("signature") {
            "signature"
        } else {
            "text"
        };
        found.push(Proposal {
            name,
            kind,
            rect: [x, y + 1., x + width, y + 17.],
        });
    }
    for [x, y, w, h] in shapes {
        if !(5.0..=500.).contains(&w) || !(5.0..=120.).contains(&h) {
            continue;
        }
        let is_check = w < 19. && h < 19. && (w - h).abs() < 2.;
        if is_check {
            let name = label_for(x + w, y, true).unwrap_or_default();
            found.push(Proposal {
                name,
                kind: "checkbox",
                rect: [x, y, x + w, y + h],
            });
        } else if w > 22.
            && h > 9.
            && !labels.iter().any(|label| {
                label.x >= x + 1.
                    && label.x + label.width <= x + w - 1.
                    && label.y > y
                    && label.y < y + h
            })
        {
            let name = label_for(x, y, false).unwrap_or_default();
            found.push(Proposal {
                name,
                kind: "text",
                rect: [x + 1., y + 1., x + w - 1., y + h - 1.],
            });
        }
    }
    found.sort_by(|a, b| {
        b.rect[1]
            .total_cmp(&a.rect[1])
            .then(a.rect[0].total_cmp(&b.rect[0]))
    });
    Ok(found)
}

fn tidy_label(text: &str) -> String {
    text.trim()
        .trim_end_matches([':', '_', '–', '-'])
        .trim()
        .chars()
        .take(80)
        .collect()
}

fn detect(pdf: &mut Document, args: &Value, add: bool) -> Result<Value, String> {
    let page_map = pdf.get_pages();
    let chosen: BTreeSet<u32> = if args["pages"].is_array() {
        get(args, "pages")?
    } else {
        page_map.keys().copied().collect()
    };
    if chosen.is_empty() || chosen.iter().any(|page| !page_map.contains_key(page)) {
        return Err("invalid field detection pages".into());
    }
    let doc = args["doc"].as_u64().ok_or("invalid document id")?;
    let mut seen = BTreeMap::<String, u32>::new();
    let mut output = Vec::new();
    for number in chosen {
        let id = page_map[&number];
        let frame = bounds(pdf, id)?;
        for proposal in detection_page(pdf, id)? {
            let key = if proposal.name.is_empty() {
                if proposal.kind == "checkbox" {
                    "Checkbox".to_owned()
                } else {
                    "Text".to_owned()
                }
            } else {
                proposal.name.clone()
            };
            let count = seen.entry(key.clone()).or_default();
            *count += 1;
            let name = if proposal.name.is_empty() || *count > 1 {
                format!("{key}{count}")
            } else {
                key
            };
            if add {
                crate::automation::forms::change(
                    "form_add_field",
                    pdf,
                    json!({"doc":doc,"page":number,
                    "name":name,"type":proposal.kind,"rect":native_to_display(proposal.rect,frame)}),
                )?;
            }
            let coordinates = proposal.rect.map(|x| (f64::from(x) * 100.0).round() * 0.01);
            output.push(json!({"page":number,"kind":proposal.kind,"name":name,"rect":coordinates}));
        }
    }
    Ok(json!({"fields":output}))
}

pub(crate) fn flatten(pdf: &mut Document) -> Result<(), String> {
    for page in pdf.get_pages().into_values() {
        let entries = annots(pdf, page)?;
        let mut remaining = Vec::new();
        let mut appearances = Vec::new();
        for entry in entries {
            let annot = pdf
                .dereference(&entry)
                .and_then(|(_, value)| value.as_dict())
                .map_err(explain)?;
            if annot.get(FILL_SIGN).and_then(Object::as_bool).ok() != Some(true) {
                remaining.push(entry);
                continue;
            }
            let placement = annot
                .get(b"Rect")
                .and_then(Object::as_array)
                .map_err(explain)?;
            let [x, y, ..] = floats::<4>(placement)?;
            let form = annot
                .get_deref(b"AP", pdf)
                .and_then(Object::as_dict)
                .and_then(|value| value.get(b"N"))
                .map_err(explain)?
                .clone();
            appearances.push((x, y, form));
        }
        if appearances.is_empty() {
            continue;
        }
        let info = crate::pdf::Summary { document: pdf };
        let mut resources = info
            .inherited(page, b"Resources")
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        let mut xobjects = resources
            .get_deref(b"XObject", pdf)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        let mut appended = String::new();
        use std::fmt::Write as _;
        for (x, y, form) in appearances {
            let name = (0..20_000)
                .map(|i| format!("SkafFillMark{i}"))
                .find(|name| !xobjects.has(name.as_bytes()))
                .ok_or("flattened appearance resource limit exceeded")?;
            xobjects.set(name.as_bytes(), form);
            let _ = writeln!(appended, "q 1 0 0 1 {x:.5} {y:.5} cm /{name} Do Q");
        }
        let contents = pdf
            .get_dictionary(page)
            .map_err(explain)?
            .get(b"Contents")
            .ok();
        let mut contents = match contents {
            Some(value) => match pdf.dereference(value).map_err(explain)?.1 {
                Object::Array(values) => values.clone(),
                Object::Stream(_) => vec![value.clone()],
                Object::Null => Vec::new(),
                _ => return Err("invalid page content streams".into()),
            },
            None => Vec::new(),
        };
        if !contents.is_empty() {
            let begin = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
            let end = pdf.add_object(Stream::new(Dictionary::new(), b"Q\n".to_vec()));
            contents.insert(0, Object::Reference(begin));
            contents.push(Object::Reference(end));
        }
        let stamp = pdf.add_object(Stream::new(Dictionary::new(), appended.into_bytes()));
        contents.push(Object::Reference(stamp));
        resources.set("XObject", xobjects);
        let target = pdf.get_dictionary_mut(page).map_err(explain)?;
        target.set("Contents", contents);
        target.set("Resources", resources);
        target.set("Annots", remaining);
    }
    Ok(())
}
