use std::collections::{BTreeMap, BTreeSet};

use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string, dictionary, text_string};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pdf::Summary;

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "link_add",
        "link_edit",
        "link_delete",
        "links_remove",
        "links_from_urls",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let integer = json!({"type":"integer","minimum":1});
    let mut properties = json!({
        "doc":integer,"page":integer,"rect":{"type":"array","items":{"type":"number"},"minItems":4,"maxItems":4},
        "to_page":integer,"url":{"type":"string"},"zoom":{},"visible":{"type":"boolean"},"color":{"type":"string"},
        "width":{"type":"number"},"highlight":{"type":"string","enum":["none","invert","outline","inset"]}
    });
    let definitions = [
        (
            "link_add",
            "Create a web or page link over a selected area.",
            Some("edit.link"),
            json!(["doc", "page", "rect"]),
            properties.clone(),
        ),
        {
            properties["index"] = integer.clone();
            (
                "link_edit",
                "Update the area, destination, or appearance of a link.",
                None,
                json!(["doc", "page", "index"]),
                properties,
            )
        },
        (
            "link_delete",
            "Delete the selected link annotation.",
            None,
            json!(["doc", "page", "index"]),
            json!({"doc":integer,"page":integer,"index":integer}),
        ),
        (
            "links_remove",
            "Delete links from selected pages or the document.",
            Some("edit.remove_links"),
            json!(["doc"]),
            json!({"doc":integer,"pages":{"type":"array","minItems":1,"items":integer}}),
        ),
        (
            "links_from_urls",
            "Turn selected web addresses from page text into links.",
            Some("edit.links_from_urls"),
            json!(["doc"]),
            json!({"doc":integer}),
        ),
        (
            "link_open",
            "Open a local or embedded PDF identified by a document link.",
            None,
            json!(["doc", "page", "index"]),
            json!({"doc":integer,"page":integer,"index":integer,
          "allow_absolute":{"type":"boolean"},"password":{"type":"string"}}),
        ),
    ];
    definitions.into_iter().map(|(name, description, command, required, properties)| json!({
        "name":name,"description":description,"command":command,"read_only":false,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkArgs {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    index: Option<usize>,
    rect: Option<[f64; 4]>,
    to_page: Option<u32>,
    url: Option<String>,
    zoom: Option<Value>,
    visible: Option<bool>,
    color: Option<String>,
    width: Option<f64>,
    highlight: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    index: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    #[serde(rename = "doc")]
    _doc: usize,
    pages: Option<Vec<u32>>,
}

struct PageChange {
    page: ObjectId,
    before: Option<Object>,
    after: Vec<Object>,
}

pub(crate) struct Change {
    label: &'static str,
    pages: Vec<PageChange>,
    own_annotations: Vec<(ObjectId, Object)>,
}

impl Change {
    pub(crate) fn label(&self) -> &'static str {
        self.label
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for page in &self.pages {
            pdf.get_dictionary(page.page)
                .map_err(|error| error.to_string())?;
        }
        for page in &self.pages {
            let current = pdf
                .get_dictionary_mut(page.page)
                .map_err(|error| error.to_string())?;
            if forward {
                current.set("Annots", page.after.clone());
            } else if let Some(before) = &page.before {
                current.set("Annots", before.clone());
            } else {
                current.remove(b"Annots");
            }
        }
        for (id, object) in &self.own_annotations {
            if forward {
                pdf.objects.insert(*id, object.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        Ok(())
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let (result, change) = match name {
        "link_add" | "link_edit" => {
            let add = name == "link_add";
            let args: LinkArgs = decode(args)?;
            let page = page_id(pdf, args.page)?;
            let mut page_state = page_annotations(pdf, page)?;
            let mut annotation;
            let replacement;
            if add {
                if args.index.is_some() {
                    return Err("link_add: index is not an input".into());
                }
                if args.rect.is_none() {
                    return Err("link_add: missing rect".into());
                }
                annotation = dictionary! {
                    "Type" => "Annot", "Subtype" => "Link", "P" => page, "F" => 4,
                    "BS" => dictionary!{ "S" => "S", "W" => 0 },
                    "C" => vec![0.into(),0.into(),1.into()], "H" => "I",
                };
                replacement = None;
            } else {
                let (index, old) = selected_link(
                    pdf,
                    &page_state.after,
                    args.index.ok_or("link_edit: missing index")?,
                )?;
                annotation = old.clone();
                replacement = Some(index);
            }
            apply_properties(pdf, page, &mut annotation, &args, add)?;
            let id = pdf.new_object_id();
            if let Some(index) = replacement {
                page_state.after[index] = Object::Reference(id);
            } else {
                page_state.after.push(Object::Reference(id));
            }
            (
                json!({}),
                Change {
                    label: if add {
                        "Add link"
                    } else {
                        "Change link properties"
                    },
                    pages: vec![page_state],
                    own_annotations: vec![(id, Object::Dictionary(annotation))],
                },
            )
        }
        "link_delete" => {
            let args: Delete = decode(args)?;
            let mut page = page_annotations(pdf, page_id(pdf, args.page)?)?;
            let (index, _) = selected_link(pdf, &page.after, args.index)?;
            page.after.remove(index);
            (
                json!({}),
                Change {
                    label: "Delete link",
                    pages: vec![page],
                    own_annotations: Vec::new(),
                },
            )
        }
        "links_remove" => {
            let args: Remove = decode(args)?;
            let pages = pdf.get_pages();
            let selected: BTreeSet<_> = match args.pages {
                Some(selected) if selected.is_empty() => return Err("no pages selected".into()),
                Some(selected) => selected.into_iter().collect(),
                None => pages.keys().copied().collect(),
            };
            let mut removed = 0;
            let mut changes = Vec::new();
            for number in selected {
                let page = *pages
                    .get(&number)
                    .ok_or_else(|| format!("page {number} does not exist"))?;
                let mut state = page_annotations(pdf, page)?;
                let mut retained = Vec::new();
                for entry in state.after {
                    if is_link(pdf, &entry)? {
                        removed += 1;
                    } else {
                        retained.push(entry);
                    }
                }
                if state.before.as_ref().is_some() {
                    state.after = retained;
                    changes.push(state);
                }
            }
            if removed == 0 {
                return Err("Found no links in the selected pages".into());
            }
            (
                json!({"removed":removed}),
                Change {
                    label: "Remove all links",
                    pages: changes,
                    own_annotations: Vec::new(),
                },
            )
        }
        "links_from_urls" => plan_web_links(pdf, decode(args)?)?,
        _ => return Err(format!("unknown tool {name:?}")),
    };
    change.apply(pdf, true)?;
    Ok((result, change))
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn page_id(pdf: &Document, number: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&number)
        .copied()
        .ok_or_else(|| format!("page {number} does not exist"))
}

fn page_annotations(pdf: &Document, page: ObjectId) -> Result<PageChange, String> {
    let before = pdf
        .get_dictionary(page)
        .map_err(|error| error.to_string())?
        .get(b"Annots")
        .ok()
        .cloned();
    let after = match &before {
        None | Some(Object::Null) => Vec::new(),
        Some(object) => {
            let array = pdf
                .dereference(object)
                .and_then(|(_, object)| object.as_array())
                .map_err(|_| "invalid page annotation array")?;
            if array.len() > 100_000 {
                return Err("page annotation limit exceeded".into());
            }
            array.clone()
        }
    };
    Ok(PageChange {
        page,
        before,
        after,
    })
}

fn is_link(pdf: &Document, object: &Object) -> Result<bool, String> {
    let annotation = pdf
        .dereference(object)
        .and_then(|(_, object)| object.as_dict())
        .map_err(|_| "invalid page annotation dictionary")?;
    let subtype = annotation
        .get(b"Subtype")
        .ok()
        .and_then(|value| pdf.dereference(value).ok()?.1.as_name().ok());
    Ok(subtype == Some(b"Link"))
}

fn selected_link<'a>(
    pdf: &'a Document,
    annots: &'a [Object],
    index: usize,
) -> Result<(usize, &'a Dictionary), String> {
    let offset = index.checked_sub(1).ok_or("link index must be positive")?;
    let entry = annots
        .get(offset)
        .ok_or("the selected annotation is not a link")?;
    if !is_link(pdf, entry)? {
        return Err("the selected annotation is not a link".into());
    }
    let (_, object) = pdf.dereference(entry).map_err(|error| error.to_string())?;
    Ok((offset, object.as_dict().map_err(|error| error.to_string())?))
}

fn apply_properties(
    pdf: &Document,
    page: ObjectId,
    annotation: &mut Dictionary,
    args: &LinkArgs,
    add: bool,
) -> Result<(), String> {
    if let Some(rect) = args.rect {
        annotation.set(
            "Rect",
            rectangle(pdf, page, rect)?
                .map(|n| Object::from(n as f32))
                .to_vec(),
        );
        annotation.remove(b"QuadPoints");
    }
    if let Some(url) = &args.url {
        if args.to_page.is_some() {
            return Err("Choose a single target using url or to_page".into());
        }
        let url = url.trim();
        let scheme = url
            .split_once(':')
            .filter(|(head, _)| !head.contains(['/', '?', '#']));
        if url.is_empty()
            || url.chars().any(char::is_control)
            || scheme.is_some_and(|(head, _)| {
                !["https", "http", "mailto", "ftp", "tel"]
                    .iter()
                    .any(|allowed| head.eq_ignore_ascii_case(allowed))
            })
        {
            return Err("unsupported link URL".into());
        }
        reject_chained_action(pdf, annotation)?;
        annotation.remove(b"Dest");
        annotation.set("A", dictionary! { "S" => "URI", "URI" => text_string(url) });
    } else if args.to_page.is_some() || args.zoom.is_some() {
        let original = local_destination(pdf, annotation);
        let target = if let Some(number) = args.to_page {
            page_id(pdf, number)?
        } else {
            original
                .and_then(|items| items.first()?.as_reference().ok())
                .ok_or("zoom requires an existing local page destination")?
        };
        let destination = if let Some(zoom) = &args.zoom {
            zoom_destination(pdf, target, zoom)?
        } else if let Some(original) = original.filter(|items| !items.is_empty()) {
            let mut destination = original.to_vec();
            destination[0] = Object::Reference(target);
            destination
        } else {
            vec![Object::Reference(target), Object::Name(b"Fit".to_vec())]
        };
        reject_chained_action(pdf, annotation)?;
        annotation.remove(b"A");
        annotation.set("Dest", destination);
    } else if add {
        return Err("pass url or to_page".into());
    }
    if let Some(color) = &args.color {
        annotation.set(
            "C",
            parse_color(color)?
                .map(|channel| Object::from(f32::from(channel) / 255.0))
                .to_vec(),
        );
    }
    if let Some(highlight) = &args.highlight {
        let mode = match highlight.as_str() {
            "none" => b"N",
            "invert" => b"I",
            "outline" => b"O",
            "inset" => b"P",
            _ => return Err("unknown link highlight mode".into()),
        };
        annotation.set("H", Object::Name(mode.to_vec()));
    }
    if args.width.is_some() || args.visible.is_some() {
        let mut style = dictionary_value(pdf, annotation, b"BS")
            .cloned()
            .unwrap_or_default();
        let existing = style
            .get(b"W")
            .ok()
            .and_then(number)
            .or_else(|| {
                annotation
                    .get(b"Border")
                    .ok()?
                    .as_array()
                    .ok()?
                    .get(2)
                    .and_then(number)
            })
            .unwrap_or(1.0);
        let visible = args.visible.unwrap_or(existing > 0.0);
        let width = args
            .width
            .unwrap_or(if existing > 0.0 { existing } else { 1.0 });
        if !width.is_finite() {
            return Err("link width must be finite".into());
        }
        style.set(
            "W",
            Object::from(if visible {
                width.clamp(1.0, 3.0) as f32
            } else {
                0.0
            }),
        );
        annotation.set("BS", style);
    }
    Ok(())
}

fn reject_chained_action(pdf: &Document, annotation: &Dictionary) -> Result<(), String> {
    if dictionary_value(pdf, annotation, b"A").is_some_and(|action| action.has(b"Next")) {
        return Err("editing a chained link action is unsupported".into());
    }
    Ok(())
}

fn dictionary_value<'a>(
    pdf: &'a Document,
    dictionary: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    let value = dictionary.get(key).ok()?;
    pdf.dereference(value).ok()?.1.as_dict().ok()
}

fn local_destination<'a>(pdf: &'a Document, annotation: &'a Dictionary) -> Option<&'a [Object]> {
    let value = annotation.get(b"Dest").ok().or_else(|| {
        let action = dictionary_value(pdf, annotation, b"A")?;
        (action.get(b"S").ok()?.as_name().ok()? == b"GoTo").then_some(())?;
        action.get(b"D").ok()
    })?;
    pdf.dereference(value)
        .ok()?
        .1
        .as_array()
        .ok()
        .map(Vec::as_slice)
}

fn zoom_destination(pdf: &Document, page: ObjectId, zoom: &Value) -> Result<Vec<Object>, String> {
    let rotation = (Summary { document: pdf })
        .inherited(page, b"Rotate")
        .and_then(|value| value.as_i64().ok())
        .unwrap_or(0);
    let turned = rotation.rem_euclid(180) == 90;
    let mut destination = vec![Object::Reference(page)];
    match zoom {
        Value::String(name) => match name.as_str() {
            "fit_page" => destination.push(Object::Name(b"Fit".to_vec())),
            "fit_visible" => destination.push(Object::Name(b"FitB".to_vec())),
            "fit_width" | "fit_height" => {
                let horizontal = (name == "fit_width") != turned;
                destination.push(Object::Name(
                    if horizontal { b"FitH" } else { b"FitV" }.to_vec(),
                ));
                destination.push(Object::Null);
            }
            "actual" | "inherit" => {
                destination.extend([
                    Object::Name(b"XYZ".to_vec()),
                    Object::Null,
                    Object::Null,
                    if name == "actual" {
                        Object::from(1.0)
                    } else {
                        Object::Null
                    },
                ]);
            }
            _ => return Err(format!("unknown zoom {name:?}")),
        },
        Value::Number(percent) => {
            let scale = (percent
                .as_f64()
                .ok_or("Enter a zoom percentage above zero")?
                / 100.0) as f32;
            if !scale.is_finite() || scale <= 0.0 {
                return Err("Enter a zoom percentage above zero".into());
            }
            destination.extend([
                Object::Name(b"XYZ".to_vec()),
                Object::Null,
                Object::Null,
                Object::from(scale),
            ]);
        }
        _ => return Err("Use a named zoom setting or a numeric percentage".into()),
    }
    Ok(destination)
}

fn parse_color(value: &str) -> Result<[u8; 3], String> {
    let conventional = match value.to_ascii_lowercase().as_str() {
        "black" => Some([0, 0, 0]),
        "white" => Some([255, 255, 255]),
        "red" => Some([255, 0, 0]),
        "green" => Some([0, 128, 0]),
        "blue" => Some([0, 0, 255]),
        "yellow" => Some([255, 255, 0]),
        _ => None,
    };
    if let Some(color) = conventional {
        return Ok(color);
    }
    let digits = value
        .strip_prefix('#')
        .ok_or("expected a link color such as #0044ff")?;
    if digits.len() != 6 || !digits.is_ascii() {
        return Err("expected six hexadecimal color digits".into());
    }
    let mut color = [0; 3];
    for (index, channel) in color.iter_mut().enumerate() {
        *channel = u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16)
            .map_err(|_| "invalid hexadecimal color")?;
    }
    Ok(color)
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(integer) => Some(*integer as f64),
        Object::Real(real) if real.is_finite() => Some(*real),
        _ => None,
    }
}

fn rectangle(pdf: &Document, page: ObjectId, displayed: [f64; 4]) -> Result<[f64; 4], String> {
    if !displayed
        .into_iter()
        .all(|n| n.is_finite() && n.abs() < 1e7)
    {
        return Err("invalid link rectangle".into());
    }
    let meta = Summary { document: pdf };
    let bounds = |key| -> Option<[f64; 4]> {
        let [x1, y1, x2, y2] = meta.inherited(page, key)?.as_array().ok()?.as_slice() else {
            return None;
        };
        let (x1, y1, x2, y2) = (number(x1)?, number(y1)?, number(x2)?, number(y2)?);
        Some([x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)])
    };
    let media = bounds(b"MediaBox").ok_or("page has no valid media box")?;
    let crop = bounds(b"CropBox").unwrap_or(media);
    let [l, b, r, t] = [
        crop[0].max(media[0]),
        crop[1].max(media[1]),
        crop[2].min(media[2]),
        crop[3].min(media[3]),
    ];
    let unit = meta
        .inherited(page, b"UserUnit")
        .and_then(number)
        .filter(|n| *n > 0.0)
        .unwrap_or(1.0);
    let rotation = meta
        .inherited(page, b"Rotate")
        .and_then(|n| n.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    if rotation % 90 != 0 || l >= r || b >= t {
        return Err("unsupported page geometry for a link".into());
    }
    let point = |x: f64, y: f64| {
        let (x, y) = (x / unit, y / unit);
        match rotation {
            90 => (l + y, b + x),
            180 => (r - x, b + y),
            270 => (r - y, t - x),
            _ => (l + x, t - y),
        }
    };
    let [x1, y1, x2, y2] = displayed;
    let ((x1, y1), (x2, y2)) = (point(x1, y1), point(x2, y2));
    let bounds = [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)];
    if !bounds.into_iter().all(|n| (n as f32).is_finite())
        || bounds[0] == bounds[2]
        || bounds[1] == bounds[3]
    {
        return Err("invalid link rectangle".into());
    }
    Ok(bounds)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WebLinks {
    doc: usize,
}

struct WebHit {
    page: u32,
    rect: [f64; 4],
    url: String,
}

fn plan_web_links(pdf: &mut Document, args: WebLinks) -> Result<(Value, Change), String> {
    if pdf
        .catalog()
        .map_err(|error| error.to_string())?
        .has(b"OCProperties")
    {
        return Err("detecting web addresses on layered pages is unsupported".into());
    }
    let pages = pdf.get_pages();
    if pages.len() > 100 {
        return Err("web link detection is limited to 100 pages".into());
    }
    let extracted =
        crate::automation::content::text::execute("text_extract", json!({"doc":args.doc}), pdf)?;
    let mut tokens = BTreeSet::new();
    for page in extracted["pages"]
        .as_array()
        .ok_or("text extraction did not return pages")?
    {
        let Some(text) = page["text"].as_str() else {
            continue;
        };
        for word in text.split_whitespace() {
            let text = word.trim_matches(|c: char| {
                matches!(
                    c,
                    '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | '.' | ';' | '!' | '?'
                )
            });
            if web_destination(text).is_some() {
                tokens.insert(text);
            }
            if tokens.len() > 64 {
                return Err("web link detection is limited to 64 distinct web addresses".into());
            }
        }
    }
    let mut hits = Vec::new();
    for token in tokens {
        let result = crate::automation::content::text::execute(
            "text_find",
            json!({"doc":args.doc,"query":token,"limit":1000}),
            pdf,
        )?;
        if result["complete"] != true {
            return Err("could not locate all web addresses in the page layout".into());
        }
        for entry in result["matches"]
            .as_array()
            .ok_or("text search did not return matches")?
        {
            if entry["text"] != token {
                continue;
            }
            let rect: [f64; 4] = decode(entry["rects"][0].clone())?;
            let page = u32::try_from(entry["page"].as_u64().ok_or("missing link page")?)
                .map_err(|_| "invalid link page")?;
            hits.push(WebHit {
                page,
                rect,
                url: web_destination(token).ok_or("invalid web URL")?,
            });
            if hits.len() > 1000 {
                return Err("web link detection is limited to 1000 links".into());
            }
        }
    }
    hits.sort_by(|a, b| {
        a.page
            .cmp(&b.page)
            .then(a.rect[1].total_cmp(&b.rect[1]))
            .then(a.rect[0].total_cmp(&b.rect[0]))
            .then(b.rect[2].total_cmp(&a.rect[2]))
    });
    let mut targets = BTreeMap::new();
    let mut annotations = Vec::new();
    let mut created = Vec::new();
    for hit in hits {
        let page = *pages.get(&hit.page).ok_or("missing link page")?;
        let (state, new_rects) = match targets.entry(page) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert((page_annotations(pdf, page)?, Vec::<[f64; 4]>::new()))
            }
        };
        let rect = rectangle(pdf, page, hit.rect)?;
        if new_rects.iter().any(|existing| covered(*existing, rect)) {
            continue;
        }
        let mut already_linked = false;
        for entry in &state.after {
            if let Ok((_, object)) = pdf.dereference(entry)
                && let Ok(annotation) = object.as_dict()
                && annotation
                    .get(b"Subtype")
                    .ok()
                    .and_then(|value| value.as_name().ok())
                    == Some(b"Link")
                && let Ok(existing) = annotation.get(b"Rect")
                && let Ok(array) = existing.as_array()
                && let [a, b, c, d] = array.as_slice()
                && let (Some(a), Some(b), Some(c), Some(d)) =
                    (number(a), number(b), number(c), number(d))
                && covered([a.min(c), b.min(d), a.max(c), b.max(d)], rect)
            {
                already_linked = true;
                break;
            }
        }
        if already_linked {
            continue;
        }
        let id = pdf.new_object_id();
        let annotation = dictionary! {
            "Type"=>"Annot","Subtype"=>"Link","P"=>page,"F"=>4,"H"=>"I",
            "BS"=>dictionary!{"S"=>"S","W"=>0},"C"=>vec![0.into(),0.into(),1.into()],
            "Rect"=>rect.map(|n|Object::from(n as f32)).to_vec(),
            "A"=>dictionary!{"S"=>"URI","URI"=>text_string(&hit.url)}
        };
        state.after.push(Object::Reference(id));
        new_rects.push(rect);
        annotations.push((id, Object::Dictionary(annotation)));
        created.push(hit.url);
    }
    if created.is_empty() {
        return Err("No additional web links could be created from this text".into());
    }
    Ok((
        json!({"created":created}),
        Change {
            label: "Create links",
            pages: targets
                .into_values()
                .filter_map(|(state, rects)| (!rects.is_empty()).then_some(state))
                .collect(),
            own_annotations: annotations,
        },
    ))
}

