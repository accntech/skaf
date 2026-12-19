//! File-based PDF actions and measurements on the standalone document model.
mod links;
mod placements;
mod strips;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document, Object, ObjectId, text_string, xref::XrefType};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_FILES: usize = 1000;
const MAX_OUTPUT_BYTES: usize = 512 * 1024 * 1024;

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let text = json!({"type":"string"});
    let object = json!({"type":"object"});
    let mut optimizer = json!({
        "doc":doc,"path":text,"preset":{"type":"string","enum":["standard","mobile"]},
        "compatibility":{"type":"string","enum":["retain","1.4","1.5","1.6","1.7","2.0"]},
        "flate_predictor":{"type":"string","enum":["off","png","auto"]},
        "color":object,"gray":object,"mono":object,
        "discard":{"type":"array","items":text},"target_bytes":doc
    });
    for key in [
        "discard_alternate_images",
        "discard_external_refs",
        "discard_form_actions",
        "discard_print_settings",
        "discard_search_index",
        "discard_tags",
        "discard_thumbnails",
        "flate_unencoded",
        "lzw_to_flate",
        "merge_fragments",
        "object_streams",
        "remove_invalid_links",
        "remove_unreferenced_dests",
    ] {
        optimizer[key] = json!({"type":"boolean"});
    }
    [
        ("action_list", "List the available batch recipes and steps.", "actions.wizard", true, json!([]), json!({})),
        ("action_run", "Apply a batch recipe or steps to PDF files.", "actions.wizard", false,
         json!(["paths","folder"]),
         json!({"action":text,"folder":text,"paths":{"type":"array","minItems":1,"items":text},
                "steps":{"type":"array","items":{"type":"object","required":["step"],"properties":{"step":text,"arg":text}}}})),
        ("doc_audit_space", "Estimate how the PDF storage is allocated.", "optimize.advanced", true, json!(["doc"]), json!({"doc":doc})),
        ("doc_optimize", "Write a PDF copy with selected storage optimizations.", "optimize.advanced", false, json!(["doc","path"]), optimizer),
    ].into_iter().map(|(name,description,command,read_only,required,properties)| json!({
        "name":name,"description":description,"command":command,"read_only":read_only,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

#[derive(Clone, Deserialize)]
struct Step {
    step: String,
    arg: Option<String>,
}

type RecipeStep = (&'static str, Option<&'static str>);

struct Recipe {
    name: &'static str,
    description: &'static str,
    steps: &'static [RecipeStep],
}

const RECIPES: &[Recipe] = &[
    Recipe {
        name: "Prepare for Distribution",
        description: "Clean hidden document data and embed annotation and field appearances.",
        steps: &[
            ("remove_hidden_information", None),
            ("flatten_comments", None),
            ("flatten_fields", None),
        ],
    },
    Recipe {
        name: "Optimize Scanned Documents",
        description: "Add searchable text before trying to reduce storage.",
        steps: &[("recognize_text", None), ("reduce_file_size", None)],
    },
    Recipe {
        name: "Add Page Numbers",
        description: "Put the current and total page numbers in the footer.",
        steps: &[("add_footer", Some("Page <<1>> of <<n>>"))],
    },
    Recipe {
        name: "Mark as Confidential",
        description: "Place CONFIDENTIAL across each page.",
        steps: &[("add_watermark", Some("CONFIDENTIAL"))],
    },
    Recipe {
        name: "Sanitize Documents",
        description: "Produce fresh copies that omit supported private data and active content.",
        steps: &[("sanitize", None)],
    },
];

const STEPS: &[(&str, &str, bool)] = &[
    ("recognize_text", "Recognize text", false),
    ("reduce_file_size", "Reduce file size", false),
    (
        "remove_hidden_information",
        "Remove hidden information",
        false,
    ),
    ("sanitize", "Sanitize document", false),
    ("flatten_comments", "Flatten comments", false),
    ("flatten_fields", "Flatten form fields", false),
    ("add_watermark", "Add watermark", true),
    ("add_header", "Add header", true),
    ("add_footer", "Add footer", true),
    ("set_title", "Set document title", true),
    ("detect_form_fields", "Detect form fields", false),
    ("run_javascript", "Run a JavaScript", true),
];

pub(crate) fn list(args: Value) -> Result<Value, String> {
    if !args.as_object().is_some_and(serde_json::Map::is_empty) {
        return Err("action_list does not accept arguments".into());
    }
    let recipes = RECIPES
        .iter()
        .map(|r| {
            let steps = r
                .steps
                .iter()
                .map(|(step, arg)| json!({"step":step,"arg":arg}))
                .collect::<Vec<_>>();
            json!({"name":r.name,"description":r.description,"steps":steps})
        })
        .collect::<Vec<_>>();
    let steps = STEPS
        .iter()
        .map(|(step, label, arg)| json!({"step":step,"label":label,"takes_arg":arg}))
        .collect::<Vec<_>>();
    Ok(json!({"actions":recipes,"steps":steps}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    action: Option<String>,
    paths: Vec<PathBuf>,
    folder: PathBuf,
    steps: Option<Vec<Step>>,
}

pub(crate) fn run(
    args: Value,
    run_script: impl Fn(&mut Document, &str) -> Result<(), String>,
    mut read: impl FnMut(&Path) -> Result<Vec<u8>, String>,
    mkdir: impl FnOnce(&Path) -> Result<(), String>,
    mut write: impl FnMut(&Path, &[u8]) -> Result<Option<PathBuf>, String>,
) -> Result<Value, String> {
    let args: Action = serde_json::from_value(args).map_err(explain)?;
    if args.paths.is_empty() || args.paths.len() > MAX_FILES || args.folder.as_os_str().is_empty() {
        return Err("action_run requires an output directory and 1 to 1000 inputs".into());
    }
    let (title, steps) = match (args.action, args.steps) {
        (Some(name), None) => {
            let recipe = RECIPES
                .iter()
                .find(|recipe| recipe.name == name)
                .ok_or_else(|| format!("unsupported action {name:?}"))?;
            (
                name,
                recipe
                    .steps
                    .iter()
                    .map(|(step, arg)| Step {
                        step: (*step).into(),
                        arg: arg.map(str::to_owned),
                    })
                    .collect(),
            )
        }
        (None, Some(steps)) if (1..=50).contains(&steps.len()) => ("Custom".into(), steps),
        _ => return Err("provide one named action or 1 to 50 custom steps".into()),
    };
    for step in &steps {
        let (_, label, takes_arg) = STEPS
            .iter()
            .find(|(key, _, _)| *key == step.step)
            .ok_or_else(|| format!("unsupported action step {:?}", step.step))?;
        if *takes_arg != step.arg.is_some() || step.arg.as_ref().is_some_and(|arg| arg.len() > 8192)
        {
            return Err(format!("invalid arguments for {label}"));
        }
    }
    mkdir(&args.folder)?;
    let mut written = 0;
    let files = args
        .paths
        .iter()
        .map(|path| {
            let mut execute = || -> Result<(PathBuf, Vec<String>), String> {
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .filter(|stem| !stem.is_empty())
                    .ok_or("expected an input filename")?;
                let bytes = read(path)?;
                let (bytes, logs) = apply_steps(bytes, &steps, &run_script)?;
                if bytes.len() > MAX_OUTPUT_BYTES - written {
                    return Err("action outputs exceed the file budget".into());
                }
                for n in 1..=MAX_FILES {
                    let name = if n == 1 {
                        format!("{stem}.pdf")
                    } else {
                        format!("{stem} ({n}).pdf")
                    };
                    if let Some(saved) = write(&args.folder.join(name), &bytes)? {
                        written += bytes.len();
                        return Ok((saved, logs));
                    }
                }
                Err("too many files with the same name in the output directory".into())
            };
            match execute() {
                Ok((saved, logs)) => json!({"path":path,"output":saved,"log":logs}),
                Err(error) => json!({"path":path,"error":error}),
            }
        })
        .collect::<Vec<_>>();
    Ok(json!({"action":title,"files":files}))
}

fn apply_steps(
    source: Vec<u8>,
    steps: &[Step],
    run_script: &impl Fn(&mut Document, &str) -> Result<(), String>,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut document = Document::load_mem(&source).map_err(explain)?;
    ensure_editable(&document)?;
    let only_reduce = steps.iter().all(|step| step.step == "reduce_file_size");
    let mut previous = source.len();
    let mut logs = Vec::new();
    for step in steps {
        let text = step.arg.as_deref().unwrap_or_default();
        let label = match step.step.as_str() {
            "recognize_text" => {
                let options =
                    serde_json::from_value(json!({"skip_text_pages":true})).map_err(explain)?;
                let words = crate::automation::ocr::recognize(&document, &options)
                    .map_err(|error| format!("Recognize text: {error}"))?;
                words
                    .apply(&mut document, false)
                    .map_err(|error| format!("Recognize text: {error}"))?;
                "Recognize text"
            }
            "remove_hidden_information" | "sanitize" => {
                let sanitize = step.step == "sanitize";
                clean(&mut document, sanitize)?;
                if sanitize {
                    "Sanitize document"
                } else {
                    "Remove hidden information"
                }
            }
            "flatten_comments" | "flatten_fields" => {
                let comments = step.step == "flatten_comments";
                if comments {
                    remove_unpainted_notes(&mut document)?;
                }
                crate::automation::forms::flatten::change(
                    "doc_flatten",
                    &mut document,
                    json!({"doc":1,"comments":comments,"fields":!comments}),
                )?;
                document.prune_objects();
                if comments {
                    "Flatten comments"
                } else {
                    "Flatten form fields"
                }
            }
            "detect_form_fields" => {
                let (result, _) = crate::automation::forms::widgets::change(
                    "form_detect_fields",
                    &mut document,
                    json!({"doc":1,"add":true}),
                    |_| Err("field detection does not read external files".into()),
                    None,
                )?;
                let count = result["fields"].as_array().map_or(0, Vec::len);
                logs.push(format!("Detect form fields: {count}"));
                previous =
                    crate::automation::document::assembly::encode(&mut document.clone())?.len();
                continue;
            }
            "run_javascript" => {
                run_script(&mut document, text)
                    .map_err(|error| format!("Run a JavaScript: {error}"))?;
                "Run a JavaScript"
            }
            "set_title" => {
                set_title(&mut document, text)?;
                "Set document title"
            }
            "add_header" => {
                crate::automation::annotations::marks::change(
                    "doc_header_footer",
                    &mut document,
                    json!({"header_center":text}),
                )?;
                "Add header"
            }
            "add_footer" => {
                crate::automation::annotations::marks::change(
                    "doc_header_footer",
                    &mut document,
                    json!({"footer_center":text}),
                )?;
                "Add footer"
            }
            "add_watermark" => {
                crate::automation::annotations::marks::change(
                    "doc_watermark",
                    &mut document,
                    json!({"text":text,"rotation":45}),
                )?;
                "Add watermark"
            }
            "reduce_file_size" => {
                let before = previous;
                let mut candidate = document.clone();
                candidate.compress();
                candidate.prune_objects();
                let size = crate::automation::document::assembly::encode(&mut candidate)?.len();
                if size < before {
                    document = candidate;
                    previous = size;
                }
                logs.push(format!("Reduce file size: {before} → {previous} bytes"));
                continue;
            }
            _ => return Err("unknown action step".into()),
        };
        logs.push(label.into());
        previous = crate::automation::document::assembly::encode(&mut document.clone())?.len();
    }
    let output = if only_reduce && previous >= source.len() {
        source
    } else {
        crate::automation::document::assembly::encode(&mut document)?
    };
    Ok((output, logs))
}

fn remove_unpainted_notes(pdf: &mut Document) -> Result<(), String> {
    for page in pdf.get_pages().into_values() {
        let dictionary = pdf.get_dictionary(page).map_err(explain)?;
        let Ok(annotations) = dictionary.get(b"Annots") else {
            continue;
        };
        let entries = pdf
            .dereference(annotations)
            .map_err(explain)?
            .1
            .as_array()
            .map_err(explain)?;
        let mut retained = Vec::new();
        for entry in entries {
            let annotation = pdf
                .dereference(entry)
                .map_err(explain)?
                .1
                .as_dict()
                .map_err(explain)?;
            if name(annotation, b"Subtype") != b"Text" || annotation.has(b"AP") {
                retained.push(entry.clone());
            }
        }
        if retained.len() < entries.len() {
            let dictionary = pdf.get_dictionary_mut(page).map_err(explain)?;
            if retained.is_empty() {
                dictionary.remove(b"Annots");
            } else {
                dictionary.set("Annots", retained);
            }
        }
    }
    Ok(())
}

fn clean(pdf: &mut Document, sanitize: bool) -> Result<(), String> {
    let mut categories = vec!["metadata", "attachments", "bookmarks"];
    if sanitize {
        categories.extend(["comments", "form-fields"]);
    }
    crate::automation::security::privacy::change(
        "doc_remove_hidden",
        pdf,
        json!({"doc":1,"categories":categories}),
    )?;
    for object in pdf.objects.values_mut() {
        strip_hidden_members(object);
    }
    let catalog = pdf.catalog_mut().map_err(explain)?;
    catalog.remove(b"OpenAction");
    if sanitize {
        for page in pdf.get_pages().into_values() {
            pdf.get_dictionary_mut(page)
                .map_err(explain)?
                .remove(b"Annots");
        }
    }
    pdf.prune_objects();
    let report = crate::automation::security::privacy::info(pdf, json!({"doc":1}))?;
    if report["categories"].as_array().is_some_and(|entries| {
        entries.iter().any(|entry| {
            entry["count"].as_u64().unwrap_or_default() > 0
                && (sanitize
                    || !matches!(
                        entry["category"].as_str(),
                        Some("comments" | "form-fields" | "links-actions-scripts")
                    ))
        })
    }) {
        return Err("output contains hidden data outside the supported removal set".into());
    }
    Ok(())
}

fn strip_hidden_members(value: &mut Object) {
    fn clean_dictionary(dict: &mut Dictionary) {
        for key in [b"AA".as_slice(), b"JavaScript", b"JS", b"PieceInfo"] {
            dict.remove(key);
        }
        let annotation = dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"Annot")
            || dict.has(b"Rect") && dict.has(b"Subtype");
        if annotation || dict.has(b"Title") && dict.has(b"Parent") {
            dict.remove(b"A");
        }
        for (_, member) in dict.iter_mut() {
            strip_hidden_members(member);
        }
    }
    match value {
        Object::Dictionary(dict) => clean_dictionary(dict),
        Object::Array(items) => items.iter_mut().for_each(strip_hidden_members),
        Object::Stream(stream) => clean_dictionary(&mut stream.dict),
        _ => {}
    }
}

fn set_title(document: &mut Document, name: &str) -> Result<(), String> {
    let mut info = document
        .trailer
        .get(b"Info")
        .ok()
        .filter(|value| !matches!(value, Object::Null))
        .map(|value| {
            document
                .dereference(value)
                .and_then(|(_, v)| v.as_dict())
                .cloned()
        })
        .transpose()
        .map_err(explain)?
        .unwrap_or_default();
    if name.is_empty() {
        info.remove(b"Title");
    } else {
        info.set("Title", text_string(name));
    }
    let id = document.add_object(info);
    document.trailer.set("Info", id);
    Ok(())
}

fn ensure_editable(pdf: &Document) -> Result<(), String> {
    if pdf.is_encrypted() || pdf.was_encrypted() {
        return Err("protected input cannot be rewritten by this tool".into());
    }
    if pdf
        .objects
        .values()
        .any(|object| object.as_dict().is_ok_and(|d| d.has(b"ByteRange")))
    {
        return Err("signed input cannot be rewritten by this tool".into());
    }
    Ok(())
}

fn explain(err: impl std::fmt::Display) -> String {
    err.to_string()
}

const CATEGORY_NAMES: &[&str] = &[
    "Images",
    "Content Streams",
    "Fonts",
    "X Object Forms",
    "Structure Info",
    "Bookmarks",
    "Thumbnails",
    "Comments",
    "Forms",
    "Named Destinations",
    "Color Spaces",
    "Shadings",
    "Patterns",
    "Extended Graphics States",
    "Embedded Files",
    "Document Overhead",
];

const RESOURCE_CATEGORIES: &[(&[u8], usize)] = &[
    (b"Font", 2),
    (b"ColorSpace", 10),
    (b"Shading", 11),
    (b"Pattern", 12),
    (b"ExtGState", 13),
];

pub(crate) fn audit_space(pdf: &Document, total: u64) -> Result<Value, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let mut groups = BTreeMap::new();
    for (&id, object) in &pdf.objects {
        let Ok(dictionary) = dictionary_of(object) else {
            continue;
        };
        let category = match (name(dictionary, b"Type"), name(dictionary, b"Subtype")) {
            (_, b"Image") => Some(0),
            (b"Font" | b"FontDescriptor", _) => Some(2),
            (b"XObject", b"Form") => Some(3),
            (b"StructElem" | b"StructTreeRoot", _) => Some(4),
            (b"Outlines", _) => Some(5),
            (b"Annot", b"Widget") => Some(8),
            (b"Annot", _) => Some(7),
            (b"EmbeddedFile" | b"Filespec", _) => Some(14),
            (b"Pattern", _) => Some(12),
            (b"ExtGState", _) => Some(13),
            _ => None,
        };
        if let Some(category) = category {
            groups.insert(id, category);
        }
    }
    let mut direct = [0u64; 16];
    let mut expanded = BTreeSet::new();
    for (key, category) in [
        (b"StructTreeRoot".as_slice(), 4),
        (b"Outlines", 5),
        (b"AcroForm", 8),
        (b"Dests", 9),
    ] {
        if let Ok(value) = catalog.get(key) {
            attribute(
                pdf,
                &mut groups,
                &mut expanded,
                &mut direct,
                value,
                category,
                true,
            );
        }
    }
    if let Some(names) = member(pdf, catalog, b"Names").and_then(|value| value.as_dict().ok()) {
        for (key, category) in [(b"Dests".as_slice(), 9), (b"EmbeddedFiles", 14)] {
            if let Ok(value) = names.get(key) {
                attribute(
                    pdf,
                    &mut groups,
                    &mut expanded,
                    &mut direct,
                    value,
                    category,
                    true,
                );
            }
        }
    }
    for page in pdf.get_pages().into_values() {
        let dictionary = pdf.get_dictionary(page).map_err(explain)?;
        if let Ok(value) = dictionary.get(b"Thumb") {
            attribute(
                pdf,
                &mut groups,
                &mut expanded,
                &mut direct,
                value,
                6,
                false,
            );
        }
        if let Ok(value) = dictionary.get(b"Contents") {
            let contents = member(pdf, dictionary, b"Contents");
            if let Some(items) = contents.and_then(|value| value.as_array().ok()) {
                for item in items {
                    attribute(pdf, &mut groups, &mut expanded, &mut direct, item, 1, false);
                }
            } else {
                attribute(
                    pdf,
                    &mut groups,
                    &mut expanded,
                    &mut direct,
                    value,
                    1,
                    false,
                );
            }
        }
        if let Some(items) =
            member(pdf, dictionary, b"Annots").and_then(|value| value.as_array().ok())
        {
            for item in items {
                let category = if pdf
                    .dereference(item)
                    .ok()
                    .and_then(|(_, value)| value.as_dict().ok())
                    .is_some_and(|d| name(d, b"Subtype") == b"Widget")
                {
                    8
                } else {
                    7
                };
                attribute(
                    pdf,
                    &mut groups,
                    &mut expanded,
                    &mut direct,
                    item,
                    category,
                    true,
                );
            }
        }
        let (resources, refs) = pdf.get_page_resources(page).map_err(explain)?;
        let resources = resources
            .into_iter()
            .chain(refs.iter().filter_map(|&id| pdf.get_dictionary(id).ok()));
        for resources in resources {
            for &(key, category) in RESOURCE_CATEGORIES {
                if let Some(subset) =
                    member(pdf, resources, key).and_then(|value| value.as_dict().ok())
                {
                    for (_, value) in subset.iter() {
                        attribute(
                            pdf,
                            &mut groups,
                            &mut expanded,
                            &mut direct,
                            value,
                            category,
                            true,
                        );
                    }
                }
            }
        }
    }
    for (id, category) in groups {
        if let Some(object) = pdf.objects.get(&id) {
            direct[category] =
                direct[category].saturating_add(estimate_size(object, 0).saturating_add(16));
        }
    }
    let estimated: u64 = direct.iter().sum();
    if estimated > total {
        for n in &mut direct {
            *n = (u128::from(*n) * u128::from(total) / u128::from(estimated)) as u64;
        }
    }
    direct[15] = total.saturating_sub(direct.iter().sum());
    let categories = CATEGORY_NAMES
        .iter()
        .zip(direct)
        .map(|(category, bytes)| {
            let percent = if total == 0 {
                0.
            } else {
                (bytes as f64 / total as f64 * 10000.).round() / 100.
            };
            json!({"category":category,"bytes":bytes,"percent":percent})
        })
        .collect::<Vec<_>>();
    Ok(json!({"categories":categories}))
}

fn attribute(
    pdf: &Document,
    groups: &mut BTreeMap<ObjectId, usize>,
    expanded: &mut BTreeSet<(ObjectId, usize)>,
    direct: &mut [u64; 16],
    value: &Object,
    category: usize,
    descend: bool,
) {
    let mut queue = vec![(value, false)];
    while let Some((object, indirect)) = queue.pop() {
        match object {
            Object::Reference(id) => {
                let special = groups.get(id).is_some_and(|&prior| prior != category);
                if category == 6 || !special {
                    groups.insert(*id, category);
                }
                if descend
                    && !special
                    && expanded.insert((*id, category))
                    && let Some(referenced) = pdf.objects.get(id)
                {
                    queue.push((referenced, true));
                }
                continue;
            }
            Object::Array(items) if indirect => {
                queue.extend(items.iter().map(|value| (value, true)));
            }
            _ => {
                if descend && let Ok(d) = dictionary_of(object) {
                    queue.extend(
                        d.iter()
                            .filter(|(key, _)| {
                                !matches!(
                                    key.as_slice(),
                                    b"P" | b"Pg" | b"Parent" | b"Dest" | b"Ref"
                                )
                            })
                            .map(|(_, value)| (value, true)),
                    );
                }
            }
        }
        if !indirect {
            direct[category] = direct[category].saturating_add(estimate_size(object, 0));
        }
    }
}

fn dictionary_of(object: &Object) -> lopdf::Result<&Dictionary> {
    match object {
        Object::Stream(stream) => Ok(&stream.dict),
        _ => object.as_dict(),
    }
}

fn name<'a>(dictionary: &'a Dictionary, key: &[u8]) -> &'a [u8] {
    dictionary
        .get(key)
        .and_then(Object::as_name)
        .unwrap_or_default()
}

fn member<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    pdf.dereference(dictionary.get(key).ok()?)
        .ok()
        .map(|(_, value)| value)
}

