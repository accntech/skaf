use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lopdf::{Dictionary, Document, LoadOptions, Object, text_string};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry;
use super::storage::{
    access_bytes, document_bytes, filename, output_directory, publish_parts, read_checked,
    read_source, write_document, write_fresh_output,
};
use super::{
    MAX_DOCUMENTS, MAX_OPEN_BYTES, NoArguments, Raster, RotationChange, Session, SessionDocument,
    SessionEdit, document_id, get_document, inherited_rotation, input, new_document_result, office,
    png_page, preview, printers, recognition, recognition_image, register, scripts, summary_with,
};
use crate::automation::filesystem::Root;
use crate::automation::security::protection::{self, Opened, ReaderOperation};
use crate::automation::{
    actions, analysis, annotations, commands, content, document, filesystem, forms, ocr, output,
    pages, security,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    doc: usize,
    #[serde(default)]
    discard_changes: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentArgument {
    doc: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    doc: usize,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentOutput {
    doc: usize,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentBatch {
    paths: Vec<PathBuf>,
    out_dir: PathBuf,
    steps: Vec<String>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    recursive: bool,
    #[serde(default)]
    stop_on_error: bool,
    skip_text_pages: Option<bool>,
    dpi: Option<f32>,
    ppi: Option<f32>,
    quality: Option<u32>,
    language: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Describe {
    doc: usize,
    box_pages: Option<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspect {
    doc: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetInfo {
    doc: usize,
    key: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    path: String,
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotate {
    doc: usize,
    pages: Option<Vec<u32>>,
    degrees: i64,
    #[serde(default)]
    orientation: Orientation,
    #[serde(default)]
    subset: Subset,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Orientation {
    #[default]
    All,
    Landscape,
    Portrait,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Subset {
    #[default]
    All,
    Even,
    Odd,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    doc: usize,
    path: Option<PathBuf>,
    full: Option<bool>,
    #[serde(default)]
    flatten_fill_sign: bool,
}

pub(super) fn execute(
    tool: &str,
    value: Value,
    image_output: Option<&str>,
    session: &mut Session,
) -> Result<Value, String> {
    // Serde also accepts positional arrays for structs. The scripting protocol
    // only permits named arguments, including for tools without required fields.
    let value = match value {
        Value::Null => json!({}),
        Value::Object(_) => value,
        _ => return Err("expected a JSON object for tool arguments".into()),
    };
    match tool {
        "doc_open" => {
            let step: Open = input(tool, value)?;
            if session.documents.len() >= MAX_DOCUMENTS {
                return Err(format!(
                    "at most {MAX_DOCUMENTS} open documents are supported"
                ));
            }
            let (path, source) = read_source(
                session.root.as_ref(),
                Path::new(&step.path),
                MAX_OPEN_BYTES - session.opened_bytes,
            )?;
            let options = LoadOptions::with_password(step.password.as_deref().unwrap_or_default());
            let mut pdf = Document::load_mem_with_options(&source, options)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if pdf.is_encrypted() {
                return Err(String::from("the password is incorrect"));
            }
            let encrypted = pdf.was_encrypted();
            let initial_security = protection::opened(&pdf, step.password.as_deref())?;
            if encrypted && initial_security.is_none() {
                return Err("missing security information".into());
            }
            forms::layout_xdp(&mut pdf);
            session.opened_bytes += source.len() as u64;
            let item = SessionDocument {
                pdf,
                name: filename(&path),
                path: Some(path),
                file_size: source.len() as u64,
                source,
                initial_security,
                encrypted,
                comments_hidden: false,
                generation: 0,
                layers: Default::default(),
                palette: None,
                vm: Default::default(),
                review: None,
                history: Vec::new(),
                position: 0,
                saved_position: Some(0),
                require_clean_copy: false,
            };
            Ok(register(session, item))
        }
        "doc_create" => {
            if session.documents.len() >= MAX_DOCUMENTS {
                return Err(format!(
                    "at most {MAX_DOCUMENTS} open documents are supported"
                ));
            }
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let (pdf, name) = document::create::make(value, |path| {
                let (_, bytes) = read_source(session.root.as_ref(), path, remaining.get())?;
                remaining.set(remaining.get() - bytes.len() as u64);
                Ok(bytes)
            })?;
            let item = SessionDocument {
                pdf,
                path: None,
                name: Some(name),
                source: Vec::new(),
                file_size: 0,
                encrypted: false,
                initial_security: None,
                comments_hidden: false,
                generation: 0,
                layers: Default::default(),
                palette: None,
                vm: Default::default(),
                review: None,
                history: Vec::new(),
                position: 0,
                saved_position: None,
                require_clean_copy: false,
            };
            Ok(register(session, item))
        }
        "doc_list" => {
            let _: NoArguments = input(tool, value)?;
            let documents: Vec<_> = session
                .documents
                .iter()
                .map(|(id, item)| item.summary(*id))
                .collect();
            Ok(json!({"documents":documents}))
        }
        "doc_initial_view" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (extras, change) = document::view::view(&item.pdf, value)?;
            if let Some(change) = change {
                change.apply(&mut item.pdf, true)?;
                item.record_applied(SessionEdit::Viewer(change));
                Ok(summary_with(item.summary(id), extras))
            } else {
                Ok(extras)
            }
        }
        "doc_info" => {
            let step: Describe = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.describe(step.doc, step.box_pages.as_deref())
        }
        "doc_inspect" => {
            let step: Inspect = input(tool, value)?;
            let describe = |id, item: &SessionDocument| item.describe(id, None);
            if let Some(id) = step.doc {
                return describe(id, get_document(&mut session.documents, id)?);
            }
            let entries = session
                .documents
                .iter()
                .map(|(id, item)| describe(*id, item))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"documents":entries}))
        }
        "doc_set_info" => {
            let step: SetInfo = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.allow_document_access()?;
            if step.key.is_empty() || step.key.len() > 1024 || step.value.len() > 1024 * 1024 {
                return Err(String::from(
                    "doc_set_info: invalid information key or value length",
                ));
            }
            let before = item.pdf.trailer.get(b"Info").ok().cloned();
            let mut metadata = match before.as_ref() {
                Some(Object::Null) | None => Dictionary::new(),
                Some(value) => item
                    .pdf
                    .dereference(value)
                    .and_then(|(_, value)| value.as_dict())
                    .map_err(|error| {
                        format!("doc_set_info: invalid document information dictionary: {error}")
                    })?
                    .clone(),
            };
            if step.value.is_empty() {
                metadata.remove(step.key.as_bytes());
            } else {
                metadata.set(step.key.as_bytes().to_vec(), text_string(&step.value));
            }
            let after = item.pdf.add_object(metadata);
            let edit = SessionEdit::Info {
                label: format!("Change {}", step.key),
                before,
                after,
            };
            edit.apply(&mut item.pdf, true)?;
            item.record_applied(edit);
            Ok(item.summary(step.doc))
        }
        "doc_close" => {
            let step: Close = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            if item.dirty() && !step.discard_changes {
                return Err(format!("document {} has unsaved changes", step.doc));
            }
            session.opened_bytes -= item.source.len() as u64;
            session.documents.remove(&step.doc);
            Ok(json!({"closed":step.doc}))
        }
        "page_rotate" => {
            let step: Rotate = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.require_permission(ReaderOperation::Assemble)?;
            let changes = rotation_changes(&item.pdf, &step)?;
            let changed = changes.len();
            let edit = SessionEdit::Rotation(changes);
            edit.apply(&mut item.pdf, true)?;
            item.record_applied(edit);
            let mut result = item.summary(step.doc);
            result["rotated"] = json!(changed);
            Ok(result)
        }
        "edit_undo" | "edit_redo" => {
            let step: DocumentArgument = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            if tool == "edit_undo" {
                let target = item
                    .position
                    .checked_sub(1)
                    .ok_or_else(|| String::from("nothing to undo"))?;
                let edit = &item.history[target];
                edit.apply(&mut item.pdf, false)?;
                item.require_clean_copy |= edit.changes_private_data();
                item.generation += 1;
                item.vm.reset();
                item.review = None;
                item.position = target;
                Ok(json!({"document":item.summary(step.doc),"undone":edit.label()}))
            } else {
                let changes = item
                    .history
                    .get(item.position)
                    .ok_or_else(|| String::from("nothing to redo"))?;
                changes.apply(&mut item.pdf, true)?;
                item.require_clean_copy |= changes.changes_private_data();
                item.generation += 1;
                item.vm.reset();
                item.review = None;
                item.position += 1;
                Ok(json!({"document":item.summary(step.doc),"redone":changes.label()}))
            }
        }
        "page_add_text" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (index, change) = content::added_text::add(&mut item.pdf, value)?;
            item.record_applied(SessionEdit::AddText(Box::new(change)));
            let mut result = item.summary(id);
            result["index"] = json!(index);
            Ok(result)
        }
        "printers" | "printer_papers" | "printer_options" | "print_color_profiles" => {
            printers::run(tool, value)
        }
        "fill_sign_date_format" => session.dates.configure(value),
        "doc_export_office" => office::run(session, value),
        "layer_set" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            item.layers.set(&item.pdf, value)
        }
        "view_reading_colors" => preview::configure(session, value),
        "page_render" | "render_preview" => {
            let (step, limit) = if tool == "render_preview" {
                let (step, limit) = preview::raster(session, value)?;
                (step, Some(limit))
            } else {
                (input::<Raster>(tool, value)?, None)
            };
            let item = get_document(&mut session.documents, step.doc)?;
            item.require_permission(ReaderOperation::Copy)?;
            let (png, width, height) = png_page(
                &item.pdf,
                &step,
                item.comments_hidden,
                Some(&item.layers),
                item.palette.as_ref(),
                limit,
            )?;
            match image_output {
                Some(path) => {
                    let path = write_fresh_output(session.root.as_ref(), Path::new(path), &png)?;
                    Ok(json!({"image":path,"width":width,"height":height}))
                }
                None => Ok(
                    json!({"image":"png","width":width,"height":height,"bytes":png.len(),
                    "hint":"Save the image with --out preview.png"}),
                ),
            }
        }
        "doc_rename" => {
            let step: Rename = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            let path = item
                .path
                .as_ref()
                .ok_or("save the document before renaming it")?;
            if item.dirty() {
                return Err("save pending changes before renaming the document".into());
            }
            let (_, current) = read_source(session.root.as_ref(), path, MAX_OPEN_BYTES)?;
            if current != item.source {
                return Err("the document changed since it was opened".into());
            }
            let path = filesystem::rename_pdf(session.root.as_ref(), path, &step.name)?;
            item.name = filename(&path);
            item.path = Some(path);
            Ok(json!({"document":item.summary(step.doc),"name":item.name,"path":item.path}))
        }
        "doc_export_images" => {
            let step: output::export::Request = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.require_permission(ReaderOperation::Copy)?;
            let (parts, order) =
                step.render(&item.pdf, item.name.as_deref().unwrap_or("Document.pdf"))?;
            output_directory(session.root.as_ref(), &step.folder)?;
            let paths = publish_parts(session.root.as_ref(), &parts)?;
            let files: Vec<_> = order.iter().map(|i| &paths[*i]).collect();
            Ok(json!({"files":files,"count":files.len()}))
        }
        "doc_protect" | "doc_unprotect" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (state, security) = if tool == "doc_protect" {
                let (state, security) = protection::protect(&item.pdf, value)?;
                (Some(Box::new(state)), security)
            } else {
                (
                    None,
                    protection::unprotect(
                        &item.pdf,
                        item.protection().is_some_and(|s| s.owner),
                        value,
                    )?,
                )
            };
            item.record_applied(SessionEdit::Security(state));
            let mut summary = item.summary(id);
            summary["security"] = security;
            Ok(summary)
        }
        "doc_print" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            let mut value = value;
            let (force_raster, maximum_dpi) = item
                .protection()
                .map(Opened::print_limits)
                .transpose()?
                .unwrap_or_default();
            if force_raster {
                value["as_image"] = json!(true);
            }
            if let Some(maximum) = maximum_dpi {
                let dpi = value
                    .get("dpi")
                    .map(|v| v.as_f64().ok_or("invalid print dpi"))
                    .transpose()?
                    .unwrap_or(300.);
                if !(72.0..=600.).contains(&dpi) {
                    return Err("print dpi must be between 72 and 600".into());
                }
                value["dpi"] = json!(dpi.min(maximum));
            }
            let job = printers::prepare_job(&mut value)?;
            enum Destination {
                Queue(printers::PrintJob),
                File(PathBuf),
            }
            let destination = if let Some(job) = job {
                Destination::Queue(job)
            } else {
                let path: PathBuf = serde_json::from_value(value["path"].clone())
                    .map_err(|_| "doc_print requires a path or printer")?;
                Destination::File(path)
            };
            let icc = printers::output_profile(&value, session.root.as_ref())?;
            let mut source = item.pdf.clone();
            if let Ok(properties) = source
                .catalog()
                .and_then(|catalog| catalog.get(b"OCProperties"))
                .cloned()
            {
                for number in source.get_pages().into_keys() {
                    source
                        .catalog_mut()
                        .map_err(|e| e.to_string())?
                        .set("OCProperties", properties.clone());
                    item.layers.apply(&mut source, number)?;
                }
            }
            let (bytes, mut report) = output::print::print(
                source,
                value,
                item.name.as_deref().unwrap_or("Untitled.pdf"),
                icc,
            )?;
            match destination {
                Destination::Queue(queue) => queue.submit(&bytes, report),
                Destination::File(path) => {
                    report["path"] =
                        json!(write_fresh_output(session.root.as_ref(), &path, &bytes)?);
                    Ok(report)
                }
            }
        }
        "sign_windows_ids" | "sign_keychain_ids" => security::signatures::native_list(tool, value),
        "sign_id_create" | "sign_trust" | "sign_document" | "sign_list" => {
            use crate::automation::security::signatures;
            let root = session.root.as_ref();
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let read = |p: &Path| read_checked(root, p, &remaining);
            if tool == "sign_id_create" {
                return signatures::create(value, |p, bytes| write_fresh_output(root, p, bytes));
            }
            if tool == "sign_trust" {
                return signatures::trust(&mut session.trust, value, read);
            }
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if tool == "sign_list" {
                if item.dirty() && signatures::has_signature(&item.pdf) {
                    return Err("save changes before verifying signed bytes".into());
                }
                return signatures::list(&item.pdf, &item.source, &session.trust, value);
            }
            if item.protection().is_some() || item.pending_removal() {
                return Err(
                    "sign an unprotected document after completing any pending removals".into(),
                );
            }
            let retained = session.opened_bytes - item.source.len() as u64;
            let signed = signatures::sign(&item.pdf, &session.trust, value, read, |p, bytes| {
                if bytes.len() as u64 > MAX_OPEN_BYTES - retained {
                    return Err("signed document exceeds the session limit".into());
                }
                write_fresh_output(root, p, bytes)
            })?;
            item.name = filename(&signed.path);
            item.path = Some(signed.path);
            item.source = signed.bytes;
            item.file_size = item.source.len() as u64;
            item.pdf = signed.pdf;
            item.history.clear();
            item.encrypted = false;
            item.initial_security = None;
            item.review = None;
            item.vm.reset();
            item.position = 0;
            item.saved_position = Some(0);
            item.generation += 1;
            session.opened_bytes = retained + item.file_size;
            Ok(signed.result)
        }
        "doc_save" => {
            let step: Save = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            if step.flatten_fill_sign {
                item.allow_document_access()?;
            }
            if security::signatures::has_signature(&item.pdf)
                && (item.dirty() || step.full == Some(true) || step.flatten_fill_sign)
            {
                return Err("cannot rewrite a signed PDF while preserving its signature".into());
            }
            let in_place = step
                .path
                .as_ref()
                .is_none_or(|path| item.path.as_ref() == Some(path));
            let path = step
                .path
                .as_ref()
                .or(item.path.as_ref())
                .ok_or_else(|| String::from("doc_save: the document has no path"))?;
            if in_place && !item.source.is_empty() {
                let (_, current) = read_source(session.root.as_ref(), path, MAX_OPEN_BYTES)?;
                if current != item.source {
                    return Err(format!(
                        "{}: the file changed since it was opened or saved",
                        path.display()
                    ));
                }
            }
            let full = step.flatten_fill_sign || step.full.unwrap_or(!in_place);
            let sensitive = item.pending_removal();
            if sensitive && (in_place || step.full != Some(true)) {
                return Err("save the cleaned document to a new file with full=true".into());
            }
            let (bytes, incremental) = if security::signatures::has_signature(&item.pdf) {
                (item.source.clone(), false)
            } else if step.flatten_fill_sign {
                let mut snapshot = item.pdf.clone();
                forms::widgets::flatten(&mut snapshot)?;
                let bytes = match item.protection() {
                    Some(active) => protection::encode(&snapshot, active)?,
                    None => document::assembly::encode(&mut snapshot)?,
                };
                (bytes, false)
            } else {
                document_bytes(item, full)?
            };
            let old_size = item.source.len() as u64;
            let new_size = bytes.len() as u64;
            if new_size > MAX_OPEN_BYTES - (session.opened_bytes - old_size) {
                return Err(String::from(
                    "saved document exceeds the session input budget",
                ));
            }
            let path = if sensitive {
                write_fresh_output(session.root.as_ref(), path, &bytes)?
            } else {
                match &session.root {
                    Some(root) => root.save_document_bytes(path, &bytes)?,
                    None => write_document(path, &bytes)?,
                }
            };
            item.name = filename(&path);
            item.path = Some(path);
            item.encrypted = item.protection().is_some();
            item.source = bytes;
            item.file_size = new_size;
            session.opened_bytes = session.opened_bytes - old_size + new_size;
            item.saved_position = Some(item.position);
            item.require_clean_copy = false;
            Ok(
                json!({"bytes": new_size, "document": item.summary(step.doc), "incremental": incremental, "path": item.path}),
            )
        }
        "bookmark_suggest" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            pages::bookmarks::suggest(&item.pdf, value)
        }
        "bookmark_export" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (path, bytes, mut result) = pages::bookmarks::export(&item.pdf, value)?;
            if let Some(path) = path {
                result["path"] = json!(write_fresh_output(session.root.as_ref(), &path, &bytes)?);
            }
            Ok(result)
        }
        "bookmark_copy" => {
            let id = document_id(tool, &value)?;
            let from = value
                .get("from")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("bookmark_copy requires a source document")?;
            let source = get_document(&mut session.documents, from)?;
            source.allow_document_access()?;
            let pdf = source.pdf.clone();
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (extras, change) = pages::bookmarks::copy(&pdf, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Bookmark(change));
            Ok(summary_with(item.summary(id), extras))
        }
        name if pages::bookmarks::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (extras, change) = pages::bookmarks::change(name, &mut item.pdf, value, |path| {
                read_source(session.root.as_ref(), path, 16 * 1024 * 1024).map(|(_, data)| data)
            })?;
            item.record_applied(SessionEdit::Bookmark(change));
            Ok(summary_with(item.summary(id), extras))
        }
        "comments_hide" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Hide {
                doc: usize,
                hidden: Option<bool>,
            }
            let step: Hide = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.allow_document_access()?;
            item.comments_hidden = step.hidden.unwrap_or(true);
            Ok(json!({"hidden":item.comments_hidden}))
        }
        "comments_summarize" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (pdf, name, path, open) = annotations::comments::summary(
                &item.pdf,
                item.name.as_deref().unwrap_or("Document.pdf"),
                value,
            )?;
            new_document_result(session, pdf, path, open, name)
        }
        "comments_copy" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            annotations::comments::copy(
                &item.pdf,
                item.name.as_deref().unwrap_or("document.pdf"),
                value,
            )
        }
        "measure_export" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (path, bytes, mut result) = annotations::measure::export(&item.pdf, value)?;
            result["path"] = json!(write_fresh_output(session.root.as_ref(), &path, &bytes)?);
            Ok(result)
        }
        name if annotations::measure::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if annotations::measure::is_read(name, &value) {
                return annotations::measure::query(name, &item.pdf, value);
            }
            let (extras, change) = annotations::measure::change(name, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Measurement(change));
            Ok(summary_with(item.summary(id), extras))
        }
        "image_hit" | "image_save" | "doc_export_all_images" | "image_edit" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(if tool == "image_edit" {
                ReaderOperation::Owner
            } else {
                ReaderOperation::Copy
            })?;
            let root = session.root.as_ref();
            match tool {
                "image_hit" => content::images::hit(&item.pdf, value),
                "image_edit" => {
                    let change = content::images::edit(&mut item.pdf, value, |path| {
                        read_source(root, path, MAX_OPEN_BYTES - session.opened_bytes).map(|p| p.1)
                    })?;
                    item.record_applied(SessionEdit::Image(change));
                    Ok(item.summary(id))
                }
                "image_save" => {
                    let (path, bytes) = content::images::save(&item.pdf, value)?;
                    let path = write_fresh_output(root, &path, &bytes)?;
                    Ok(json!({"path":path,"bytes":bytes.len(),"format":"png"}))
                }
                _ => {
                    let (folder, parts, skipped) = content::images::all(
                        &item.pdf,
                        item.name.as_deref().unwrap_or("Document.pdf"),
                        value,
                    )?;
                    output_directory(root, &folder)?;
                    let paths = publish_parts(root, &parts)?;
                    let files: Vec<_> = parts
                        .into_iter()
                        .zip(paths)
                        .map(|(mut part, path)| {
                            part.metadata["path"] = json!(path);
                            part.metadata
                        })
                        .collect();
                    Ok(json!({"files":files,"count":files.len(),"skipped":skipped}))
                }
            }
        }
        name if forms::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(match name {
                "form_fields" => ReaderOperation::Copy,
                "form_fill" | "form_reset" => ReaderOperation::Fill,
                _ => ReaderOperation::Owner,
            })?;
            if let Some(result) = forms::read_tool(name, &item.pdf, &value)? {
                return Ok(result);
            }
            let (extras, change) = forms::change(name, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Form(change));
            Ok(summary_with(item.summary(id), extras))
        }
        name if analysis::accessibility::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            analysis::accessibility::inspect(name, &item.pdf, value)
        }
        "accessibility_review_record"
        | "accessibility_review_html"
        | "accessibility_review_save"
        | "accessibility_review_load"
        | "accessibility_report" => accessibility_output(tool, value, session),
        "doc_header_footers" | "doc_backdrops" | "doc_background" | "doc_header_footer"
        | "doc_watermark" | "doc_remove_marks" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if matches!(tool, "doc_header_footers" | "doc_backdrops") {
                return annotations::marks::query(tool, &item.pdf, &value);
            }
            let (extras, change) = annotations::marks::change(tool, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Mark(change));
            Ok(summary_with(item.summary(id), extras))
        }
        "doc_bates_multi" => {
            let root = session.root.as_ref();
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let report = annotations::marks::bates(
                value,
                |path| {
                    let (path, bytes) = read_source(root, path, remaining.get())?;
                    remaining.set(remaining.get() - bytes.len() as u64);
                    Ok((path, bytes))
                },
                |path| {
                    if let Some(root) = root {
                        root.fresh_path(path)
                    } else {
                        let parent = path
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or(Path::new("."));
                        if !parent.is_dir() || path.try_exists().map_err(|e| e.to_string())? {
                            return Err(format!("output is unavailable: {}", path.display()));
                        }
                        Ok(path.to_owned())
                    }
                },
                |path, bytes| write_fresh_output(root, path, bytes),
            )?;
            // Each validated input consumes a transient handle, even on a dry run.
            session.next_id += report["files"].as_array().map_or(0, Vec::len);
            Ok(report)
        }
        name if content::edit::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if content::edit::is_read(name) {
                return content::edit::query(name, &item.pdf, value);
            }
            let read = |path: &Path| {
                read_source(
                    session.root.as_ref(),
                    path,
                    MAX_OPEN_BYTES - session.opened_bytes,
                )
                .map(|p| p.1)
            };
            let (extras, change) = content::edit::change(name, &mut item.pdf, value, read)?;
            if !change.is_empty() {
                item.record_applied(SessionEdit::Content(change));
            }
            Ok(summary_with(item.summary(id), extras))
        }
        "ocr_words"
        | "ocr_recognize"
        | "ocr_recognize_files"
        | "ocr_review_apply"
        | "ocr_status"
        | "ocr_engines"
        | "ocr_dictionary" => recognition::run(tool, value, session),
        "doc_compare" | "doc_compare_report" | "doc_compare_mark" => {
            let id = document_id(tool, &value)?;
            let from = value["other"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("missing older document")?;
            let other = get_document(&mut session.documents, from)?;
            other.allow_document_access()?;
            let old_name = other.name.clone().unwrap_or_else(|| "Document.pdf".into());
            let old = other.pdf.clone();
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if tool == "doc_compare" {
                return analysis::compare::compare(&old, &item.pdf, value);
            }
            if tool == "doc_compare_report" {
                let (path, bytes) = analysis::compare::report(
                    &old,
                    &item.pdf,
                    &old_name,
                    item.name.as_deref().unwrap_or("Document.pdf"),
                    value,
                )?;
                let path = write_fresh_output(session.root.as_ref(), &path, &bytes)?;
                return Ok(json!({"path":path,"bytes":bytes.len()}));
            }
            let (result, changes) = analysis::compare::mark(&old, &mut item.pdf, value)?;
            for change in changes {
                item.record_applied(SessionEdit::Difference(change));
            }
            Ok(result)
        }
        "ocr_models" => ocr::models::list(value, session.root.as_ref(), ocr::roots()),
        "action_list" => actions::list(value),
        "action_run" => {
            let root = session.root.as_ref();
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            actions::run(
                value,
                |pdf, source| scripts::run_batch(pdf, source, session.js_enabled),
                |path| read_checked(root, path, &remaining),
                |path| output_directory(root, path),
                |path, bytes| {
                    let exists = match root {
                        Some(root) => root.exists(path)?,
                        None => path.try_exists().map_err(|e| e.to_string())?,
                    };
                    if exists {
                        return Ok(None);
                    }
                    write_fresh_output(root, path, bytes).map(Some)
                },
            )
        }
        "doc_audit_space" | "doc_optimize" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let before = if item.dirty() || item.source.is_empty() {
                document_bytes(item, true)?.0.len()
            } else {
                item.source.len()
            };
            if tool == "doc_audit_space" {
                let _: DocumentArgument = input(tool, value)?;
                return actions::audit_space(&item.pdf, before as u64);
            }
            actions::optimize(&item.pdf, before, value, |path, bytes| {
                write_fresh_output(session.root.as_ref(), path, bytes)
            })
        }
        "js_enabled"
        | "js_run"
        | "js_event"
        | "js_page"
        | "js_advance"
        | "js_document_scripts"
        | "js_set_document_script"
        | "form_actions"
        | "form_set_actions"
        | "form_set_script"
        | "link_run_javascript" => scripts::run(tool, value, session),
        "text_font_files" => content::fonts::discover(value, session.root.as_ref()),
        name if content::fonts::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if name == "text_fonts" {
                return content::fonts::query(name, &item.pdf, value);
            }
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let (result, change) = content::fonts::change(name, &mut item.pdf, value, |p| {
                read_checked(session.root.as_ref(), p, &remaining)
            })?;
            if !change.is_empty() {
                item.record_applied(SessionEdit::Font(change));
            }
            Ok(summary_with(item.summary(id), result))
        }
        name if matches!(
            name,
            "accessibility_tag_content"
                | "accessibility_find_untagged"
                | "accessibility_autotag_preview"
        ) || analysis::structure::names().contains(&name) =>
        {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            match name {
                "accessibility_autotag_preview" => {
                    return analysis::structure::preview(&item.pdf, value);
                }
                "accessibility_tag_content" => {
                    return analysis::structure::tag_content(&item.pdf, value);
                }
                "accessibility_find_untagged" => {
                    return analysis::structure::find_untagged(&item.pdf, value);
                }
                _ => {}
            }
            let (mut result, change) = analysis::structure::change(
                name,
                &mut item.pdf,
                item.name.as_deref().unwrap_or("Untitled.pdf"),
                value,
            )?;
            if let Some(change) = change {
                item.record_applied(SessionEdit::Structure(change));
            }
            if name == "accessibility_mark_untagged_artifact" {
                result["document"] = item.summary(id);
            }
            Ok(result)
        }
        "doc_export_data" | "doc_import_data" | "form_merge_data" | "form_focus" => {
            let root = session.root.as_ref();
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let read = |path: &Path| read_checked(root, path, &remaining);
            let write = |path: &Path, bytes: &[u8]| write_fresh_output(root, path, bytes);
            if tool == "form_merge_data" {
                return forms::data::merge(value, read, write);
            }
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            match tool {
                "doc_export_data" => item.require_permission(ReaderOperation::Copy)?,
                "doc_import_data" => {
                    // FDF and XFDF can include annotations as well as field values.
                    item.require_permission(ReaderOperation::Fill)?;
                    item.require_permission(ReaderOperation::Annotate)?;
                }
                _ => item.require_permission(ReaderOperation::Fill)?,
            }
            if tool == "form_focus" {
                return forms::data::focus(&item.pdf, value);
            }
            if tool == "doc_export_data" {
                return forms::data::export(
                    &item.pdf,
                    item.name.as_deref().unwrap_or("Untitled.pdf"),
                    value,
                    write,
                );
            }
            let (extras, change) = forms::data::import(&mut item.pdf, value, read)?;
            item.record_applied(SessionEdit::FormData(change));
            Ok(summary_with(item.summary(id), extras))
        }
        name if content::objects::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (extras, edit) = match name {
                "object_list" => {
                    return content::objects::list(&item.pdf, value, item.generation);
                }
                "object_copy" => {
                    let (extras, clipboard, edit) =
                        content::objects::copy(&mut item.pdf, value, item.generation)?;
                    session.clipboard = Some(clipboard);
                    let Some(edit) = edit else { return Ok(extras) };
                    (extras, edit)
                }
                "object_paste" => content::objects::paste(
                    &mut item.pdf,
                    value,
                    session.clipboard.as_mut().ok_or("clipboard is empty")?,
                )?,
                "object_move" => {
                    content::objects::move_objects(&mut item.pdf, value, item.generation)?
                }
                _ => return Err("unknown object operation".into()),
            };
            item.record_applied(SessionEdit::Objects(edit));
            Ok(summary_with(item.summary(id), extras))
        }
        "doc_hidden_info" | "doc_remove_hidden" | "standards_remove_id" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if tool == "doc_hidden_info" {
                return security::privacy::info(&item.pdf, value);
            }
            let (extras, change) = security::privacy::change(tool, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Privacy(change));
            Ok(summary_with(item.summary(id), extras))
        }
        name if forms::widgets::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if name == "comment_image_preview" {
                let (mut report, png) =
                    forms::widgets::preview(&item.pdf, value, recognition_image)?;
                if let Some(out) = image_output {
                    report["image"] = json!(write_fresh_output(
                        session.root.as_ref(),
                        Path::new(out),
                        &png
                    )?);
                } else {
                    report["image"] = json!("png");
                    report["bytes"] = json!(png.len());
                    report["hint"] = json!("Save the image with --out preview.png");
                }
                let mut image = json!({});
                for key in ["image", "width", "height", "hint", "bytes"] {
                    if let Some(value) = report.as_object_mut().unwrap().remove(key) {
                        image[key] = value;
                    }
                }
                return Ok(json!([report, image]));
            }
            if forms::widgets::is_read(name, &value) {
                return forms::widgets::query(name, &item.pdf, value);
            }
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let date = if name == "fill_sign_add" && value["type"] == "date" {
                Some(session.dates.today(&value)?)
            } else {
                None
            };
            let (extras, change) = forms::widgets::change(
                name,
                &mut item.pdf,
                value,
                |p| read_checked(session.root.as_ref(), p, &remaining),
                date,
            )?;
            if !change.is_empty() {
                item.record_applied(SessionEdit::Widget(change));
            }
            if name == "form_detect_fields" {
                return Ok(extras);
            }
            Ok(summary_with(item.summary(id), extras))
        }
        name if matches!(name, "print_inks" | "print_readiness")
            || output::press::names().contains(&name) =>
        {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if matches!(name, "print_inks" | "print_readiness") {
                return output::press::inspect(name, &item.pdf, value);
            }
            let (extras, change) = output::press::change(
                name,
                &mut item.pdf,
                item.name.as_deref().unwrap_or("Untitled.pdf"),
                value,
            )?;
            let changed = change.is_some();
            if let Some(change) = change {
                item.record_applied(SessionEdit::Press(change));
            }
            if matches!(name, "doc_printer_marks" | "doc_convert_spots")
                || name == "doc_rename_ink" && changed
            {
                Ok(summary_with(item.summary(id), extras))
            } else {
                Ok(extras)
            }
        }
        "model_add" | "model_render" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if tool == "model_add" {
                let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
                let edit = content::model_3d::place(&mut item.pdf, value, |p| {
                    read_checked(session.root.as_ref(), p, &remaining)
                })?;
                item.record_applied(SessionEdit::Model(edit));
                return Ok(item.summary(id));
            }
            let (png, width, height) = content::model_3d::render(&item.pdf, value)?;
            match image_output {
                Some(path) => Ok(
                    json!({"image":write_fresh_output(session.root.as_ref(),Path::new(path),&png)?,"width":width,"height":height}),
                ),
                None => Ok(
                    json!({"image":"png","width":width,"height":height,"bytes":png.len(),"hint":"Save the image with --out preview.png"}),
                ),
            }
        }
        name if forms::flatten::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (extras, change) = forms::flatten::change(name, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Flatten(change));
            Ok(summary_with(item.summary(id), extras))
        }
        "pdfa_verify" | "pdfa_convert" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if tool == "pdfa_verify" {
                let source =
                    (!item.dirty() && !item.source.is_empty()).then_some(item.source.as_slice());
                return output::standards::verify(&item.pdf, source, value);
            }
            if item.protection().is_some() {
                return Err("PDF/A requires an unprotected document".into());
            }
            let (result, change) = output::standards::convert(&mut item.pdf, value)?;
            if let Some(change) = change {
                item.record_applied(SessionEdit::Standards(change));
            }
            Ok(result)
        }
        "redact_mark" | "redact_clear" | "redact_apply" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            if item.protection().is_some() {
                return Err("redaction requires an unprotected document".into());
            }
            let (extras, change) = security::redact::change(
                &mut item.pdf,
                tool,
                value,
                item.name.as_deref().unwrap_or("Untitled.pdf"),
            )?;
            item.record_applied(SessionEdit::Redact(change));
            Ok(summary_with(item.summary(id), extras))
        }
        "comment_list" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(ReaderOperation::Copy)?;
            annotations::comments::list(&item.pdf, value)
        }
        name if annotations::comments::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            if name == "comment_popup" {
                item.require_permission(ReaderOperation::Copy)?;
            }
            item.require_permission(ReaderOperation::Annotate)?;
            let (extras, change) = annotations::comments::change(name, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::Comment(change));
            Ok(summary_with(item.summary(id), extras))
        }
        "doc_export_text" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(ReaderOperation::Copy)?;
            let (path, bytes, mut result) = content::text::export(value, &item.pdf)?;
            let saved = write_fresh_output(session.root.as_ref(), &path, &bytes)?;
            result["path"] = json!(saved);
            Ok(result)
        }
        "link_open" => {
            use crate::automation::pages::links::LinkedPdf;
            let id = document_id(tool, &value)?;
            if session.documents.len() >= MAX_DOCUMENTS {
                return Err(String::from("session has no available document slot"));
            }
            let remaining = MAX_OPEN_BYTES - session.opened_bytes;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let source = item
                .path
                .as_ref()
                .map(std::path::absolute)
                .transpose()
                .map_err(|error| error.to_string())?;
            let mut target =
                pages::links::open_target(&item.pdf, source.as_deref(), value, remaining as usize)?;
            let (path, bytes, name) = match &mut target.content {
                LinkedPdf::External(path) => {
                    let (path, bytes) = read_source(session.root.as_ref(), path, remaining)?;
                    let name = filename(&path);
                    (Some(path), bytes, name)
                }
                LinkedPdf::Embedded { bytes, name } => {
                    (None, std::mem::take(bytes), Some(name.clone()))
                }
            };
            let options =
                LoadOptions::with_password(target.password.as_deref().unwrap_or_default());
            let pdf = Document::load_mem_with_options(&bytes, options)
                .map_err(|error| format!("could not open the linked PDF: {error}"))?;
            if pdf.is_encrypted() || pdf.was_encrypted() {
                return Err(String::from(
                    "navigation to an encrypted linked PDF is not supported in this build",
                ));
            }
            let len = bytes.len() as u64;
            let item = SessionDocument {
                pdf,
                path,
                name,
                source: bytes,
                file_size: len,
                encrypted: false,
                initial_security: None,
                comments_hidden: false,
                generation: 0,
                layers: Default::default(),
                palette: None,
                vm: Default::default(),
                review: None,
                history: Vec::new(),
                position: 0,
                saved_position: Some(0),
                require_clean_copy: false,
            };
            let response = target.report(&item.pdf, item.summary(session.next_id + 1))?;
            session.opened_bytes += len;
            register(session, item);
            Ok(response)
        }
        "doc_audit_redactions" => {
            let step: DocumentArgument = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.allow_document_access()?;
            let findings = crate::pdf::audit::findings(&item.pdf)?;
            Ok(json!({"count":findings.len(),"findings":findings}))
        }
        "doc_batch" => execute_batch(input(tool, value)?, session.root.as_ref()),
        "command_list" => {
            commands::list(&registry::tools(), value, |doc, command, needs_document| {
                if !needs_document {
                    return true;
                }
                let Some(item) = doc.and_then(|id| session.documents.get(&id)) else {
                    return false;
                };
                match command {
                    "edit.undo" => item.position > 0,
                    "edit.redo" => item.position < item.history.len(),
                    "file.close" | "file.save" => true,
                    "page.delete" | "page.reverse" => {
                        item.require_permission(ReaderOperation::Assemble).is_ok()
                    }
                    "page.extract" => item
                        .require_permission(ReaderOperation::ExtractPages)
                        .is_ok(),
                    "export.text" | "edit.edit_text" => {
                        item.require_permission(ReaderOperation::Copy).is_ok()
                    }
                    _ => !item.restricted(),
                }
            })
        }
        "command_run" => commands::run(&registry::tools(), value, |name, args| {
            execute(name, args, None, session)
        }),
        "command_batch" => commands::batch(&registry::tools(), value, |name, args| {
            execute(name, args, None, session)
        }),
        "doc_reduce" => {
            let step: DocumentOutput = input(tool, value)?;
            let item = get_document(&mut session.documents, step.doc)?;
            item.allow_document_access()?;
            let before = if item.dirty() || item.source.is_empty() {
                document_bytes(item, true)?.0.len()
            } else {
                item.source.len()
            };
            let mut optimized = item.pdf.clone();
            let can_rewrite = !optimized
                .catalog()
                .is_ok_and(|catalog| catalog.has(b"AcroForm"))
                && !optimized.objects.values().any(|object| {
                    object
                        .as_dict()
                        .is_ok_and(|dictionary| dictionary.has(b"ByteRange"))
                });
            let (path, after, written) = if can_rewrite {
                optimized.compress();
                optimized.prune_objects();
                let bytes = document::assembly::encode(&mut optimized)?;
                let written = bytes.len() < before;
                let path = if written {
                    write_fresh_output(session.root.as_ref(), &step.path, &bytes)?
                } else {
                    step.path
                };
                (path, bytes.len(), written)
            } else {
                (step.path, before, false)
            };
            Ok(
                json!({"path":path,"written":written,"bytes_before":before,"bytes_after":after,
                "images_refused":0,"merged_objects":0}),
            )
        }
        "doc_combine" | "doc_create_multiple" => {
            use crate::automation::document::assembly::BatchAssembly;
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let plan = document::assembly::prepare(tool, value, |path| {
                read_checked(session.root.as_ref(), path, &remaining)
            })?;
            match plan {
                BatchAssembly::Combined {
                    document,
                    path,
                    open,
                } => new_document_result(session, *document, path, open, String::from("Combined")),
                BatchAssembly::Files {
                    directory,
                    parts,
                    mut skipped,
                } => {
                    if !parts.is_empty() {
                        output_directory(session.root.as_ref(), &directory)?;
                    }
                    let paths = publish_parts(session.root.as_ref(), &parts)?;
                    for (part, output) in parts.into_iter().zip(paths) {
                        let mut record = part.metadata;
                        record["output"] = json!(output);
                        skipped.push(record);
                    }
                    skipped.sort_by_key(|row| row["_order"].as_u64());
                    for row in &mut skipped {
                        if let Some(row) = row.as_object_mut() {
                            row.remove("_order");
                        }
                    }
                    Ok(json!({"files":skipped}))
                }
            }
        }
        "doc_split" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (directory, parts) = document::assembly::split(
                &item.pdf,
                item.name.as_deref().unwrap_or("document.pdf"),
                value,
            )?;
            output_directory(session.root.as_ref(), &directory)?;
            let paths = publish_parts(session.root.as_ref(), &parts)?;
            let files: Vec<_> = parts
                .into_iter()
                .zip(paths)
                .map(|(part, path)| {
                    let mut metadata = part.metadata;
                    metadata["path"] = json!(path);
                    metadata
                })
                .collect();
            Ok(json!({"files":files}))
        }
        "page_extract" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(ReaderOperation::ExtractPages)?;
            let extracted = pages::edit::extract_selection(
                &item.pdf,
                value,
                item.name.as_deref().unwrap_or("document.pdf"),
            )?;
            let mut result = if extracted.separate {
                let mut ordered = Vec::new();
                let mut parts = BTreeMap::new();
                for (path, mut doc) in extracted.docs {
                    let path =
                        path.ok_or_else(|| String::from("page_extract: missing output path"))?;
                    ordered.push(path.clone());
                    if let std::collections::btree_map::Entry::Vacant(entry) =
                        parts.entry(path.clone())
                    {
                        let bytes = document::assembly::encode(&mut doc)?;
                        entry.insert(document::assembly::Part {
                            path,
                            bytes,
                            metadata: Value::Null,
                        });
                    }
                }
                let parts: Vec<_> = parts.into_values().collect();
                for directory in parts
                    .iter()
                    .filter_map(|part| part.path.parent().filter(|p| !p.as_os_str().is_empty()))
                    .collect::<std::collections::BTreeSet<_>>()
                {
                    output_directory(session.root.as_ref(), directory)?;
                }
                let paths = publish_parts(session.root.as_ref(), &parts)?;
                let saved: BTreeMap<_, _> =
                    parts.into_iter().map(|part| part.path).zip(paths).collect();
                let files: Vec<_> = ordered.iter().map(|path| &saved[path]).collect();
                json!({"files":files})
            } else {
                let (path, doc) = extracted
                    .docs
                    .into_iter()
                    .next()
                    .ok_or_else(|| String::from("page_extract: no result"))?;
                new_document_result(session, doc, path, extracted.open, extracted.name)?
            };
            if let Some(delete) = extracted.delete {
                let item = get_document(&mut session.documents, id)?;
                let edit = SessionEdit::PageEdit(delete);
                edit.apply(&mut item.pdf, true)?;
                item.record_applied(edit);
                result["original"] = item.summary(id);
            }
            Ok(result)
        }
        "doc_revisions" | "doc_open_revision" => {
            let id = document_id(tool, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let source = if item.source.is_empty() {
                Cow::Owned(document_bytes(item, true)?.0)
            } else {
                Cow::Borrowed(item.source.as_slice())
            };
            let saved = Document::load_mem(&source).map_err(|error| error.to_string())?;
            if tool == "doc_revisions" {
                let _: DocumentArgument = input(tool, value)?;
                let mut result = document::revisions::list(&saved, &source)?;
                result["unsaved_changes"] = json!(item.dirty());
                return Ok(result);
            }
            let (pdf, bytes, name) = document::revisions::open(
                &saved,
                &source,
                value,
                item.name.as_deref().unwrap_or("document.pdf"),
            )?;
            if session.documents.len() >= MAX_DOCUMENTS
                || bytes.len() as u64 > MAX_OPEN_BYTES - session.opened_bytes
            {
                return Err(String::from(
                    "opening the revision exceeds the session input budget",
                ));
            }
            session.opened_bytes += bytes.len() as u64;
            Ok(register(
                session,
                SessionDocument {
                    pdf,
                    path: None,
                    name: Some(name),
                    file_size: bytes.len() as u64,
                    source: bytes,
                    encrypted: false,
                    initial_security: None,
                    comments_hidden: false,
                    generation: 0,
                    layers: Default::default(),
                    palette: None,
                    vm: Default::default(),
                    review: None,
                    history: Vec::new(),
                    position: 0,
                    saved_position: Some(0),
                    require_clean_copy: false,
                },
            ))
        }
        name if pages::edit::names().contains(&name)
            || document::attachments::names().contains(&name)
            || pages::links::names().contains(&name) =>
        {
            let id = document_id(name, &value)?;
            let remaining = Cell::new(MAX_OPEN_BYTES - session.opened_bytes);
            let root = session.root.as_ref();
            let read = |path: &Path| read_checked(root, path, &remaining);
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(match name {
                "page_delete" | "page_move" | "page_reverse" | "page_insert_blank"
                | "page_duplicate" | "page_insert_file" | "page_replace" => {
                    ReaderOperation::Assemble
                }
                _ => ReaderOperation::Owner,
            })?;
            let (extras, change) = if pages::edit::names().contains(&name) {
                let (extras, change) = pages::edit::change(name, &mut item.pdf, value, read)?;
                if change.is_empty() {
                    return Ok(summary_with(item.summary(id), extras));
                }
                (extras, SessionEdit::PageEdit(change))
            } else if document::attachments::names().contains(&name) {
                let (extras, change) =
                    document::attachments::change(name, &mut item.pdf, value, read)?;
                (extras, SessionEdit::Attachment(change))
            } else {
                let (extras, change) = pages::links::change(name, &mut item.pdf, value)?;
                (extras, SessionEdit::Link(change))
            };
            item.record_applied(change);
            if name == "attachment_add" {
                return Ok(json!({"document":item.summary(id),"name":extras["name"]}));
            }
            Ok(summary_with(item.summary(id), extras))
        }
        name if pages::properties::names().contains(&name) => {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.allow_document_access()?;
            let (extras, change) = pages::properties::change(name, &mut item.pdf, value)?;
            item.record_applied(SessionEdit::PageProperty(change));
            Ok(summary_with(item.summary(id), extras))
        }
        name if pages::navigation::names().contains(&name)
            || content::text::names().contains(&name) =>
        {
            let id = document_id(name, &value)?;
            let item = get_document(&mut session.documents, id)?;
            item.require_permission(ReaderOperation::Copy)?;
            if pages::navigation::names().contains(&name) {
                pages::navigation::execute(name, value, &item.pdf)
            } else {
                content::text::execute(name, value, &item.pdf)
            }
        }
        _ => Err(format!("unknown tool {tool:?}")),
    }
}

