use super::border_lines::{fixture, part, run, tags};

fn saved(body: &str) -> (skaf_docs_model::Document, Vec<u8>, String) {
    let doc = fixture(body, None, &[]);
    let bytes = skaf_docs_docx::write(&doc).unwrap();
    let xml = part(&bytes, "word/document.xml");
    (doc, bytes, xml)
}

fn boundary(kind: &str, content: &str) -> String {
    if content.is_empty() {
        format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#)
    } else {
        format!(r#"<w:r><w:fldChar w:fldCharType="{kind}">{content}</w:fldChar></w:r>"#)
    }
}

fn field(instruction: &str, name: &str, form: &str, result: Option<&str>) -> String {
    let props = (!form.is_empty()).then(|| format!(r#"<w:ffData><w:name w:val="{name}"/><w:enabled/><w:calcOnExit w:val="0"/>{form}</w:ffData>"#));
    let mut field = boundary("begin", props.as_deref().unwrap_or_default());
    field.push_str(&format!(r#"<w:r><w:instrText xml:space="preserve"> {instruction} </w:instrText></w:r>"#));
    if let Some(text) = result {
        field.push_str(&boundary("separate", ""));
        field.push_str(&run("", text));
    }
    field.push_str(&boundary("end", ""));
    field
}

#[test]
fn legacy_form_properties_remain_with_their_own_field() {
    let cases = [
        ("FORMCHECKBOX", "Accept", r#"<w:checkBox><w:sizeAuto/><w:default w:val="1"/></w:checkBox>"#, None),
        ("FORMCHECKBOX", "Decline", r#"<w:checkBox><w:sizeAuto/><w:default w:val="0"/></w:checkBox>"#, None),
        ("FORMTEXT", "Organization", r#"<w:textInput><w:maxLength w:val="40"/></w:textInput>"#, Some("Sample Ltd")),
    ];
    let contents: String = cases.iter().map(|&(code, name, spec, result)| field(code, name, spec, result)).collect();
    let (_, _, xml) = saved(&format!("<w:p>{contents}</w:p>"));
    let definitions: Vec<_> = xml.split(r#"w:fldCharType="begin"><w:ffData>"#).skip(1).collect();
    assert_eq!(definitions.len(), cases.len());
    for (xml, (code, name, _, result)) in definitions.into_iter().zip(cases) {
        let (props, remainder) = xml.split_once("</w:ffData></w:fldChar>").unwrap();
        assert!(props.contains(&format!(r#"<w:name w:val="{name}"/>"#)));
        match name {
            "Accept" => assert!(props.contains(r#"<w:checkBox><w:sizeAuto/><w:default w:val="1"/></w:checkBox>"#)),
            "Decline" => assert!(props.contains(r#"<w:default w:val="0"/>"#)),
            _ => assert!(props.contains(r#"<w:maxLength w:val="40"/>"#)),
        }
        let instruction = remainder.find(code).unwrap();
        if let Some(result) = result {
            assert!(instruction < remainder.find(result).unwrap());
        }
    }
    let (_, _, xml) = saved(&format!("<w:p>{}</w:p>", field("PAGE", "", "", Some("1"))));
    assert_eq!(tags(&xml, "w:ffData").count(), 0);
    assert!(xml.contains("PAGE"));
}

#[test]
fn row_grid_skips_keep_their_counts_spans_and_twip_widths() {
    let grid: String = [360, 3900, 4400].into_iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
    let cell = |width, span, label| {
        let merge = if span == 2 { r#"<w:gridSpan w:val="2"/>"# } else { "" };
        format!(r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{merge}</w:tcPr><w:p>{}</w:p></w:tc>"#, run("", label))
    };
    let early = r#"<w:gridBefore w:val="1"/><w:wBefore w:w="360" w:type="dxa"/>"#;
    let late = r#"<w:gridAfter w:val="2"/><w:wAfter w:w="8300" w:type="dxa"/>"#;
    let body = format!(
        "<w:tbl><w:tblGrid>{grid}</w:tblGrid><w:tr>{}{}{}</w:tr><w:tr><w:trPr>{early}</w:trPr>{}</w:tr><w:tr><w:trPr>{late}</w:trPr>{}</w:tr></w:tbl><w:p/>",
        cell(360, 1, "Left"),
        cell(3900, 1, "Center"),
        cell(4400, 1, "Right"),
        cell(8300, 2, "Wide"),
        cell(360, 1, "Short")
    );
    let (doc, bytes, xml) = saved(&body);
    let reopened = skaf_docs_docx::read(&bytes).unwrap();
    for current in [&doc, &reopened] {
        let rows = &current.body[0].as_table().unwrap().rows;
        assert_eq!(rows[0].props, Default::default());
        for (row, expected) in rows.iter().skip(1).zip([(1, Some(18.0), 0, None), (0, None, 2, Some(415.0))]) {
            let p = &row.props;
            assert_eq!((p.grid_before, p.w_before, p.grid_after, p.w_after), expected);
        }
    }
    assert_eq!(tags(&xml, "w:gridBefore").count(), 1);
    assert!(xml.contains(early) && xml.contains(late));
}

#[test]
fn a_bookmark_opened_during_a_legacy_form_instruction_surrounds_the_checkbox() {
    use skaf_docs_model::InlineObject;
    let definition = r#"<w:ffData><w:name w:val="Agree"/><w:enabled/><w:checkBox><w:sizeAuto/><w:default w:val="1"/></w:checkBox></w:ffData>"#;
    let body = format!(
        r#"<w:p>{}<w:bookmarkStart w:id="0" w:name="Agree"/>
        <w:r><w:instrText xml:space="preserve"> FORMCHECKBOX </w:instrText></w:r>{}{}
        <w:bookmarkEnd w:id="0"/></w:p>"#,
        boundary("begin", definition),
        boundary("separate", ""),
        boundary("end", ""),
    );
    let (source, bytes, xml) = saved(&body);
    for doc in [source, skaf_docs_docx::read(&bytes).unwrap()] {
        let objects = &doc.body[0].as_para().unwrap().objects;
        let [InlineObject::BookmarkStart { name: start }, checkbox, InlineObject::BookmarkEnd { name: end }] = objects.as_slice() else {
            panic!("expected a checkbox between the bookmark markers");
        };
        assert_eq!((start.as_str(), end.as_str()), ("Agree", "Agree"));
        assert!(checkbox.legacy_form().and_then(|form| form.checkbox()).is_some_and(|toggle| toggle.checked));
    }
    assert!(xml.find("<w:bookmarkStart").unwrap() < xml.find("<w:ffData").unwrap());
    assert!(xml.find("</w:ffData>").unwrap() < xml.find("<w:bookmarkEnd").unwrap());
}
