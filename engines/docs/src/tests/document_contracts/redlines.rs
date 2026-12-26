use super::*;
use skaf_docs_archive::{Archive, Compression, Limits, Writer};
use skaf_docs_model::RevisionKind;

pub(super) fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut file = Writer::new();
    for &(part, content) in parts {
        file.add(part, content.as_bytes(), Compression::Stored).unwrap();
    }
    file.finish().unwrap()
}

pub(super) fn extract(data: &[u8], part: &str) -> String {
    let limits = Limits::new(1024, 64 << 20);
    let mut zip = Archive::open(data, limits).unwrap();
    String::from_utf8(zip.read(part, 8 << 20).unwrap().unwrap()).unwrap()
}

#[test]
fn field_separator_and_end_surround_deleted_result_after_docx_save() {
    let mut body = String::new();
    for (formula, fragment, remainder, inserted) in [("=SUM(LEFT)", "$", "21.00", "$27.00"), ("=3*3", "9", "", "nine")] {
        let edit = |id, op: &str, tag: &str, value: &str| {
            if value.is_empty() {
                String::new()
            } else {
                format!(r#"<w:{op} w:author="Reviewer" w:id="{id}" w:date="2025-01-04T11:00:00Z"><w:r><w:{tag}>{value}</w:{tag}></w:r></w:{op}>"#)
            }
        };
        let inside = edit(10, "del", "delText", fragment);
        let after = edit(11, "del", "delText", remainder);
        let replacement = edit(12, "ins", "t", inserted);
        body.push_str(&format!(
            r#"<w:p>
          <w:r><w:fldChar w:fldCharType="begin"/></w:r>
          <w:r><w:instrText>{formula}</w:instrText></w:r>
          <w:r><w:fldChar w:fldCharType="separate"/></w:r>
          {inside}<w:r><w:fldChar w:fldCharType="end"/></w:r>
          {after}{replacement}</w:p>"#
        ));
    }
    let root = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Target="word/document.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Id="rId1"/>
        </Relationships>"#;
    let main = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#);
    let bytes = package(&[("_rels/.rels", root), ("word/document.xml", &main)]);
    let d = skaf_docs_docx::read(&bytes).unwrap();
    let kinds = d.revisions.iter().map(|r| r.kind).collect::<Vec<_>>();
    assert_eq!(kinds, [RevisionKind::Delete, RevisionKind::Insert]);
    let visible = |doc: &Document| doc.body.iter().filter_map(|b| b.as_para()).map(|p| p.text.replace('\u{fffc}', "")).collect::<Vec<_>>();
    assert_eq!(visible(&d)[0], "$21.00$27.00");
    let saved = extract(&skaf_docs_docx::write(&d).unwrap(), "word/document.xml");
    let result = saved.split_once("fldCharType=\"separate\"").unwrap().1.split_once("fldCharType=\"end\"").unwrap().0;
    assert!(result.contains("<w:del ") && result.contains("delText") && result.contains('$'));
    for (operation, lines) in [("review.acceptAll", ["$27.00", "nine"]), ("review.rejectAll", ["$21.00", "9"])] {
        let mut e = Session::new(d.clone());
        action(&mut e, operation);
        assert_eq!(visible(&e.doc), lines);
        assert!(e.doc.revisions.is_empty());
    }
}

pub(super) fn odt(body: &str) -> Vec<u8> {
    let xml = format!(
        r#"<office:document-content
        xmlns:dc="http://purl.org/dc/elements/1.1/"
        xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
        xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
        xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
        xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
        xmlns:xlink="http://www.w3.org/1999/xlink"
        xmlns:form="urn:oasis:names:tc:opendocument:xmlns:form:1.0">
        <office:body><office:text>{body}</office:text></office:body></office:document-content>"#
    );
    package(&[("mimetype", "application/vnd.oasis.opendocument.text"), ("content.xml", &xml)])
}

#[test]
fn deleted_paragraphs_and_nested_edits_survive_odt_conversion() {
    let removal = r#"<text:change text:change-id="del"/>"#;
    let added = |value: &str| format!(r#"<text:change-start text:change-id="new"/>{value}<text:change-end text:change-id="new"/>"#);
    let samples = [
        (format!("<text:p>{}</text:p>", added("temporary")), format!("Retain {removal}content."), "Retain content.", Some("Retain content.")),
        (
            "<text:p>end</text:p><text:p>start<text:s/></text:p>".into(),
            format!("Left {removal}middle {}.</text:p><text:p>Final", added("new")),
            "Left end\nstart middle .\nFinal",
            Some("Left middle new.\nFinal"),
        ),
        ("<text:p/><text:p/>".into(), format!("Left {} right", added(&format!("X{removal}Y"))), "Left \n right", None),
    ];
    for (removed, current, rejected, accepted) in samples {
        let mut ledger = String::new();
        for (key, kind, content) in [("new", "insertion", ""), ("del", "deletion", removed.as_str())] {
            ledger.push_str(&format!(
                r#"<text:changed-region text:id="{key}"><text:{kind}><office:change-info>
                <dc:creator>{key}</dc:creator><dc:date>2025-05-04T10:00:00</dc:date>
                </office:change-info>{content}</text:{kind}></text:changed-region>"#
            ));
        }
        let bytes = odt(&format!("<text:tracked-changes>{ledger}</text:tracked-changes><text:p>{current}</text:p>"));
        let original = crate::io::open_bytes("draft.odt", &bytes).unwrap();
        let saved = skaf_docs_formats::odt::export(&original).unwrap();
        for doc in [original, crate::io::open_bytes("back.odt", &saved).unwrap()] {
            for (command, expected) in [("review.rejectAll", Some(rejected)), ("review.acceptAll", accepted)] {
                let Some(expected) = expected else { continue };
                let mut e = Session::new(doc.clone());
                action(&mut e, command);
                assert_eq!(text(&e), expected);
                assert!(action(&mut e, "review.changes").as_array().unwrap().is_empty());
            }
        }
    }
}