fn execute_batch(options: DocumentBatch, root: Option<&Root>) -> Result<Value, String> {
    if options.paths.is_empty() || options.paths.len() > 1_000 {
        return Err(String::from("doc_batch expects 1 to 1000 input files"));
    }
    let mut args = Vec::with_capacity(options.paths.len() + 20);
    let push_path =
        |args: &mut Vec<String>, prefix: Option<&str>, path: &Path| -> Result<(), String> {
            let operand = path
                .to_str()
                .ok_or_else(|| String::from("doc_batch: path is not UTF-8"))?;
            if let Some(flag) = prefix {
                args.push(flag.to_owned());
            }
            args.push(if prefix.is_none() && operand.starts_with('-') {
                format!("./{operand}")
            } else {
                operand.to_owned()
            });
            Ok(())
        };
    for path in &options.paths {
        push_path(&mut args, None, path)?;
    }
    push_path(&mut args, Some("--out-dir"), &options.out_dir)?;
    args.extend([String::from("--steps"), options.steps.join(",")]);
    if let Some(root) = root {
        push_path(&mut args, Some("--root"), root.display_path())?;
    }
    for (flag, enabled) in [
        ("--dry-run", options.dry_run),
        ("--recursive", options.recursive),
        ("--stop-on-error", options.stop_on_error),
        ("--ocr-all-pages", options.skip_text_pages == Some(false)),
    ] {
        if enabled {
            args.push(flag.to_owned());
        }
    }
    for (flag, value) in [
        ("--dpi", options.dpi.map(|value| value.to_string())),
        ("--ppi", options.ppi.map(|value| value.to_string())),
        ("--quality", options.quality.map(|value| value.to_string())),
        ("--language", options.language),
    ] {
        if let Some(value) = value {
            args.extend([flag.to_owned(), value]);
        }
    }
    crate::pdf::batch::report(&args)
}

