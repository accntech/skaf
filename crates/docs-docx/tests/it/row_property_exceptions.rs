//! The first row can override the table's properties without affecting the second.
use super::properties::{load, save, sequence};
use skaf_docs_model::Document;
use skaf_docs_xml::El;

fn pair(overrides: &str) -> Document {
    let mut grid = String::from("<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w='2000'/></w:tblGrid>");
    for (text, props) in [("First", overrides), ("Second", "")] {
        grid.push_str(&format!("<w:tr>{props}<w:trPr><w:cantSplit/></w:trPr><w:tc><w:tcPr><w:tcW w:type='dxa' w:w='2000'/></w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc></w:tr>"));
    }
    grid.push_str("</w:tbl><w:p/>");
    load(&grid)
}
fn exception(xml: &El) -> &El {
    assert_eq!(xml.find_all("w:tblPrEx").count(), 1);
    let first = xml.find("w:tr").unwrap();
    assert!(sequence(first).starts_with(&["w:tblPrEx", "w:trPr"]));
    first.child("w:tblPrEx").unwrap()
}
#[test]
fn layout_override_belongs_to_the_first_row() {
    let mut doc = pair(
        "<w:tblPrEx><w:tblW w:type='dxa' w:w='3000'/><w:jc w:val='center'/><w:tblInd w:type='dxa' w:w='240'/><w:tblLayout w:type='fixed'/></w:tblPrEx>",
    );
    for _ in 0..2 {
        let (xml, next) = save(&doc);
        let changed = exception(&xml);
        assert_eq!(sequence(changed), ["w:tblW", "w:jc", "w:tblInd", "w:tblLayout"]);
        for (key, twips) in [("w:tblW", "3000"), ("w:tblInd", "240")] {
            assert_eq!(changed.child_attr(key, "w:type"), Some("dxa"));
            assert_eq!(changed.child_attr(key, "w:w"), Some(twips));
        }
        assert_eq!(changed.child_attr("w:jc", "w:val"), Some("center"));
        assert_eq!(changed.child_attr("w:tblLayout", "w:type"), Some("fixed"));
        doc = next;
        let rows = &doc.body.iter().find_map(|part| part.as_table()).unwrap().rows;
        let props = rows[0].props.exceptions.as_ref().unwrap();
        assert!(props.fixed);
        assert_eq!(props.width, Some(150.));
        assert!(rows[1].props.exceptions.is_none());
    }
}
#[test]
fn explicit_empty_override_keeps_its_position() {
    let (xml, _) = save(&pair("<w:tblPrEx/>"));
    assert!(exception(&xml).children.is_empty());
}
