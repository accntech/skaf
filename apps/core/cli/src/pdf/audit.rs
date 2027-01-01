use lopdf::{Document, Object, ObjectId, content::Content};
use serde_json::{Value, json};

const MAX_CONTENT: usize = 4 * 1024 * 1024;
const MAX_PAGES: usize = 2_000;
const MAX_EVENTS: usize = 4_000;

#[derive(Clone, Copy)]
struct Rect {
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
}

impl Rect {
    fn coordinates(values: &[Object]) -> Result<Self, String> {
        let [x1, y1, x2, y2] = numbers::<4>(values)?;
        Ok(Self::new(x1, y1, x2, y2))
    }

    fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self {
            left: x1.min(x2),
            right: x1.max(x2),
            bottom: y1.min(y2),
            top: y1.max(y2),
        }
    }

    fn covers(self, text: Self) -> bool {
        let horizontal = self.right.min(text.right) - self.left.max(text.left);
        let vertical = self.top.min(text.top) - self.bottom.max(text.bottom);
        horizontal >= (text.right - text.left) * 0.3 && vertical >= (text.top - text.bottom) * 0.55
    }

    fn display(self, page: Self) -> [f32; 4] {
        [
            self.left - page.left,
            page.top - self.top,
            self.right - page.left,
            page.top - self.bottom,
        ]
    }
}

struct Text {
    rect: Rect,
    text: String,
}

#[derive(Clone, Copy)]
enum Fill {
    Black,
    White,
    Other,
}

impl Fill {
    fn rgb([red, green, blue]: [f32; 3]) -> Self {
        if red.max(green).max(blue) <= 0.33 {
            Self::Black
        } else if red.min(green).min(blue) >= 0.98 {
            Self::White
        } else {
            Self::Other
        }
    }

    fn kind(self) -> Option<&'static str> {
        match self {
            Self::Black => Some("covered-text"),
            Self::White => Some("hidden-under-white"),
            Self::Other => None,
        }
    }
}

pub(crate) fn findings(document: &Document) -> Result<Vec<Value>, String> {
    let pages = document.get_pages();
    if pages.is_empty() || pages.len() > MAX_PAGES {
        return Err(format!(
            "audit: expected a document with 1 to {MAX_PAGES} pages"
        ));
    }
    let mut findings = Vec::new();
    for (number, page) in pages {
        audit_page(document, page, number, &mut findings)
            .map_err(|error| format!("audit: page {number}: {error}"))?;
        if findings.len() > MAX_EVENTS {
            return Err("audit: too many findings".to_owned());
        }
    }
    Ok(findings)
}

#[derive(Default)]
struct TextCursor {
    x: f32,
    y: f32,
    line_x: f32,
    font_size: Option<f32>,
}

enum TextPhase {
    Outside,
    Open(TextCursor),
}

enum PathPhase {
    Empty,
    Rectangle(Rect),
}

