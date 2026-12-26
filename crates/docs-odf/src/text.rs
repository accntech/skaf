//! OpenDocument Text import and export. ZIP containers are handled by the package layer.
use skaf_docs_flow::Flow;
use skaf_docs_reader_model::{Document, SectionProps};
use skaf_docs_xml::{Canonical, El, Options};

mod charts;
mod forms;
mod reader;
mod styles;
mod writer;

pub use crate::{CryptError, TEMPLATE_MIME, TEXT_MIME, decrypt, encrypt, is_encrypted};

const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
const META: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const MATH: &str = "http://www.w3.org/1998/Math/MathML";
const NAMESPACES: &[(&str, &str)] = &[
    ("office", OFFICE),
    ("text", TEXT),
    ("style", STYLE),
    ("fo", FO),
    ("table", TABLE),
    ("draw", DRAW),
    ("svg", SVG),
    ("meta", META),
    ("xlink", XLINK),
    ("dc", DC),
    ("math", MATH),
    ("config", "urn:oasis:names:tc:opendocument:xmlns:config:1.0"),
    ("loext", "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"),
    ("form", "urn:oasis:names:tc:opendocument:xmlns:form:1.0"),
    ("chart", "urn:oasis:names:tc:opendocument:xmlns:chart:1.0"),
];

fn xml(bytes: &[u8]) -> Result<El, String> {
    let canonical = Canonical::new(NAMESPACES);
    Options { doctype: skaf_docs_xml::Doctype::Reject, ..Options::canonical(&canonical) }
        .strict()
        .parse(bytes)
        .map_err(|error| format!("Invalid OpenDocument XML: {error}"))
}

// Keep the archive available to the media loader while the parsed parts
// are borrowed. Release each decompressed byte buffer as soon as it is read.
struct Parts<'a> {
    content: El,
    styles: Option<El>,
    metadata: Option<El>,
    package: Option<crate::Package<'a>>,
}

impl<'a> Parts<'a> {
    fn package(bytes: &'a [u8]) -> Result<Self, String> {
        let package = crate::Package::open(bytes)?;
        let optional = |name| {
            if !package.contains(name) {
                return Ok(None);
            }
            xml(&package.read(name)?).map(Some)
        };
        Ok(Self {
            content: xml(&package.read("content.xml")?)?,
            styles: optional("styles.xml")?,
            metadata: optional("meta.xml")?,
            package: Some(package),
        })
    }

    fn flat(bytes: &[u8]) -> Result<Self, String> {
        Ok(Self { content: xml(bytes)?, styles: None, metadata: None, package: None })
    }

    fn document(&self, page: &SectionProps) -> Result<Document, String> {
        reader::read(&self.content, self.styles.as_ref(), self.metadata.as_ref(), self.package.as_ref(), page)
    }
}

pub fn import(bytes: &[u8]) -> Result<Document, String> {
    Parts::package(bytes)?.document(&SectionProps::default())
}

pub fn import_on(bytes: &[u8], page: &SectionProps) -> Result<Document, String> {
    Parts::package(bytes)?.document(page)
}

pub fn parse(bytes: &[u8]) -> Result<Flow, String> {
    let parts = Parts::package(bytes)?;
    reader::read_flow(&parts.content, parts.styles.as_ref(), parts.metadata.as_ref(), parts.package.as_ref())
}

pub fn import_flat(bytes: &[u8]) -> Result<Document, String> {
    Parts::flat(bytes)?.document(&SectionProps::default())
}

pub fn import_flat_on(bytes: &[u8], page: &SectionProps) -> Result<Document, String> {
    Parts::flat(bytes)?.document(page)
}

pub fn export(doc: &Document) -> Result<Vec<u8>, String> {
    writer::package(doc, TEXT_MIME)
}

pub fn export_template(doc: &Document) -> Result<Vec<u8>, String> {
    writer::package(doc, TEMPLATE_MIME)
}

pub fn export_flat(doc: &Document) -> Result<Vec<u8>, String> {
    writer::flat(doc)
}

fn points(value: &str) -> Option<f32> {
    let value = value.trim();
    let at = value.find(|c: char| !matches!(c, '-' | '+' | '0'..='9' | '.')).unwrap_or(value.len());
    let n = value[..at].parse::<f32>().ok()?;
    let factor = match &value[at..] {
        "pt" | "" => 1.,
        "pc" => 12.,
        "in" => 72.,
        "cm" => 72. / 2.54,
        "mm" => 72. / 25.4,
        "px" => 0.75,
        _ => return None,
    };
    let result = n * factor;
    result.is_finite().then_some(result.clamp(-15_840., 15_840.))
}

