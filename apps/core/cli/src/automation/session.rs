mod dates;
mod dispatch;
mod invocation;
mod layers;
mod office;
mod preview;
mod printers;
mod recognition;
mod registry;
mod scripts;
mod storage;

pub(crate) use invocation::{run, tools};

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use hayro::{RenderCache, hayro_syntax::Pdf};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use lopdf::{Document, Object, ObjectId};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::automation::{
    analysis, annotations, content, document,
    filesystem::Root,
    forms, ocr, output, pages, security,
    security::protection::{self, Opened, ReaderOperation},
};
use crate::pdf;
use storage::write_fresh_output;

const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
const MAX_DOCUMENTS: usize = 4;
const MAX_OPEN_BYTES: u64 = 128 * 1024 * 1024;
const ROTATION_EDIT: &str = "Rotate page";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raster {
    doc: usize,
    page: u32,
    dpi: Option<f32>,
    hide_text_block: Option<u32>,
    hide_added_text: Option<u32>,
}

#[derive(Default)]
struct Session {
    clipboard: Option<content::objects::Clipboard>,
    trust: security::signatures::Trust,
    dates: dates::DateStyle,
    js_policy: scripts::Policy,
    root: Option<Root>,
    documents: BTreeMap<usize, SessionDocument>,
    next_id: usize,
    next_review: usize,
    opened_bytes: u64,
}

struct SessionDocument {
    pdf: Document,
    path: Option<PathBuf>,
    name: Option<String>,
    source: Vec<u8>,
    file_size: u64,
    encrypted: bool,
    initial_security: Option<Opened>,
    comments_hidden: bool,
    generation: u64,
    layers: layers::Visibility,
    palette: Option<preview::Palette>,
    vm: scripts::State,
    review: recognition::ReviewSlot,
    history: SessionHistory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SavePoint {
    Missing,
    At(usize),
}

#[derive(Default)]
enum SaveRequirement {
    #[default]
    Ordinary,
    NewFullCopy,
}

#[derive(Clone, Copy)]
enum HistoryDirection {
    Undo,
    Redo,
}

struct SessionHistory {
    entries: Vec<SessionEdit>,
    position: usize,
    saved: SavePoint,
    requirement: SaveRequirement,
}

impl SessionHistory {
    fn new(saved: SavePoint) -> Self {
        Self {
            entries: Vec::new(),
            position: 0,
            saved,
            requirement: SaveRequirement::default(),
        }
    }

    fn applied(&self) -> &[SessionEdit] {
        &self.entries[..self.position]
    }

    fn since_save(&self) -> &[SessionEdit] {
        let saved = match self.saved {
            SavePoint::Missing => 0,
            SavePoint::At(position) => position,
        };
        &self.entries[self.position.min(saved)..self.position.max(saved)]
    }

    fn requires_full_rewrite(&self) -> bool {
        self.entries
            .iter()
            .any(|change| matches!(change, SessionEdit::Standards(_)))
    }

    fn dirty(&self) -> bool {
        self.saved != SavePoint::At(self.position)
    }

    fn mark_saved(&mut self) {
        self.saved = SavePoint::At(self.position);
        self.requirement = SaveRequirement::Ordinary;
    }

    fn record(&mut self, edit: SessionEdit) {
        if matches!(self.saved, SavePoint::At(saved) if saved > self.position) {
            self.saved = SavePoint::Missing;
        }
        if edit.changes_private_data() {
            self.requirement = SaveRequirement::NewFullCopy;
        }
        self.entries.truncate(self.position);
        self.entries.push(edit);
        self.position += 1;
    }

    fn target(&self, direction: HistoryDirection) -> Option<usize> {
        match direction {
            HistoryDirection::Undo => self.position.checked_sub(1),
            HistoryDirection::Redo => (self.position < self.entries.len()).then_some(self.position),
        }
    }

    fn next_label(&self, direction: HistoryDirection) -> Option<&str> {
        self.target(direction)
            .map(|index| self.entries[index].label())
    }