fn audit_page(
    doc: &Document,
    page: ObjectId,
    number: u32,
    findings: &mut Vec<Value>,
) -> Result<(), String> {
    let format = |error| format!("{error}");
    let page_box = inherited(doc, page, b"CropBox")?
        .or(inherited(doc, page, b"MediaBox")?)
        .ok_or("page dimensions are missing")?;
    let page_box = Rect::coordinates(page_box.as_array().map_err(format)?)?;
    if let Some(angle) = inherited(doc, page, b"Rotate")?
        && angle.as_i64().map_err(format)?.rem_euclid(360) != 0
    {
        return Err("rotated pages are outside the supported audit subset".to_owned());
    }
    let fonts = doc.get_page_fonts(page).map_err(format)?;
    let contents = read_page_content(doc, page)?;
    let operations = Content::decode(&contents).map_err(format)?;
    let mut output = Vec::new();
    let mut text = Vec::new();
    let mut path = PathPhase::Empty;
    let mut fill = Fill::Black;
    let mut saved_fill = Vec::new();
    let mut phase = TextPhase::Outside;

    for instruction in operations.operations {
        let operands = &instruction.operands;
        match (instruction.operator.as_str(), &mut phase) {
            ("q", TextPhase::Outside) if saved_fill.len() < 64 => saved_fill.push(fill),
            ("Q", TextPhase::Outside) => {
                fill = saved_fill.pop().ok_or("unmatched graphics state restore")?
            }
            ("g", _) => {
                let [gray] = numbers(operands)?;
                fill = Fill::rgb([gray; 3]);
            }
            ("rg", _) => fill = Fill::rgb(numbers(operands)?),
            ("re", TextPhase::Outside) if matches!(path, PathPhase::Empty) => {
                let [x, y, width, height] = numbers(operands)?;
                path = PathPhase::Rectangle(Rect::new(x, y, x + width, y + height));
            }
            ("f" | "F" | "f*", _) => {
                let PathPhase::Rectangle(shape) = std::mem::replace(&mut path, PathPhase::Empty)
                else {
                    return Err("only rectangular fills are supported".to_owned());
                };
                if let Some(kind) = fill.kind() {
                    add_finding(&mut output, &text, shape, page_box, number, kind)?;
                }
            }
            ("n" | "s" | "S", _) if matches!(path, PathPhase::Rectangle(_)) => {
                path = PathPhase::Empty
            }
            ("BT", TextPhase::Outside) => phase = TextPhase::Open(TextCursor::default()),
            ("ET", TextPhase::Open(_)) => phase = TextPhase::Outside,
            ("Tf", TextPhase::Open(cursor)) if operands.len() == 2 => {
                let name = operands[0].as_name().map_err(format)?;
                let font = fonts.get(name).ok_or("missing font resource")?;
                let family = font
                    .get(b"BaseFont")
                    .and_then(Object::as_name)
                    .map_err(format)?;
                if !matches!(
                    family,
                    b"Courier" | b"Courier-Bold" | b"Courier-Oblique" | b"Courier-BoldOblique"
                ) || font.has(b"ToUnicode")
                    || font.has(b"Widths")
                {
                    return Err("only standard Courier font metrics are supported".to_owned());
                }
                if let Ok(encoding) = font.get(b"Encoding")
                    && !matches!(
                        encoding.as_name(),
                        Ok(b"WinAnsiEncoding" | b"StandardEncoding" | b"MacRomanEncoding")
                    )
                {
                    return Err("the text font has an unsupported encoding".to_owned());
                }
                let [size] = numbers(&operands[1..])?;
                if size <= 0.0 {
                    return Err("invalid text size".to_owned());
                }
                cursor.font_size = Some(size);
            }
            ("Td", TextPhase::Open(cursor)) => {
                let [dx, dy] = numbers(operands)?;
                cursor.line_x += dx;
                cursor.x = cursor.line_x;
                cursor.y += dy;
            }
            ("Tm", TextPhase::Open(cursor)) => {
                let [a, b, c, d, origin_x, origin_y] = numbers(operands)?;
                if [a, b, c, d] != [1.0, 0.0, 0.0, 1.0] {
                    return Err("only translated text matrices are supported".to_owned());
                }
                (cursor.x, cursor.line_x, cursor.y) = (origin_x, origin_x, origin_y);
            }
            (
                "Tj",
                TextPhase::Open(TextCursor {
                    x,
                    y,
                    font_size: Some(size),
                    ..
                }),
            ) if operands.len() == 1 => {
                let size = *size;
                let bytes = operands[0].as_str().map_err(format)?;
                if !bytes.iter().all(|byte| (32..=126).contains(byte)) {
                    return Err("only ASCII text is supported".to_owned());
                }
                let decoded = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
                let advance = bytes.len() as f32 * size * 0.6;
                if !decoded.trim().is_empty() {
                    let box_ = Rect::new(*x, *y - size * 0.2, *x + advance, *y + size * 0.75);
                    text.push(Text {
                        rect: box_,
                        text: decoded.to_owned(),
                    });
                }
                *x += advance;
            }
            (operator, _) => return Err(format!("unsupported PDF audit operator {operator:?}")),
        }
        if text.len() > MAX_EVENTS || output.len() > MAX_EVENTS {
            return Err("too many audit operations on one page".to_owned());
        }
    }
    if matches!(phase, TextPhase::Open(_))
        || !saved_fill.is_empty()
        || matches!(path, PathPhase::Rectangle(_))
    {
        return Err("unfinished PDF drawing sequence".to_owned());
    }

    audit_annotations(doc, page, &text, page_box, number, &mut output)?;
    findings.extend(output);
    Ok(())
}

