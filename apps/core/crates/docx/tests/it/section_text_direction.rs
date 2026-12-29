use super::border_lines::{fixture, paragraph, part, tags};
use document::props::{ParaProps, ParagraphTextDirection, TextDirection};

#[test]
fn vertical_section_directions_survive_and_follow_schema_order() {
    let section = |value| format!(r#"<w:sectPr><w:titlePg/><w:textDirection w:val="{value}"/><w:bidi/></w:sectPr>"#);
    let doc = fixture(
        &format!(
            "{}{}{}{}",
            paragraph(&section("tbRl"), "縦組み"),
            paragraph(&section("btLr"), "Ascending"),
            paragraph("", "Unknown direction"),
            section("sideways")
        ),
        None,
        &[],
    );
    let saved = docx::write(&doc).unwrap();
    let xml = part(&saved, "word/document.xml");
    assert_eq!(tags(&xml, "w:textDirection").collect::<Vec<_>>(), [r#"w:textDirection w:val="tbRl"/"#, r#"w:textDirection w:val="btLr"/"#]);
    assert!(xml.contains(r#"<w:titlePg/><w:textDirection w:val="tbRl"/><w:bidi/>"#));
    for current in [&doc, &docx::read(&saved).unwrap()] {
        assert_eq!(
            current.sections().iter().map(|(_, s)| s.text_direction).collect::<Vec<_>>(),
            [TextDirection::Down, TextDirection::Up, TextDirection::Horizontal]
        );
    }
}

#[test]
fn vertical_left_to_right_cells_and_sections_keep_their_direction() {
    let cell = r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="1800"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:textDirection w:val="lrV"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#;
    let section = r#"<w:sectPr><w:textDirection w:val="tbLrV"/></w:sectPr>"#;
    let input = fixture(&format!("{cell}<w:p/>{section}"), None, &[]);
    let saved = docx::write(&input).unwrap();
    let xml = part(&saved, "word/document.xml");
    assert_eq!(tags(&xml, "w:textDirection").collect::<Vec<_>>(), [r#"w:textDirection w:val="tbLrV"/"#; 2]);
    let reopened = docx::read(&saved).unwrap();
    assert_eq!(reopened.last_section.text_direction, TextDirection::DownLeftToRight);
    let document::Block::Grid(table) = reopened.body[0].as_ref() else { panic!("expected table") };
    assert_eq!(table.rows[0].cells[0].props.text_direction, TextDirection::DownLeftToRight);
}

#[test]
fn horizontal_sections_and_cells_distinguish_explicit_from_implicit() {
    for value in ["", r#"<w:textDirection w:val="lrTb"/>"#] {
        let body = format!(
            r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="1800"/></w:tblGrid><w:tr><w:tc><w:tcPr>{value}</w:tcPr><w:p/></w:tc></w:tr></w:tbl><w:p/><w:sectPr>{value}</w:sectPr>"#
        );
        let xml = part(&docx::write(&fixture(&body, None, &[])).unwrap(), "word/document.xml");
        let directions: Vec<_> = tags(&xml, "w:textDirection").collect();
        assert_eq!(directions.len(), if value.is_empty() { 0 } else { 2 });
        assert!(directions.iter().all(|tag| tag.contains(r#"w:val="lrTb""#)));
    }
}

#[test]
fn paragraph_direction_tokens_survive_json_and_two_docx_saves() {
    let tokens = ["lrTb", "lrTbV", "tb", "tbRl", "tbRlV", "tbLr", "tbLrV", "btLr", "tbV", "rl", "rlV", "lr", "lrV"];
    let mut body: String = tokens.iter().map(|v| paragraph(&format!(r#"<w:textDirection w:val="{v}"/>"#), v)).collect();
    body.push_str(&paragraph("", "Inherited"));
    let mut doc = fixture(&body, None, &[]);
    let first = &doc.body[0].as_para().unwrap().props;
    let json = serde_json::to_value(first).unwrap();
    assert_eq!(json["textDirection"], "lrTb");
    assert_eq!(serde_json::from_value::<ParaProps>(json).unwrap().text_direction, Some(ParagraphTextDirection::LrTb));
    for generation in 0..=2 {
        for (block, value) in doc.body.iter().zip(tokens) {
            assert_eq!(block.as_para().unwrap().props.text_direction, ParagraphTextDirection::from_ooxml(value), "{value}");
        }
        assert!(doc.body[tokens.len()].as_para().unwrap().props.text_direction.is_none());
        if generation == 2 {
            break;
        }
        let saved = docx::write(&doc).unwrap();
        let xml = part(&saved, "word/document.xml");
        let wanted: Vec<_> = tokens.iter().map(|value| format!(r#"w:textDirection w:val="{value}"/"#)).collect();
        assert_eq!(tags(&xml, "w:textDirection").collect::<Vec<_>>(), wanted);
        doc = docx::read(&saved).unwrap();
    }
}

#[test]
fn a_direct_paragraph_direction_coexists_with_the_style_direction() {
    let style =
        r#"<w:style w:type="paragraph" w:styleId="Writing"><w:name w:val="Writing"/><w:pPr><w:textDirection w:val="tbRl"/></w:pPr></w:style>"#;
    let reference = r#"<w:pStyle w:val="Writing"/>"#;
    let direct = format!(r#"{reference}<w:textDirection w:val="lrTb"/>"#);
    let doc = fixture(&format!("{}{}", paragraph(reference, "Styled text"), paragraph(&direct, "Horizontal text")), Some(style), &[]);
    let saved = docx::write(&doc).unwrap();
    let xml = part(&saved, "word/document.xml");
    assert_eq!(xml.matches(reference).count(), 2);
    assert!(xml.contains(&direct));
    assert_eq!(tags(&xml, "w:textDirection").count(), 1);
    let styles = part(&saved, "word/styles.xml");
    assert!(tags(&styles, "w:textDirection").any(|tag| tag.contains(r#"w:val="tbRl""#)));
}
