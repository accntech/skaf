use super::border_lines::{fixture, part, run, tags};

#[test]
fn script_languages_have_independent_round_trip_slots() {
    let english = run(r#"<w:lang w:bidi="ar-SA" w:eastAsia="ja-JP" w:val="en-US"/>"#, "First");
    let chinese = run(r#"<w:lang w:eastAsia="zh-CN"/>"#, "词语");
    let doc = fixture(&format!("<w:p>{english}{chinese}</w:p>"), None, &[]);
    let bytes = skaf_docs_docx::write(&doc).unwrap();
    let saved = skaf_docs_docx::read(&bytes).unwrap();
    for current in [&doc, &saved] {
        let runs = &current.body[0].as_para().unwrap().runs;
        assert_eq!(runs.len(), 2);
        for (r, wanted) in runs.iter().zip([(Some("en-US"), Some("ja-JP"), Some("ar-SA")), (None, Some("zh-CN"), None)]) {
            assert_eq!((r.props.lang.as_deref(), r.props.lang_ea.as_deref(), r.props.lang_bidi.as_deref()), wanted);
        }
    }
    let xml = part(&bytes, "word/document.xml");
    assert_eq!(tags(&xml, "w:lang").filter(|tag| tag.contains("w:eastAsia=")).count(), 2);
}

#[test]
fn a_character_style_saves_the_trimmed_east_asian_language() {
    let styles = r#"<w:style w:styleId="KoreanText" w:type="character"><w:name w:val="Korean text"/><w:rPr><w:lang w:eastAsia="  ko-KR  "/></w:rPr></w:style>"#;
    let body = format!("<w:p>{}</w:p>", run(r#"<w:rStyle w:val="KoreanText"/>"#, "한글"));
    let doc = fixture(&body, Some(styles), &[]);
    assert_eq!(doc.styles.get("KoreanText").unwrap().chr.lang_ea.as_deref(), Some("ko-KR"));
    let output = part(&skaf_docs_docx::write(&doc).unwrap(), "word/styles.xml");
    assert!(tags(&output, "w:lang").any(|tag| tag.contains(r#"w:eastAsia="ko-KR""#)));
}