    fn step(&mut self, pdf: &mut Document, direction: HistoryDirection) -> Result<String, String> {
        let target = self.target(direction).ok_or_else(|| {
            String::from(match direction {
                HistoryDirection::Undo => "nothing to undo",
                HistoryDirection::Redo => "nothing to redo",
            })
        })?;
        let edit = &self.entries[target];
        let forward = matches!(direction, HistoryDirection::Redo);
        edit.apply(pdf, forward)?;
        if edit.changes_private_data() {
            self.requirement = SaveRequirement::NewFullCopy;
        }
        self.position = target + usize::from(forward);
        Ok(edit.label().to_owned())
    }
}

struct RotationChange {
    page: ObjectId,
    prior: Option<Object>,
    angle: i64,
}

enum SessionEdit {
    Rotation(Vec<RotationChange>),
    AddText(Box<content::added_text::Change>),
    PageProperty(pages::properties::Change),
    PageEdit(pages::edit::Change),
    Bookmark(pages::bookmarks::Change),
    Viewer(document::view::Change),
    Measurement(annotations::measure::Change),
    Image(content::images::Change),
    Form(forms::Change),
    Mark(annotations::marks::Change),
    Content(content::edit::Change),
    Ocr(ocr::Change),
    Difference(analysis::compare::Change),
    Scripts(scripts::Change),
    ScriptFill(forms::Change),
    Font(content::fonts::Change),
    Structure(analysis::structure::Change),
    FormData(forms::data::Change),
    Objects(content::objects::Change),
    Privacy(security::privacy::Change),
    Widget(forms::widgets::Change),
    Security(Option<Box<Opened>>),
    Press(output::press::Change),
    Model(content::model_3d::Change),
    Flatten(forms::flatten::Change),
    Standards(output::standards::Change),
    Redact(security::redact::Change),
    Comment(annotations::comments::Change),
    Attachment(document::attachments::Change),
    Link(pages::links::Change),
    Info {
        label: String,
        before: Option<Object>,
        after: ObjectId,
    },
}

impl SessionEdit {
    fn changes_private_data(&self) -> bool {
        matches!(self, Self::Privacy(_)) || matches!(self,Self::Redact(edit) if edit.applied())
    }

    fn label(&self) -> &str {
        match self {
            Self::Rotation(pages) if pages.len() > 1 => "Rotate pages",
            Self::Rotation(_) => ROTATION_EDIT,
            Self::AddText(_) => "Add text",
            Self::PageProperty(change) => change.label(),
            Self::PageEdit(change) => change.label(),
            Self::Bookmark(change) => change.label(),
            Self::Viewer(_) => "Change initial view",
            Self::Measurement(change) => change.label(),
            Self::Image(change) => change.label(),
            Self::Form(change) => change.label(),
            Self::Mark(change) => change.label(),
            Self::Content(change) => change.label(),
            Self::Ocr(change) => change.label(),
            Self::Difference(change) => change.label(),
            Self::ScriptFill(_) => "Run JavaScript",
            Self::Scripts(change) => change.label(),
            Self::Font(change) => change.label(),
            Self::Structure(change) => change.label(),
            Self::FormData(change) => change.label(),
            Self::Objects(change) => change.label(),
            Self::Privacy(change) => change.label(),
            Self::Widget(change) => change.label(),
            Self::Security(Some(_)) => "Protect with password",
            Self::Security(None) => "Remove security",
            Self::Press(change) => change.label(),
            Self::Model(change) => change.label(),
            Self::Flatten(change) => change.label(),
            Self::Standards(change) => change.label(),
            Self::Redact(change) => change.label(),
            Self::Comment(change) => change.label(),
            Self::Attachment(change) => change.label(),
            Self::Link(change) => change.label(),
            Self::Info { label, .. } => label,
        }
    }

    fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        match self {
            Self::Rotation(changes) => apply_rotation(pdf, changes, forward),
            Self::AddText(change) => change.apply(pdf, forward),
            Self::PageProperty(change) => change.apply(pdf, forward),
            Self::PageEdit(change) => change.apply(pdf, forward),
            Self::Bookmark(change) => change.apply(pdf, forward),
            Self::Viewer(change) => change.apply(pdf, forward),
            Self::Measurement(change) => change.apply(pdf, forward),
            Self::Image(change) => change.apply(pdf, forward),
            Self::Form(change) => change.apply(pdf, forward),
            Self::Mark(change) => change.apply(pdf, forward),
            Self::Content(change) => change.apply(pdf, forward),
            Self::Ocr(change) => change.apply(pdf, forward),
            Self::Difference(change) => change.apply(pdf, forward),
            Self::Scripts(change) => change.apply(pdf, forward),
            Self::ScriptFill(change) => change.apply(pdf, forward),
            Self::Font(change) => change.apply(pdf, forward),
            Self::Structure(change) => change.apply(pdf, forward),
            Self::FormData(change) => change.apply(pdf, forward),
            Self::Objects(change) => change.apply(pdf, forward),
            Self::Privacy(change) => change.apply(pdf, forward),
            Self::Widget(change) => change.apply(pdf, forward),
            Self::Security(_) => Ok(()),
            Self::Press(change) => change.apply(pdf, forward),
            Self::Model(change) => change.apply(pdf, forward),
            Self::Flatten(change) => change.apply(pdf, forward),
            Self::Standards(change) => change.apply(pdf, forward),
            Self::Redact(change) => change.apply(pdf, forward),
            Self::Comment(change) => change.apply(pdf, forward),
            Self::Attachment(change) => change.apply(pdf, forward),
            Self::Link(change) => change.apply(pdf, forward),
            Self::Info { before, after, .. } => {
                if forward {
                    pdf.trailer.set("Info", *after);
                } else if let Some(before) = before {
                    pdf.trailer.set("Info", before.clone());
                } else {
                    pdf.trailer.remove(b"Info");
                }
                Ok(())
            }
        }
    }
}

