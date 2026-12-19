use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lopdf::Document;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::automation::{document::create, pages::navigation};
use crate::pdf::{self, assembly};

const MAX_INPUTS: usize = 1_000;
const MAX_PART_BYTES: usize = 128 * 1024 * 1024;

pub(crate) fn definitions() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let string = json!({"type":"string"});
    let boolean = json!({"type":"boolean"});
    let selections = json!({"type":"array","items":{"type":["string","null"]}});
    [
        ("doc_combine", "page.combine", "Assemble pages from a list of files.",
         json!({"paths":{"type":"array","minItems":2,"items":string},
            "field_conflicts":{"type":"string","enum":["rename","merge"]},
            "groups":{"type":"array","items":{"type":["integer","null"],"minimum":0}},
            "open":boolean,"out":string,"pages":selections,"passwords":selections}), &["paths"][..]),
        ("doc_create_multiple", "create.multiple", "Combine files or convert them individually.",
         json!({"paths":{"type":"array","minItems":1,"items":string},
            "mode":{"type":"string","enum":["combine","separate"]},"open":boolean,"out":string,"out_dir":string,
            "page_size":{"type":["string","array"],"minItems":2,"maxItems":2,
                "items":{"type":"number","minimum":3,"maximum":14400}},
            "page_turn":boolean,"pages":selections}), &["paths"][..]),
        ("doc_split", "page.split", "Write selected sections of an open PDF as separate files.",
         json!({"doc":id,"out_dir":string,"before":{"type":"array","minItems":1,"items":id},
            "bookmarks":boolean,"every":id,"max_mb":{"type":"number","exclusiveMinimum":0}}),
            &["doc","out_dir"][..]),
    ].into_iter().map(|(name, command, description, properties, required)| json!({
        "name":name,"command":command,"description":description,"read_only":false,
        "input_schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Combine {
    paths: Vec<PathBuf>,
    pages: Option<Vec<Option<String>>>,
    groups: Option<Vec<Option<usize>>>,
    passwords: Option<Vec<Option<String>>>,
    field_conflicts: Option<FieldConflicts>,
    out: Option<PathBuf>,
    open: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum FieldConflicts {
    Rename,
    Merge,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CreateMode {
    #[default]
    Combine,
    Separate,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMultiple {
    paths: Vec<PathBuf>,
    pages: Option<Vec<Option<String>>>,
    out: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    open: Option<bool>,
    #[serde(default)]
    mode: CreateMode,
    page_size: Option<Value>,
    page_turn: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Split {
    #[serde(rename = "doc")]
    _doc: usize,
    out_dir: PathBuf,
    before: Option<Vec<u32>>,
    every: Option<u32>,
    max_mb: Option<f64>,
    #[serde(default)]
    bookmarks: bool,
}

pub(crate) enum BatchAssembly {
    Combined {
        document: Box<Document>,
        path: Option<PathBuf>,
        open: bool,
    },
    Files {
        directory: PathBuf,
        parts: Vec<Part>,
        skipped: Vec<Value>,
    },
}

pub(crate) struct Part {
    pub(crate) path: PathBuf,
    pub(crate) bytes: Vec<u8>,
    pub(crate) metadata: Value,
}

pub(crate) fn prepare(
    tool: &str,
    value: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<BatchAssembly, String> {
    if tool == "doc_combine" {
        let spec: Combine = parse(tool, value)?;
        if spec.paths.len() < 2 {
            return Err(String::from("Select two or more documents to combine"));
        }
        return assemble(spec, None, None, &read);
    }
    let spec: CreateMultiple = parse(tool, value)?;
    if spec.paths.is_empty() || spec.paths.len() > MAX_INPUTS {
        return Err(String::from(
            "doc_create_multiple needs 1 to 1000 input files",
        ));
    }
    match spec.mode {
        CreateMode::Combine => assemble(
            Combine {
                paths: spec.paths,
                pages: spec.pages,
                groups: None,
                passwords: None,
                field_conflicts: None,
                out: spec.out,
                open: spec.open,
            },
            spec.page_size.as_ref(),
            spec.page_turn,
            &read,
        ),
        CreateMode::Separate => {
            let directory = spec.out_dir.ok_or_else(|| {
                String::from("doc_create_multiple: separate conversion needs out_dir")
            })?;
            let mut paths = BTreeSet::new();
            let mut parts = Vec::new();
            let mut skipped = Vec::new();
            for (index, path) in spec.paths.iter().enumerate() {
                if extension(path) == "pdf" {
                    skipped.push(json!({"path":path,"skipped":"already a PDF","_order":index}));
                    continue;
                }
                let mut document = source(path, spec.page_size.as_ref(), spec.page_turn, &read)?;
                let output = directory.join(format!("{}.pdf", stem(path)));
                if !paths.insert(output.clone()) {
                    return Err(format!("multiple inputs produce {}", output.display()));
                }
                let bytes = encode(&mut document)?;
                parts.push(Part {
                    path: output,
                    metadata: json!({"path":path,"bytes":bytes.len(),"_order":index}),
                    bytes,
                });
            }
            check_parts(&parts)?;
            Ok(BatchAssembly::Files {
                directory,
                parts,
                skipped,
            })
        }
    }
}

fn assemble(
    spec: Combine,
    size: Option<&Value>,
    turn: Option<bool>,
    read: &impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<BatchAssembly, String> {
    if spec.paths.is_empty() || spec.paths.len() > MAX_INPUTS {
        return Err(String::from("expected 1 to 1000 files"));
    }
    for (len, key) in [
        (spec.pages.as_ref().map(Vec::len), "pages"),
        (spec.groups.as_ref().map(Vec::len), "groups"),
        (spec.passwords.as_ref().map(Vec::len), "passwords"),
    ] {
        if len.is_some_and(|len| len != spec.paths.len()) {
            return Err(format!("{key} must contain one entry for each input"));
        }
    }
    // The standalone copier rejects live AcroForms rather than choosing a
    // conflict policy that would silently lose fields.
    let _ = spec.field_conflicts;
    let mut groups = BTreeMap::new();
    let mut parts = Vec::with_capacity(spec.paths.len());
    for (index, path) in spec.paths.iter().enumerate() {
        let label = match spec.groups.as_ref().and_then(|groups| groups[index]) {
            Some(group) => match groups.insert(group, path) {
                Some(previous) if previous != path => {
                    return Err(format!(
                        "groups[{index}]: group {group} is {}, not {}",
                        previous.display(),
                        path.display()
                    ));
                }
                Some(_) => None,
                None => Some(stem(path)),
            },
            None => Some(stem(path)),
        };
        let document = source(path, size, turn, read)?;
        let count = document.get_pages().len() as u32;
        let pages = match spec
            .pages
            .as_ref()
            .and_then(|pages| pages[index].as_deref())
        {
            Some(selection) => assembly::page_numbers(selection, Some(count))?,
            None => (1..=count).collect(),
        };
        parts.push((document, pages, label));
    }
    let document = assembly::assemble(parts)?;
    let open = spec.open.unwrap_or(spec.out.is_none());
    Ok(BatchAssembly::Combined {
        document: Box::new(document),
        path: spec.out,
        open,
    })
}

fn source(
    path: &Path,
    size: Option<&Value>,
    turn: Option<bool>,
    read: &impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<Document, String> {
    let ext = extension(path);
    if ext == "pdf" {
        return pdf::parse_unencrypted(&read(path)?, &path.to_string_lossy());
    }
    if matches!(ext.as_str(), "png" | "jpeg" | "jpg" | "tif" | "tiff") {
        let mut args = json!({"from":"images","paths":[path]});
        if let Some(size) = size {
            args["page_size"] = size.clone();
        }
        if let Some(turn) = turn {
            args["page_turn"] = json!(turn);
        }
        return create::make(args, read).map(|(pdf, _)| pdf);
    }
    if matches!(ext.as_str(), "txt" | "md") {
        return create::make(json!({"from":"text","path":path}), read).map(|(pdf, _)| pdf);
    }
    Err(format!(
        "{}: no qualified converter for this file type",
        path.display()
    ))
}

pub(crate) fn split(
    pdf: &Document,
    name: &str,
    value: Value,
) -> Result<(PathBuf, Vec<Part>), String> {
    let spec: Split = parse("doc_split", value)?;
    let count = pdf.get_pages().len() as u32;
    if count == 0 {
        return Err(String::from("the input PDF has no pages"));
    }
    let selected = usize::from(spec.every.is_some())
        + usize::from(spec.before.is_some())
        + usize::from(spec.bookmarks)
        + usize::from(spec.max_mb.is_some());
    if selected != 1 {
        return Err(String::from(
            "Choose one splitting method using every, before, bookmarks set to true, or max_mb",
        ));
    }
    let mut boundaries = BTreeSet::from([1, count + 1]);
    if let Some(every) = spec.every {
        if every == 0 {
            return Err(String::from("every must be at least 1"));
        }
        boundaries.extend((1..=count).step_by(every as usize));
    } else if let Some(before) = spec.before {
        if before.is_empty() || before.contains(&0) {
            return Err(String::from("before needs positive page numbers"));
        }
        boundaries.extend(before.into_iter().filter(|page| *page <= count));
    } else if spec.bookmarks {
        let result = navigation::execute("bookmark_list", json!({"doc":1,"limit":1000}), pdf)?;
        let entries = result["bookmarks"]
            .as_array()
            .ok_or_else(|| String::from("cannot read top-level bookmarks"))?;
        if entries.is_empty() {
            return Err(String::from(
                "Splitting by bookmarks requires a root bookmark",
            ));
        }
        if result["truncated"] == true {
            return Err(String::from("too many bookmarks to split"));
        }
        boundaries.extend(
            entries
                .iter()
                .filter_map(|item| item["page"].as_u64())
                .filter_map(|p| u32::try_from(p).ok())
                .filter(|p| *p > 0 && *p <= count),
        );
    } else if let Some(mb) = spec.max_mb {
        if !mb.is_finite() || mb <= 0.0 {
            return Err(String::from("max_mb must be positive"));
        }
        if count > 400 {
            return Err(String::from(
                "size-based splitting supports at most 400 pages",
            ));
        }
        let limit = (mb * 1024.0 * 1024.0) as usize;
        let mut start = 1;
        for end in 2..=count {
            let mut part = assembly::subset(pdf, &(start..=end).collect::<Vec<_>>())?;
            if encode(&mut part)?.len() > limit {
                boundaries.insert(end);
                start = end;
            }
        }
    }
    let boundaries: Vec<_> = boundaries.into_iter().collect();
    let mut parts = Vec::with_capacity(boundaries.len() - 1);
    for (index, bounds) in boundaries.windows(2).enumerate() {
        let first = bounds[0];
        let last = bounds[1] - 1;
        let mut part = assembly::subset(pdf, &(first..=last).collect::<Vec<_>>())?;
        let path = spec
            .out_dir
            .join(format!("{}-part{}.pdf", stem(Path::new(name)), index + 1));
        parts.push(Part {
            path,
            bytes: encode(&mut part)?,
            metadata: json!({"first_page":first,"last_page":last}),
        });
    }
    check_parts(&parts)?;
    Ok((spec.out_dir, parts))
}

fn check_parts(parts: &[Part]) -> Result<(), String> {
    if parts.iter().map(|part| part.bytes.len()).sum::<usize>() > MAX_PART_BYTES {
        return Err(String::from(
            "combined outputs exceed the 128 MiB publication budget",
        ));
    }
    Ok(())
}

pub(crate) fn encode(document: &mut Document) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    document
        .save_to(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn parse<T: serde::de::DeserializeOwned>(tool: &str, value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| format!("{tool}: {error}"))
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("document")
        .to_owned()
}
