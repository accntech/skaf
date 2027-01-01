use std::path::PathBuf;

use lopdf::Document;
use serde::Deserialize;
use serde_json::{Value, json};

use super::storage::{output_directory, read_source, write_document, write_fresh_output};
use super::{
    MAX_OPEN_BYTES, NoArguments, Session, SessionDocument, SessionEdit, document_id, get_document,
    input,
};
use crate::automation::filesystem::Root;
use crate::automation::ocr::{self as ocr, Options, Recognition};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    doc: usize,
    review: usize,
    corrections: Option<Vec<ocr::Correction>>,
    out: Option<PathBuf>,
    output_mode: Option<String>,
    discard: Option<bool>,
}

#[derive(Default)]
pub(super) enum ReviewSlot {
    #[default]
    Empty,
    Retained {
        id: usize,
        recognition: Recognition,
    },
}

enum ReviewAction {
    Discard,
    Apply(Recognition),
}

impl ReviewSlot {
    fn prepare(&self, id: usize, discard: bool) -> Result<ReviewAction, String> {
        match self {
            Self::Retained {
                id: retained,
                recognition,
            } if *retained == id => {
                // Corrections and output can fail. Keep the original until delivery succeeds.
                Ok(if discard {
                    ReviewAction::Discard
                } else {
                    ReviewAction::Apply(recognition.clone())
                })
            }
            Self::Retained { .. } | Self::Empty => Err("missing or expired OCR review".into()),
        }
    }

    pub(super) fn invalidate(&mut self) {
        *self = Self::Empty;
    }
}

fn deliver(
    item: &mut SessionDocument,
    root: Option<&Root>,
    review: Recognition,
    mode: Option<&str>,
    out: Option<PathBuf>,
    mut response: Value,
) -> Result<Value, String> {
    match (mode.unwrap_or("searchable"),out){
        ("searchable",None)=>{
            if let Some(edit)=review.apply(&mut item.pdf,false)?{
                item.record_applied(SessionEdit::Ocr(edit));
            }
        }
        ("editable",Some(path))=>{
            let mut draft=item.pdf.clone();
            review.apply(&mut draft,true)?;
            let bytes=crate::automation::document::assembly::encode(&mut draft)?;
            response["out"]=json!(write_fresh_output(root,&path,&bytes)?);
        }
        _=>return Err("editable recognition requires an output path, searchable recognition edits the open document".into()),
    }
    Ok(response)
}

pub(super) fn run(tool: &str, value: Value, session: &mut Session) -> Result<Value, String> {
    let root = session.root.as_ref();
    match tool {
        "ocr_status" | "ocr_engines" => {
            let _: NoArguments = input(tool, value)?;
            Ok(ocr::status(tool))
        }
        "ocr_dictionary" => {
            let options: ocr::DictionaryRequest = input(tool, value)?;
            let path = options.path.clone();
            let exists = match root {
                Some(r) => r.exists(&path)?,
                None => path.try_exists().map_err(|e| e.to_string())?,
            };
            let (path, original) = if exists {
                let (path, bytes) = read_source(root, &path, 8 * 1024 * 1024)?;
                (path, Some(bytes))
            } else {
                (path, None)
            };
            let (mut result, data) = options.update(original.as_deref())?;
            let saved = if let Some(bytes) = data {
                if let Some(source) = original {
                    if read_source(root, &path, 8 * 1024 * 1024)?.1 != source {
                        return Err("dictionary changed before save".into());
                    }
                    match root {
                        Some(root) => root.save_document_bytes(&path, &bytes)?,
                        None => write_document(&path, &bytes)?,
                    }
                } else {
                    write_fresh_output(root, &path, &bytes)?
                }
            } else {
                path
            };
            result["path"] = json!(saved);
            Ok(result)
        }
        "ocr_review_apply" => {
            let request: Review = input(tool, value)?;
            let item = get_document(&mut session.documents, request.doc)?;
            item.allow_document_access()?;
            let id = request.review;
            let mut review = match item.review.prepare(id, request.discard == Some(true))? {
                ReviewAction::Discard => {
                    item.review.invalidate();
                    return Ok(json!({"discarded":id}));
                }
                ReviewAction::Apply(review) => review,
            };
            review.correct(request.corrections.unwrap_or_default())?;
            let result = json!({"review":id,"applied":review.count()});
            let result = deliver(
                item,
                root,
                review,
                request.output_mode.as_deref(),
                request.out,
                result,
            )?;
            item.review.invalidate();
            Ok(result)
        }
        "ocr_recognize_files" => {
            recognize_files(value, root, MAX_OPEN_BYTES - session.opened_bytes)
        }
        _ => {
            let id = document_id(tool, &value)?;
            let options: Options = input(tool, value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let review = ocr::recognize(&item.pdf, &options)?;
            let mut result = review.report(tool == "ocr_words");
            if tool == "ocr_words" {
                if options.retain_review == Some(true) {
                    session.next_review += 1;
                    item.review = ReviewSlot::Retained {
                        id: session.next_review,
                        recognition: review,
                    };
                    result["review"] = json!(session.next_review);
                }
                Ok(result)
            } else {
                deliver(
                    item,
                    root,
                    review,
                    options.output_mode.as_deref(),
                    options.out,
                    result,
                )
            }
        }
    }
}

fn recognize_files(mut args: Value, root: Option<&Root>, budget: u64) -> Result<Value, String> {
    let paths: Vec<PathBuf> = input("ocr_recognize_files", args["paths"].take())?;
    let folder: PathBuf = input("ocr_recognize_files", args["folder"].take())?;
    let fields = args.as_object_mut().ok_or("expected OCR options")?;
    fields.remove("paths");
    fields.remove("folder");
    let options: Options = input("ocr_recognize_files", args)?;
    if paths.is_empty()
        || paths.len() > 1000
        || options.out.is_some()
        || options.output_mode.is_some()
        || options.pages.is_some()
        || options.region.is_some()
    {
        return Err("invalid batch recognition settings".into());
    }
    let mut files = vec![];
    let mut words = 0;
    let mut skipped = 0;
    let mut remaining = budget;
    output_directory(root, &folder)?;
    for path in paths {
        let (path, bytes) = read_source(root, &path, remaining)?;
        remaining -= bytes.len() as u64;
        let mut pdf = Document::load_mem(&bytes).map_err(|e| e.to_string())?;
        if pdf.was_encrypted()
            || pdf.is_encrypted()
            || pdf
                .objects
                .values()
                .any(|v| v.as_dict().is_ok_and(|d| d.has(b"ByteRange")))
        {
            return Err("recognition cannot rewrite protected or signed files".into());
        }
        let review = ocr::recognize(&pdf, &options)?;
        let skipped_pages = review.skipped();
        if options.skip_text_files == Some(true) && !skipped_pages.is_empty() {
            skipped += 1;
            files.push(json!({"path":path,"skipped":"Found existing text in the input file"}));
            continue;
        }
        review.apply(&mut pdf, false)?;
        let destination = folder.join(path.file_name().ok_or("missing PDF filename")?);
        let output = write_fresh_output(
            root,
            &destination,
            &crate::automation::document::assembly::encode(&mut pdf)?,
        )?;
        words += review.count();
        files.push(json!({"path":path,"output":output,"words":review.count(),"skipped_pages":skipped_pages}));
    }
    Ok(
        json!({"files":files,"words":words,"recognized":files.len()-skipped,"skipped_files":skipped}),
    )
}
