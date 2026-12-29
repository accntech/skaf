use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use lopdf::{Dictionary, Document, IncrementalDocument, Object, ObjectId, dictionary, text_string};

use crate::automation::protection::{self, ReaderOperation};
use crate::{Error, pdf};

const MAX_PAGE_SELECTION: usize = 1_000_000;

enum Operation<'a> {
    Rotate(Vec<usize>, i64),
    Delete(Vec<usize>),
    Move(usize, usize),
    Insert(usize),
    Metadata(&'static str, &'a str),
}

struct Options<'a> {
    input: &'a str,
    output: &'a str,
    full: bool,
    password: Option<&'a str>,
    operations: Vec<Operation<'a>>,
}

pub(super) fn run(args: &[String]) -> Result<(), Error> {
    let options = parse(args)?;
    let pdf = pdf::open_pdf(options.input, options.password)?;
    pdf.require(ReaderOperation::Owner)?;
    let pdf::OpenPdf {
        bytes: source,
        document: previous,
        protection,
    } = pdf;
    let full = options.full
        || protection.is_some()
        || previous.xref_start == 0
        || options
            .operations
            .iter()
            .any(|operation| matches!(operation, Operation::Delete(_)));
    let (mut document, previous) = if full {
        (previous, None)
    } else {
        (previous.clone(), Some(previous))
    };
    let mut pages: Vec<_> = document.page_iter().collect();
    if pages.is_empty() {
        return Err("edit: the document contains no pages".to_owned().into());
    }
    let original_pages = pages.clone();
    let mut removed = BTreeSet::new();

    for operation in options.operations {
        match operation {
            Operation::Rotate(numbers, degrees) => {
                for number in numbers {
                    let page = page_at(&pages, number, "--rotate")?;
                    let inherited = inherited_values(&document, page)?;
                    let current = inherited
                        .get(b"Rotate")
                        .ok()
                        .map(Object::as_i64)
                        .transpose()
                        .map_err(|error| format!("edit: invalid page rotation: {error}"))?
                        .unwrap_or(0);
                    let angle = (current.rem_euclid(360) + degrees.rem_euclid(360)).rem_euclid(360);
                    document
                        .get_dictionary_mut(page)
                        .map_err(|error| format!("edit: {error}"))?
                        .set("Rotate", angle);
                }
            }
            Operation::Delete(numbers) => {
                let selected = numbers
                    .into_iter()
                    .map(|number| page_at(&pages, number, "--delete"))
                    .collect::<Result<BTreeSet<_>, _>>()?;
                if selected.len() == pages.len() {
                    return Err("Removing every page would leave an empty PDF"
                        .to_owned()
                        .into());
                }
                pages.retain(|id| !selected.contains(id));
                removed.extend(selected);
            }
            Operation::Move(from, to) => {
                let page = page_at(&pages, from, "--move source")?;
                validate_position(&pages, to, "--move target")?;
                pages.remove(from - 1);
                let target = (to - 1).min(pages.len());
                pages.insert(target, page);
            }
            Operation::Insert(position) => {
                validate_position(&pages, position, "--insert-blank")?;
                let id = document.add_object(dictionary! {
                    "Type" => "Page",
                    "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                    "Resources" => Dictionary::new(),
                });
                pages.insert(position - 1, id);
            }
            Operation::Metadata(key, value) => set_metadata(&mut document, key, value)?,
        }
    }

    if pages != original_pages {
        rebuild_page_order(&mut document, &pages)?;
    }
    if !removed.is_empty() {
        let reachable: BTreeSet<_> = document.traverse_objects(|_| {}).into_iter().collect();
        if removed.iter().any(|page| reachable.contains(page)) {
            return Err(
                "edit: a deleted page is referenced elsewhere in this document"
                    .to_owned()
                    .into(),
            );
        }
        document.prune_objects();
    }

    let output = Path::new(options.output);
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let describe = |error: &dyn std::fmt::Display| format!("{}: {error}", output.display());
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| describe(&error))?;
    match fs::symlink_metadata(output) {
        Ok(metadata) if metadata.is_file() => staged
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(|error| describe(&error))?,
        Ok(_) => {
            return Err(format!("{}: destination is not a regular file", output.display()).into());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(describe(&error).into()),
    }
    if let Some(protection) = protection {
        use std::io::Write as _;
        let bytes = protection::encode(&document, &protection)?;
        staged.write_all(&bytes).map_err(|error| describe(&error))?;
    } else if let Some(previous) = previous {
        let mut incremental = IncrementalDocument::create_from(source, previous);
        if let Ok(info) = document.trailer.get(b"Info") {
            incremental.new_document.trailer.set("Info", info.clone());
        }
        incremental.new_document.max_id = document.max_id;
        let original = incremental.get_prev_documents();
        let changes = document
            .objects
            .into_iter()
            .filter(|(id, object)| original.objects.get(id) != Some(object))
            .collect();
        incremental.new_document.objects = changes;
        incremental
            .save_to(staged.as_file_mut())
            .map_err(|error| describe(&error))?;
    } else {
        document
            .save_to(staged.as_file_mut())
            .map_err(|error| describe(&error))?;
    }
    staged
        .as_file()
        .sync_all()
        .map_err(|error| describe(&error))?;
    staged.persist(output).map_err(|error| describe(&error))?;
    Ok(())
}

