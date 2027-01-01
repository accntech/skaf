//! Bounded interchange of field values and supported XFDF annotations.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use lopdf::{
    Document, Object, ObjectId, decode_text_string, dictionary, text_string, xref::XrefType,
};
use quick_xml::{
    Reader, XmlVersion,
    escape::escape,
    events::{BytesStart, Event},
};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_FIELDS: usize = 10_000;
type Fields = Vec<(String, Vec<String>)>;

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string"});
    [
        ("doc_export_data","Save field or annotation data in a supported exchange format.",None,json!(["doc","path"]),
            json!({"doc":id,"path":text,"what":{"type":"string","enum":["all","comments","fields"]}})),
        ("doc_import_data","Apply matching form data and supported annotations from a file.",None,json!(["doc","path"]),
            json!({"doc":id,"path":text})),
        ("form_merge_data","Combine field records from separate files into a delimited table.",Some("form.merge_data"),json!(["paths","path"]),
            json!({"path":text,"paths":{"type":"array","minItems":1,"items":text}})),
        ("form_focus","Process a focus or blur event for a field widget.",None,json!(["doc","field","event"]),
            json!({"doc":id,"field":text,"event":{"type":"string","enum":["enter","exit"]},"widget":id})),
    ].into_iter().map(|(name,description,command,required,properties)| json!({
        "name":name,"description":description,"command":command,"read_only":false,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    doc: usize,
    path: PathBuf,
    what: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    doc: usize,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Merge {
    paths: Vec<PathBuf>,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Focus {
    #[serde(rename = "doc")]
    _doc: usize,
    field: String,
    event: String,
    widget: Option<usize>,
}

struct Data {
    fields: Fields,
    annots: Vec<Markup>,
}

struct Markup {
    page: u32,
    name: Option<String>,
    xml: String,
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

pub(crate) fn export(
    pdf: &Document,
    name: &str,
    args: Value,
    write: impl FnOnce(&Path, &[u8]) -> Result<PathBuf, String>,
) -> Result<Value, String> {
    let args: Export = decode(args)?;
    let format = extension(&args.path);
    let (fields, comments) = match args.what.as_deref().unwrap_or("all") {
        "all" => (true, true),
        "fields" => (true, false),
        "comments" => (false, true),
        _ => return Err("unknown form data selection".into()),
    };
    let (values, kinds) = if fields {
        export_fields(pdf)?
    } else {
        (Vec::new(), BTreeSet::new())
    };
    let mut annotations = String::new();
    if comments {
        if !matches!(format.as_str(), "xfdf" | "fdf") {
            return Err("comments require .xfdf or .fdf; select fields for other formats".into());
        }
        let result = crate::automation::annotations::comments::list(pdf, json!({"doc":args.doc}))?;
        let choices = result["comments"]
            .as_array()
            .ok_or("invalid comment list")?;
        if !choices.is_empty() {
            if format == "fdf" {
                return Err("FDF comment export is unsupported; use XFDF".into());
            }
            let selection = choices
                .iter()
                .map(|comment| json!([comment["page"], comment["index"]]))
                .collect::<Vec<_>>();
            let data = crate::automation::annotations::comments::copy(
                pdf,
                name,
                json!({"doc":args.doc,"comments":selection}),
            )?;
            annotations = data["xfdf"]
                .as_str()
                .and_then(|xml| {
                    xml.split_once("<annots>")
                        .and_then(|(_, tail)| tail.split_once("</annots>"))
                })
                .map(|(annots, _)| annots.to_owned())
                .ok_or("invalid XFDF comments")?;
        }
    }
    let bytes = match format.as_str() {
        "xfdf" => write_xfdf(name, &values, &annotations, fields, comments)?.into_bytes(),
        "fdf" => write_fdf(name, &values, &kinds, fields, comments)?,
        "xml" => write_plain_xml(&values)?.into_bytes(),
        "csv" | "txt" => {
            let keys = values
                .iter()
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            table(&keys, &[values], if format == "csv" { ',' } else { '\t' })?.into_bytes()
        }
        "xdp" => return Err("XDP data requires an XFA form provider".into()),
        _ => return Err("expected .xfdf, .fdf, .xml, .xdp, .csv or .txt output".into()),
    };
    if bytes.len() > MAX_BYTES {
        return Err("form data exceeds the export size limit".into());
    }
    let path = write(&args.path, &bytes)?;
    Ok(json!({"path":path,"bytes":bytes.len()}))
}

fn export_fields(pdf: &Document) -> Result<(Fields, BTreeSet<String>), String> {
    let entries = crate::automation::forms::list(pdf)?;
    let mut fields = Vec::new();
    let mut buttons = BTreeSet::new();
    for entry in entries {
        let name = entry["name"]
            .as_str()
            .ok_or("missing field name")?
            .to_owned();
        let value = match entry["type"].as_str() {
            Some("checkbox") => {
                buttons.insert(name.clone());
                vec![if entry["value"] == true {
                    entry["export_values"][0]
                        .as_str()
                        .ok_or("checkbox export state is missing")?
                        .into()
                } else {
                    "Off".into()
                }]
            }
            Some("button" | "signature") => continue,
            Some("radio") => {
                buttons.insert(name.clone());
                vec![entry["value"].as_str().unwrap_or("Off").into()]
            }
            _ => match &entry["value"] {
                Value::Array(array) => array
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                Value::String(text) => vec![text.clone()],
                _ => Vec::new(),
            },
        };
        fields.push((name, value));
    }
    Ok((fields, buttons))
}

fn write_xfdf(
    name: &str,
    fields: &Fields,
    annotations: &str,
    emit_fields: bool,
    emit_comments: bool,
) -> Result<String, String> {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n",
    );
    if emit_comments {
        xml.push_str("<annots>\n");
        xml.push_str(annotations.trim_start_matches('\n'));
        xml.push_str("</annots>\n");
    }
    if emit_fields {
        xml.push_str("<fields>\n");
        for (name, values) in fields {
            write!(xml, "<field name=\"{}\">", escape(name)).map_err(explain)?;
            for value in values {
                write!(xml, "<value>{}</value>", escape(value)).map_err(explain)?;
            }
            xml.push_str("</field>\n");
        }
        xml.push_str("</fields>\n");
    }
    writeln!(xml, "<f href=\"{}\"/>\n</xfdf>", escape(name)).map_err(explain)?;
    Ok(xml)
}

fn write_fdf(
    name: &str,
    fields: &Fields,
    buttons: &BTreeSet<String>,
    emit_fields: bool,
    emit_comments: bool,
) -> Result<Vec<u8>, String> {
    let mut data = dictionary! {"F"=>text_string(name)};
    if emit_fields {
        let entries = fields
            .iter()
            .map(|(key, values)| {
                let stored = if buttons.contains(key) {
                    Object::Name(
                        values
                            .first()
                            .map_or(b"Off".to_vec(), |value| value.as_bytes().to_vec()),
                    )
                } else {
                    match values.as_slice() {
                        [] => text_string(""),
                        [only] => text_string(only),
                        _ => Object::Array(values.iter().map(|value| text_string(value)).collect()),
                    }
                };
                Object::Dictionary(dictionary! {"T"=>text_string(key),"V"=>stored})
            })
            .collect::<Vec<_>>();
        data.set("Fields", entries);
    }
    if emit_comments {
        data.set("Annots", Vec::<Object>::new());
    }
    let mut document = Document::with_version("1.2");
    document.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
    let id = document.add_object(dictionary! {"FDF"=>data});
    document.trailer.set("Root", id);
    let mut bytes = crate::automation::document::assembly::encode(&mut document)?;
    if bytes.starts_with(b"%PDF-") {
        bytes[1] = b'F';
    }
    Ok(bytes)
}

fn write_plain_xml(fields: &Fields) -> Result<String, String> {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fields xmlns:xfdf=\"http://ns.adobe.com/xfdf-transition/\">\n",
    );
    for (name, values) in fields {
        let mut safe = String::new();
        for (index, c) in name.chars().enumerate() {
            safe.push(
                if c.is_ascii_alphabetic()
                    || c == '_'
                    || index > 0 && (c.is_ascii_digit() || matches!(c, '-' | '.'))
                {
                    c
                } else {
                    '_'
                },
            );
        }
        if safe.is_empty() {
            safe.push('_');
        }
        write!(xml, "<{safe}").map_err(explain)?;
        if safe != *name {
            write!(xml, " xfdf:original=\"{}\"", escape(name)).map_err(explain)?;
        }
        writeln!(xml, ">{}</{safe}>", escape(values.join(", "))).map_err(explain)?;
    }
    xml.push_str("</fields>\n");
    Ok(xml)
}

fn decode<T: serde::de::DeserializeOwned>(arg: Value) -> Result<T, String> {
    serde_json::from_value(arg).map_err(explain)
}

fn explain(err: impl std::fmt::Display) -> String {
    err.to_string()
}
fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|part| part.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(crate) fn import(
    pdf: &mut Document,
    args: Value,
    read: impl FnOnce(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Value, Change), String> {
    let args: Import = decode(args)?;
    let mut data = parse_data(&args.path, &read(&args.path)?)?;
    let field_values = crate::automation::forms::list(pdf)?;
    let mut inventory = BTreeMap::new();
    for field in &field_values {
        let name = field["name"].as_str().ok_or("missing field name")?;
        if inventory.insert(name, field).is_some() {
            return Err(format!("ambiguous field name {name:?}"));
        }
    }
    let mut update = BTreeMap::new();
    for (name, values) in data.fields {
        let Some(field) = inventory.get(name.as_str()) else {
            continue;
        };
        let Some(first) = values.first().filter(|value| !value.is_empty()) else {
            continue;
        };
        let value = match field["type"].as_str() {
            Some("checkbox" | "radio") if first == "Off" => continue,
            Some("checkbox" | "radio" | "text" | "combo") if values.len() == 1 => json!(first),
            Some("list") if field["multi_select"] == true => {
                if values.len() == 1
                    && !field["options"].as_array().is_some_and(|options| {
                        options.iter().any(|option| option["value"] == *first)
                    })
                {
                    json!(first.split(", ").collect::<Vec<_>>())
                } else {
                    json!(values)
                }
            }
            Some("list") if values.len() == 1 => json!(first),
            _ => return Err(format!("unsupported import value for field {name:?}")),
        };
        if update.insert(name.clone(), value).is_some() {
            return Err(format!("duplicate data for field {name:?}"));
        }
    }
    if update.is_empty() && data.annots.is_empty() {
        return Err("No form field matches the imported data".into());
    }
    let mut working = pdf.clone();
    let filled = update.len();
    if filled > 0 {
        crate::automation::forms::change(
            "form_fill",
            &mut working,
            json!({"doc":args.doc,"values":update}),
        )?;
    }
    let comments = import_annots(&mut working, args.doc, &mut data.annots)?;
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
    let label = format!(
        "Import {}",
        args.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("form data")
    );
    let change = Change {
        label,
        objects,
        max_id: working.max_id,
    };
    change.apply(pdf, true)?;
    Ok((
        json!({"comments":comments,"filled_fields":filled,"import_repairs":[]}),
        change,
    ))
}

fn import_annots(
    pdf: &mut Document,
    doc: usize,
    annotations: &mut Vec<Markup>,
) -> Result<usize, String> {
    let mut used = BTreeSet::new();
    for value in pdf.objects.values() {
        if let Some(id) = value
            .as_dict()
            .ok()
            .and_then(|d| d.get(b"NM").ok())
            .and_then(object_text)
        {
            used.insert(id);
        }
    }
    let mut pages = BTreeMap::<u32, Vec<Markup>>::new();
    for entry in annotations.drain(..) {
        if entry.name.as_ref().is_none_or(|id| used.insert(id.clone())) {
            pages.entry(entry.page).or_default().push(entry);
        }
    }
    let mut count = 0;
    for (page, entries) in pages {
        let xml = entries
            .iter()
            .map(|entry| entry.xml.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let xml =
            format!("<xfdf xmlns=\"http://ns.adobe.com/xfdf/\"><annots>{xml}</annots></xfdf>");
        let previous_id = pdf.max_id;
        crate::automation::annotations::comments::change(
            "comments_paste",
            pdf,
            json!({"doc":doc,"page":page,"xfdf":xml}),
        )?;
        let ids = pdf
            .objects
            .range((previous_id.saturating_add(1), 0)..)
            .filter_map(|(&id, object)| {
                let dictionary = object.as_dict().ok()?;
                dictionary.has(b"NM").then_some(id)
            })
            .collect::<Vec<_>>();
        if ids.len() != entries.len() {
            return Err("unable to identify imported annotations".into());
        }
        for (id, entry) in ids.into_iter().zip(entries) {
            if let Some(name) = entry.name {
                pdf.get_dictionary_mut(id)
                    .map_err(explain)?
                    .set("NM", text_string(&name));
            }
            count += 1;
        }
    }
    Ok(count)
}

pub(crate) fn focus(pdf: &Document, args: Value) -> Result<Value, String> {
    let args: Focus = decode(args)?;
    let trigger: &[u8] = match args.event.as_str() {
        "enter" => b"Fo",
        "exit" => b"Bl",
        _ => return Err("focus event must be enter or exit".into()),
    };
    let fields = crate::automation::forms::list(pdf)?;
    let mut matches = fields.iter().filter(|field| field["name"] == args.field);
    let field = matches.next().ok_or_else(|| {
        format!(
            "unknown field {:?}. Use form_fields to list names",
            args.field
        )
    })?;
    if matches.next().is_some() {
        return Err("ambiguous field name".into());
    }
    let marker = field["field_id"]
        .as_u64()
        .ok_or("missing field identifier")?;
    let id = ((marker >> 16) as u32, marker as u16);
    let root = pdf.get_dictionary(id).map_err(explain)?;
    let mut widgets = Vec::new();
    if root.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget") {
        widgets.push(root);
    }
    if let Some(children) = root
        .get(b"Kids")
        .ok()
        .and_then(|o| deref(pdf, o))
        .and_then(|o| o.as_array().ok())
    {
        for child in children {
            let candidate = deref(pdf, child)
                .and_then(|o| o.as_dict().ok())
                .ok_or("invalid widget reference")?;
            if candidate.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget")
                && !candidate.has(b"T")
            {
                widgets.push(candidate);
            }
        }
    }
    let index = args.widget.unwrap_or(1);
    let selected = index
        .checked_sub(1)
        .and_then(|index| widgets.get(index))
        .ok_or_else(|| format!("widget must be 1 to {} for {:?}", widgets.len(), args.field))?;
    for dictionary in [root, *selected] {
        if dictionary
            .get(b"AA")
            .ok()
            .and_then(|o| deref(pdf, o))
            .and_then(|o| o.as_dict().ok())
            .is_some_and(|actions| actions.has(trigger))
        {
            return Err("focus actions require the PDF action provider".into());
        }
    }
    Ok(json!({"alerts":[],"changed":false,"console":[],"errors":[],"requests":[]}))
}

pub(crate) fn merge(
    args: Value,
    mut read: impl FnMut(&Path) -> Result<Vec<u8>, String>,
    write: impl FnOnce(&Path, &[u8]) -> Result<PathBuf, String>,
) -> Result<Value, String> {
    let args: Merge = decode(args)?;
    if args.paths.is_empty() || args.paths.len() > 1000 {
        return Err("provide between 1 and 1000 input files".into());
    }
    let delimiter = match extension(&args.path).as_str() {
        "csv" => ',',
        "txt" => '\t',
        _ => return Err("merged form data output must be .csv or .txt".into()),
    };
    let mut rows = Vec::new();
    let mut headers = Vec::new();
    let mut used = BTreeSet::new();
    let mut budget = 32 * 1024 * 1024usize;
    for path in args.paths {
        let bytes = read(&path)?;
        budget = budget
            .checked_sub(bytes.len())
            .ok_or("form merge inputs exceed the size limit")?;
        let data =
            parse_data(&path, &bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        for (name, _) in &data.fields {
            if used.insert(name.clone()) {
                headers.push(name.clone());
            }
        }
        if headers.len() > MAX_FIELDS {
            return Err("too many merged field columns".into());
        }
        rows.push(data.fields);
    }
    let csv = table(&headers, &rows, delimiter)?;
    let output = write(&args.path, csv.as_bytes())?;
    Ok(json!({"columns":headers.len(),"rows":rows.len(),"path":output}))
}

fn deref<'a>(pdf: &'a Document, object: &'a Object) -> Option<&'a Object> {
    pdf.dereference(object).ok().map(|(_, value)| value)
}

fn parse_data(path: &Path, bytes: &[u8]) -> Result<Data, String> {
    if bytes.len() > MAX_BYTES {
        return Err("form data exceeds the input size limit".into());
    }
    if bytes.starts_with(b"%FDF-") {
        return parse_fdf(bytes);
    }
    let text = std::str::from_utf8(bytes)
        .map_err(explain)?
        .trim_start_matches('\u{feff}');
    if text.trim_start().starts_with('<') {
        return parse_xml(text);
    }
    let delimiter = match extension(path).as_str() {
        "txt"
            if text
                .lines()
                .next()
                .is_some_and(|header| header.contains('\t')) =>
        {
            '\t'
        }
        "txt" | "csv" => ',',
        _ => return Err("expected XFDF, FDF, XML or delimited form data".into()),
    };
    Ok(Data {
        fields: parse_delimited(text, delimiter)?,
        annots: Vec::new(),
    })
}

fn object_text(object: &Object) -> Option<String> {
    decode_text_string(object).ok().or_else(|| {
        object
            .as_name()
            .ok()
            .map(|name| String::from_utf8_lossy(name).into_owned())
    })
}

fn parse_fdf(bytes: &[u8]) -> Result<Data, String> {
    let mut adjusted = bytes.to_owned();
    adjusted[1] = b'P';
    let pdf = Document::load_mem(&adjusted).map_err(explain)?;
    if pdf.is_encrypted() {
        return Err("encrypted FDF is unsupported".into());
    }
    let top = pdf.catalog().map_err(explain)?;
    let data = deref(&pdf, top.get(b"FDF").map_err(explain)?)
        .ok_or("invalid FDF data reference")?
        .as_dict()
        .map_err(explain)?;
    if data
        .get(b"Annots")
        .ok()
        .and_then(|object| deref(&pdf, object))
        .and_then(|object| object.as_array().ok())
        .is_some_and(|items| !items.is_empty())
    {
        return Err("FDF comment import is unsupported; use XFDF".into());
    }
    let roots = data
        .get(b"Fields")
        .ok()
        .and_then(|object| deref(&pdf, object))
        .map(Object::as_array)
        .transpose()
        .map_err(explain)?;
    let mut todo = roots
        .into_iter()
        .flatten()
        .rev()
        .map(|object| (object, String::new(), 0))
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    let mut count = 0;
    while let Some((object, prefix, depth)) = todo.pop() {
        count += 1;
        if count > MAX_FIELDS || depth > 32 {
            return Err("FDF field tree exceeds the supported limits".into());
        }
        let field = deref(&pdf, object)
            .ok_or("invalid FDF field reference")?
            .as_dict()
            .map_err(explain)?;
        let tail = field
            .get(b"T")
            .ok()
            .and_then(|value| deref(&pdf, value))
            .and_then(object_text)
            .ok_or("FDF field has no name")?;
        let key = if prefix.is_empty() {
            tail
        } else {
            format!("{prefix}.{tail}")
        };
        if let Ok(raw) = field.get(b"V") {
            let value = deref(&pdf, raw).ok_or("invalid FDF value reference")?;
            let values = match value {
                Object::Array(items) => items
                    .iter()
                    .map(|o| {
                        deref(&pdf, o)
                            .and_then(object_text)
                            .ok_or("invalid FDF array value")
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                Object::Null => Vec::new(),
                _ => vec![object_text(value).ok_or("invalid FDF value")?],
            };
            result.push((key.clone(), values));
        }
        if let Some(children) = field
            .get(b"Kids")
            .ok()
            .and_then(|value| deref(&pdf, value))
            .map(Object::as_array)
            .transpose()
            .map_err(explain)?
        {
            if todo.len() + children.len() > MAX_FIELDS {
                return Err("too many FDF fields".into());
            }
            todo.extend(
                children
                    .iter()
                    .rev()
                    .map(|child| (child, key.clone(), depth + 1)),
            );
        }
    }
    Ok(Data {
        fields: result,
        annots: Vec::new(),
    })
}

struct Element {
    tag: String,
    attributes: BTreeMap<String, String>,
    text: String,
    children: Vec<Element>,
    start: usize,
    end: usize,
}

fn element(
    _reader: &Reader<&[u8]>,
    event: &BytesStart<'_>,
    start: usize,
    end: usize,
) -> Result<Element, String> {
    let tag = event.local_name().as_ref().to_owned();
    let attributes = event
        .attributes()
        .map(|attribute| {
            let attribute = attribute.map_err(explain)?;
            let key = attribute.key.as_ref().to_owned();
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(explain)?;
            Ok((key, value.into_owned()))
        })
        .collect::<Result<_, String>>()?;
    Ok(Element {
        tag,
        attributes,
        text: String::new(),
        children: Vec::new(),
        start,
        end,
    })
}

fn push_element(
    stack: &mut [Element],
    root: &mut Option<Element>,
    node: Element,
) -> Result<(), String> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.replace(node).is_some() {
        return Err("form data contains multiple XML roots".into());
    }
    Ok(())
}

fn parse_xml(xml: &str) -> Result<Data, String> {
    let mut reader = Reader::from_str(xml);
    let mut stack = Vec::<Element>::new();
    let mut root = None;
    let mut count = 0;
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(explain)?;
        let end = reader.buffer_position() as usize;
        match event {
            Event::Start(node) => {
                count += 1;
                if stack.len() > 32 || count > 50_000 {
                    return Err("XML form data structure exceeds the supported limits".into());
                }
                stack.push(element(&reader, &node, start, end)?);
            }
            Event::Empty(node) => {
                count += 1;
                if count > 50_000 {
                    return Err("too many XML nodes in form data".into());
                }
                let node = element(&reader, &node, start, end)?;
                push_element(&mut stack, &mut root, node)?;
            }
            Event::End(_) => {
                let mut node = stack.pop().ok_or("unexpected end of XML element")?;
                node.end = end;
                push_element(&mut stack, &mut root, node)?;
            }
            Event::Text(value) => {
                let text = value.xml_content(XmlVersion::Implicit1_0);
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(&text);
                } else if !text.trim().is_empty() {
                    return Err("unexpected XML text outside the root".into());
                }
            }
            Event::CData(value) => {
                stack
                    .last_mut()
                    .ok_or("CDATA outside the XML root")?
                    .text
                    .push_str(&value.xml_content(XmlVersion::Implicit1_0));
            }
            Event::GeneralRef(entity) => {
                let value = if let Some(value) = entity.resolve_char_ref().map_err(explain)? {
                    value
                } else {
                    match entity.xml_content(XmlVersion::Implicit1_0).as_ref() {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => return Err("unsupported XML entity".into()),
                    }
                };
                stack
                    .last_mut()
                    .ok_or("entity outside the XML root")?
                    .text
                    .push(value);
            }
            Event::DocType(_) => return Err("XML document types are unsupported".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err("unclosed XML element".into());
    }
    let root = root.ok_or("missing XML form data root")?;
    let mut fields = Vec::new();
    let mut annots = Vec::new();
    match root.tag.as_str() {
        "xfdf" => {
            for child in root.children {
                match child.tag.as_str() {
                    "fields" => {
                        for field in &child.children {
                            xml_fields(field, "", &mut fields)?;
                        }
                    }
                    "annots" => {
                        for annotation in child.children {
                            let page = annotation
                                .attributes
                                .get("page")
                                .ok_or("XFDF annotation has no page number")?
                                .parse::<u32>()
                                .map_err(explain)?
                                .checked_add(1)
                                .ok_or("invalid XFDF page number")?;
                            let text = xml
                                .get(annotation.start..annotation.end)
                                .ok_or("invalid XFDF annotation bounds")?
                                .to_owned();
                            annots.push(Markup {
                                page,
                                name: annotation.attributes.get("name").cloned(),
                                xml: text,
                            });
                        }
                    }
                    "f" | "ids" => {}
                    _ => return Err(format!("unsupported XFDF element {:?}", child.tag)),
                }
            }
        }
        "xdp" => return Err("XDP data requires an XFA form provider".into()),
        _ => {
            for child in &root.children {
                plain_fields(child, "", &mut fields);
            }
        }
    }
    if fields.len() > MAX_FIELDS || annots.len() > 2000 {
        return Err("too many fields or annotations in form data".into());
    }
    Ok(Data { fields, annots })
}

fn xml_fields(element: &Element, parent: &str, fields: &mut Fields) -> Result<(), String> {
    if element.tag != "field" {
        return Err("expected XFDF field element".into());
    }
    let label = element
        .attributes
        .get("name")
        .ok_or("XFDF field has no name")?;
    let full = if parent.is_empty() {
        label.clone()
    } else {
        format!("{parent}.{label}")
    };
    let mut values = Vec::new();
    let mut has_children = false;
    for child in &element.children {
        match child.tag.as_str() {
            "field" => {
                xml_fields(child, &full, fields)?;
                has_children = true;
            }
            "value" if child.children.is_empty() => values.push(child.text.clone()),
            _ => return Err("unsupported XFDF field value".into()),
        }
    }
    if !has_children || !values.is_empty() {
        fields.push((full, values));
    }
    Ok(())
}

fn plain_fields(element: &Element, parent: &str, fields: &mut Fields) {
    let label = element
        .attributes
        .get("xfdf:original")
        .unwrap_or(&element.tag);
    let name = if parent.is_empty() {
        label.clone()
    } else {
        format!("{parent}.{label}")
    };
    if element.children.is_empty() {
        fields.push((name, vec![element.text.clone()]));
    } else {
        for child in &element.children {
            plain_fields(child, &name, fields);
        }
    }
}

enum DelimitedCell {
    Unquoted,
    Quoted,
    ClosedQuote,
}

fn parse_delimited(text: &str, separator: char) -> Result<Fields, String> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut cell = String::new();
    let mut chars = text.chars().peekable();
    let mut phase = DelimitedCell::Unquoted;
    while let Some(ch) = chars.next() {
        match (&phase, ch) {
            (DelimitedCell::Quoted, '"') if chars.next_if_eq(&'"').is_some() => {
                cell.push('"');
            }
            (DelimitedCell::Quoted, '"') => phase = DelimitedCell::ClosedQuote,
            (DelimitedCell::Quoted, _) => cell.push(ch),
            (_, ch) if ch == separator => {
                record.push(std::mem::take(&mut cell));
                if record.len() > MAX_FIELDS {
                    return Err("too many form data columns".into());
                }
                phase = DelimitedCell::Unquoted;
            }
            (_, '\r' | '\n') => {
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                record.push(std::mem::take(&mut cell));
                records.push(std::mem::take(&mut record));
                if records.len() == 2 {
                    break;
                }
                phase = DelimitedCell::Unquoted;
            }
            (DelimitedCell::Unquoted, '"') if cell.is_empty() => phase = DelimitedCell::Quoted,
            (DelimitedCell::ClosedQuote, _) | (DelimitedCell::Unquoted, '"') => {
                return Err("invalid quoting in form data".into());
            }
            (DelimitedCell::Unquoted, _) => cell.push(ch),
        }
    }
    if matches!(phase, DelimitedCell::Quoted) {
        return Err("unterminated quote in form data".into());
    }
    if records.len() == 1
        && (!record.is_empty() || !cell.is_empty() || matches!(phase, DelimitedCell::ClosedQuote))
    {
        record.push(cell);
        records.push(record);
    }
    let [header, values] = records.as_slice() else {
        return Err("delimited form data requires a header and a value row".into());
    };
    Ok(header
        .iter()
        .enumerate()
        .map(|(i, key)| (key.clone(), values.get(i).cloned().into_iter().collect()))
        .collect())
}

fn table(headers: &[String], rows: &[Fields], separator: char) -> Result<String, String> {
    fn add_cell(out: &mut String, cell: &str, separator: char, empty_quoted: bool) {
        if cell.contains([separator, '"', '\r', '\n']) || cell.is_empty() && empty_quoted {
            out.push('"');
            for ch in cell.chars() {
                out.push(ch);
                if ch == '"' {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(cell);
        }
    }
    let mut output = String::new();
    for (index, key) in headers.iter().enumerate() {
        if index > 0 {
            output.push(separator);
        }
        add_cell(&mut output, key, separator, false);
    }
    output.push('\n');
    for row in rows {
        let index = row
            .iter()
            .map(|(key, values)| (key, values))
            .collect::<BTreeMap<_, _>>();
        for (position, key) in headers.iter().enumerate() {
            if position > 0 {
                output.push(separator);
            }
            if let Some(values) = index.get(key) {
                let cell = values.join(", ");
                add_cell(
                    &mut output,
                    &cell,
                    separator,
                    headers.len() == 1 || rows.len() == 1,
                );
            }
            if output.len() > MAX_BYTES {
                return Err("form data output exceeds size limit".into());
            }
        }
        output.push('\n');
    }
    Ok(output)
}
