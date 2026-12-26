use super::border_lines::{WORD, fixture, paragraph};
use skaf_docs_model::{PartKind, props::LineSpacing};

#[test]
fn an_undefined_style_keeps_its_reference_and_resolves_to_the_real_default() {
    for id in ["Normal", "BodyDefault"] {
        let style = format!(
            r#"<w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="200"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:styleId="{id}" w:type="paragraph" w:default="1"><w:name w:val="Normal"/><w:pPr><w:spacing w:lineRule="auto" w:line="259" w:after="40" w:before="20"/></w:pPr><w:rPr><w:sz w:val="26"/></w:rPr></w:style>"#
        );
        let reference = r#"<w:pStyle w:val="Footer"/>"#;
        let body = format!(
            r#"{}{}<w:sectPr><w:footerReference r:id="footer" w:type="default"/></w:sectPr>"#,
            paragraph(reference, "Page body"),
            paragraph("", "Normal paragraph")
        );
        let footer = format!(r#"<w:ftr xmlns:w="{WORD}">{}</w:ftr>"#, paragraph(&format!("{reference}<w:jc w:val=\"center\"/>"), "Page footer"));
        let mut doc = fixture(&body, Some(&style), &[("footer", "word/footer1.xml", &footer)]);
        for _ in 0..2 {
            let normal = doc.body[1].as_para().unwrap();
            let props = doc.styles.resolve_para(&normal.props);
            assert_eq!((props.space_before, props.space_after), (1.0, 2.0), "{id}");
            let footer = doc.parts.values().find(|part| part.kind == PartKind::Footer).unwrap();
            for p in [doc.body[0].as_para().unwrap(), footer.blocks[0].as_para().unwrap()] {
                assert_eq!(p.props.style.as_deref(), Some("Footer"));
                let para = doc.styles.resolve_para(&p.props);
                assert_eq!((para.space_before, para.space_after, para.line_spacing), (1.0, 2.0, LineSpacing::Multiple(259.0 / 240.0)));
                assert_eq!(doc.styles.resolve_char(p.props.style.as_deref(), &Default::default()).size, 13.0);
            }
            doc = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
        }
    }
}
