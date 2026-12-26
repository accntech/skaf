//! Compound border presets belong to their individual paragraph, cell, and page edges.

use skaf_docs_model::{Document, props::BorderStyle};

pub(super) const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub(super) fn fixture(body: &str, styles: Option<&str>, extra: &[(&str, &str, &str)]) -> Document {
    let ns = format!(r#"xmlns:w="{WORD}" xmlns:r="{OFFICE}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml""#);
    let document = format!("<w:document {ns}><w:body>{body}</w:body></w:document>");
    let styles_xml = styles.map(|value| format!("<w:styles {ns}>{value}</w:styles>"));
    let mut relationships = String::from(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    let root = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="document" Type="{OFFICE}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let mut entries = vec![("_rels/.rels", root.as_bytes()), ("word/document.xml", document.as_bytes())];
    if let Some(styles) = &styles_xml {
        entries.push(("word/styles.xml", styles.as_bytes()));
        relationships.push_str(&format!(r#"<Relationship Id="styles" Type="{OFFICE}/styles" Target="styles.xml"/>"#));
    }
    for &(role, name, contents) in extra {
        let target = name.strip_prefix("word/").unwrap();
        relationships.push_str(&format!(r#"<Relationship Id="{role}" Type="{OFFICE}/{role}" Target="{target}"/>"#));
        entries.push((name, contents.as_bytes()));
    }
    relationships.push_str("</Relationships>");
    entries.push(("word/_rels/document.xml.rels", relationships.as_bytes()));
    skaf_docs_docx::read(&super::fixtures::zip(&entries)).unwrap()
}

pub(super) fn part(data: &[u8], name: &str) -> String {
    let limits = skaf_docs_archive::Limits::new(10_000, 64 << 20);
    let mut archive = skaf_docs_archive::Archive::open(data, limits).unwrap();
    String::from_utf8(archive.read(name, 16 << 20).unwrap().unwrap()).unwrap()
}

pub(super) fn tags<'a>(xml: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    xml.split('<').skip(1).filter_map(move |element| {
        let (opening, _) = element.split_once('>')?;
        let rest = opening.strip_prefix(name)?;
        rest.starts_with([' ', '/', '\t', '\n']).then_some(opening).or_else(|| rest.is_empty().then_some(opening))
    })
}

pub(super) fn paragraph(properties: &str, text: &str) -> String {
    format!("<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
}

pub(super) fn run(properties: &str, text: &str) -> String {
    format!("<w:r><w:rPr>{properties}</w:rPr><w:t>{text}</w:t></w:r>")
}

fn edge(name: &str, style: &str) -> String {
    format!(r#"<w:{name} w:val="{style}" w:sz="48" w:space="2" w:color="672347"/>"#)
}

#[test]
fn named_page_art_retains_the_original_width_and_edge() {
    let doc = fixture(
        r#"<w:p/><w:sectPr><w:pgBorders w:offsetFrom="page">
            <w:right w:val="mapleMuffins" w:sz="29" w:space="10" w:color="552211"/>
        </w:pgBorders></w:sectPr>"#,
        None,
        &[],
    );
    assert_eq!(doc.last_section.page_border_settings.effects[3].art.and_then(|value| value.ooxml()), Some("mapleMuffins"));
    let bytes = skaf_docs_docx::write(&doc).unwrap();
    let xml = part(&bytes, "word/document.xml");
    assert!(
        tags(&xml, "w:right").any(|tag| tag.contains(r#"w:val="mapleMuffins""#) && tag.contains(r#"w:sz="29""#) && tag.contains(r#"w:space="10""#))
    );
    assert_eq!(skaf_docs_docx::read(&bytes).unwrap().last_section.page_border_settings.effects[3], doc.last_section.page_border_settings.effects[3]);
}

#[test]
fn compound_strokes_keep_their_styles_on_both_paragraph_edges() {
    use BorderStyle::*;
    for (value, model) in [
        ("thickThinLargeGap", ThickThinLargeGap),
        ("thinThickSmallGap", ThinThickSmallGap),
        ("thinThickThinMediumGap", ThinThickThinMediumGap),
        ("thickThinSmallGap", ThickThinSmallGap),
        ("thinThickThinSmallGap", ThinThickThinSmallGap),
        ("thinThickMediumGap", ThinThickMediumGap),
        ("thickThinMediumGap", ThickThinMediumGap),
        ("thinThickLargeGap", ThinThickLargeGap),
        ("thinThickThinLargeGap", ThinThickThinLargeGap),
    ] {
        let borders = format!("<w:pBdr>{}{}</w:pBdr>", edge("top", value), edge("bottom", value));
        let doc = fixture(&paragraph(&borders, "Border sample"), Option::None, &[]);
        let stored = doc.body[0].as_para().unwrap().props.borders.unwrap();
        assert_eq!((stored.outer[0].unwrap().style, stored.outer[2].unwrap().style), (model, model));
        let xml = part(&skaf_docs_docx::write(&doc).unwrap(), "word/document.xml");
        for name in ["w:top", "w:bottom"] {
            assert!(tags(&xml, name).any(|tag| tag.contains(&format!(r#"w:val="{value}""#))), "{name}, {value}");
        }
        assert_eq!(xml.matches(&format!(r#"w:val="{value}""#)).count(), 2);
        assert!(!xml.contains(r#"w:val="single""#));
    }
}

#[test]
fn table_cell_and_page_each_write_their_own_compound_border() {
    let table = edge("top", "thickThinLargeGap");
    let cell = edge("left", "thinThickSmallGap");
    let page = edge("right", "thinThickThinMediumGap");
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblBorders>{table}</w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcBorders>{cell}</w:tcBorders></w:tcPr><w:p/></w:tc></w:tr></w:tbl><w:p/><w:sectPr><w:pgBorders w:offsetFrom="text">{page}</w:pgBorders></w:sectPr>"#
    );
    let xml = part(&skaf_docs_docx::write(&fixture(&body, None, &[])).unwrap(), "word/document.xml");
    for value in ["thickThinLargeGap", "thinThickSmallGap", "thinThickThinMediumGap"] {
        assert_eq!(xml.matches(&format!(r#"w:val="{value}""#)).count(), 1);
    }
}
