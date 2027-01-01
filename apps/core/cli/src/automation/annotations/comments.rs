use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string, dictionary, text_string};
use serde::Deserialize;
use serde_json::{Value, json};

const TOOLS: &[&str] = &[
    "comment_add",
    "comment_delete",
    "comment_edit",
    "comment_reply",
    "comment_lock",
    "comment_popup",
    "comment_mark",
    "comment_set_status",
    "comments_paste",
];

pub(crate) fn names() -> &'static [&'static str] {
    TOOLS
}

pub(crate) fn tools() -> Vec<Value> {
    let document_id = json!({"type":"integer","minimum":1});
    let number = json!({"type":"number"});
    let string = json!({"type":"string"});
    let boolean = json!({"type":"boolean"});
    let point = json!({"type":"array","minItems":2,"maxItems":2,"items":number});
    let rectangle = json!({"type":"array","minItems":4,"maxItems":4,"items":number});
    let quadrilateral = json!({"type":"array","minItems":8,"maxItems":8,"items":number});
    let opacity = json!({"type":"number","minimum":0,"maximum":1});
    let shape = json!({"type":"string","enum":["rectangle","oval","circle"]});
    let author = json!({"type":"string","default":"User"});
    let mut target = json!({"doc":document_id,"index":document_id,"page":document_id,"id":string});
    let mut styles = json!({"contents":string,"color":string,"fill":string,"opacity":opacity,
        "fill_opacity":opacity,"text_opacity":opacity,"width":{"type":"number","minimum":0},
        "border_shape":shape,"all":boolean,"find":string,"rect":rectangle,
        "quads":{"type":"array","items":quadrilateral}});
    let mut add = styles.clone();
    extend(
        &mut add,
        json!({"doc":document_id,"page":document_id,"at":point,"from":point,"to":point,
        "knee":point,"author":author,"icon":string,"path":string,"stamp":string,"ortho":boolean,
        "dynamic":boolean,"font_size":{"type":"number","exclusiveMinimum":0},
        "points":{"type":"array","minItems":2,"items":point},
        "strokes":{"type":"array","items":{"type":"array","items":point}},
        "endings":{"type":"array","minItems":1,"maxItems":2,"items":{"type":"string",
            "enum":["None","Square","Circle","Diamond","OpenArrow","ClosedArrow","Butt","ROpenArrow","RClosedArrow","Slash"]}},
        "type":{"type":"string","enum":["note","highlight","underline","strikeout","squiggly","replace",
            "rectangle","oval","line","arrow","ink","freehand_highlight","textbox","stamp","polygon",
            "cloud","polyline","callout","caret","attachment"]}}),
    );
    extend(&mut styles, target.clone());
    extend(
        &mut styles,
        json!({"border_color":string,"move":point,
        "points":{"type":"array","minItems":1,"items":point},
        "font_size":{"type":"number","minimum":1,"maximum":400}}),
    );
    let mut reply = target.clone();
    extend(
        &mut reply,
        json!({"text":{"type":"string","minLength":1},"author":author}),
    );
    let mut lock = target.clone();
    extend(&mut lock, json!({"locked":boolean}));
    let mut mark = target.clone();
    extend(&mut mark, json!({"author":author,"marked":boolean}));
    let mut status = target.clone();
    extend(
        &mut status,
        json!({"author":author,
        "status":{"type":"string","enum":["none","accepted","rejected","cancelled","completed"]}}),
    );
    let delete = target.clone();
    extend(&mut target, json!({"open":boolean,"rect":rectangle}));
    let mut definitions = vec![
        tool(
            "comment_list",
            "List page comments and their replies.",
            true,
            &["doc"],
            json!({"doc":document_id,"page":document_id}),
        ),
        tool(
            "comment_add",
            "Add a sticky note, rectangle, or oval to a PDF page.",
            false,
            &["doc", "page", "type"],
            add,
        ),
        tool(
            "comment_edit",
            "Update text, position, or supported styles of a comment.",
            false,
            &["doc"],
            styles,
        ),
        tool(
            "comment_reply",
            "Add a reply to an existing comment.",
            false,
            &["doc", "text"],
            reply,
        ),
        tool(
            "comment_lock",
            "Change whether a comment's position and appearance can be edited.",
            false,
            &["doc"],
            lock,
        ),
        tool(
            "comment_delete",
            "Remove a comment and its associated popup and replies.",
            false,
            &["doc"],
            delete,
        ),
        tool(
            "comment_popup",
            "Create or update the popup note window.",
            false,
            &["doc"],
            target,
        ),
        tool(
            "comment_mark",
            "Set or clear an author's checkmark on a comment.",
            false,
            &["doc"],
            mark,
        ),
        tool(
            "comment_set_status",
            "Record an author's review state for a comment.",
            false,
            &["doc", "status"],
            status,
        ),
        tool(
            "comments_hide",
            "Hide or show comments in the current document view.",
            false,
            &["doc"],
            json!({"doc":document_id,"hidden":boolean}),
        ),
        tool(
            "comments_summarize",
            "Produce a report of the document's comments and replies.",
            false,
            &["doc"],
            json!({"doc":document_id,"out":string,"open":boolean,"sort":{"type":"string","enum":["page","author","date","type"]}}),
        ),
        tool(
            "comments_copy",
            "Serialize selected comments and replies to XFDF.",
            true,
            &["doc", "comments"],
            json!({
            "doc":document_id,"comments":{"type":"array","minItems":1,"items":{"type":"array","minItems":2,"maxItems":2,"items":document_id}}}),
        ),
        tool(
            "comments_paste",
            "Insert supported comments from XFDF on the selected page.",
            false,
            &["doc", "page", "xfdf"],
            json!({
            "doc":document_id,"page":document_id,"xfdf":string,"at":point}),
        ),
    ];
    for definition in &mut definitions {
        match definition["name"].as_str() {
            Some("comments_hide") => definition["command"] = json!("comment.hide_all"),
            Some("comments_summarize") => definition["command"] = json!("comment.summarize"),
            _ => {}
        }
    }
    definitions
}

fn extend(properties: &mut Value, fields: Value) {
    if let (Some(properties), Value::Object(fields)) = (properties.as_object_mut(), fields) {
        properties.extend(fields);
    }
}

fn tool(
    name: &str,
    description: &str,
    read_only: bool,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"read_only":read_only,"command":null,
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(rename = "doc")]
    _doc: usize,
    page: Option<u32>,
}

#[derive(Default, Deserialize)]
struct Target {
    page: Option<u32>,
    index: Option<usize>,
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    #[serde(rename = "type")]
    kind: String,
    at: Option<[f32; 2]>,
    rect: Option<[f32; 4]>,
    author: Option<String>,
    contents: Option<String>,
    color: Option<String>,
    fill: Option<String>,
    opacity: Option<f32>,
    fill_opacity: Option<f32>,
    icon: Option<String>,
    width: Option<f32>,
}

