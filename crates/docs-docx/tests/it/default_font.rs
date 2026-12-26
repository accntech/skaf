use super::border_lines::{WORD, fixture, paragraph};
use skaf_docs_model::{Document, props::CharProps};

#[test]
fn fontless_packages_use_word_fallback_in_all_script_slots() {
    let body = paragraph("", "Type specimen");
    let fonts = format!(r#"<w:fonts xmlns:w="{WORD}"/>"#);
    let new = Document::new().styles.resolve_char(None, &CharProps::default()).font;
    for defaults in ["<w:docDefaults/>", "<w:docDefaults><w:rPrDefault><w:rPr/></w:rPrDefault><w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>"]
    {
        let style = format!(r#"{defaults}<w:style w:type="paragraph" w:styleId="Normal" w:default="1"><w:name w:val="Normal"/></w:style>"#);
        let mut doc = fixture(&body, Some(&style), &[("fontTable", "word/fontTable.xml", &fonts)]);
        for _ in 0..2 {
            let p = doc.body[0].as_para().unwrap();
            let resolved = doc.styles.resolve_char(p.props.style.as_deref(), &p.runs[0].props);
            assert_eq!([resolved.font.as_str(), resolved.font_cs.as_str()], ["Times New Roman"; 2]);
            assert_ne!(resolved.font, new);
            doc = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
        }
    }
}