fn web_destination(text: &str) -> Option<String> {
    if text.len() > 2048 || !text.is_ascii() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let url = if lower.starts_with("www.") {
        format!("http://{text}")
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        text.to_owned()
    } else {
        return None;
    };
    url::Url::parse(&url).ok()?.host_str()?;
    Some(url)
}

fn covered(outer: [f64; 4], inner: [f64; 4]) -> bool {
    outer[0] <= inner[0] + 0.01
        && outer[1] <= inner[1] + 0.01
        && outer[2] >= inner[2] - 0.01
        && outer[3] >= inner[3] - 0.01
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenLink {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    index: usize,
    #[serde(default)]
    allow_absolute: bool,
    password: Option<String>,
}

pub(crate) enum LinkedPdf {
    External(PathBuf),
    Embedded { bytes: Vec<u8>, name: String },
}

pub(crate) struct OpenTarget {
    pub content: LinkedPdf,
    pub password: Option<String>,
    original_path: Option<String>,
    destination: Object,
    new_window: Option<bool>,
}

pub(crate) fn open_target(
    pdf: &Document,
    source_path: Option<&Path>,
    args: Value,
    max_embedded_bytes: usize,
) -> Result<OpenTarget, String> {
    let args: OpenLink = decode(args)?;
    let page = page_annotations(pdf, page_id(pdf, args.page)?)?;
    let (_, annotation) = selected_link(pdf, &page.after, args.index)?;
    let action = dictionary_value(pdf, annotation, b"A")
        .ok_or("the selected link does not open another PDF")?;
    if action.has(b"Next") {
        return Err("chained link actions are unsupported".into());
    }
    let destination = deref_key(pdf, action, b"D")
        .ok_or("the PDF link has no destination")?
        .clone();
    let new_window = deref_key(pdf, action, b"NewWindow").and_then(|value| value.as_bool().ok());
    let (content, original_path) = match deref_key(pdf, action, b"S")
        .and_then(|value| value.as_name().ok())
    {
        Some(b"GoToR") => {
            let file_spec =
                deref_key(pdf, action, b"F").ok_or("the remote PDF link has no file")?;
            let raw_path = file_spec_name(pdf, file_spec).ok_or("invalid linked PDF filename")?;
            if raw_path.is_empty()
                || raw_path.chars().any(char::is_control)
                || raw_path.contains("://")
                || raw_path.starts_with("//")
                || raw_path.starts_with("\\\\")
            {
                return Err("the remote PDF link must refer to a local file".into());
            }
            let file = PathBuf::from(&raw_path);
            let path = if file.is_absolute() {
                if !args.allow_absolute {
                    return Err("absolute file links need allow_absolute: true".into());
                }
                file
            } else {
                if raw_path.contains('\\') || raw_path.contains(':') {
                    return Err("invalid relative local PDF filename".into());
                }
                let parent = source_path
                    .and_then(Path::parent)
                    .filter(|path| !path.as_os_str().is_empty())
                    .ok_or("Save the source PDF before following a relative link")?;
                parent.join(file)
            };
            (LinkedPdf::External(path), Some(raw_path))
        }
        Some(b"GoToE") => {
            if action.has(b"F") {
                return Err("an embedded link to an external parent PDF is unsupported".into());
            }
            let target =
                dictionary_value(pdf, action, b"T").ok_or("missing embedded PDF target")?;
            if deref_key(pdf, target, b"R").and_then(|value| value.as_name().ok()) != Some(b"C")
                || target.has(b"T")
                || target.has(b"P")
                || target.has(b"A")
            {
                return Err("only a directly named child attachment is supported".into());
            }
            let identifier =
                raw_identifier(deref_key(pdf, target, b"N").ok_or("missing embedded PDF name")?)
                    .ok_or("invalid embedded PDF name")?;
            let catalog = pdf.catalog().map_err(|error| error.to_string())?;
            let tree = dictionary_value(pdf, catalog, b"Names")
                .and_then(|names| dictionary_value(pdf, names, b"EmbeddedFiles"))
                .ok_or("the source document has no embedded files")?;
            let file =
                tree_entry(pdf, tree, identifier)?.ok_or("the embedded PDF was not found")?;
            let dictionary = file
                .as_dict()
                .map_err(|_| "invalid embedded PDF file specification")?;
            let name = file_spec_name(pdf, file).ok_or("invalid embedded PDF file name")?;
            let files = dictionary_value(pdf, dictionary, b"EF")
                .ok_or("the attachment has no embedded bytes")?;
            let stream = deref_key(pdf, files, b"UF")
                .or_else(|| deref_key(pdf, files, b"F"))
                .and_then(|value| value.as_stream().ok())
                .ok_or("invalid embedded PDF stream")?;
            let bytes = stream
                .get_plain_content_with_limit(max_embedded_bytes)
                .map_err(|error| format!("could not read the embedded PDF: {error}"))?;
            if bytes.len() > max_embedded_bytes {
                return Err("embedded PDF exceeds the session input limit".into());
            }
            (LinkedPdf::Embedded { bytes, name }, None)
        }
        _ => return Err("the selected link does not open a local or embedded PDF".into()),
    };
    Ok(OpenTarget {
        content,
        password: args.password,
        original_path,
        destination,
        new_window,
    })
}

impl OpenTarget {
    pub(crate) fn report(&self, pdf: &Document, document: Value) -> Result<Value, String> {
        let mut destination;
        let warning;
        if let Some(identifier) = raw_identifier(&self.destination) {
            let name = decode_text_string(&self.destination)
                .unwrap_or_else(|_| String::from_utf8_lossy(identifier).to_string());
            destination = json!({"kind":"named","name":name});
            if let Some(named) = named_destination(pdf, identifier)? {
                if let Some((page, view)) = target_view(pdf, named, false)? {
                    destination["page"] = json!(page);
                    destination["view"] = view;
                    warning = None;
                } else {
                    warning = Some(
                        "Opened the document without navigating because the named target could not be resolved.",
                    );
                }
            } else {
                warning = Some(
                    "Opened the document without navigating because the named target could not be resolved.",
                );
            }
        } else {
            let (page, view) = target_view(pdf, &self.destination, true)?
                .ok_or("invalid remote PDF destination")?;
            destination = json!({"kind":"page","page":page,"view":view});
            warning = (page > pdf.get_pages().len())
                .then_some("Opened the document without navigating because the link points past the last page.");
        }
        let mut result = json!({"document":document,"destination":destination,
            "destination_applied":warning.is_none(),"warning":warning,"new_window_hint":self.new_window});
        match &self.content {
            LinkedPdf::External(_) => result["path"] = json!(self.original_path),
            LinkedPdf::Embedded { name, .. } => result["embedded_file"] = json!(name),
        }
        Ok(result)
    }
}

fn file_spec_name(pdf: &Document, file: &Object) -> Option<String> {
    let file = pdf.dereference(file).ok()?.1;
    let name = if let Ok(dictionary) = file.as_dict() {
        deref_key(pdf, dictionary, b"UF").or_else(|| deref_key(pdf, dictionary, b"F"))?
    } else {
        file
    };
    decode_text_string(name).ok()
}

fn raw_identifier(value: &Object) -> Option<&[u8]> {
    match value {
        Object::Name(bytes) | Object::String(bytes, _) => Some(bytes),
        _ => None,
    }
}

fn deref_key<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    pdf.dereference(dictionary.get(key).ok()?)
        .ok()
        .map(|(_, object)| object)
}