#[derive(Default, Deserialize)]
struct Edit {
    contents: Option<String>,
    color: Option<String>,
    border_color: Option<String>,
    fill: Option<String>,
    opacity: Option<f32>,
    fill_opacity: Option<f32>,
    rect: Option<[f32; 4]>,
    #[serde(rename = "move")]
    translation: Option<[f32; 2]>,
    width: Option<f32>,
}

struct Update {
    object: ObjectId,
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
            if forward {
                pdf.objects.insert(update.object, update.after.clone());
            } else if let Some(before) = &update.before {
                pdf.objects.insert(update.object, before.clone());
            } else {
                pdf.objects.remove(&update.object);
            }
        }
        Ok(())
    }
}

struct PageFrame {
    crop: [f32; 4],
    rotation: i64,
    unit: f32,
}

impl PageFrame {
    fn read(pdf: &Document, page: ObjectId) -> Result<Self, String> {
        let source = crate::pdf::Summary { document: pdf };
        let media = source
            .inherited(page, b"MediaBox")
            .and_then(rectangle)
            .ok_or("page has no valid MediaBox")?;
        let crop = source
            .inherited(page, b"CropBox")
            .and_then(rectangle)
            .unwrap_or(media);
        let crop = [
            crop[0].max(media[0]),
            crop[1].max(media[1]),
            crop[2].min(media[2]),
            crop[3].min(media[3]),
        ];
        let rotation = source
            .inherited(page, b"Rotate")
            .and_then(|v| v.as_i64().ok())
            .unwrap_or(0)
            .rem_euclid(360);
        let unit = source
            .inherited(page, b"UserUnit")
            .and_then(|v| v.as_float().ok())
            .unwrap_or(1.0);
        if !matches!(rotation, 0 | 90 | 180 | 270)
            || !unit.is_finite()
            || unit <= 0.0
            || crop[0] >= crop[2]
            || crop[1] >= crop[3]
        {
            return Err("invalid page coordinates".into());
        }
        Ok(Self {
            crop,
            unit,
            rotation,
        })
    }

    fn user(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [left, bottom, right, top] = self.crop;
        let (x, y) = (x / self.unit, y / self.unit);
        match self.rotation {
            90 => [left + y, bottom + x],
            180 => [right - x, bottom + y],
            270 => [right - y, top - x],
            _ => [left + x, top - y],
        }
    }

    fn view(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [left, bottom, right, top] = self.crop;
        let [x, y] = match self.rotation {
            90 => [y - bottom, x - left],
            180 => [right - x, y - bottom],
            270 => [top - y, right - x],
            _ => [x - left, top - y],
        };
        [x * self.unit, y * self.unit]
    }
}

fn bounds([x, y]: [f32; 2], [x2, y2]: [f32; 2]) -> [f32; 4] {
    [x.min(x2), y.min(y2), x.max(x2), y.max(y2)]
}

fn rectangle(object: &Object) -> Option<[f32; 4]> {
    let values = object.as_array().ok()?;
    let [a, b, c, d] = values.as_slice() else {
        return None;
    };
    Some(bounds(
        [a.as_float().ok()?, b.as_float().ok()?],
        [c.as_float().ok()?, d.as_float().ok()?],
    ))
}

fn pdf_rect(frame: &PageFrame, rect: [f32; 4]) -> Result<Vec<Object>, String> {
    if rect.iter().any(|v| !v.is_finite()) || rect[0] >= rect[2] || rect[1] >= rect[3] {
        return Err("invalid comment rectangle".into());
    }
    Ok(bounds(
        frame.user([rect[0], rect[1]]),
        frame.user([rect[2], rect[3]]),
    )
    .into_iter()
    .map(Object::from)
    .collect())
}

fn view_rect(frame: &PageFrame, [a, b, c, d]: [f32; 4]) -> [f32; 4] {
    bounds(frame.view([a, b]), frame.view([c, d]))
}

fn color(value: &str) -> Result<Vec<Object>, String> {
    let bytes = value.strip_prefix('#').unwrap_or(value).as_bytes();
    if bytes.len() != 6 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err("expected a six-digit RGB color".into());
    }
    let rgb =
        u32::from_str_radix(std::str::from_utf8(bytes).map_err(explain)?, 16).map_err(explain)?;
    Ok([16, 8, 0]
        .into_iter()
        .map(|shift| Object::from(((rgb >> shift) & 255) as f32 / 255.0))
        .collect())
}

fn hex_color(d: &Dictionary, key: &[u8]) -> Option<String> {
    let components = d.get(key).ok()?.as_array().ok()?;
    let component = |v: &Object| {
        v.as_float()
            .ok()
            .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    let (r, g, b) = match components.as_slice() {
        [r, g, b] => (component(r)?, component(g)?, component(b)?),
        [gray] => {
            let gray = component(gray)?;
            (gray, gray, gray)
        }
        _ => return None,
    };
    Some(format!("#{r:02X}{g:02X}{b:02X}"))
}

fn token() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("skaf-{time:x}-{}-{count}", std::process::id())
}

fn field(d: &Dictionary, key: &[u8]) -> Option<String> {
    decode_text_string(d.get(key).ok()?).ok()
}

fn get_annots(pdf: &Document, page: ObjectId) -> Result<Vec<Object>, String> {
    let dict = pdf.get_dictionary(page).map_err(explain)?;
    match dict.get(b"Annots") {
        Ok(Object::Null) | Err(_) => Ok(Vec::new()),
        Ok(value) => pdf
            .dereference(value)
            .and_then(|(_, value)| value.as_array())
            .cloned()
            .map_err(explain),
    }
}

fn annot<'a>(pdf: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    pdf.dereference(object).ok()?.1.as_dict().ok()
}

fn kind(d: &Dictionary) -> Option<&[u8]> {
    d.get(b"Subtype").ok()?.as_name().ok()
}

fn is_comment(d: &Dictionary) -> bool {
    kind(d).is_some_and(|name| !matches!(name, b"Link" | b"Popup" | b"Widget"))
}

fn related(d: &Dictionary, key: &[u8]) -> Option<ObjectId> {
    d.get(key).ok()?.as_reference().ok()
}

fn page_object(pdf: &Document, number: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&number)
        .copied()
        .ok_or_else(|| format!("page {number} does not exist"))
}

fn number(d: &Dictionary, key: &[u8], default: f32) -> f32 {
    d.get(key)
        .ok()
        .and_then(|v| v.as_float().ok())
        .unwrap_or(default)
}