fn audit_annotations(
    doc: &Document,
    page: ObjectId,
    text: &[Text],
    page_box: Rect,
    number: u32,
    findings: &mut Vec<Value>,
) -> Result<(), String> {
    let format = |error| format!("{error}");
    let page = doc.get_dictionary(page).map_err(format)?;
    if !page.has(b"Annots") {
        return Ok(());
    }
    let annotations = page
        .get_deref(b"Annots", doc)
        .and_then(Object::as_array)
        .map_err(format)?;
    if annotations.len() > MAX_EVENTS {
        return Err("too many PDF annotations".to_owned());
    }
    for annotation in annotations {
        let annotation = doc
            .dereference(annotation)
            .and_then(|(_, value)| value.as_dict())
            .map_err(format)?;
        let subtype = annotation
            .get(b"Subtype")
            .and_then(Object::as_name)
            .map_err(format)?;
        if annotation.get(b"F").and_then(Object::as_i64).unwrap_or(0) & (1 | 2 | 32) != 0
            && subtype != b"Redact"
        {
            continue;
        }
        let kind = match subtype {
            b"Redact" => Some("unapplied-mark"),
            b"Square" | b"Highlight" => {
                if annotation.has(b"AP") {
                    return Err("custom annotation appearances are unsupported".to_owned());
                }
                if annotation
                    .get(b"CA")
                    .and_then(Object::as_float)
                    .unwrap_or(1.0)
                    < 0.99
                {
                    continue;
                }
                let color = annotation.get(b"IC").or_else(|_| annotation.get(b"C"));
                match color {
                    Ok(color) => annotation_fill(color)?.kind(),
                    Err(_) => None,
                }
            }
            _ => {
                return Err(format!(
                    "unsupported annotation subtype {:?}",
                    String::from_utf8_lossy(subtype)
                ));
            }
        };
        if let Some(kind) = kind {
            let rect = Rect::coordinates(
                annotation
                    .get_deref(b"Rect", doc)
                    .and_then(Object::as_array)
                    .map_err(format)?,
            )?;
            add_finding(findings, text, rect, page_box, number, kind)?;
        }
    }
    Ok(())
}

fn annotation_fill(color: &Object) -> Result<Fill, String> {
    let values = color.as_array().map_err(|error| error.to_string())?;
    match values.len() {
        0 => Ok(Fill::Other),
        1 => {
            let [gray] = numbers(values)?;
            Ok(Fill::rgb([gray; 3]))
        }
        3 => Ok(Fill::rgb(numbers(values)?)),
        _ => Err("unsupported annotation color space".to_owned()),
    }
}

fn inherited<'a>(
    doc: &'a Document,
    mut id: ObjectId,
    key: &[u8],
) -> Result<Option<&'a Object>, String> {
    for _ in 0..64 {
        let node = doc.get_dictionary(id).map_err(|error| error.to_string())?;
        if node.has(key) {
            return node
                .get_deref(key, doc)
                .map(Some)
                .map_err(|error| error.to_string());
        }
        id = match node.get(b"Parent") {
            Ok(parent) => parent.as_reference().map_err(|error| error.to_string())?,
            Err(_) => return Ok(None),
        };
    }
    Err("PDF page tree exceeds the supported depth".to_owned())
}

fn read_page_content(doc: &Document, page: ObjectId) -> Result<Vec<u8>, String> {
    let format = |error| format!("{error}");
    let dictionary = doc.get_dictionary(page).map_err(format)?;
    if !dictionary.has(b"Contents") {
        return Ok(Vec::new());
    }
    let contents = dictionary.get_deref(b"Contents", doc).map_err(format)?;
    let items = if let Object::Array(items) = contents {
        items.as_slice()
    } else {
        std::slice::from_ref(contents)
    };
    let mut bytes = Vec::new();
    for item in items {
        let stream = doc
            .dereference(item)
            .and_then(|(_, item)| item.as_stream())
            .map_err(format)?;
        let remaining = MAX_CONTENT
            .checked_sub(bytes.len() + 1)
            .ok_or("audit content limit exceeded")?;
        let decoded = stream
            .decompressed_content_with_limit(remaining)
            .map_err(format)?;
        if decoded.len() > remaining {
            return Err("audit content limit exceeded".to_owned());
        }
        bytes.extend(decoded);
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn numbers<const N: usize>(values: &[Object]) -> Result<[f32; N], String> {
    if values.len() != N {
        return Err("invalid PDF drawing operands".to_owned());
    }
    let mut result = [0.0; N];
    for (index, value) in values.iter().enumerate() {
        let number = value.as_float().map_err(|error| error.to_string())?;
        if !number.is_finite() || number.abs() > 1_000_000.0 {
            return Err("unsupported PDF drawing coordinate".to_owned());
        }
        result[index] = number;
    }
    Ok(result)
}

fn add_finding(
    findings: &mut Vec<Value>,
    text: &[Text],
    rect: Rect,
    page: Rect,
    number: u32,
    kind: &str,
) -> Result<(), String> {
    let mut covered = String::new();
    for item in text.iter().filter(|item| rect.covers(item.rect)) {
        if covered.len() + item.text.len() + 1 > 4096 {
            return Err("covered text exceeds the finding size limit".to_owned());
        }
        if !covered.is_empty() {
            covered.push(' ');
        }
        covered.push_str(&item.text);
    }
    if !covered.is_empty() || kind == "unapplied-mark" {
        findings.push(json!({
            "covered_text": covered,
            "kind": kind,
            "page": number,
            "rect": rect.display(page),
        }));
    }
    Ok(())
}
