pub(super) mod data;
pub(super) mod flatten;
pub(super) mod widgets;

mod xfa;
use std::collections::{BTreeMap, BTreeSet};

use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream, StringFormat,
    content::{Content, Operation},
    decode_text_string, dictionary, text_string,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pdf::Summary;

const MAX_FIELDS: usize = 10000;
const NAMES: &[&str] = &[
    "form_fields",
    "form_fill",
    "form_reset",
    "form_add_field",
    "form_add_field_table",
    "form_set_props",
    "form_delete_field",
    "form_copy_field",
    "form_tab_order",
    "form_calculation_order",
];
const REQUIRED: i64 = 2;
const READ_ONLY: i64 = 1;
const MULTILINE: i64 = 1 << 12;
const RADIO: i64 = 1 << 15;
const PUSHBUTTON: i64 = 1 << 16;
const COMBO: i64 = 1 << 17;
const EDITABLE: i64 = 1 << 18;
const MULTI: i64 = 1 << 21;

pub(crate) fn names() -> &'static [&'static str] {
    NAMES
}

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let string = json!({"type":"string"});
    let strings = json!({"type":"array","items":string});
    let boolean = json!({"type":"boolean"});
    let move_fields = json!({"type":"string","enum":["earlier","later"]});
    vec![
        schema(
            "form_fields",
            "Display the fields and stored values in the document.",
            None,
            &["doc"],
            json!({"doc":id}),
        ),
        schema(
            "form_fill",
            "Set values on supported form fields.",
            None,
            &["doc", "values"],
            json!({"doc":id,"values":{"type":"object"}}),
        ),
        schema(
            "form_reset",
            "Restore saved defaults on selected form fields.",
            None,
            &["doc"],
            json!({"doc":id,"fields":strings}),
        ),
        schema(
            "form_add_field",
            "Add a form widget to a page.",
            None,
            &["doc", "page", "type", "rect"],
            json!({
                "doc":id,"page":id,"rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},
                "type":{"type":"string","enum":["text","date","checkbox","radio","combo","list","button","image","signature"]},
                "caption":string,"editable":boolean,"export":string,"group":string,"multi_select":boolean,"multiline":boolean,"name":string,"options":strings
            }),
        ),
        schema(
            "form_add_field_table",
            "Lay out a grid of form widgets.",
            Some("form.add.text_table"),
            &["doc", "page", "rect", "rows"],
            json!({
                "doc":id,"page":id,"rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},
                "rows":{"type":"integer","minimum":1,"maximum":100},
                "columns":{"type":"integer","minimum":1,"maximum":50},
                "first_row":{"type":"integer","minimum":0,"maximum":99999},
                "column_gap":{"type":"number","minimum":0},"row_gap":{"type":"number","minimum":0},
                "names":strings,"widths":{"type":"array","items":{"type":"number","exclusiveMinimum":0}},
                "source_field":string,"source_widget":id
            }),
        ),
        schema(
            "form_set_props",
            "Change supported field and widget properties.",
            None,
            &["doc"],
            json!({
                "doc":id,"field":string,"fields":{"type":"array","items":string,"minItems":1,"maxItems":1000,"uniqueItems":true},
                "widget":id,"name":string,"tooltip":string,"default":string,"options":strings,
                "required":boolean,"read_only":boolean,"locked":boolean,"multiline":boolean,
                "max_length":{"type":"integer","minimum":0},
                "rotation":{"type":"integer","enum":[0,90,180,270]},
                "rect":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}},
                "align":{"type":"string","enum":["left","center","right"]},
                "font_size":{"type":"number","minimum":0},"appearance":{"type":"object"},
                "caption":string,"export_value":string,
                "check_style":{"type":"string","enum":["check","circle","cross","diamond","square","star"]},
                "flags":{"type":"object","additionalProperties":{"type":"boolean"}},
                "format":{},"validate":{},"calculate":{}
            }),
        ),
        schema(
            "form_delete_field",
            "Remove a form field or its supported widget.",
            None,
            &["doc", "field"],
            json!({"doc":id,"field":string,"widget":id}),
        ),
        schema(
            "form_copy_field",
            "Copy a supported field into another position.",
            None,
            &["doc", "field", "page"],
            json!({
                "doc":id,"field":string,"page":id,"dx":{"type":"number"},"dy":{"type":"number"}
            }),
        ),
        schema(
            "form_tab_order",
            "Read or change the page form navigation order.",
            None,
            &["doc"],
            json!({
                "doc":id,"field":string,"move":move_fields,"order":{"type":"string","enum":["row","column","structure","annotations"]},
                "pages":{"type":"array","minItems":1,"items":id}
            }),
        ),
        schema(
            "form_calculation_order",
            "Read or change the PDF calculation order without running scripts.",
            Some("form.calculation_order"),
            &["doc"],
            json!({
                "doc":id,"field":string,"fix":boolean,"move":move_fields,"order":strings
            }),
        ),
    ]
}

