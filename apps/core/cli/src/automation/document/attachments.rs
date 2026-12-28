use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use lopdf::{
    Dictionary, Document, Object, ObjectId, Stream, decode_text_string, dictionary, text_string,
};
use serde::Deserialize;
use serde_json::{Value, json};

const TOOLS: &[&str] = &["attachment_add", "attachment_edit", "attachment_delete"];
const MAX_ATTACHMENTS: usize = 10_000;
const MAX_BYTES: usize = 128 * 1024 * 1024;

pub(crate) fn names() -> &'static [&'static str] {
    TOOLS
}

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let string = json!({"type":"string"});
    [
        ("attachment_add", "Embed a local file in the PDF.", Some("edit.attach"), json!({"doc":doc,"path":string,"name":string,"description":string}), &["doc", "path"][..]),
        ("attachment_edit", "Update the description of an embedded file.", None, json!({"doc":doc,"key":string,"name":string,"description":string}), &["doc", "description"]),
        ("attachment_delete", "Remove a document attachment by name.", None, json!({"doc":doc,"name":string}), &["doc", "name"]),
    ].into_iter().map(|(name, description, command, properties, required)| json!({
        "name":name, "description":description, "command":command, "read_only":false,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    #[serde(rename = "doc")]
    _doc: usize,
    path: String,
    name: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(rename = "doc")]
    _doc: usize,
    key: Option<String>,
    name: Option<String>,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    #[serde(rename = "doc")]
    _doc: usize,
    name: String,
}

pub(crate) struct Change {
    label: String,
    container: ObjectId,
    key: &'static str,
    before: Option<Object>,
    after: Option<Object>,
    created: Vec<(ObjectId, Object)>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        let container = pdf.get_dictionary_mut(self.container).map_err(explain)?;
        let value = if forward { &self.after } else { &self.before };
        if let Some(value) = value {
            container.set(self.key, value.clone());
        } else {
            container.remove(self.key.as_bytes());
        }
        if forward {
            pdf.objects.extend(self.created.iter().cloned());
        } else {
            for (id, _) in &self.created {
                pdf.objects.remove(id);
            }
        }
        Ok(())
    }
}

struct Entry {
    key: Object,
    file: Object,
}