impl SessionDocument {
    fn protection(&self) -> Option<&Opened> {
        self.history
            .applied()
            .iter()
            .rev()
            .find_map(|edit| match edit {
                SessionEdit::Security(setting) => Some(setting.as_deref()),
                _ => None,
            })
            .unwrap_or(self.initial_security.as_ref())
    }
    fn security_changed(&self) -> bool {
        self.history
            .since_save()
            .iter()
            .any(|e| matches!(e, SessionEdit::Security(_)))
    }
    fn restricted(&self) -> bool {
        self.protection().is_some_and(|setting| !setting.owner)
    }
    fn describe(&self, id: usize, boxes: Option<&[u32]>) -> Result<Value, String> {
        let mut result =
            document::info::describe(&self.pdf, self.file_size, self.summary(id), boxes)?;
        self.layers.describe(&self.pdf, &mut result)?;
        if let Some(opened) = self.protection() {
            result["security"] =
                protection::security(&opened.state, opened.owner, self.security_changed());
        }
        Ok(result)
    }
    fn summary(&self, id: usize) -> Value {
        json!({
            "doc": id,
            "path": self.path,
            "name": self.name,
            "pages": self.pdf.get_pages().len(),
            "dirty": self.dirty(),
            "encrypted": self.protection().is_some(),
            "editable": true,
            "read_only_reason": null,
            "redo": self.history.next_label(HistoryDirection::Redo),
            "undo": self.history.next_label(HistoryDirection::Undo),
        })
    }

    fn dirty(&self) -> bool {
        self.history.dirty()
    }

    fn pending_removal(&self) -> bool {
        matches!(self.history.requirement, SaveRequirement::NewFullCopy)
    }

    fn allow_document_access(&self) -> Result<(), String> {
        self.require_permission(ReaderOperation::Owner)
    }

    fn require_permission(&self, operation: ReaderOperation) -> Result<(), String> {
        if let Some(protection) = self.protection() {
            protection.require(operation)?;
        }
        Ok(())
    }

    fn record_applied(&mut self, change: SessionEdit) {
        self.history.record(change);
        self.generation += 1;
        self.review.invalidate();
    }

    fn step_history(&mut self, direction: HistoryDirection) -> Result<String, String> {
        let label = self.history.step(&mut self.pdf, direction)?;
        self.generation += 1;
        self.vm.reset();
        self.review.invalidate();
        Ok(label)
    }
}

fn input<T: serde::de::DeserializeOwned>(tool: &str, value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| format!("{tool}: {error}"))
}

fn new_document_result(
    session: &mut Session,
    mut pdf: Document,
    path: Option<PathBuf>,
    open: bool,
    name: String,
) -> Result<Value, String> {
    if open && session.documents.len() >= MAX_DOCUMENTS {
        return Err(String::from("session has no available document slot"));
    }
    let bytes = document::assembly::encode(&mut pdf)?;
    if bytes.len() as u64 > MAX_OPEN_BYTES {
        return Err(String::from(
            "combined output exceeds the session file budget",
        ));
    }
    let mut result = json!({"bytes":bytes.len()});
    if let Some(path) = path {
        result["path"] = json!(write_fresh_output(session.root.as_ref(), &path, &bytes)?);
    }
    if open {
        result["document"] = register(
            session,
            SessionDocument {
                pdf,
                path: None,
                name: Some(name),
                source: Vec::new(),
                file_size: bytes.len() as u64,
                encrypted: false,
                initial_security: None,
                comments_hidden: false,
                generation: 0,
                layers: Default::default(),
                palette: None,
                vm: Default::default(),
                review: Default::default(),
                history: SessionHistory::new(SavePoint::Missing),
            },
        );
    }
    Ok(result)
}

fn summary_with(mut summary: Value, extras: Value) -> Value {
    if let Value::Object(fields) = extras {
        for (key, value) in fields {
            summary[key] = value;
        }
    }
    summary
}