fn schema(
    name: &str,
    description: &str,
    command: Option<&str>,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"command":command,"read_only":name=="form_fields",
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(rename = "doc")]
    _doc: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    #[serde(rename = "type")]
    kind: String,
    rect: [f32; 4],
    name: Option<String>,
    options: Option<Vec<String>>,
    multiline: Option<bool>,
    editable: Option<bool>,
    multi_select: Option<bool>,
    caption: Option<String>,
    export: Option<String>,
    group: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fill {
    #[serde(rename = "doc")]
    _doc: usize,
    values: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    rect: [f32; 4],
    rows: u32,
    columns: Option<u32>,
    first_row: Option<u32>,
    row_gap: Option<f32>,
    column_gap: Option<f32>,
    names: Option<Vec<String>>,
    widths: Option<Vec<f32>>,
    source_field: Option<String>,
    source_widget: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Properties {
    #[serde(rename = "doc")]
    _doc: usize,
    field: Option<String>,
    fields: Option<Vec<String>>,
    name: Option<String>,
    tooltip: Option<String>,
    #[serde(rename = "default")]
    default_value: Option<String>,
    required: Option<bool>,
    read_only: Option<bool>,
    locked: Option<bool>,
    multiline: Option<bool>,
    max_length: Option<i64>,
    options: Option<Vec<String>>,
    widget: Option<usize>,
    rect: Option<[f32; 4]>,
    align: Option<String>,
    font_size: Option<f32>,
    rotation: Option<i64>,
    flags: Option<BTreeMap<String, bool>>,
    appearance: Option<Value>,
    caption: Option<String>,
    check_style: Option<String>,
    export_value: Option<String>,
    format: Option<Value>,
    validate: Option<Value>,
    calculate: Option<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reset {
    #[serde(rename = "doc")]
    _doc: usize,
    fields: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    #[serde(rename = "doc")]
    _doc: usize,
    field: String,
    widget: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyField {
    #[serde(rename = "doc")]
    _doc: usize,
    field: String,
    page: u32,
    dx: Option<f32>,
    dy: Option<f32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    #[serde(rename = "doc")]
    _doc: usize,
    field: Option<String>,
    #[serde(rename = "move")]
    direction: Option<String>,
    order: Option<String>,
    pages: Option<Vec<u32>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Calculation {
    #[serde(rename = "doc")]
    _doc: usize,
    field: Option<String>,
    #[serde(rename = "move")]
    direction: Option<String>,
    order: Option<Vec<String>>,
    fix: Option<bool>,
}

pub(crate) struct Change {
    label: String,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
    max_id: u32,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, before, after) in &self.objects {
            if let Some(value) = if forward { after } else { before } {
                pdf.objects.insert(*id, value.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        pdf.max_id = pdf.max_id.max(self.max_id);
        Ok(())
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(explain)
}

pub(crate) fn read_tool(name: &str, pdf: &Document, args: &Value) -> Result<Option<Value>, String> {
    match name {
        "form_fields" => {
            let _: Query = decode(args.clone())?;
            let fields = list(pdf)?;
            Ok(Some(json!({"count":fields.len(),"fields":fields})))
        }
        "form_tab_order" => {
            let q: Tab = decode(args.clone())?;
            if q.field.is_none() && q.direction.is_none() && q.order.is_none() {
                tab_report(pdf, q.pages.as_deref()).map(Some)
            } else {
                Ok(None)
            }
        }
        "form_calculation_order" => {
            let q: Calculation = decode(args.clone())?;
            if q.field.is_none()
                && q.direction.is_none()
                && q.order.is_none()
                && !q.fix.unwrap_or(false)
            {
                calculation_report(pdf).map(Some)
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    if form(pdf)?.is_some_and(|(_, dictionary)| dictionary.has(b"XFA"))
        && !matches!(name, "form_fill" | "form_reset")
    {
        return Err("XFA fields are outside the standalone AcroForm implementation".into());
    }
    let mut working = pdf.clone();
    let mut fill_label = None;
    let (label, extra) = match name {
        "form_add_field" => (
            "Add field",
            json!({"field":add(&mut working,decode(args)?)?}),
        ),
        "form_add_field_table" => {
            let args: Table = decode(args)?;
            let label = if args.source_field.is_some() {
                "Copy field into grid"
            } else {
                "Add text field table"
            };
            (label, json!({"fields":add_table(&mut working,args)?}))
        }
        "form_set_props" => (
            "Change field properties",
            set_properties(&mut working, decode(args)?)?,
        ),
        "form_fill" => {
            let args: Fill = decode(args)?;
            if args.values.len() == 1 {
                fill_label = args
                    .values
                    .keys()
                    .next()
                    .map(|name| format!("Fill in {name}"));
            }
            ("Fill in form", json!({"filled":fill(&mut working,args)?}))
        }
        "form_reset" => {
            reset(&mut working, decode(args)?)?;
            ("Clear form", json!({}))
        }
        "form_delete_field" => {
            delete(&mut working, decode(args)?)?;
            ("Delete field", json!({}))
        }
        "form_copy_field" => (
            "Paste field",
            json!({"field":copy(&mut working,decode(args)?)?}),
        ),
        "form_tab_order" => {
            let args: Tab = decode(args)?;
            tab_set(&mut working, &args)?;
            (
                "Set tab order",
                tab_report(&working, args.pages.as_deref())?,
            )
        }
        "form_calculation_order" => {
            calculation_set(&mut working, decode(args)?)?;
            ("Set calculation order", calculation_report(&working)?)
        }
        _ => return Err(format!("unknown form editing tool {name:?}")),
    };
    if matches!(name, "form_fill" | "form_reset") {
        xfa::synchronize(&mut working, pdf)?;
    }
    let ids = pdf
        .objects
        .keys()
        .chain(working.objects.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let objects = ids
        .into_iter()
        .filter_map(|id| {
            let before = pdf.objects.get(&id);
            let after = working.objects.get(&id);
            (before != after).then(|| (id, before.cloned(), after.cloned()))
        })
        .collect();
    let change = Change {
        label: fill_label.unwrap_or_else(|| label.into()),
        objects,
        max_id: working.max_id,
    };
    change.apply(pdf, true)?;
    Ok((extra, change))
}

struct Field {
    id: ObjectId,
    name: String,
    kind: &'static str,
    flags: i64,
    widgets: Vec<Widget>,
}
struct Widget {
    id: ObjectId,
    page: u32,
    page_id: ObjectId,
    rect: [f32; 4],
}

fn form(pdf: &Document) -> Result<Option<(Option<ObjectId>, &Dictionary)>, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let Ok(value) = catalog.get(b"AcroForm") else {
        return Ok(None);
    };
    let (id, value) = pdf.dereference(value).map_err(explain)?;
    let dictionary = value.as_dict().map_err(explain)?;
    Ok(Some((id, dictionary)))
}

fn save_form(
    pdf: &mut Document,
    form_id: Option<ObjectId>,
    form: Dictionary,
) -> Result<(), String> {
    if let Some(id) = form_id {
        pdf.objects.insert(id, Object::Dictionary(form));
    } else {
        let id = pdf.add_object(form);
        pdf.catalog_mut().map_err(explain)?.set("AcroForm", id);
    }
    Ok(())
}

fn deref<'a>(pdf: &'a Document, value: &'a Object) -> Option<&'a Object> {
    pdf.dereference(value).ok().map(|(_, v)| v)
}
fn inherited<'a>(pdf: &'a Document, mut id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    for _ in 0..64 {
        let d = pdf.get_dictionary(id).ok()?;
        if let Ok(v) = d.get(key) {
            return deref(pdf, v);
        }
        id = d.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

fn field_type(ft: &[u8], flags: i64) -> Result<&'static str, String> {
    match ft {
        b"Tx" => Ok("text"),
        b"Btn" if flags & PUSHBUTTON != 0 => Ok("button"),
        b"Btn" if flags & RADIO != 0 => Ok("radio"),
        b"Btn" => Ok("checkbox"),
        b"Ch" if flags & COMBO != 0 => Ok("combo"),
        b"Ch" => Ok("list"),
        b"Sig" => Ok("signature"),
        _ => Err("unsupported AcroForm field type".into()),
    }
}

fn root_fields(pdf: &Document, form: &Dictionary) -> Result<Vec<ObjectId>, String> {
    let Ok(raw) = form.get(b"Fields") else {
        return Ok(Vec::new());
    };
    let objects = deref(pdf, raw)
        .ok_or("invalid form Fields reference")?
        .as_array()
        .map_err(explain)?;
    if objects.len() > MAX_FIELDS {
        return Err("too many AcroForm fields".into());
    }
    objects
        .iter()
        .map(|v| v.as_reference().map_err(explain))
        .collect()
}

fn inventory(pdf: &Document) -> Result<Vec<Field>, String> {
    let Some((_, form)) = form(pdf)? else {
        return Ok(Vec::new());
    };
    let mut widget_pages = BTreeMap::new();
    for (page, id) in pdf.get_pages() {
        for annotation in page_annots(pdf, id)? {
            if let Ok(key) = annotation.as_reference() {
                widget_pages.insert(key, (page, id));
            }
        }
    }
    let mut pending: Vec<_> = root_fields(pdf, form)?
        .into_iter()
        .rev()
        .map(|id| (id, String::new(), 0usize))
        .collect();
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    while let Some((id, prefix, depth)) = pending.pop() {
        if depth > 64 || !seen.insert(id) || seen.len() > MAX_FIELDS {
            return Err("invalid or oversized AcroForm field tree".into());
        }
        let d = pdf.get_dictionary(id).map_err(explain)?;
        let partial = d
            .get(b"T")
            .ok()
            .and_then(|v| deref(pdf, v))
            .and_then(|v| decode_text_string(v).ok())
            .unwrap_or_default();
        let name = if prefix.is_empty() {
            partial
        } else if partial.is_empty() {
            prefix
        } else {
            format!("{prefix}.{partial}")
        };
        let children = d
            .get(b"Kids")
            .ok()
            .and_then(|v| deref(pdf, v))
            .map(Object::as_array)
            .transpose()
            .map_err(explain)?;
        let mut widget_ids = Vec::new();
        if is_widget(d) {
            widget_ids.push(id);
        }
        if let Some(children) = children {
            if pending.len() + children.len() > MAX_FIELDS {
                return Err("too many AcroForm field descendants".into());
            }
            for child in children.iter().rev() {
                let child = child.as_reference().map_err(explain)?;
                let data = pdf.get_dictionary(child).map_err(explain)?;
                if is_widget(data) && !data.has(b"T") && !data.has(b"Kids") {
                    widget_ids.push(child);
                } else {
                    pending.push((child, name.clone(), depth + 1));
                }
            }
            if widget_ids.len() > 1 {
                widget_ids.reverse();
            }
        }
        if widget_ids.is_empty() {
            if children.is_none() && inherited(pdf, id, b"FT").is_some() {
                return Err("AcroForm field has no accessible widget".into());
            }
            continue;
        }
        if name.is_empty() {
            return Err("AcroForm field has no name".into());
        }
        let flags = inherited(pdf, id, b"Ff")
            .and_then(|v| v.as_i64().ok())
            .unwrap_or_default();
        let ft = inherited(pdf, id, b"FT")
            .ok_or("missing AcroForm field type")?
            .as_name()
            .map_err(explain)?;
        let kind = field_type(ft, flags)?;
        let mut widgets = Vec::new();
        for widget in widget_ids {
            let &(page, page_id) = widget_pages
                .get(&widget)
                .ok_or("AcroForm widget is not on a page")?;
            let widget_dictionary = pdf.get_dictionary(widget).map_err(explain)?;
            let rect = widget_dictionary
                .get(b"Rect")
                .ok()
                .and_then(|v| deref(pdf, v))
                .and_then(rect)
                .ok_or("invalid widget rectangle")?;
            widgets.push(Widget {
                id: widget,
                page,
                page_id,
                rect: geometry(pdf, page_id)?.display(rect),
            });
        }
        result.push(Field {
            id,
            name,
            kind,
            flags,
            widgets,
        });
    }
    Ok(result)
}

fn is_widget(d: &Dictionary) -> bool {
    d.get(b"Subtype").ok().and_then(|v| v.as_name().ok()) == Some(b"Widget")
}
fn page_annots(pdf: &Document, id: ObjectId) -> Result<Vec<Object>, String> {
    let page = pdf.get_dictionary(id).map_err(explain)?;
    let Ok(value) = page.get(b"Annots") else {
        return Ok(Vec::new());
    };
    let object = deref(pdf, value).ok_or("invalid annotations reference")?;
    if matches!(object, Object::Null) {
        return Ok(Vec::new());
    }
    object.as_array().cloned().map_err(explain)
}
fn page_id(pdf: &Document, page: u32) -> Result<ObjectId, String> {
    pdf.get_pages()
        .get(&page)
        .copied()
        .ok_or_else(|| format!("page {page} does not exist"))
}

struct Geometry {
    crop: [f32; 4],
    rotation: i64,
    unit: f32,
}
impl Geometry {
    fn display(&self, [a, b, c, d]: [f32; 4]) -> [f32; 4] {
        let [l, m, r, t] = self.crop;
        let point = |x, y| {
            let [x, y] = match self.rotation {
                90 => [y - m, x - l],
                180 => [r - x, y - m],
                270 => [t - y, r - x],
                _ => [x - l, t - y],
            };
            [x * self.unit, y * self.unit]
        };
        bounds(point(a, b), point(c, d))
    }
    fn user(&self, [a, b, c, d]: [f32; 4]) -> [f32; 4] {
        let [l, m, r, t] = self.crop;
        let point = |x, y| {
            let (x, y) = (x / self.unit, y / self.unit);
            match self.rotation {
                90 => [l + y, m + x],
                180 => [r - x, m + y],
                270 => [r - y, t - x],
                _ => [l + x, t - y],
            }
        };
        bounds(point(a, b), point(c, d))
    }
}
fn geometry(pdf: &Document, id: ObjectId) -> Result<Geometry, String> {
    let inspect = Summary { document: pdf };
    let media = inspect
        .inherited(id, b"MediaBox")
        .and_then(rect)
        .ok_or("page lacks valid MediaBox")?;
    let [a, b, c, d] = inspect
        .inherited(id, b"CropBox")
        .and_then(rect)
        .unwrap_or(media);
    let crop = [
        a.max(media[0]),
        b.max(media[1]),
        c.min(media[2]),
        d.min(media[3]),
    ];
    let unit = inspect
        .inherited(id, b"UserUnit")
        .and_then(|v| v.as_float().ok())
        .unwrap_or(1.0);
    let rotation = inspect
        .inherited(id, b"Rotate")
        .and_then(|v| v.as_i64().ok())
        .unwrap_or_default()
        .rem_euclid(360);
    if !matches!(rotation, 0 | 90 | 180 | 270) || !(unit.is_finite() && unit > 0.0) {
        return Err("unsupported page coordinate transform".into());
    }
    Ok(Geometry {
        crop,
        rotation,
        unit,
    })
}
fn bounds([a, b]: [f32; 2], [c, d]: [f32; 2]) -> [f32; 4] {
    [a.min(c), b.min(d), a.max(c), b.max(d)]
}
fn rect(v: &Object) -> Option<[f32; 4]> {
    let [a, b, c, d] = v.as_array().ok()?.as_slice() else {
        return None;
    };
    Some(bounds(
        [a.as_float().ok()?, b.as_float().ok()?],
        [c.as_float().ok()?, d.as_float().ok()?],
    ))
}
fn rect_value(value: [f32; 4]) -> Result<Vec<Object>, String> {
    if value.iter().any(|x| !x.is_finite()) || value[0] >= value[2] || value[1] >= value[3] {
        return Err("invalid field rectangle".into());
    }
    Ok(value.into_iter().map(Object::from).collect())
}

fn string(v: &Object) -> Option<String> {
    decode_text_string(v).ok().or_else(|| {
        v.as_name()
            .ok()
            .map(|s| String::from_utf8_lossy(s).into_owned())
    })
}
fn options(pdf: &Document, field: &Field) -> Result<Vec<(String, String)>, String> {
    let Some(raw) = inherited(pdf, field.id, b"Opt") else {
        return Ok(Vec::new());
    };
    raw.as_array()
        .map_err(explain)?
        .iter()
        .map(|v| {
            let object = deref(pdf, v).ok_or("invalid option reference")?;
            if let Ok(a) = object.as_array() {
                let [value, label] = a.as_slice() else {
                    return Err("invalid form option".into());
                };
                Ok((
                    string(value).ok_or("invalid option value")?,
                    string(label).ok_or("invalid option label")?,
                ))
            } else {
                let value = string(object).ok_or("invalid form option")?;
                Ok((value.clone(), value))
            }
        })
        .collect()
}
fn export_values(pdf: &Document, field: &Field) -> Result<Vec<String>, String> {
    let mut exports = BTreeSet::new();
    for widget in &field.widgets {
        let d = pdf.get_dictionary(widget.id).map_err(explain)?;
        let normal = d
            .get(b"AP")
            .ok()
            .and_then(|v| deref(pdf, v))
            .and_then(|v| v.as_dict().ok())
            .and_then(|d| d.get(b"N").ok())
            .and_then(|v| deref(pdf, v))
            .and_then(|v| v.as_dict().ok());
        if let Some(normal) = normal {
            exports.extend(
                normal
                    .iter()
                    .filter(|(k, _)| k.as_slice() != b"Off")
                    .map(|(k, _)| String::from_utf8_lossy(k).into_owned()),
            );
        }
    }
    Ok(exports.into_iter().collect())
}
fn value(pdf: &Document, field: &Field) -> Value {
    let v = inherited(pdf, field.id, b"V");
    match field.kind {
        "checkbox" => json!(v.and_then(string).is_some_and(|v| v != "Off")),
        "list" if field.flags & MULTI != 0 => json!(
            v.and_then(|v| v.as_array().ok())
                .map(|a| a.iter().filter_map(string).collect::<Vec<_>>())
                .unwrap_or_default()
        ),
        _ => json!(v.and_then(string)),
    }
}
pub(crate) fn list(pdf: &Document) -> Result<Vec<Value>, String> {
    inventory(pdf)?.iter().map(|field|{
        let w=field.widgets.first().ok_or("field has no widget")?;
        let d=pdf.get_dictionary(w.id).map_err(explain)?;
        let rotation=d.get(b"MK").ok().and_then(|o|deref(pdf,o)).and_then(|o|o.as_dict().ok())
            .and_then(|d|d.get(b"R").ok()).and_then(|x|x.as_i64().ok()).unwrap_or_default();
        let mut result=json!({"field_id":((field.id.0 as u64)<<16)|field.id.1 as u64,"name":field.name,"type":field.kind,"value":value(pdf,field),
            "page":w.page,"rect":w.rect,"required":field.flags&REQUIRED!=0,"read_only":field.flags&READ_ONLY!=0,"rotation":rotation});
        if let Some(tooltip) = inherited(pdf, field.id, b"TU").and_then(string) {
            result["tooltip"] = json!(tooltip);
        }
        if let Some(limit) = inherited(pdf, field.id, b"MaxLen").and_then(|value| value.as_i64().ok()) {
            result["max_length"] = json!(limit);
        }
        match field.kind {
            "button"=>{
                let captions=field.widgets.iter().enumerate().map(|(i,w)|{
                    let caption=pdf.get_dictionary(w.id).ok().and_then(|d|d.get(b"MK").ok()).and_then(|o|deref(pdf,o)).and_then(|o|o.as_dict().ok()).and_then(|d|d.get(b"CA").ok()).and_then(string).unwrap_or_default();
                    json!({"widget":i+1,"caption":caption})
                }).collect::<Vec<_>>();
                result["caption"]=captions[0]["caption"].clone();
                result["captions"]=json!(captions);
            }
            "text"=>result["multiline"]=json!(field.flags&MULTILINE!=0),
            "checkbox"|"radio"=>{result["export_values"]=json!(export_values(pdf,field)?);result["check_style"]=json!("check");},
            "list"|"combo"=>{
                let options=options(pdf,field)?;
                let selected=match &result["value"] {
                    Value::Array(v)=>v.iter().filter_map(Value::as_str).collect::<Vec<_>>(),
                    v=>v.as_str().into_iter().collect(),
                };
                result["selected"]=json!(options.iter().enumerate().filter_map(|(i,(v,_))|selected.contains(&v.as_str()).then_some(i+1)).collect::<Vec<_>>());
                result["options"]=json!(options.into_iter().map(|(value,label)|json!({"value":value,"label":label})).collect::<Vec<_>>());
                result["editable"]=json!(field.flags&EDITABLE!=0); result["multi_select"]=json!(field.flags&MULTI!=0);
            }
            _=>{}
        }
        Ok(result)
    }).collect()
}
pub(crate) fn info_fields(pdf: &Document) -> Result<Vec<Value>, String> {
    inventory(pdf)?.iter().map(|field|{
        let kind=match field.kind{"text"=>"Text","checkbox"=>"CheckBox","radio"=>"RadioButton","combo"=>"Combo","list"=>"List","button"=>"PushButton",_=>"Signature"};
        Ok(json!({"has_actions":inherited(pdf,field.id,b"AA").is_some()||inherited(pdf,field.id,b"A").is_some(),
            "kind":kind,"name":field.name,"page":field.widgets.first().map(|w|w.page),"tooltip":inherited(pdf,field.id,b"TU").and_then(string),
            "value":inherited(pdf,field.id,b"V").and_then(string)}))
    }).collect()
}

fn add(pdf: &mut Document, args: Add) -> Result<String, String> {
    create_field(pdf, args, false).map(|(name, _)| name)
}

fn create_field(
    pdf: &mut Document,
    args: Add,
    reserved_name: bool,
) -> Result<(String, ObjectId), String> {
    let page = page_id(pdf, args.page)?;
    let area = geometry(pdf, page)?.user(args.rect);
    let _ = rect_value(args.rect)?;
    let _ = rect_value(area)?;
    let (kind, base, base_flags) = match args.kind.as_str() {
        "text" => (
            "Tx",
            "Text",
            if args.multiline.unwrap_or(false) {
                MULTILINE
            } else {
                0
            },
        ),
        "checkbox" => ("Btn", "Check Box", 0),
        "button" => ("Btn", "Button", PUSHBUTTON),
        "combo" => (
            "Ch",
            "Dropdown",
            COMBO
                | if args.editable.unwrap_or(false) {
                    EDITABLE
                } else {
                    0
                },
        ),
        "list" => (
            "Ch",
            "List Box",
            if args.multi_select.unwrap_or(false) {
                MULTI
            } else {
                0
            },
        ),
        "signature" => ("Sig", "Signature", 0),
        _ => {
            return Err(
                "only text, button, checkbox, combo, list and signature fields are supported"
                    .into(),
            );
        }
    };
    if (args.caption.is_some() && args.kind != "button")
        || args.group.is_some()
        || args.export.is_some() && args.kind != "checkbox"
    {
        return Err("unsupported field creation option".into());
    }
    let all = if reserved_name {
        Vec::new()
    } else {
        inventory(pdf)?
    };
    let used = all.iter().map(|f| f.name.as_str()).collect::<BTreeSet<_>>();
    let name = match args.name {
        Some(name) if !name.is_empty() && name.len() <= 1024 => {
            if used.contains(name.as_str()) {
                return Err(format!("field name {name:?} is already in use"));
            }
            name
        }
        Some(_) => return Err("invalid field name".into()),
        None => unique(&used, base),
    };
    let (form_id, mut acro) =
        form(pdf)?.map_or((None, Dictionary::new()), |(id, f)| (id, f.clone()));
    let mut roots = root_fields(pdf, &acro)?;
    if roots.len() >= MAX_FIELDS {
        return Err("too many fields".into());
    }
    let opts = args.options.unwrap_or_default();
    let mut d = dictionary! {"Type"=>"Annot","Subtype"=>"Widget","FT"=>kind,"T"=>text_string(&name),
    "P"=>page,"F"=>4,"Ff"=>base_flags,"Rect"=>rect_value(area)?};
    if kind == "Ch" {
        d.set(
            "Opt",
            opts.iter().map(|s| text_string(s)).collect::<Vec<_>>(),
        );
    }
    if base_flags & PUSHBUTTON != 0 {
        let caption = args.caption.as_deref().unwrap_or_default();
        d.set("MK", dictionary! {"CA"=>text_string(caption)});
        let font = attach_font(pdf, &mut acro)?;
        d.set("AP", text_appearance(pdf, area, font, caption, false)?);
    } else if kind == "Btn" {
        d.set("V", "Off");
        d.set("AS", "Off");
        d.set("AP", make_checkbox(pdf, area)?);
    }
    if matches!(kind, "Tx" | "Ch") {
        d.set(
            "DA",
            Object::String(b"/SkafFormFont 12 Tf 0 g".to_vec(), StringFormat::Literal),
        );
        let font = attach_font(pdf, &mut acro)?;
        d.set(
            "AP",
            text_appearance(pdf, area, font, "", base_flags & MULTILINE != 0)?,
        );
    }
    let id = pdf.add_object(d);
    roots.push(id);
    acro.set(
        "Fields",
        roots
            .iter()
            .map(|id| Object::Reference(*id))
            .collect::<Vec<_>>(),
    );
    save_form(pdf, form_id, acro)?;
    let mut annots = page_annots(pdf, page)?;
    annots.push(Object::Reference(id));
    pdf.get_dictionary_mut(page)
        .map_err(explain)?
        .set("Annots", annots);
    Ok((name, id))
}

fn unique(used: &BTreeSet<&str>, base: &str) -> String {
    (1..=MAX_FIELDS + 1)
        .map(|n| format!("{base}{n}"))
        .find(|n| !used.contains(n.as_str()))
        .unwrap_or_else(|| format!("{base}{}", MAX_FIELDS + 2))
}
fn attach_font(pdf: &mut Document, acro: &mut Dictionary) -> Result<ObjectId, String> {
    let mut dr = acro
        .get(b"DR")
        .ok()
        .and_then(|v| deref(pdf, v))
        .and_then(|v| v.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    let mut fonts = dr
        .get(b"Font")
        .ok()
        .and_then(|v| deref(pdf, v))
        .and_then(|v| v.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    let font = match fonts.get(b"SkafFormFont").and_then(Object::as_reference) {
        Ok(id) => id,
        Err(_) => {
            let id=pdf.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
            fonts.set("SkafFormFont", id);
            dr.set("Font", fonts);
            acro.set("DR", dr);
            id
        }
    };
    Ok(font)
}
fn appearance(
    pdf: &mut Document,
    [a, b, c, d]: [f32; 4],
    resources: Dictionary,
    ops: Vec<Operation>,
) -> Result<ObjectId, String> {
    let encoded = Content { operations: ops }.encode().map_err(explain)?;
    Ok(pdf.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form","FormType"=>1,"Resources"=>resources,
        "BBox"=>vec![0.into(),0.into(),(c-a).into(),(d-b).into()]},
        encoded,
    )))
}
fn make_checkbox(pdf: &mut Document, area: [f32; 4]) -> Result<Dictionary, String> {
    let [a, b, c, d] = area;
    let (w, h) = (c - a, d - b);
    let off = appearance(
        pdf,
        area,
        Dictionary::new(),
        vec![
            Operation::new("G", vec![0.into()]),
            Operation::new("w", vec![1.into()]),
            Operation::new(
                "re",
                vec![
                    0.5.into(),
                    0.5.into(),
                    (w - 1.0).max(0.0).into(),
                    (h - 1.0).max(0.0).into(),
                ],
            ),
            Operation::new("S", vec![]),
        ],
    )?;
    let on = appearance(
        pdf,
        area,
        Dictionary::new(),
        vec![
            Operation::new("G", vec![0.into()]),
            Operation::new("w", vec![1.0.into()]),
            Operation::new(
                "re",
                vec![
                    0.5.into(),
                    0.5.into(),
                    (w - 1.0).max(0.0).into(),
                    (h - 1.0).max(0.0).into(),
                ],
            ),
            Operation::new("S", vec![]),
            Operation::new("m", vec![(w * 0.22).into(), (h * 0.45).into()]),
            Operation::new("l", vec![(w * 0.42).into(), (h * 0.25).into()]),
            Operation::new("l", vec![(w * 0.78).into(), (h * 0.75).into()]),
            Operation::new("S", vec![]),
        ],
    )?;
    Ok(dictionary! {"N"=>dictionary!{"Off"=>off,"Yes"=>on}})
}
fn text_appearance(
    pdf: &mut Document,
    area: [f32; 4],
    font: ObjectId,
    text: &str,
    multiline: bool,
) -> Result<Dictionary, String> {
    if !text
        .bytes()
        .all(|b| b.is_ascii() && (b >= 32 || multiline && b == b'\n'))
    {
        return Err("the standalone form appearance supports printable ASCII text".into());
    }
    let [a, b, c, d] = area;
    let (w, h) = (c - a, d - b);
    let font_size = (h - 4.0).clamp(1.0, 12.0);
    let mut ops = vec![
        Operation::new("q", vec![]),
        Operation::new("re", vec![0.into(), 0.into(), w.into(), h.into()]),
        Operation::new("W", vec![]),
        Operation::new("n", vec![]),
        Operation::new("BT", vec![]),
        Operation::new(
            "Tf",
            vec![Object::Name(b"SkafFormFont".to_vec()), font_size.into()],
        ),
        Operation::new("g", vec![0.into()]),
    ];
    for (row, line) in text.lines().enumerate() {
        let y = h - font_size - 2.0 - row as f32 * (font_size + 2.0);
        if y < -font_size {
            break;
        }
        ops.push(Operation::new(
            "Tm",
            vec![1.into(), 0.into(), 0.into(), 1.into(), 2.into(), y.into()],
        ));
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(
                line.as_bytes().to_vec(),
                StringFormat::Literal,
            )],
        ));
    }
    ops.extend([Operation::new("ET", vec![]), Operation::new("Q", vec![])]);
    let stream = appearance(
        pdf,
        area,
        dictionary! {"Font"=>dictionary!{"SkafFormFont"=>font}},
        ops,
    )?;
    Ok(dictionary! {"N"=>stream})
}

fn explain(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn lookup<'a>(fields: &'a [Field], name: &str) -> Result<&'a Field, String> {
    let mut matches = fields.iter().filter(|field| field.name == name);
    let first = matches
        .next()
        .ok_or_else(|| format!("unknown field {name:?}. Use form_fields to list names"))?;
    if matches.next().is_some() {
        return Err(format!("field name {name:?} is ambiguous"));
    }
    Ok(first)
}

fn fill(pdf: &mut Document, args: Fill) -> Result<usize, String> {
    let fields = inventory(pdf)?;
    for (name, requested) in &args.values {
        let field = lookup(&fields, name)?;
        if field.flags & READ_ONLY != 0 {
            return Err(format!("field {name:?} is read only"));
        }
        set_value(pdf, field, requested.clone())?;
    }
    Ok(args.values.len())
}

fn reset(pdf: &mut Document, args: Reset) -> Result<(), String> {
    let fields = inventory(pdf)?;
    let selected = if let Some(names) = args.fields {
        names
            .iter()
            .map(|name| lookup(&fields, name))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        fields.iter().collect()
    };
    for field in selected {
        if !matches!(field.kind, "signature" | "button") {
            let default = inherited(pdf, field.id, b"DV").map_or(Value::Null, |object| {
                if let Ok(items) = object.as_array() {
                    json!(items.iter().filter_map(string).collect::<Vec<_>>())
                } else {
                    json!(string(object))
                }
            });
            set_value(pdf, field, default)?;
        }
    }
    Ok(())
}

fn set_value(pdf: &mut Document, field: &Field, input: Value) -> Result<(), String> {
    if inherited(pdf, field.id, b"AA").is_some() || inherited(pdf, field.id, b"A").is_some() {
        return Err(format!("field {:?} has actions", field.name));
    }
    if matches!(field.kind, "checkbox" | "radio") {
        return set_button_value(pdf, field, input);
    }
    let (stored, appearance, indices) = match field.kind {
        "text" => match input {
            Value::Null => (None, String::new(), None),
            Value::String(text) => {
                let too_long = inherited(pdf, field.id, b"MaxLen")
                    .and_then(|v| v.as_i64().ok())
                    .filter(|n| *n > 0)
                    .is_some_and(|limit| text.chars().count() as i64 > limit);
                if too_long {
                    return Err(format!(
                        "value exceeds the length limit for {:?}",
                        field.name
                    ));
                }
                (Some(text_string(&text)), text, None)
            }
            _ => return Err(format!("field {:?} requires a text value", field.name)),
        },
        "list" | "combo" => choice_value(pdf, field, input)?,
        _ => return Err(format!("unsupported value for field {:?}", field.name)),
    };
    let (form_id, mut acro) = form(pdf)?
        .map(|(id, d)| (id, d.clone()))
        .ok_or("missing AcroForm")?;
    let font = attach_font(pdf, &mut acro)?;
    for widget in &field.widgets {
        let dictionary = pdf.get_dictionary(widget.id).map_err(explain)?;
        if dictionary.has(b"A") || dictionary.has(b"AA") {
            return Err(format!("field {:?} has widget actions", field.name));
        }
        if dictionary.has(b"AP") && !has_standalone_appearance(pdf, dictionary) {
            return Err(format!("field {:?} has a custom appearance", field.name));
        }
        let area = dictionary
            .get(b"Rect")
            .ok()
            .and_then(|v| deref(pdf, v))
            .and_then(rect)
            .ok_or("widget has no usable rectangle")?;
        let ap = text_appearance(
            pdf,
            area,
            font,
            &appearance,
            field.flags & MULTILINE != 0 || field.kind == "list",
        )?;
        pdf.get_dictionary_mut(widget.id)
            .map_err(explain)?
            .set("AP", ap);
    }
    let dictionary = pdf.get_dictionary_mut(field.id).map_err(explain)?;
    if !dictionary.has(b"DA") {
        dictionary.set(
            "DA",
            Object::String(b"/SkafFormFont 12 Tf 0 g".to_vec(), StringFormat::Literal),
        );
    }
    set_or_remove(dictionary, "V", stored);
    set_or_remove(dictionary, "I", indices);
    save_form(pdf, form_id, acro)
}

fn has_standalone_appearance(pdf: &Document, widget: &Dictionary) -> bool {
    let Some(appearance) =
        dictionary_value(pdf, widget, b"AP").and_then(|object| object.as_dict().ok())
    else {
        return false;
    };
    let Some(stream) =
        dictionary_value(pdf, appearance, b"N").and_then(|object| object.as_stream().ok())
    else {
        return false;
    };
    dictionary_value(pdf, &stream.dict, b"Resources")
        .and_then(|resources| resources.as_dict().ok())
        .and_then(|resources| dictionary_value(pdf, resources, b"Font"))
        .and_then(|fonts| fonts.as_dict().ok())
        .is_some_and(|fonts| fonts.has(b"SkafFormFont"))
}

fn dictionary_value<'a>(
    pdf: &'a Document,
    dictionary: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    deref(pdf, dictionary.get(key).ok()?)
}

fn set_or_remove(dictionary: &mut Dictionary, key: &str, value: Option<Object>) {
    if let Some(value) = value {
        dictionary.set(key, value);
    } else {
        dictionary.remove(key.as_bytes());
    }
}

fn choice_value(
    pdf: &Document,
    field: &Field,
    value: Value,
) -> Result<(Option<Object>, String, Option<Object>), String> {
    let options = options(pdf, field)?;
    let multiple = field.kind == "list" && field.flags & MULTI != 0;
    let values = match value {
        Value::Null => Vec::new(),
        Value::String(value) => vec![value],
        Value::Array(items) if multiple => items
            .into_iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or("list selections must be text")
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err("invalid choice value".into()),
    };
    let mut selected = BTreeSet::new();
    let mut labels = Vec::new();
    let mut stored = Vec::new();
    for requested in values {
        if let Some((index, (value, label))) = options
            .iter()
            .enumerate()
            .find(|(_, (value, label))| *value == requested || *label == requested)
        {
            if selected.insert(index) {
                labels.push(label.clone());
                stored.push(text_string(value));
            }
        } else if field.kind == "combo" && field.flags & EDITABLE != 0 {
            stored.push(text_string(&requested));
            labels.push(requested);
        } else {
            return Err(format!(
                "field {:?} has no option {requested:?}",
                field.name
            ));
        }
    }
    let indices = (field.kind == "list" && !selected.is_empty()).then(|| {
        Object::Array(
            selected
                .iter()
                .map(|i| Object::Integer(*i as i64))
                .collect(),
        )
    });
    let stored = if stored.is_empty() {
        None
    } else if multiple {
        Some(Object::Array(stored))
    } else {
        stored.into_iter().next()
    };
    Ok((stored, labels.join("\n"), indices))
}

fn normal_states(pdf: &Document, id: ObjectId) -> Option<&Dictionary> {
    let widget = pdf.get_dictionary(id).ok()?;
    let appearance = deref(pdf, widget.get(b"AP").ok()?)?.as_dict().ok()?;
    deref(pdf, appearance.get(b"N").ok()?)?.as_dict().ok()
}

fn set_button_value(pdf: &mut Document, field: &Field, value: Value) -> Result<(), String> {
    let exports = export_values(pdf, field)?;
    let selected = match value {
        Value::Null | Value::Bool(false) => "Off".to_owned(),
        Value::Bool(true) if field.kind == "checkbox" => exports
            .first()
            .cloned()
            .ok_or("checkbox has no on-state appearance")?,
        Value::String(value) if value == "Off" || exports.contains(&value) => value,
        _ => return Err(format!("invalid selection for field {:?}", field.name)),
    };
    for widget in &field.widgets {
        let dictionary = pdf.get_dictionary(widget.id).map_err(explain)?;
        if dictionary.has(b"A") || dictionary.has(b"AA") {
            return Err(format!("field {:?} has widget actions", field.name));
        }
        let states = normal_states(pdf, widget.id).ok_or("button has no state appearances")?;
        let state = if states.has(selected.as_bytes()) {
            &selected
        } else {
            "Off"
        };
        if !states.has(state.as_bytes()) {
            return Err("button has no off-state appearance".into());
        }
        pdf.get_dictionary_mut(widget.id)
            .map_err(explain)?
            .set("AS", state);
    }
    pdf.get_dictionary_mut(field.id)
        .map_err(explain)?
        .set("V", selected);
    Ok(())
}

fn delete(pdf: &mut Document, args: Delete) -> Result<(), String> {
    let fields = inventory(pdf)?;
    let field = lookup(&fields, &args.field)?;
    let (form_id, mut acro) = form(pdf)?
        .map(|(id, d)| (id, d.clone()))
        .ok_or("missing AcroForm")?;
    let mut roots = root_fields(pdf, &acro)?;
    let selected = if let Some(index) = args.widget {
        let widget = index
            .checked_sub(1)
            .and_then(|index| field.widgets.get(index))
            .ok_or("widget index is out of range")?;
        std::slice::from_ref(widget)
    } else {
        field.widgets.as_slice()
    };

    if selected.len() < field.widgets.len() {
        let widget = &selected[0];
        if widget.id == field.id {
            return Err("cannot remove the merged widget and retain its child widgets".into());
        }
        unlink_child(pdf, field.id, widget.id)?;
    } else {
        let mut removed = BTreeSet::from([field.id]);
        let mut id = field.id;
        while !roots.contains(&id) {
            let parent = pdf
                .get_dictionary(id)
                .and_then(|node| node.get(b"Parent"))
                .and_then(Object::as_reference)
                .map_err(explain)?;
            if removed.contains(&parent) {
                return Err("cycle in AcroForm parents".into());
            }
            if !unlink_child(pdf, parent, id)? {
                break;
            }
            removed.insert(parent);
            id = parent;
        }
        roots.retain(|id| !removed.contains(id));
        acro.set(
            "Fields",
            roots.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        );
        if let Some(order) = calc_order(pdf, &acro)? {
            acro.set(
                "CO",
                order
                    .into_iter()
                    .filter(|id| !removed.contains(id))
                    .map(Object::Reference)
                    .collect::<Vec<_>>(),
            );
        }
    }

    for widget in selected {
        let mut annots = page_annots(pdf, widget.page_id)?;
        annots.retain(|item| item.as_reference().ok() != Some(widget.id));
        pdf.get_dictionary_mut(widget.page_id)
            .map_err(explain)?
            .set("Annots", annots);
    }
    save_form(pdf, form_id, acro)
}

fn unlink_child(pdf: &mut Document, parent: ObjectId, child: ObjectId) -> Result<bool, String> {
    let parent_dict = pdf.get_dictionary(parent).map_err(explain)?;
    let mut kids = dictionary_value(pdf, parent_dict, b"Kids")
        .and_then(|kids| kids.as_array().ok())
        .ok_or("field parent has no accessible children")?
        .clone();
    let before = kids.len();
    kids.retain(|item| item.as_reference().ok() != Some(child));
    if kids.len() == before {
        return Err("field parent does not contain the selected child".into());
    }
    let empty = kids.is_empty();
    pdf.get_dictionary_mut(parent)
        .map_err(explain)?
        .set("Kids", kids);
    Ok(empty)
}

fn copy(pdf: &mut Document, args: CopyField) -> Result<String, String> {
    let fields = inventory(pdf)?;
    let source = lookup(&fields, &args.field)?;
    if inherited(pdf, source.id, b"A").is_some()
        || inherited(pdf, source.id, b"AA").is_some()
        || source.kind == "signature" && inherited(pdf, source.id, b"V").is_some()
    {
        return Err("copying signed or action-bearing fields is unsupported".into());
    }

    let (form_id, mut acro) = form(pdf)?
        .map(|(id, d)| (id, d.clone()))
        .ok_or("missing AcroForm")?;
    let mut roots = root_fields(pdf, &acro)?;
    let page = page_id(pdf, args.page)?;
    let used = fields
        .iter()
        .map(|f| f.name.as_str())
        .collect::<BTreeSet<_>>();
    let partial_name = pdf
        .get_dictionary(source.id)
        .map_err(explain)?
        .get(b"T")
        .ok()
        .and_then(|name| deref(pdf, name))
        .and_then(string)
        .unwrap_or_else(|| source.name.clone());
    let name = unique(&used, &partial_name);
    let mut clone = dictionary! {"T"=>text_string(&name)};
    for key in [
        "FT", "Ff", "TU", "DA", "Q", "MaxLen", "Opt", "TI", "V", "DV", "I", "DS", "RV",
    ] {
        if let Some(value) = inherited(pdf, source.id, key.as_bytes()) {
            clone.set(key, value.clone());
        }
    }
    let target_geometry = geometry(pdf, page)?;
    let dx = args.dx.unwrap_or_default();
    let dy = args.dy.unwrap_or_default();
    let mut annots = page_annots(pdf, page)?;
    let mut widgets = Vec::new();
    for widget in &source.widgets {
        let source_dict = pdf.get_dictionary(widget.id).map_err(explain)?;
        if source_dict.has(b"A") || source_dict.has(b"AA") {
            return Err("copying action-bearing widgets is unsupported".into());
        }
        let [left, top, right, bottom] = widget.rect;
        let area = target_geometry.user([left + dx, top + dy, right + dx, bottom + dy]);
        let mut copy =
            dictionary! {"Type"=>"Annot","Subtype"=>"Widget","P"=>page,"Rect"=>rect_value(area)?};
        for key in ["F", "AP", "AS", "MK", "BS", "Border", "C", "H"] {
            if let Ok(value) = source_dict.get(key.as_bytes()) {
                copy.set(key, value.clone());
            }
        }
        widgets.push(copy);
    }
    let id = if let [widget] = widgets.as_slice() {
        clone.extend(widget);
        let id = pdf.add_object(clone);
        annots.push(Object::Reference(id));
        id
    } else {
        let id = pdf.new_object_id();
        let mut kids = Vec::new();
        for mut widget in widgets {
            widget.set("Parent", id);
            let widget_ref = Object::Reference(pdf.add_object(widget));
            kids.push(widget_ref.clone());
            annots.push(widget_ref);
        }
        clone.set("Kids", kids);
        pdf.set_object(id, clone);
        id
    };
    roots.push(id);
    acro.set(
        "Fields",
        roots.into_iter().map(Object::Reference).collect::<Vec<_>>(),
    );
    save_form(pdf, form_id, acro)?;
    pdf.get_dictionary_mut(page)
        .map_err(explain)?
        .set("Annots", annots);
    Ok(name)
}

fn tab_pages(pdf: &Document, pages: Option<&[u32]>) -> Result<Vec<(u32, ObjectId)>, String> {
    if let Some(pages) = pages {
        if pages.is_empty() {
            return Err("pages cannot be empty".into());
        }
        pages
            .iter()
            .map(|&page| Ok((page, page_id(pdf, page)?)))
            .collect()
    } else {
        Ok(pdf.get_pages().into_iter().collect())
    }
}

fn tab_mode(d: &Dictionary) -> &'static str {
    match d.get(b"Tabs").and_then(Object::as_name).unwrap_or_default() {
        b"R" => "row",
        b"C" => "column",
        b"S" => "structure",
        _ => "annotations",
    }
}

fn tab_report(pdf: &Document, pages: Option<&[u32]>) -> Result<Value, String> {
    let fields = inventory(pdf)?;
    let widgets = fields
        .iter()
        .flat_map(|field| {
            field
                .widgets
                .iter()
                .map(move |widget| (widget.id, (field, widget)))
        })
        .collect::<BTreeMap<_, _>>();
    let mut names = Vec::new();
    let mut modes = Vec::new();
    for (_, id) in tab_pages(pdf, pages)? {
        let mode = tab_mode(pdf.get_dictionary(id).map_err(explain)?);
        modes.push(mode);
        if mode == "structure" {
            return Err("structure-based field order is unsupported".into());
        }
        let mut visible = page_annots(pdf, id)?
            .iter()
            .filter_map(|annot| widgets.get(&annot.as_reference().ok()?).copied())
            .collect::<Vec<_>>();
        if matches!(mode, "row" | "column") {
            let (first, second) = if mode == "row" { (1, 0) } else { (0, 1) };
            visible.sort_by(|(a, wa), (b, wb)| {
                wa.rect[first]
                    .total_cmp(&wb.rect[first])
                    .then_with(|| wa.rect[second].total_cmp(&wb.rect[second]))
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
        names.extend(visible.iter().map(|(field, _)| field.name.clone()));
    }
    Ok(json!({"page_tabs":modes,"tab_order":names}))
}

fn tab_set(pdf: &mut Document, args: &Tab) -> Result<(), String> {
    if let Some(order) = &args.order {
        if args.field.is_some() || args.direction.is_some() {
            return Err("page order cannot be combined with a field move".into());
        }
        let mode = match order.as_str() {
            "row" => "R",
            "column" => "C",
            "annotations" => "A",
            _ => return Err("unsupported page tab order".into()),
        };
        for (_, id) in tab_pages(pdf, args.pages.as_deref())? {
            pdf.get_dictionary_mut(id)
                .map_err(explain)?
                .set("Tabs", mode);
        }
        return Ok(());
    }
    let all = inventory(pdf)?;
    let field = lookup(&all, args.field.as_deref().ok_or("field is required")?)?;
    let [widget] = field.widgets.as_slice() else {
        return Err("moving a field requires exactly one widget".into());
    };
    if args
        .pages
        .as_ref()
        .is_some_and(|pages| !pages.contains(&widget.page))
    {
        return Err("field is outside the requested pages".into());
    }
    let mut annots = page_annots(pdf, widget.page_id)?;
    let field_widgets = all
        .iter()
        .flat_map(|field| field.widgets.iter().map(|widget| widget.id))
        .collect::<BTreeSet<_>>();
    let slots = annots
        .iter()
        .enumerate()
        .filter_map(|(i, value)| {
            field_widgets
                .contains(&value.as_reference().ok()?)
                .then_some(i)
        })
        .collect::<Vec<_>>();
    let index = slots
        .iter()
        .position(|&i| annots[i].as_reference().ok() == Some(widget.id))
        .ok_or("field widget is not attached to the page")?;
    if let Some(next) = move_index(index, slots.len(), args.direction.as_deref())? {
        annots.swap(slots[index], slots[next]);
    }
    let page = pdf.get_dictionary_mut(widget.page_id).map_err(explain)?;
    page.set("Annots", annots);
    page.set("Tabs", "A");
    Ok(())
}

fn move_index(
    index: usize,
    count: usize,
    direction: Option<&str>,
) -> Result<Option<usize>, String> {
    match direction {
        Some("earlier") => Ok(index.checked_sub(1)),
        Some("later") => Ok((index + 1 < count).then_some(index + 1)),
        _ => Err("move must be earlier or later".into()),
    }
}

fn calc_order(pdf: &Document, acro: &Dictionary) -> Result<Option<Vec<ObjectId>>, String> {
    let Ok(raw) = acro.get(b"CO") else {
        return Ok(None);
    };
    let objects = deref(pdf, raw)
        .ok_or("invalid calculation order reference")?
        .as_array()
        .map_err(explain)?;
    if objects.len() > MAX_FIELDS {
        return Err("calculation order exceeds the field limit".into());
    }
    objects
        .iter()
        .map(|item| item.as_reference().map_err(explain))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn has_calculation(pdf: &Document, id: ObjectId) -> bool {
    inherited(pdf, id, b"AA")
        .and_then(|object| object.as_dict().ok())
        .is_some_and(|actions| actions.has(b"C"))
}

fn calculation_report(pdf: &Document) -> Result<Value, String> {
    let Some((_, acro)) = form(pdf)? else {
        return Ok(json!({"calculation_order":[],"extra":[],"fields":[],"fixable":false}));
    };
    let fields = inventory(pdf)?;
    let order = calc_order(pdf, acro)?.unwrap_or_default();
    let fields_by_id = fields
        .iter()
        .map(|field| (field.id, field.name.as_str()))
        .collect::<BTreeMap<_, _>>();
    let names = order
        .iter()
        .filter_map(|id| fields_by_id.get(id).copied())
        .collect::<Vec<_>>();
    let extra = order
        .iter()
        .filter(|id| !has_calculation(pdf, **id))
        .filter_map(|id| fields_by_id.get(id).copied())
        .collect::<Vec<_>>();
    let fields = fields
        .iter()
        .filter(|field| has_calculation(pdf, field.id))
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    Ok(json!({"calculation_order":names,"extra":extra,"fields":fields,"fixable":false}))
}

fn calculation_set(pdf: &mut Document, args: Calculation) -> Result<(), String> {
    if args.fix.unwrap_or(false) {
        return Err("automatic calculation dependency repair is unsupported".into());
    }
    let fields = inventory(pdf)?;
    let (form_id, mut acro) =
        form(pdf)?.map_or((None, Dictionary::new()), |(id, d)| (id, d.clone()));
    let current = calc_order(pdf, &acro)?.unwrap_or_default();
    let order = if let Some(names) = args.order {
        if args.field.is_some() || args.direction.is_some() {
            return Err("explicit order cannot be combined with a field move".into());
        }
        let mut seen = BTreeSet::new();
        names
            .iter()
            .map(|name| {
                let field = lookup(&fields, name)?;
                if !has_calculation(pdf, field.id) || !seen.insert(field.id) {
                    return Err(format!("invalid calculation field {name:?}"));
                }
                Ok(field.id)
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        let field = lookup(&fields, args.field.as_deref().ok_or("field is required")?)?;
        let index = current
            .iter()
            .position(|&id| id == field.id)
            .ok_or("field is outside the calculation order")?;
        let mut order = current;
        if let Some(next) = move_index(index, order.len(), args.direction.as_deref())? {
            order.swap(index, next);
        }
        order
    };
    if form_id.is_some() || !order.is_empty() {
        acro.set(
            "CO",
            order.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        );
        save_form(pdf, form_id, acro)?;
    }
    Ok(())
}

fn add_table(pdf: &mut Document, args: Table) -> Result<Vec<String>, String> {
    let columns = args
        .columns
        .map_or_else(|| args.names.as_ref().map_or(1, Vec::len), |n| n as usize);
    let first_row = args.first_row.unwrap_or(1);
    if !(1..=100).contains(&args.rows) || !(1..=50).contains(&columns) || first_row > 99999 {
        return Err("table dimensions or starting row are outside the allowed range".into());
    }
    let row_gap = args.row_gap.unwrap_or_default();
    let column_gap = args.column_gap.unwrap_or_default();
    if !row_gap.is_finite() || !column_gap.is_finite() || row_gap < 0. || column_gap < 0. {
        return Err("table gaps must be finite and nonnegative".into());
    }
    let fields = inventory(pdf)?;
    if fields.len() + args.rows as usize * columns > MAX_FIELDS {
        return Err("form field limit exceeded".into());
    }
    let page = page_id(pdf, args.page)?;
    let (flags, source_value) = if let Some(name) = args.source_field.as_deref() {
        let field = lookup(&fields, name)?;
        let widget = field
            .widgets
            .get(
                args.source_widget
                    .unwrap_or(1)
                    .checked_sub(1)
                    .ok_or("invalid source widget")?,
            )
            .ok_or("source widget does not exist")?;
        let properties = pdf.get_dictionary(widget.id).map_err(explain)?;
        if field.kind != "text"
            || field.flags & !MULTILINE != 0
            || [b"AA".as_slice(), b"A", b"DV", b"Q", b"MaxLen"]
                .iter()
                .any(|key| inherited(pdf, field.id, key).is_some())
            || properties.has(b"MK")
        {
            return Err("only plain text widgets can be copied into a table".into());
        }
        (field.flags, value(pdf, field))
    } else {
        if args.source_widget.is_some() {
            return Err("source_widget requires source_field".into());
        }
        (0, Value::Null)
    };
    let weights = args.widths.unwrap_or_else(|| vec![1.; columns]);
    if weights.len() != columns || weights.iter().any(|&w| !w.is_finite() || w <= 0.) {
        return Err("table requires one positive width per column".into());
    }
    let weight_sum: f32 = weights.iter().sum();
    let [left, top, right, bottom] = args.rect;
    rect_value(args.rect)?;
    let available = right - left - column_gap * (columns - 1) as f32;
    let row_height = (bottom - top - row_gap * (args.rows - 1) as f32) / args.rows as f32;
    if available <= 0. || row_height <= 0. || !weight_sum.is_finite() {
        return Err("table gaps leave no area for the widgets".into());
    }
    let mut used = fields
        .into_iter()
        .map(|field| field.name)
        .collect::<BTreeSet<_>>();
    let prefixes = if let Some(names) = args.names {
        if names.len() != columns || names.iter().any(|s| s.trim().is_empty()) {
            return Err("table requires one name prefix per column".into());
        }
        names
    } else {
        (1..=MAX_FIELDS)
            .find_map(|n| {
                let start = format!("Table{n}_");
                (!used.iter().any(|name| name.starts_with(&start))).then(|| {
                    (0..columns)
                        .map(|column| {
                            if column == 0 {
                                start.clone()
                            } else {
                                format!("{start}c{}_", column + 1)
                            }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .ok_or("no unique table prefix found")?
    };
    let mut names = Vec::new();
    let round = |n: f32| (n * 100.).round() / 100.;
    for row in 0..args.rows {
        let upper = top + row as f32 * (row_height + row_gap);
        let mut start = left;
        for (column, prefix) in prefixes.iter().enumerate() {
            let end = start + available * weights[column] / weight_sum;
            let area = [
                round(start),
                round(upper),
                round(end),
                round(upper + row_height),
            ];
            let name = format!("{prefix}{}", row + first_row);
            if !used.insert(name.clone()) {
                return Err(format!("field name {name:?} is already in use"));
            }
            let (name, id) = create_field(
                pdf,
                Add {
                    _doc: args._doc,
                    page: args.page,
                    kind: "text".into(),
                    rect: area,
                    name: Some(name),
                    multiline: Some(flags & MULTILINE != 0),
                    options: None,
                    editable: None,
                    multi_select: None,
                    caption: None,
                    export: None,
                    group: None,
                },
                true,
            )?;
            if !source_value.is_null() {
                let field = Field {
                    id,
                    name: name.clone(),
                    kind: "text",
                    flags,
                    widgets: vec![Widget {
                        id,
                        page: args.page,
                        page_id: page,
                        rect: area,
                    }],
                };
                set_value(pdf, &field, source_value.clone())?;
            }
            names.push(name);
            start = end + column_gap;
        }
    }
    Ok(names)
}

fn set_properties(pdf: &mut Document, args: Properties) -> Result<Value, String> {
    if args.appearance.is_some()
        || args.caption.is_some()
        || args.check_style.is_some()
        || args.export_value.is_some()
        || args.format.is_some()
        || args.validate.is_some()
        || args.calculate.is_some()
        || args.align.is_some()
        || args.font_size.is_some()
        || args.rotation.is_some_and(|rotation| rotation != 0)
    {
        return Err(
            "custom appearance, rotation, export and script properties are unsupported".into(),
        );
    }
    let fields = inventory(pdf)?;
    let names = match (&args.field, &args.fields) {
        (Some(name), None) => vec![name],
        (None, Some(names)) if !names.is_empty() && names.len() <= 1000 => names.iter().collect(),
        _ => return Err("specify field or fields".into()),
    };
    if names.iter().collect::<BTreeSet<_>>().len() != names.len() {
        return Err("duplicate name in fields".into());
    }
    if let Some(name) = &args.name {
        if names.len() != 1 || name.is_empty() || name.contains('.') || name.len() > 1024 {
            return Err("renaming requires one field and a valid partial name".into());
        }
        if fields
            .iter()
            .any(|field| inherited(pdf, field.id, b"AA").is_some())
        {
            return Err("renaming fields in an action-bearing form is unsupported".into());
        }
    }
    let mut renamed = None;
    for name in &names {
        let field = lookup(&fields, name)?;
        if let Some(partial) = &args.name {
            let new_name = field.name.rsplit_once('.').map_or_else(
                || partial.clone(),
                |(prefix, _)| format!("{prefix}.{partial}"),
            );
            if new_name != field.name && fields.iter().any(|field| field.name == new_name) {
                return Err(format!("field name {new_name:?} is already in use"));
            }
            renamed = Some(new_name);
        }
        apply_properties(pdf, field, &args)?;
    }
    Ok(if args.field.is_some() {
        if let Some(renamed) = renamed {
            json!({"field":renamed,"formulas_updated":[]})
        } else {
            json!({"field":names[0]})
        }
    } else {
        json!({"fields":names})
    })
}

fn apply_properties(pdf: &mut Document, field: &Field, args: &Properties) -> Result<(), String> {
    let mut flags = field.flags;
    for (value, mask) in [
        (args.required, REQUIRED),
        (args.read_only, READ_ONLY),
        (args.multiline, MULTILINE),
    ] {
        if let Some(value) = value {
            if mask == MULTILINE && field.kind != "text" {
                return Err("multiline requires a text field".into());
            }
            flags = update_flag(flags, mask, value);
        }
    }
    if let Some(changes) = &args.flags {
        for (key, &value) in changes {
            let mask = match key.as_str() {
                "required" => REQUIRED,
                "read_only" => READ_ONLY,
                "multiline" if field.kind == "text" => MULTILINE,
                "no_export" => 4,
                "editable" if field.kind == "combo" => EDITABLE,
                "multi_select" if field.kind == "list" => MULTI,
                _ => return Err(format!("unsupported flag {key:?}")),
            };
            flags = update_flag(flags, mask, value);
        }
    }
    let default = if let Some(default) = &args.default_value {
        match field.kind {
            "text" => Some(text_string(default)),
            "checkbox" | "radio"
                if default == "Off" || export_values(pdf, field)?.contains(default) =>
            {
                Some(Object::Name(default.as_bytes().to_vec()))
            }
            "list" | "combo" => choice_value(pdf, field, json!(default))?.0,
            _ => return Err("unsupported field default".into()),
        }
    } else {
        None
    };
    let choices = if let Some(options) = &args.options {
        if !matches!(field.kind, "list" | "combo")
            || inherited(pdf, field.id, b"V").is_some()
            || inherited(pdf, field.id, b"DV").is_some()
            || default.is_some()
        {
            return Err("option changes require an empty choice field".into());
        }
        Some(options.iter().map(|s| text_string(s)).collect::<Vec<_>>())
    } else {
        None
    };
    let dictionary = pdf.get_dictionary_mut(field.id).map_err(explain)?;
    if flags != field.flags {
        dictionary.set("Ff", flags);
    }
    for (key, value) in [("T", &args.name), ("TU", &args.tooltip)] {
        if let Some(value) = value {
            dictionary.set(key, text_string(value));
        }
    }
    if let Some(default) = default {
        dictionary.set("DV", default);
    }
    if let Some(length) = args.max_length {
        if field.kind != "text" || length < 0 {
            return Err("max_length requires a text field and a nonnegative length".into());
        }
        if length == 0 {
            dictionary.remove(b"MaxLen");
        } else {
            dictionary.set("MaxLen", length);
        }
    }
    if let Some(options) = choices {
        dictionary.set("Opt", options);
    }
    if args.rect.is_none()
        && args.locked.is_none()
        && args.rotation.is_none()
        && args.widget.is_none()
    {
        return Ok(());
    }
    let widget = field
        .widgets
        .get(
            args.widget
                .unwrap_or(1)
                .checked_sub(1)
                .ok_or("invalid widget index")?,
        )
        .ok_or("widget does not exist")?;
    let area = args
        .rect
        .map(|area| geometry(pdf, widget.page_id).and_then(|g| rect_value(g.user(area))))
        .transpose()?;
    let characteristics = if args.rotation.is_some() {
        pdf.get_dictionary(widget.id)
            .map_err(explain)?
            .get(b"MK")
            .ok()
            .and_then(|o| deref(pdf, o))
            .and_then(|o| o.as_dict().ok())
            .cloned()
    } else {
        None
    };
    let dictionary = pdf.get_dictionary_mut(widget.id).map_err(explain)?;
    if let Some(area) = area {
        dictionary.set("Rect", area);
    }
    if let Some(locked) = args.locked {
        let old = dictionary
            .get(b"F")
            .and_then(Object::as_i64)
            .unwrap_or_default();
        dictionary.set("F", update_flag(old, 128, locked));
    }
    if let Some(rotation) = args.rotation {
        let mut mk = characteristics.unwrap_or_default();
        mk.set("R", rotation);
        dictionary.set("MK", mk);
    }
    Ok(())
}

fn update_flag(flags: i64, mask: i64, value: bool) -> i64 {
    if value { flags | mask } else { flags & !mask }
}

pub(crate) fn widget_ids(
    pdf: &Document,
    name: &str,
    exact: Option<u64>,
) -> Result<(ObjectId, Vec<ObjectId>), String> {
    let field = inventory(pdf)?
        .into_iter()
        .find(|f| {
            f.name == name && exact.is_none_or(|v| v == ((f.id.0 as u64) << 16) | f.id.1 as u64)
        })
        .ok_or("unknown form field")?;
    Ok((field.id, field.widgets.into_iter().map(|w| w.id).collect()))
}

// The original document and source bytes are retained when an offer of XDP
// layout is unsupported or cannot be applied in full.
pub(crate) fn layout_xdp(pdf: &mut Document) -> bool {
    if pdf.was_encrypted()
        || crate::automation::security::signatures::has_signature(pdf)
        || !pdf.catalog().is_ok_and(|catalog| {
            catalog
                .get(b"NeedsRendering")
                .and_then(Object::as_bool)
                .ok()
                == Some(true)
        })
    {
        return false;
    }
    let mut working = pdf.clone();
    if xfa::materialize(&mut working) != Ok(true) {
        return false;
    }
    *pdf = working;
    true
}
pub(crate) fn is_laid_out_xdp(acro: &Dictionary) -> bool {
    acro.get(xfa::OWN_LAYOUT).and_then(Object::as_bool).ok() == Some(true)
}
pub(crate) fn clear_xdp_layout(pdf: &mut Document, acro: &mut Dictionary) -> Result<(), String> {
    xfa::strip_layout_keys(pdf, acro)
}
