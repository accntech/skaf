//! Skaf Docs text and interchange formats. The extension table defines
//! which readers and writers are available. Errors in model conversion
//! propagate to the caller before any output is written.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

fn on_page(mut document: skaf_docs_model::Document, page: &skaf_docs_model::SectionProps) -> skaf_docs_model::Document {
    document.last_section.clone_from(page);
    document
}

/// Export options for review comments.
pub mod comments;
/// MathML interchange for equations.
pub mod mathml;
/// Conversions used by several importers.
pub mod model;
/// Mail merge recipient data.
pub mod sheet;

/// Standalone HTML and clipboard fragments.
pub mod html;
/// LaTeX articles and fragments.
pub mod latex;
/// Markdown import and export.
pub mod markdown;
/// MIME web archives.
pub mod mht;
/// Flat, packaged and template OpenDocument files.
pub mod odt;
/// Rich Text Format.
pub mod rtf;
/// Plain text, including legacy encodings.
pub mod txt;

use skaf_docs_model::Document;

/// Reject archives with excessive directory entries before opening them.
pub const MAX_ZIP_ENTRIES: u64 = 20_000;

#[cfg(any(test, feature = "test-support"))]
mod faults;
#[cfg(any(test, feature = "test-support"))]
pub use faults::{with_shared_conversion_error, with_shared_conversion_error_after};

fn adapt<T>(convert: impl FnOnce() -> Result<T, skaf_docs_docx::DocxError>) -> Result<T, String> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(message) = faults::take_shared_error() {
        return Err(message);
    }
    convert().map_err(|error| error.to_string())
}

pub(crate) fn shared_section(page: &skaf_docs_model::SectionProps) -> Result<skaf_docs_reader_model::SectionProps, String> {
    adapt(|| skaf_docs_docx::to_shared_section(page))
}

pub(crate) fn from_shared(input: skaf_docs_reader_model::Document) -> Result<Document, String> {
    adapt(|| skaf_docs_docx::from_shared_model(input))
}

pub(crate) fn to_shared(input: &Document) -> Result<skaf_docs_reader_model::Document, String> {
    let mut output = adapt(|| skaf_docs_docx::to_shared_model(input))?;
    // Pin the editor's implicit family before a writer applies its own defaults.
    let styles = std::sync::Arc::make_mut(&mut output.styles);
    styles.default_chr.font.get_or_insert_with(|| skaf_docs_model::styles::UNNAMED_FONT.to_owned());
    Ok(output)
}

#[derive(Clone, Copy)]
enum Format {
    Text,
    Markdown,
    Html,
    WebArchive,
    Rtf,
    Odt,
    Ott,
    Fodt,
    Latex,
}

const FILE_TYPES: &[(&str, Format)] = &[
    ("txt", Format::Text),
    ("text", Format::Text),
    ("md", Format::Markdown),
    ("markdown", Format::Markdown),
    ("html", Format::Html),
    ("htm", Format::Html),
    ("xhtml", Format::Html),
    ("mht", Format::WebArchive),
    ("mhtml", Format::WebArchive),
    ("rtf", Format::Rtf),
    ("odt", Format::Odt),
    ("ott", Format::Ott),
    ("fodt", Format::Fodt),
    ("tex", Format::Latex),
    ("latex", Format::Latex),
    ("ltx", Format::Latex),
];

/// File suffixes available to format selection and file dialogs.
pub const EXTENSIONS: &[&str] = &{
    let mut names = [""; FILE_TYPES.len()];
    let mut i = 0;
    while i < FILE_TYPES.len() {
        names[i] = FILE_TYPES[i].0;
        i += 1;
    }
    names
};

impl Format {
    fn find(extension: &str) -> Option<Self> {
        let extension = extension.trim_start_matches('.');
        FILE_TYPES.iter().find(|(name, _)| name.eq_ignore_ascii_case(extension)).map(|&(_, format)| format)
    }

    fn read(self, bytes: &[u8], page: Option<&skaf_docs_model::SectionProps>) -> Result<Document, String> {
        match self {
            Self::Text => Ok(match page {
                Some(page) => txt::import_on(bytes, page),
                None => txt::import(bytes),
            }),
            Self::Markdown => {
                let text = txt::decode(bytes);
                match page {
                    Some(page) => markdown::import_on(&text, page),
                    None => markdown::import(&text),
                }
            }
            Self::Html => {
                let content = html::decode(bytes);
                match page {
                    Some(page) => html::import_on(&content, &|_| None, page),
                    None => html::import(&content),
                }
            }
            Self::WebArchive => match page {
                Some(page) => mht::import_on(bytes, page),
                None => mht::import(bytes),
            },
            Self::Rtf => rtf::import(bytes),
            Self::Odt | Self::Ott => match page {
                Some(page) => odt::import_on(bytes, page),
                None => odt::import(bytes),
            },
            Self::Fodt => match page {
                Some(page) => odt::import_flat_on(bytes, page),
                None => odt::import_flat(bytes),
            },
            Self::Latex => match page {
                Some(section) => latex::import_on(bytes, section),
                None => latex::import(bytes),
            },
        }
    }

    fn write(self, doc: &Document) -> Option<Result<Vec<u8>, String>> {
        let data = match self {
            Self::Text => Ok(txt::export(doc)),
            Self::Markdown => markdown::export(doc).map(String::into_bytes),
            Self::Html => html::export(doc).map(String::into_bytes),
            Self::Rtf => rtf::export(doc).map(String::into_bytes),
            Self::Odt => odt::export(doc),
            Self::Ott => odt::export_template(doc),
            Self::Fodt => odt::export_flat(doc),
            Self::Latex => latex::export(doc).map(String::into_bytes),
            Self::WebArchive => return None,
        };
        Some(data)
    }

    fn comment_format(self) -> Option<&'static str> {
        match self {
            Self::Text => Some("txt"),
            Self::Markdown => Some("md"),
            Self::Html => Some("html"),
            _ => None,
        }
    }
}

/// Import `bytes` in the format named by `ext`; extension matching is ASCII case-insensitive.
pub fn import(ext: &str, bytes: &[u8]) -> Option<Result<Document, String>> {
    Some(Format::find(ext)?.read(bytes, None))
}

/// Use `page` for formats where the source does not specify page size and margins.
pub fn import_on(ext: &str, bytes: &[u8], page: &skaf_docs_model::SectionProps) -> Option<Result<Document, String>> {
    Some(Format::find(ext)?.read(bytes, Some(page)))
}

/// Export `doc` when `ext` names a writable format.
pub fn export(ext: &str, doc: &Document) -> Option<Result<Vec<u8>, String>> {
    Format::find(ext)?.write(doc)
}

/// Options for creating a separate document with [`export_with`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// Append the document's comments and replies to HTML, Markdown and plain text copies.
    pub comments: bool,
}

/// Export `doc` with optional annotations.
pub fn export_with(ext: &str, doc: &Document, opts: &ExportOptions) -> Option<Result<Vec<u8>, String>> {
    let format = Format::find(ext)?;
    let data = format.write(doc)?;
    Some(match format.comment_format().filter(|_| opts.comments) {
        Some(extension) => data.map(|bytes| comments::append(extension, doc, bytes)),
        None => data,
    })
}

#[cfg(test)]
use skaf_docs_model::test_log;
#[cfg(test)]
mod tests;
