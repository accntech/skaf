//! A mark is an independent, balanced content stream. Its metadata travels with
//! that stream when pages move and is discarded with the stream on full save.
use crate::pdf::Summary;
use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const KEY: &[u8] = b"SkafPageMark";
const SLOTS: [&str; 6] = [
    "header_left",
    "header_center",
    "header_right",
    "footer_left",
    "footer_center",
    "footer_right",
];
pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let number = json!({"type":"number"});
    let text = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let pages = json!({"type":"array","minItems":1,"items":id});
    let positive = json!({"type":"number","exclusiveMinimum":0});
    let opacity = json!({"type":"number","minimum":0,"maximum":1});
    let mut header = json!({"doc":id,"pages":pages,"color":text,"font":{"type":"string","enum":["Helvetica","Times","Courier"]},"font_size":positive,
 "margins":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number","minimum":0}},"start_number":id,"shrink":flag,"replace":flag,"update":{"type":"string","minLength":1}});
    for key in SLOTS {
        header[key] = text.clone();
    }
    let mut background = json!({"doc":id,"pages":pages,"color":text,"file":text,"file_page":id,"opacity":opacity,"replace":flag,"scale":{"type":"number","exclusiveMinimum":0,"maximum":1}});
    let mut watermark = background.clone();
    background["replace_backdrop"] = flag.clone();
    for k in ["offset_x", "offset_y", "rotation"] {
        watermark[k] = number.clone()
    }
    watermark["behind"] = flag.clone();
    watermark["font_size"] = positive;
    watermark["text"] = json!({"type":"string","minLength":1});
    let part = json!({"type":"string","minLength":1});
    let source = json!({"type":"object","properties":{"input":part,"output":part,"password":text},"additionalProperties":false,"required":["input","output"]});
    let label = json!({"type":"string","maxLength":128});
    [
 ("doc_header_footer","Place running text in the margins of selected pages.",Some("edit.header_footer"),false,json!(["doc"]),header),
 ("doc_header_footers","Read the templates for existing running text.",None,true,json!(["doc"]),json!({"doc":id})),
 ("doc_remove_marks","Remove a specified class of page marks.",None,false,json!(["doc","kind"]),json!({"doc":id,"kind":{"type":"string","enum":["header_footer","bates","watermark","background","printer_marks"]}})),
 ("doc_watermark","Draw translucent text across a page.",Some("edit.watermark"),false,json!(["doc"]),watermark),
 ("doc_background","Paint a color behind page content.",Some("edit.background"),false,json!(["doc"]),background),
 ("doc_backdrops","Identify page-covering images or white fills.",Some("edit.background"),true,json!(["doc"]),json!({"doc":id,"pages":pages})),
 ("doc_bates_multi","Allocate or apply sequential identifiers across PDF files.",None,false,json!(["files"]),json!({"files":{"type":"array","minItems":1,"maxItems":1000,"items":source},"digits":{"type":"integer","minimum":1,"maximum":12},"start_number":id,"prefix":label,"suffix":label,"dry_run":flag})),
 ].into_iter().map(|(name,description,command,read_only,required,properties)|json!({"name":name,"description":description,"command":command,"read_only":read_only,"input_schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})).collect()
}

pub(crate) struct Change {
    label: String,
    pages: Vec<(ObjectId, Dictionary, Dictionary)>,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, old, new) in &self.pages {
            *pdf.get_dictionary_mut(*id).map_err(|e| e.to_string())? =
                if forward { new } else { old }.clone();
        }
        Ok(())
    }
}
fn settings(pdf: &Document, id: ObjectId) -> Option<Value> {
    let meta = pdf
        .get_object(id)
        .ok()?
        .as_stream()
        .ok()?
        .dict
        .get(KEY)
        .ok()?
        .as_str()
        .ok()?;
    if meta.len() > 65536 {
        return None;
    }
    serde_json::from_slice(meta).ok()
}
fn selection(pdf: &Document, args: &Value) -> Result<BTreeMap<u32, ObjectId>, String> {
    let mut all = pdf.get_pages();
    if let Some(values) = args.get("pages") {
        let pages: BTreeSet<u32> =
            serde_json::from_value(values.clone()).map_err(|e| e.to_string())?;
        if pages.is_empty() || !pages.iter().all(|p| all.contains_key(p)) {
            return Err("invalid mark page selection".into());
        }
        all.retain(|key, _| pages.contains(key));
    }
    if all.len() > 10000 {
        return Err("too many pages for one mark operation".into());
    }
    Ok(all)
}

pub(crate) fn query(tool: &str, pdf: &Document, args: &Value) -> Result<Value, String> {
    let mut list: Vec<Value> = vec![];
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for (page, id) in selection(pdf, args)? {
        if tool == "doc_backdrops" {
            if let Some(kind) = backdrop(pdf, id, page)? {
                list.push(json!({"page":page,"backdrop":kind}));
            }
            continue;
        }
        for stream in pdf.get_page_contents(id) {
            let Some(meta) = settings(pdf, stream) else {
                continue;
            };
            if meta["kind"] != "header_footer" {
                continue;
            }
            let Some(key) = meta["id"].as_str() else {
                continue;
            };
            let slot = *index.entry(key.to_owned()).or_insert_with(|| {
                list.push(json!({"id":key,"pages":[],"text":meta["text"]}));
                list.len() - 1
            });
            let numbers = list[slot]["pages"]
                .as_array_mut()
                .ok_or("malformed header metadata")?;
            if numbers.last() != Some(&json!(page)) {
                numbers.push(json!(page));
            }
        }
    }
    Ok(if tool == "doc_backdrops" {
        json!({"pages":list})
    } else {
        json!({"header_footers":list})
    })
}

fn backdrop(pdf: &Document, id: ObjectId, number: u32) -> Result<Option<&'static str>, String> {
    let [w, h] = Summary { document: pdf }
        .dimensions(id)
        .ok_or("missing page size")?;
    let placements = crate::automation::pages::navigation::execute(
        "page_images",
        json!({"doc":1,"page":number}),
        pdf,
    )?;
    if placements["images"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| {
            row["kind"] == "image"
                && row["opacity"] == 1.0
                && serde_json::from_value::<[f32; 4]>(row["visible_rect"].clone()).is_ok_and(
                    |[l, t, r, b]| l <= 0.01 && t <= 0.01 && r >= w - 0.01 && b >= h - 0.01,
                )
        })
    {
        return Ok(Some("image"));
    }
    for stream in pdf.get_page_contents(id) {
        if settings(pdf, stream).is_some() {
            continue;
        }
        let source = pdf
            .get_object(stream)
            .and_then(Object::as_stream)
            .map_err(|e| e.to_string())?;
        let data = source
            .get_plain_content_with_limit(16 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        let ops = Content::decode(&data)
            .map_err(|e| e.to_string())?
            .operations;
        let mut paint = ops.iter().skip_while(|op| op.operator == "q");
        let Some(color) = paint.next() else { continue };
        if matches!(color.operator.as_str(), "g" | "rg")
            && color.operands.iter().all(|o| o.as_float().ok() == Some(1.))
            && let Some(rect) = paint.next()
            && rect.operator == "re"
            && rect.operands.len() == 4
            && rect
                .operands
                .iter()
                .zip([0., 0., w, h])
                .all(|(o, t)| o.as_float().is_ok_and(|v| (v - t).abs() < 0.01))
            && paint
                .next()
                .is_some_and(|op| matches!(op.operator.as_str(), "f" | "F" | "f*"))
        {
            return Ok(Some("fill"));
        }
        break;
    }
    Ok(None)
}

fn token_text(template: &str, index: usize, count: usize, start: usize) -> Result<String, String> {
    let page = index.checked_add(start).ok_or("number overflow")?;
    let mut result = String::new();
    let mut rest = template;
    while let Some((left, tail)) = rest.split_once("<<") {
        result.push_str(left);
        let (token, tail) = tail.split_once(">>").ok_or("incomplete page token")?;
        rest = tail;
        let value = match token {
            "1" => page.to_string(),
            "n" => count.to_string(),
            "1 of n" => format!("{page} of {count}"),
            "Page 1 of n" => format!("Page {page} of {count}"),
            "1/n" => format!("{page}/{count}"),
            other => {
                let fields = other.split('#').collect::<Vec<_>>();
                let ["Bates Number", digits, first, prefix, suffix] = fields.as_slice() else {
                    return Err("unrecognized header token".into());
                };
                let width: usize = digits.parse().map_err(|_| "invalid numbering width")?;
                if !(1..=12).contains(&width) {
                    return Err("invalid numbering width".into());
                }
                let number = first
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_add(index))
                    .ok_or("invalid first number")?;
                format!("{prefix}{number:0width$}{suffix}")
            }
        };
        result.push_str(&value);
    }
    result.push_str(rest);
    if !result.is_ascii() || result.len() > 8192 {
        return Err("page marks require a supported base-font string".into());
    }
    Ok(result)
}
fn color(value: &str) -> Result<Vec<Object>, String> {
    let digits = match value.to_ascii_lowercase().as_str() {
        "red" => "ff0000",
        "blue" => "0000ff",
        "green" => "008000",
        "white" => "ffffff",
        "black" => "000000",
        "gray" | "grey" => "808080",
        _ => value.strip_prefix('#').ok_or("expected an RGB color")?,
    };
    if digits.len() != 6 || !digits.is_ascii() {
        return Err("invalid mark color".into());
    }
    (0..3)
        .map(|i| {
            u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16)
                .map(|v| Object::Real(f32::from(v) / 255.))
                .map_err(|e| e.to_string())
        })
        .collect()
}

