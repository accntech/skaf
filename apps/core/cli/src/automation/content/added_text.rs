use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream, dictionary};
use serde::Deserialize;
use serde_json::{Value, json};

const MARKER: &[u8] = b"SkafStandaloneAddedText";
const MAX_TEXT_BYTES: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    text: String,
    at: Option<[f32; 2]>,
    rect: Option<[f32; 4]>,
    width: Option<f32>,
    size: Option<f32>,
    font: Option<Font>,
    bold: Option<bool>,
    italic: Option<bool>,
    color: Option<String>,
    gray: Option<f32>,
    cmyk: Option<[f32; 4]>,
    char_spacing: Option<f32>,
    align: Option<Align>,
    aligns: Option<Vec<Option<Align>>>,
}

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Font {
    #[default]
    Helvetica,
    Times,
    Courier,
}

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
    Inherit,
}

pub(crate) fn schema() -> Value {
    let index = json!({"type":"integer","minimum":1});
    let number = json!({"type":"number"});
    let boolean = json!({"type":"boolean"});
    let point = |count| json!({"type":"array","minItems":count,"maxItems":count,"items":number});
    json!({
        "align":{"type":"string","enum":["left","center","right","justify"]},
        "aligns":{"type":"array","maxItems":4096,"items":{"type":"string",
            "enum":["left","center","right","justify","inherit"]}},
        "at":point(2), "bold":boolean, "italic":boolean,
        "char_spacing":{"type":"number","minimum":-500,"maximum":500},
        "cmyk":{"type":"array","minItems":4,"maxItems":4,
            "items":{"type":"number","minimum":0,"maximum":1}},
        "color":{"type":"string"}, "doc":index, "page":index,
        "font":{"type":"string","enum":["helvetica","times","courier"]},
        "gray":{"type":"number","minimum":0,"maximum":1},
        "rect":point(4), "size":{"type":"number","minimum":1,"maximum":500},
        "text":{"type":"string","minLength":1}, "width":{"type":"number","exclusiveMinimum":0}
    })
}

pub(crate) struct Change {
    page: ObjectId,
    resources_before: Option<Object>,
    contents_before: Option<Object>,
    resources_after: Dictionary,
    contents_after: Vec<Object>,
    font: (ObjectId, Object),
    stream: (ObjectId, Object),
    isolation: Option<[ObjectId; 2]>,
}

impl Change {
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        let page = pdf
            .get_dictionary_mut(self.page)
            .map_err(|error| error.to_string())?;
        if forward {
            page.set("Resources", self.resources_after.clone());
            page.set("Contents", self.contents_after.clone());
            pdf.objects.insert(self.font.0, self.font.1.clone());
            pdf.objects.insert(self.stream.0, self.stream.1.clone());
            if let Some([start, end]) = self.isolation {
                pdf.objects.insert(
                    start,
                    Object::Stream(Stream::new(Dictionary::new(), b"q\n".to_vec())),
                );
                pdf.objects.insert(
                    end,
                    Object::Stream(Stream::new(Dictionary::new(), b"Q\n".to_vec())),
                );
            }
        } else {
            restore(page, "Resources", self.resources_before.as_ref());
            restore(page, "Contents", self.contents_before.as_ref());
            pdf.objects.remove(&self.font.0);
            pdf.objects.remove(&self.stream.0);
            if let Some(ids) = self.isolation {
                for id in ids {
                    pdf.objects.remove(&id);
                }
            }
        }
        Ok(())
    }
}

fn restore(page: &mut Dictionary, key: &str, before: Option<&Object>) {
    if let Some(before) = before {
        page.set(key, before.clone());
    } else {
        page.remove(key.as_bytes());
    }
}

