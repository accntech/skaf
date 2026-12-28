//! Skaf Docs boundary for WordprocessingML, XML and Office packages.
//! Package codecs operate on their own data types. This crate owns the mapping
//! to editor state and distinguishes a failed conversion from a blank document.
use document::{Document, Source, cfb_guard, chart::ChartSpec};

const ENTITY: &str = "skaf:docx-comment-kind/";
const ENTITY_URI: &str = "{CE6994B0-6A32-4C9F-8C6B-6E91EDA988CE}";
// DrawingML scheme in editor palette order, used for both import and export.
const SCHEME: [&str; 12] = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];
const ROW_IDS: [&str; 6] = ["w:rsidRPr", "w:rsidR", "w:rsidDel", "w:rsidTr", "w14:paraId", "w14:textId"];
const DRAWING_CREATION_NS: &str = "http://schemas.microsoft.com/office/drawing/2014/main";
const DRAWING_CREATION_EXT: &str = "{FF2B5EF4-FFF2-40B4-BE49-F238E27FC236}";
const QR_PICTURE_NS: &str = "urn:skaf:docs:qr-picture:v1";
const QR_PICTURE_EXT: &str = "{0BE85ECB-BC4F-4344-AB4B-4D9B2DC6F996}";

fn valid_numbering_identity(id: u32) -> bool {
    (1..i32::MAX as u32).contains(&id)
}
mod package;
pub use package::{AltChunk, DocxError, Flavor};
mod chart_output;
mod diagram_parts;
mod metadata;
mod office;
mod output;
pub use metadata::{MAX_XML_FILE, XmlKind, package_title, sniff_xml};
pub use office::*;

#[cfg(test)]
mod contract;
mod fit;
mod flat;
mod ink;
mod input;
mod linked_chart;
pub mod mail_merge;
mod relief;
mod setting_parts;
mod smart_tags;
mod strict;
mod supplement;
mod text_art;
mod transfer;
mod watermark;
mod word2003;

use transfer::convert_ref;
pub use transfer::{from_shared_model, to_shared_model};

pub type ChunkImporter<'a> = &'a dyn Fn(&AltChunk<'_>) -> Option<Document>;

/// Credentials apply only to the outer container. A child can only see its
/// importer, even if a nested document is itself password protected.
#[derive(Clone, Copy, Default)]
pub struct ReadOptions<'a> {
    password: Option<&'a str>,
    content: ContentOptions<'a>,
}

#[derive(Clone, Copy, Default)]
struct ContentOptions<'a> {
    chunks: Option<ChunkImporter<'a>>,
}

impl<'a> ReadOptions<'a> {
    pub const fn new(password: Option<&'a str>) -> Self {
        Self { password, content: ContentOptions { chunks: None } }
    }
    pub const fn with_importer(mut self, handler: ChunkImporter<'a>) -> Self {
        self.content.chunks = Some(handler);
        self
    }
}

pub fn read(data: &[u8]) -> Result<Document, DocxError> {
    read_with_password(data, None)
}

pub fn read_with_password(data: &[u8], password: Option<&str>) -> Result<Document, DocxError> {
    read_with(data, &ReadOptions::new(password))
}

pub fn read_with(data: &[u8], options: &ReadOptions<'_>) -> Result<Document, DocxError> {
    cfb_guard::check(data).map_err(DocxError::Limit)?;
    // Zeroize decrypted bytes on every exit from the importer.
    let plaintext;
    let data = if ::office::is_encrypted(data) {
        plaintext = zeroize::Zeroizing::new(decrypt(data, options.password)?);
        plaintext.as_slice()
    } else {
        data
    };
    input::read_with_options(data, &options.content).ok_or_else(|| diagnostic::classify(data))
}

const COPY_PREVIEW: &str = "skaf:docx.read-only-preview";

/// Read the document model of a ZIP Word package for a read-only preview.
/// The caller must retain the original bytes and may save only unchanged copies.
pub fn read_copy_preview(data: &[u8], options: &ReadOptions<'_>) -> Option<Document> {
    let mut document = input::read_copy_preview(data, &options.content)?;
    document.passthrough.insert(COPY_PREVIEW.into(), Default::default());
    Some(document)
}

