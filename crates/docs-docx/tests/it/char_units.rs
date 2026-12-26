use super::border_lines::{fixture, paragraph, part, tags};

#[test]
fn indents_preserve_character_and_point_units_including_cancellation() {
    let inputs = [
        r#"w:firstLine="420" w:firstLineChars="200""#,
        r#"w:left="315" w:right="105" w:leftChars="150" w:rightChars="50" w:hanging="210" w:hangingChars="100""#,
        r#"w:firstLine="240" w:firstLineChars="0""#,
        r#"w:firstLineChars="99999999" w:leftChars="bad""#,
    ];
    let body: String = inputs.iter().map(|attrs| paragraph(&format!("<w:ind {attrs}/>"), "段落")).collect();
    let doc = fixture(&body, None, &[]);
    let saved = skaf_docs_docx::write(&doc).unwrap();
    let again = skaf_docs_docx::read(&saved).unwrap();
    let before: Vec<_> = doc.body.iter().map(|b| &b.as_para().unwrap().props).collect();
    assert_eq!((before[0].indent_first_chars, before[0].indent_first), (Some(2.0), Some(21.0)));
    assert_eq!([before[1].indent_left_chars, before[1].indent_right_chars, before[1].indent_first_chars], [Some(1.5), Some(0.5), Some(-1.0)]);
    assert_eq!((before[2].indent_first_chars, before[2].indent_first), (Some(0.0), Some(12.0)));
    assert_eq!((before[3].indent_first_chars, before[3].indent_left_chars), (Some(1584.0), None));
    for (block, expected) in again.body.iter().zip(before.iter().take(3)) {
        assert_eq!(&block.as_para().unwrap().props, *expected);
    }
    let xml = part(&saved, "word/document.xml");
    let ind: Vec<_> = tags(&xml, "w:ind").collect();
    for (i, attrs) in [
        (0, &["firstLineChars=\"200\""][..]),
        (1, &["leftChars=\"150\"", "rightChars=\"50\"", "hangingChars=\"100\""][..]),
        (2, &["firstLineChars=\"0\""][..]),
    ] {
        for attr in attrs {
            assert!(ind[i].contains(attr), "{attr}, {xml}");
        }
    }
}

#[test]
fn automatic_spacing_resolves_at_fourteen_points_and_keeps_explicit_off() {
    let rows = [
        (r#"w:before="100" w:beforeAutospacing="1" w:after="100" w:afterAutospacing="1""#, (Some(true), Some(true))),
        (r#"w:before="0" w:beforeAutospacing="0" w:after="100" w:afterAutospacing="true""#, (Some(false), Some(true))),
        (r#"w:after="100""#, (None, None)),
    ];
    let body: String = rows.iter().map(|(attrs, _)| paragraph(&format!("<w:spacing {attrs}/>"), "Spacing sample")).collect();
    let doc = fixture(&body, None, &[]);
    let written = skaf_docs_docx::write(&doc).unwrap();
    let again = skaf_docs_docx::read(&written).unwrap();
    for ((src, dst), (_, wanted)) in doc.body.iter().zip(&again.body).zip(rows) {
        let p = &src.as_para().unwrap().props;
        assert_eq!((p.space_before_auto, p.space_after_auto), wanted);
        assert_eq!(&dst.as_para().unwrap().props, p);
    }
    let first = &doc.body[0].as_para().unwrap().props;
    assert_eq!(first.space_before, Some(5.0));
    let resolved = doc.styles.resolve_para(first);
    assert_eq!((resolved.space_before, resolved.space_after, resolved.before_auto), (14.0, 14.0, true));
    assert_eq!(doc.styles.resolve_para(&doc.body[2].as_para().unwrap().props).space_after, 5.0);
    let xml = part(&written, "word/document.xml");
    for attr in [r#"w:beforeAutospacing="0""#, r#"w:beforeAutospacing="1""#, r#"w:afterAutospacing="1""#] {
        assert!(xml.contains(attr));
    }
}

#[test]
fn right_indent_adjustment_survives_two_saves_in_paragraph_schema_order() {
    let body: String = [
        r#"<w:adjustRightInd w:val="0"/><w:snapToGrid w:val="0"/><w:spacing w:after="140"/><w:ind w:right="140"/>"#,
        r#"<w:adjustRightInd w:val="1"/>"#,
        "",
    ]
    .into_iter()
    .map(|props| paragraph(props, "Grid"))
    .collect();
    let mut doc = fixture(&body, None, &[]);
    for generation in 0..=2 {
        assert_eq!(doc.body.iter().map(|b| b.as_para().unwrap().props.adjust_right_indent).collect::<Vec<_>>(), [Some(false), Some(true), None]);
        if generation == 2 {
            break;
        }
        let written = skaf_docs_docx::write(&doc).unwrap();
        let xml = part(&written, "word/document.xml");
        let direct: Vec<_> = tags(&xml, "w:adjustRightInd").collect();
        assert_eq!(direct, [r#"w:adjustRightInd w:val="0"/"#, "w:adjustRightInd/"]);
        for (i, props) in xml.split("<w:pPr>").skip(1).filter_map(|s| s.split_once("</w:pPr>").map(|(p, _)| p)).enumerate() {
            let order: Vec<_> = ["<w:adjustRightInd", "<w:snapToGrid", "<w:spacing", "<w:ind"].iter().filter_map(|name| props.find(name)).collect();
            if i == 0 {
                assert_eq!(order.len(), 4);
            }
            assert!(order.windows(2).all(|w| w[0] < w[1]), "{props}");
        }
        doc = skaf_docs_docx::read(&written).unwrap();
    }
}