fn resource_image_or_form(pdf: &Document, value: &Object) -> bool {
    pdf.dereference(value).is_ok_and(|(_, value)| {
        value
            .as_stream()
            .is_ok_and(|stream| matches!(name(&stream.dict, b"Subtype"), b"Image" | b"Form"))
    })
}

fn estimate_size(object: &Object, depth: usize) -> u64 {
    if depth > 64 {
        return 0;
    }
    let dictionary = |dictionary: &Dictionary| -> u64 {
        4 + dictionary
            .iter()
            .map(|(name, object)| name.len() as u64 + 3 + estimate_size(object, depth + 1))
            .sum::<u64>()
    };
    match object {
        Object::Dictionary(d) => dictionary(d),
        Object::Stream(s) => dictionary(&s.dict) + s.content.len() as u64 + 19,
        Object::Array(items) => {
            2 + items
                .iter()
                .map(|object| estimate_size(object, depth + 1) + 1)
                .sum::<u64>()
        }
        Object::String(bytes, lopdf::StringFormat::Hexadecimal) => bytes.len() as u64 * 2 + 2,
        Object::String(bytes, _) => bytes.len() as u64 + 2,
        Object::Name(bytes) => bytes.len() as u64 + 1,
        Object::Reference((number, generation)) => {
            number.to_string().len() as u64 + generation.to_string().len() as u64 + 3
        }
        Object::Integer(value) => value.to_string().len() as u64,
        Object::Real(value) => value.to_string().len() as u64,
        Object::Boolean(true) | Object::Null => 4,
        Object::Boolean(false) => 5,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Optimize {
    #[serde(rename = "doc")]
    _doc: usize,
    path: PathBuf,
    preset: Option<String>,
    compatibility: Option<String>,
    flate_predictor: Option<String>,
    color: Option<Value>,
    gray: Option<Value>,
    mono: Option<Value>,
    discard: Option<Vec<String>>,
    target_bytes: Option<usize>,
    discard_alternate_images: Option<bool>,
    discard_external_refs: Option<bool>,
    discard_form_actions: Option<bool>,
    discard_print_settings: Option<bool>,
    discard_search_index: Option<bool>,
    discard_tags: Option<bool>,
    discard_thumbnails: Option<bool>,
    flate_unencoded: Option<bool>,
    lzw_to_flate: Option<bool>,
    merge_fragments: Option<bool>,
    object_streams: Option<bool>,
    remove_invalid_links: Option<bool>,
    remove_unreferenced_dests: Option<bool>,
}

pub(crate) fn optimize(
    pdf: &Document,
    before: usize,
    args: Value,
    write: impl FnOnce(&Path, &[u8]) -> Result<PathBuf, String>,
) -> Result<Value, String> {
    let args: Optimize = serde_json::from_value(args).map_err(explain)?;
    ensure_editable(pdf)?;
    if args
        .preset
        .as_deref()
        .is_some_and(|preset| !matches!(preset, "standard" | "mobile"))
        || args
            .flate_predictor
            .as_deref()
            .is_some_and(|p| !matches!(p, "off" | "auto" | "png"))
    {
        return Err("one or more selected optimization options are unsupported".into());
    }
    let mut output = pdf.clone();
    let images_before = image_count(&output);
    let (merged_images, fragments_merged) = if args.merge_fragments.unwrap_or(true) {
        strips::merge(&mut output)?
    } else {
        (0, 0)
    };
    let mut discarded = Vec::new();
    for category in args.discard.as_deref().unwrap_or_default() {
        match category.as_str() {
            "metadata" => {
                let removed = u64::from(output.trailer.remove(b"Info").is_some());
                let mut removed = removed + u64::from(output.trailer.remove(b"Metadata").is_some());
                for object in output.objects.values_mut() {
                    let dictionary = if let Object::Stream(stream) = object {
                        Some(&mut stream.dict)
                    } else {
                        object.as_dict_mut().ok()
                    };
                    if let Some(dictionary) = dictionary {
                        removed += u64::from(dictionary.remove(b"Metadata").is_some());
                    }
                }
                discarded.push(json!({"category":"metadata","count":removed}));
            }
            "attachments" | "comments" | "form-fields" | "bookmarks" => {
                let (removed, _) = crate::automation::security::privacy::change(
                    "doc_remove_hidden",
                    &mut output,
                    json!({"doc":1,"categories":[category]}),
                )?;
                let count = removed["removed"].as_u64().ok_or("invalid removal count")?;
                if count > 0 {
                    discarded.push(json!({"category":category,"count":count}));
                }
            }
            _ => {
                return Err(format!(
                    "unknown or unsupported discard category {category:?}"
                ));
            }
        }
    }
    let mut alternate = 0;
    let mut compressed = 0;
    let mut lzw_streams = 0;
    let mut decoded_budget = 64 * 1024 * 1024usize;
    let mut indexes = 0;
    let mut thumbnails = 0;
    let tags = if args.discard_tags == Some(true) {
        remove_tags(&mut output)?
    } else {
        false
    };
    let settings = if args.discard_print_settings == Some(true) {
        remove_print_settings(&mut output)?
    } else {
        0
    };
    let form_actions = if args.discard_form_actions == Some(true) {
        remove_form_actions(&mut output)?
    } else {
        0
    };
    let links = links::clean(
        &mut output,
        args.discard_external_refs == Some(true),
        args.remove_invalid_links.unwrap_or(true),
        args.remove_unreferenced_dests.unwrap_or(true),
    )?;
    if args.discard_thumbnails.unwrap_or(true) {
        for id in output.get_pages().into_values() {
            thumbnails += usize::from(
                output
                    .get_dictionary_mut(id)
                    .map_err(explain)?
                    .remove(b"Thumb")
                    .is_some(),
            );
        }
    }
    if args.discard_search_index == Some(true) {
        indexes = remove_search_indexes(&mut output)?;
    }
    output.prune_objects();
    for object in output.objects.values_mut() {
        let Ok(stream) = object.as_stream_mut() else {
            continue;
        };
        if args.discard_alternate_images.unwrap_or(true)
            && name(&stream.dict, b"Subtype") == b"Image"
        {
            alternate += usize::from(stream.dict.remove(b"Alternates").is_some());
        }
        if args.lzw_to_flate.unwrap_or(true)
            && stream
                .filters()
                .is_ok_and(|filters| filters == [b"LZWDecode"])
        {
            if stream
                .dict
                .get(b"DecodeParms")
                .is_ok_and(|value| !matches!(value, Object::Dictionary(_) | Object::Null))
            {
                continue;
            }
            let Ok(plain) =
                stream.decompressed_content_with_limit(decoded_budget.min(16 * 1024 * 1024))
            else {
                continue;
            };
            decoded_budget -= plain.len();
            let mut converted = stream.clone();
            converted.set_plain_content(plain);
            converted.compress().map_err(explain)?;
            if converted.dict.has(b"Filter") {
                *stream = converted;
                lzw_streams += 1;
            }
        } else if args.flate_unencoded.unwrap_or(true) && !stream.dict.has(b"Filter") {
            stream.compress().map_err(explain)?;
            compressed += usize::from(stream.dict.has(b"Filter"));
        }
    }
    output.prune_objects();
    if let Some(version) = args
        .compatibility
        .as_deref()
        .filter(|&version| version != "retain")
    {
        if !matches!(version, "1.4" | "1.5" | "1.6" | "1.7" | "2.0") {
            return Err("unrecognized PDF compatibility version".into());
        }
        if version < output.version.as_str() && !can_downgrade(&output) {
            return Err(
                "the file's features cannot be verified for the requested older PDF version".into(),
            );
        }
        output.version = version.into();
    }
    let object_streams = args.object_streams.unwrap_or(true) && output.version.as_str() >= "1.5";
    if output.version.as_str() < "1.5" || !object_streams {
        output.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
    }
    let mobile = args.preset.as_deref() == Some("mobile");
    let base_options = if mobile {
        ImageOptions::new(96., 75)
    } else {
        ImageOptions::new(150., 60)
    };
    let color = base_options.configure(args.color.as_ref())?;
    let gray = base_options.configure(args.gray.as_ref())?;
    let mono = ImageOptions {
        jpeg: false,
        ..base_options
    }
    .configure(args.mono.as_ref())?;
    let (object_placements, unused_xobjects) = placements::analyze(&mut output);
    output.prune_objects();
    let mut best = None;
    // Decrease density and quality in separate trials from a common source.
    let limits = [
        (None, None),
        (Some(120.), Some(55)),
        (Some(96.), Some(45)),
        (Some(72.), Some(34)),
        (Some(50.), Some(22)),
        (Some(36.), Some(12)),
    ];
    let attempts = if args.target_bytes.is_some() {
        limits.len()
    } else {
        1
    };
    let mut tried = 0;
    for (step, &(ppi, quality)) in limits.iter().take(attempts).enumerate() {
        tried += 1;
        let mut candidate = output.clone();
        let stats = optimize_images(
            &mut candidate,
            &object_placements,
            [
                color.limit(ppi, quality),
                gray.limit(ppi, quality),
                mono.limit(ppi, quality),
            ],
            matches!(args.flate_predictor.as_deref(), Some("png" | "auto")),
        )?;
        let images = image_count(&candidate);
        let mut bytes = Vec::new();
        if object_streams {
            candidate.save_modern(&mut bytes).map_err(explain)?;
        } else {
            bytes = crate::automation::document::assembly::encode(&mut candidate)?;
        }
        let reached = args.target_bytes.is_none_or(|target| bytes.len() <= target);
        if best
            .as_ref()
            .is_none_or(|(previous, _, _, _): &(Vec<u8>, _, _, _)| bytes.len() < previous.len())
        {
            best = Some((
                bytes,
                stats,
                images,
                json!({"step":step,"max_ppi":ppi,"max_jpeg_quality":quality}),
            ));
        }
        if reached {
            break;
        }
    }
    let (bytes, stats, images_after, target_settings) = best.ok_or("no optimization result")?;
    if bytes.len() > MAX_OUTPUT_BYTES {
        return Err("optimized file exceeds the output budget".into());
    }
    let result = write(&args.path, &bytes)?;
    let mut report = json!({
        "alternate_images":alternate,"bytes_after":bytes.len(),"bytes_before":before,"discarded":discarded,
        "external_bookmarks":links.external_bookmarks,"external_links":links.external_links,"form_actions":form_actions,"fragments_merged":fragments_merged,
        "image_bytes_after":images_after.1,"image_bytes_before":images_before.1,"images":images_before.0,
        "images_predicted":stats.predicted,"images_recompressed":stats.recompressed,"images_refused":stats.refused,"images_resampled":stats.resampled,
        "invalid_bookmarks":links.invalid_bookmarks,"invalid_links":links.invalid_links,"lzw_streams":lzw_streams,"merged_images":merged_images,"merged_objects":0,
        "object_streams":object_streams,"path":result,"pdf_version":output.version,"print_settings":settings,
        "search_indexes":indexes,"streams_compressed":compressed,"tags_removed":tags,
        "thumbnails":thumbnails,"unreferenced_dests":links.unreferenced_dests,"unused_xobjects":unused_xobjects
    });
    if let Some(target) = args.target_bytes {
        report["target_bytes"] = json!(target);
        report["target_reached"] = json!(bytes.len() <= target);
        report["attempts"] = json!(tried);
        report["target_settings"] = target_settings;
    }
    Ok(report)
}

fn remove_search_indexes(pdf: &mut Document) -> Result<usize, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let mut count = 0;
    if let Some(indexes) = member(pdf, catalog, b"PieceInfo").and_then(|o| o.as_dict().ok()) {
        let mut keep = Dictionary::new();
        for (name, value) in indexes.iter() {
            if name
                .to_ascii_lowercase()
                .windows(5)
                .any(|window| window == b"index")
            {
                count += 1;
            } else {
                keep.set(name.clone(), value.clone());
            }
        }
        if count > 0 {
            let root = pdf.catalog_mut().map_err(explain)?;
            if keep.is_empty() {
                root.remove(b"PieceInfo");
            } else {
                root.set("PieceInfo", keep);
            }
        }
    }
    Ok(count
        + usize::from(
            pdf.catalog_mut()
                .map_err(explain)?
                .remove(b"SearchIndex")
                .is_some(),
        ))
}

fn remove_tags(pdf: &mut Document) -> Result<bool, String> {
    let catalog = pdf.catalog_mut().map_err(explain)?;
    let mut changed = catalog.remove(b"StructTreeRoot").is_some();
    changed |= catalog.remove(b"MarkInfo").is_some();
    fn structure_references(object: &mut Object) -> bool {
        fn remove_tags_from_dict(dict: &mut Dictionary) -> bool {
            let mut changed = dict.remove(b"StructParent").is_some();
            changed |= dict.remove(b"StructParents").is_some();
            for (_, value) in dict.iter_mut() {
                changed |= structure_references(value);
            }
            changed
        }
        match object {
            Object::Array(values) => {
                let mut changed = false;
                for value in values {
                    changed |= structure_references(value);
                }
                changed
            }
            Object::Dictionary(dict) => remove_tags_from_dict(dict),
            Object::Stream(stream) => remove_tags_from_dict(&mut stream.dict),
            _ => false,
        }
    }
    for object in pdf.objects.values_mut() {
        changed |= structure_references(object);
    }
    Ok(changed)
}

fn remove_print_settings(pdf: &mut Document) -> Result<usize, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let Some(preferences) = catalog.get(b"ViewerPreferences").ok() else {
        return Ok(0);
    };
    let (id, value) = pdf.dereference(preferences).map_err(explain)?;
    let mut preferences = value.as_dict().map_err(explain)?.clone();
    let mut count = 0;
    for key in [
        b"PrintScaling".as_slice(),
        b"Duplex",
        b"PickTrayByPDFSize",
        b"PrintPageRange",
        b"NumCopies",
        b"PrintArea",
        b"PrintClip",
    ] {
        count += usize::from(preferences.remove(key).is_some());
    }
    if count != 0 {
        if let Some(id) = id {
            *pdf.get_dictionary_mut(id).map_err(explain)? = preferences;
        } else {
            pdf.catalog_mut()
                .map_err(explain)?
                .set("ViewerPreferences", preferences);
        }
    }
    Ok(count)
}