fn comment_value(
    d: &Dictionary,
    page: u32,
    index: usize,
    frame: &PageFrame,
    pdf: &Document,
) -> Result<Value, String> {
    let rect = d
        .get(b"Rect")
        .ok()
        .and_then(rectangle)
        .map(|r| view_rect(frame, r))
        .ok_or("comment has no valid rectangle")?;
    let pop = related(d,b"Popup").and_then(|id| pdf.get_dictionary(id).ok()).and_then(|popup| {
        let rect = rectangle(popup.get(b"Rect").ok()?)?;
        Some(json!({"open":popup.get(b"Open").ok().and_then(|v|v.as_bool().ok()).unwrap_or(false),"rect":view_rect(frame,rect)}))
    });
    let flags = d
        .get(b"F")
        .ok()
        .and_then(|v| v.as_i64().ok())
        .unwrap_or_default();
    let kind = String::from_utf8_lossy(kind(d).unwrap_or_default());
    let modified = field(d, b"M").map(|raw| {
        let s = raw.strip_prefix("D:").unwrap_or(&raw);
        if s.len() >= 12 && s.as_bytes()[..12].iter().all(u8::is_ascii_digit) {
            format!(
                "{}-{}-{} {}:{}",
                &s[..4],
                &s[4..6],
                &s[6..8],
                &s[8..10],
                &s[10..12]
            )
        } else {
            raw
        }
    });
    let mut result = json!({"page":page,"index":index,"id":field(d,b"NM"),"type":kind,"rect":rect,
        "author":field(d,b"T"),"contents":field(d,b"Contents"),"modified":modified,"color":hex_color(d,b"C"),
        "intent":d.get(b"IT").ok().and_then(|v|v.as_name().ok()).map(String::from_utf8_lossy),
        "group":[],"replies":[],"popup":pop,"locked":flags & 128 != 0,"marked":false,
        "marked_by":[],"status":null,"statuses":[],"opacity":number(d,b"CA",1.0)});
    if matches!(kind.as_ref(), "Square" | "Circle") {
        result["fill_opacity"] = json!(number(d, b"ca", 1.0));
        if let Some(fill) = hex_color(d, b"IC") {
            result["fill"] = json!(fill);
        }
    }
    Ok(result)
}

pub(crate) fn list(pdf: &Document, args: Value) -> Result<Value, String> {
    let args: List = serde_json::from_value(args).map_err(explain)?;
    let selected = match args.page {
        Some(page) => vec![(page, page_object(pdf, page)?)],
        None => pdf.get_pages().into_iter().collect(),
    };
    let mut comments = Vec::new();
    for (page, id) in selected {
        let annotations = get_annots(pdf, id)?;
        if annotations.is_empty() {
            continue;
        }
        let frame = PageFrame::read(pdf, id)?;
        for (index, object) in annotations.iter().enumerate() {
            let Some(d) = annot(pdf, object) else {
                continue;
            };
            if !is_comment(d) || related(d, b"IRT").is_some() {
                continue;
            }
            let mut item = comment_value(d, page, index + 1, &frame, pdf)?;
            if let Ok(id) = object.as_reference() {
                let mut replies = Vec::new();
                let mut statuses = Vec::new();
                let mut latest_status = None;
                let mut marked_by = Vec::new();
                for (reply_idx, reply) in annotations.iter().enumerate() {
                    let Some(r) = annot(pdf, reply) else { continue };
                    if related(r, b"IRT") != Some(id) {
                        continue;
                    }
                    match (
                        field(r, b"StateModel").as_deref(),
                        field(r, b"State"),
                        field(r, b"T"),
                    ) {
                        (Some("Marked"), Some(state), Some(author)) => {
                            marked_by.retain(|a| a != &author);
                            if state == "Marked" {
                                marked_by.push(author);
                            }
                        }
                        (Some("Review"), Some(state), Some(author)) => {
                            latest_status = Some(state.clone());
                            let current = json!({"author":author,"status":state});
                            if let Some(previous) = statuses
                                .iter_mut()
                                .find(|v: &&mut Value| v["author"] == author.as_str())
                            {
                                *previous = current;
                            } else {
                                statuses.push(current);
                            }
                        }
                        _ => {
                            let mut value = comment_value(r, page, reply_idx + 1, &frame, pdf)?;
                            if let Some(fields) = value.as_object_mut() {
                                for key in ["locked", "replies", "opacity"] {
                                    fields.remove(key);
                                }
                            }
                            replies.push(value);
                        }
                    }
                }
                item["replies"] = json!(replies);
                item["marked"] = json!(!marked_by.is_empty());
                item["marked_by"] = json!(marked_by);
                item["status"] = json!(latest_status);
                item["statuses"] = json!(statuses);
            }
            comments.push(item);
        }
    }
    Ok(json!({"count":comments.len(),"comments":comments}))
}