type Entries = BTreeMap<Vec<u8>, Entry>;

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<(Value, Change), String> {
    let catalog = pdf
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(explain)?;
    let names = pdf
        .get_dictionary(catalog)
        .map_err(explain)?
        .get(b"Names")
        .ok()
        .cloned();
    let mut directory = match names.as_ref() {
        Some(Object::Null) | None => Dictionary::new(),
        Some(object) => pdf
            .dereference(object)
            .and_then(|(_, value)| value.as_dict())
            .map_err(explain)?
            .clone(),
    };
    let mut files = entries(pdf, directory.get(b"EmbeddedFiles").ok())?;
    let mut created = Vec::new();
    let (label, extras) = match name {
        "attachment_add" => {
            let args: Add = serde_json::from_value(args).map_err(explain)?;
            let path = Path::new(&args.path);
            let provided = args
                .name
                .as_deref()
                .or_else(|| path.file_name().and_then(|name| name.to_str()))
                .unwrap_or("attachment");
            let base = provided
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .ok_or("attachment name cannot be empty")?;
            if files.len() >= MAX_ATTACHMENTS {
                return Err("too many document attachments".into());
            }
            let used = files
                .values()
                .map(|entry| decode_text_string(&entry.key).map_err(explain))
                .collect::<Result<BTreeSet<_>, _>>()?;
            let mut unique = base.to_owned();
            for counter in 2..=MAX_ATTACHMENTS + 1 {
                if !used.contains(&unique) {
                    break;
                }
                unique = format!("{base} ({counter})");
            }
            let bytes = read(path)?;
            if bytes.len() > MAX_BYTES {
                return Err("attachment exceeds the supported size limit".into());
            }
            let stream_id = pdf.new_object_id();
            let file_id = pdf.new_object_id();
            let mut stream = Stream::new(
                dictionary! {"Type" => "EmbeddedFile", "Params" => dictionary!{"Size" => bytes.len() as i64}},
                bytes,
            );
            stream.compress().map_err(explain)?;
            let key = text_string(&unique);
            let mut file = dictionary! {"Type" => "Filespec", "F" => key.clone(), "UF" => key.clone(),
            "EF" => dictionary!{"F" => stream_id, "UF" => stream_id}};
            if let Some(description) = args.description.filter(|value| !value.is_empty()) {
                file.set("Desc", text_string(&description));
            }
            created.push((stream_id, Object::Stream(stream)));
            created.push((file_id, Object::Dictionary(file)));
            files.insert(
                key.as_str().map_err(explain)?.to_vec(),
                Entry {
                    key,
                    file: Object::Reference(file_id),
                },
            );
            (format!("Attach {provided}"), json!({"name":unique}))
        }
        "attachment_delete" => {
            let args: Delete = serde_json::from_value(args).map_err(explain)?;
            let index = find(pdf, &files, Some(&args.name), Some(&args.name))?;
            files.remove(&index);
            (format!("Delete attachment {}", args.name), json!({}))
        }
        "attachment_edit" => {
            let args: Edit = serde_json::from_value(args).map_err(explain)?;
            if args.key.is_some() == args.name.is_some() {
                return Err("Identify the attachment with either key or name".into());
            }
            let index = find(pdf, &files, args.key.as_deref(), args.name.as_deref())?;
            let entry = files.get_mut(&index).ok_or("attachment entry is missing")?;
            let (id, file) = pdf.dereference(&entry.file).map_err(explain)?;
            let file = file.as_dict().map_err(explain)?;
            if let Some(id) = id {
                let change = Change {
                    label: "Edit attachment description".into(),
                    container: id,
                    key: "Desc",
                    before: file.get(b"Desc").ok().cloned(),
                    after: (!args.description.is_empty()).then(|| text_string(&args.description)),
                    created,
                };
                change.apply(pdf, true)?;
                return Ok((json!({}), change));
            }
            let mut file = file.clone();
            if args.description.is_empty() {
                file.remove(b"Desc");
            } else {
                file.set("Desc", text_string(&args.description));
            }
            entry.file = Object::Dictionary(file);
            ("Edit attachment description".into(), json!({}))
        }
        _ => return Err(format!("unknown tool {name:?}")),
    };
    if files.is_empty() {
        directory.remove(b"EmbeddedFiles");
    } else {
        let flattened: Vec<_> = files
            .into_values()
            .flat_map(|entry| [entry.key, entry.file])
            .collect();
        directory.set("EmbeddedFiles", dictionary! {"Names" => flattened});
    }
    let change = Change {
        label,
        container: catalog,
        key: "Names",
        before: names,
        after: Some(Object::Dictionary(directory)),
        created,
    };
    change.apply(pdf, true)?;
    Ok((extras, change))
}

fn entries(pdf: &Document, root: Option<&Object>) -> Result<Entries, String> {
    let mut entries = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut pending: Vec<_> = root.into_iter().collect();
    let mut nodes = 0;
    while let Some(node) = pending.pop() {
        let (id, node) = pdf.dereference(node).map_err(explain)?;
        if matches!(node, Object::Null) {
            continue;
        }
        if let Some(id) = id
            && !seen.insert(id)
        {
            return Err("invalid embedded-file name tree: repeated node".into());
        }
        let node = node.as_dict().map_err(explain)?;
        nodes += 1;
        if nodes > MAX_ATTACHMENTS || node.has(b"Kids") && node.has(b"Names") {
            return Err("invalid or oversized embedded-file name tree".into());
        }
        if let Ok(kids) = node.get(b"Kids") {
            let children = pdf
                .dereference(kids)
                .and_then(|(_, object)| object.as_array())
                .map_err(explain)?;
            if pending.len() + nodes + children.len() > MAX_ATTACHMENTS {
                return Err("embedded-file name tree is too large".into());
            }
            pending.extend(children);
        }
        if let Ok(names) = node.get(b"Names") {
            let names = pdf
                .dereference(names)
                .and_then(|(_, object)| object.as_array())
                .map_err(explain)?;
            let (pairs, remainder) = names.as_chunks::<2>();
            if !remainder.is_empty() || entries.len() + pairs.len() > MAX_ATTACHMENTS {
                return Err("invalid or oversized embedded-file name array".into());
            }
            for [key, file] in pairs {
                let key = pdf.dereference(key).map_err(explain)?.1;
                let raw = key.as_str().map_err(explain)?.to_vec();
                decode_text_string(key).map_err(explain)?;
                if entries
                    .insert(
                        raw,
                        Entry {
                            key: key.clone(),
                            file: file.clone(),
                        },
                    )
                    .is_some()
                {
                    return Err("duplicate key in embedded-file name tree".into());
                }
            }
        }
    }
    Ok(entries)
}

