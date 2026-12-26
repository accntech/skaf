//! Direction and language are independent at the run, paragraph, table and section levels.
use super::border_lines::{fixture, part, run, tags};
use skaf_docs_docx::{read, write};
use skaf_docs_model::{Align, CharProps, Document, Paragraph, para_block};

const SAMPLE: &str = "نسخه‌ی آزمایشی ۳٫۷ (Skaf) — پایان";

fn example() -> Document {
    let format = CharProps {
        lang_bidi: Some("fa-IR".into()),
        font_cs: Some("Vazirmatn".into()),
        rtl: Some(true),
        size_cs: Some(15.5),
        bold_cs: Some(true),
        italic_cs: Some(false),
        ..Default::default()
    };
    let mut paragraph = Paragraph::with_text(SAMPLE, format);
    paragraph.props.align = Some(Align::Justify);
    paragraph.props.bidi = Some(true);
    let second = Paragraph::with_text("Amount به ریال", CharProps { cs: Some(true), ..Default::default() });
    let mut doc = Document::new();
    doc.body = vec![para_block(paragraph), para_block(second)];
    doc
}

#[test]
fn paragraph_and_run_direction_remain_distinct() {
    let mut doc = example();
    let first = doc.body[0].as_para().unwrap().runs[0].props.clone();
    for _ in 0..3 {
        doc = read(&write(&doc).unwrap()).unwrap();
        let rtl = doc.body[0].as_para().unwrap();
        assert_eq!(rtl.text, SAMPLE);
        assert_eq!((rtl.props.align, rtl.props.bidi), (Some(Align::Justify), Some(true)));
        assert!(rtl.runs.iter().all(|r| r.props == first));
        let both = doc.body[1].as_para().unwrap();
        assert_eq!((both.text.as_str(), both.props.bidi), ("Amount به ریال", None));
        assert!(both.runs.iter().all(|r| r.props.cs == Some(true)));
    }
}

#[test]
fn dual_script_properties_follow_the_word_sequence() {
    let mut doc = example();
    let para = doc.body[0].as_para().unwrap();
    let style = CharProps { font: Some("Georgia".to_owned()), size: Some(13.), bold: Some(true), italic: Some(true), ..para.runs[0].props.clone() };
    let mut p = Paragraph::new();
    p.props.bidi = Some(true);
    p.push_text(SAMPLE, &style);
    doc.body = vec![para_block(p)];
    let xml = part(&write(&doc).unwrap(), "word/document.xml");
    let mut rest = xml.as_str();
    for token in [
        "<w:bidi/>",
        "<w:rFonts ",
        "w:cs=\"Vazirmatn\"",
        "<w:b/>",
        "<w:bCs/>",
        "<w:i/>",
        "<w:iCs w:val=\"0\"/>",
        "<w:sz w:val=\"26\"/>",
        "<w:szCs w:val=\"31\"/>",
        "<w:rtl/>",
        "<w:lang w:bidi=\"fa-IR\"",
    ] {
        rest = rest.split_once(token).unwrap_or_else(|| panic!("Missing or misplaced {token} in {xml}")).1;
    }
}

