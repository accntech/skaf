use skaf_docs_model::{CharProps, Document, InlineObject, para::Float};
use std::sync::Arc;

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const OFFICE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const DOCUMENT: &str = "word/document.xml";
const CREATION_ID: &str = "{5753B6C6-F06D-4BAB-8C6D-3C3341D55E70}";

fn package(body: &str) -> Vec<u8> {
    skaf_docs_opc::zip_entries(&[
        (DOCUMENT.into(), format!(r#"<w:document xmlns:w="{WORD}"><w:body>{body}</w:body></w:document>"#).into_bytes()),
        ("_rels/.rels".into(), format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="main" Type="{OFFICE_REL}/officeDocument" Target="{DOCUMENT}"/></Relationships>"#).into_bytes()),
    ]).unwrap()
}

fn xml(source: &[u8]) -> String {
    let mut archive = skaf_docs_archive::Archive::open(source, skaf_docs_archive::Limits::new(10_000, 64 << 20)).unwrap();
    String::from_utf8(archive.read(DOCUMENT, 16 << 20).unwrap().unwrap()).unwrap()
}

#[test]
fn smart_tag_properties_and_run_boundaries_survive_an_edit() {
    let source = package(
        r#"<w:p><w:smartTag w:uri="urn:test" w:element="quantity"><w:smartTagPr><w:attr w:name="value" w:val="42 &amp; up"/></w:smartTagPr><w:r><w:t>42</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> kg</w:t></w:r></w:smartTag></w:p>"#,
    );
    let mut document = skaf_docs_docx::read(&source).unwrap();
    let p = document.body[0].as_para().unwrap();
    assert_eq!(p.text, "42 kg");
    let properties = &p.runs[0].props.smart_tags.as_ref().unwrap()[0].properties;
    assert_eq!(properties[0].value, "42 & up");
    assert_eq!(p.runs[1].props.italic, Some(true));
    document.body.extend(Document::from_text("Edited").body);
    let exported = skaf_docs_docx::write(&document).unwrap();
    let written_xml = xml(&exported);
    assert_eq!(written_xml.matches("<w:smartTag ").count(), 1);
    assert!(written_xml.contains(r#"w:val="42 &amp; up""#));
    let reopened = skaf_docs_docx::read(&exported).unwrap();
    assert_eq!(reopened.body[0].as_para(), document.body[0].as_para());
    assert_eq!(reopened.body[1].as_para().unwrap().text, "Edited");
}

#[test]
fn nested_shapes_keep_creation_ids_and_decorative_metadata() {
    let shape = InlineObject::Shape {
        kind: skaf_docs_model::para::ShapeKind::Rectangle,
        w: 20.,
        h: 12.,
        fill: None,
        stroke: None,
        stroke_width: 0.,
        float: Float {
            creation_id: Some(Arc::new(CREATION_ID.into())),
            alt: skaf_docs_model::para::AltText { decorative: true, ..Default::default() },
            ..Default::default()
        },
        story: None,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    };
    let group = InlineObject::Group {
        w: 20.,
        h: 12.,
        float: Float { wrap: skaf_docs_model::para::Wrap::Square, avoid_overlap: true, ..Default::default() },
        ch_w: 20.,
        ch_h: 12.,
        children: vec![skaf_docs_model::para::GroupChild { x: 0., y: 0., obj: shape }],
        canvas: None,
    };
    let mut p = skaf_docs_model::Paragraph::new();
    p.push_object(group, &CharProps::default());
    let mut document = Document::new();
    document.body = vec![skaf_docs_model::para_block(p)];
    let exported = skaf_docs_docx::write(&document).unwrap();
    let written_xml = xml(&exported);
    assert_eq!(written_xml.matches(CREATION_ID).count(), 1);
    assert!(written_xml.contains(r#"allowOverlap="0""#));
    let reopened = skaf_docs_docx::read(&exported).unwrap();
    let InlineObject::Group { children, float, .. } = &reopened.body[0].as_para().unwrap().objects[0] else {
        panic!("expected an editable group");
    };
    assert!(float.avoid_overlap);
    let (_, _, float) = children[0].obj.frame().unwrap();
    assert!(float.alt.decorative);
    assert_eq!(float.creation_id.as_deref().map(String::as_str), Some(CREATION_ID));
}

#[test]
fn table_spacing_can_be_overridden_by_an_aligned_row() {
    let source = package(
        r#"<w:tbl><w:tblPr><w:tblCellSpacing w:w="15" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="1440"/></w:tblGrid><w:tr><w:trPr><w:tblCellSpacing w:w="0" w:type="dxa"/><w:jc w:val="center"/></w:trPr><w:tc><w:p><w:r><w:t>Contents</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let model = skaf_docs_docx::read(&source).unwrap();
    let skaf_docs_model::Block::Grid(table) = &*model.body[0] else { panic!("table expected") };
    assert_eq!(table.props.cell_spacing, Some(0.75));
    assert_eq!(table.rows[0].props.cell_spacing, Some(0.));
    assert_eq!(table.rows[0].props.align, Some(skaf_docs_model::props::Align::Center));
    let saved = skaf_docs_docx::write(&model).unwrap();
    let reopened = skaf_docs_docx::read(&saved).unwrap();
    assert_eq!(model.body, reopened.body);
}

#[test]
fn safe_links_preserve_an_explicit_target_frame() {
    let source = package(
        r#"<w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t>Anchor</w:t></w:r><w:bookmarkEnd w:id="0"/><w:hyperlink w:anchor="mark" w:tgtFrame="_blank"><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p>"#,
    );
    let model = skaf_docs_docx::read(&source).unwrap();
    let saved = skaf_docs_docx::write(&model).unwrap();
    assert!(xml(&saved).contains(r#"w:tgtFrame="_blank""#));
    assert_eq!(model.body, skaf_docs_docx::read(&saved).unwrap().body);
}

#[test]
fn unrecognized_or_oversized_smart_tags_do_not_open_as_partial_documents() {
    let unsupported = [
        r#"<w:smartTag w:element="quantity"><w:smartTagPr><w:other/></w:smartTagPr><w:r><w:t>42</w:t></w:r></w:smartTag>"#.to_owned(),
        format!(r#"<w:smartTag w:element="{}"><w:r><w:t>42</w:t></w:r></w:smartTag>"#, "a".repeat(513)),
    ];
    for markup in unsupported {
        assert!(skaf_docs_docx::read(&package(&format!("<w:p>{markup}</w:p>"))).is_err());
    }
}
