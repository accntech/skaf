use super::border_lines::{fixture, part, run};
use skaf_docs_model::props::Ligatures;

fn feature(value: &str) -> String {
    format!(r#"<w14:ligatures w14:val="{value}"/>"#)
}

#[test]
fn ligature_setting_is_distinct_in_defaults_character_styles_and_runs() {
    let style = format!(
        r#"<w:docDefaults><w:rPrDefault><w:rPr>{}</w:rPr></w:rPrDefault></w:docDefaults><w:style w:styleId="Typeset" w:type="character"><w:name w:val="Typeset"/><w:rPr>{}</w:rPr></w:style>"#,
        feature("standardContextual"),
        feature("none")
    );
    let direct = format!(r#"<w:rStyle w:val="Typeset"/>{}"#, feature("historicalDiscretional"));
    let mut doc = fixture(&format!("<w:p>{}</w:p>", run(&direct, "office")), Some(&style), &[]);
    let expected = ["standardContextual", "none", "historicalDiscretional"].map(Ligatures::from_ooxml);
    for _ in 0..3 {
        let direct = &doc.body[0].as_para().unwrap().runs[0].props;
        let style = &doc.styles.get("Typeset").unwrap().chr;
        assert_eq!([doc.styles.default_chr.ligatures, style.ligatures, direct.ligatures], expected);
        assert!(direct.text_effects.is_none());
        doc = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    }
}

#[test]
fn an_unset_ligature_choice_creates_no_extension_markup() {
    for xml in [String::new(), feature("invented"), "<w14:ligatures/>".to_string()] {
        let doc = fixture(&format!("<w:p>{}</w:p>", run(&xml, "affinity")), Some("<w:docDefaults/>"), &[]);
        assert!(doc.body[0].as_para().unwrap().runs[0].props.ligatures.is_none());
        let result = skaf_docs_docx::write(&doc).unwrap();
        for name in ["word/document.xml", "word/styles.xml"] {
            assert!(!part(&result, name).contains("ligatures"), "{name}, {xml}");
        }
    }
}
