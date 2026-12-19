use std::io::Cursor;
use std::path::Path;

use image::{ImageFormat, ImageReader, Limits};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream, dictionary, text_string};
use serde::Deserialize;
use serde_json::{Value, json};

const PAGE_LIMIT: usize = 10_000;
const TEXT_BYTES_LIMIT: usize = 2 * 1024 * 1024;
const IMAGE_PIXELS_LIMIT: u64 = 32_000_000;
const LETTER: [f32; 2] = [612.0, 792.0];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    from: Source,
    name: Option<String>,
    width: Option<f32>,
    height: Option<f32>,
    pages: Option<usize>,
    text: Option<String>,
    path: Option<String>,
    paths: Option<Vec<String>>,
    dpi: Option<f32>,
    page_size: Option<Paper>,
    page_turn: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Blank,
    Text,
    Images,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Paper {
    Name(String),
    Dimensions([f32; 2]),
}

pub(crate) fn schema() -> Value {
    json!({
        "from":{"type":"string","enum":["blank","images","text"]},
        "dpi":{"type":"number","minimum":1,"maximum":1200},
        "height":{"type":"number","minimum":3},
        "name":{"type":"string"},
        "page_size":{"type":["string","array"],"minItems":2,"maxItems":2,
            "items":{"type":"number","minimum":3,"maximum":14400}},
        "page_turn":{"type":"boolean"},
        "pages":{"type":"integer","minimum":1,"maximum":10000},
        "path":{"type":"string"},
        "paths":{"type":"array","minItems":1,"items":{"type":"string"}},
        "text":{"type":"string"},
        "width":{"type":"number","minimum":3}
    })
}

pub(crate) fn make(
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Document, String), String> {
    let args: Args =
        serde_json::from_value(args).map_err(|error| format!("doc_create: {error}"))?;
    let mut pdf = NewPdf::new();
    let fallback = match args.from {
        Source::Blank => {
            let size = validate_size([
                args.width.unwrap_or(LETTER[0]),
                args.height.unwrap_or(LETTER[1]),
            ])?;
            let count = args.pages.unwrap_or(1).max(1);
            if count > PAGE_LIMIT {
                return Err("Check the page dimensions and number of pages".into());
            }
            for _ in 0..count {
                pdf.page(size, Dictionary::new(), None);
            }
            "Untitled.pdf".into()
        }
        Source::Text => {
            let (content, filename) = if let Some(text) = args.text {
                (text, "Text.pdf".into())
            } else if let Some(path) = args.path {
                let path = Path::new(&path);
                let bytes = read(path)?;
                let content = String::from_utf8(bytes)
                    .map_err(|_| format!("{}: the text file is not UTF-8", path.display()))?;
                (content, named_pdf(path, "Text.pdf"))
            } else {
                return Err("provide text directly or specify its input path".into());
            };
            pdf.set_generated_metadata(&filename);
            text_pages(&mut pdf, &content)?;
            filename
        }
        Source::Images => {
            let paths = args
                .paths
                .ok_or_else(|| String::from("missing argument paths"))?;
            if paths.is_empty() || paths.len() > PAGE_LIMIT {
                return Err("invalid image count".into());
            }
            let dpi = args.dpi;
            if dpi.is_some_and(|dpi| !(1.0..=1200.0).contains(&dpi)) {
                return Err("invalid image DPI".into());
            }
            let paper = args.page_size.map(paper_size).transpose()?;
            let rotate_paper = args.page_turn.unwrap_or(true);
            let mut remaining_pixels = IMAGE_PIXELS_LIMIT * 4;
            for path in &paths {
                let path = Path::new(path);
                let image = read(path)?;
                image_page(
                    &mut pdf,
                    &image,
                    dpi,
                    paper,
                    rotate_paper,
                    &mut remaining_pixels,
                )
                .map_err(|error| format!("{}: {error}", path.display()))?;
            }
            let filename = if paths.len() == 1 {
                named_pdf(Path::new(&paths[0]), "Images.pdf")
            } else {
                "Images.pdf".into()
            };
            pdf.set_generated_metadata(&filename);
            filename
        }
    };
    Ok((pdf.finish(), args.name.unwrap_or(fallback)))
}

fn named_pdf(path: &Path, fallback: &str) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map_or_else(|| fallback.into(), |stem| format!("{stem}.pdf"))
}

