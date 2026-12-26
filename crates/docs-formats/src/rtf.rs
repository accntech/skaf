//! Skaf Docs integration with the `craft-rtf` reader and writer.

use skaf_docs_model::{APPLICATION_NAME, Document};
use skaf_docs_rtf::doc as codec;

pub fn import(bytes: &[u8]) -> Result<Document, String> {
    codec::import(bytes).and_then(crate::from_shared)
}

/// The imported document's body represented in the shared flow model.
pub fn parse(bytes: &[u8]) -> Result<crate::model::Flow, String> {
    codec::import(bytes).map(|document| crate::model::from_doc(&document))
}

pub fn export(doc: &Document) -> Result<String, String> {
    crate::to_shared(doc).map(|document| codec::export_with_generator(&document, APPLICATION_NAME))
}
