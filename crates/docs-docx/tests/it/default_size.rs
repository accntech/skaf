//! Distinguish a new document's fallback from a missing Word style declaration.
use skaf_docs_archive::{Archive, Compression, Limits, Writer};
use skaf_docs_docx::{read, write};
use skaf_docs_model::{
    Document,
    props::{CharProps, DEFAULT_FONT_SIZE},
};
use std::sync::Arc;

fn active(document: &Document) -> f32 {
    document.styles.resolve_char(None, &CharProps::default()).size
}
fn sized(size: Option<f32>) -> Document {
    let mut doc = Document::new();
    Arc::make_mut(&mut doc.styles).default_chr.size = size;
    doc
}
#[test]
fn fallback_is_recorded_in_half_points() {
    let mut source = sized(None);
    for _ in 0..2 {
        assert_eq!(active(&source), DEFAULT_FONT_SIZE);
        let blob = write(&source).unwrap();
        let mut zip = Archive::open(&blob, Limits::new(256, 8 << 20)).unwrap();
        let styles = zip.read("word/styles.xml", 4 << 20).unwrap().unwrap();
        let root = skaf_docs_xml::parse(&styles).unwrap();
        let defaults = root.child("w:docDefaults").unwrap();
        assert_eq!(defaults.find("w:sz").unwrap().attr_u32("w:val"), Some(22));
        source = read(&blob).unwrap();
    }
    assert_eq!(active(&source), DEFAULT_FONT_SIZE);
}
#[test]
fn explicit_sizes_keep_half_point_precision() {
    for half_points in [16u16, 20, 22, 25, 36] {
        let points = f32::from(half_points) * 0.5;
        let restored = read(&write(&sized(Some(points))).unwrap()).unwrap();
        assert_eq!(active(&restored), points);
    }
}
#[test]
fn normal_cannot_replace_the_document_fallback() {
    let mut d = sized(None);
    Arc::make_mut(&mut d.styles).get_mut("Normal").unwrap().chr.size = Some(14.);
    let copy = read(&write(&d).unwrap()).unwrap();
    assert_eq!(copy.styles.default_chr.size, Some(DEFAULT_FONT_SIZE));
    assert_eq!(active(&copy), active(&d));
}
#[test]
fn external_styles_with_no_size_use_ten_points() {
    let ns = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let rel = |kind: &str, target: &str| {
        format!(
            "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Target='{target}' Id='rId1' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}'/></Relationships>"
        )
    };
    let mut package = Writer::new();
    for (file, xml) in [
        ("word/document.xml", format!("<w:document xmlns:w='{ns}'><w:body><w:p><w:r><w:t>Example</w:t></w:r></w:p></w:body></w:document>")),
        ("word/styles.xml", format!("<w:styles xmlns:w='{ns}'><w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault></w:docDefaults></w:styles>")),
        ("_rels/.rels", rel("officeDocument", "word/document.xml")),
        ("word/_rels/document.xml.rels", rel("styles", "styles.xml")),
    ] {
        package.add(file, xml.as_bytes(), Compression::Deflated).unwrap();
    }
    let original = read(&package.finish().unwrap()).unwrap();
    assert_eq!(original.styles.default_chr.size, Some(10.));
}