fn remove_form_actions(pdf: &mut Document) -> Result<usize, String> {
    let targets = pdf
        .objects
        .iter()
        .filter_map(|(&id, entry)| {
            let dict = entry.as_dict().ok()?;
            (name(dict, b"Subtype") == b"Widget" || dict.has(b"FT")).then_some(id)
        })
        .collect::<Vec<_>>();
    let form_action = |pdf: &Document, value: &Object| {
        pdf.dereference(value)
            .ok()
            .and_then(|(_, value)| value.as_dict().ok())
            .is_some_and(|action| {
                matches!(
                    name(action, b"S"),
                    b"SubmitForm" | b"ResetForm" | b"ImportData"
                )
            })
    };
    let mut count = 0;
    for id in targets {
        let widget = pdf.get_dictionary(id).map_err(explain)?;
        let drop_main = widget.get(b"A").is_ok_and(|a| form_action(pdf, a));
        let secondary = widget.get_deref(b"AA", pdf).and_then(Object::as_dict).ok();
        let mut changed_secondary = None;
        if let Some(actions) = secondary {
            let mut remaining = actions.clone();
            for (trigger, action) in actions.iter() {
                if form_action(pdf, action) {
                    remaining.remove(trigger);
                    count += 1;
                }
            }
            if remaining.len() != actions.len() {
                changed_secondary = Some(remaining);
            }
        }
        let widget = pdf.get_dictionary_mut(id).map_err(explain)?;
        if drop_main {
            widget.remove(b"A");
            count += 1;
        }
        if let Some(remaining) = changed_secondary {
            if remaining.is_empty() {
                widget.remove(b"AA");
            } else {
                widget.set("AA", remaining);
            }
        }
    }
    Ok(count)
}

