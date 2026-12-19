use std::collections::{BTreeMap, BTreeSet};

use kurbo::Affine;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, decode_text_string, dictionary};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

const MAX_DEPTH: usize = 64;
const MAX_OBJECTS: usize = 200_000;
const MAX_CONTENT: usize = 32 * 1024 * 1024;
const MM: f64 = 25.4 / 72.0;

pub(crate) fn names() -> &'static [&'static str] {
    &[
        "doc_fix_hairlines",
        "doc_printer_marks",
        "doc_rename_ink",
        "doc_convert_colours",
        "doc_convert_spots",
    ]
}

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let pages = json!({"type":"array","minItems":1,"items":doc});
    let flag = json!({"type":"boolean"});
    let required = json!(["doc"]);
    let name = json!({"type":"string","maxLength":381,"minLength":1});
    [
        ("print_inks","Inventory spot and process inks by name and page resource.",None,true,json!({"doc":doc}),required.clone()),
        ("print_readiness","Inspect page geometry, image resolution, fonts, and print color settings.",None,true,json!({"doc":doc}),required.clone()),
        ("doc_fix_hairlines","Raise the effective width of narrow strokes.",Some("prepress.hairlines"),false,
         json!({"doc":doc,"pages":pages,"narrower_than":{"type":"number","minimum":0},
                "width":{"type":"number","exclusiveMinimum":0},"patterns":flag,"type3":flag}),required.clone()),
        ("doc_rename_ink","Rename a spot colorant in PDF resources.",None,false,
         json!({"doc":doc,"from":name,"to":name}),json!(["doc","from","to"])),
        ("doc_printer_marks","Add removable trim, bleed, and registration marks.",Some("prepress.marks"),false,
         json!({"doc":doc,"pages":pages,"trim":flag,"bleed":flag,"registration":flag,
            "color_bars":flag,"page_info":flag,"replace":flag,"label":{"type":"string"},"date":{"type":"string"},
            "line_weight":{"type":"number","minimum":0.1,"maximum":4},"make_room":{"type":"number","maximum":288}}),required.clone()),
        ("doc_convert_colours","Convert supported painting operations into a device color space.",Some("prepress.convert_colors"),false,
         json!({"doc":doc,"pages":pages,"to":{"type":"string","enum":["gray","rgb","cmyk"]},"preserve_black":flag,"images":flag,"annotations":flag}),required.clone()),
        ("doc_convert_spots","Replace selected spot paints with their CMYK tint.",None,false,
         json!({"doc":doc,"inks":{"type":"array","items":{"type":"string"}}}),required),
    ].into_iter().map(|(name,description,command,read_only,properties,required)|json!({
        "name":name,"description":description,"command":command,"read_only":read_only,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties},
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocArg {
    #[serde(rename = "doc")]
    _doc: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    #[serde(rename = "doc")]
    _doc: usize,
    from: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hairlines {
    #[serde(rename = "doc")]
    _doc: usize,
    pages: Option<Vec<u32>>,
    narrower_than: Option<f64>,
    width: Option<f64>,
    #[serde(default)]
    patterns: bool,
    #[serde(default)]
    type3: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marks {
    #[serde(rename = "doc")]
    _doc: usize,
    pages: Option<Vec<u32>>,
    trim: Option<bool>,
    bleed: Option<bool>,
    registration: Option<bool>,
    color_bars: Option<bool>,
    page_info: Option<bool>,
    replace: Option<bool>,
    label: Option<String>,
    date: Option<String>,
    line_weight: Option<f64>,
    make_room: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Device {
    Gray,
    Rgb,
    Cmyk,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Colours {
    #[serde(rename = "doc")]
    _doc: usize,
    pages: Option<Vec<u32>>,
    to: Option<Device>,
    preserve_black: Option<bool>,
    images: Option<bool>,
    #[serde(default)]
    annotations: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spots {
    #[serde(rename = "doc")]
    _doc: usize,
    inks: Option<Vec<String>>,
}

struct Update {
    id: ObjectId,
    before: Option<Object>,
    after: Object,
}

pub(crate) struct Change {
    label: &'static str,
    updates: Vec<Update>,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for update in &self.updates {
            let object = if forward {
                Some(&update.after)
            } else {
                update.before.as_ref()
            };
            if let Some(object) = object {
                pdf.objects.insert(update.id, object.clone());
                pdf.max_id = pdf.max_id.max(update.id.0);
            } else {
                pdf.objects.remove(&update.id);
            }
        }
        Ok(())
    }
}

pub(crate) fn inspect(tool: &str, pdf: &Document, args: Value) -> Result<Value, String> {
    let _: DocArg = decode(args)?;
    match tool {
        "print_inks" => Ok(inks_result(&Inventory::read(pdf))),
        "print_readiness" => readiness(pdf),
        _ => Err(format!("unknown print tool {tool:?}")),
    }
}

pub(crate) fn change(
    tool: &str,
    pdf: &mut Document,
    name: &str,
    args: Value,
) -> Result<(Value, Option<Change>), String> {
    let mut working = pdf.clone();
    let (label, result) = match tool {
        "doc_rename_ink" => ("Rename ink", rename(&mut working, decode(args)?)?),
        "doc_fix_hairlines" => ("Fix hairlines", hairlines(&mut working, decode(args)?)?),
        "doc_printer_marks" => (
            "Add printer marks",
            printer_marks(&mut working, name, decode(args)?)?,
        ),
        "doc_convert_colours" => (
            "Convert colours",
            convert_colours(&mut working, decode(args)?)?,
        ),
        "doc_convert_spots" => (
            "Convert spots to process",
            convert_spots(&mut working, decode(args)?)?,
        ),
        _ => return Err(format!("unknown print tool {tool:?}")),
    };
    let updates: Vec<_> = working
        .objects
        .iter()
        .filter_map(|(&id, after)| {
            let before = pdf.objects.get(&id);
            (before != Some(after)).then(|| Update {
                id,
                before: before.cloned(),
                after: after.clone(),
            })
        })
        .collect();
    let history = (!updates.is_empty()).then_some(Change { label, updates });
    *pdf = working;
    Ok((result, history))
}

fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn decode<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(explain)
}

fn resolve<'a>(pdf: &'a Document, object: &'a Object) -> Option<&'a Object> {
    match object {
        Object::Reference(id) => pdf.get_object(*id).ok(),
        _ => Some(object),
    }
}
fn lookup<'a>(pdf: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    resolve(pdf, dict.get(key).ok()?)
}
fn dict<'a>(pdf: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    lookup(pdf, dict, key)?.as_dict().ok()
}

fn selected(pdf: &Document, pages: Option<Vec<u32>>) -> Result<Vec<(u32, ObjectId)>, String> {
    let all = pdf.get_pages();
    if let Some(pages) = pages {
        if pages.is_empty() || pages.iter().any(|p| !all.contains_key(p)) {
            return Err("selected page is out of range".into());
        }
        Ok(pages
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|page| (page, all[&page]))
            .collect())
    } else {
        Ok(all.into_iter().collect())
    }
}

fn page_resources(pdf: &Document, page: ObjectId) -> Dictionary {
    let summary = crate::pdf::Summary { document: pdf };
    summary
        .inherited(page, b"Resources")
        .and_then(|raw| resolve(pdf, raw))
        .and_then(|value| value.as_dict().ok())
        .cloned()
        .unwrap_or_default()
}

fn process(name: &[u8]) -> bool {
    matches!(name, b"Cyan" | b"Magenta" | b"Yellow" | b"Black")
}
fn ink_name(name: &[u8]) -> String {
    use std::fmt::Write as _;
    if let Ok(value) = std::str::from_utf8(name) {
        return value.replace('#', "#23");
    }
    let mut escaped = String::new();
    for &byte in name {
        if byte.is_ascii_graphic() && byte != b'#' || byte == b' ' {
            escaped.push(char::from(byte));
        } else {
            write!(escaped, "#{byte:02X}").expect("formatting into a string cannot fail");
        }
    }
    escaped
}
fn decode_name(name: &str) -> Result<Vec<u8>, String> {
    let bytes = name.as_bytes();
    let mut result = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'#' {
            let a = bytes
                .get(i + 1)
                .and_then(|byte| char::from(*byte).to_digit(16));
            let b = bytes
                .get(i + 2)
                .and_then(|byte| char::from(*byte).to_digit(16));
            if let (Some(a), Some(b)) = (a, b) {
                result.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
            return Err("ink names use two hexadecimal digits after #".into());
        }
        result.push(byte);
        i += 1;
    }
    if result.is_empty() || result.len() > 127 || result.contains(&0) {
        return Err("invalid PDF ink name length or byte".into());
    }
    Ok(result)
}

#[derive(Default)]
struct Ink {
    alternate: BTreeSet<String>,
    pages: BTreeSet<u32>,
}

struct Inventory {
    inks: BTreeMap<Vec<u8>, Ink>,
    complete: bool,
    budget: usize,
}

fn color_family(pdf: &Document, value: &Object) -> String {
    let Some(value) = resolve(pdf, value) else {
        return "Unknown".into();
    };
    let kind = match value {
        Object::Name(name) => Some(name.as_slice()),
        Object::Array(values) => values.first().and_then(|value| value.as_name().ok()),
        _ => None,
    };
    kind.map(|name| String::from_utf8_lossy(name).into_owned())
        .unwrap_or_else(|| "Unknown".into())
}

impl Inventory {
    fn read(pdf: &Document) -> Self {
        let mut inventory = Self {
            inks: BTreeMap::new(),
            complete: true,
            budget: MAX_OBJECTS,
        };
        let mut seen = BTreeSet::new();
        for (&id, value) in &pdf.objects {
            if seen.insert(id) {
                inventory.scan(pdf, value, None, &mut seen, 0);
            }
            if !inventory.complete && inventory.budget == 0 {
                break;
            }
        }
        for (page, id) in pdf.get_pages() {
            if inventory.budget == 0 {
                break;
            }
            let resources = Object::Dictionary(page_resources(pdf, id));
            let mut scanned = BTreeSet::new();
            inventory.scan(pdf, &resources, Some(page), &mut scanned, 0);
            if let Ok(dictionary) = pdf.get_dictionary(id)
                && let Ok(annots) = dictionary.get(b"Annots")
                && let Some(array) = resolve(pdf, annots).and_then(|value| value.as_array().ok())
            {
                for annotation in array {
                    if let Some(appearance) = resolve(pdf, annotation)
                        .and_then(|value| value.as_dict().ok())
                        .and_then(|dict| dict.get(b"AP").ok())
                    {
                        inventory.scan(pdf, appearance, Some(page), &mut scanned, 0);
                    }
                }
            }
        }
        inventory
    }

    fn scan(
        &mut self,
        pdf: &Document,
        value: &Object,
        page: Option<u32>,
        seen: &mut BTreeSet<ObjectId>,
        depth: usize,
    ) {
        if self.budget == 0 || depth > MAX_DEPTH {
            self.complete = false;
            return;
        }
        self.budget -= 1;
        match value {
            Object::Reference(id) => {
                if seen.insert(*id)
                    && let Ok(value) = pdf.get_object(*id)
                {
                    self.scan(pdf, value, page, seen, depth + 1);
                }
            }
            Object::Array(values) => {
                let first = values.first().and_then(|value| value.as_name().ok());
                if matches!(first, Some(b"Separation" | b"DeviceN")) && values.len() >= 4 {
                    let mut names = Vec::new();
                    if first == Some(b"Separation") {
                        if let Some(name) =
                            resolve(pdf, &values[1]).and_then(|value| value.as_name().ok())
                        {
                            names.push(name);
                        }
                    } else if let Some(array) =
                        resolve(pdf, &values[1]).and_then(|value| value.as_array().ok())
                    {
                        if array.len() > 32 {
                            self.complete = false;
                        }
                        names.extend(array.iter().take(32).filter_map(|name| name.as_name().ok()));
                    }
                    let alternate = color_family(pdf, &values[2]);
                    for name in names {
                        if matches!(name, b"All" | b"None") {
                            continue;
                        }
                        let ink = self.inks.entry(name.to_vec()).or_default();
                        if ink.alternate.len() < 16 || ink.alternate.contains(&alternate) {
                            ink.alternate.insert(alternate.clone());
                        } else {
                            self.complete = false;
                        }
                        if let Some(page) = page {
                            ink.pages.insert(page);
                        }
                    }
                }
                for item in values {
                    self.scan(pdf, item, page, seen, depth + 1);
                }
            }
            Object::Dictionary(dictionary) => self.scan_dict(pdf, dictionary, page, seen, depth),
            Object::Stream(stream) => self.scan_dict(pdf, &stream.dict, page, seen, depth),
            _ => {}
        }
    }

    fn scan_dict(
        &mut self,
        pdf: &Document,
        dictionary: &Dictionary,
        page: Option<u32>,
        seen: &mut BTreeSet<ObjectId>,
        depth: usize,
    ) {
        for (key, value) in dictionary.iter() {
            if page.is_some()
                && matches!(
                    key.as_slice(),
                    b"Parent" | b"P" | b"Pg" | b"Pages" | b"Kids" | b"Metadata"
                )
            {
                continue;
            }
            self.scan(pdf, value, page, seen, depth + 1);
        }
    }
}

fn inks_result(inventory: &Inventory) -> Value {
    let mut entries = Vec::new();
    let mut spots = 0;
    let mut dropped = 0;
    for (name, ink) in &inventory.inks {
        let process = process(name);
        if !process {
            if spots == 1024 {
                dropped += 1;
                continue;
            }
            spots += 1;
        }
        entries.push(json!({"name":ink_name(name),"process":process,"alternates":ink.alternate,"pages":ink.pages}));
    }
    json!({"inks":entries,"dropped":dropped,"complete":inventory.complete})
}

fn rename(pdf: &mut Document, args: Rename) -> Result<Value, String> {
    let from = decode_name(&args.from)?;
    let to = decode_name(&args.to)?;
    if process(&from) || matches!(from.as_slice(), b"All" | b"None") {
        return Err("only a named spot ink may be renamed".into());
    }
    if from == to {
        return Err("the old and new ink names are the same".into());
    }
    let inventory = Inventory::read(pdf);
    if !inventory.complete {
        return Err("the color resource inventory exceeded its traversal limit".into());
    }
    let merged = inventory.inks.contains_key(&to);
    let alternate = inventory
        .inks
        .get(&from)
        .zip(inventory.inks.get(&to))
        .is_some_and(|(a, b)| a.alternate != b.alternate);
    let mut spaces = 0;
    let mut objects = 0;
    let mut refused = 0;
    let mut budget = MAX_OBJECTS;
    for object in pdf.objects.values_mut() {
        let (count, refusals) = rename_inside(object, &from, &to, 0, &mut budget)?;
        spaces += count;
        refused += refusals;
        if count > 0 {
            objects += 1;
        }
    }
    Ok(
        json!({"alternates_differ":alternate,"complete":true,"merged":merged,"objects":objects,"refused":refused,"spaces":spaces}),
    )
}

fn rename_inside(
    value: &mut Object,
    from: &[u8],
    to: &[u8],
    depth: usize,
    budget: &mut usize,
) -> Result<(usize, usize), String> {
    *budget = budget
        .checked_sub(1)
        .ok_or("color resource editing exceeds object limit")?;
    if depth > MAX_DEPTH {
        return Err("color resource editing exceeds depth limit".into());
    }
    let mut count = 0;
    let mut refused = 0;
    match value {
        Object::Array(values) => {
            let kind = values.first().and_then(|value| value.as_name().ok());
            if values.len() >= 4
                && kind == Some(b"Separation")
                && values[1].as_name().ok() == Some(from)
            {
                values[1] = Object::Name(to.to_vec());
                count += 1;
            } else if values.len() >= 4
                && kind == Some(b"DeviceN")
                && let Ok(names) = values[1].as_array_mut()
                && names.iter().any(|name| name.as_name().ok() == Some(from))
            {
                if names.iter().any(|name| name.as_name().ok() == Some(to)) {
                    return Ok((0, 1));
                }
                for name in names {
                    if name.as_name().ok() == Some(from) {
                        *name = Object::Name(to.to_vec());
                    }
                }
                count += 1;
                if let Some(attributes) =
                    values.get_mut(4).and_then(|value| value.as_dict_mut().ok())
                {
                    for key in [b"Colorants".as_slice(), b"MixingHints"] {
                        if let Ok(child) = attributes.get_mut(key)
                            && let Ok(child) = child.as_dict_mut()
                        {
                            rename_key(child, from, to)?;
                            for hint in [b"Solidities".as_slice(), b"DotGain"] {
                                if let Ok(dict) = child.get_mut(hint).and_then(Object::as_dict_mut)
                                {
                                    rename_key(dict, from, to)?;
                                }
                            }
                            if let Ok(order) = child
                                .get_mut(b"PrintingOrder")
                                .and_then(Object::as_array_mut)
                            {
                                for ink in order {
                                    if ink.as_name().ok() == Some(from) {
                                        *ink = Object::Name(to.to_vec());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            for value in values {
                let (n, k) = rename_inside(value, from, to, depth + 1, budget)?;
                count += n;
                refused += k;
            }
        }
        Object::Stream(stream) => {
            let (n, k) = rename_dict(&mut stream.dict, from, to, depth + 1, budget)?;
            count += n;
            refused += k;
        }
        Object::Dictionary(dictionary) => {
            let (n, k) = rename_dict(dictionary, from, to, depth + 1, budget)?;
            count += n;
            refused += k;
        }
        _ => {}
    }
    Ok((count, refused))
}

fn rename_key(dict: &mut Dictionary, from: &[u8], to: &[u8]) -> Result<(), String> {
    if dict.has(from) && dict.has(to) {
        return Err("target already exists in named colorant attributes".into());
    }
    if let Some(value) = dict.remove(from) {
        dict.set(to, value);
    }
    Ok(())
}

fn rename_dict(
    dict: &mut Dictionary,
    from: &[u8],
    to: &[u8],
    depth: usize,
    budget: &mut usize,
) -> Result<(usize, usize), String> {
    if let Ok(info) = dict
        .get_mut(b"SeparationInfo")
        .and_then(Object::as_dict_mut)
        && info.get(b"SeparationName").and_then(Object::as_name).ok() == Some(from)
    {
        info.set("SeparationName", Object::Name(to.to_vec()));
    }
    let (mut count, mut refused) = (0, 0);
    for (_, value) in dict.iter_mut() {
        let (n, k) = rename_inside(value, from, to, depth, budget)?;
        count += n;
        refused += k;
    }
    Ok((count, refused))
}

fn bbox(object: &Object) -> Option<[f64; 4]> {
    let values = object.as_array().ok()?;
    let [a, b, c, d] = values.as_slice() else {
        return None;
    };
    let float = |value: &Object| {
        value
            .as_float()
            .ok()
            .map(f64::from)
            .filter(|value| value.is_finite())
    };
    let (a, b, c, d) = (float(a)?, float(b)?, float(c)?, float(d)?);
    (c > a && d > b).then_some([a, b, c, d])
}

fn dimensions([x, y, r, t]: [f64; 4]) -> [f64; 2] {
    [(r - x) * MM, (t - y) * MM]
}

struct Boxes {
    media: [f64; 4],
    crop: [f64; 4],
    trim: [f64; 4],
    bleed: [f64; 4],
    trim_set: bool,
    bleed_set: bool,
}

fn boxes(pdf: &Document, page: ObjectId) -> Result<Boxes, String> {
    let inherited = crate::pdf::Summary { document: pdf };
    let key = |name| {
        inherited
            .inherited(page, name)
            .and_then(|value| resolve(pdf, value))
            .and_then(bbox)
    };
    let media = key(b"MediaBox").ok_or("page has no valid media box")?;
    let crop = key(b"CropBox").unwrap_or(media);
    let trim = key(b"TrimBox");
    let bleed = key(b"BleedBox");
    Ok(Boxes {
        media,
        crop,
        trim: trim.unwrap_or(crop),
        bleed: bleed.unwrap_or(crop),
        trim_set: trim.is_some(),
        bleed_set: bleed.is_some(),
    })
}

struct ArtworkEvidence {
    images: Vec<Value>,
    resolution_unknown: usize,
    overprint: Option<(u32, Option<ObjectId>)>,
    color: bool,
    cmyk: bool,
    unwalked: Vec<u32>,
    budget: usize,
}

impl ArtworkEvidence {
    fn new() -> Self {
        Self {
            images: Vec::new(),
            resolution_unknown: 0,
            overprint: None,
            color: false,
            cmyk: false,
            unwalked: Vec::new(),
            budget: MAX_OBJECTS,
        }
    }

    fn walk(
        &mut self,
        pdf: &Document,
        number: u32,
        operations: &[Operation],
        resources: &Dictionary,
        mut ctm: Affine,
        ancestors: &mut BTreeSet<ObjectId>,
    ) -> Result<(), String> {
        if ancestors.len() > MAX_DEPTH {
            return Err("form nesting exceeds the print inspection limit".into());
        }
        let mut stack = Vec::new();
        for op in operations {
            self.budget = self
                .budget
                .checked_sub(1)
                .ok_or("print inspection exceeds the operation budget")?;
            match op.operator.as_str() {
                "cm" => ctm *= affine(&op.operands).ok_or("invalid page transformation")?,
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().ok_or("unpaired graphics state restore")?,
                "g" | "G" | "rg" | "RG" => self.color = true,
                "k" | "K" => {
                    self.color = true;
                    self.cmyk = true;
                }
                "cs" | "CS" => {
                    let name = op
                        .operands
                        .first()
                        .and_then(|value| value.as_name().ok())
                        .unwrap_or_default();
                    if let Some(space) = resource(pdf, resources, b"ColorSpace", name) {
                        let family = color_family(pdf, space);
                        self.color |= family.starts_with("Device") || family == "Separation";
                    } else {
                        self.color |= matches!(name, b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK");
                        self.cmyk |= name == b"DeviceCMYK";
                    }
                }
                "gs" => {
                    let name = op
                        .operands
                        .first()
                        .and_then(|value| value.as_name().ok())
                        .ok_or("invalid graphics state operator")?;
                    let value = resource(pdf, resources, b"ExtGState", name)
                        .ok_or("graphics state resource missing")?;
                    let dict = resolve(pdf, value)
                        .and_then(|value| value.as_dict().ok())
                        .ok_or("graphics state resource invalid")?;
                    if self.overprint.is_none()
                        && [b"OP".as_slice(), b"op"]
                            .iter()
                            .any(|key| dict.get(key).and_then(Object::as_bool).ok() == Some(true))
                    {
                        self.overprint = Some((number, value.as_reference().ok()));
                    }
                }
                "Do" => {
                    let name = op
                        .operands
                        .first()
                        .and_then(|value| value.as_name().ok())
                        .ok_or("invalid XObject operator")?;
                    let object = resource(pdf, resources, b"XObject", name)
                        .ok_or("XObject resource missing")?;
                    let stream = resolve(pdf, object)
                        .and_then(|value| value.as_stream().ok())
                        .ok_or("XObject stream missing")?;
                    match stream.dict.get(b"Subtype").and_then(Object::as_name).ok() {
                        Some(b"Image") => {
                            let width = stream
                                .dict
                                .get(b"Width")
                                .and_then(Object::as_i64)
                                .ok()
                                .filter(|v| *v > 0);
                            let height = stream
                                .dict
                                .get(b"Height")
                                .and_then(Object::as_i64)
                                .ok()
                                .filter(|v| *v > 0);
                            let coeff = ctm.as_coeffs();
                            let points = [coeff[0].hypot(coeff[1]), coeff[2].hypot(coeff[3])];
                            let family = stream
                                .dict
                                .get(b"ColorSpace")
                                .ok()
                                .map(|value| color_family(pdf, value))
                                .unwrap_or_default();
                            self.color |= family.starts_with("Device");
                            self.cmyk |= family == "DeviceCMYK";
                            if let (Some(width), Some(height)) = (width, height)
                                && points.iter().all(|p| *p > 0. && p.is_finite())
                            {
                                let ppi = (width as f64 * 72. / points[0])
                                    .min(height as f64 * 72. / points[1]);
                                self.images.push(json!({"name":ink_name(name),"page":number,"pixels":[width,height],
                                    "ppi":ppi,"size_mm":[points[0]*MM,points[1]*MM]}));
                            } else {
                                self.resolution_unknown += 1;
                            }
                        }
                        Some(b"Form") => {
                            let id = object.as_reference().map_err(explain)?;
                            if !ancestors.insert(id) {
                                return Err("cyclic form drawing".into());
                            }
                            let fallback = stream
                                .dict
                                .get(b"Matrix")
                                .ok()
                                .and_then(|value| value.as_array().ok())
                                .and_then(|value| affine(value))
                                .unwrap_or(Affine::IDENTITY);
                            let resources =
                                dict(pdf, &stream.dict, b"Resources").unwrap_or(resources);
                            self.walk(
                                pdf,
                                number,
                                &decode_stream(stream)?,
                                resources,
                                ctm * fallback,
                                ancestors,
                            )?;
                            ancestors.remove(&id);
                        }
                        _ => return Err("unhandled XObject subtype during print inspection".into()),
                    }
                }
                "BI" | "ID" | "EI" => {
                    self.resolution_unknown += 1;
                    return Err("inline image resolution could not be measured".into());
                }
                _ => {}
            }
        }
        if !stack.is_empty() {
            return Err("unpaired graphics state save".into());
        }
        Ok(())
    }
}

fn readiness(pdf: &Document) -> Result<Value, String> {
    use std::fmt::Write as _;
    let mut pages = Vec::new();
    let mut fonts = BTreeSet::new();
    let mut findings = Vec::new();
    let mut evidence = ArtworkEvidence::new();
    for (number, page) in pdf.get_pages() {
        let boxes = boxes(pdf, page)?;
        let [l, b, r, t] = boxes.trim;
        let outer = boxes.bleed;
        let margins =
            [l - outer[0], b - outer[1], outer[2] - r, outer[3] - t].map(|value| value * MM);
        let lowest = margins.into_iter().fold(f64::INFINITY, f64::min);
        if boxes.trim_set && lowest < 3.0 {
            findings.push(json!({"id":"page-bleed","message":format!("Page {number} has {lowest:.1} mm of bleed on its narrowest side."),
                "page":number,"severity":"warn"}));
        }
        pages.push(json!({"page":number,"media_mm":dimensions(boxes.media),"crop_mm":dimensions(boxes.crop),
            "trim_mm":dimensions(boxes.trim),"bleed_mm":dimensions(boxes.bleed),"bleed_margin_mm":margins,
            "bleed_set":boxes.bleed_set,"trim_set":boxes.trim_set}));
        let inheritance = crate::pdf::Summary { document: pdf };
        let unit = inheritance
            .inherited(page, b"UserUnit")
            .and_then(|value| value.as_float().ok())
            .map_or(1., f64::from);
        let resources = page_resources(pdf, page);
        let walked = page_operations(pdf, page).and_then(|ops| {
            evidence.walk(
                pdf,
                number,
                &ops,
                &resources,
                Affine::scale(unit),
                &mut BTreeSet::new(),
            )
        });
        if walked.is_err() {
            evidence.unwalked.push(number);
        }
        for font in pdf.get_page_fonts(page).map_err(explain)?.into_values() {
            if font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type3") {
                continue;
            }
            let descriptor = dict(pdf, font, b"FontDescriptor").or_else(|| {
                let first = lookup(pdf, font, b"DescendantFonts")?
                    .as_array()
                    .ok()?
                    .first()?;
                dict(pdf, resolve(pdf, first)?.as_dict().ok()?, b"FontDescriptor")
            });
            if descriptor.is_none_or(|desc| {
                ![b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
                    .iter()
                    .any(|key| desc.has(key))
            }) {
                let name = font
                    .get(b"BaseFont")
                    .and_then(Object::as_name)
                    .ok()
                    .unwrap_or(b"(unnamed)");
                fonts.insert(ink_name(name));
            }
        }
    }
    if pages.iter().all(|page| page["trim_set"] == false) {
        findings.push(json!({"id":"page-trim","message":"TrimBox is missing on every page. The intended trim cannot be measured.","page":null,"severity":"info"}));
    }
    for image in &evidence.images {
        if let Some(ppi) = image["ppi"].as_f64()
            && ppi < 300.
        {
            let severity = if ppi < 150. { "fail" } else { "warn" };
            findings.push(json!({"id":"image-ppi","message":format!("Image {} has an effective resolution of {ppi:.0} ppi.",image["name"]),
                "page":image["page"],"severity":severity}));
        }
    }
    let catalog = pdf.catalog().map_err(explain)?;
    let intents = lookup(pdf, catalog, b"OutputIntents").and_then(|value| value.as_array().ok());
    let output_intents:Vec<_>=intents.into_iter().flatten().filter_map(|value|{
        let dictionary=resolve(pdf,value)?.as_dict().ok()?;
        let text=|key|lookup(pdf,dictionary,key).and_then(|value|decode_text_string(value).ok());
        let profile=lookup(pdf,dictionary,b"DestOutputProfile").and_then(|value|value.as_stream().ok());
        Some(json!({"subtype":dictionary.get(b"S").and_then(Object::as_name).ok().map(ink_name),
            "identifier":text(b"OutputConditionIdentifier"),"info":text(b"Info"),"registry":text(b"RegistryName"),
            "components":profile.and_then(|profile|profile.dict.get(b"N").and_then(Object::as_i64).ok())}))
    }).collect();
    let mut issues = Vec::new();
    let mut issue = |clause: &str, message: String| {
        issues.push(json!({"clause":clause,"message":message,"page":null}))
    };
    if !catalog.has(b"Metadata") {
        issue(
            "6.6.2.1",
            "The catalog lacks an XMP metadata stream.".into(),
        );
    }
    if pdf.binary_mark.len() < 4 || pdf.binary_mark.iter().take(4).any(|byte| *byte < 128) {
        issue(
            "6.1.2",
            "The binary header marker is missing or invalid.".into(),
        );
    }
    if !pdf.trailer.has(b"ID") {
        issue(
            "6.1.3",
            "The file identifier is absent from the trailer.".into(),
        );
    }
    for font in &fonts {
        issue("6.2.11.4", format!("Font {font} has no embedded program."));
    }
    if evidence.color && output_intents.is_empty() {
        issue(
            "6.2.3",
            "Device colors are used without a PDF/A output intent.".into(),
        );
    }
    if evidence.cmyk && !output_intents.iter().any(|value| value["components"] == 4) {
        issue(
            "6.2.4.3",
            "CMYK content requires a matching output profile.".into(),
        );
    }
    let overprint = json!({"asks":evidence.overprint.is_some(),"page":evidence.overprint.map(|(page,_)|page),
        "object":evidence.overprint.and_then(|(_,id)|id.map(|id|id.0)),
        "proven":evidence.unwalked.is_empty(),"unwalked":evidence.unwalked});
    let mut text = String::from("Print readiness\n");
    writeln!(
        text,
        "{} page(s), {} image drawing(s), {} output intent(s)",
        pages.len(),
        evidence.images.len(),
        output_intents.len()
    )
    .unwrap();
    if !fonts.is_empty() {
        writeln!(
            text,
            "Unembedded fonts: {}",
            fonts.iter().cloned().collect::<Vec<_>>().join(", ")
        )
        .unwrap();
    }
    for issue in &issues {
        writeln!(
            text,
            "{} {}",
            issue["clause"].as_str().unwrap_or(""),
            issue["message"].as_str().unwrap_or("")
        )
        .unwrap();
    }
    for issue in &findings {
        writeln!(text, "{}", issue["message"].as_str().unwrap_or("")).unwrap();
    }
    Ok(
        json!({"findings":findings,"fonts_not_embedded":fonts,"images":evidence.images,"output_intents":output_intents,
        "overprint":overprint,"pages":pages,"pdfa_issues":issues,"resolution_unknown":evidence.resolution_unknown,"text":text}),
    )
}

fn resource<'a>(
    pdf: &'a Document,
    resources: &'a Dictionary,
    category: &[u8],
    name: &[u8],
) -> Option<&'a Object> {
    dict(pdf, resources, category)?.get(name).ok()
}

fn decode_stream(stream: &Stream) -> Result<Vec<Operation>, String> {
    let data = if stream.dict.has(b"Filter") {
        stream
            .decompressed_content_with_limit(MAX_CONTENT)
            .map_err(explain)?
    } else {
        if stream.content.len() > MAX_CONTENT {
            return Err("artwork stream exceeds decoding limit".into());
        }
        stream.content.clone()
    };
    Ok(Content::decode(&data).map_err(explain)?.operations)
}

fn page_operations(pdf: &Document, page: ObjectId) -> Result<Vec<Operation>, String> {
    let bytes = pdf
        .get_page_content_with_limit(page, MAX_CONTENT)
        .map_err(explain)?;
    Ok(Content::decode(&bytes).map_err(explain)?.operations)
}

fn affine(operands: &[Object]) -> Option<Affine> {
    let mut coefficients = [0.; 6];
    if operands.len() != coefficients.len() {
        return None;
    }
    for (dst, source) in coefficients.iter_mut().zip(operands) {
        *dst = f64::from(source.as_float().ok()?);
        if !dst.is_finite() {
            return None;
        }
    }
    Some(Affine::new(coefficients))
}

fn op(operator: &str, args: Vec<Object>) -> Operation {
    Operation::new(operator, args)
}
fn real(value: f64) -> Object {
    Object::Real(value as f32)
}
fn numbers(values: &[f64]) -> Vec<Object> {
    values.iter().map(|&value| real(value)).collect()
}
fn pdf_name(value: &[u8]) -> Object {
    Object::Name(value.to_vec())
}

fn add_content(
    pdf: &mut Document,
    page: ObjectId,
    operations: Vec<Operation>,
    replace: bool,
) -> Result<(), String> {
    let bytes = Content { operations }.encode().map_err(explain)?;
    let mut contents = if replace {
        Vec::new()
    } else {
        pdf.get_page_contents(page)
            .into_iter()
            .map(Object::Reference)
            .collect()
    };
    let id = pdf.add_object(Stream::new(Dictionary::new(), bytes));
    contents.push(id.into());
    pdf.get_dictionary_mut(page)
        .map_err(explain)?
        .set("Contents", contents);
    Ok(())
}

#[derive(Clone, Copy)]
struct Pen {
    width: f64,
    ctm: Affine,
}

fn min_scale(transform: Affine) -> f64 {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    let total = a * a + b * b + c * c + d * d;
    let determinant = (a * d - b * c).abs();
    let largest = ((total
        + (total * total - 4. * determinant * determinant)
            .max(0.)
            .sqrt())
        / 2.)
        .sqrt();
    if largest > 0. {
        determinant / largest
    } else {
        0.
    }
}

fn hairlines(pdf: &mut Document, args: Hairlines) -> Result<Value, String> {
    let threshold = args.narrower_than.unwrap_or(0.216);
    let width = args.width.unwrap_or(0.72);
    if !(0.0..=10.0).contains(&threshold) || !(0.0 < width && width <= 10.0) {
        return Err("invalid hairline stroke widths".into());
    }
    let mut fixed = 0;
    let mut pages = 0;
    let mut budget = MAX_OBJECTS;
    for (_, page) in selected(pdf, args.pages)? {
        let resources = page_resources(pdf, page);
        if args.patterns && resources.has(b"Pattern") {
            return Err("hairline edits inside tiling patterns require separate review".into());
        }
        if args.type3
            && pdf
                .get_page_fonts(page)
                .map_err(explain)?
                .values()
                .any(|font| font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type3"))
        {
            return Err("hairline edits inside Type 3 glyphs require separate review".into());
        }
        let unit = crate::pdf::Summary { document: pdf }
            .inherited(page, b"UserUnit")
            .and_then(|value| value.as_float().ok())
            .map_or(1., f64::from);
        let operations = page_operations(pdf, page)?;
        let mut walk = HairlineWalk {
            threshold,
            width,
            ancestors: BTreeSet::new(),
            budget: &mut budget,
        };
        let (operations, resources, changed) = walk.paint(
            pdf,
            operations,
            resources,
            Pen {
                width: 1.,
                ctm: Affine::scale(unit),
            },
        )?;
        if changed > 0 {
            pdf.get_dictionary_mut(page)
                .map_err(explain)?
                .set("Resources", resources);
            add_content(pdf, page, operations, true)?;
            fixed += changed;
            pages += 1;
        }
    }
    let mut result = json!({"fixed":fixed,"pages":pages,"elsewhere":0});
    if fixed > 0 {
        result["undo"] = json!("Fix hairlines");
    }
    Ok(result)
}

struct HairlineWalk<'a> {
    threshold: f64,
    width: f64,
    ancestors: BTreeSet<ObjectId>,
    budget: &'a mut usize,
}

impl HairlineWalk<'_> {
    fn paint(
        &mut self,
        pdf: &mut Document,
        operations: Vec<Operation>,
        mut resources: Dictionary,
        mut pen: Pen,
    ) -> Result<(Vec<Operation>, Dictionary, usize), String> {
        if self.ancestors.len() > MAX_DEPTH {
            return Err("form recursion exceeds the hairline budget".into());
        }
        let mut stack = Vec::new();
        let mut result = Vec::with_capacity(operations.len());
        let mut corrected = 0;
        for mut operation in operations {
            *self.budget = self
                .budget
                .checked_sub(1)
                .ok_or("hairline editing exceeds operation budget")?;
            match operation.operator.as_str() {
                "q" => stack.push(pen),
                "Q" => pen = stack.pop().ok_or("unpaired graphics state")?,
                "cm" => {
                    pen.ctm *=
                        affine(&operation.operands).ok_or("unsupported graphics transform")?
                }
                "w" => {
                    pen.width = operation
                        .operands
                        .first()
                        .and_then(|value| value.as_float().ok())
                        .map(f64::from)
                        .ok_or("invalid line width")?
                }
                "gs" => {
                    if let Some(ext) = operation
                        .operands
                        .first()
                        .and_then(|name| name.as_name().ok())
                        .and_then(|name| resource(pdf, &resources, b"ExtGState", name))
                        .and_then(|value| resolve(pdf, value))
                        .and_then(|value| value.as_dict().ok())
                        && let Ok(width) = ext.get(b"LW").and_then(Object::as_float)
                    {
                        pen.width = f64::from(width);
                    }
                }
                "S" | "s" | "B" | "B*" | "b" | "b*" => {
                    let scale = min_scale(pen.ctm);
                    if pen.width == 0. || pen.width * scale < self.threshold {
                        if !scale.is_finite() || scale <= 1e-9 {
                            return Err("degenerate stroke transform cannot be corrected".into());
                        }
                        result.extend([
                            op("q", Vec::new()),
                            op("w", vec![real(self.width / scale)]),
                            operation,
                            op("Q", Vec::new()),
                        ]);
                        corrected += 1;
                        continue;
                    }
                }
                "Do" => {
                    let name = operation
                        .operands
                        .first()
                        .and_then(|name| name.as_name().ok())
                        .ok_or("invalid XObject operator")?;
                    let resource = resource(pdf, &resources, b"XObject", name)
                        .ok_or("missing XObject resource")?;
                    let id = resource.as_reference().map_err(explain)?;
                    let stream = resolve(pdf, resource)
                        .and_then(|value| value.as_stream().ok())
                        .ok_or("missing XObject stream")?;
                    if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form") {
                        if !self.ancestors.insert(id) {
                            return Err("cyclic form drawing".into());
                        }
                        let mut stream = stream.clone();
                        let form_resources = dict(pdf, &stream.dict, b"Resources")
                            .cloned()
                            .unwrap_or_else(|| resources.clone());
                        let matrix = stream
                            .dict
                            .get(b"Matrix")
                            .ok()
                            .and_then(|value| value.as_array().ok())
                            .and_then(|value| affine(value))
                            .unwrap_or(Affine::IDENTITY);
                        let (ops, form_resources, count) = self.paint(
                            pdf,
                            decode_stream(&stream)?,
                            form_resources,
                            Pen {
                                width: pen.width,
                                ctm: pen.ctm * matrix,
                            },
                        )?;
                        self.ancestors.remove(&id);
                        if count > 0 {
                            stream.set_plain_content(
                                Content { operations: ops }.encode().map_err(explain)?,
                            );
                            stream.dict.set("Resources", form_resources);
                            let id = pdf.add_object(stream);
                            let mut xobjects = dict(pdf, &resources, b"XObject")
                                .cloned()
                                .unwrap_or_default();
                            let mut suffix = 0;
                            let new_name = loop {
                                let candidate = format!("SkafStroke{}_{suffix}", id.0);
                                if !xobjects.has(candidate.as_bytes()) {
                                    break candidate;
                                }
                                suffix += 1;
                            };
                            xobjects.set(new_name.as_bytes(), id);
                            resources.set("XObject", xobjects);
                            operation.operands[0] = pdf_name(new_name.as_bytes());
                            corrected += count;
                        }
                    }
                }
                "BI" | "ID" | "EI" => {
                    return Err("inline images need separate review before editing artwork".into());
                }
                _ => {}
            }
            result.push(operation);
        }
        if !stack.is_empty() {
            return Err("unpaired graphics state".into());
        }
        Ok((result, resources, corrected))
    }
}

fn printer_marks(pdf: &mut Document, name: &str, args: Marks) -> Result<Value, String> {
    let trim = args.trim.unwrap_or(true);
    let bleed = args.bleed.unwrap_or(true);
    let registration = args.registration.unwrap_or(true);
    let bars = args.color_bars.unwrap_or(true);
    let info = args.page_info.unwrap_or(true);
    if ![trim, bleed, registration, bars, info].contains(&true) {
        return Err("choose at least one type of printer mark".into());
    }
    let width = args.line_weight.unwrap_or(0.25);
    let room = args.make_room.unwrap_or(36.);
    if !(0.1..=4.).contains(&width) || !room.is_finite() || room > 288. {
        return Err("invalid printer mark dimensions".into());
    }
    let label = args.label.as_deref().unwrap_or(name);
    let date = args.date.unwrap_or_else(today);
    if label.len() + date.len() > 2048 {
        return Err("printer mark label and date exceed the length limit".into());
    }
    let page_count = pdf.get_pages().len();
    for (number, page) in selected(pdf, args.pages)? {
        let outer = boxes(pdf, page)?;
        let [l, b, r, t] = outer.trim;
        let mut frame = outer.media;
        let needed = [l - 24., b - 24., r + 24., t + 24.];
        if room >= 0.
            && needed.iter().enumerate().any(|(index, value)| {
                if index < 2 {
                    *value < frame[index]
                } else {
                    *value > frame[index]
                }
            })
        {
            frame = [
                frame[0] - room,
                frame[1] - room,
                frame[2] + room,
                frame[3] + room,
            ];
        }
        let mut resources = page_resources(pdf, page);
        let uid = uuid::Uuid::new_v4().simple().to_string();
        let ink = format!("SkafRegister{}", &uid[..14]);
        let font = format!("SkafPressFont{}", &uid[..14]);
        let tint = dictionary! {"FunctionType"=>2,"Domain"=>vec![0.into(),1.into()],"N"=>1,
        "C0"=>vec![0.into(),0.into(),0.into(),0.into()],"C1"=>vec![1.into(),1.into(),1.into(),1.into()]};
        let mut colors = dict(pdf, &resources, b"ColorSpace")
            .cloned()
            .unwrap_or_default();
        colors.set(
            ink.clone(),
            Object::Array(vec![
                "Separation".into(),
                "All".into(),
                "DeviceCMYK".into(),
                tint.into(),
            ]),
        );
        resources.set("ColorSpace", colors);
        if info {
            let mut fonts = dict(pdf, &resources, b"Font").cloned().unwrap_or_default();
            fonts.set(font.clone(),dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
            resources.set("Font", fonts);
        }
        let mut draw = vec![
            op("q", vec![]),
            op("BMC", vec!["Artifact".into()]),
            op("w", vec![real(width)]),
            op("CS", vec![pdf_name(ink.as_bytes())]),
            op("SCN", vec![1.into()]),
            op("cs", vec![pdf_name(ink.as_bytes())]),
            op("scn", vec![1.into()]),
        ];
        let corners = |draw: &mut Vec<Operation>, [l, b, r, t]: [f64; 4], padding: f64| {
            for (x, sx) in [(l, -1.), (r, 1.)] {
                for (y, sy) in [(b, -1.), (t, 1.)] {
                    draw.extend([
                        op("m", numbers(&[x + sx * padding, y])),
                        op("l", numbers(&[x + sx * (padding + 10.), y])),
                        op("m", numbers(&[x, y + sy * padding])),
                        op("l", numbers(&[x, y + sy * (padding + 10.)])),
                    ]);
                }
            }
            draw.push(op("S", vec![]));
        };
        if trim {
            corners(&mut draw, outer.trim, 5.);
        }
        if bleed {
            draw.push(op(
                "d",
                vec![Object::Array(vec![2.into(), 2.into()]), 0.into()],
            ));
            corners(&mut draw, outer.bleed, 5.);
            draw.push(op("d", vec![Object::Array(vec![]), 0.into()]));
        }
        if registration {
            let center_x = (l + r) / 2.;
            let center_y = (b + t) / 2.;
            for (x, y) in [
                (center_x, b - 16.),
                (center_x, t + 16.),
                (l - 16., center_y),
                (r + 16., center_y),
            ] {
                draw.extend([
                    op("re", numbers(&[x - 3., y - 3., 6., 6.])),
                    op("m", numbers(&[x - 5., y])),
                    op("l", numbers(&[x + 5., y])),
                    op("m", numbers(&[x, y - 5.])),
                    op("l", numbers(&[x, y + 5.])),
                    op("S", vec![]),
                ]);
            }
        }
        if info {
            let value = format!("{label}  |  Page {number} of {page_count}  |  {date}");
            let bytes =
                Document::encode_text(&lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding"), &value);
            draw.extend([
                op("BT", vec![]),
                op("Tf", vec![pdf_name(font.as_bytes()), 7.into()]),
                op("Td", numbers(&[l, t + 16.])),
                op("Tj", vec![Object::string_literal(bytes)]),
                op("ET", vec![]),
            ]);
        }
        if bars {
            let box_width = ((r - l) / 12.).clamp(3., 15.);
            let start = (l + r) / 2. - box_width * 2.5;
            for (i, color) in [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [0., 0., 0., 1.],
                [0., 0., 0., 0.5],
            ]
            .iter()
            .enumerate()
            {
                draw.extend([
                    op("k", numbers(color)),
                    op(
                        "re",
                        numbers(&[start + i as f64 * box_width, b - 23., box_width, 7.]),
                    ),
                    op("f", vec![]),
                ]);
            }
        }
        draw.extend([op("EMC", vec![]), op("Q", vec![])]);
        let mut contents = pdf.get_page_contents(page);
        if args.replace.unwrap_or(true) {
            contents.retain(|id| {
                !pdf.get_object(*id)
                    .ok()
                    .and_then(|item| item.as_stream().ok())
                    .and_then(|stream| stream.dict.get(b"SkafPageMark").ok())
                    .and_then(|item| item.as_str().ok())
                    .and_then(|item| serde_json::from_slice::<Value>(item).ok())
                    .is_some_and(|meta| meta["kind"] == "printer_marks")
            });
        }
        let metadata = json!({"kind":"printer_marks","id":uid});
        let stream = Stream::new(
            dictionary! {"SkafPageMark"=>Object::string_literal(metadata.to_string())},
            Content { operations: draw }.encode().map_err(explain)?,
        );
        let id = pdf.add_object(stream);
        contents.push(id);
        let dictionary = pdf.get_dictionary_mut(page).map_err(explain)?;
        dictionary.set("Resources", resources);
        if frame != outer.media {
            dictionary.set("MediaBox", numbers(&frame));
            dictionary.set("CropBox", numbers(&frame));
            dictionary.set("TrimBox", numbers(&outer.trim));
        }
        dictionary.set(
            "Contents",
            contents
                .into_iter()
                .map(Object::Reference)
                .collect::<Vec<_>>(),
        );
    }
    Ok(json!({}))
}

fn today() -> String {
    const EPOCH_SHIFT: i64 = 719_468;
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let day = (elapsed.as_secs() / 86_400) as i64 + EPOCH_SHIFT;
    let era = day.div_euclid(146_097);
    let day = day.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let within = day - 365 * year - year / 4 + year / 100;
    let month = (5 * within + 2) / 153;
    let date = within - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month < 3);
    format!("{year:04}-{month:02}-{date:02}")
}

#[derive(Clone)]
enum Space {
    Device(Device),
    Spot {
        names: Vec<Vec<u8>>,
        alternate: Option<Device>,
        transform: Object,
    },
    Unsupported,
}

impl Device {
    fn components(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }
    fn operator(self, stroke: bool) -> &'static str {
        match (self, stroke) {
            (Self::Gray, false) => "g",
            (Self::Gray, true) => "G",
            (Self::Rgb, false) => "rg",
            (Self::Rgb, true) => "RG",
            (Self::Cmyk, false) => "k",
            (Self::Cmyk, true) => "K",
        }
    }
}

fn device(name: &[u8]) -> Option<Device> {
    match name {
        b"DeviceGray" | b"G" => Some(Device::Gray),
        b"DeviceRGB" | b"RGB" => Some(Device::Rgb),
        b"DeviceCMYK" | b"CMYK" => Some(Device::Cmyk),
        _ => None,
    }
}

fn space(pdf: &Document, resources: &Dictionary, name: &[u8]) -> Space {
    if let Some(space) = device(name) {
        return Space::Device(space);
    }
    let Some(raw) =
        resource(pdf, resources, b"ColorSpace", name).and_then(|value| resolve(pdf, value))
    else {
        return Space::Unsupported;
    };
    if let Ok(name) = raw.as_name() {
        return device(name).map_or(Space::Unsupported, Space::Device);
    }
    let Ok(items) = raw.as_array() else {
        return Space::Unsupported;
    };
    let Some(kind) = items.first().and_then(|value| value.as_name().ok()) else {
        return Space::Unsupported;
    };
    if kind == b"ICCBased" {
        let components = items
            .get(1)
            .and_then(|value| resolve(pdf, value))
            .and_then(|value| value.as_stream().ok())
            .and_then(|stream| stream.dict.get(b"N").and_then(Object::as_i64).ok());
        return match components {
            Some(1) => Space::Device(Device::Gray),
            Some(3) => Space::Device(Device::Rgb),
            Some(4) => Space::Device(Device::Cmyk),
            _ => Space::Unsupported,
        };
    }
    if matches!(kind, b"DeviceN" | b"Separation") && items.len() >= 4 {
        let mut names = Vec::new();
        if kind == b"Separation" {
            if let Some(name) = resolve(pdf, &items[1]).and_then(|value| value.as_name().ok()) {
                names.push(name.to_vec());
            }
        } else if let Some(array) = resolve(pdf, &items[1]).and_then(|value| value.as_array().ok())
        {
            names.extend(
                array
                    .iter()
                    .filter_map(|value| value.as_name().ok().map(Vec::from)),
            );
        }
        if names.is_empty() || names.len() > 32 {
            return Space::Unsupported;
        }
        let alternate = resolve(pdf, &items[2])
            .and_then(|value| value.as_name().ok())
            .and_then(device);
        let transform = resolve(pdf, &items[3]).cloned().unwrap_or(Object::Null);
        return Space::Spot {
            names,
            alternate,
            transform,
        };
    }
    Space::Unsupported
}

fn evaluate(transform: &Object, tints: &[f64], device: Device) -> Option<Vec<f64>> {
    let dictionary = match transform {
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &stream.dict,
        _ => return None,
    };
    if dictionary
        .get(b"FunctionType")
        .and_then(Object::as_i64)
        .ok()
        != Some(2)
        || tints.len() != 1
    {
        return None;
    }
    let number = |key| {
        dictionary
            .get(key)
            .and_then(Object::as_float)
            .ok()
            .map(f64::from)
    };
    let n = number(b"N")?;
    let domain = dictionary.get(b"Domain").and_then(Object::as_array).ok()?;
    let low = f64::from(domain.first()?.as_float().ok()?);
    let high = f64::from(domain.get(1)?.as_float().ok()?);
    if !n.is_finite() || !low.is_finite() || !high.is_finite() || low > high {
        return None;
    }
    let sample = tints[0].clamp(low, high).powf(n);
    if !sample.is_finite() {
        return None;
    }
    let values = |key, default| {
        if let Ok(values) = dictionary.get(key).and_then(Object::as_array) {
            values
                .iter()
                .map(|value| value.as_float().ok().map(f64::from))
                .collect::<Option<Vec<_>>>()
        } else {
            Some(vec![default])
        }
    };
    let first = values(b"C0", 0.)?;
    let second = values(b"C1", 1.)?;
    if first.len() != device.components() || second.len() != device.components() {
        return None;
    }
    let range = dictionary.get(b"Range").and_then(Object::as_array).ok();
    first
        .into_iter()
        .zip(second)
        .enumerate()
        .map(|(i, (a, b))| {
            let value = a + sample * (b - a);
            if !value.is_finite() {
                return None;
            }
            let (mut low, mut high) = (0., 1.);
            if let Some(range) = range {
                low = f64::from(range.get(i * 2)?.as_float().ok()?);
                high = f64::from(range.get(i * 2 + 1)?.as_float().ok()?);
            }
            (low.is_finite() && high.is_finite() && low <= high).then(|| value.clamp(low, high))
        })
        .collect()
}

fn convert(values: &[f64], from: Device, to: Device, preserve_black: bool) -> Vec<f64> {
    if from == to {
        return values.to_vec();
    }
    let rgb = match from {
        Device::Gray => [values[0]; 3],
        Device::Rgb => [values[0], values[1], values[2]],
        Device::Cmyk => [
            1. - (values[0] + values[3]).min(1.),
            1. - (values[1] + values[3]).min(1.),
            1. - (values[2] + values[3]).min(1.),
        ],
    };
    match to {
        Device::Rgb => rgb.to_vec(),
        Device::Gray => vec![rgb[0] * 0.299 + rgb[1] * 0.587 + rgb[2] * 0.114],
        Device::Cmyk => {
            let [r, g, b] = rgb;
            if preserve_black && [r, g, b] == [0.; 3] {
                return vec![0., 0., 0., 1.];
            }
            let k = 1. - r.max(g).max(b);
            if k == 1. {
                vec![1., 1., 1., 0.]
            } else {
                vec![
                    (1. - r - k) / (1. - k),
                    (1. - g - k) / (1. - k),
                    (1. - b - k) / (1. - k),
                    k,
                ]
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Conversion<'a> {
    General { to: Device, preserve_black: bool },
    Spots(&'a BTreeSet<Vec<u8>>),
}

#[derive(Default)]
struct PaintStats {
    paints: usize,
    images: usize,
    images_left: usize,
    objects: usize,
    spaces: BTreeSet<Vec<u8>>,
    refused: BTreeMap<(String, String), String>,
    overprint: BTreeSet<String>,
}

#[derive(Clone)]
struct Brush {
    fill: Space,
    stroke: Space,
    overprint_fill: bool,
    overprint_stroke: bool,
}
impl Default for Brush {
    fn default() -> Self {
        Self {
            fill: Space::Device(Device::Gray),
            stroke: Space::Device(Device::Gray),
            overprint_fill: false,
            overprint_stroke: false,
        }
    }
}

fn spot_key(names: &[Vec<u8>]) -> String {
    names
        .iter()
        .map(|name| ink_name(name).replace(' ', "#20"))
        .collect::<Vec<_>>()
        .join(", ")
}

struct ArtworkConversion<'a> {
    mode: Conversion<'a>,
    images: bool,
    stats: PaintStats,
    ancestors: BTreeSet<ObjectId>,
    budget: usize,
}

impl ArtworkConversion<'_> {
    fn paint(
        &mut self,
        pdf: &mut Document,
        operations: Vec<Operation>,
        mut resources: Dictionary,
        mut brush: Brush,
        object: ObjectId,
    ) -> Result<(Vec<Operation>, Dictionary, bool), String> {
        if self.ancestors.len() > MAX_DEPTH {
            return Err("forms exceed the color recursion limit".into());
        }
        let before = (self.stats.paints, self.stats.images, self.stats.objects);
        let mut out = Vec::new();
        let mut stack = Vec::new();
        let identifier = format!("{} {} R", object.0, object.1);
        let mut altered = false;
        for mut operation in operations {
            self.budget = self
                .budget
                .checked_sub(1)
                .ok_or("color conversion exceeds the operation budget")?;
            match operation.operator.as_str() {
                "q" => stack.push(brush.clone()),
                "Q" => brush = stack.pop().ok_or("unpaired graphics state restore")?,
                "gs" => {
                    if let Some(ext) = operation
                        .operands
                        .first()
                        .and_then(|name| name.as_name().ok())
                        .and_then(|name| resource(pdf, &resources, b"ExtGState", name))
                        .and_then(|value| resolve(pdf, value))
                        .and_then(|value| value.as_dict().ok())
                    {
                        let op = ext.get(b"OP").and_then(Object::as_bool).ok();
                        let fill = ext.get(b"op").and_then(Object::as_bool).ok().or(op);
                        if let Some(op) = op {
                            brush.overprint_stroke = op;
                        }
                        if let Some(fill) = fill {
                            brush.overprint_fill = fill;
                        }
                    }
                }
                "Do" => {
                    let name = operation
                        .operands
                        .first()
                        .and_then(|name| name.as_name().ok())
                        .ok_or("invalid XObject operator")?;
                    let reference = resource(pdf, &resources, b"XObject", name)
                        .ok_or("missing XObject resource")?;
                    let id = reference.as_reference().map_err(explain)?;
                    let mut stream = resolve(pdf, reference)
                        .and_then(|value| value.as_stream().ok())
                        .ok_or("missing XObject stream")?
                        .clone();
                    let updated = match stream.dict.get(b"Subtype").and_then(Object::as_name).ok() {
                        Some(b"Form") => {
                            if !self.ancestors.insert(id) {
                                return Err("cyclic form drawing".into());
                            }
                            let form_resources = dict(pdf, &stream.dict, b"Resources")
                                .cloned()
                                .unwrap_or_else(|| resources.clone());
                            let (ops, form_resources, changed) = self.paint(
                                pdf,
                                decode_stream(&stream)?,
                                form_resources,
                                brush.clone(),
                                id,
                            )?;
                            self.ancestors.remove(&id);
                            if changed {
                                stream.set_plain_content(
                                    Content { operations: ops }.encode().map_err(explain)?,
                                );
                                stream.dict.set("Resources", form_resources);
                            }
                            changed
                        }
                        Some(b"Image") => self.picture(&mut stream, id)?,
                        _ => false,
                    };
                    if updated {
                        let id = pdf.add_object(stream);
                        let mut xobjects = dict(pdf, &resources, b"XObject")
                            .cloned()
                            .unwrap_or_default();
                        let new_name = format!("SkafColour{}{}", id.0, id.1);
                        xobjects.set(new_name.as_bytes(), id);
                        resources.set("XObject", xobjects);
                        operation.operands[0] = pdf_name(new_name.as_bytes());
                        altered = true;
                    }
                }
                "cs" | "CS" | "sc" | "SC" | "scn" | "SCN" | "g" | "G" | "rg" | "RG" | "k" | "K" => {
                    let stroke = operation
                        .operator
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_uppercase);
                    let current = if stroke {
                        &mut brush.stroke
                    } else {
                        &mut brush.fill
                    };
                    let overprint = if stroke {
                        brush.overprint_stroke
                    } else {
                        brush.overprint_fill
                    };
                    let change_space = matches!(operation.operator.as_str(), "cs" | "CS");
                    let values = if change_space {
                        let name = operation
                            .operands
                            .first()
                            .and_then(|operand| operand.as_name().ok())
                            .unwrap_or_default();
                        *current = space(pdf, &resources, name);
                        initial(current)
                    } else {
                        if let Some(device) = match operation.operator.as_str() {
                            "g" | "G" => Some(Device::Gray),
                            "rg" | "RG" => Some(Device::Rgb),
                            "k" | "K" => Some(Device::Cmyk),
                            _ => None,
                        } {
                            *current = Space::Device(device);
                        }
                        operation
                            .operands
                            .iter()
                            .map(|value| value.as_float().ok().map(f64::from))
                            .collect::<Option<Vec<_>>>()
                    };
                    if let Some(values) = values
                        && values.iter().all(|value| value.is_finite())
                        && let Some((device, values)) = self.convert_paint(
                            current,
                            &values,
                            &identifier,
                            overprint,
                            change_space,
                        )
                    {
                        operation = op(device.operator(stroke), numbers(&values));
                        self.stats.paints += 1;
                        altered = true;
                    }
                }
                "BI" | "ID" | "EI" => {
                    return Err(
                        "inline images require separate handling during color conversion".into(),
                    );
                }
                _ => {}
            }
            out.push(operation);
        }
        if !stack.is_empty() {
            return Err("unpaired graphics state save".into());
        }
        if (self.stats.paints != before.0 || self.stats.images != before.1)
            && self.stats.objects == before.2
        {
            self.stats.objects += 1;
        }
        Ok((out, resources, altered))
    }

    fn convert_paint(
        &mut self,
        from: &Space,
        values: &[f64],
        identifier: &str,
        overprint: bool,
        explicit_space: bool,
    ) -> Option<(Device, Vec<f64>)> {
        match (&self.mode, from) {
            (Conversion::General { to, preserve_black }, Space::Device(from))
                if values.len() == from.components() && (*to != *from || explicit_space) =>
            {
                Some((
                    *to,
                    convert(
                        &values
                            .iter()
                            .map(|value| value.clamp(0., 1.))
                            .collect::<Vec<_>>(),
                        *from,
                        *to,
                        *preserve_black,
                    ),
                ))
            }
            (
                Conversion::General { to, preserve_black },
                Space::Spot {
                    names,
                    alternate,
                    transform,
                },
            ) => {
                if names.iter().any(|name| name == b"None") {
                    return None;
                }
                let alternate = (*alternate)?;
                let values = evaluate(transform, values, alternate)?;
                Some((*to, convert(&values, alternate, *to, *preserve_black)))
            }
            (
                Conversion::Spots(chosen),
                Space::Spot {
                    names,
                    alternate,
                    transform,
                },
            ) => {
                let selected = |name: &Vec<u8>| {
                    (!process(name) && !matches!(name.as_slice(), b"All" | b"None"))
                        && chosen.contains(name)
                };
                if !names.iter().any(selected) {
                    return None;
                }
                let reason = if !names.iter().all(selected) {
                    Some("not every colorant in this space was selected")
                } else if *alternate != Some(Device::Cmyk) {
                    Some("the alternate space is not DeviceCMYK")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    self.stats
                        .refused
                        .insert((spot_key(names), identifier.to_owned()), reason.into());
                    return None;
                }
                let Some(values) = evaluate(transform, values, Device::Cmyk) else {
                    self.stats.refused.insert(
                        (spot_key(names), identifier.to_owned()),
                        "the tint function needs separate review".into(),
                    );
                    return None;
                };
                self.stats.spaces.extend(names.iter().cloned());
                if overprint {
                    self.stats.overprint.insert(identifier.into());
                }
                Some((Device::Cmyk, values))
            }
            _ => None,
        }
    }

    fn picture(&mut self, stream: &mut Stream, _id: ObjectId) -> Result<bool, String> {
        let Conversion::General { to, preserve_black } = self.mode else {
            return Ok(false);
        };
        let from = stream
            .dict
            .get(b"ColorSpace")
            .and_then(Object::as_name)
            .ok()
            .and_then(device);
        if from == Some(to) {
            return Ok(false);
        }
        let Some(from) = from.filter(|space| matches!(space, Device::Gray | Device::Rgb)) else {
            self.stats.images_left += 1;
            return Ok(false);
        };
        if !self.images
            || stream.dict.has(b"Mask")
            || stream.dict.has(b"Decode")
            || stream
                .dict
                .get(b"BitsPerComponent")
                .and_then(Object::as_i64)
                .ok()
                != Some(8)
        {
            self.stats.images_left += 1;
            return Ok(false);
        }
        let width = stream
            .dict
            .get(b"Width")
            .and_then(Object::as_i64)
            .map_err(explain)?;
        let height = stream
            .dict
            .get(b"Height")
            .and_then(Object::as_i64)
            .map_err(explain)?;
        let expected = width
            .checked_mul(height)
            .and_then(|value| usize::try_from(value).ok())
            .and_then(|pixels| pixels.checked_mul(from.components()));
        let Some(expected) = expected.filter(|size| *size <= MAX_CONTENT) else {
            self.stats.images_left += 1;
            return Ok(false);
        };
        let source = if stream.dict.has(b"Filter") {
            stream.decompressed_content_with_limit(expected).ok()
        } else {
            Some(stream.content.clone())
        };
        let Some(source) = source.filter(|data| data.len() == expected) else {
            self.stats.images_left += 1;
            return Ok(false);
        };
        let mut output = Vec::with_capacity(expected / from.components() * to.components());
        for values in source.chunks_exact(from.components()) {
            let values: Vec<_> = values
                .iter()
                .map(|value| f64::from(*value) / 255.)
                .collect();
            output.extend(
                convert(&values, from, to, preserve_black)
                    .into_iter()
                    .map(|value| (value.clamp(0., 1.) * 255.).round() as u8),
            );
        }
        stream.set_plain_content(output);
        let family = match to {
            Device::Rgb => "DeviceRGB",
            Device::Gray => "DeviceGray",
            Device::Cmyk => "DeviceCMYK",
        };
        stream.dict.set("ColorSpace", family);
        stream.compress().map_err(explain)?;
        self.stats.images += 1;
        Ok(true)
    }
}

fn initial(space: &Space) -> Option<Vec<f64>> {
    match space {
        Space::Device(Device::Cmyk) => Some(vec![0., 0., 0., 1.]),
        Space::Device(device) => Some(vec![0.; device.components()]),
        Space::Spot { names, .. } => Some(vec![1.; names.len()]),
        Space::Unsupported => None,
    }
}

fn conversion(mode: Conversion<'_>, images: bool) -> ArtworkConversion<'_> {
    ArtworkConversion {
        mode,
        images,
        stats: PaintStats::default(),
        ancestors: BTreeSet::new(),
        budget: MAX_OBJECTS,
    }
}

fn apply_conversion(
    pdf: &mut Document,
    pages: Option<Vec<u32>>,
    work: &mut ArtworkConversion<'_>,
) -> Result<usize, String> {
    let mut changed = 0;
    for (_, page) in selected(pdf, pages)? {
        let object = pdf.get_page_contents(page).first().copied().unwrap_or(page);
        let (ops, resources, edited) = work.paint(
            pdf,
            page_operations(pdf, page)?,
            page_resources(pdf, page),
            Brush::default(),
            object,
        )?;
        if edited {
            pdf.get_dictionary_mut(page)
                .map_err(explain)?
                .set("Resources", resources);
            add_content(pdf, page, ops, true)?;
            changed += 1;
        }
    }
    Ok(changed)
}

fn convert_colours(pdf: &mut Document, args: Colours) -> Result<Value, String> {
    if args.annotations
        && pdf.get_pages().into_values().any(|page| {
            pdf.get_page_annotations(page)
                .is_ok_and(|annotations| annotations.iter().any(|annotation| annotation.has(b"AP")))
        })
    {
        return Err("colour conversion of annotation appearances requires separate review".into());
    }
    let mode = Conversion::General {
        to: args.to.unwrap_or(Device::Cmyk),
        preserve_black: args.preserve_black.unwrap_or(true),
    };
    let mut work = conversion(mode, args.images.unwrap_or(true));
    let changed = apply_conversion(pdf, args.pages, &mut work)?;
    let catalog = pdf.catalog().map_err(explain)?;
    let mut limitations = Vec::new();
    if changed > 0 {
        if let Ok(info) = crate::pdf::Summary::inspect(pdf, "comparison", 0)
            && let Some(level) = info["pdfa"].as_str()
        {
            limitations.push(level.to_owned());
        }
        let intents =
            lookup(pdf, catalog, b"OutputIntents").and_then(|value| value.as_array().ok());
        for dictionary in intents
            .into_iter()
            .flatten()
            .filter_map(|value| resolve(pdf, value)?.as_dict().ok())
        {
            if let Some(name) = lookup(pdf, dictionary, b"OutputConditionIdentifier")
                .and_then(|value| decode_text_string(value).ok())
            {
                limitations.push(name);
            }
        }
    }
    let mut result = json!({"colours":work.stats.paints,"pages":changed,"images":work.stats.images,
        "images_left":work.stats.images_left,"loses_conformance":limitations});
    if changed > 0 {
        result["undo"] = json!("Convert colours");
    }
    Ok(result)
}

fn convert_spots(pdf: &mut Document, args: Spots) -> Result<Value, String> {
    let inventory = Inventory::read(pdf);
    let mut notes = Vec::new();
    let chosen = if let Some(inks) = args.inks {
        let mut chosen = BTreeSet::new();
        for ink in inks {
            let decoded = decode_name(&ink)?;
            if !inventory.inks.contains_key(&decoded) {
                notes.push(format!("No color-space resource names the ink {ink}."));
            }
            chosen.insert(decoded);
        }
        chosen
    } else {
        inventory
            .inks
            .keys()
            .filter(|name| !process(name))
            .cloned()
            .collect()
    };
    let mut work = conversion(Conversion::Spots(&chosen), false);
    apply_conversion(pdf, None, &mut work)?;
    let stats = work.stats;
    let refused: Vec<_> = stats
        .refused
        .into_iter()
        .map(|((ink, object), reason)| json!({"ink":ink,"object":object,"reason":reason}))
        .collect();
    Ok(
        json!({"converted":stats.paints,"images":0,"lookups":0,"notes":notes,"objects":stats.objects,
        "overprint_changed":stats.overprint,"paints":stats.paints,"refused":refused,"shadings":0,"spaces":stats.spaces.len()}),
    )
}
