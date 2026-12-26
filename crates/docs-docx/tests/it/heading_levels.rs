use super::border_lines::{fixture, paragraph};
use std::fmt::Write as _;

#[test]
fn built_in_outline_resolution_follows_names_inheritance_and_direct_levels() {
    let rows = [
        ("Heading1", "heading 1", "", "", Some(0)),
        ("Encabezado2", "Heading 2", "", "", Some(1)),
        ("Heading9", "Heading 9", "", "", Some(8)),
        ("Derived", "Subsection", "", r#"<w:basedOn w:val="Encabezado2"/>"#, Some(1)),
        ("MyTitle", "My heading 3", r#"w:customStyle="1""#, "", None),
        ("Heading10", "heading 10", "", "", None),
        ("Custom4", "heading 4", r#"w:customStyle="on""#, "", None),
        ("Heading3", "heading 3", "", r#"<w:pPr><w:outlineLvl w:val="5"/></w:pPr>"#, Some(5)),
        ("Normal", "Normal", r#"w:default="1""#, "", None),
    ];
    let (mut styles, mut body) = (String::new(), String::new());
    for (id, name, attrs, definition, _) in rows {
        write!(styles, r#"<w:style w:styleId="{id}" w:type="paragraph" {attrs}><w:name w:val="{name}"/>{definition}</w:style>"#).unwrap();
        body.push_str(&paragraph(&format!(r#"<w:pStyle w:val="{id}"/>"#), name));
    }
    let doc = fixture(&body, Some(&styles), &[]);
    let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    for document in [&doc, &reopened] {
        assert_eq!(document.body.len(), rows.len());
        for (block, (id, _, _, _, expected)) in document.body.iter().zip(rows) {
            assert_eq!(document.styles.resolve_para(&block.as_para().unwrap().props).outline_level, expected, "{id}");
        }
    }
}