fn set_metadata(document: &mut Document, key: &str, value: &str) -> Result<(), String> {
    let id = match document.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        Ok(Object::Dictionary(direct)) => {
            let id = document.add_object(direct.clone());
            document.trailer.set("Info", id);
            id
        }
        Ok(Object::Null) | Err(_) if value.is_empty() => return Ok(()),
        Ok(Object::Null) | Err(_) => {
            let id = document.add_object(Dictionary::new());
            document.trailer.set("Info", id);
            id
        }
        Ok(_) => return Err("edit: invalid document information dictionary".to_owned()),
    };
    let metadata = document
        .get_dictionary_mut(id)
        .map_err(|error| format!("edit: {error}"))?;
    if value.is_empty() {
        metadata.remove(key.as_bytes());
    } else {
        metadata.set(key, text_string(value));
    }
    Ok(())
}

fn rebuild_page_order(document: &mut Document, pages: &[ObjectId]) -> Result<(), String> {
    let explain = |error| format!("edit: invalid page tree: {error}");
    let catalog = document.catalog().map_err(explain)?;
    if catalog.has(b"PageLabels") {
        return Err(
            "edit: changing order in a document with custom page labels is unsupported".to_owned(),
        );
    }
    let root = catalog
        .get(b"Pages")
        .and_then(Object::as_reference)
        .map_err(explain)?;
    for &page in pages {
        let values = inherited_values(document, page)?;
        let dictionary = document.get_dictionary_mut(page).map_err(explain)?;
        for (key, value) in values.iter() {
            dictionary.set(key.clone(), value.clone());
        }
        dictionary.set("Parent", root);
    }
    let root = document.get_dictionary_mut(root).map_err(explain)?;
    root.set(
        "Kids",
        pages
            .iter()
            .copied()
            .map(Object::Reference)
            .collect::<Vec<_>>(),
    );
    root.set("Count", pages.len() as i64);
    Ok(())
}

fn inherited_values(document: &Document, page: ObjectId) -> Result<Dictionary, String> {
    let mut id = page;
    let mut values = Dictionary::new();
    for _ in 0..64 {
        let dictionary = document
            .get_dictionary(id)
            .map_err(|error| format!("edit: invalid page dictionary: {error}"))?;
        for key in [b"Resources".as_slice(), b"MediaBox", b"CropBox", b"Rotate"] {
            if !values.has(key)
                && let Ok(value) = dictionary.get(key)
            {
                values.set(key, value.clone());
            }
        }
        id = match dictionary.get(b"Parent") {
            Ok(parent) => parent
                .as_reference()
                .map_err(|error| format!("edit: invalid page parent: {error}"))?,
            Err(_) => return Ok(values),
        };
    }
    Err("edit: page tree exceeds the supported depth".to_owned())
}

