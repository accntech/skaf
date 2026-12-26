//! HTML interchange for clipboard fragments, standalone pages, and MIME archives.
//! Resource resolution is restricted to embedded data and the caller's loader.
use crate::model;
use skaf_docs_model::{Document, SectionProps};
mod css;
mod entities;
mod lex;
mod read;
mod table;
mod text_breaks;
mod write;

pub use css::{PAGE_FONT, css_len_pt};
pub use entities::{decode, decode_as, decode_entity, esc, unescape};
pub use read::{ImageLoader, parse, parse_with};
pub use text_breaks::keep_text_breaks;
pub use write::{export_flow, inlines_html};

pub fn import(html: &str) -> Result<Document, String> {
    import_with(html, &|_| None)
}
pub fn import_page(html: &str, images: ImageLoader<'_>) -> Result<Document, String> {
    let flow = read::document(html, images, true)?;
    crate::from_shared(model::to_doc(&flow))
}
pub fn import_with(html: &str, images: ImageLoader<'_>) -> Result<Document, String> {
    let flow = read::document(html, images, false)?;
    crate::from_shared(model::to_doc(&flow))
}
pub fn import_on(html: &str, images: ImageLoader<'_>, page: &SectionProps) -> Result<Document, String> {
    let section = crate::shared_section(page)?;
    let flow = read::document(html, images, true)?;
    crate::from_shared(model::to_doc_in(&flow, section))
}

pub fn export(doc: &Document) -> Result<String, String> {
    crate::to_shared(doc).map(|model| write::export(&model))
}
pub fn export_fragment(doc: &Document) -> Result<String, String> {
    crate::to_shared(doc).map(|model| write::export_fragment(&model))
}
#[cfg(test)]
mod tests;