fn draw_text(
    ops: &mut Vec<Operation>,
    font: &str,
    text: String,
    size: f32,
    x: f32,
    y: f32,
    angle: f32,
) {
    let (s, c) = angle.to_radians().sin_cos();
    ops.extend([
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec![font.into(), size.into()]),
        Operation::new("Tm", [c, s, -s, c, x, y].map(Object::Real).to_vec()),
        Operation::new("Tj", vec![Object::string_literal(text)]),
        Operation::new("ET", vec![]),
    ]);
}
fn resource(
    pdf: &Document,
    resources: &mut Dictionary,
    category: &str,
    key: &str,
    value: Dictionary,
) -> Result<(), String> {
    let mut entries = if resources.has(category.as_bytes()) {
        resources
            .get_deref(category.as_bytes(), pdf)
            .and_then(Object::as_dict)
            .map_err(|e| e.to_string())?
            .clone()
    } else {
        Dictionary::new()
    };
    if entries.has(key.as_bytes()) {
        return Err("mark resource name already exists".into());
    }
    entries.set(key, value);
    resources.set(category, entries);
    Ok(())
}

struct Drawing<'a> {
    kind: &'a str,
    args: &'a Value,
    meta: &'a Value,
    index: usize,
    count: usize,
}
impl Drawing<'_> {
    fn render(
        &self,
        pdf: &Document,
        page: ObjectId,
        resources: &mut Dictionary,
    ) -> Result<Stream, String> {
        let inspect = Summary { document: pdf };
        let [w, h] = inspect.dimensions(page).ok_or("missing page size")?;
        let media = inspect
            .inherited(page, b"MediaBox")
            .and_then(|obj| obj.as_array().ok())
            .ok_or("missing page bounds")?;
        if media.len() != 4
            || media[0].as_float().ok() != Some(0.)
            || media[1].as_float().ok() != Some(0.)
            || inspect
                .inherited(page, b"Rotate")
                .is_some_and(|obj| obj.as_i64().ok() != Some(0))
            || inspect
                .inherited(page, b"CropBox")
                .is_some_and(|obj| obj.as_array().ok() != Some(media))
            || inspect
                .inherited(page, b"UserUnit")
                .is_some_and(|obj| obj.as_float().ok() != Some(1.))
        {
            return Err("marks require an unrotated page with default coordinates".into());
        }
        let args = self.args;
        let number = |field: &str, default: f32| args[field].as_f64().map_or(default, |x| x as f32);
        let opacity = number("opacity", if self.kind == "watermark" { 0.5 } else { 1. });
        if !(0.0..=1.0).contains(&opacity) {
            return Err("invalid opacity".into());
        }
        let key = format!(
            "SkafMark{}",
            self.meta["id"].as_str().ok_or("missing mark identifier")?
        );
        resource(
            pdf,
            resources,
            "ExtGState",
            &key,
            dictionary! {"Type"=>"ExtGState","ca"=>opacity},
        )?;
        let default = match self.kind {
            "background" => "white",
            "watermark" => "gray",
            _ => "black",
        };
        let mut ops = vec![
            Operation::new("q", vec![]),
            Operation::new("BMC", vec!["Artifact".into()]),
            Operation::new("gs", vec![key.as_str().into()]),
            Operation::new("rg", color(args["color"].as_str().unwrap_or(default))?),
        ];
        if self.kind == "background" {
            ops.extend([
                Operation::new("re", vec![0.into(), 0.into(), w.into(), h.into()]),
                Operation::new("f", vec![]),
            ]);
        } else {
            let base = match args["font"].as_str().unwrap_or("Helvetica") {
                "Helvetica" => "Helvetica",
                "Times" => "Times-Roman",
                "Courier" => "Courier",
                _ => return Err("invalid mark font".into()),
            };
            resource(
                pdf,
                resources,
                "Font",
                &key,
                dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>base,"Encoding"=>"WinAnsiEncoding"},
            )?;
            let size = number(
                "font_size",
                if self.kind == "watermark" {
                    let length = args["text"].as_str().map_or(1, str::len).max(1) as f32;
                    (w * 0.82 / (length * 0.58)).min(h * 0.35)
                } else {
                    12.
                },
            );
            if !(0.01..=14400.).contains(&size) {
                return Err("invalid font size".into());
            }
            if self.kind == "watermark" {
                let text = args["text"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.is_ascii())
                    .ok_or("watermark requires base-font text")?;
                let angle = number("rotation", 45.);
                let (sin, cos) = angle.to_radians().sin_cos();
                let advance = size * text.len() as f32 * 0.275;
                let x = w / 2. + number("offset_x", 0.) - advance * cos;
                let y = h / 2. + number("offset_y", 0.) - advance * sin;
                if !x.is_finite() || !y.is_finite() {
                    return Err("invalid watermark position".into());
                }
                draw_text(&mut ops, &key, text.into(), size, x, y, angle);
            } else {
                let [l, t, r, b] = if let Some(margins) = args.get("margins") {
                    serde_json::from_value::<[f32; 4]>(margins.clone())
                        .map_err(|e| e.to_string())?
                } else {
                    [36., 24., 36., 24.]
                };
                if [l, t, r, b].iter().any(|x| !x.is_finite() || *x < 0.) {
                    return Err("invalid margins".into());
                }
                let start = args["start_number"].as_u64().unwrap_or(1) as usize;
                for (i, field) in SLOTS.into_iter().enumerate() {
                    if let Some(template) = args[field].as_str() {
                        let text = token_text(template, self.index, self.count, start)?;
                        let width =
                            size * text.len() as f32 * if base == "Courier" { 0.6 } else { 0.53 };
                        let x = match i % 3 {
                            0 => l,
                            1 => (w - width) / 2.,
                            _ => w - r - width,
                        };
                        let y = if i < 3 { h - t - size } else { b };
                        draw_text(&mut ops, &key, text, size, x, y, 0.);
                    }
                }
            }
        }
        ops.extend([Operation::new("EMC", vec![]), Operation::new("Q", vec![])]);
        let data = Content { operations: ops }
            .encode()
            .map_err(|e| e.to_string())?;
        Ok(Stream::new(
            dictionary! {KEY.to_vec()=>Object::string_literal(self.meta.to_string())},
            data,
        ))
    }
}