fn rotation_changes(pdf: &Document, selection: &Rotate) -> Result<Vec<RotationChange>, String> {
    if selection.degrees.rem_euclid(90) != 0 {
        return Err(String::from("Rotate in 90-degree increments"));
    }
    let pages = pdf.get_pages();
    let all: Vec<_> = pages.keys().copied().collect();
    let selected = selection.pages.as_deref().unwrap_or(&all);
    let metadata = crate::pdf::Summary { document: pdf };
    let mut changes = std::collections::BTreeMap::new();
    for number in selected {
        let id = *pages
            .get(number)
            .ok_or_else(|| format!("page {number} does not exist"))?;
        let parity_matches = match selection.subset {
            Subset::All => true,
            Subset::Even => number % 2 == 0,
            Subset::Odd => number % 2 != 0,
        };
        if !parity_matches {
            continue;
        }
        if !matches!(selection.orientation, Orientation::All) {
            let [width, height] = metadata
                .dimensions(id)
                .ok_or_else(|| format!("page {number} has no valid geometry"))?;
            let landscape = width > height;
            if landscape != matches!(selection.orientation, Orientation::Landscape) {
                continue;
            }
        }
        let old = inherited_rotation(pdf, id)?;
        let angle = (old.rem_euclid(360) + selection.degrees.rem_euclid(360)).rem_euclid(360);
        changes.insert(id, angle);
    }
    if changes.is_empty() {
        return Err(String::from("The page filters excluded every page"));
    }
    changes
        .into_iter()
        .map(|(page, angle)| {
            let prior = pdf
                .get_dictionary(page)
                .map_err(|error| format!("invalid page dictionary: {error}"))?
                .get(b"Rotate")
                .ok()
                .cloned();
            Ok(RotationChange { page, prior, angle })
        })
        .collect()
}