fn attr_pt(element: &El, key: &str) -> Option<f32> {
    points(element.attr(key)?)
}

fn percentage(value: &str) -> Option<f32> {
    let n = value.trim().strip_suffix('%')?.parse::<f32>().ok()?;
    n.is_finite().then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_reader_model::StoryRef;

    fn flat_document(body: &str) -> String {
        format!(
            r#"<office:document xmlns:office="{OFFICE}" xmlns:text="{TEXT}" xmlns:table="{TABLE}" office:mimetype="{TEXT_MIME}"><office:body><office:text>{body}</office:text></office:body></office:document>"#
        )
    }

    #[test]
    fn repeated_cells_and_rows_cannot_amplify_a_large_payload_past_the_copy_budget() -> Result<(), String> {
        let text = "contents!".repeat(2048);
        let input = flat_document(&format!(
            "<table:table><table:table-row table:number-rows-repeated='4294967295'><table:table-cell table:number-columns-repeated='4294967295'><text:p>{text}</text:p></table:table-cell></table:table-row></table:table>"
        ));
        let parsed = import_flat(input.as_bytes())?;
        let table = parsed
            .body
            .iter()
            .find_map(|block| match block.as_ref() {
                skaf_docs_reader_model::Block::Grid(table) => Some(table),
                _ => None,
            })
            .ok_or("Table is missing")?;
        let cells = table.rows.iter().flat_map(|row| &row.cells).count();
        assert!(cells > 1 && cells * text.len() < 34 << 20);
        assert!(skaf_docs_flow::Dropped::TableCells.reported());
        Ok(())
    }

    #[test]
    fn namespaced_reader_rejects_document_type_declarations() {
        let input = flat_document("<text:p>sample</text:p>");
        let input = format!("<!DOCTYPE office:document>{input}");
        assert!(import_flat(input.as_bytes()).is_err());
    }

    #[test]
    fn text_sections_keep_their_page_style_and_header() -> Result<(), String> {
        use skaf_docs_reader_model::{Block, PartKind, section::SectionStart};
        use std::sync::Arc;

        let mut source = Document::from_text("First page\nSecond page");
        let first_header = source.try_add_part(PartKind::Header, Document::from_text("First header").body).map_err(|err| err.to_string())?;
        let next_header = source.try_add_part(PartKind::Header, Document::from_text("Second header").body).map_err(|err| err.to_string())?;
        let mut first = source.last_section.clone();
        first.headers.default = Some(first_header);
        let Block::Text(paragraph) = Arc::make_mut(&mut source.body[0]) else {
            return Err("Expected first paragraph".into());
        };
        paragraph.section = Some(Box::new(first));
        source.last_section.page_w = 842.;
        source.last_section.page_h = 595.;
        source.last_section.landscape = true;
        source.last_section.start = SectionStart::NextPage;
        source.last_section.page_num_start = Some(3);
        source.last_section.headers.default = Some(next_header);

        let flat = import_flat(&export_flat(&source)?)?;
        let packed = import(&export(&source)?)?;
        for document in [flat, packed] {
            assert_eq!(document.plain_text(StoryRef::Body), "First page\nSecond page");
            let sections = document.sections();
            assert_eq!(sections.len(), 2);
            assert!(!sections[0].1.landscape);
            assert!(sections[1].1.landscape);
            assert_eq!(sections[1].1.page_num_start, Some(3));
            for ((_, section), header) in sections.into_iter().zip(["First header", "Second header"]) {
                let id = section.headers.default.ok_or("Expected a section header")?;
                assert_eq!(document.plain_text(StoryRef::part(id)), header);
            }
        }
        Ok(())
    }

    #[test]
    fn formatted_runs_keep_spaces_between_spans() -> Result<(), String> {
        let xml = flat_document("<text:p>First<text:s text:c='3'/><text:span>second</text:span><text:tab/>third</text:p>");
        let source = import_flat(xml.as_bytes())?;
        let next = import_flat(&export_flat(&source)?)?;
        assert_eq!(next.plain_text(StoryRef::Body), "First   second\tthird");
        Ok(())
    }
}