#[derive(Clone, Copy)]
struct ImageOptions {
    ppi: f64,
    above_ppi: f64,
    quality: u8,
    jpeg: bool,
    compression: bool,
    retain_encoding: bool,
    downsample: bool,
}

impl ImageOptions {
    fn new(ppi: f64, quality: u8) -> Self {
        Self {
            ppi,
            above_ppi: ppi * 1.5,
            quality,
            jpeg: true,
            compression: true,
            retain_encoding: false,
            downsample: true,
        }
    }

    fn configure(mut self, value: Option<&Value>) -> Result<Self, String> {
        let Some(value) = value else { return Ok(self) };
        if !value.is_object() {
            return Err("image options must be an object".into());
        }
        if let Some(ppi) = value.get("ppi") {
            self.ppi = ppi
                .as_f64()
                .filter(|n| (0. ..=2400.).contains(n))
                .ok_or("invalid image PPI")?;
        }
        if let Some(above) = value.get("above_ppi") {
            self.above_ppi = above
                .as_f64()
                .filter(|n| (0. ..=3600.).contains(n))
                .ok_or("invalid image PPI threshold")?;
        } else if value.get("ppi").is_some() {
            self.above_ppi = self.ppi * 1.5;
        }
        if let Some(downsample) = value.get("downsample")
            && !downsample.as_bool().ok_or("downsample must be boolean")?
        {
            self.downsample = false;
        }
        match value["compression"].as_str() {
            Some("jpeg") => {
                self.jpeg = true;
                if let Some(quality) = value.get("quality") {
                    self.quality = quality
                        .as_u64()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or("invalid JPEG quality")? as u8;
                }
            }
            Some("zip" | "flate") => self.jpeg = false,
            Some("retain" | "keep") => self.retain_encoding = true,
            Some("off" | "none") => self.compression = false,
            Some(_) => return Err("unsupported image compression format".into()),
            None => {}
        }
        Ok(self)
    }