fn tree_entry<'a>(
    pdf: &'a Document,
    tree: &'a Dictionary,
    key: &[u8],
) -> Result<Option<&'a Object>, String> {
    let mut pending = vec![tree];
    let mut seen = BTreeSet::new();
    let mut entries = 0;
    while let Some(node) = pending.pop() {
        if !seen.insert(std::ptr::from_ref(node)) {
            continue;
        }
        if seen.len() > 10_000 {
            return Err("PDF name tree depth or node limit exceeded".into());
        }
        if let Some(pairs) =
            deref_key(pdf, node, b"Names").and_then(|object| object.as_array().ok())
        {
            entries += pairs.len() / 2;
            if entries > 100_000 {
                return Err("PDF name tree entry limit exceeded".into());
            }
            for [name, value] in pairs.as_chunks::<2>().0 {
                if raw_identifier(name) == Some(key) {
                    return Ok(pdf.dereference(value).ok().map(|(_, object)| object));
                }
            }
        }
        if let Some(children) =
            deref_key(pdf, node, b"Kids").and_then(|object| object.as_array().ok())
        {
            if pending.len() + children.len() > 10_000 {
                return Err("PDF name tree node limit exceeded".into());
            }
            for child in children {
                if let Ok((_, child)) = pdf.dereference(child)
                    && let Ok(dictionary) = child.as_dict()
                {
                    pending.push(dictionary);
                }
            }
        }
    }
    Ok(None)
}