fn document_id(tool: &str, value: &Value) -> Result<usize, String> {
    value
        .get("doc")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .and_then(|id| usize::try_from(id).ok())
        .ok_or_else(|| format!("{tool}: expected a positive document id"))
}

fn register(session: &mut Session, item: SessionDocument) -> Value {
    session.next_id += 1;
    let result = item.summary(session.next_id);
    session.documents.insert(session.next_id, item);
    result
}

fn png_page(
    pdf: &Document,
    options: &Raster,
    comments_hidden: bool,
    layers: Option<&layers::Visibility>,
    palette: Option<&preview::Palette>,
    limit: Option<u32>,
) -> Result<(Vec<u8>, u32, u32), String> {
    let dpi = options.dpi.unwrap_or(96.0);
    let page = options.page as usize;
    if !(1.0..=600.0).contains(&dpi) || page == 0 || page > pdf.get_pages().len() {
        return Err(String::from("page_render: invalid page or DPI"));
    }
    let mut snapshot = Vec::new();
    let mut visible = pdf.clone();
    if comments_hidden {
        annotations::comments::hide_for_preview(&mut visible)?;
    }
    match (options.hide_text_block, options.hide_added_text) {
        (Some(_), Some(_)) => {
            return Err(String::from(
                "hide_text_block and hide_added_text are mutually exclusive",
            ));
        }
        (Some(index), None) => {
            content::text::suppress_paragraph(&mut visible, options.page, index)?
        }
        (None, Some(index)) => content::added_text::suppress(&mut visible, options.page, index)?,
        (None, None) => {}
    }
    if let Some(layers) = layers {
        layers.apply(&mut visible, options.page)?;
    }
    if let Some(palette) = palette {
        palette.apply(&mut visible, options.page)?;
    }
    visible
        .save_to(&mut snapshot)
        .map_err(|error| error.to_string())?;
    let renderer =
        Pdf::new(Arc::new(snapshot)).map_err(|error| format!("page_render: {error:?}"))?;
    let page = renderer
        .pages()
        .get(page - 1)
        .ok_or_else(|| String::from("page_render: no such page"))?;
    let dpi = if let Some(limit) = limit {
        let (w, h) = page.render_dimensions();
        let span = w.max(h);
        if span > limit as f32 {
            (72. * limit as f32 / span).next_down()
        } else {
            72.
        }
    } else {
        dpi
    };
    let pixels = pdf::rasterize(page, dpi, &RenderCache::new())?;
    let width = u32::from(pixels.width());
    let height = u32::from(pixels.height());
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            pixels.data_as_u8_slice(),
            width,
            height,
            ExtendedColorType::Rgba8,
        )
        .map_err(|error| format!("page_render: {error}"))?;
    Ok((png, width, height))
}

fn get_document(
    documents: &mut BTreeMap<usize, SessionDocument>,
    id: usize,
) -> Result<&mut SessionDocument, String> {
    documents
        .get_mut(&id)
        .ok_or_else(|| format!("document {id} is not open. Run doc_list for available IDs"))
}

fn apply_rotation(
    pdf: &mut Document,
    changes: &[RotationChange],
    forward: bool,
) -> Result<(), String> {
    for change in changes {
        let dictionary = pdf
            .get_dictionary_mut(change.page)
            .map_err(|error| format!("invalid page dictionary: {error}"))?;
        if forward {
            dictionary.set("Rotate", change.angle);
        } else if let Some(prior) = &change.prior {
            dictionary.set("Rotate", prior.clone());
        } else {
            dictionary.remove(b"Rotate");
        }
    }
    Ok(())
}

fn inherited_rotation(pdf: &Document, mut id: ObjectId) -> Result<i64, String> {
    for _ in 0..64 {
        let node = pdf
            .get_dictionary(id)
            .map_err(|error| format!("invalid page tree: {error}"))?;
        if let Ok(rotation) = node.get(b"Rotate") {
            return rotation
                .as_i64()
                .map_err(|error| format!("invalid page rotation: {error}"));
        }
        id = match node.get(b"Parent") {
            Ok(parent) => parent
                .as_reference()
                .map_err(|error| format!("invalid page parent: {error}"))?,
            Err(_) => return Ok(0),
        };
    }
    Err("page tree exceeds the supported depth".to_owned())
}

pub(crate) fn recognition_image(
    pdf: &Document,
    page: u32,
    dpi: f32,
) -> Result<(Vec<u8>, u32, u32), String> {
    png_page(
        pdf,
        &Raster {
            doc: 1,
            page,
            dpi: Some(dpi),
            hide_text_block: None,
            hide_added_text: None,
        },
        false,
        None,
        None,
        None,
    )
}
