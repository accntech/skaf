use std::collections::{BTreeMap, BTreeSet, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary, text_string};
use serde::Deserialize;
use serde_json::{Value, json};

const STYLES: &[&str] = &[
    "none", "Split", "Blinds", "Box", "Wipe", "Dissolve", "Glitter", "R", "Fly", "Push", "Cover",
    "Uncover", "Fade",
];
const LABELS: &[&str] = &[
    "decimal",
    "upper-roman",
    "lower-roman",
    "upper-alpha",
    "lower-alpha",
    "none",
];

pub(crate) fn names() -> &'static [&'static str] {
    &["page_set_box", "page_transition_set", "page_number"]
}

pub(crate) fn tools() -> Vec<Value> {
    let index = json!({"type":"integer","minimum":1});
    let number = json!({"type":"number","minimum":0});
    let pages = json!({"type":"array","minItems":1,"items":index});
    let tool = |name, description, command: Option<&str>, required: &[&str], properties| {
        json!({
            "name":name,"description":description,"read_only":false,"command":command,
            "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}
        })
    };
    vec![
        tool(
            "page_set_box",
            "Change the visible or production box of selected PDF pages.",
            Some("page.boxes"),
            &["doc"],
            json!({
                "doc":index,"pages":pages,"box":{"type":"string","enum":["crop","trim","bleed","art","media"]},
                "margins":{"type":"array","minItems":4,"maxItems":4,"items":number},
                "rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}}
            }),
        ),
        tool(
            "page_transition_set",
            "Set presentation effects and timers for selected pages.",
            None,
            &["doc"],
            json!({
                "doc":index,"pages":pages,"style":{"type":"string","enum":STYLES},"duration":number,
                "dimension":{"type":"string","enum":["horizontal","vertical"]},
                "motion":{"type":"string","enum":["inward","outward"]},"direction":{},"display":number,
                "scale":{"type":"number","exclusiveMinimum":0},"opaque":{"type":"boolean"}
            }),
        ),
        tool(
            "page_number",
            "Assign page labels within a range while preserving labels outside it.",
            None,
            &["doc", "from", "to"],
            json!({
                "doc":index,"from":index,"to":index,"start":index,"prefix":{"type":"string"},"style":{"type":"string","enum":LABELS}
            }),
        ),
    ]
}

pub(crate) struct Change {
    label: &'static str,
    properties: Vec<Property>,
}

struct Property {
    target: ObjectId,
    key: &'static str,
    before: Option<Object>,
    after: Option<Object>,
}

impl Change {
    pub(crate) fn label(&self) -> &'static str {
        self.label
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for change in &self.properties {
            pdf.get_dictionary(change.target)
                .map_err(|error| error.to_string())?;
        }
        for change in &self.properties {
            let object = pdf
                .get_dictionary_mut(change.target)
                .map_err(|error| error.to_string())?;
            if let Some(value) = if forward {
                &change.after
            } else {
                &change.before
            } {
                object.set(change.key, value.clone());
            } else {
                object.remove(change.key.as_bytes());
            }
        }
        Ok(())
    }
}