pub(crate) fn hide_for_preview(pdf: &mut Document) -> Result<(), String> {
    for id in pdf.get_pages().into_values() {
        let original = get_annots(pdf, id)?;
        if original.is_empty() {
            continue;
        }
        let visible = original
            .into_iter()
            .filter(|object| {
                annot(pdf, object)
                    .is_none_or(|value| matches!(kind(value), Some(b"Link" | b"Widget") | None))
            })
            .collect::<Vec<_>>();
        pdf.get_dictionary_mut(id)
            .map_err(explain)?
            .set("Annots", visible);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SummaryOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    out: Option<PathBuf>,
    open: Option<bool>,
    sort: Option<String>,
}

pub(crate) fn summary(
    pdf: &Document,
    name: &str,
    args: Value,
) -> Result<(Document, String, Option<PathBuf>, bool), String> {
    let options: SummaryOptions = serde_json::from_value(args).map_err(explain)?;
    let sort = options.sort.as_deref().unwrap_or("page");
    let mut list = list(pdf, json!({"doc":options._doc}))?;
    let comments = list["comments"]
        .as_array_mut()
        .ok_or("could not read the comment list")?;
    let sort_field = match sort {
        "page" => "page",
        "author" => "author",
        "date" => "modified",
        "type" => "type",
        _ => return Err("invalid comment summary sort".into()),
    };
    if sort_field != "page" {
        comments.sort_by(|a, b| {
            a[sort_field]
                .as_str()
                .unwrap_or_default()
                .cmp(b[sort_field].as_str().unwrap_or_default())
        });
    }
    let mut text = format!("Summary of Comments on {name}\n");
    if comments.is_empty() {
        text.push_str("No comments to display.\n");
    }
    let mut previous = None;
    for (index, comment) in comments.iter().enumerate() {
        if sort_field == "page" {
            let page = comment["page"].as_u64();
            if page != previous {
                use std::fmt::Write as _;
                writeln!(text, "Page: {}", page.unwrap_or_default()).map_err(explain)?;
                previous = page;
            }
        }
        use std::fmt::Write as _;
        write!(text, "Number: {}  ", index + 1).map_err(explain)?;
        summary_line(&mut text, comment, false)?;
        if let Some(replies) = comment["replies"].as_array() {
            for reply in replies {
                summary_line(&mut text, reply, true)?;
            }
        }
    }
    let name = format!("Summary of comments on {name}");
    let (pdf, _) = crate::automation::document::create::make(
        json!({"from":"text","text":text,"name":name}),
        |_| Err("unexpected summary input path".into()),
    )?;
    let open = options.open.unwrap_or(options.out.is_none());
    Ok((pdf, name, options.out, open))
}

fn summary_line(out: &mut String, row: &Value, reply: bool) -> Result<(), String> {
    use std::fmt::Write as _;
    let indent = if reply { "    " } else { "" };
    let kind = if reply {
        "Reply"
    } else {
        match row["type"].as_str().unwrap_or_default() {
            "Text" => "Sticky Note",
            "Square" => "Rectangle",
            "Circle" => "Oval",
            kind => kind,
        }
    };
    writeln!(
        out,
        "{indent}Author: {}  Subject: {kind}  Date: {}",
        row["author"].as_str().unwrap_or_default(),
        row["modified"].as_str().unwrap_or_default()
    )
    .map_err(explain)?;
    if let Some(text) = row["contents"].as_str() {
        for line in text.lines() {
            writeln!(out, "{indent}{line}").map_err(explain)?;
        }
    }
    Ok(())
}

fn selected(pdf: &Document, target: Target) -> Result<(u32, ObjectId, ObjectId), String> {
    if let Some(id) = target.id {
        for (page, page_id) in pdf.get_pages() {
            if target.page.is_some_and(|n| n != page) {
                continue;
            }
            for object in get_annots(pdf, page_id)? {
                if annot(pdf, &object)
                    .is_some_and(|d| is_comment(d) && field(d, b"NM").as_deref() == Some(&id))
                {
                    return Ok((page, page_id, object.as_reference().map_err(explain)?));
                }
            }
        }
        return Err(format!(
            "there is no comment with id {id} (see comment_list)"
        ));
    }
    let page = target.page.ok_or("pass a comment id or page and index")?;
    let index = target.index.ok_or("pass a comment id or page and index")?;
    let page_id = page_object(pdf, page)?;
    let values = get_annots(pdf, page_id)?;
    let selected = index
        .checked_sub(1)
        .and_then(|i| values.get(i))
        .filter(|object| annot(pdf, object).is_some_and(is_comment));
    let object = selected
        .ok_or_else(|| format!("there is no comment {index} on page {page} (see comment_list)"))?;
    Ok((page, page_id, object.as_reference().map_err(explain)?))
}

fn update(pdf: &Document, id: ObjectId, value: impl Into<Object>) -> Update {
    Update {
        object: id,
        before: pdf.objects.get(&id).cloned(),
        after: value.into(),
    }
}

fn set_annots(pdf: &Document, page: ObjectId, annots: Vec<Object>) -> Result<Update, String> {
    let mut selected = pdf.get_dictionary(page).map_err(explain)?.clone();
    selected.set("Annots", annots);
    Ok(update(pdf, page, selected))
}

fn apply_fields(d: &mut Dictionary, image: &Edit) -> Result<(), String> {
    if let Some(v) = &image.contents {
        d.set("Contents", text_string(v));
    }
    if let Some(v) = image.border_color.as_ref().or(image.color.as_ref()) {
        d.set("C", color(v)?);
    }
    if let Some(v) = &image.fill {
        d.set("IC", color(v)?);
    }
    for (key, value) in [("CA", image.opacity), ("ca", image.fill_opacity)] {
        if let Some(value) = value {
            if !(0.0..=1.0).contains(&value) {
                return Err("opacity must be from 0 to 1".into());
            }
            d.set(key, value);
        }
    }
    if let Some(w) = image.width {
        if !w.is_finite() || w < 0.0 {
            return Err("invalid border width".into());
        }
        let mut style = d
            .get(b"BS")
            .ok()
            .and_then(|x| x.as_dict().ok())
            .cloned()
            .unwrap_or_default();
        style.set("W", w);
        d.set("BS", style);
    }
    Ok(())
}

fn take_add(pdf: &mut Document, args: Add) -> Result<(Value, Change), String> {
    let page = page_object(pdf, args.page)?;
    let frame = PageFrame::read(pdf, page)?;
    let (subtype, label, default) = match args.kind.as_str() {
        "note" => ("Text", "Add sticky note", "#FFD100"),
        "rectangle" => ("Square", "Add rectangle", "#E32121"),
        "oval" => ("Circle", "Add oval", "#E32121"),
        _ => return Err("this build supports note, rectangle, and oval comments".into()),
    };
    let rect = if subtype == "Text" {
        let [x, y] = args.at.ok_or("a note needs `at`")?;
        [x, y, x + 20.0, y + 20.0]
    } else {
        args.rect.ok_or("a shape needs `rect`")?
    };
    let identity = token();
    let mut d = dictionary! {"Type"=>"Annot","P"=>page,"Subtype"=>subtype,"Rect"=>pdf_rect(&frame,rect)?,
    "T"=>text_string(args.author.as_deref().unwrap_or("User")),"NM"=>text_string(&identity),"F"=>4};
    apply_fields(
        &mut d,
        &Edit {
            contents: args.contents,
            color: Some(args.color.unwrap_or_else(|| default.into())),
            fill: args.fill,
            opacity: args.opacity,
            fill_opacity: args.fill_opacity,
            width: args.width,
            ..Default::default()
        },
    )?;
    let id = pdf.new_object_id();
    let mut objects = get_annots(pdf, page)?;
    objects.push(Object::Reference(id));
    let index = objects.len();
    let mut updates = Vec::new();
    if subtype == "Text" {
        let popup = pdf.new_object_id();
        d.set("Popup", popup);
        d.set(
            "Name",
            Object::Name(args.icon.unwrap_or_else(|| "Comment".into()).into_bytes()),
        );
        let [x, y, _, _] = rect;
        let popup = (
            popup,
            dictionary! {"Type"=>"Annot","P"=>page,"Subtype"=>"Popup","Parent"=>id,
            "Rect"=>pdf_rect(&frame,[x+30.0,y,x+230.0,y+120.0])?,"Open"=>false},
        );
        objects.push(Object::Reference(popup.0));
        updates.push(update(pdf, popup.0, popup.1));
    }
    updates.push(update(pdf, id, d));
    updates.push(set_annots(pdf, page, objects)?);
    Ok((
        json!({"comment":{"id":identity,"index":index,"page":args.page}}),
        Change { label, updates },
    ))
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let (extra, change) = if name == "comments_paste" {
        paste(pdf, serde_json::from_value(args).map_err(explain)?)?
    } else if name == "comment_add" {
        take_add(pdf, serde_json::from_value(args).map_err(explain)?)?
    } else {
        let mut args = args
            .as_object()
            .cloned()
            .ok_or("expected a comment arguments object")?;
        let mut target = serde_json::Map::new();
        args.remove("doc");
        for key in ["id", "page", "index"] {
            if let Some(value) = args.remove(key) {
                target.insert(key.into(), value);
            }
        }
        let (_, page, id) = selected(
            pdf,
            serde_json::from_value(Value::Object(target)).map_err(explain)?,
        )?;
        let mut d = pdf.get_dictionary(id).map_err(explain)?.clone();
        let frame = PageFrame::read(pdf, page)?;
        let locked = d
            .get(b"F")
            .ok()
            .and_then(|v| v.as_i64().ok())
            .unwrap_or_default()
            & 128
            != 0;
        let mut updates = Vec::new();
        let label = match name {
            "comment_delete" => {
                if locked {
                    return Err("the comment is locked".into());
                }
                if !args.is_empty() {
                    return Err("unexpected comment deletion options".into());
                }
                let mut annotations = get_annots(pdf, page)?;
                let mut dependents = BTreeMap::<ObjectId, Vec<ObjectId>>::new();
                for object in &annotations {
                    if let (Ok(child), Some(candidate)) =
                        (object.as_reference(), annot(pdf, object))
                    {
                        for parent in [b"Parent".as_slice(), b"IRT"]
                            .into_iter()
                            .filter_map(|key| related(candidate, key))
                        {
                            dependents.entry(parent).or_default().push(child);
                        }
                    }
                }
                let mut removed = BTreeSet::new();
                let mut queue = vec![id];
                while let Some(object) = queue.pop() {
                    if removed.insert(object)
                        && let Some(children) = dependents.remove(&object)
                    {
                        queue.extend(children);
                    }
                }
                annotations.retain(|obj| !obj.as_reference().is_ok_and(|k| removed.contains(&k)));
                updates.push(set_annots(pdf, page, annotations)?);
                "Delete comment"
            }
            "comment_edit" => {
                if locked && args.keys().any(|key| key != "contents") {
                    return Err("the comment is locked".into());
                }
                if args.keys().any(|key| {
                    ![
                        "contents",
                        "color",
                        "border_color",
                        "fill",
                        "opacity",
                        "fill_opacity",
                        "rect",
                        "move",
                        "width",
                    ]
                    .contains(&key.as_str())
                }) {
                    return Err("unsupported comment editing option".into());
                }
                let edit: Edit = serde_json::from_value(Value::Object(args)).map_err(explain)?;
                let previous = rectangle(d.get(b"Rect").map_err(explain)?)
                    .ok_or("comment has no valid rectangle")?;
                let previous = view_rect(&frame, previous);
                let mut rect = edit.rect.unwrap_or(previous);
                if let Some([dx, dy]) = edit.translation {
                    rect[0] += dx;
                    rect[2] += dx;
                    rect[1] += dy;
                    rect[3] += dy;
                }
                if edit.rect.is_some() || edit.translation.is_some() {
                    if !matches!(kind(&d), Some(b"Text" | b"Square" | b"Circle")) || d.has(b"AP") {
                        return Err(
                            "cannot move a comment with unsupported appearance geometry".into()
                        );
                    }
                    d.set("Rect", pdf_rect(&frame, rect)?);
                    if let Some(popup_id) = related(&d, b"Popup") {
                        let mut popup = pdf.get_dictionary(popup_id).map_err(explain)?.clone();
                        let [x1, y1, x2, y2] = view_rect(
                            &frame,
                            rectangle(popup.get(b"Rect").map_err(explain)?)
                                .ok_or("invalid popup rectangle")?,
                        );
                        let (dx, dy) = (rect[0] - previous[0], rect[1] - previous[1]);
                        popup.set(
                            "Rect",
                            pdf_rect(&frame, [x1 + dx, y1 + dy, x2 + dx, y2 + dy])?,
                        );
                        updates.push(update(pdf, popup_id, popup));
                    }
                }
                if d.has(b"AP")
                    && (edit.color.is_some()
                        || edit.border_color.is_some()
                        || edit.fill.is_some()
                        || edit.opacity.is_some()
                        || edit.width.is_some()
                        || edit.fill_opacity.is_some())
                {
                    return Err("cannot restyle a comment with a custom appearance".into());
                }
                apply_fields(&mut d, &edit)?;
                updates.push(update(pdf, id, d));
                "Edit comment"
            }
            "comment_reply" => {
                if args
                    .keys()
                    .any(|key| !["text", "author"].contains(&key.as_str()))
                {
                    return Err("unsupported comment reply option".into());
                }
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("a reply needs text")?;
                let author = args
                    .get("author")
                    .map(|v| v.as_str().ok_or("author must be a string"))
                    .transpose()?
                    .unwrap_or("User");
                let reply = pdf.new_object_id();
                let mut child = dictionary! {"Type"=>"Annot","Subtype"=>"Text","P"=>page,"IRT"=>id,"RT"=>"R","F"=>4,"NM"=>text_string(&token()),
                "Rect"=>d.get(b"Rect").map_err(explain)?.clone(),"Contents"=>text_string(text),"T"=>text_string(author)};
                if let Ok(color) = d.get(b"C") {
                    child.set("C", color.clone());
                }
                let mut annotations = get_annots(pdf, page)?;
                annotations.push(Object::Reference(reply));
                updates.push(update(pdf, reply, child));
                updates.push(set_annots(pdf, page, annotations)?);
                "Reply"
            }
            "comment_mark" | "comment_set_status" => {
                let state_key = if name == "comment_mark" {
                    "marked"
                } else {
                    "status"
                };
                if args
                    .keys()
                    .any(|key| !["author", state_key].contains(&key.as_str()))
                {
                    return Err("unsupported comment state option".into());
                }
                let author = args
                    .get("author")
                    .map(|v| v.as_str().ok_or("author must be a string"))
                    .transpose()?
                    .unwrap_or("User");
                let (model, state, label) = if name == "comment_mark" {
                    if args
                        .get("marked")
                        .map(|v| v.as_bool().ok_or("marked must be a boolean"))
                        .transpose()?
                        .unwrap_or(true)
                    {
                        ("Marked", "Marked", "Mark with checkmark")
                    } else {
                        ("Marked", "Unmarked", "Remove checkmark")
                    }
                } else {
                    let (state, label) = match args.get("status").and_then(Value::as_str) {
                        Some("none") => ("None", "Set status None"),
                        Some("accepted") => ("Accepted", "Set status Accepted"),
                        Some("rejected") => ("Rejected", "Set status Rejected"),
                        Some("cancelled") => ("Cancelled", "Set status Cancelled"),
                        Some("completed") => ("Completed", "Set status Completed"),
                        _ => return Err("unsupported review status".into()),
                    };
                    ("Review", state, label)
                };
                let child = pdf.new_object_id();
                let entry = dictionary! {
                    "Type"=>"Annot","Subtype"=>"Text","P"=>page,"IRT"=>id,"RT"=>"R","F"=>30,
                    "NM"=>text_string(&token()),"Rect"=>d.get(b"Rect").map_err(explain)?.clone(),
                    "StateModel"=>text_string(model),"State"=>text_string(state),
                    "Contents"=>text_string(&format!("{state} set by {author}")),"T"=>text_string(author)
                };
                let mut annotations = get_annots(pdf, page)?;
                annotations.push(Object::Reference(child));
                updates.push(update(pdf, child, entry));
                updates.push(set_annots(pdf, page, annotations)?);
                label
            }
            "comment_lock" => {
                if args.keys().any(|key| key != "locked") {
                    return Err("unsupported comment lock option".into());
                }
                let locked = args
                    .get("locked")
                    .map(|v| v.as_bool().ok_or("locked must be a boolean"))
                    .transpose()?
                    .unwrap_or(true);
                let flags = d
                    .get(b"F")
                    .ok()
                    .and_then(|v| v.as_i64().ok())
                    .unwrap_or_default();
                d.set("F", if locked { flags | 128 } else { flags & !128 });
                updates.push(update(pdf, id, d));
                if locked {
                    "Lock comment"
                } else {
                    "Unlock comment"
                }
            }
            "comment_popup" => {
                if args
                    .keys()
                    .any(|key| !["rect", "open"].contains(&key.as_str()))
                {
                    return Err("unsupported popup option".into());
                }
                let existing = related(&d, b"Popup");
                let popup_id = existing.unwrap_or_else(|| pdf.new_object_id());
                let mut popup = if existing.is_some() {
                    pdf.get_dictionary(popup_id).map_err(explain)?.clone()
                } else {
                    let [x, y, _, _] = view_rect(
                        &frame,
                        rectangle(d.get(b"Rect").map_err(explain)?)
                            .ok_or("invalid comment rectangle")?,
                    );
                    dictionary! {"Type"=>"Annot","Subtype"=>"Popup","Parent"=>id,"P"=>page,
                    "Rect"=>pdf_rect(&frame,[x+30.0,y,x+230.0,y+120.0])?,"Open"=>false}
                };
                let moving = args.contains_key("rect");
                if let Some(value) = args.remove("rect") {
                    popup.set(
                        "Rect",
                        pdf_rect(&frame, serde_json::from_value(value).map_err(explain)?)?,
                    );
                }
                let open = args
                    .get("open")
                    .map(|value| value.as_bool().ok_or("open must be a boolean"))
                    .transpose()?;
                if let Some(open) = open {
                    popup.set("Open", open);
                }
                if existing.is_none() {
                    d.set("Popup", popup_id);
                    let mut annotations = get_annots(pdf, page)?;
                    annotations.push(Object::Reference(popup_id));
                    updates.push(update(pdf, id, d));
                    updates.push(set_annots(pdf, page, annotations)?);
                }
                updates.push(update(pdf, popup_id, popup));
                match (moving, open) {
                    (true, _) => "Move comment pop-up",
                    (_, Some(true)) => "Open comment pop-up",
                    (_, Some(false)) => "Close comment pop-up",
                    _ => return Err("pass a popup rectangle or open state".into()),
                }
            }
            _ => return Err(format!("unknown tool {name:?}")),
        };
        (json!({}), Change { label, updates })
    };
    change.apply(pdf, true)?;
    Ok((extra, change))
}

fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}

