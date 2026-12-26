//! LaTeX document interchange. Parsing never runs a TeX engine or reads included files.
use crate::model;
use skaf_docs_model::link::is_safe_href;
use skaf_docs_model::{APPLICATION_NAME, Document, SectionProps};
mod read;
mod source;
mod tabular;
mod write;

pub use read::parse;
pub use skaf_docs_equations::latex_text::{latex_to_linear, linear_to_latex};
pub use write::escape_text;

/// Maximum input to the document parser, in bytes.
pub const MAX_SOURCE: usize = 32 << 20;

pub fn import(bytes: &[u8]) -> Result<Document, String> {
    if bytes.len() > MAX_SOURCE {
        return Err("LaTeX input exceeds the 32 MiB limit".into());
    }
    let decoded = skaf_text_codecs::text(bytes);
    if decoded.len() > MAX_SOURCE {
        return Err("Decoded LaTeX exceeds the 32 MiB limit".into());
    }
    let (flow, limited) = read::checked(&decoded);
    if limited {
        return Err("LaTeX exceeds the document complexity limit".into());
    }
    crate::from_shared(model::to_doc(&flow))
}
pub fn import_on(bytes: &[u8], page: &SectionProps) -> Result<Document, String> {
    import(bytes).map(|document| crate::on_page(document, page))
}
pub fn export(doc: &Document) -> Result<String, String> {
    let document = crate::to_shared(doc)?;
    Ok(write::article(&model::from_doc(&document)))
}

#[cfg(test)]
mod tests;
