//! Import and export OpenDocument text, templates, and flat documents.

use std::sync::Arc;

use skaf_docs_model::{Block, Document, SectionProps};
use skaf_docs_odf::text as codec;

pub use codec::{CryptError, TEMPLATE_MIME, TEXT_MIME, decrypt, encrypt, is_encrypted};

const MIN_TEXT_ROOM: f32 = 36.0;

fn editable(model: skaf_docs_reader_model::Document) -> Result<Document, String> {
    let mut result = skaf_docs_docx::from_shared_model(model).map_err(|error| error.to_string())?;
    leave_text_room(&mut result.last_section);
    for block in &mut result.body {
        if block.as_para().is_some_and(|paragraph| paragraph.section.is_some())
            && let Block::Text(paragraph) = Arc::make_mut(block)
            && let Some(section) = &mut paragraph.section
        {
            leave_text_room(section);
        }
    }
    Ok(result)
}

fn leave_text_room(section: &mut SectionProps) {
    let SectionProps { page_h, margin_top, margin_bottom, .. } = section;
    if !page_h.is_finite() || !margin_top.is_finite() || !margin_bottom.is_finite() {
        return;
    }

    let margin_space = (*page_h - MIN_TEXT_ROOM).max(0.0);
    if *margin_top + *margin_bottom <= margin_space {
        return;
    }

    // The larger band yields first. If the smaller band alone uses half the space,
    // both bands get the same allowance.
    let (smaller, larger) = if margin_top < margin_bottom { (margin_top, margin_bottom) } else { (margin_bottom, margin_top) };
    *smaller = smaller.min(margin_space / 2.0);
    *larger = (margin_space - *smaller).max(0.0);
}

pub fn import(bytes: &[u8]) -> Result<Document, String> {
    codec::import(bytes).and_then(editable)
}

pub fn import_on(bytes: &[u8], page: &SectionProps) -> Result<Document, String> {
    let page = crate::shared_section(page)?;
    codec::import_on(bytes, &page).and_then(editable)
}

pub fn import_flat(bytes: &[u8]) -> Result<Document, String> {
    codec::import_flat(bytes).and_then(editable)
}

pub fn import_flat_on(bytes: &[u8], page: &SectionProps) -> Result<Document, String> {
    let page = crate::shared_section(page)?;
    codec::import_flat_on(bytes, &page).and_then(editable)
}

fn for_export(doc: &Document) -> Result<skaf_docs_reader_model::Document, String> {
    let mut shared = crate::to_shared(doc)?;
    for revision in &mut shared.revisions {
        if let Some(utc) = &revision.timing.utc {
            revision.timing.local.clone_from(utc);
        }
    }
    Ok(shared)
}

pub fn export(doc: &Document) -> Result<Vec<u8>, String> {
    for_export(doc).and_then(|model| codec::export(&model))
}

pub fn export_template(doc: &Document) -> Result<Vec<u8>, String> {
    for_export(doc).and_then(|model| codec::export_template(&model))
}

pub fn export_flat(doc: &Document) -> Result<Vec<u8>, String> {
    for_export(doc).and_then(|model| codec::export_flat(&model))
}