struct NewPdf {
    document: Document,
    page_tree: ObjectId,
    pages: Vec<Object>,
}

impl NewPdf {
    fn new() -> Self {
        let mut document = Document::with_version("1.7");
        let page_tree = document.new_object_id();
        Self {
            document,
            page_tree,
            pages: Vec::new(),
        }
    }

    fn page(
        &mut self,
        [width, height]: [f32; 2],
        resources: Dictionary,
        contents: Option<ObjectId>,
    ) {
        let mut page = dictionary! {
            "Type" => "Page", "Parent" => self.page_tree,
            "MediaBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Resources" => resources,
        };
        if let Some(contents) = contents {
            page.set("Contents", contents);
        }
        let id = self.document.add_object(page);
        self.pages.push(Object::Reference(id));
    }

    fn finish(mut self) -> Document {
        self.document.objects.insert(self.page_tree, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Count" => i64::try_from(self.pages.len()).unwrap_or_default(), "Kids" => self.pages,
        }));
        let root = self
            .document
            .add_object(dictionary! {"Type" => "Catalog", "Pages" => self.page_tree});
        self.document.trailer.set("Root", root);
        self.document
    }

    fn stream(&mut self, settings: Dictionary, data: Vec<u8>) -> Result<ObjectId, String> {
        let mut stream = Stream::new(settings, data);
        stream.compress().map_err(|error| error.to_string())?;
        Ok(self.document.add_object(stream))
    }

    fn set_generated_metadata(&mut self, filename: &str) {
        let title = Path::new(filename)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(filename);
        let info = self.document.add_object(dictionary! {
            "Title" => text_string(title), "Producer" => text_string("Skaf"),
        });
        self.document.trailer.set("Info", info);
    }
}

fn text_pages(pdf: &mut NewPdf, content: &str) -> Result<(), String> {
    if content.len() > TEXT_BYTES_LIMIT {
        return Err("text exceeds the creation limit".into());
    }
    let encoding = Encoding::SimpleEncoding(b"WinAnsiEncoding");
    let font = pdf.document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    });
    let mut lines = Vec::new();
    for paragraph in content
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
    {
        let paragraph = paragraph.replace('\t', "    ");
        let mut line = String::new();
        let mut units = 0u32;
        for character in paragraph.chars() {
            let advance = match character {
                ' ' | 'i' | 'l' | 'I' | '!' | '.' | ',' | '\'' => 278,
                'w' | 'm' | 'M' | 'W' | '@' => 833,
                'A'..='Z' => 672,
                _ => 556,
            };
            if units + advance > 42_545 {
                let continuation = line
                    .rfind(' ')
                    .map(|separator| line.split_off(separator + 1));
                lines.push(std::mem::take(&mut line));
                line = continuation.unwrap_or_default();
                units = u32::try_from(line.chars().count()).unwrap_or_default() * 556;
            }
            line.push(character);
            units += advance;
        }
        lines.push(line);
    }
    for lines in lines.chunks(47) {
        let mut drawing = vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 11.into()]),
            Operation::new("TL", vec![13.75.into()]),
            Operation::new("Td", vec![72.into(), 709.into()]),
        ];
        for (index, line) in lines.iter().enumerate() {
            let bytes = Document::encode_text(&encoding, line);
            if !matches!(Document::decode_text(&encoding, &bytes).as_deref(), Ok(decoded) if decoded == line)
            {
                return Err(
                    "text contains characters outside the current Helvetica encoding".into(),
                );
            }
            if index > 0 {
                drawing.push(Operation::new("T*", vec![]));
            }
            drawing.push(Operation::new("Tj", vec![Object::string_literal(bytes)]));
        }
        drawing.push(Operation::new("ET", vec![]));
        let data = Content {
            operations: drawing,
        }
        .encode()
        .map_err(|error| error.to_string())?;
        let contents = pdf.stream(Dictionary::new(), data)?;
        pdf.page(
            LETTER,
            dictionary! {"Font" => dictionary! {"F1" => font}},
            Some(contents),
        );
    }
    Ok(())
}

fn validate_size(dimensions: [f32; 2]) -> Result<[f32; 2], String> {
    if dimensions
        .iter()
        .all(|dimension| (3.0..=14_400.0).contains(dimension))
    {
        Ok(dimensions)
    } else {
        Err("Check the page dimensions and number of pages".into())
    }
}