fn page_at(pages: &[ObjectId], number: usize, flag: &str) -> Result<ObjectId, String> {
    pages.get(number - 1).copied().ok_or_else(|| {
        format!("{flag}: page {number} does not exist; after the earlier options the document has {} pages", pages.len())
    })
}

fn validate_position(pages: &[ObjectId], number: usize, flag: &str) -> Result<(), String> {
    if number > pages.len() + 1 {
        return Err(format!(
            "{flag} {number} is past the end: it must be between 1 and {} (the document has {} pages)",
            pages.len() + 1,
            pages.len()
        ));
    }
    Ok(())
}

fn page_number(value: &str) -> Result<usize, String> {
    value
        .trim()
        .parse()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| format!("bad page number {value:?}"))
}

fn page_selection(text: &str, remaining: &mut usize) -> Result<Vec<usize>, String> {
    let mut pages = Vec::new();
    for item in text.split(',') {
        let (start, end) = if let Some((start, end)) = item.split_once('-') {
            (page_number(start)?, page_number(end)?)
        } else {
            let page = page_number(item)?;
            (page, page)
        };
        if end < start {
            return Err(format!("range {item:?} must list the lower page first"));
        }
        let length = end - start + 1;
        *remaining = remaining
            .checked_sub(length)
            .ok_or_else(|| format!("edit: page selections exceed {MAX_PAGE_SELECTION} entries"))?;
        pages.extend(start..=end);
    }
    Ok(pages)
}

fn parse(args: &[String]) -> Result<Options<'_>, String> {
    let mut input = None;
    let mut output = None;
    let mut full = false;
    let mut password = None;
    let mut operations = Vec::new();
    let mut remaining = MAX_PAGE_SELECTION;
    let mut arguments = args.iter().map(String::as_str);
    while let Some(argument) = arguments.next() {
        if argument == "--full" {
            full = true;
            continue;
        }
        if !argument.starts_with('-') {
            if input.replace(argument).is_some() {
                return Err(format!(
                    "edit: unexpected argument {argument:?} (one input file, then options)"
                ));
            }
            continue;
        }
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("edit: {argument} requires a value"))
        };
        let operation = match argument {
            "--out" => {
                output.get_or_insert(value()?);
                continue;
            }
            "--password" => {
                let value = value()?;
                if value.starts_with("--") {
                    return Err("edit: --password requires a value".into());
                }
                password.get_or_insert(value);
                continue;
            }
            "--rotate" => {
                let (selection, degrees) = value()?
                    .split_once(':')
                    .ok_or("bad --rotate: expected pages:degrees")?;
                let degrees: i64 = degrees.trim().parse().map_err(|_| "bad --rotate degrees")?;
                if degrees.rem_euclid(90) != 0 {
                    return Err(format!(
                        "bad --rotate degrees: expected a multiple of 90, got {degrees}"
                    ));
                }
                Operation::Rotate(page_selection(selection, &mut remaining)?, degrees)
            }
            "--delete" => Operation::Delete(page_selection(value()?, &mut remaining)?),
            "--move" => {
                let (from, to) = value()?
                    .split_once(':')
                    .ok_or("bad --move: expected source:target")?;
                Operation::Move(page_number(from)?, page_number(to)?)
            }
            "--insert-blank" => Operation::Insert(page_number(value()?)?),
            "--title" => Operation::Metadata("Title", value()?),
            "--author" => Operation::Metadata("Author", value()?),
            _ => return Err(format!("edit: unknown option {argument:?}")),
        };
        operations.push(operation);
    }
    Ok(Options {
        input: input.ok_or("edit: missing input PDF")?,
        output: output.ok_or("edit: --out is required")?,
        full,
        password,
        operations,
    })
}
