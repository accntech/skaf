//! Import compound Word files directly into the Skaf Docs editor model.
mod bookmarks;
mod fields;
mod forms;
mod frames;
mod legacy_sections;
mod lists;
mod metadata;
mod pictures;
mod properties;
mod sections;
mod story;
mod stream;
mod tables;
mod textboxes;

mod error;
pub use error::DocbinError;
use skaf_docs_model::{Document, cfb_guard};

pub fn read(input: &[u8]) -> Result<Document, DocbinError> {
    read_with_password(input, None)
}

pub fn is_encrypted(input: &[u8]) -> bool {
    cfb_guard::check(input).is_ok() && stream::encrypted(input)
}

pub fn read_with_password(input: &[u8], password: Option<&str>) -> Result<Document, DocbinError> {
    cfb_guard::check(input).map_err(DocbinError::Limit)?;
    story::decode(input, password)?.ok_or(DocbinError::Unsupported)
}

pub fn from_shared_model(decoded: skaf_docs_reader_model::Document) -> Result<Document, DocbinError> {
    use skaf_docs_docx::DocxError;
    skaf_docs_docx::from_shared_model(decoded).map_err(|err| match err {
        DocxError::Limit(reason) => DocbinError::Limit(reason),
        other => DocbinError::Malformed(other.to_string()),
    })
}

#[cfg(test)]
mod contract;
#[cfg(test)]
mod tests;
