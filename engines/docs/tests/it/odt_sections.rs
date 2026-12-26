use super::odt_objects::{fixture, part, xml};
use skaf_docs_engine::io;
use skaf_docs_model::Document;

/// DOCX section records in body order, including the final body-level record.
pub(super) fn check_sections(doc: &Document, restart: [bool; 4], rule: bool) -> Vec<String> {
    assert_eq!(doc.sections().len(), 4);
    let package = io::save_bytes("pages.docx", doc).expect("convert to Word");
    let body = part(&package, "word/document.xml");
    let records: Vec<_> =
        body.match_indices("<w:sectPr").map(|(i, _)| body[i..].split_once("</w:sectPr>").expect("closed section").0.to_owned()).collect();
    assert_eq!(records.len(), 4);
    for (i, s) in records.iter().enumerate() {
        let wide = i == 1 || i == 2;
        assert_eq!(s.contains("w:orient=\"landscape\""), wide);
        let (w, h) = if wide { (16838, 11906) } else { (11906, 16838) };
        for attr in [format!("w:w=\"{w}\""), format!("w:h=\"{h}\"")] {
            assert!(s.contains(&attr), "section {i} missing {attr}: {s}");
        }
        assert_eq!(s.contains("w:num=\"2\""), i == 2);
        assert_eq!(s.contains("<w:type w:val=\"continuous\""), i == 2);
        if rule && i == 2 {
            assert!(s.contains("w:sep=\"1\""));
        }
        assert_eq!(s.contains("w:start=\"1\""), restart[i]);
        if restart[i] {
            assert!(s.contains("<w:pgNumType"));
        }
    }
    records
}

#[test]
fn odf_page_styles_and_an_in_page_column_section_convert_to_four_sections() {
    let mut layouts = String::new();
    for (name, w, h, orientation) in [("Vertical", "21", "29.7", "portrait"), ("Horizontal", "29.7", "21", "landscape")] {
        layouts += &format!(
            "<style:page-layout style:name='{name}'><style:page-layout-properties fo:page-width='{w}cm' fo:page-height='{h}cm' style:print-orientation='{orientation}' fo:margin='2cm'/></style:page-layout>"
        );
    }
    let masters = [("Default", "Vertical"), ("Plate", "Horizontal"), ("Appendix", "Vertical")]
        .map(|(style, layout)| format!("<style:master-page style:name='{style}' style:page-layout-name='{layout}'/>"))
        .join("");
    let styles = xml(
        "document-styles",
        &format!("<office:automatic-styles>{layouts}</office:automatic-styles><office:master-styles>{masters}</office:master-styles>"),
    );
    let switches=["Plate","Appendix"].map(|name|format!("<style:style style:family='paragraph' style:name='Use{name}' style:master-page-name='{name}'><style:paragraph-properties style:page-number='1' fo:break-before='page'/></style:style>")).join("");
    let auto = format!(
        "<office:automatic-styles>{switches}<style:style style:name='Parallel' style:family='section'><style:section-properties><style:columns fo:column-count='2' fo:column-gap='12mm'><style:column-sep style:width='0.3mm'/></style:columns></style:section-properties></style:style></office:automatic-styles>"
    );
    let body = "<text:p>Contents</text:p><text:p text:style-name='UsePlate'>Map</text:p><table:table><table:table-column/><table:table-row><table:table-cell><text:p>Scale</text:p></table:table-cell></table:table-row></table:table><text:section text:name='Notes' text:style-name='Parallel'><text:p>East</text:p><text:p>West</text:p></text:section><text:p text:style-name='UseAppendix'>Legend</text:p>";
    let doc = io::open_bytes("survey.odt", &fixture(body, &auto, &[("styles.xml", styles.as_bytes())])).expect("open page styles");
    check_sections(&doc, [false, true, false, true], true);
}