fn paper_size(value: Paper) -> Result<[f32; 2], String> {
    let Paper::Name(name) = value else {
        return match value {
            Paper::Dimensions(dims) => validate_size(dims),
            Paper::Name(_) => unreachable!(),
        };
    };
    let lower = name.to_ascii_lowercase();
    let inches = match lower.trim() {
        "letter" | "us letter" => [8.5, 11.0],
        "legal" | "us legal" => [8.5, 14.0],
        "tabloid" | "ledger" | "ansi b" => [11.0, 17.0],
        "ansi a" => [8.5, 11.0],
        "ansi c" => [17.0, 22.0],
        "ansi d" => [22.0, 34.0],
        "ansi e" => [34.0, 44.0],
        "arch a" => [9.0, 12.0],
        "arch b" => [12.0, 18.0],
        "arch c" => [18.0, 24.0],
        "arch d" => [24.0, 36.0],
        "arch e" => [36.0, 48.0],
        "arch e1" => [30.0, 42.0],
        "folio" => [8.5, 13.0],
        "4 x 6" | "4 x 6 in label" => [4.0, 6.0],
        "us #10 envelope" | "#10" => [4.125, 9.5],
        key => {
            let mm: [f32; 2] = match key {
                "a0" => [841.0, 1189.0],
                "a1" => [594.0, 841.0],
                "a2" => [420.0, 594.0],
                "a3" => [297.0, 420.0],
                "a4" => [210.0, 297.0],
                "a5" => [148.0, 210.0],
                "a6" => [105.0, 148.0],
                "f4" => [210.0, 330.0],
                _ => return Err(format!("unknown paper {name:?}")),
            };
            return Ok(mm.map(|length| (length * 7200.0 / 25.4).round() / 100.0));
        }
    };
    Ok(inches.map(|length| length * 72.0))
}

fn image_page(
    pdf: &mut NewPdf,
    bytes: &[u8],
    dpi: Option<f32>,
    paper: Option<[f32; 2]>,
    rotate_paper: bool,
    remaining_pixels: &mut u64,
) -> Result<(), String> {
    let reader = || {
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|error| error.to_string())
    };
    let mut decoder = reader()?;
    let format = decoder
        .format()
        .ok_or_else(|| String::from("could not recognize image format"))?;
    let (width, height) = reader()?
        .into_dimensions()
        .map_err(|error| error.to_string())?;
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > IMAGE_PIXELS_LIMIT || pixels > *remaining_pixels {
        return Err("image exceeds the creation pixel limit".into());
    }
    *remaining_pixels -= pixels;
    let mut limits = Limits::default();
    limits.max_image_width = Some(32_000);
    limits.max_image_height = Some(32_000);
    limits.max_alloc = Some(IMAGE_PIXELS_LIMIT * 12);
    decoder.limits(limits);
    let decoded = decoder.decode().map_err(|error| error.to_string())?;
    let alpha = decoded.color().has_alpha().then(|| {
        decoded
            .to_rgba8()
            .pixels()
            .map(|pixel| pixel[3])
            .collect::<Vec<_>>()
    });
    let mut settings = dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(width),
        "Height" => i64::from(height), "BitsPerComponent" => 8, "ColorSpace" => "DeviceRGB",
    };
    if let Some(alpha) = alpha.filter(|alpha| alpha.iter().any(|&value| value != 255)) {
        let mask = pdf.stream(dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(width),
            "Height" => i64::from(height), "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray",
        }, alpha)?;
        settings.set("SMask", mask);
    }
    let image = pdf.stream(settings, decoded.into_rgb8().into_raw())?;
    let resolution = dpi
        .map(|dpi| [dpi; 2])
        .or_else(|| image_density(format, bytes))
        .unwrap_or([72.0; 2]);
    let [natural_w, natural_h] = [
        width as f32 * 72.0 / resolution[0],
        height as f32 * 72.0 / resolution[1],
    ];
    let [mut page_w, mut page_h] = paper.unwrap_or([natural_w, natural_h]);
    if paper.is_some() && rotate_paper && (page_w > page_h) != (natural_w > natural_h) {
        std::mem::swap(&mut page_w, &mut page_h);
    }
    let [page_w, page_h] = validate_size([page_w, page_h])?;
    let scale = (page_w / natural_w).min(page_h / natural_h);
    let (draw_w, draw_h) = (natural_w * scale, natural_h * scale);
    let contents = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new(
                "cm",
                vec![
                    draw_w.into(),
                    0.into(),
                    0.into(),
                    draw_h.into(),
                    ((page_w - draw_w) / 2.0).into(),
                    ((page_h - draw_h) / 2.0).into(),
                ],
            ),
            Operation::new("Do", vec!["Im1".into()]),
            Operation::new("Q", vec![]),
        ],
    }
    .encode()
    .map_err(|error| error.to_string())?;
    let contents = pdf.stream(Dictionary::new(), contents)?;
    pdf.page(
        [page_w, page_h],
        dictionary! {"XObject" => dictionary! {"Im1" => image}},
        Some(contents),
    );
    Ok(())
}

