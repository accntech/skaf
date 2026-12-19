use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string};
use serde_json::{Value, json};

use crate::pdf::Summary;

pub(crate) fn describe(
    pdf: &Document,
    file_size: u64,
    summary: Value,
    box_pages: Option<&[u32]>,
) -> Result<Value, String> {
    let catalog = pdf.catalog().map_err(|error| error.to_string())?;
    let path = summary["path"].as_str().unwrap_or("PDF");
    let inspect = Summary { document: pdf };
    let overview = Summary::inspect(pdf, path, file_size as usize)?;
    if catalog.has(b"Collection") {
        return Err(
            "doc_info cannot describe interactive document structures in this build".to_owned(),
        );
    }

    let pages = pdf.get_pages();
    if let Some(box_pages) = box_pages {
        if box_pages.is_empty() {
            return Err("box_pages must contain at least one page".to_owned());
        }
        for page in box_pages {
            if !pages.contains_key(page) {
                return Err(format!(
                    "page {page} is out of range: the document has {} pages",
                    pages.len()
                ));
            }
        }
    }
    let box_pages = box_pages
        .unwrap_or_default()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let mut page_info = Vec::with_capacity(pages.len());
    let mut annotations = Vec::new();
    let mut fonts = BTreeMap::new();
    for (index, (number, id)) in pages.into_iter().enumerate() {
        let geometry = PageGeometry::read(&inspect, id)?;
        let bounds = geometry.view(geometry.crop);
        let mut page = json!({
            "height": bounds[3], "label": overview["page_labels"][index],
            "page": number, "rotation": geometry.rotation, "width": bounds[2]
        });
        if box_pages.contains(&number) {
            let boxes = geometry.boxes(&inspect, id);
            page["boxes_user"] = json!(boxes);
            page["boxes"] = json!(
                boxes
                    .into_iter()
                    .map(|(name, bounds)| (name, geometry.view(bounds)))
                    .collect::<BTreeMap<_, _>>()
            );
        }
        page_info.push(page);

        for annotation in pdf
            .get_page_annotations(id)
            .map_err(|error| error.to_string())?
        {
            let kind = inspect
                .value(annotation, b"Subtype")
                .and_then(|kind| kind.as_name().ok());
            let kind = match kind {
                Some(b"Popup" | b"Widget" | b"Link") | None => continue,
                Some(b"Text") => "Text",
                Some(b"Highlight") => "Highlight",
                Some(b"Redact") => "Redact",
                Some(b"3D") => "3D",
                Some(b"Stamp") => "Stamp",
                Some(b"FreeText") => "FreeText",
                _ => {
                    return Err("doc_info cannot describe this annotation subtype".to_owned());
                }
            };
            let bounds = inspect
                .value(annotation, b"Rect")
                .and_then(as_bounds)
                .ok_or_else(|| "annotation has no valid rectangle".to_owned())?;
            annotations.push(json!({
                "author": inspect.string(annotation,b"T"), "contents": inspect.string(annotation,b"Contents"),
                "in_reply_to": inspect.dictionary(annotation,b"IRT").and_then(|reply| inspect.string(reply,b"NM")),
                "modified": inspect.string(annotation,b"M"), "name": inspect.string(annotation,b"NM"),
                "page": number, "rect": geometry.view(bounds), "type": kind
            }));
        }

        for (_, font) in pdf.get_page_fonts(id).map_err(|error| error.to_string())? {
            let (key, value) = font_info(&inspect, font)?;
            fonts.insert(key, value);
        }
    }
    let selection = json!({"doc":summary["doc"]});
    let outline =
        crate::automation::pages::navigation::execute("bookmark_list", selection.clone(), pdf)?;
    let links = crate::automation::pages::navigation::execute("link_list", selection, pdf)?;
    let links = links["links"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let target = if let Some(page) = entry.get("to_page") {
                json!({"page":page})
            } else if let Some(url) = entry.get("url") {
                json!({"uri":url})
            } else {
                json!({"other":entry["other"]})
            };
            json!({"page":entry["page"],"rect":entry["rect"],"target":target})
        })
        .collect::<Vec<_>>();
    let metadata = inspect.dictionary(&pdf.trailer, b"Info");
    let text = |name| metadata.and_then(|info| inspect.string(info, name));
    let mut custom = BTreeMap::new();
    if let Some(metadata) = metadata {
        for (key, value) in metadata.iter() {
            if matches!(
                key.as_slice(),
                b"Author"
                    | b"Creator"
                    | b"Producer"
                    | b"Subject"
                    | b"Keywords"
                    | b"Title"
                    | b"CreationDate"
                    | b"ModDate"
                    | b"Trapped"
            ) {
                continue;
            }
            if let Ok(value) = decode_text_string(value) {
                custom.insert(String::from_utf8_lossy(key).into_owned(), value);
            }
        }
    }
    Ok(json!({
        "annotations": annotations, "attachments": crate::automation::document::attachments::list(pdf)?,
        "author": overview["author"], "creator": overview["creator"],
        "custom": custom.into_iter().map(|(name,value)| json!({"name":name,"value":value})).collect::<Vec<_>>(),
        "document": summary, "fields":crate::automation::forms::info_fields(pdf)?, "file_size": file_size, "fonts": fonts.into_values().collect::<Vec<_>>(),
        "has_javascript": overview["javascript"], "keywords": text(b"Keywords"), "layer_order": [], "layers": [],
        "links":links,"open_destination":crate::automation::pages::navigation::open_destination(pdf)?,
        "outline":outline_rows(&outline["bookmarks"]),"outline_more":!outline["next"].is_null() || outline["truncated"]==true,
        "pages": page_info, "pdf_version": overview["pdf_version"], "portfolio": null,
        "producer": overview["producer"], "repairs": overview["repairs"], "security": {"protected": false},
        "subject": text(b"Subject"), "tagged": overview["tagged"], "title": overview["title"],
        "transitions": crate::automation::pages::properties::transitions(pdf)?,
        "unreadable_objects": [], "warnings": overview["warnings"], "xfa": overview["xfa"], "xfa_layout": overview["xfa_layout"],
        "xfa_scripts_off": false, "xfa_warnings": []
    }))
}

