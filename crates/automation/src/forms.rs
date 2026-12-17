//! Form tools: list fields, fill them (several at once, one undo step), clear the form, and
//! prepare a form (add fields one at a time or as a table, change and delete them).

use baya_pdf_engine::form_scripts::{CalcOp, Calculate, Format, NOTATION_NOT_STORABLE, Validate, notation_storable};
use baya_pdf_engine::{CalculationIssue, Edit, FieldProps, FieldValue, FormField, FormFieldKind, NewField, field_flags};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, ToolError, failed};

use super::printing::bad;
use FormFieldKind as Kind;
use std::collections::{HashMap, HashSet};
const SPECIAL: [&str; 4] = ["zip", "zip4", "phone", "ssn"];
const OPS: [(&str, CalcOp); 5] =
    [("sum", CalcOp::Sum), ("average", CalcOp::Average), ("product", CalcOp::Product), ("min", CalcOp::Minimum), ("max", CalcOp::Maximum)];
const KINDS: [(&str, Kind); 7] = [
    ("checkbox", Kind::CheckBox),
    ("radio", Kind::Radio),
    ("combo", Kind::Combo),
    ("list", Kind::List),
    ("text", Kind::Text),
    ("button", Kind::PushButton),
    ("signature", Kind::Signature),
];
fn name_for<T: PartialEq>(table: &[(&'static str, T)], value: T) -> &'static str {
    table.iter().find_map(|(k, v)| (*v == value).then_some(*k)).unwrap_or("unknown")
}
fn format_arg(v: &Value) -> Result<Format> {
    if v == "none" {
        return Ok(Format::None);
    }
    if !v.is_object() {
        return Err(bad("format must be an object such as {\"type\": \"number\", \"decimals\": 2}, or \"none\""));
    }
    let a = Args(v);
    let num = |key, default, limit| -> Result<_> { Ok(a.opt_int(key)?.unwrap_or(default).clamp(0, limit) as u8) };
    let kind = a.str("type")?;
    if let Some(i) = SPECIAL.iter().position(|k| *k == kind) {
        return Ok(Format::Special(i as u8));
    }
    Ok(match kind {
        "number" | "percent" => {
            let decimals = num("decimals", 2, 255)?;
            let sep = num("separator", 0, 4)?;
            if kind == "percent" {
                Format::Percent { sep, decimals }
            } else {
                Format::Number {
                    currency: a.opt_str("currency")?.unwrap_or("").into(),
                    prepend: a.opt_bool("currency_after")? != Some(true),
                    neg: num("negative", 0, 3)?,
                    sep,
                    decimals,
                }
            }
        }
        "date" => Format::Date(a.opt_str("pattern")?.unwrap_or("mm/dd/yyyy").into()),
        "time" => Format::Time(a.opt_str("pattern")?.unwrap_or("HH:MM").into()),
        "none" => Format::None,
        "mask" => Format::Mask(a.opt_str("mask")?.ok_or_else(|| bad("mask needs \"mask\""))?.into()),
        _ => return Err(bad(format!("unknown format type {kind:?} (none, number, percent, date, time, zip, zip4, phone, ssn, mask)"))),
    })
}
fn look_arg(v: &Value) -> Result<baya_pdf_engine::FieldLookPatch> {
    use baya_pdf_engine::{BorderStyle, FieldFont, FieldLookPatch};
    let mut patch = FieldLookPatch::default();
    for (k, val) in v.as_object().ok_or_else(|| bad("appearance must be an object"))? {
        let string = || val.as_str().ok_or_else(|| bad(format!("appearance.{k} must be a string")));
        match k.as_str() {
            "width" => {
                patch.width =
                    Some(val.as_f64().filter(|n| (0.0..=12.).contains(n)).ok_or_else(|| bad("appearance.width must be between 0 and 12 points"))?)
            }
            "border" | "fill" | "text_color" => {
                let color = match val.as_str() {
                    Some("none") => None,
                    Some(s) => Some(crate::comments::parse_color(s)?),
                    None => return Err(bad(format!("{k} must be a colour or \"none\""))),
                };
                match k.as_str() {
                    "border" => patch.border = Some(color),
                    "fill" => patch.fill = Some(color),
                    _ => patch.text = Some(color.unwrap_or_default()),
                }
            }
            "font" => {
                patch.font = Some(match string()? {
                    "times" => FieldFont::Times,
                    "courier" => FieldFont::Courier,
                    "helvetica" => FieldFont::Helvetica,
                    f => return Err(bad(format!("unknown font {f:?} (helvetica, times, courier)"))),
                })
            }
            "style" => {
                patch.style = Some(match string()? {
                    "dashed" => BorderStyle::Dashed,
                    "solid" => BorderStyle::Solid,
                    "underline" => BorderStyle::Underline,
                    "inset" => BorderStyle::Inset,
                    "beveled" => BorderStyle::Beveled,
                    s => return Err(bad(format!("unknown style {s:?}"))),
                })
            }
            _ => return Err(bad(format!("unknown appearance property {k:?}"))),
        }
    }
    Ok(patch)
}
fn validate_arg(v: &Value) -> Result<Validate> {
    if v == "none" {
        return Ok(Validate::None);
    }
    let (mut min, mut max) = (None, None);
    for (key, val) in v.as_object().ok_or_else(|| bad("validate must be {\"min\": …, \"max\": …} or \"none\""))? {
        let slot = match key.as_str() {
            "min" => &mut min,
            "max" => &mut max,
            _ => return Err(bad(format!("unknown key {key:?} in validate (min, max)"))),
        };
        if !val.is_null() {
            *slot = Some(val.as_f64().ok_or_else(|| bad(format!("validate {key} must be a number")))?)
        }
    }
    if min.or(max).is_none() {
        return Err(bad("validate needs min, max or both"));
    }
    Ok(Validate::Range { max, min })
}
fn calculate_arg(v: &Value) -> Result<Calculate> {
    if v == "none" {
        return Ok(Calculate::None);
    }
    for k in v.as_object().ok_or_else(|| bad("calculate must be {\"op\": …, \"fields\": […]}, {\"notation\": …} or \"none\""))?.keys() {
        match k.as_str() {
            "notation" | "fields" | "op" => (),
            "script" => return Err(bad("a custom calculate script is set with form_set_script (event: calculate)")),
            _ => return Err(bad(format!("unknown key {k:?} in calculate (op and fields, or notation)"))),
        }
    }
    let a = Args(v);
    match (a.get("notation"), a.get("op"), a.get("fields")) {
        (Some(n), None, None) => {
            let text = n.as_str().ok_or_else(|| bad("notation must be a string such as \"Price * Qty\""))?;
            if notation_storable(text) { Ok(Calculate::Notation(text.into())) } else { Err(bad(NOTATION_NOT_STORABLE)) }
        }
        (Some(_), _, _) => Err(bad("calculate takes a notation, or op and fields, not both")),
        (_, None, _) => Err(bad("calculate needs op and fields, or a notation")),
        (_, Some(op), items) => {
            let name = match op.as_str() {
                Some("minimum") => "min",
                Some("maximum") => "max",
                Some(s) => s,
                None => return Err(bad("op must be one of sum, product, average, min, max")),
            };
            let op = OPS
                .into_iter()
                .find_map(|(n, o)| (n == name).then_some(o))
                .ok_or_else(|| bad(format!("unknown op {name:?} (sum, product, average, min, max)")))?;
            if !items.is_some_and(Value::is_array) {
                return Err(bad("calculate fields must be a list of field names"));
            }
            let fields = names(a.strs("fields").map_err(|_| bad("calculate fields must be field names (strings)"))?);
            if fields.is_empty() {
                return Err(bad("calculate needs fields"));
            }
            Ok(Calculate::Simple { fields, op })
        }
    }
}
fn names(s: Vec<&str>) -> Vec<String> {
    s.into_iter().map(String::from).collect()
}
fn scripts(f: &FormField, row: &mut Value) {
    let actions = &f.actions;
    let summary = match &actions.format {
        Format::Special(n) => Some(json!({"type":SPECIAL[usize::from((*n).min(3))]})),
        Format::Date(s) | Format::Time(s) => Some(json!({"type":if matches!(actions.format,Format::Date(_)){"date"}else{"time"},"pattern":s})),
        Format::Number { currency, decimals, .. } => Some(json!({"currency":currency,"decimals":decimals,"type":"number"})),
        Format::Percent { decimals, .. } => Some(json!({"decimals":decimals,"type":"percent"})),
        Format::Mask(s) => Some(json!({"mask":s,"type":"mask"})),
        Format::None => None,
    };
    if let Some(fmt) = summary {
        row["format"] = fmt;
        row["display"] = json!(f.value.first().map(|s| baya_pdf_engine::form_scripts::format_value(&actions.format, s)))
    }
    if let Validate::Range { min, max } = &actions.validate {
        row["validate"] = json!({"max":max,"min":min})
    }
    if !actions.unsupported.is_empty() {
        row["unsupported_scripts"] = json!(actions.unsupported)
    }
    if let Some(value) = formula(f) {
        row["calculate"] = value
    }
}
fn formula(f: &FormField) -> Option<Value> {
    let actions = &f.actions;
    Some(match &actions.calculate {
        Calculate::Simple { fields, op } => json!({"fields":fields,"op":name_for(&OPS,*op)}),
        Calculate::Notation(text) => json!({"notation":text}),
        Calculate::Custom(js) => json!({"script":js}),
        Calculate::None => {
            if let Some(js) = &actions.scripts.calculate {
                json!({"script":js})
            } else {
                return None;
            }
        }
    })
}
fn value_for(field: &FormField, input: &Value) -> Result<FieldValue> {
    let err = |s: &str| bad(format!("{}: {s}", field.name));
    let kind = field.kind;
    if matches!(kind, Kind::Radio | Kind::CheckBox) && input.is_object() {
        let index =
            input.get("widget").and_then(Value::as_u64).and_then(|v| v.checked_sub(1)).ok_or_else(|| err("use {\"widget\": n} with n from 1"))?;
        let i = usize::try_from(index).map_err(|_| err("there is no such widget"))?;
        if !field.widgets.get(i).is_some_and(|w| w.on_state.is_some()) {
            return Err(err(&format!("there is no button {} with an on state (the field has {})", index + 1, field.widgets.len())));
        }
        return Ok(FieldValue::Widget(i));
    }
    if kind == Kind::Radio {
        let export = |text: &str| FieldValue::Radio(Some(field.state_for_export(text).unwrap_or(text).into()));
        match input {
            Value::Null => return Ok(FieldValue::Radio(None)),
            Value::String(s) => return Ok(export(s)),
            Value::Number(n) => {
                if let Some(x) = n.as_f64() {
                    if let Some(state) = field.state_for_number(x) {
                        return Ok(FieldValue::Radio(Some(state.into())));
                    }
                    if n.is_f64() && x.fract() == 0. && x.abs() < 9_007_199_254_740_992. {
                        return Ok(export(&(x as i64).to_string()));
                    }
                }
                return Ok(export(&n.to_string()));
            }
            _ => (),
        }
    }
    let choice = matches!(kind, Kind::Combo | Kind::List);
    match input {
        Value::Bool(b) if kind == Kind::CheckBox => Ok(FieldValue::Check(*b)),
        Value::String(s) if choice => Ok(FieldValue::Choice((!s.is_empty()).then(|| s.clone()).into_iter().collect())),
        Value::Array(items) if choice => {
            let mut values = Vec::with_capacity(items.len());
            for v in items {
                values.push(v.as_str().ok_or_else(|| err("list values must be strings"))?.into())
            }
            Ok(FieldValue::Choice(values))
        }
        Value::String(s) => Ok(FieldValue::Text(s.clone())),
        Value::Bool(_) | Value::Number(_) => Ok(FieldValue::Text(input.to_string())),
        _ => Err(err("use a string (text, radio option, choice), true/false (check box) or an array (multi-select list)")),
    }
}

fn describe_buttons(f: &FormField, row: &mut Value) {
    let mut exports = Vec::with_capacity(f.widgets.len());
    let mut active = vec![];
    let mut by_name = HashSet::new();
    let mut states = vec![];
    for (i, w) in f.widgets.iter().enumerate() {
        exports.push(json!(f.export_of(i)));
        if f.widget_on(i) {
            active.push(i)
        }
        if let Some(label) = w.on_state.as_deref().filter(|s| by_name.insert(*s)) {
            states.push(label)
        }
    }
    if f.kind == Kind::Radio {
        row["options"] = Value::Array(exports.iter().filter(|v| !v.is_null()).cloned().collect());
        row["on_widgets"] = active.into_iter().map(|i| json!(i + 1)).collect();
    } else if states.len() > 1 {
        let mut used = HashSet::new();
        let safe = states.iter().all(|&s| {
            let name = f.export_for_state(s);
            used.insert(name) && f.state_for(name) == Some(s)
        });
        let label = |s: &str| if safe { json!(f.export_for_state(s)) } else { json!(s) };
        row["checked"] = active.first().and_then(|&i| f.widgets[i].on_state.as_deref()).map_or(Value::Null, label);
        row["options"] = states.into_iter().map(label).collect();
    }
    row["export_values"] = Value::Array(exports);
}
fn describe(doc: &crate::Document, f: &FormField) -> Value {
    use field_flags as flags;
    let primary = f.widgets.first();
    let page = primary.and_then(|w| w.page);
    let rect = primary.and_then(|w| {
        let info = doc.info.pages.get(page?)?;
        Some(crate::comments::rect_to_view(info, w.rect.map(|c| c as f32)))
    });
    let mut row = json!({"type":name_for(&KINDS,f.kind),"field_id":baya_pdf_engine::js::field_object_id(f.obj),"name":f.name,"page":page.map(|n|n+1),"rotation":primary.map_or(0,|w|w.rotation),"rect":rect,"read_only":f.read_only(),"required":f.has(flags::REQUIRED)});
    let first = f.value.first();
    row["value"] = match f.kind {
        Kind::CheckBox => json!(first.is_some()),
        Kind::List if f.has(flags::MULTI_SELECT) => json!(f.value),
        Kind::Radio => json!(first.map(|s| f.export_for_state(s))),
        _ => json!(first),
    };
    if let Some(t) = &f.tooltip {
        row["tooltip"] = json!(t)
    }
    scripts(f, &mut row);
    match f.kind {
        Kind::Text => {
            row["multiline"] = json!(f.has(flags::MULTILINE));
            if let Some(n) = f.max_len {
                row["max_length"] = json!(n)
            }
        }
        Kind::List | Kind::Combo => {
            row["options"] = f.options.iter().map(|(code, title)| json!({"label":title,"value":code})).collect();
            row["selected"] = f.selected.iter().map(|i| json!(i.saturating_add(1))).collect();
            row["editable"] = json!(f.has(flags::EDIT));
            row["multi_select"] = json!(f.has(flags::MULTI_SELECT));
        }
        Kind::Radio | Kind::CheckBox => {
            if let Some(style) = doc.field_check_style(&f.name) {
                row["check_style"] = json!(style.label().to_lowercase())
            }
            describe_buttons(f, &mut row)
        }
        Kind::PushButton => {
            row["caption"] = json!(primary.and_then(|w| w.caption.as_deref()).unwrap_or(""));
            row["captions"] = f.widgets.iter().enumerate().map(|(i, w)| json!({"caption":w.caption.as_deref().unwrap_or(""),"widget":i+1})).collect()
        }
        Kind::Signature => (),
    }
    row
}
fn missing(key: &str) -> ToolError {
    failed(format!("there is no field named {key:?} (see form_fields)"))
}
fn field_index(fields: &[FormField]) -> HashMap<&str, &FormField> {
    let mut index = HashMap::with_capacity(fields.len());
    for f in fields {
        index.entry(f.name.as_str()).or_insert(f);
    }
    index
}
fn string_list(a: &Args, key: &str) -> Result<Option<Vec<String>>> {
    a.get(key).map(|_| a.strs(key).map(names)).transpose()
}
fn rect(a: &Args) -> Result<[f64; 4]> {
    a.nums::<4>("rect")?.filter(|v| v.iter().all(|n| (*n as f32).is_finite())).ok_or_else(|| bad("rect must be 4 numbers"))
}
fn place(a: &Args, info: &baya_pdf_render::PageInfo) -> Result<[f64; 4]> {
    let r = crate::comments::rect_to_user(info, rect(a)?);
    if r[2] - r[0] >= 1. && r[3] - r[1] >= 1. { Ok(r) } else { Err(bad("rect is empty")) }
}
impl Automation {
    pub(crate) fn form_set_image(&mut self, a: &Args) -> Result<Value> {
        let name = String::from(a.str("field")?);
        let object = match a.0.get("field_id") {
            None => None,
            Some(value) => {
                let raw = value.as_u64().filter(|x| x >> 48 == 0).ok_or_else(|| bad("field_id must be an integer between 0 and 281474976710655"))?;
                Some(craft_pdf::cos::ObjRef::new((raw >> 16) as u32, raw as u16))
            }
        };
        let file = self.resolve(a.str("path")?, false)?;
        let image = crate::paths::read_input(&file)?.into();
        self.apply(a, if let Some(object) = object { Edit::SetFieldImageTarget { image, object, name } } else { Edit::SetFieldImage { image, name } })
    }
    pub(crate) fn form_fields(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let mut response = json!({"count":doc.form.len()});
        response["fields"] = doc.form.iter().map(|f| describe(doc, f)).collect();
        Ok(response)
    }
    pub(crate) fn form_fill(&mut self, a: &Args) -> Result<Value> {
        let values = a.get("values").and_then(Value::as_object).ok_or_else(|| bad("values must be an object of field name → value"))?;
        if values.is_empty() {
            return Err(bad("values is empty"));
        }
        let form = &self.doc(a)?.form;
        let index = (values.len() > 1).then(|| field_index(form));
        let mut edits = Vec::with_capacity(values.len());
        for (key, item) in values {
            let f = match &index {
                Some(map) => map.get(key.as_str()).copied(),
                None => form.iter().find(|f| &f.name == key),
            }
            .ok_or_else(|| missing(key))?;
            edits.push(Edit::SetFieldValue { value: value_for(f, item)?, name: key.clone() })
        }
        let edit =
            if edits.len() > 1 { Edit::Batch { edits, label: "Fill in form".into() } } else { edits.pop().ok_or_else(|| bad("values is empty"))? };
        let mut output = self.apply(a, edit)?;
        output["filled"] = json!(values.len());
        let doc = self.doc(a)?;
        let mut warnings = vec![];
        for key in values.keys() {
            if let Some((page, problem)) = doc.field_overflow(key) {
                let location = page.map(|i| format!(" (page {})", i.saturating_add(1))).unwrap_or_default();
                warnings.push(format!("form field {key:?}{location}: {problem}, so the box shows only part of it (the whole value is saved)"))
            }
        }
        Ok(crate::a11y::with_warnings(output, warnings))
    }
    pub(crate) fn form_reset(&mut self, a: &Args) -> Result<Value> {
        self.apply(a, Edit::ResetForm { names: string_list(a, "fields")? })
    }
    pub(crate) fn form_add_field(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let doc = self.doc(a)?;
        let rect = place(a, &doc.info.pages[page])?;
        let flag = |key| a.opt_bool(key).map(Option::unwrap_or_default);
        let kind = match a.str("type")? {
            "date" => NewField::Date,
            "signature" => NewField::Signature,
            "image" => NewField::Image,
            "checkbox" => NewField::CheckBox,
            "radio" => NewField::Radio { export: a.opt_str("export")?.unwrap_or("Choice1").into(), group: a.opt_str("group")?.map(String::from) },
            "button" => NewField::Button { caption: a.opt_str("caption")?.unwrap_or("").into() },
            "text" => NewField::Text { multiline: flag("multiline")? },
            what @ ("combo" | "list") => {
                let options = string_list(a, "options")?.unwrap_or_default();
                if what == "combo" {
                    NewField::Combo { editable: flag("editable")?, options }
                } else {
                    NewField::List { multi: flag("multi_select")?, options }
                }
            }
            other => return Err(bad(format!("unknown field type {other:?}"))),
        };
        let known: HashSet<_> = doc.form.iter().map(|f| f.obj).collect();
        let mut result = self.apply(a, Edit::AddField { rect, name: a.opt_str("name")?.map(String::from), kind, page })?;
        let form = &self.doc(a)?.form;
        let group = a.opt_str("group").ok().flatten();
        let found = form.iter().find(|f| !known.contains(&f.obj)).or_else(|| form.iter().find(|f| Some(f.name.as_str()) == group));
        result["field"] = json!(found.map(|f| &f.name));
        Ok(result)
    }

    pub(crate) fn form_add_field_table(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::field_table::{self as grid, FieldTable, MAX_COLUMNS, TableColumn, TableError};
        let doc = self.doc(a)?;
        let page = self.page(a)?;
        let bounds = rect(a)?;
        let array = |k, what| a.get(k).map(|v| v.as_array().ok_or_else(|| Args::wrong(k, what))).transpose();
        let labels = array("names", "an array of strings")?;
        let widths = array("widths", "an array of numbers")?;
        let mut count = a.opt_int("columns")?.map(|v| usize::try_from(v).unwrap_or_default());
        for list in [labels, widths].into_iter().flatten() {
            if *count.get_or_insert(list.len()) != list.len() {
                return Err(bad("columns, names and widths must agree on the number of columns"));
            }
        }
        let n = count.unwrap_or(1);
        if !(1..=MAX_COLUMNS).contains(&n) {
            return Err(bad(TableError::Columns.to_string()));
        }
        let prefix = grid::free_base(doc.form.iter().map(|f| f.name.as_str()));
        let mut table = FieldTable::new(bounds, &prefix);
        table.rows = usize::try_from(a.int("rows")?).unwrap_or_default();
        table.first_row = usize::try_from(a.opt_int("first_row")?.unwrap_or(1)).unwrap_or(usize::MAX);
        table.column_gap = a.opt_num("column_gap")?.unwrap_or_default();
        table.row_gap = a.opt_num("row_gap")?.unwrap_or_default();
        table.columns.clear();
        table.columns.reserve(n);
        for i in 0..n {
            let pattern = match labels {
                None => grid::column_pattern(&prefix, i + 1),
                Some(l) => l[i].as_str().ok_or_else(|| bad("names must be an array of strings"))?.into(),
            };
            let width = match widths {
                None => 1.,
                Some(w) => w[i].as_f64().ok_or_else(|| bad("widths must be an array of numbers"))?,
            };
            table.columns.push(TableColumn { width, pattern })
        }
        let info = &doc.info.pages[page];
        let edit = match a.opt_str("source_field")? {
            None if a.get("source_widget").is_some() => return Err(bad("source_widget requires source_field")),
            None => grid::edit(&table, page, info, &doc.form),
            Some(source) => {
                let widget = position(a.opt_int("source_widget")?.unwrap_or(1)).ok_or_else(|| bad("source_widget must be at least 1"))?;
                let f = doc.form.iter().find(|f| f.name == source).ok_or_else(|| bad(format!("field {source:?} does not exist")))?;
                if widget >= f.widgets.len() {
                    return Err(bad("source_widget does not exist"));
                }
                grid::copy_edit(&table, page, info, &doc.form, source, widget)
            }
        }
        .map_err(|e| bad(e.to_string()))?;
        let mut created = vec![];
        if let Edit::Batch { edits, .. } = &edit {
            for entry in edits {
                if let Edit::AddField { name: Some(name), .. } | Edit::CopyField { name, .. } = entry {
                    created.push(json!(name))
                }
            }
        }
        let mut response = self.apply(a, edit)?;
        response["fields"] = Value::Array(created);
        Ok(response)
    }
    pub(crate) fn form_set_props(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let props = properties(a, doc)?;
        if props == FieldProps::default() {
            return Err(bad("nothing to change"));
        }
        let change = |s: &str, p| Edit::SetFieldProps { name: s.into(), props: Box::new(p) };
        match (a.opt_str("field")?, a.get("fields")) {
            (Some(key), None) => {
                let f = doc.form.iter().find(|f| f.name == key).ok_or_else(|| missing(key))?;
                let prior = props.name.as_ref().map(|_| (doc.form.clone(), f.obj));
                let label = props.name.as_deref().unwrap_or(key).to_owned();
                let mut out = self.apply(a, change(key, props))?;
                out["field"] = Value::String(label);
                if let Some((before, object)) = prior {
                    let after = &self.doc(a)?.form;
                    let own = after.iter().find(|f| f.obj == object).map(|f| &f.name);
                    out["formulas_updated"] = baya_pdf_engine::form_calculations_changed(&before, after)
                        .into_iter()
                        .filter(|n| Some(n) != own)
                        .map(Value::String)
                        .collect();
                }
                Ok(out)
            }
            (None, Some(list)) => {
                let values = list.as_array().ok_or_else(|| bad("fields must be an array of field names"))?;
                if !(1..=1000).contains(&values.len()) {
                    return Err(bad("fields must contain between 1 and 1000 names"));
                }
                for k in ["name", "rect", "rotation", "caption", "export_value", "widget"] {
                    if a.get(k).is_some() {
                        return Err(bad(format!("{k} applies to one field; use field instead of fields")));
                    }
                }
                let index = field_index(&doc.form);
                let mut seen = HashSet::new();
                let mut edits = Vec::with_capacity(values.len());
                for key in a.strs("fields")? {
                    if !seen.insert(key) {
                        return Err(bad(format!("field {key:?} is listed more than once")));
                    }
                    if !index.contains_key(key) {
                        return Err(missing(key));
                    }
                    edits.push(change(key, props.clone()))
                }
                let mut response = self.apply(a, Edit::Batch { label: "Change field properties".into(), edits })?;
                response["fields"] = list.clone();
                Ok(response)
            }
            _ => Err(bad("give either field or fields, not both")),
        }
    }
    pub(crate) fn form_tab_order(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::TabOrder::*;
        let pages = self.selection(a, self.doc(a)?.info.pages.len())?;
        let mut result = if let Some(key) = a.opt_str("field")? {
            self.apply(a, Edit::MoveInTabOrder { earlier: earlier(a)?, name: key.into() })?
        } else if let Some(target) = a.opt_str("order")? {
            let order = match target {
                "annotations" | "unspecified" => Annotations,
                "structure" => Structure,
                "column" | "columns" => Column,
                "row" | "rows" => Row,
                _ => return Err(bad(format!("unknown order {target:?} (row, column, structure, annotations)"))),
            };
            self.apply(a, Edit::SetTabOrder { order, pages })?
        } else {
            json!({})
        };
        let doc = self.doc(a)?;
        let mut entries = vec![];
        for f in doc.form.iter() {
            for widget in &f.widgets {
                if widget.page.is_some() {
                    entries.push((widget.tab, &f.name))
                }
            }
        }
        entries.sort_unstable();
        entries.dedup_by_key(|(_, name)| *name);
        result["tab_order"] = entries.into_iter().map(|(_, name)| json!(name)).collect();
        result["page_tabs"] = doc
            .tab_orders()
            .into_iter()
            .map(|order| {
                json!(match order {
                    Annotations => "annotations",
                    Column => "column",
                    Row => "row",
                    Structure => "structure",
                })
            })
            .collect();
        Ok(result)
    }
    pub(crate) fn form_calculation_order(&mut self, a: &Args) -> Result<Value> {
        let mut order = self.doc(a)?.calculation_order();
        let change = match (a.opt_bool("fix")?.unwrap_or(false), a.opt_str("field")?, a.get("order")) {
            (false, None, None) => None,
            (true, None, None) => order.fixable().then(|| order.fixed()),
            (false, None, Some(_)) => string_list(a, "order")?,
            (false, Some(key), None) => {
                let index = order.fields.iter().position(|f| f.name == key).ok_or_else(|| bad(format!("{key:?} is not a calculated field")))?;
                let next = index.checked_add_signed(if earlier(a)? { -1 } else { 1 });
                next.filter(|&j| j < order.fields.len()).map(|j| {
                    let mut names: Vec<_> = order.fields.iter().map(|f| f.name.clone()).collect();
                    names.swap(index, j);
                    names
                })
            }
            _ => return Err(bad("give one change at a time: order, field with move, or fix")),
        };
        let mut out = json!({});
        if let Some(names) = change {
            out = self.apply(a, Edit::SetCalculationOrder { names })?;
            order = self.doc(a)?.calculation_order()
        }
        let lookup: HashMap<_, _> = self.doc(a)?.form.iter().map(|f| (f.obj, f)).collect();
        let mut rows = vec![];
        let mut sequence = vec![];
        for item in &order.fields {
            sequence.push(json!(&item.name));
            let mut row = json!({"reads":item.reads,"listed":item.listed,"name":item.name,"formula":lookup.get(&item.obj).and_then(|f|formula(f))});
            row["issues"] = item.issues.iter().map(issue).collect();
            rows.push(row)
        }
        out["calculation_order"] = Value::Array(sequence);
        out["fixable"] = json!(order.fixable());
        out["fields"] = Value::Array(rows);
        out["extra"] = json!(order.extra);
        Ok(out)
    }
    pub(crate) fn form_copy_field(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let page = self.page(a)?;
        let key = a.str("field")?;
        if !doc.form.iter().any(|f| f.name == key) {
            return Err(missing(key));
        }
        let info = &doc.info.pages[page];
        let origin = info.view_to_user_f64(0., 0.);
        let end = info.view_to_user_f64(a.opt_num("dx")?.unwrap_or_default(), a.opt_num("dy")?.unwrap_or_default());
        let known: HashSet<_> = doc.form.iter().map(|f| f.obj).collect();
        let edit = Edit::PasteField { name: key.into(), page, offset: std::array::from_fn(|i| end[i] - origin[i]), widgets: vec![] };
        let mut body = self.apply(a, edit)?;
        body["field"] = json!(self.doc(a)?.form.iter().find(|f| !known.contains(&f.obj)).map(|f| &f.name));
        Ok(body)
    }
    pub(crate) fn form_delete_field(&mut self, a: &Args) -> Result<Value> {
        let key = a.str("field")?;
        let field = self.doc(a)?.form.iter().find(|f| f.name == key).ok_or_else(|| missing(key))?;
        let edit = if let Some(index) = a.opt_int("widget")? {
            let n = field.widgets.len();
            let widget = position(index).filter(|i| *i < n).ok_or_else(|| bad(format!("widget must be 1 to {n}: {key} has {n} widgets")))?;
            Edit::DeleteWidget { widget, name: key.into() }
        } else {
            Edit::DeleteField { name: key.into() }
        };
        self.apply(a, edit)
    }
    pub(crate) fn doc_export_data(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::DataFormat;
        let target = self.resolve(a.str("path")?, true)?;
        let kind = target
            .extension()
            .and_then(|s| s.to_str())
            .and_then(DataFormat::from_extension)
            .ok_or_else(|| bad("the path must end in .xfdf, .fdf, .xml, .xdp, .csv or .txt"))?;
        let what = a.opt_str("what")?.unwrap_or("all");
        if !matches!(what, "comments" | "fields" | "all") {
            return Err(bad(format!("unknown what {what:?} (all, comments, fields)")));
        }
        let comments = what != "fields";
        if comments && !matches!(kind, DataFormat::Fdf | DataFormat::Xfdf) {
            return Err(bad("comments travel as .xfdf or .fdf; .xml, .csv and .txt hold form data (use what: fields)"));
        }
        let data = self.session.export_data(self.doc(a)?.id, kind, comments, what != "comments").map_err(failed)?;
        crate::write_atomic(&target, &data)?;
        Ok(json!({"bytes":data.len(),"path":target.to_string_lossy()}))
    }
    pub(crate) fn doc_import_data(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let (n, repairs) = (doc.info.annotations.len(), doc.repair_log().len());
        let file = self.resolve(a.str("path")?, false)?;
        let edit =
            Edit::ImportData { name: file.file_name().unwrap_or_default().to_string_lossy().into_owned(), bytes: crate::read_input(&file)?.into() };
        let mut result = self.apply(a, edit)?;
        let current = self.doc(a)?;
        result["comments"] = json!(current.info.annotations.len() as i64 - n as i64);
        result["filled_fields"] = json!(current.form.iter().filter(|field| !field.value.is_empty()).count());
        result["import_repairs"] = current.repair_log().into_iter().skip(repairs).map(Value::String).collect();
        Ok(result)
    }
}
fn issue(i: &CalculationIssue) -> Value {
    use CalculationIssue::*;
    match i {
        Cycle { fields } => json!({"fields":fields,"issue":"cycle"}),
        MissingField { field } | RunsTooEarly { field } => {
            json!({"field":field,"issue":if matches!(i,MissingField{..}){"missing_field"}else{"runs_too_early"}})
        }
        BuiltNames => json!({"issue":"built_names"}),
        NotInOrder => json!({"issue":"not_in_order"}),
    }
}
fn earlier(a: &Args) -> Result<bool> {
    let m = a.opt_str("move")?.unwrap_or("earlier");
    if matches!(m, "earlier" | "later") { Ok(m == "earlier") } else { Err(bad(format!("move must be earlier or later, not {m:?}"))) }
}
fn position(i: i64) -> Option<usize> {
    usize::try_from(i).ok()?.checked_sub(1)
}

fn properties(a: &Args, doc: &crate::Document) -> Result<FieldProps> {
    use field_flags as ff;
    let own = |key| a.opt_str(key).map(|o| o.map(String::from));
    let mut props = FieldProps {
        name: own("name")?,
        tooltip: own("tooltip")?,
        required: a.opt_bool("required")?,
        locked: a.opt_bool("locked")?,
        multiline: a.opt_bool("multiline")?,
        read_only: a.opt_bool("read_only")?,
        options: string_list(a, "options")?,
        font_size: a.opt_num("font_size")?,
        calculate: a.get("calculate").map(calculate_arg).transpose()?,
        format: a.get("format").map(format_arg).transpose()?,
        validate: a.get("validate").map(validate_arg).transpose()?,
        appearance: a.get("appearance").map(look_arg).transpose()?.filter(|v| *v != Default::default()),
        default_value: own("default")?.map(|s| (!s.is_empty()).then_some(s)),
        ..FieldProps::default()
    };
    if let Some(size) = a.opt_int("max_length")? {
        let value = usize::try_from(size).map_err(|_| bad("max_length must be 0 (no limit) or more"))?;
        props.max_len = Some((value != 0).then_some(value));
    }
    if let Some(r) = a.opt_int("rotation")? {
        if !(0..=270).contains(&r) || r % 90 != 0 {
            return Err(bad(format!("rotation must be 0, 90, 180 or 270, not {r}")));
        }
        props.rotation = Some((0, r))
    }
    if let Some(style) = a.opt_str("check_style")? {
        props.check_style = Some(
            baya_pdf_engine::CheckStyle::ALL
                .into_iter()
                .find(|item| item.label().eq_ignore_ascii_case(style))
                .ok_or_else(|| bad(format!("unknown check style {style:?} (check, circle, cross, diamond, square, star)")))?,
        )
    }
    if let Some(align) = a.opt_str("align")? {
        props.quadding = Some(match align {
            "center" | "centre" => 1,
            "right" => 2,
            "left" => 0,
            _ => return Err(bad(format!("unknown alignment {align:?} (left, center, right)"))),
        })
    }
    if a.get("widget").is_some() && a.get("caption").is_none() && a.get("export_value").is_none() {
        return Err(bad("widget requires caption or export_value"));
    }
    let index = position(a.opt_int("widget")?.unwrap_or(1)).ok_or_else(|| bad("widget must be a positive 1-based index"))?;
    props.export_value = own("export_value")?.map(|v| (index, v));
    props.caption = own("caption")?.map(|v| (index, v));
    if a.get("rect").is_some() {
        let key = a.opt_str("field")?.ok_or_else(|| bad("rect applies to one field; use field instead of fields"))?;
        let f = doc.form.iter().find(|f| f.name == key).ok_or_else(|| missing(key))?;
        let p = f.widgets.first().and_then(|w| w.page).ok_or_else(|| failed(format!("{key} is not on a page")))?;
        let info = doc.info.pages.get(p).ok_or_else(|| failed(format!("{key} is on page {}, which could not be read", p + 1)))?;
        props.rect = Some((0, crate::comments::rect_to_user(info, rect(a)?)));
    }
    if let Some(flags) = a.get("flags") {
        for (name, value) in flags.as_object().ok_or_else(|| bad("flags must be an object of booleans"))? {
            let mut enabled = value.as_bool().ok_or_else(|| bad(format!("flags.{name} must be true or false")))?;
            let bit = match name.as_str() {
                "scroll" => {
                    enabled = !enabled;
                    ff::DO_NOT_SCROLL
                }
                "spell_check" => {
                    enabled = !enabled;
                    ff::DO_NOT_SPELL_CHECK
                }
                "password" => ff::PASSWORD,
                "file_select" => ff::FILE_SELECT,
                "editable" => ff::EDIT,
                "comb" => ff::COMB,
                "multi_select" => ff::MULTI_SELECT,
                "sort" => ff::SORT,
                "commit_immediately" => ff::COMMIT_ON_SEL_CHANGE,
                "rich_text" => ff::RICH_TEXT,
                "radios_in_unison" => ff::RADIOS_IN_UNISON,
                _ => return Err(bad(format!("unknown flag {name:?}"))),
            };
            props.flags.push((bit, enabled))
        }
    }
    Ok(props)
}
#[cfg(test)]
#[test]
fn numeric_controls_are_bounded_before_edit() {
    assert_eq!(position(0), None);
    assert_eq!(position(i64::MIN), None);
    assert!(rect(&Args(&json!({"rect":[0,0,10,"x",20]}))).is_err());
    assert!(rect(&Args(&json!({"rect":[0,0,10,1e100]}))).is_err());
    assert!(calculate_arg(&json!({"notation":"A+B","op":"sum","fields":["A"]})).is_err());
    for (label, op) in OPS {
        assert_eq!(calculate_arg(&json!({"op":label,"fields":["A"]})).unwrap(), Calculate::Simple { op, fields: vec!["A".into()] })
    }
}