fn file_name(pdf: &Document, entry: &Entry) -> Result<String, String> {
    let file = pdf
        .dereference(&entry.file)
        .and_then(|(_, value)| value.as_dict())
        .map_err(explain)?;
    let value = file
        .get(b"UF")
        .or_else(|_| file.get(b"F"))
        .unwrap_or(&entry.key);
    decode_text_string(pdf.dereference(value).map_err(explain)?.1).map_err(explain)
}

fn find(
    pdf: &Document,
    entries: &Entries,
    key: Option<&str>,
    name: Option<&str>,
) -> Result<Vec<u8>, String> {
    if let Some(key) = key {
        for (raw, entry) in entries {
            if decode_text_string(&entry.key).map_err(explain)? == key {
                return Ok(raw.clone());
            }
        }
    }
    if let Some(name) = name {
        let mut found = None;
        for (raw, entry) in entries {
            if file_name(pdf, entry)? == name && found.replace(raw).is_some() {
                return Err(format!(
                    "more than one attachment is named {name}; use its key"
                ));
            }
        }
        if let Some(raw) = found {
            return Ok(raw.clone());
        }
    }
    let identifier = key.or(name).ok_or("pass an attachment key or name")?;
    Err(format!("there is no attachment named {identifier}"))
}

pub(crate) fn list(pdf: &Document) -> Result<Vec<Value>, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let Ok(names) = catalog.get(b"Names") else {
        return Ok(Vec::new());
    };
    if matches!(names, Object::Null) {
        return Ok(Vec::new());
    }
    let names = pdf
        .dereference(names)
        .and_then(|(_, value)| value.as_dict())
        .map_err(explain)?;
    let mut remaining = MAX_BYTES;
    let mut attachments = Vec::new();
    for entry in entries(pdf, names.get(b"EmbeddedFiles").ok())?.into_values() {
        let file = pdf
            .dereference(&entry.file)
            .and_then(|(_, value)| value.as_dict())
            .map_err(explain)?;
        let description = file
            .get(b"Desc")
            .ok()
            .and_then(|object| pdf.dereference(object).ok())
            .and_then(|(_, object)| decode_text_string(object).ok());
        let media = file
            .get(b"EF")
            .ok()
            .and_then(|object| pdf.dereference(object).ok())
            .and_then(|(_, object)| object.as_dict().ok())
            .and_then(|dictionary| dictionary.get(b"UF").or_else(|_| dictionary.get(b"F")).ok())
            .and_then(|object| pdf.dereference(object).ok())
            .and_then(|(_, object)| object.as_stream().ok());
        let size = if let Some(stream) = media {
            let size = stream
                .get_plain_content_with_limit(remaining)
                .map_err(explain)?
                .len();
            remaining = remaining
                .checked_sub(size)
                .ok_or("embedded file bytes exceed the listing budget")?;
            Some(size)
        } else {
            None
        };
        attachments.push(json!({
            "key":decode_text_string(&entry.key).map_err(explain)?,
            "name":file_name(pdf, &entry)?,
            "description":description,"size":size,"declared_size":null
        }));
    }
    Ok(attachments)
}

fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}