    fn limit(mut self, ppi: Option<f64>, quality: Option<u8>) -> Self {
        if let Some(ppi) = ppi {
            if self.ppi == 0. {
                self.ppi = ppi;
            } else {
                self.ppi = self.ppi.min(ppi);
                self.above_ppi = self.above_ppi.min(self.ppi * 1.5);
            }
        }
        if let Some(quality) = quality {
            self.quality = self.quality.min(quality);
        }
        self
    }
}

#[derive(Default)]
struct ImageStats {
    predicted: usize,
    recompressed: usize,
    refused: usize,
    resampled: usize,
}

fn optimize_images(
    pdf: &mut Document,
    placements: &BTreeMap<ObjectId, [f64; 2]>,
    [color, gray, mono]: [ImageOptions; 3],
    predict: bool,
) -> Result<ImageStats, String> {
    use image::{ColorType, GenericImageView, codecs::jpeg::JpegEncoder, imageops::FilterType};
    let mut stats = ImageStats::default();
    let mut budget = 64_000_000;
    for (&id, &[point_w, point_h]) in placements {
        let Ok(stream) = pdf.get_object_mut(id).and_then(Object::as_stream_mut) else {
            continue;
        };
        let dict = &stream.dict;
        if name(dict, b"Subtype") != b"Image" {
            continue;
        }
        let options = if dict.get(b"BitsPerComponent").and_then(Object::as_i64).ok() == Some(1) {
            mono
        } else if name(dict, b"ColorSpace") == b"DeviceGray" {
            gray
        } else {
            color
        };
        if dict.has(b"SMask")
            || dict.has(b"SMaskInData")
            || dict.has(b"Alternates")
            || dict.has(b"Mask")
            || dict.has(b"ImageMask")
        {
            stats.refused += 1;
            continue;
        }
        let Ok(raster) = crate::automation::content::images::raster(stream) else {
            stats.refused += 1;
            continue;
        };
        let (width, height) = raster.dimensions();
        let pixels = u64::from(width) * u64::from(height);
        if pixels > budget {
            stats.refused += 1;
            continue;
        }
        budget -= pixels;
        let density = (72. * f64::from(width) / point_w).min(72. * f64::from(height) / point_h);
        let ratio = if options.downsample && options.ppi > 0. && density > options.above_ppi {
            (options.ppi / density).min(1.)
        } else {
            1.
        };
        let w = (f64::from(width) * ratio).round().max(1.) as u32;
        let h = (f64::from(height) * ratio).round().max(1.) as u32;
        let resized = w != width || h != height;
        if !options.compression || (options.retain_encoding && !resized) {
            continue;
        }
        let raster = if resized {
            raster.resize_exact(w, h, FilterType::Triangle)
        } else {
            raster
        };
        let mut next = stream.clone();
        let jpeg = if options.retain_encoding {
            name(dict, b"Filter") == b"DCTDecode"
        } else {
            options.jpeg
        };
        if jpeg {
            let (samples, pixel) = if name(dict, b"ColorSpace") == b"DeviceGray" {
                (raster.into_luma8().into_raw(), ColorType::L8)
            } else {
                (raster.into_rgb8().into_raw(), ColorType::Rgb8)
            };
            let mut bytes = Vec::new();
            JpegEncoder::new_with_quality(&mut bytes, options.quality)
                .encode(&samples, w, h, pixel.into())
                .map_err(explain)?;
            next.set_plain_content(bytes);
            next.dict.set("Filter", "DCTDecode");
        } else {
            let (pixels, channels) = if name(dict, b"ColorSpace") == b"DeviceGray" {
                (raster.into_luma8().into_raw(), 1)
            } else {
                (raster.into_rgb8().into_raw(), 3)
            };
            next.set_plain_content(pixels.clone());
            next.compress().map_err(explain)?;
            if predict {
                let mut filtered = Vec::with_capacity(pixels.len() + h as usize);
                for row in pixels.chunks_exact(w as usize * channels) {
                    filtered.push(1); // PNG Sub filter stores differences from the preceding pixel.
                    filtered.extend(row.iter().enumerate().map(|(n, byte)| {
                        byte.wrapping_sub(
                            n.checked_sub(channels).map_or(0, |previous| row[previous]),
                        )
                    }));
                }
                let mut predicted = next.clone();
                predicted.set_plain_content(filtered);
                predicted.compress().map_err(explain)?;
                if predicted.dict.has(b"Filter") && predicted.content.len() < next.content.len() {
                    predicted.dict.set(
                        "DecodeParms",
                        lopdf::dictionary! {"Predictor"=>15,"Colors"=>channels as i64,
                        "Columns"=>w,"BitsPerComponent"=>8},
                    );
                    next = predicted;
                }
            }
        }
        if next.content.len() >= stream.content.len() {
            continue;
        }
        next.dict.set("Width", w);
        next.dict.set("Height", h);
        if next.dict.has(b"DecodeParms") {
            stats.predicted += 1;
        } else if resized {
            stats.resampled += 1;
        } else {
            stats.recompressed += 1;
        }
        *stream = next;
    }
    Ok(stats)
}

fn image_count(pdf: &Document) -> (usize, usize) {
    pdf.objects
        .values()
        .filter_map(|object| object.as_stream().ok())
        .filter(|s| name(&s.dict, b"Subtype") == b"Image")
        .map(|stream| stream.content.len())
        .fold((0, 0), |(n, total), bytes| (n + 1, total + bytes))
}

fn can_downgrade(pdf: &Document) -> bool {
    pdf.catalog().is_ok_and(|catalog| {
        catalog
            .iter()
            .all(|(key, _)| matches!(key.as_slice(), b"Type" | b"Pages"))
    }) && pdf.get_pages().into_values().all(|page| {
        pdf.get_dictionary(page).is_ok_and(|d| {
            d.iter().all(|(key, _)| {
                matches!(
                    key.as_slice(),
                    b"Type"
                        | b"Parent"
                        | b"Contents"
                        | b"MediaBox"
                        | b"CropBox"
                        | b"Rotate"
                        | b"Resources"
                )
            })
        }) && pdf.get_page_contents(page).iter().all(|&id| {
            pdf.get_object(id)
                .and_then(Object::as_stream)
                .is_ok_and(|stream| stream.content.is_empty())
        })
    })
}