fn named_destination<'a>(
    pdf: &'a Document,
    identifier: &[u8],
) -> Result<Option<&'a Object>, String> {
    let catalog = pdf.catalog().map_err(|error| error.to_string())?;
    if let Some(object) = dictionary_value(pdf, catalog, b"Dests")
        .and_then(|destinations| deref_key(pdf, destinations, identifier))
    {
        return Ok(Some(object));
    }
    if let Some(tree) = dictionary_value(pdf, catalog, b"Names")
        .and_then(|names| dictionary_value(pdf, names, b"Dests"))
    {
        return tree_entry(pdf, tree, identifier);
    }
    Ok(None)
}

fn target_view(
    pdf: &Document,
    object: &Object,
    remote: bool,
) -> Result<Option<(usize, Value)>, String> {
    let object = if let Ok(dictionary) = object.as_dict() {
        deref_key(pdf, dictionary, b"D").ok_or("invalid PDF destination dictionary")?
    } else {
        object
    };
    let values = object
        .as_array()
        .map_err(|_| "invalid PDF destination array")?;
    let target = values.first().ok_or("missing destination page")?;
    let page = if remote {
        target
            .as_i64()
            .ok()
            .and_then(|page| usize::try_from(page).ok())
            .and_then(|page| page.checked_add(1))
    } else {
        let id = target
            .as_reference()
            .map_err(|_| "invalid named destination page")?;
        pdf.get_pages()
            .into_iter()
            .find_map(|(page, current)| (current == id).then_some(page as usize))
    };
    let Some(page) = page else {
        return Ok(None);
    };
    let fit = values
        .get(1)
        .and_then(|value| value.as_name().ok())
        .ok_or("missing destination view")?;
    let coord = |index| values.get(index).and_then(number);
    let view = match fit {
        b"Fit" | b"FitB" => json!({"kind":"fit"}),
        b"FitH" | b"FitBH" => json!({"kind":"fit_h","top":coord(2)}),
        b"FitV" | b"FitBV" => json!({"kind":"fit_v","left":coord(2)}),
        b"XYZ" => json!({"kind":"xyz","left":coord(2),"top":coord(3),"zoom":coord(4)}),
        b"FitR" => {
            let rect = (2..6)
                .map(|index| coord(index).ok_or("invalid fit rectangle"))
                .collect::<Result<Vec<_>, _>>()?;
            json!({"kind":"fit_r","rect":rect})
        }
        _ => return Err("unsupported destination view".into()),
    };
    Ok(Some((page, view)))
}