impl Property {
    fn new(
        pdf: &Document,
        target: ObjectId,
        key: &'static str,
        after: Option<Object>,
    ) -> Result<Self, String> {
        let object = pdf
            .get_dictionary(target)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            target,
            key,
            before: object.get(key.as_bytes()).ok().cloned(),
            after,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoxOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    pages: Option<Vec<u32>>,
    #[serde(rename = "box", default)]
    kind: BoxKind,
    margins: Option<[f32; 4]>,
    rect: Option<[f32; 4]>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum BoxKind {
    #[default]
    Crop,
    Trim,
    Bleed,
    Art,
    Media,
}

impl BoxKind {
    fn key(self) -> &'static str {
        match self {
            Self::Crop => "CropBox",
            Self::Trim => "TrimBox",
            Self::Bleed => "BleedBox",
            Self::Art => "ArtBox",
            Self::Media => "MediaBox",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransitionOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    pages: Option<Vec<u32>>,
    style: Option<String>,
    duration: Option<f32>,
    dimension: Option<String>,
    motion: Option<String>,
    direction: Option<Value>,
    display: Option<f32>,
    scale: Option<f32>,
    opaque: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NumberOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    from: usize,
    to: usize,
    prefix: Option<String>,
    start: Option<usize>,
    style: Option<String>,
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|error| error.to_string())
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let operation = match name {
        "page_set_box" => plan_box(pdf, decode(args)?)?,
        "page_transition_set" => plan_transitions(pdf, decode(args)?)?,
        "page_number" => plan_number(pdf, decode(args)?)?,
        _ => return Err(format!("unknown tool {name:?}")),
    };
    operation.apply(pdf, true)?;
    let extras = match name {
        "page_set_box" => dimensions(pdf).map(|sizes| json!({"page_sizes":sizes})),
        "page_number" => labels(pdf).map(|labels| json!({"labels":labels})),
        _ => Ok(json!({})),
    };
    match extras {
        Ok(extras) => Ok((extras, operation)),
        Err(error) => {
            operation.apply(pdf, false)?;
            Err(error)
        }
    }
}

fn page_selection(pdf: &Document, pages: Option<&[u32]>) -> Result<Vec<(u32, ObjectId)>, String> {
    let all = pdf.get_pages();
    if let Some(pages) = pages {
        if pages.is_empty() {
            return Err("no pages selected".into());
        }
        pages
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|page| {
                Ok((
                    page,
                    *all.get(&page)
                        .ok_or_else(|| format!("page {page} does not exist"))?,
                ))
            })
            .collect()
    } else {
        Ok(all.into_iter().collect())
    }
}

fn page_rectangle(
    inspect: &crate::pdf::Summary<'_>,
    page: ObjectId,
    key: &[u8],
) -> Option<[f32; 4]> {
    let coords = inspect.inherited(page, key)?.as_array().ok()?;
    let [x0, y0, x1, y1] = coords.as_slice() else {
        return None;
    };
    Some(ordered([
        x0.as_float().ok()?,
        y0.as_float().ok()?,
        x1.as_float().ok()?,
        y1.as_float().ok()?,
    ]))
}

fn ordered([x0, y0, x1, y1]: [f32; 4]) -> [f32; 4] {
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

fn intersection(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn screen_rect(
    [x0, y0, x1, y1]: [f32; 4],
    [left, bottom, right, top]: [f32; 4],
    unit: f32,
    rotation: i64,
) -> Result<[f32; 4], String> {
    let point = |x: f32, y: f32| match rotation.rem_euclid(360) {
        0 => Ok((left + x / unit, top - y / unit)),
        90 => Ok((left + y / unit, bottom + x / unit)),
        180 => Ok((right - x / unit, bottom + y / unit)),
        270 => Ok((right - y / unit, top - x / unit)),
        _ => Err(String::from("invalid page rotation")),
    };
    let (x0, y0) = point(x0, y0)?;
    let (x1, y1) = point(x1, y1)?;
    Ok(ordered([x0, y0, x1, y1]))
}

fn dimensions(pdf: &Document) -> Result<Vec<[f32; 2]>, String> {
    let inspect = crate::pdf::Summary { document: pdf };
    pdf.get_pages()
        .iter()
        .map(|(number, &page)| {
            inspect
                .dimensions(page)
                .ok_or_else(|| format!("page {number} has invalid dimensions"))
        })
        .collect()
}

fn plan_box(pdf: &Document, args: BoxOptions) -> Result<Change, String> {
    if args.rect.is_some() && args.margins.is_some() {
        return Err("Set the page box using either margins or rect".into());
    }
    if matches!(args.kind, BoxKind::Media) && args.rect.is_none() && args.margins.is_none() {
        return Err("A page must retain its media box".into());
    }
    if args.margins.is_some_and(|margins| {
        margins
            .into_iter()
            .any(|value| !value.is_finite() || value < 0.0)
    }) || args
        .rect
        .is_some_and(|rect| rect.into_iter().any(|value| !value.is_finite()))
    {
        return Err("invalid page box coordinates".into());
    }
    let inspect = crate::pdf::Summary { document: pdf };
    let mut properties = Vec::new();
    for (number, page) in page_selection(pdf, args.pages.as_deref())? {
        let media = page_rectangle(&inspect, page, b"MediaBox")
            .ok_or_else(|| format!("page {number} has no media box"))?;
        let crop = intersection(
            media,
            page_rectangle(&inspect, page, b"CropBox").unwrap_or(media),
        );
        let unit = inspect
            .inherited(page, b"UserUnit")
            .and_then(|value| value.as_float().ok())
            .unwrap_or(1.0);
        let rotation = inspect
            .inherited(page, b"Rotate")
            .and_then(|value| value.as_i64().ok())
            .unwrap_or(0);
        if !unit.is_finite() || unit <= 0.0 {
            return Err(format!("page {number} has an invalid user unit"));
        }
        let area = if let Some([left, bottom, right, top]) = args.margins {
            Some([
                media[0] + left,
                media[1] + bottom,
                media[2] - right,
                media[3] - top,
            ])
        } else if let Some(rect) = args.rect {
            let area = screen_rect(rect, crop, unit, rotation)?;
            Some(if matches!(args.kind, BoxKind::Media) {
                area
            } else {
                intersection(area, media)
            })
        } else {
            // An inherited crop box remains in the page tree after direct removal.
            // Override it with the media bounds to reset the visible area.
            let inherited_crop = pdf
                .get_dictionary(page)
                .ok()
                .and_then(|dictionary| dictionary.get(b"Parent").ok()?.as_reference().ok())
                .and_then(|parent| inspect.inherited(parent, b"CropBox"));
            (matches!(args.kind, BoxKind::Crop) && inherited_crop.is_some()).then_some(media)
        };
        if let Some([x0, y0, x1, y1]) = area
            && ((x1 - x0) * unit < 1.0 || (y1 - y0) * unit < 1.0)
        {
            return Err(format!("page {number} would be smaller than a point"));
        }
        properties.push(Property::new(
            pdf,
            page,
            args.kind.key(),
            area.map(|rect| Object::Array(rect.into_iter().map(Object::from).collect())),
        )?);
    }
    Ok(Change {
        label: if matches!(args.kind, BoxKind::Crop) {
            "Crop page"
        } else {
            "Set page boxes"
        },
        properties,
    })
}

fn plan_transitions(pdf: &Document, args: TransitionOptions) -> Result<Change, String> {
    let style = args.style.as_deref().unwrap_or("none");
    if !STYLES.contains(&style) {
        return Err(format!(
            "unknown transition style {style:?}; one of {}",
            STYLES[1..].join(", ")
        ));
    }
    let valid_time =
        |value: Option<f32>| value.is_none_or(|value| value.is_finite() && value >= 0.0);
    if !valid_time(args.duration)
        || !valid_time(args.display)
        || args
            .scale
            .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err("invalid page transition duration or scale".into());
    }
    let dimension = match args.dimension.as_deref() {
        None | Some("horizontal") => "H",
        Some("vertical") => "V",
        _ => return Err("invalid transition dimension".into()),
    };
    let motion = match args.motion.as_deref() {
        None | Some("inward") => "I",
        Some("outward") => "O",
        _ => return Err("invalid transition motion".into()),
    };
    let direction = match args.direction {
        None => Object::Integer(0),
        Some(Value::String(s)) if s == "none" => Object::Name(b"None".to_vec()),
        Some(value) => match value.as_i64() {
            Some(angle @ (0 | 90 | 180 | 270 | 315)) => Object::Integer(angle),
            _ => return Err("invalid transition direction".into()),
        },
    };
    let after = if style == "none" {
        None
    } else {
        let mut transition =
            dictionary! { "Type"=>"Trans","S"=>style,"D"=>args.duration.unwrap_or(1.0) };
        if matches!(style, "Split" | "Blinds") {
            transition.set("Dm", dimension);
        }
        if matches!(style, "Split" | "Box" | "Fly") {
            transition.set("M", motion);
        }
        if matches!(
            style,
            "Wipe" | "Glitter" | "Fly" | "Cover" | "Uncover" | "Push"
        ) {
            transition.set("Di", direction);
        }
        if style == "Fly" {
            transition.set("SS", args.scale.unwrap_or(1.0));
            transition.set("B", args.opaque.unwrap_or(false));
        }
        Some(Object::Dictionary(transition))
    };
    let mut properties = Vec::new();
    for (_, page) in page_selection(pdf, args.pages.as_deref())? {
        properties.push(Property::new(pdf, page, "Trans", after.clone())?);
        properties.push(Property::new(
            pdf,
            page,
            "Dur",
            args.display.map(Object::from),
        )?);
    }
    Ok(Change {
        label: "Set page transitions",
        properties,
    })
}

pub(crate) fn transitions(pdf: &Document) -> Result<Vec<Value>, String> {
    let mut output = Vec::new();
    for (number, page) in pdf.get_pages() {
        let page = pdf
            .get_dictionary(page)
            .map_err(|error| error.to_string())?;
        let read = |dictionary: &Dictionary, key: &[u8]| -> Option<Object> {
            Some(pdf.dereference(dictionary.get(key).ok()?).ok()?.1.clone())
        };
        let details = read(page, b"Trans").and_then(|object| object.as_dict().ok().cloned());
        let display = read(page, b"Dur").and_then(|value| value.as_float().ok());
        if details.is_none() && display.is_none() {
            continue;
        }
        let details = details.unwrap_or_default();
        let name = |key| {
            read(&details, key).and_then(|value| {
                value
                    .as_name()
                    .ok()
                    .map(|name| String::from_utf8_lossy(name).into_owned())
            })
        };
        let direction = match read(&details, b"Di") {
            Some(Object::Name(name)) if name == b"None" => Value::Null,
            Some(Object::Integer(angle)) => json!(angle),
            _ => json!(0),
        };
        output.push(json!({
            "page":number,"style":name(b"S"),"display":display,"direction":direction,
            "duration":read(&details,b"D").and_then(|value|value.as_float().ok()).unwrap_or(1.0),
            "horizontal":name(b"Dm").as_deref()!=Some("V"),"inward":name(b"M").as_deref()!=Some("O"),
            "opaque":read(&details,b"B").and_then(|value|value.as_bool().ok()).unwrap_or(false),
            "scale":read(&details,b"SS").and_then(|value|value.as_float().ok()).unwrap_or(1.0)
        }));
    }
    Ok(output)
}

fn plan_number(pdf: &Document, args: NumberOptions) -> Result<Change, String> {
    let count = pdf.get_pages().len();
    let first = args.from.checked_sub(1).ok_or("invalid page label range")?;
    if args.from > args.to || args.to > count || args.start == Some(0) {
        return Err("invalid page label range".into());
    }
    let style = match args.style.as_deref().unwrap_or("decimal") {
        "decimal" => Some("D"),
        "upper-roman" => Some("R"),
        "lower-roman" => Some("r"),
        "upper-alpha" => Some("A"),
        "lower-alpha" => Some("a"),
        "none" => None,
        _ => return Err("invalid page label style".into()),
    };
    let start = i64::try_from(args.start.unwrap_or(1)).map_err(|_| "invalid label start")?;
    let mut entries = number_tree(pdf)?;
    let resume = (args.to < count)
        .then(|| label_descriptor(&entries, args.to))
        .transpose()?;
    entries.retain(|&key, _| key < first || key >= args.to);
    let mut entry = Dictionary::new();
    if let Some(style) = style {
        entry.set("S", style);
        entry.set("St", start);
    }
    if let Some(prefix) = args.prefix {
        entry.set("P", text_string(&prefix));
    }
    entries.insert(first, entry);
    if let Some(resume) = resume {
        entries.insert(args.to, resume);
    }
    let nums: Vec<Object> = entries
        .into_iter()
        .flat_map(|(key, entry)| [Object::Integer(key as i64), Object::Dictionary(entry)])
        .collect();
    let root = pdf
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(|error| error.to_string())?;
    let property = Property::new(
        pdf,
        root,
        "PageLabels",
        Some(Object::Dictionary(dictionary! {"Nums"=>nums})),
    )?;
    Ok(Change {
        label: "Number pages",
        properties: vec![property],
    })
}

fn number_tree(pdf: &Document) -> Result<BTreeMap<usize, Dictionary>, String> {
    let mut entries = BTreeMap::new();
    let catalog = pdf.catalog().map_err(|error| error.to_string())?;
    let Ok(root) = catalog.get(b"PageLabels") else {
        return Ok(entries);
    };
    let mut pending = vec![root];
    let mut seen = HashSet::new();
    let resolve = |value| {
        pdf.dereference(value)
            .map(|(_, resolved)| resolved)
            .map_err(|error| error.to_string())
    };
    while let Some(node) = pending.pop() {
        let node = resolve(node)?
            .as_dict()
            .map_err(|error| error.to_string())?;
        if !seen.insert(std::ptr::from_ref(node)) || seen.len() > 10_000 {
            return Err("invalid or excessive page label number tree".into());
        }
        if let Ok(values) = node.get(b"Nums") {
            let array = resolve(values)?
                .as_array()
                .map_err(|error| error.to_string())?;
            let (pairs, remainder) = array.as_chunks::<2>();
            if !remainder.is_empty() || entries.len() + pairs.len() > 100_000 {
                return Err("invalid or excessive page label number tree".into());
            }
            for [page, descriptor] in pairs {
                let key = page
                    .as_i64()
                    .ok()
                    .and_then(|page| usize::try_from(page).ok())
                    .ok_or("invalid page label index")?;
                let descriptor = resolve(descriptor)?
                    .as_dict()
                    .map_err(|error| error.to_string())?;
                entries.insert(key, descriptor.clone());
            }
        }
        if let Ok(children) = node.get(b"Kids") {
            let children = resolve(children)?
                .as_array()
                .map_err(|error| error.to_string())?;
            pending.extend(children);
        }
    }
    Ok(entries)
}

fn label_descriptor(
    entries: &BTreeMap<usize, Dictionary>,
    page: usize,
) -> Result<Dictionary, String> {
    let Some((&key, item)) = entries.range(..=page).next_back() else {
        return Ok(
            dictionary! {"S"=>"D","St"=>i64::try_from(page+1).map_err(|_|"invalid page number")?},
        );
    };
    let mut item = item.clone();
    if item.has(b"S") {
        let start = item.get(b"St").and_then(Object::as_i64).unwrap_or(1);
        let count = start
            .checked_add(i64::try_from(page - key).map_err(|_| "invalid page label start")?)
            .ok_or("invalid page label start")?;
        item.set("St", count);
    }
    Ok(item)
}

fn labels(pdf: &Document) -> Result<Vec<String>, String> {
    let entries = number_tree(pdf)?;
    (0..pdf.get_pages().len())
        .map(|page| {
            let descriptor = label_descriptor(&entries, page)?;
            let mut label = descriptor
                .get(b"P")
                .ok()
                .and_then(|object| lopdf::decode_text_string(object).ok())
                .unwrap_or_default();
            let number = descriptor.get(b"St").and_then(Object::as_i64).unwrap_or(1);
            let style = descriptor.get(b"S").and_then(Object::as_name).ok();
            let addition = match style {
                None => String::new(),
                Some(b"D") => number.to_string(),
                Some(b"A" | b"a") if (1..=26_000).contains(&number) => {
                    let start = if style == Some(b"A") { b'A' } else { b'a' };
                    char::from(start + ((number - 1) % 26) as u8)
                        .to_string()
                        .repeat(((number - 1) / 26 + 1) as usize)
                }
                Some(b"R" | b"r") if (1..=10_000).contains(&number) => {
                    let mut n = number;
                    let mut digits = String::new();
                    for (value, letter) in [
                        (1000, "M"),
                        (900, "CM"),
                        (500, "D"),
                        (400, "CD"),
                        (100, "C"),
                        (90, "XC"),
                        (50, "L"),
                        (40, "XL"),
                        (10, "X"),
                        (9, "IX"),
                        (5, "V"),
                        (4, "IV"),
                        (1, "I"),
                    ] {
                        while n >= value {
                            digits.push_str(letter);
                            n -= value;
                        }
                    }
                    if style == Some(b"r") {
                        digits.to_ascii_lowercase()
                    } else {
                        digits
                    }
                }
                _ => return Err("unsupported page label style or number".into()),
            };
            label.push_str(&addition);
            Ok(label)
        })
        .collect()
}