/// Open an unencrypted Word package as a separate copy after removing
/// malformed, standalone drawing lines. Returns the number of removed lines.
pub fn read_repairing_lines(data: &[u8], options: &ReadOptions<'_>) -> Option<(Document, usize)> {
    input::read_repairing_lines(data, &options.content)
}

fn require_writable_model(doc: &Document) -> Result<(), DocxError> {
    if doc.passthrough.contains_key(COPY_PREVIEW) {
        return Err(DocxError::ReadOnlyPreview);
    }
    Ok(())
}

pub fn read_xml(data: &[u8]) -> Result<Document, DocxError> {
    match sniff_xml(data) {
        XmlKind::FlatOpc => read(&flat::unpack(data)?),
        XmlKind::WordMl2003 => word2003::read(data),
        XmlKind::Other => Err(DocxError::NotWordXml),
    }
}

pub fn is_encrypted(data: &[u8]) -> bool {
    if cfb_guard::check(data).is_err() {
        return false;
    }
    ::office::is_encrypted(data)
}

/// Export the fixed-page and flowing models built by the PDF converter.
/// The producer name is local to this call, including during concurrent edits.
pub fn write_pdf_conversion(source: document_reader::Document) -> Result<Vec<u8>, DocxError> {
    let model = from_shared_model(source)?;
    require_writable_model(&model)?;
    if model.has_radio_controls() {
        return Err(DocxError::RadioControls);
    }
    output::generate(&model, Flavor::Document, "Skaf")?.ok_or(DocxError::Unsupported("save"))
}

pub fn write(doc: &Document) -> Result<Vec<u8>, DocxError> {
    write_as(doc, Flavor::Document)
}

mod diagnostic;
mod radios;

fn save_package(doc: &Document, flavor: Flavor, flatten: bool) -> Result<Vec<u8>, DocxError> {
    require_writable_model(doc)?;
    let projected;
    let doc = if doc.has_radio_controls() {
        if !flatten {
            return Err(DocxError::RadioControls);
        }
        projected = radios::project(doc);
        &projected
    } else {
        doc
    };
    if let Some(bytes) = output::write_as(doc, flavor)? {
        return Ok(bytes);
    }
    if doc.has_unbalanced_field_ranges() {
        let mut balanced = doc.clone();
        balanced.balance_field_ranges();
        if let Some(bytes) = output::write_as(&balanced, flavor)? {
            return Ok(bytes);
        }
    }
    Err(DocxError::Unsupported("save"))
}

pub fn write_as(doc: &Document, flavor: Flavor) -> Result<Vec<u8>, DocxError> {
    save_package(doc, flavor, false)
}

pub fn write_as_flattening_radios(doc: &Document, flavor: Flavor) -> Result<Vec<u8>, DocxError> {
    save_package(doc, flavor, true)
}

pub fn write_flat(doc: &Document) -> Result<Vec<u8>, DocxError> {
    flat::pack(&write(doc)?)
}

pub fn write_wordml2003(doc: &Document) -> Result<Vec<u8>, DocxError> {
    require_writable_model(doc).and_then(|()| word2003::write(doc))
}

mod fonts;
pub use fonts::{EmbeddedFont, FontStyle, embedded_fonts, visit_embedded_fonts};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources<Records = Vec<Source>> {
    pub sources: Records,
    /// Entries ignored due to identity collisions or the import limit.
    pub skipped: usize,
    pub style: Option<String>,
}

mod sources;
pub use sources::{MAX_SOURCES, read_sources, visit_sources};

mod diagrams;
pub use diagrams::{chart_items, smart_art_items};

pub fn chart_xml(spec: &ChartSpec) -> Vec<u8> {
    chart_output::write(spec)
}

/// Convert paper geometry and section formatting without synthesizing a
/// document, a default style sheet and an empty paragraph for each import.
pub fn to_shared_section(section: &document::SectionProps) -> Result<document_reader::SectionProps, DocxError> {
    convert_ref(section)
}