#[test]
fn directional_paragraph_with_logical_indent_and_a_latin_tail() {
    let font = r#"<w:rFonts w:ascii="Serif" w:hAnsi="Serif" w:cs="Naskh"/><w:sz w:val="22"/><w:szCs w:val="33"/><w:b/><w:bCs/><w:rtl/><w:lang w:val="en-GB" w:bidi="ar-SA"/>"#;
    let input = format!(
        r#"<w:p><w:pPr><w:bidi/><w:ind w:left="480"/><w:jc w:val="left"/></w:pPr>{}{}{}</w:p><w:p><w:pPr><w:bidi w:val="0"/></w:pPr>{}</w:p>"#,
        run(font, "مرحبا"),
        run("<w:rtl/>", " "),
        run("", "ABC"),
        run("<w:cs/><w:iCs/>", "Q")
    );
    let doc = fixture(&input, None, &[]);
    let p = doc.body[0].as_para().unwrap();
    assert_eq!(p.text, "مرحبا ABC");
    assert_eq!((p.props.bidi, p.props.indent_left, p.props.align), (Some(true), Some(24.), Some(Align::Left)));
    let direct = &p.runs[0].props;
    assert_eq!((direct.font.as_deref(), direct.font_cs.as_deref()), (Some("Serif"), Some("Naskh")));
    assert_eq!((direct.size, direct.size_cs), (Some(11.), Some(16.5)));
    assert_eq!((direct.rtl, direct.bold_cs, direct.bold), (Some(true), Some(true), Some(true)));
    assert_eq!((direct.lang_bidi.as_deref(), direct.lang.as_deref()), (Some("ar-SA"), Some("en-GB")));
    let resolved = doc.styles.resolve_char(None, direct);
    assert!(['م', 'A'].into_iter().all(|c| resolved.uses_complex(c)));
    let face = resolved.complex();
    assert_eq!((face.font.as_str(), face.size, face.bold), ("Naskh", 16.5, true));
    let second = doc.body[1].as_para().unwrap();
    let format = &second.runs[0].props;
    assert_eq!((second.props.bidi, format.italic, format.cs, format.italic_cs), (Some(false), None, Some(true), Some(true)));
}

#[test]
fn invalid_script_records_do_not_expand_the_model() {
    let oversized = "ش".repeat(12000);
    for size in ["-200", "99999999", "NaN"] {
        let props = format!(r#"<w:rFonts w:cs="{oversized}"/><w:rtl w:val="invalid"/><w:lang w:bidi="{oversized}"/><w:szCs w:val="{size}"/>"#);
        let doc = fixture(&format!("<w:p><w:pPr><w:bidi w:val=\"invalid\"/></w:pPr>{}</w:p>", run(&props, "safe")), None, &[]);
        let p = doc.body[0].as_para().unwrap();
        let fmt = &p.runs[0].props;
        assert_eq!((fmt.font_cs.as_ref(), fmt.lang_bidi.as_ref()), (None, None));
        assert!(fmt.size_cs.is_none_or(|v| (1.0..=1638.).contains(&v)));
        assert_eq!(p.text, "safe");
    }
}

#[test]
fn mixed_table_directions_share_a_right_to_left_section() {
    let mut body = String::new();
    for enabled in ["1", "0"] {
        body.push_str(&format!(r#"<w:tbl><w:tblPr><w:bidiVisual w:val="{enabled}"/><w:tblW w:type="auto" w:w="0"/><w:tblInd w:type="dxa" w:w="500"/></w:tblPr><w:tblGrid><w:gridCol w:w="1600"/><w:gridCol w:w="1600"/></w:tblGrid><w:tr><w:tc><w:p>{}</w:p></w:tc><w:tc><w:p>{}</w:p></w:tc></w:tr></w:tbl>"#,run("","یک"),run("","دو")));
    }
    body.push_str(r#"<w:p/><w:sectPr><w:cols w:num="2" w:space="480"/><w:bidi/></w:sectPr>"#);
    let mut doc = fixture(&body, None, &[]);
    for _ in 0..3 {
        let grid: Vec<_> = doc.body.iter().filter_map(|b| b.as_table()).map(|t| (t.props.bidi_visual, t.props.indent)).collect();
        assert_eq!(grid, [(true, Some(25.)), (false, Some(25.))]);
        assert!(doc.last_section.rtl);
        assert_eq!(doc.last_section.columns.count, 2);
        let bytes = write(&doc).unwrap();
        let xml = part(&bytes, "word/document.xml");
        assert_eq!(tags(&xml, "w:bidiVisual").count(), 1);
        let idx = |tag: &str| xml.find(tag).unwrap();
        assert!(idx("<w:bidiVisual/>") < idx("<w:tblW") && idx("<w:tblW") < idx("<w:tblInd"));
        doc = read(&bytes).unwrap();
    }
}
