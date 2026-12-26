//! CommonMark and GFM conversion for Skaf Docs.
use skaf_docs_model::{Document, SectionProps};

use crate::model::Flow;

mod limits;
mod reader;
mod writer;

pub use reader::{Refs, parse_inlines};
pub use writer::escape;

pub fn parse(text: &str) -> Flow {
    reader::read(text, false).0
}

pub fn import(text: &str) -> Result<Document, String> {
    crate::from_shared(crate::model::to_doc(&parse(text)))
}

pub fn import_on(text: &str, page: &SectionProps) -> Result<Document, String> {
    let section = crate::shared_section(page)?;
    crate::from_shared(crate::model::to_doc_in(&parse(text), section))
}

/// Import a document and the zero-based source line where each top-level block begins.
pub fn import_on_with_lines(text: &str, page: &SectionProps) -> Result<(Document, Vec<usize>), String> {
    let section = crate::shared_section(page)?;
    let (flow, mut lines) = reader::read(text, true);
    let doc = crate::from_shared(crate::model::to_doc_in(&flow, section))?;
    let end = text.lines().count();
    lines.resize(doc.body.len(), end);
    Ok((doc, lines))
}

pub fn export(doc: &Document) -> Result<String, String> {
    let shared = crate::to_shared(doc)?;
    Ok(writer::write(&crate::model::from_doc(&shared)))
}

#[cfg(test)]
mod tests;