pub(crate) fn add(pdf: &mut Document, args: Value) -> Result<(usize, Change), String> {
    let args: Args =
        serde_json::from_value(args).map_err(|error| format!("page_add_text: {error}"))?;
    let page = page_id(pdf, args.page)?;
    let inspect = crate::pdf::Summary { document: pdf };
    let number = |key: &[u8], fallback: i64| {
        inspect
            .inherited(page, key)
            .map(Object::as_i64)
            .unwrap_or(Ok(fallback))
    };
    let rectangle = |key| -> Option<[f32; 4]> {
        let values = inspect.inherited(page, key)?.as_array().ok()?;
        let [left, bottom, right, top] = values.as_slice() else {
            return None;
        };
        Some([
            left.as_float().ok()?,
            bottom.as_float().ok()?,
            right.as_float().ok()?,
            top.as_float().ok()?,
        ])
    };
    let media = rectangle(b"MediaBox").ok_or("page_add_text: invalid media box")?;
    if number(b"Rotate", 0)
        .ok()
        .map(|rotation| rotation.rem_euclid(360))
        != Some(0)
        || inspect
            .inherited(page, b"UserUnit")
            .is_some_and(|unit| unit.as_float().ok() != Some(1.0))
        || (inspect.inherited(page, b"CropBox").is_some() && rectangle(b"CropBox") != Some(media))
        || media[0] != 0.0
        || media[1] != 0.0
        || media[2] <= 0.0
        || media[3] <= 0.0
    {
        return Err(
            "page_add_text requires an unrotated page with an unshifted, uncropped media box"
                .into(),
        );
    }
    let size = args.size.unwrap_or(12.0);
    let spacing = args.char_spacing.unwrap_or(0.0);
    if !(1.0..=500.0).contains(&size) || !(-500.0..=500.0).contains(&spacing) {
        return Err("page_add_text: invalid size or spacing".into());
    }
    let (x, y, width) = match (args.rect, args.at) {
        (Some([x0, y0, x1, y1]), _) => (x0.min(x1), y0.min(y1), (x1 - x0).abs()),
        (None, Some([x, y])) => (x, y, args.width.unwrap_or(200.0)),
        _ => return Err("set the top-left position with at=[x, y] or supply rect".into()),
    };
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || width <= 0.0
        || [x.abs(), y.abs(), width]
            .iter()
            .any(|&value| value > 100_000.0)
    {
        return Err("page_add_text: invalid placement".into());
    }
    if args.text.is_empty()
        || args.text.len() > MAX_TEXT_BYTES
        || args.aligns.as_ref().is_some_and(|value| value.len() > 4096)
    {
        return Err("page_add_text: text or alignment exceeds supported bounds".into());
    }

    let page_dictionary = pdf
        .get_dictionary(page)
        .map_err(|error| error.to_string())?;
    let resources_before = page_dictionary.get(b"Resources").ok().cloned();
    let contents_before = page_dictionary.get(b"Contents").ok().cloned();
    let mut resources_after = match inspect.inherited(page, b"Resources") {
        Some(resources) => resources
            .as_dict()
            .map_err(|error| error.to_string())?
            .clone(),
        None => Dictionary::new(),
    };
    let mut fonts = match resources_after.get(b"Font") {
        Ok(fonts) => pdf
            .dereference(fonts)
            .map_err(|error| error.to_string())?
            .1
            .as_dict()
            .map_err(|error| error.to_string())?
            .clone(),
        Err(_) => Dictionary::new(),
    };
    let mut contents_after = streams(pdf, contents_before.as_ref())?;
    let index = contents_after
        .iter()
        .filter_map(|object| crate::automation::pages::edit::added_item_index(pdf, object))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("page_add_text: too many items")?;
    let font = args.font.unwrap_or_default();
    let font_name = font.name(args.bold.unwrap_or(false), args.italic.unwrap_or(false));
    let resource_name = (1..=20_000)
        .map(|n| format!("SkafStandaloneText{n}"))
        .find(|name| !fonts.has(name.as_bytes()))
        .ok_or("page_add_text: font resource limit exceeded")?;
    let (drawing, rows) = draw(
        &args,
        font,
        resource_name.as_bytes(),
        x,
        media[3] - y,
        width,
        size,
        spacing,
    )?;
    let mut appearance = json!({
        "type":"text", "text":args.text, "font":font, "bold":args.bold.unwrap_or(false),
        "italic":args.italic.unwrap_or(false), "size":size, "char_spacing":spacing,
        "rect":[x,y,x+width,y+rows as f32*size*1.2],
        "align":args.align.unwrap_or_default(), "aligns":args.aligns,
    });
    if args.color.is_some() {
        let rgb = paint(&args)?.operands;
        let [r, g, b] = rgb.as_slice() else {
            return Err("invalid text color".into());
        };
        let channel = |value: &Object| (value.as_float().unwrap_or_default() * 255.0).round() as u8;
        appearance["color"] = json!(format!(
            "#{:02x}{:02x}{:02x}",
            channel(r),
            channel(g),
            channel(b)
        ));
    }
    if let Some(gray) = args.gray {
        appearance["gray"] = json!(gray);
    }
    if let Some(cmyk) = args.cmyk {
        appearance["cmyk"] = json!(cmyk);
    }
    let mut stream = Stream::new(
        dictionary! {
            MARKER => i64::from(index),
            "SkafStandaloneAddedStyle" => Object::string_literal(appearance.to_string()),
        },
        drawing,
    );
    stream.compress().map_err(|error| error.to_string())?;
    let font_id = pdf.new_object_id();
    let stream_id = pdf.new_object_id();
    let isolation = if index == 1 && !contents_after.is_empty() {
        let start = pdf.new_object_id();
        let end = pdf.new_object_id();
        contents_after.insert(0, Object::Reference(start));
        contents_after.push(Object::Reference(end));
        Some([start, end])
    } else {
        None
    };
    fonts.set(resource_name.as_bytes(), font_id);
    resources_after.set("Font", fonts);
    contents_after.push(Object::Reference(stream_id));
    let change = Change {
        page,
        resources_before,
        contents_before,
        resources_after,
        contents_after,
        font: (
            font_id,
            Object::Dictionary(dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => font_name, "Encoding" => "WinAnsiEncoding",
            }),
        ),
        stream: (stream_id, Object::Stream(stream)),
        isolation,
    };
    change.apply(pdf, true)?;
    Ok((index as usize, change))
}