const MAX_XFDF: usize = 4 * 1024 * 1024;
const MAX_COPIED: usize = 2_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    comments: Vec<(u32, usize)>,
}

pub(crate) fn copy(pdf: &Document, name: &str, args: Value) -> Result<Value, String> {
    use std::fmt::Write as _;
    let options: CopyOptions = serde_json::from_value(args).map_err(explain)?;
    if options.comments.is_empty() || options.comments.len() > MAX_COPIED {
        return Err("invalid comment selection size".into());
    }
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n<annots>\n",
    );
    let mut copied = BTreeSet::new();
    let mut selected_count = BTreeSet::new();
    for (page, index) in options.comments {
        let (_, page_id, id) = selected(
            pdf,
            Target {
                page: Some(page),
                index: Some(index),
                id: None,
            },
        )?;
        selected_count.insert(id);
        copy_thread(pdf, page, page_id, id, &mut copied, &mut xml)?;
    }
    writeln!(
        xml,
        "</annots>\n<f href=\"{}\"/>\n</xfdf>",
        quick_xml::escape::escape(name)
    )
    .map_err(explain)?;
    if xml.len() > MAX_XFDF {
        return Err("XFDF clipboard data exceeds the supported size".into());
    }
    Ok(json!({"comments":selected_count.len(),"xfdf":xml}))
}

