use super::border_lines::{fixture, part};
use skaf_docs_model::{Document, Rgb};

#[test]
fn cell_start_and_end_keep_their_width_color_and_direction() {
    for (rtl, direction) in [(false, ""), (true, "<w:bidiVisual/>")] {
        let body = format!(
            r#"<w:tbl><w:tblPr>{direction}</w:tblPr><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
            <w:tr><w:tc><w:tcPr><w:tcBorders>
            <w:start w:val="single" w:sz="4" w:color="123456"/>
            <w:end w:val="double" w:sz="16" w:color="789ABC"/>
            </w:tcBorders></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#
        );
        let original = fixture(&body, None, &[]);
        let bytes = skaf_docs_docx::write(&original).unwrap();
        let xml = part(&bytes, "word/document.xml");
        assert!(xml.contains(r#"<w:left w:val="single" w:sz="4" w:space="0" w:color="123456"/>"#));
        assert!(xml.contains(r#"<w:right w:val="double" w:sz="16" w:space="0" w:color="789ABC"/>"#));
        let edges = |doc: &Document| {
            let table = doc.body[0].as_table().unwrap();
            assert_eq!(table.props.bidi_visual, rtl);
            table.rows[0].cells[0].props.borders.unwrap()
        };
        let before = edges(&original);
        assert_eq!(before.outer[3].unwrap().color, Some(Rgb(0x12, 0x34, 0x56)));
        assert_eq!(before.outer[1].unwrap().metrics.width, 2.);
        assert_eq!(edges(&skaf_docs_docx::read(&bytes).unwrap()), before);
    }
}

#[test]
fn table_indentation_and_percentage_row_gaps_keep_their_units() {
    let sample = [
        (r#"w:w="732" w:type="dxa""#, Some(36.6)),
        (r#"w:w="1234" w:type="nil""#, Some(0.0)),
        (r#"w:w="5678" w:type="pct""#, None),
        (r#"w:w="9012" w:type="auto""#, None),
        (r#"w:w="732""#, Some(36.6)),
    ];
    for (attrs, expected) in sample {
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblInd {attrs}/></w:tblPr>
            <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
            <w:tr><w:trPr><w:gridBefore w:val="1"/><w:gridAfter w:val="1"/>
            <w:wBefore w:w="1250" w:type="pct"/><w:wAfter w:w="1639" w:type="pct"/></w:trPr>
            <w:tc><w:p/></w:tc></w:tr></w:tbl>"#
        );
        let source = fixture(&body, None, &[]);
        let output = skaf_docs_docx::write(&source).unwrap();
        let xml = part(&output, "word/document.xml");
        assert!(xml.contains(&format!(r#"<w:tblInd {attrs}/>"#)));
        assert!(xml.contains(r#"<w:wBefore w:w="1250" w:type="pct"/>"#));
        assert!(xml.contains(r#"<w:wAfter w:w="1639" w:type="pct"/>"#));
        for doc in [source, skaf_docs_docx::read(&output).unwrap()] {
            let table = doc.body[0].as_table().unwrap();
            assert_eq!(table.props.indent, expected);
            let row = &table.rows[0].props;
            assert_eq!((row.grid_before, row.grid_after), (1, 1));
            assert!((row.w_before_pct.unwrap() - 25.0).abs() < f32::EPSILON);
            assert!((row.w_after_pct.unwrap() - 32.78).abs() < 1e-4);
        }
    }
}