pub(crate) fn change(
    tool: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let removing = tool == "doc_remove_marks";
    let kind = if removing {
        args["kind"].as_str().ok_or("missing mark type")?
    } else {
        tool.trim_start_matches("doc_")
    };
    let label = match kind {
        "background" => "background",
        "watermark" => "watermark",
        "header_footer" => "header & footer",
        "bates" => "Bates numbering",
        "printer_marks" => "printer marks",
        _ => return Err("unknown mark type".into()),
    };
    if args.get("file").is_some() || args["shrink"] == true {
        return Err("file-backed marks and content shrinking are not supported".into());
    }
    let mut slots = json!({});
    for key in SLOTS {
        if let Some(text) = args[key].as_str().filter(|t| !t.is_empty()) {
            slots[key] = json!(text);
        }
    }
    if !removing && kind == "header_footer" && slots == json!({}) {
        return Err("expected at least one margin text box".into());
    }
    let update = args["update"].as_str();
    let replace = args["replace"] == true || update.is_some();
    let selection = selection(pdf, &args)?;
    let mut target = selection.keys().copied().collect::<BTreeSet<_>>();
    if let Some(key) = update {
        let previous = query("doc_header_footers", pdf, &json!({}))?;
        let entry = previous["header_footers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"] == key)
            .ok_or("unknown header identifier")?;
        if !args["pages"].is_array() {
            target = serde_json::from_value(entry["pages"].clone()).map_err(|e| e.to_string())?;
        }
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let meta = json!({"kind":kind,"id":&id[..16],"text":slots,"bates":slots.to_string().contains("<<Bates Number#")});
    if meta.to_string().len() > 65536 {
        return Err("page mark template too large".into());
    }
    let all = pdf.get_pages();
    let action = if removing {
        "Remove"
    } else if replace {
        "Update"
    } else {
        "Add"
    };
    let mut change = Change {
        label: format!("{action} {label}"),
        pages: vec![],
    };
    let mut pending = vec![];
    let mut budget = 64 * 1024 * 1024usize;
    for (&number, &page) in &all {
        if !target.contains(&number) && update.is_none() {
            continue;
        }
        let before = pdf.get_dictionary(page).map_err(|e| e.to_string())?.clone();
        let mut contents = pdf.get_page_contents(page);
        if before.has(b"Contents")
            && contents.is_empty()
            && !matches!(before.get_deref(b"Contents",pdf),Ok(Object::Array(v)) if v.is_empty())
        {
            return Err("cannot preserve the page content structure".into());
        }
        let initial = contents.len();
        if removing || replace {
            contents.retain(|&stream| {
                let Some(mark) = settings(pdf, stream) else {
                    return true;
                };
                let class = if kind == "bates" {
                    mark["bates"] == true
                } else {
                    mark["kind"] == kind
                };
                !class || update.is_some_and(|key| mark["id"] != key)
            });
        }
        let mut after = before.clone();
        let mut added = None;
        if !removing && target.contains(&number) {
            if kind == "background"
                && args["replace_backdrop"] != false
                && backdrop(pdf, page, number)? == Some("fill")
            {
                return Err(
                    "replacing a painted white backdrop requires a supported drawing stream".into(),
                );
            }
            let mut resources = Summary { document: pdf }
                .inherited(page, b"Resources")
                .and_then(|r| r.as_dict().ok())
                .cloned()
                .unwrap_or_default();
            let stream = Drawing {
                kind,
                args: &args,
                meta: &meta,
                index: number as usize - 1,
                count: all.len(),
            }
            .render(pdf, page, &mut resources)?;
            budget = budget
                .checked_sub(stream.content.len() + meta.to_string().len())
                .ok_or("mark output exceeds the session budget")?;
            after.set("Resources", resources);
            added = Some(stream);
        }
        if added.is_some() || initial != contents.len() {
            pending.push((page, before, after, contents, added));
        }
    }
    if pending.is_empty() {
        return Err("No matching marks were found".into());
    }
    for (page, before, mut after, mut contents, stream) in pending {
        if let Some(stream) = stream {
            let id = pdf.add_object(stream);
            if kind == "background" || args["behind"] == true {
                contents.insert(0, id);
            } else {
                contents.push(id);
            }
        }
        after.set(
            "Contents",
            contents
                .into_iter()
                .map(Object::Reference)
                .collect::<Vec<_>>(),
        );
        change.pages.push((page, before, after));
    }
    change.apply(pdf, true)?;
    let extras = if update.is_some() {
        query("doc_header_footers", pdf, &json!({}))?
    } else {
        json!({})
    };
    Ok((extras, change))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    files: Vec<Pair>,
    prefix: Option<String>,
    suffix: Option<String>,
    digits: Option<u8>,
    start_number: Option<usize>,
    #[serde(default)]
    dry_run: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    input: PathBuf,
    output: PathBuf,
    password: Option<String>,
}