pub(crate) fn suppress(pdf: &mut Document, page: u32, index: u32) -> Result<(), String> {
    let page = page_id(pdf, page)?;
    let dictionary = pdf
        .get_dictionary(page)
        .map_err(|error| error.to_string())?;
    let mut contents = streams(pdf, dictionary.get(b"Contents").ok())?;
    let position = contents
        .iter()
        .position(|stream| item_index(pdf, stream) == Some(index))
        .ok_or("Select an added text item to edit")?;
    contents.remove(position);
    pdf.get_dictionary_mut(page)
        .map_err(|error| error.to_string())?
        .set("Contents", contents);
    Ok(())
}

fn page_id(pdf: &Document, page: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

fn streams(pdf: &Document, contents: Option<&Object>) -> Result<Vec<Object>, String> {
    let Some(contents) = contents else {
        return Ok(Vec::new());
    };
    let (_, resolved) = pdf
        .dereference(contents)
        .map_err(|error| error.to_string())?;
    if let Object::Array(array) = resolved {
        Ok(array.clone())
    } else if matches!(resolved, Object::Stream(_)) && matches!(contents, Object::Reference(_)) {
        Ok(vec![contents.clone()])
    } else {
        Err("page_add_text: unsupported page content representation".into())
    }
}

fn item_index(pdf: &Document, object: &Object) -> Option<u32> {
    let (_, stream) = pdf.dereference(object).ok()?;
    let index = stream
        .as_stream()
        .ok()?
        .dict
        .get(MARKER)
        .ok()?
        .as_i64()
        .ok()?;
    u32::try_from(index).ok().filter(|index| *index > 0)
}

impl Font {
    fn name(self, bold: bool, italic: bool) -> &'static str {
        match (self, bold, italic) {
            (Self::Helvetica, false, false) => "Helvetica",
            (Self::Helvetica, true, false) => "Helvetica-Bold",
            (Self::Helvetica, false, true) => "Helvetica-Oblique",
            (Self::Helvetica, true, true) => "Helvetica-BoldOblique",
            (Self::Times, false, false) => "Times-Roman",
            (Self::Times, true, false) => "Times-Bold",
            (Self::Times, false, true) => "Times-Italic",
            (Self::Times, true, true) => "Times-BoldItalic",
            (Self::Courier, false, false) => "Courier",
            (Self::Courier, true, false) => "Courier-Bold",
            (Self::Courier, false, true) => "Courier-Oblique",
            (Self::Courier, true, true) => "Courier-BoldOblique",
        }
    }

    fn estimate(self, s: &str, size: f32, spacing: f32) -> f32 {
        s.chars()
            .map(|character| {
                let units = if matches!(self, Self::Courier) {
                    600
                } else {
                    match character {
                        ' ' | 'i' | 'l' | 'I' | '!' | '.' | ',' | '\'' => 278,
                        'w' | 'm' | 'M' | 'W' | '@' => 833,
                        'A'..='Z' => 672,
                        _ => 556,
                    }
                };
                units as f32 * size / 1000.0 + spacing
            })
            .sum()
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    args: &Args,
    font: Font,
    resource: &[u8],
    x: f32,
    top: f32,
    width: f32,
    size: f32,
    spacing: f32,
) -> Result<(Vec<u8>, usize), String> {
    let mut operations = vec![
        Operation::new("q", vec![]),
        paint(args)?,
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec![Object::Name(resource.to_vec()), size.into()]),
        Operation::new("Tc", vec![spacing.into()]),
    ];
    let coding = Encoding::SimpleEncoding(b"WinAnsiEncoding");
    let mut row = 0;
    for (number, paragraph) in args
        .text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .enumerate()
    {
        let paragraph = paragraph.replace('\t', "    ");
        let placement = args
            .aligns
            .as_ref()
            .and_then(|aligns| aligns.get(number))
            .copied()
            .flatten()
            .filter(|alignment| !matches!(alignment, Align::Inherit))
            .or(args.align)
            .unwrap_or_default();
        let mut lines = Vec::new();
        let mut start = 0;
        let mut last_space = None;
        let mut estimate = 0.0;
        for (offset, c) in paragraph.char_indices() {
            let advance = font.estimate(&paragraph[offset..offset + c.len_utf8()], size, spacing);
            if offset > start && (estimate + advance) > width {
                if let Some(split) = last_space.filter(|&split| split > start) {
                    lines.push(paragraph[start..split].trim_end());
                    start = split + 1;
                    estimate = font.estimate(&paragraph[start..offset], size, spacing);
                } else {
                    lines.push(&paragraph[start..offset]);
                    start = offset;
                    estimate = 0.0;
                }
                last_space = None;
            }
            if c == ' ' {
                last_space = Some(offset);
            }
            estimate += advance;
        }
        lines.push(&paragraph[start..]);
        for (i, line) in lines.iter().enumerate() {
            let written = Document::encode_text(&coding, line);
            if !matches!(Document::decode_text(&coding,&written).as_deref(), Ok(decoded) if decoded == *line)
            {
                return Err(
                    "page_add_text: text contains characters outside the current WinAnsi fonts"
                        .into(),
                );
            }
            let extra = (width - font.estimate(line, size, spacing)).max(0.0);
            let offset = match placement {
                Align::Center => extra / 2.0,
                Align::Right => extra,
                _ => 0.0,
            };
            let spaces = line.bytes().filter(|&b| b == b' ').count();
            let word = if matches!(placement, Align::Justify) && i + 1 < lines.len() && spaces > 0 {
                extra / spaces as f32
            } else {
                0.0
            };
            operations.push(Operation::new("Tw", vec![word.into()]));
            operations.push(Operation::new(
                "Tm",
                vec![
                    1.into(),
                    0.into(),
                    0.into(),
                    1.into(),
                    (x + offset).into(),
                    (top - (0.95 + row as f32 * 1.2) * size).into(),
                ],
            ));
            operations.push(Operation::new("Tj", vec![Object::string_literal(written)]));
            row += 1;
        }
    }
    operations.extend([Operation::new("ET", vec![]), Operation::new("Q", vec![])]);
    Content { operations }
        .encode()
        .map(|bytes| (bytes, row))
        .map_err(|error| error.to_string())
}

