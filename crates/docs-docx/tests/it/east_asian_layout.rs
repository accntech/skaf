use super::border_lines::{fixture, part, run, tags};
use skaf_docs_model::props::{CombineBrackets, EastAsianLayout};

#[test]
fn vertical_layout_distinguishes_combining_compression_and_plain_runs() {
    let fixtures = [
        ("前文", "", None),
        (
            "割り注",
            r#"<w:eastAsianLayout w:combineBrackets="round" w:combine="on" w:id="19"/>"#,
            Some(EastAsianLayout { id: Some(19), combine_form: From::from((Some(true), Some(CombineBrackets::Round))), ..Default::default() }),
        ),
        (
            "45",
            r#"<w:eastAsianLayout w:vertCompress="true" w:vert="on" w:id="25"/>"#,
            Some(EastAsianLayout { id: Some(25), vertical_form: From::from((Some(true), Some(true))), ..Default::default() }),
        ),
        ("頁", "", None),
    ];
    let contents: String = fixtures.iter().map(|(text, props, _)| run(props, text)).collect();
    let doc = fixture(&format!(r#"<w:p>{contents}</w:p><w:sectPr><w:textDirection w:val="tbRl"/></w:sectPr>"#), None, &[]);
    let output = skaf_docs_docx::write(&doc).unwrap();
    let reopened = skaf_docs_docx::read(&output).unwrap();
    for current in [&doc, &reopened] {
        let para = current.body[0].as_para().unwrap();
        let mut offset = 0;
        for (text, _, expected) in &fixtures {
            let mut end = 0;
            let found = para
                .runs
                .iter()
                .find(|r| {
                    end += r.len;
                    end > offset
                })
                .unwrap();
            assert_eq!(&found.props.east_asian_layout, expected, "{text}");
            offset += text.len();
        }
    }
    let xml = part(&output, "word/document.xml");
    let eal: Vec<_> = tags(&xml, "w:eastAsianLayout").collect();
    assert_eq!(
        eal,
        [r#"w:eastAsianLayout w:id="19" w:combine="1" w:combineBrackets="round"/"#, r#"w:eastAsianLayout w:id="25" w:vert="1" w:vertCompress="1"/"#]
    );
}

#[test]
fn style_layout_survives_and_run_layout_follows_language_in_wml() {
    let style = r#"<w:style w:type="character" w:styleId="Digits"><w:name w:val="Digits"/><w:rPr><w:eastAsianLayout w:vert="on" w:id="31"/></w:rPr></w:style>"#;
    let horizontal = run(r#"<w:eastAsianLayout w:vert="1"/><w:lang w:val="ja-JP"/><w:b/>"#, "28");
    let styled = run(r#"<w:rStyle w:val="Digits"/>"#, "28");
    let saved = skaf_docs_docx::write(&fixture(&format!("<w:p>{horizontal}{styled}</w:p>"), Some(style), &[])).unwrap();
    let xml = part(&saved, "word/document.xml");
    assert!(xml.find("<w:lang ").unwrap() < xml.find("<w:eastAsianLayout ").unwrap());
    assert_eq!(tags(&xml, "w:eastAsianLayout").collect::<Vec<_>>(), [r#"w:eastAsianLayout w:vert="1"/"#]);
    let xml = part(&saved, "word/styles.xml");
    assert!(tags(&xml, "w:eastAsianLayout").any(|tag| tag == r#"w:eastAsianLayout w:id="31" w:vert="1"/"#));
}

#[test]
fn invalid_layout_values_disappear_and_explicit_off_survives() {
    let mixed = run(r#"<w:eastAsianLayout w:id="99999999999" w:combine="yes" w:combineBrackets="wavy" w:vert="off"/>"#, "甲");
    let invalid = run(r#"<w:eastAsianLayout w:combineBrackets="wavy"/>"#, "乙");
    let doc = fixture(&format!("<w:p>{mixed}{invalid}</w:p>"), None, &[]);
    let runs = &doc.body[0].as_para().unwrap().runs;
    assert_eq!(runs[0].props.east_asian_layout, Some(EastAsianLayout { vertical_form: (Some(false), None).into(), ..Default::default() }));
    assert!(runs[1].props.east_asian_layout.is_none());
    let xml = part(&skaf_docs_docx::write(&doc).unwrap(), "word/document.xml");
    assert_eq!(tags(&xml, "w:eastAsianLayout").collect::<Vec<_>>(), [r#"w:eastAsianLayout w:vert="0"/"#]);
}