pub(crate) fn bates(
    args: Value,
    read: impl Fn(&Path) -> Result<(PathBuf, Vec<u8>), String>,
    check: impl Fn(&Path) -> Result<PathBuf, String>,
    save: impl Fn(&Path, &[u8]) -> Result<PathBuf, String>,
) -> Result<Value, String> {
    let batch: Batch = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let digits = batch.digits.unwrap_or(6);
    let mut first = batch.start_number.unwrap_or(1);
    let prefix = batch.prefix.unwrap_or_default();
    let suffix = batch.suffix.unwrap_or_default();
    if !(1..=1000).contains(&batch.files.len())
        || !(1..=12).contains(&digits)
        || first == 0
        || [&prefix, &suffix]
            .iter()
            .any(|s| s.len() > 128 || s.contains(['#', '<', '>']) || !s.is_ascii())
    {
        return Err("invalid Bates numbering options".into());
    }
    let mut jobs = Vec::new();
    let mut outputs = BTreeSet::new();
    let mut files = vec![];
    for pair in batch.files {
        let (input, bytes) = read(&pair.input)?;
        let output = check(&pair.output)?;
        if !outputs.insert(output.clone()) {
            return Err("duplicate numbering output".into());
        }
        let pdf = Document::load_mem_with_options(
            &bytes,
            lopdf::LoadOptions::with_password(pair.password.as_deref().unwrap_or("")),
        )
        .map_err(|e| e.to_string())?;
        if pdf.is_encrypted() || pdf.was_encrypted() {
            return Err("numbering protected PDFs requires verified edit permission".into());
        }
        let pages = pdf.get_pages().len();
        if pages == 0 {
            return Err("cannot number an empty document".into());
        }
        let next = first.checked_add(pages).ok_or("number range overflows")?;
        files
            .push(json!({"first":first,"last":next-1,"input":input,"output":output,"pages":pages}));
        if !batch.dry_run {
            jobs.push((bytes, output, first));
        }
        first = next;
    }
    if batch.dry_run {
        return Ok(json!({"files":files,"dry_run":true}));
    }
    let mut completed = 0;
    for ((bytes, path, first), row) in jobs.into_iter().zip(&mut files) {
        let run = || -> Result<PathBuf, String> {
            let mut doc = Document::load_mem(&bytes).map_err(|e| e.to_string())?;
            if doc
                .objects
                .values()
                .any(|o| o.as_dict().is_ok_and(|d| d.has(b"ByteRange")))
            {
                return Err("cannot rewrite a signed file".into());
            }
            let token = format!("<<Bates Number#{digits}#{first}#{prefix}#{suffix}>>");
            change("doc_header_footer", &mut doc, json!({"footer_right":token}))?;
            let data = crate::automation::document::assembly::encode(&mut doc)?;
            save(&path, &data)
        };
        match run() {
            Ok(out) => {
                row["output"] = json!(out);
                row["status"] = json!("ok");
                completed += 1;
            }
            Err(e) => {
                row["status"] = json!("error");
                row["error"] = json!(e);
            }
        }
    }
    Ok(json!({"files":files,"dry_run":false,"completed":completed,"failed":files.len()-completed}))
}
