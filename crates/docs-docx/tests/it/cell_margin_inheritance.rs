use super::border_lines::{fixture, part, tags};

fn table(properties: &str, cell: &str) -> String {
    format!(
        r#"<w:tbl><w:tblPr>{properties}<w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4200"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcMar>{cell}</w:tcMar></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#
    )
}

#[test]
fn cell_margin_override_preserves_unset_sides_and_explicit_zero() {
    let margins = r#"<w:tblCellMar><w:top w:w="60" w:type="dxa"/><w:left w:w="40" w:type="dxa"/><w:bottom w:w="80" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar>"#;
    let doc = fixture(&table(margins, r#"<w:left w:type="dxa" w:w="0"/>"#), None, &[]);
    let output = skaf_docs_docx::write(&doc).unwrap();
    let reopened = skaf_docs_docx::read(&output).unwrap();
    for current in [&doc, &reopened] {
        let cell = &current.body[0].as_table().unwrap().rows[0].cells[0].props;
        assert!(cell.margins.is_none());
        assert_eq!(cell.resolved_margins([6.0, 7.0, 8.0, 9.0]), [6.0, 0.0, 8.0, 9.0]);
    }
    let xml = part(&output, "word/document.xml");
    let cell = xml.split_once("<w:tcMar>").unwrap().1.split_once("</w:tcMar>").unwrap().0;
    assert_eq!(tags(cell, "w:left").count(), 1);
    assert!(cell.contains(r#"w:w="0""#));
    assert!(["w:top", "w:bottom", "w:right"].into_iter().all(|side| tags(cell, side).next().is_none()));
}

#[test]
fn defaults_and_local_overrides_determine_each_table_margin() {
    let normal = r#"<w:style w:type="table" w:styleId="TableNormal" w:default="1"><w:name w:val="Normal Table"/><w:tblPr><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>"#;
    let duplicate = format!(r#"{normal}<w:style w:type="table" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style>"#);
    let boxed = r#"<w:style w:type="table" w:styleId="Boxed"><w:name w:val="Boxed"/><w:tblPr><w:tblCellMar><w:left w:w="144" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>"#;
    let right = r#"<w:right w:w="108" w:type="dxa"/>"#;
    for (styles, props, expected) in [
        (None, "", Some([0.0; 4])),
        (Some("<w:docDefaults/>"), "", Some([0.0; 4])),
        (Some(normal), "", None),
        (Some(duplicate.as_str()), "", Some([0.0; 4])),
        (Some(boxed), r#"<w:tblStyle w:val="Boxed"/>"#, None),
        (None, r#"<w:tblCellMar><w:left w:w="144" w:type="dxa"/></w:tblCellMar>"#, Some([0.0, 7.2, 0.0, 0.0])),
    ] {
        let doc = fixture(&table(props, right), styles, &[]);
        let tbl = doc.body[0].as_table().unwrap();
        assert_eq!(tbl.props.cell_margins, expected);
        if expected == Some([0.0; 4]) {
            assert_eq!(tbl.rows[0].cells[0].props.resolved_margins([0.0; 4]), [0.0, 0.0, 0.0, 5.4]);
        }
    }
    let change = r#"<w:tblPrChange w:id="12" w:author="Reviewer" w:date="2026-11-30T00:00:00Z"><w:tblPr><w:tblW w:w="5000" w:type="dxa"/></w:tblPr></w:tblPrChange>"#;
    let tracked = fixture(&table(change, right), None, &[]);
    assert_eq!(tracked.body[0].as_table().unwrap().props.fmt_change.as_ref().unwrap().edit.previous.cell_margins, Some([0.0; 4]));
    let saved = skaf_docs_docx::write(&fixture(&table("", right), None, &[])).unwrap();
    assert_eq!(tags(&part(&saved, "word/document.xml"), "w:tblCellMar").count(), 1);
    let reopened = skaf_docs_docx::read(&saved).unwrap();
    assert_eq!(reopened.body[0].as_table().unwrap().props.cell_margins, Some([0.0; 4]));
}