fn accessibility_output(tool: &str, value: Value, session: &Session) -> Result<Value, String> {
    use crate::automation::analysis::accessibility::{self as access, Version};
    let item = |key: &str| {
        let id = value
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| format!("missing document id {key}"))?;
        session
            .documents
            .get(&id)
            .ok_or_else(|| format!("no open document with id {id}"))
    };
    let root = session.root.as_ref();
    let mut old = None;
    let mut output = if matches!(
        tool,
        "accessibility_review_record" | "accessibility_review_html"
    ) {
        let before = item("before")?;
        let after = item("after")?;
        let a = access_bytes(before)?;
        let b = access_bytes(after)?;
        access::compare(
            tool,
            Version {
                pdf: &before.pdf,
                bytes: &a,
                name: before.name.as_deref().unwrap_or("Document.pdf"),
            },
            Version {
                pdf: &after.pdf,
                bytes: &b,
                name: after.name.as_deref().unwrap_or("Document.pdf"),
            },
            value,
        )?
    } else {
        let doc = item("doc")?;
        let bytes = access_bytes(doc)?;
        let path: PathBuf = input(tool, value["path"].clone())?;
        if matches!(
            tool,
            "accessibility_review_save" | "accessibility_review_load"
        ) {
            let exists = match root {
                Some(root) => root.exists(&path)?,
                None => path.try_exists().map_err(|e| e.to_string())?,
            };
            if exists {
                old = Some(read_source(root, &path, 8 * 1024 * 1024)?);
            }
        }
        access::sidecar(tool, &doc.pdf, &bytes, value, |_| {
            Ok(old.as_ref().map(|(_, v)| v.clone()))
        })?
    };
    let path = match (output.bytes, old) {
        (None, Some((path, _))) => path,
        (None, None) => return Err("review file is missing".into()),
        (Some(bytes), None) => write_fresh_output(root, &output.path, &bytes)?,
        (Some(bytes), Some((path, original))) => {
            if !serde_json::from_slice::<Value>(&original).is_ok_and(|data| {
                data["schema"] == 1 && data["decisions"].is_array() && data["sha256"].is_string()
            }) {
                return Err("refusing to overwrite an unrelated file".into());
            }
            if read_source(root, &path, 8 * 1024 * 1024)?.1 != original {
                return Err("review file changed during update".into());
            }
            match root {
                Some(root) => root.save_document_bytes(&path, &bytes)?,
                None => write_document(&path, &bytes)?,
            }
        }
    };
    output.result["path"] = json!(path);
    Ok(output.result)
}
