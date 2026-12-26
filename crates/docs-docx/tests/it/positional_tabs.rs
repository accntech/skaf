use super::border_lines::{fixture, part, tags};
use skaf_docs_model::{
    InlineObject,
    para::{PTabAlign, PTabBase},
    props::TabLeader,
};

#[test]
fn positional_tabs_preserve_mode_and_unknown_modes_fall_back_to_plain_tabs() {
    use PTabAlign::*;
    use PTabBase::*;
    let cases = [
        ("margin", "right", "dot", Some((Right, Margin, TabLeader::Dot))),
        ("indent", "center", "none", Some((Center, Indent, TabLeader::None))),
        ("margin", "left", "underscore", Some((Left, Margin, TabLeader::Underscore))),
        ("margin", "decimal", "none", None),
        ("unrecognized", "left", "none", None),
    ];
    let mut body = String::from("<w:p><w:r><w:t>Start</w:t>");
    let mut expected_text = String::from("Start");
    let mut expected_objects = Vec::new();
    for (base, align, leader, wanted) in cases {
        body.push_str(&format!(r#"<w:ptab w:leader="{leader}" w:alignment="{align}" w:relativeTo="{base}"/><w:t>{align}</w:t>"#));
        expected_text.push('\t');
        expected_text.push_str(align);
        if let Some((align, relative_to, leader)) = wanted {
            expected_objects.push(InlineObject::PositionalTab { align, relative_to, leader });
        }
    }
    body.push_str("</w:r></w:p>");
    let doc = fixture(&body, None, &[]);
    let saved = skaf_docs_docx::write(&doc).unwrap();
    let reopened = skaf_docs_docx::read(&saved).unwrap();
    for current in [&doc, &reopened] {
        let paragraph = current.body[0].as_para().unwrap();
        assert_eq!(paragraph.plain_text(), expected_text);
        assert_eq!(paragraph.objects, expected_objects);
    }
    let xml = part(&saved, "word/document.xml");
    let mut positional = tags(&xml, "w:ptab");
    for (base, align, leader, expected) in cases {
        if expected.is_some() {
            let tag = positional.next().unwrap();
            for (key, value) in [("relativeTo", base), ("alignment", align), ("leader", leader)] {
                assert!(tag.contains(&format!("w:{key}=\"{value}\"")));
            }
        }
    }
    assert!(positional.next().is_none());
    assert_eq!(tags(&xml, "w:tab").count(), 2);
}
