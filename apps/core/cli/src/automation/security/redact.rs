//! Redaction marks are reversible annotations. Applying them creates a new,
//! image-only document with no links to the source object graph or metadata.
use crate::pdf::Summary;
use kurbo::Rect;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary, text_string};
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(crate) fn tools() -> Vec<Value> {
    let n = json!({"type":"integer","minimum":1});
    let s = json!({"type":"string"});
    let b = json!({"type":"boolean"});
    let pages = json!({"type":"array","minItems":1,"items":n});
    let mark = json!({"doc":n,"page":n,"pages":pages,"author":{"type":"string","default":"User"},"case_sensitive":b,"whole_words":b,"whole_pages":b,
        "find":{"type":"string","minLength":1},"words":{"type":"array","minItems":1,"maxItems":1000,"items":{"type":"string","minLength":1}},
        "fill":s,"overlay":s,"regex":{"type":"string","minLength":1,"maxLength":1024},
        "code_set":{"type":"string","enum":["foia","privacy-act"]},"codes":{"type":"array","items":s,"minItems":1},
        "rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},
        "validate":{"type":"string","enum":["luhn","mod97","iban"]},
        "pattern":{"type":"string","enum":["phone","email","credit-card","ssn","date","iban"]}});
    [
        ("redact_mark","Place pending redaction annotations over rectangles, pages or matching words.",mark),
        ("redact_clear","Remove pending redaction marks while keeping the underlying page content.",json!({"doc":n})),
        ("redact_apply","Rebuild as an image-only document with selected regions removed and metadata discarded. Requires a new full save.",json!({"doc":n,"pages":pages})),
    ].into_iter().map(|(name,description,properties)|json!({"name":name,"description":description,"command":null,"read_only":false,"input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":["doc"]}})).collect()
}