fn copy_thread(
    pdf: &Document,
    page: u32,
    page_id: ObjectId,
    initial: ObjectId,
    copied: &mut BTreeSet<ObjectId>,
    xml: &mut String,
) -> Result<(), String> {
    let annots = get_annots(pdf, page_id)?;
    let mut queue = vec![initial];
    while let Some(id) = queue.pop() {
        if !copied.insert(id) {
            continue;
        }
        if copied.len() > MAX_COPIED || xml.len() > MAX_XFDF {
            return Err("too many comments for an XFDF clipboard".into());
        }
        let annotation = pdf.get_dictionary(id).map_err(explain)?;
        append_xfdf(pdf, page, id, annotation, xml)?;
        queue.extend(annots.iter().rev().filter_map(|item| {
            let dictionary = annot(pdf, item)?;
            (related(dictionary, b"IRT") == Some(id))
                .then(|| item.as_reference().ok())
                .flatten()
        }));
    }
    Ok(())
}

fn append_xfdf(
    pdf: &Document,
    page: u32,
    id: ObjectId,
    d: &Dictionary,
    xml: &mut String,
) -> Result<(), String> {
    use quick_xml::escape::escape;
    use std::fmt::Write as _;
    let tag = match kind(d) {
        Some(b"Text") => "text",
        Some(b"Square") => "square",
        Some(b"Circle") => "circle",
        _ => return Err("copy supports sticky notes, rectangles, ovals, and their replies".into()),
    };
    let rect = rectangle(d.get(b"Rect").map_err(explain)?).ok_or("invalid comment rectangle")?;
    let xid = |object: ObjectId, d: &Dictionary| {
        field(d, b"NM").unwrap_or_else(|| format!("comment-{}-{}", object.0, object.1))
    };
    write!(
        xml,
        "<{tag} page=\"{}\" rect=\"{},{},{},{}\" name=\"{}\"",
        page - 1,
        rect[0],
        rect[1],
        rect[2],
        rect[3],
        escape(xid(id, d))
    )
    .map_err(explain)?;
    for (attribute, key) in [
        ("title", b"T".as_slice()),
        ("subject", b"Subj"),
        ("date", b"M"),
        ("creationdate", b"CreationDate"),
        ("state", b"State"),
        ("statemodel", b"StateModel"),
    ] {
        if let Some(value) = field(d, key) {
            write!(xml, " {attribute}=\"{}\"", escape(value)).map_err(explain)?;
        }
    }
    for (attribute, key) in [("color", b"C".as_slice()), ("interior-color", b"IC")] {
        if let Some(value) = hex_color(d, key) {
            write!(xml, " {attribute}=\"{value}\"").map_err(explain)?;
        }
    }
    let opacity = number(d, b"CA", 1.0);
    if opacity != 1.0 {
        write!(xml, " opacity=\"{opacity}\"").map_err(explain)?;
    }
    if let Some(icon) = d.get(b"Name").ok().and_then(|v| v.as_name().ok()) {
        write!(xml, " icon=\"{}\"", escape(String::from_utf8_lossy(icon))).map_err(explain)?;
    }
    if let Some(parent) = related(d, b"IRT") {
        let referenced = pdf.get_dictionary(parent).map_err(explain)?;
        write!(xml, " inreplyto=\"{}\"", escape(xid(parent, referenced))).map_err(explain)?;
    }
    let flags = d
        .get(b"F")
        .ok()
        .and_then(|v| v.as_i64().ok())
        .unwrap_or_default();
    let flags = [
        (4, "print"),
        (8, "nozoom"),
        (16, "norotate"),
        (128, "locked"),
    ]
    .into_iter()
    .filter_map(|(bit, name)| (bit & flags != 0).then_some(name))
    .collect::<Vec<_>>();
    if !flags.is_empty() {
        write!(xml, " flags=\"{}\"", flags.join(",")).map_err(explain)?;
    }
    xml.push('>');
    if let Some(contents) = field(d, b"Contents") {
        write!(xml, "<contents>{}</contents>", escape(contents)).map_err(explain)?;
    }
    if let Some(popup) = related(d, b"Popup").and_then(|id| pdf.get_dictionary(id).ok())
        && let Some(rect) = popup.get(b"Rect").ok().and_then(rectangle)
    {
        let open = if popup
            .get(b"Open")
            .ok()
            .and_then(|v| v.as_bool().ok())
            .unwrap_or(false)
        {
            "yes"
        } else {
            "no"
        };
        write!(
            xml,
            "<popup page=\"{}\" rect=\"{},{},{},{}\" open=\"{open}\"/>",
            page - 1,
            rect[0],
            rect[1],
            rect[2],
            rect[3]
        )
        .map_err(explain)?;
    }
    writeln!(xml, "</{tag}>").map_err(explain)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasteOptions {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    xfdf: String,
    at: Option<[f32; 2]>,
}

struct ClipboardAnnotation {
    kind: &'static str,
    attributes: BTreeMap<String, String>,
    contents: Option<String>,
    popup: Option<BTreeMap<String, String>>,
}

fn xfdf_attributes(
    event: &quick_xml::events::BytesStart<'_>,
) -> Result<BTreeMap<String, String>, String> {
    event
        .attributes()
        .map(|attribute| {
            let attribute = attribute.map_err(explain)?;
            let key = attribute.key.as_ref().to_owned();
            let value = attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(explain)?
                .into_owned();
            Ok((key, value))
        })
        .collect()
}

fn xfdf_rect(attributes: &BTreeMap<String, String>) -> Result<[f32; 4], String> {
    let raw = attributes
        .get("rect")
        .ok_or("an XFDF comment has no rectangle")?;
    let points: Vec<f32> = raw
        .split(',')
        .map(|v| v.trim().parse().map_err(explain))
        .collect::<Result<_, _>>()?;
    let [a, b, c, d]: [f32; 4] = points
        .try_into()
        .map_err(|_| "an XFDF rectangle must have four coordinates")?;
    if ![a, b, c, d].iter().all(|v| v.is_finite()) {
        return Err("invalid XFDF rectangle".into());
    }
    let b = bounds([a, b], [c, d]);
    if b[0] == b[2] || b[1] == b[3] {
        return Err("empty XFDF rectangle".into());
    }
    Ok(b)
}

enum ClipboardRoot {
    Before,
    Open,
    Finished,
}

enum ClipboardFrame {
    Root,
    Annotations,
    File,
    Annotation {
        local: &'static [u8],
        entry: ClipboardAnnotation,
    },
    Contents,
    Popup,
    Appearance,
}

impl ClipboardFrame {
    fn local_name(&self) -> &[u8] {
        match self {
            Self::Root => b"xfdf",
            Self::Annotations => b"annots",
            Self::File => b"f",
            Self::Annotation { local, .. } => local,
            Self::Contents => b"contents",
            Self::Popup => b"popup",
            Self::Appearance => b"appearance",
        }
    }
}

fn xfdf_contents(stack: &mut [ClipboardFrame]) -> Option<&mut String> {
    let [
        ..,
        ClipboardFrame::Annotation { entry, .. },
        ClipboardFrame::Contents,
    ] = stack
    else {
        return None;
    };
    entry.contents.as_mut()
}

fn xfdf_parse(xml: &str) -> Result<Vec<ClipboardAnnotation>, String> {
    use quick_xml::events::Event;
    if xml.len() > MAX_XFDF {
        return Err("XFDF clipboard data exceeds the supported size".into());
    }
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut result = Vec::new();
    let mut stack = Vec::new();
    let mut root = ClipboardRoot::Before;
    loop {
        let event = reader.read_event().map_err(explain)?;
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(start) | Event::Empty(start) => {
                let name = start.local_name();
                let local = name.as_ref().as_bytes();
                if stack.len() > 32 {
                    return Err("XFDF nesting limit exceeded".into());
                }
                let frame = match (stack.last_mut(), local) {
                    (None, b"xfdf") if matches!(root, ClipboardRoot::Before) => {
                        root = if empty {
                            ClipboardRoot::Finished
                        } else {
                            ClipboardRoot::Open
                        };
                        ClipboardFrame::Root
                    }
                    (Some(ClipboardFrame::Root), b"annots") => ClipboardFrame::Annotations,
                    (Some(ClipboardFrame::Root), b"f") => ClipboardFrame::File,
                    (Some(ClipboardFrame::Annotations), b"text" | b"square" | b"circle") => {
                        let (kind, local): (_, &'static [u8]) = match local {
                            b"text" => ("Text", b"text"),
                            b"square" => ("Square", b"square"),
                            _ => ("Circle", b"circle"),
                        };
                        let entry = ClipboardAnnotation {
                            kind,
                            attributes: xfdf_attributes(&start)?,
                            contents: None,
                            popup: None,
                        };
                        if empty {
                            result.push(entry);
                            if result.len() >= MAX_COPIED {
                                return Err("too many comments in XFDF".into());
                            }
                            continue;
                        }
                        if result.len() >= MAX_COPIED {
                            return Err("too many comments in XFDF".into());
                        }
                        ClipboardFrame::Annotation { local, entry }
                    }
                    (Some(ClipboardFrame::Annotation { entry, .. }), b"contents") => {
                        entry.contents = Some(String::new());
                        ClipboardFrame::Contents
                    }
                    (Some(ClipboardFrame::Annotation { entry, .. }), b"popup") => {
                        entry.popup = Some(xfdf_attributes(&start)?);
                        ClipboardFrame::Popup
                    }
                    (Some(ClipboardFrame::Annotation { .. }), b"appearance") => {
                        ClipboardFrame::Appearance
                    }
                    _ => {
                        return Err(format!(
                            "unsupported XFDF element {}",
                            String::from_utf8_lossy(local)
                        ));
                    }
                };
                if !empty {
                    stack.push(frame);
                }
            }
            Event::End(end) => {
                let frame = stack.pop().ok_or("unexpected XFDF end element")?;
                if frame.local_name() != end.local_name().as_ref().as_bytes() {
                    return Err("malformed XFDF element".into());
                }
                match frame {
                    ClipboardFrame::Root => root = ClipboardRoot::Finished,
                    ClipboardFrame::Annotation { entry, .. } => result.push(entry),
                    _ => {}
                }
            }
            Event::Text(text) if matches!(stack.last(), Some(ClipboardFrame::Contents)) => {
                let value = text.xml_content(quick_xml::XmlVersion::Implicit1_0);
                xfdf_contents(&mut stack)
                    .ok_or("orphan XFDF text")?
                    .push_str(&value);
            }
            Event::CData(text) if matches!(stack.last(), Some(ClipboardFrame::Contents)) => {
                let value = text.xml_content(quick_xml::XmlVersion::Implicit1_0);
                xfdf_contents(&mut stack)
                    .ok_or("orphan XFDF text")?
                    .push_str(&value);
            }
            Event::GeneralRef(entity) if matches!(stack.last(), Some(ClipboardFrame::Contents)) => {
                let value = match entity.resolve_char_ref().map_err(explain)? {
                    Some(value) => value,
                    None => match entity
                        .xml_content(quick_xml::XmlVersion::Implicit1_0)
                        .as_ref()
                    {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => return Err("unsupported XFDF entity".into()),
                    },
                };
                xfdf_contents(&mut stack)
                    .ok_or("orphan XFDF entity")?
                    .push(value);
            }
            Event::DocType(_) => return Err("XFDF document types are not supported".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if !matches!(root, ClipboardRoot::Finished) || !stack.is_empty() || result.is_empty() {
        return Err("XFDF does not contain supported comments".into());
    }
    Ok(result)
}

fn paste(pdf: &mut Document, args: PasteOptions) -> Result<(Value, Change), String> {
    let entries = xfdf_parse(&args.xfdf)?;
    let page = page_object(pdf, args.page)?;
    let frame = PageFrame::read(pdf, page)?;
    let rects = entries
        .iter()
        .map(|entry| xfdf_rect(&entry.attributes))
        .collect::<Result<Vec<_>, _>>()?;
    let [dx, dy] = if let Some(at) = args.at {
        let envelope = rects
            .iter()
            .copied()
            .map(|r| view_rect(&frame, r))
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
            .ok_or("no comment rectangles")?;
        [
            at[0] - (envelope[0] + envelope[2]) / 2.0,
            at[1] - (envelope[1] + envelope[3]) / 2.0,
        ]
    } else {
        [0.0, 0.0]
    };
    let translate = |rect| {
        let [a, b, c, d] = view_rect(&frame, rect);
        pdf_rect(&frame, [a + dx, b + dy, c + dx, d + dy])
    };
    let ids: Vec<_> = (0..entries.len()).map(|_| pdf.new_object_id()).collect();
    let mut names = BTreeMap::new();
    for (entry, id) in entries.iter().zip(&ids) {
        if let Some(name) = entry.attributes.get("name")
            && names.insert(name.as_str(), *id).is_some()
        {
            return Err("duplicate comment name in XFDF".into());
        }
    }
    let mut annotations = get_annots(pdf, page)?;
    let mut updates = Vec::new();
    for ((entry, id), rect) in entries.iter().zip(&ids).zip(rects) {
        let mut d = dictionary! {"Type"=>"Annot","Subtype"=>entry.kind,"P"=>page,"NM"=>text_string(&token()),"Rect"=>translate(rect)?};
        for (attribute, key) in [
            ("title", "T"),
            ("subject", "Subj"),
            ("date", "M"),
            ("creationdate", "CreationDate"),
            ("state", "State"),
            ("statemodel", "StateModel"),
        ] {
            if let Some(value) = entry.attributes.get(attribute) {
                d.set(key, text_string(value));
            }
        }
        for (attribute, key) in [("color", "C"), ("interior-color", "IC")] {
            if let Some(value) = entry.attributes.get(attribute) {
                d.set(key, color(value)?);
            }
        }
        if let Some(icon) = entry.attributes.get("icon") {
            d.set("Name", Object::Name(icon.as_bytes().to_vec()));
        }
        if let Some(contents) = &entry.contents {
            d.set("Contents", text_string(contents));
        }
        if let Some(opacity) = entry.attributes.get("opacity") {
            let value: f32 = opacity.parse().map_err(explain)?;
            if !(0.0..=1.0).contains(&value) {
                return Err("invalid XFDF opacity".into());
            }
            d.set("CA", value);
        }
        if let Some(parent) = entry.attributes.get("inreplyto") {
            let parent = names
                .get(parent.as_str())
                .filter(|parent| *parent != id)
                .ok_or("XFDF reply has no copied parent")?;
            d.set("IRT", *parent);
            d.set("RT", "R");
        }
        if let Some(flags) = entry.attributes.get("flags") {
            let value = flags
                .split(',')
                .map(|flag| match flag.trim() {
                    "print" => 4,
                    "nozoom" => 8,
                    "norotate" => 16,
                    "locked" => 128,
                    _ => 0,
                })
                .fold(0_i64, |a, b| a | b);
            d.set("F", value);
        }
        annotations.push(Object::Reference(*id));
        if let Some(popup) = &entry.popup {
            let popup_id = pdf.new_object_id();
            d.set("Popup", popup_id);
            let popup = dictionary! {"Type"=>"Annot","Subtype"=>"Popup","Parent"=>*id,"P"=>page,
            "Rect"=>translate(xfdf_rect(popup)?)?,
            "Open"=>popup.get("open").is_some_and(|v|v=="yes")};
            annotations.push(Object::Reference(popup_id));
            updates.push(update(pdf, popup_id, popup));
        }
        updates.push(update(pdf, *id, d));
    }
    updates.push(set_annots(pdf, page, annotations)?);
    Ok((
        json!({"comments":ids.len()}),
        Change {
            label: "Paste comments",
            updates,
        },
    ))
}