fn font_info(inspect: &Summary<'_>, font: &Dictionary) -> Result<(String, Value), String> {
    let name = inspect
        .value(font, b"BaseFont")
        .and_then(|value| value.as_name().ok())
        .ok_or_else(|| "doc_info cannot inspect an unnamed font in this build".to_owned())?;
    let name = String::from_utf8_lossy(name);
    let (name, subset) = match name.split_once('+') {
        Some((prefix, base))
            if prefix.len() == 6 && prefix.bytes().all(|byte| byte.is_ascii_uppercase()) =>
        {
            (base, true)
        }
        _ => (name.as_ref(), false),
    };
    let kind = inspect
        .value(font, b"Subtype")
        .and_then(|value| value.as_name().ok())
        .map(String::from_utf8_lossy)
        .ok_or_else(|| format!("font {name} has no subtype"))?;
    if kind == "Type0" {
        return Err("doc_info cannot inspect composite fonts in this build".to_owned());
    }
    let encoding = inspect
        .value(font, b"Encoding")
        .and_then(|value| value.as_name().ok())
        .map(String::from_utf8_lossy);
    let embedded = inspect
        .dictionary(font, b"FontDescriptor")
        .is_some_and(|descriptor| {
            [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
                .iter()
                .any(|key| descriptor.has(key))
        });
    let (substitute, substitution) = if embedded {
        (None, None)
    } else {
        let standard = match name {
            "Courier"
            | "Courier-Bold"
            | "Courier-Oblique"
            | "Courier-BoldOblique"
            | "Helvetica"
            | "Helvetica-Bold"
            | "Helvetica-Oblique"
            | "Helvetica-BoldOblique"
            | "Times-Roman"
            | "Times-Bold"
            | "Times-Italic"
            | "Times-BoldItalic"
            | "Symbol"
            | "ZapfDingbats" => name,
            "Arial" | "ArialMT" => "Helvetica",
            _ => {
                return Err(format!(
                    "doc_info cannot resolve the font {name} in this build"
                ));
            }
        };
        (
            Some(standard),
            Some("Uses the corresponding standard PDF font."),
        )
    };
    let value = json!({
        "embedded": embedded, "encoding": encoding, "kind": kind, "name": name,
        "subset": subset, "substitute": substitute, "substitution": substitution
    });
    Ok((name.to_owned(), value))
}

fn as_bounds(object: &Object) -> Option<[f64; 4]> {
    let [left, bottom, right, top] = object.as_array().ok()?.as_slice() else {
        return None;
    };
    let [left, bottom, right, top] =
        [left, bottom, right, top].map(|value| value.as_float().ok().map(f64::from));
    let (left, bottom, right, top) = (left?, bottom?, right?, top?);
    [left, bottom, right, top]
        .iter()
        .all(|value| value.is_finite())
        .then_some([
            left.min(right),
            bottom.min(top),
            left.max(right),
            bottom.max(top),
        ])
}

struct PageGeometry {
    media: [f64; 4],
    crop: [f64; 4],
    unit: f64,
    rotation: i64,
}

impl PageGeometry {
    fn read(inspect: &Summary<'_>, id: ObjectId) -> Result<Self, String> {
        let media = inspect
            .inherited(id, b"MediaBox")
            .and_then(as_bounds)
            .ok_or_else(|| "page has no valid media box".to_owned())?;
        let crop = inspect
            .inherited(id, b"CropBox")
            .and_then(as_bounds)
            .unwrap_or(media);
        let rotation = inspect
            .inherited(id, b"Rotate")
            .and_then(|v| v.as_i64().ok())
            .unwrap_or_default()
            .rem_euclid(360);
        if rotation % 90 != 0 {
            return Err("doc_info requires right-angle page rotation".to_owned());
        }
        let unit = inspect
            .inherited(id, b"UserUnit")
            .and_then(|v| v.as_float().ok())
            .filter(|unit| unit.is_finite() && *unit > 0.0)
            .map_or(1.0, f64::from);
        Ok(Self {
            media,
            crop,
            unit,
            rotation,
        })
    }

    fn boxes(&self, inspect: &Summary<'_>, id: ObjectId) -> BTreeMap<&'static str, [f64; 4]> {
        let read = |key| {
            inspect
                .inherited(id, key)
                .and_then(as_bounds)
                .unwrap_or(self.crop)
        };
        BTreeMap::from([
            ("art", read(b"ArtBox")),
            ("bleed", read(b"BleedBox")),
            ("crop", self.crop),
            ("media", self.media),
            ("trim", read(b"TrimBox")),
        ])
    }

    fn view(&self, [x1, y1, x2, y2]: [f64; 4]) -> [f64; 4] {
        let [left, bottom, right, top] = self.crop;
        let rectangle = match self.rotation {
            90 => [y1 - bottom, x1 - left, y2 - bottom, x2 - left],
            180 => [right - x2, y1 - bottom, right - x1, y2 - bottom],
            270 => [top - y2, right - x2, top - y1, right - x1],
            _ => [x1 - left, top - y2, x2 - left, top - y1],
        };
        rectangle.map(|value| value * self.unit)
    }
}

fn outline_rows(nodes: &Value) -> Vec<Value> {
    nodes
        .as_array()
        .into_iter()
        .flatten()
        .map(|node| {
            json!({
                "title":node["title"], "page": node["page"], "action":null,
                "children":outline_rows(&node["children"])
            })
        })
        .collect()
}