fn image_density(format: ImageFormat, bytes: &[u8]) -> Option<[f32; 2]> {
    let values = match format {
        ImageFormat::Png => {
            let mut chunks = bytes.get(8..)?;
            loop {
                let length = u32::from_be_bytes(chunks.get(..4)?.try_into().ok()?) as usize;
                let kind = chunks.get(4..8)?;
                if kind == b"pHYs" && length == 9 && chunks.get(16) == Some(&1) {
                    let convert = |offset| {
                        let n =
                            u32::from_be_bytes(chunks.get(offset..offset + 4)?.try_into().ok()?);
                        Some((n as f32 * 0.0254).round())
                    };
                    break [convert(8)?, convert(12)?];
                }
                if kind == b"IDAT" {
                    return None;
                }
                chunks = chunks.get(length.checked_add(12)?..)?;
            }
        }
        ImageFormat::Jpeg => {
            let mut segments = bytes.get(2..)?;
            loop {
                let [0xff, marker, ..] = segments else {
                    return None;
                };
                if *marker == 0xda || *marker == 0xd9 {
                    return None;
                }
                let length = usize::from(u16::from_be_bytes(segments.get(2..4)?.try_into().ok()?));
                let payload = segments.get(4..2 + length)?;
                if *marker == 0xe1
                    && let Some(exif) = payload.strip_prefix(b"Exif\0\0")
                    && let Some(values) = tiff_density(exif)
                {
                    break values;
                }
                if *marker == 0xe0 && payload.starts_with(b"JFIF\0") {
                    let scale = match *payload.get(7)? {
                        1 => 1.0,
                        2 => 2.54,
                        _ => return None,
                    };
                    let convert = |offset| {
                        let n =
                            u16::from_be_bytes(payload.get(offset..offset + 2)?.try_into().ok()?);
                        Some(f32::from(n) * scale)
                    };
                    break [convert(8)?, convert(10)?];
                }
                segments = segments.get(2 + length..)?;
            }
        }
        ImageFormat::Tiff => tiff_density(bytes)?,
        _ => return None,
    };
    values
        .iter()
        .all(|&value| value.is_finite() && value > 0.0)
        .then_some(values)
}

fn tiff_density(bytes: &[u8]) -> Option<[f32; 2]> {
    let little_endian = match bytes.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let word = |offset: usize| {
        let value = bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
        Some(if little_endian {
            u16::from_le_bytes(value)
        } else {
            u16::from_be_bytes(value)
        })
    };
    let long = |offset: usize| {
        let value = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
        Some(if little_endian {
            u32::from_le_bytes(value)
        } else {
            u32::from_be_bytes(value)
        })
    };
    let directory = long(4)? as usize;
    let entries = usize::from(word(directory)?).min(4096);
    let mut resolution = [None; 2];
    let mut scale = Some(1.0);
    for index in 0..entries {
        let entry = directory.checked_add(2 + index * 12)?;
        let tag = word(entry)?;
        if long(entry + 4)? != 1 {
            continue;
        }
        match (tag, word(entry + 2)?) {
            (282 | 283, 5) => {
                let value = long(entry + 8)? as usize;
                let divisor = long(value.checked_add(4)?)?;
                if divisor != 0 {
                    resolution[usize::from(tag - 282)] = Some(long(value)? as f32 / divisor as f32);
                }
            }
            (296, 3) => {
                scale = match word(entry + 8)? {
                    2 => Some(1.0),
                    3 => Some(2.54),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    Some([resolution[0]? * scale?, resolution[1]? * scale?])
}