pub(crate) struct Change {
    label: &'static str,
    removed_content: bool,
    entries: Vec<(ObjectId, Option<Object>, Option<Object>)>,
    trailers: Box<[Dictionary; 2]>,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }
    pub(crate) fn applied(&self) -> bool {
        self.removed_content
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, old, new) in &self.entries {
            if let Some(object) = if forward { new } else { old } {
                pdf.objects.insert(*id, object.clone());
                pdf.max_id = pdf.max_id.max(id.0);
            } else {
                pdf.objects.remove(id);
            }
        }
        pdf.trailer = self.trailers[usize::from(forward)].clone();
        Ok(())
    }
}
fn explain(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn selection(pdf: &Document, args: &Value) -> Result<Vec<u32>, String> {
    let pages = pdf.get_pages();
    let selected = if let Some(values) = args.get("pages") {
        serde_json::from_value::<Vec<u32>>(values.clone()).map_err(explain)?
    } else if let Some(page) = args.get("page") {
        vec![serde_json::from_value(page.clone()).map_err(explain)?]
    } else {
        pages.keys().copied().collect()
    };
    let unique: BTreeSet<_> = selected.iter().copied().collect();
    if selected.is_empty()
        || unique.len() != selected.len()
        || unique.iter().any(|p| !pages.contains_key(p))
    {
        return Err("invalid page selection".into());
    }
    Ok(unique.into_iter().collect())
}
fn bounds(pdf: &Document, id: ObjectId) -> Result<Rect, String> {
    let inspect = Summary { document: pdf };
    if inspect
        .inherited(id, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360)
        != 0
    {
        return Err("redaction on rotated pages is unsupported".into());
    }
    let media = inspect.inherited(id, b"MediaBox").ok_or("no page bounds")?;
    let rect = rectangle(media)?;
    if rect.x0 != 0.
        || rect.y0 != 0.
        || inspect
            .inherited(id, b"CropBox")
            .is_some_and(|r| rectangle(r).ok() != Some(rect))
        || pdf.get_dictionary(id).map_err(explain)?.has(b"UserUnit")
    {
        return Err("redaction requires ordinary unscaled page geometry".into());
    }
    Ok(rect)
}
fn rectangle(value: &Object) -> Result<Rect, String> {
    let [a, b, c, d] = value.as_array().map_err(explain)?.as_slice() else {
        return Err("invalid rectangle".into());
    };
    let f = |x: &Object| x.as_float().map(f64::from).map_err(explain);
    let rect = Rect::new(f(a)?, f(b)?, f(c)?, f(d)?);
    if !rect.is_finite() || rect.width() <= 0. || rect.height() <= 0. {
        return Err("invalid redaction bounds".into());
    }
    Ok(rect)
}
fn annotations(pdf: &Document, id: ObjectId) -> Result<Vec<Object>, String> {
    let page = pdf.get_dictionary(id).map_err(explain)?;
    if !page.has(b"Annots") {
        return Ok(vec![]);
    }
    page.get_deref(b"Annots", pdf)
        .and_then(Object::as_array)
        .cloned()
        .map_err(explain)
}
fn redaction<'a>(pdf: &'a Document, value: &'a Object) -> Result<Option<&'a Dictionary>, String> {
    let d = pdf
        .dereference(value)
        .and_then(|(_, v)| v.as_dict())
        .map_err(explain)?;
    Ok((d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Redact")).then_some(d))
}
fn color(value: &str) -> Result<[u8; 3], String> {
    match value {
        "black" => Ok([0; 3]),
        "white" => Ok([255; 3]),
        _ if value.len() == 7
            && value.starts_with('#')
            && value[1..].bytes().all(|c| c.is_ascii_hexdigit()) =>
        {
            let component = |start: usize| {
                u8::from_str_radix(&value[start..start + 2], 16)
                    .map_err(|_| "expected a redaction color in #RRGGBB")
            };
            Ok([component(1)?, component(3)?, component(5)?])
        }
        _ => Err("expected a redaction color in #RRGGBB".into()),
    }
}
fn check_number(text: &str, check: Option<&str>) -> Result<bool, String> {
    let Some(check) = check else { return Ok(true) };
    let mut data = text
        .to_ascii_uppercase()
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .collect::<Vec<_>>();
    if data.is_empty() {
        return Ok(false);
    }
    if check == "luhn" {
        if !data.iter().all(u8::is_ascii_digit) {
            return Ok(false);
        }
        let sum = data
            .iter()
            .rev()
            .enumerate()
            .map(|(i, n)| {
                let digit = (n - b'0') as u64;
                if i % 2 == 0 {
                    digit
                } else {
                    2 * digit - u64::from(digit > 4) * 9
                }
            })
            .sum::<u64>();
        return Ok(sum.is_multiple_of(10));
    }
    if check == "iban" {
        if !(15..=34).contains(&data.len())
            || !data[..2].iter().all(u8::is_ascii_alphabetic)
            || !data[2..4].iter().all(u8::is_ascii_digit)
        {
            return Ok(false);
        }
        data.rotate_left(4)
    } else if check != "mod97" {
        return Err("invalid validation choice".into());
    }
    let mut remainder = 0u32;
    for n in data {
        remainder = if n.is_ascii_digit() {
            10 * remainder + u32::from(n - b'0')
        } else {
            100 * remainder + 10 + u32::from(n - b'A')
        } % 97;
    }
    Ok(remainder == 1)
}
type Regions = BTreeMap<u32, Vec<Rect>>;
fn search(
    pdf: &Document,
    pages: &[u32],
    args: &Value,
    report: &mut Value,
) -> Result<Regions, String> {
    let mut terms = Vec::new();
    if let Some(query) = args["find"].as_str() {
        terms.push((query.to_owned(), regex::escape(query)))
    }
    if let Some(words) = args["words"].as_array() {
        if words.is_empty() || words.len() > 1000 {
            return Err("invalid word list".into());
        }
        for term in words {
            let text = term.as_str().ok_or("expected word")?;
            terms.push((text.into(), regex::escape(text)));
        }
    }
    if let Some(raw) = args["regex"].as_str() {
        if raw.len() > 1024 {
            return Err("regular expression too long".into());
        }
        terms.push((raw.into(), raw.into()))
    }
    if let Some(pattern) = args["pattern"].as_str() {
        let raw = match pattern {
            "email" => r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}",
            "phone" => r"\+?[0-9(][0-9 ().-]{6,}[0-9]",
            "credit-card" => r"(?:[0-9][ -]?){12,18}[0-9]",
            "date" => r"[0-9]{1,4}[-./][0-9]{1,2}[-./][0-9]{1,4}",
            "ssn" => r"[0-9]{3}-[0-9]{2}-[0-9]{4}",
            "iban" => r"[a-zA-Z]{2}[0-9]{2}(?: ?[a-zA-Z0-9]){11,30}",
            _ => return Err("unknown search pattern".into()),
        };
        terms.push((pattern.into(), raw.into()))
    }
    let mut targets = Regions::new();
    let mut lines = BTreeMap::new();
    for (page, line, text, rect) in crate::automation::analysis::compare::line_words(pdf, pages)? {
        let (line, spans) = lines
            .entry((page, line))
            .or_insert_with(|| (String::new(), Vec::new()));
        if !line.is_empty() {
            line.push(' ')
        }
        let start = line.len();
        line.push_str(&text);
        spans.push((start, line.len(), rect));
    }
    let mut counts = vec![];
    let mut total = 0;
    let size: usize = lines.values().map(|v| v.0.len()).sum();
    if terms.len().saturating_mul(size) > 64 * 1024 * 1024 {
        return Err("search exceeds the text budget".into());
    }
    for (name, raw) in terms {
        if raw.is_empty() {
            return Err("empty search".into());
        }
        let raw = if args["whole_words"] == true {
            format!(r"\b(?:{raw})\b")
        } else {
            raw
        };
        let re = RegexBuilder::new(&raw)
            .case_insensitive(args["case_sensitive"] != true)
            .size_limit(1024 * 1024)
            .build()
            .map_err(explain)?;
        let mut hits = 0;
        for ((page, _), (text, spans)) in &lines {
            for m in re.find_iter(text) {
                if m.is_empty() || !check_number(m.as_str(), args["validate"].as_str())? {
                    continue;
                }
                let start = spans.partition_point(|(_, b, _)| *b <= m.start());
                if let Some(rect) = spans[start..]
                    .iter()
                    .take_while(|(a, _, _)| *a < m.end())
                    .map(|(_, _, r)| *r)
                    .reduce(|a, b| a.union(b))
                {
                    total += 1;
                    if total > 10000 {
                        return Err("too many matches".into());
                    }
                    targets
                        .entry(*page)
                        .or_default()
                        .push(rect.inflate(1.5, 2.5));
                    hits += 1;
                }
            }
        }
        counts.push(json!({"word":name,"marked":hits}));
    }
    if args.get("words").is_some() {
        report["matched_words"] = json!(counts);
    }
    Ok(targets)
}
fn mark(pdf: &mut Document, args: &Value) -> Result<(Value, &'static str), String> {
    let pages = selection(pdf, args)?;
    let map = pdf.get_pages();
    let mut report = json!({});
    let criteria = ["rect", "find", "words", "pattern", "regex"]
        .iter()
        .filter(|k| args.get(**k).is_some())
        .count()
        + usize::from(args["whole_pages"] == true);
    if criteria != 1 {
        return Err("select exactly one redaction method".into());
    }
    if ["overlay", "codes", "code_set"]
        .iter()
        .any(|k| args.get(*k).is_some())
    {
        return Err("redaction overlay labels are unsupported".into());
    }
    let fill = color(args["fill"].as_str().unwrap_or("black"))?;
    let targets = if args["whole_pages"] == true {
        pages
            .iter()
            .map(|&n| Ok((n, vec![bounds(pdf, map[&n])?])))
            .collect::<Result<Regions, String>>()?
    } else if let Some(r) = args.get("rect") {
        if pages.len() != 1 || args.get("page").is_none() {
            return Err("provide page with rect".into());
        }
        let [l, t, r, b] = serde_json::from_value::<[f64; 4]>(r.clone()).map_err(explain)?;
        let h = bounds(pdf, map[&pages[0]])?.height();
        BTreeMap::from([(pages[0], vec![Rect::new(l, h - b, r, h - t)])])
    } else {
        search(pdf, &pages, args, &mut report)?
    };
    if targets.is_empty() {
        return Err("no matches for redaction".into());
    }
    let count: usize = targets.values().map(Vec::len).sum();
    for (&page, rects) in &targets {
        let id = map[&page];
        let area = bounds(pdf, id)?;
        let mut annots = annotations(pdf, id)?;
        for rect in rects {
            let rect = rect.intersect(area);
            if rect.width() <= 0. || rect.height() <= 0. {
                return Err("redaction is outside page".into());
            }
            let coordinates = [rect.x0, rect.y0, rect.x1, rect.y1]
                .map(|v| Object::from(v as f32))
                .to_vec();
            let annot = dictionary! {"Type"=>"Annot","Subtype"=>"Redact","P"=>id,"Rect"=>coordinates,"F"=>4,
            "T"=>text_string(args["author"].as_str().unwrap_or("User")),"NM"=>text_string(&uuid::Uuid::new_v4().to_string()),
            "IC"=>fill.map(|n|Object::from(f32::from(n)/255.)).to_vec()};
            annots.push(pdf.add_object(annot).into());
        }
        pdf.get_dictionary_mut(id)
            .map_err(explain)?
            .set("Annots", annots);
    }
    report["marked"] = json!(count);
    report["pages_marked"] = json!(targets.keys().collect::<Vec<_>>());
    report["marks_pending"] = json!(pending(pdf)?);
    Ok((
        report,
        if count == 1 {
            "Add redaction mark"
        } else {
            "Mark for redaction"
        },
    ))
}
fn pending(pdf: &Document) -> Result<usize, String> {
    let mut n = 0;
    for id in pdf.get_pages().into_values() {
        for o in annotations(pdf, id)? {
            n += usize::from(redaction(pdf, &o)?.is_some())
        }
    }
    Ok(n)
}
fn clear(pdf: &mut Document) -> Result<(Value, &'static str), String> {
    let mut count = 0;
    for id in pdf.get_pages().into_values() {
        let mut kept = vec![];
        for entry in annotations(pdf, id)? {
            if redaction(pdf, &entry)?.is_some() {
                count += 1
            } else {
                kept.push(entry)
            }
        }
        let page = pdf.get_dictionary_mut(id).map_err(explain)?;
        if kept.is_empty() {
            page.remove(b"Annots");
        } else {
            page.set("Annots", kept);
        }
    }
    if count == 0 {
        return Err("no redaction annotations".into());
    }
    Ok((json!({}), "Remove redaction marks"))
}

fn burn(pdf: &mut Document, args: &Value, name: &str) -> Result<(Value, &'static str), String> {
    let selected = selection(pdf, args)?;
    let catalog = pdf.catalog().map_err(explain)?;
    for k in [
        "Names",
        "AcroForm",
        "Outlines",
        "OCProperties",
        "StructTreeRoot",
        "OpenAction",
        "AA",
        "AF",
        "Collection",
    ] {
        if catalog.has(k.as_bytes()) {
            return Err(format!(
                "redaction does not support documents containing {k}"
            ));
        }
    }
    if pdf.get_pages().len() > 100 {
        return Err("redaction exceeds the page limit".into());
    }
    let mut applied = 0;
    let mut pixels = 0u64;
    let mut clean = Document::with_version(pdf.version.as_str());
    let parent = clean.new_object_id();
    let mut kids = Vec::new();
    for (number, id) in pdf.get_pages() {
        let extent = bounds(pdf, id)?;
        let mut marks = vec![];
        for entry in annotations(pdf, id)? {
            let d = redaction(pdf, &entry)?.ok_or("redaction cannot preserve other annotations")?;
            if !selected.contains(&number) {
                return Err("apply all pending marks in one image-only rewrite".into());
            }
            if d.has(b"OverlayText") || d.has(b"QuadPoints") {
                return Err("unsupported external redaction geometry or overlay".into());
            }
            let rect = rectangle(d.get_deref(b"Rect", pdf).map_err(explain)?)?;
            if !extent.contains_rect(rect) {
                return Err("redaction extends outside the page".into());
            }
            let mut fill = [0; 3];
            if let Ok(c) = d.get_deref(b"IC", pdf) {
                let colors = c.as_array().map_err(explain)?;
                if colors.len() != 3 {
                    return Err("expected RGB redaction paint".into());
                }
                for (out, value) in fill.iter_mut().zip(colors) {
                    *out = (value.as_float().map_err(explain)?.clamp(0., 1.) * 255.).round() as u8;
                }
            }
            marks.push((rect, fill));
        }
        pdf.get_dictionary_mut(id)
            .map_err(explain)?
            .remove(b"Annots");
        let (png, width, height) = crate::automation::recognition_image(pdf, number, 144.)?;
        pixels += u64::from(width) * u64::from(height);
        if pixels > 32_000_000 {
            return Err("image-only redaction exceeds the pixel budget".into());
        }
        let mut data = image::load_from_memory(&png).map_err(explain)?.to_rgb8();
        for (r, fill) in marks {
            let start = |n: f64| ((2. * n).floor() as u32).saturating_sub(1);
            let end = |n: f64, cap| ((2. * n).ceil() as u32).saturating_add(1).min(cap);
            let (x0, x1) = (start(r.x0), end(r.x1, width));
            let (y0, y1) = (
                start(extent.height() - r.y1),
                end(extent.height() - r.y0, height),
            );
            if x1 <= x0 || y1 <= y0 {
                return Err("empty redaction".into());
            }
            for y in y0..y1 {
                for x in x0..x1 {
                    data.put_pixel(x, y, image::Rgb(fill));
                }
            }
            applied += 1;
        }
        // Only already-masked samples enter the output file. No source PDF
        // dictionaries, streams, IDs, extracted strings or revisions are reused.
        let mut image = Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>width,"Height"=>height,"BitsPerComponent"=>8,"ColorSpace"=>"DeviceRGB"},
            data.into_raw(),
        );
        image.compress().map_err(explain)?;
        let image = clean.add_object(image);
        let commands = format!(
            "q {} 0 0 {} 0 0 cm /PageImage Do Q",
            extent.width(),
            extent.height()
        );
        let stream = clean.add_object(Stream::new(Dictionary::new(), commands.into_bytes()));
        let bounds = vec![
            0.into(),
            0.into(),
            (extent.width() as f32).into(),
            (extent.height() as f32).into(),
        ];
        let page = clean.add_object(
            dictionary! {"Type"=>"Page","Parent"=>parent,"MediaBox"=>bounds,"Contents"=>stream,
            "Resources"=>dictionary!{"XObject"=>dictionary!{"PageImage"=>image}}},
        );
        kids.push(Object::Reference(page));
    }
    if applied == 0 {
        return Err("no pending redactions".into());
    }
    clean.objects.insert(
        parent,
        dictionary! {"Type"=>"Pages","Count"=>kids.len() as i64,"Kids"=>kids}.into(),
    );
    let root = clean.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
    clean.trailer.set("Root", root);
    let output = crate::automation::document::assembly::encode(&mut clean)?;
    let checked = Document::load_mem(&output).map_err(explain)?;
    if checked.get_pages().len() != pdf.get_pages().len()
        || checked.trailer.has(b"Info")
        || checked.trailer.has(b"Prev")
        || checked.get_pages().keys().any(|n| {
            crate::automation::content::text::read_text(&checked, *n)
                .map_or(true, |s| !s.trim().is_empty())
        })
    {
        return Err("could not verify rebuilt redacted pages".into());
    }
    *pdf = clean;
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Document");
    Ok((
        json!({"applied":applied,"marks_pending":0,"save_as":format!("{stem}_Redacted.pdf"),
       "identification":{"pdfa":"none","pdfua":"none"},"still_holding":{"attachments":0,"bookmarks":0,"comments":0,"total":0,"unsearched":false,"xmp":0},
       "warnings":["Rebuilt all pages as 144 DPI images. Searchable text and document metadata were removed. Review the visible regions before sharing."]}),
        "Apply redactions",
    ))
}
pub(crate) fn change(
    pdf: &mut Document,
    tool: &str,
    args: Value,
    name: &str,
) -> Result<(Value, Change), String> {
    if crate::automation::security::signatures::has_signature(pdf) || pdf.was_encrypted() {
        return Err("requires an unsigned unprotected document".into());
    }
    let definition = tools()
        .into_iter()
        .find(|d| d["name"] == tool)
        .ok_or("unknown redaction operation")?;
    if args.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| definition["input_schema"]["properties"].get(k).is_none())
    }) {
        return Err("invalid redaction options".into());
    }
    let mut after = pdf.clone();
    let (report, label) = match tool {
        "redact_mark" => mark(&mut after, &args)?,
        "redact_clear" => clear(&mut after)?,
        "redact_apply" => burn(&mut after, &args, name)?,
        _ => return Err("unknown redaction operation".into()),
    };
    let ids = pdf
        .objects
        .keys()
        .chain(after.objects.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let entries = ids
        .into_iter()
        .filter_map(|id| {
            let a = pdf.objects.get(&id);
            let b = after.objects.get(&id);
            (a != b).then(|| (id, a.cloned(), b.cloned()))
        })
        .collect();
    let edit = Change {
        entries,
        trailers: Box::new([pdf.trailer.clone(), after.trailer.clone()]),
        label,
        removed_content: tool == "redact_apply",
    };
    edit.apply(pdf, true)?;
    Ok((report, edit))
}