fn paint(args: &Args) -> Result<Operation, String> {
    let valid = |color: &[f32]| color.iter().all(|v| (0.0..=1.0).contains(v));
    match (&args.color, args.gray, args.cmyk) {
        (None, None, None) => Ok(Operation::new("g", vec![0.into()])),
        (Some(color), None, None) => {
            let rgb = match color.to_ascii_lowercase().as_str() {
                "black" => [0, 0, 0],
                "white" => [255, 255, 255],
                "red" => [255, 0, 0],
                "green" => [0, 128, 0],
                "blue" => [0, 0, 255],
                "yellow" => [255, 255, 0],
                "cyan" => [0, 255, 255],
                "magenta" => [255, 0, 255],
                "gray" | "grey" => [128, 128, 128],
                hex if hex.is_ascii() && hex.len() == 7 && hex.starts_with('#') => [
                    u8::from_str_radix(&hex[1..3], 16).map_err(|_| "invalid RGB color")?,
                    u8::from_str_radix(&hex[3..5], 16).map_err(|_| "invalid RGB color")?,
                    u8::from_str_radix(&hex[5..7], 16).map_err(|_| "invalid RGB color")?,
                ],
                _ => return Err("unsupported RGB color".into()),
            };
            Ok(Operation::new(
                "rg",
                rgb.into_iter()
                    .map(|v| (f32::from(v) / 255.0).into())
                    .collect(),
            ))
        }
        (None, Some(gray), None) if valid(&[gray]) => Ok(Operation::new("g", vec![gray.into()])),
        (None, None, Some(cmyk)) if valid(&cmyk) => Ok(Operation::new(
            "k",
            cmyk.into_iter().map(Object::from).collect(),
        )),
        _ => Err("choose one valid color, gray, or cmyk value".into()),
    }
}
