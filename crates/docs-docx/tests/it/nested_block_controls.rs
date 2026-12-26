//! Check structure in saved XML independently of the model's flattened
//! control markers. Use the same checks after a second save and reload.
use super::border_lines::{fixture, part};
use skaf_docs_docx::{read, write};
use skaf_docs_model::{ContentControl, Document, StoryRef, control::walk_controls};
use skaf_docs_xml::El;

const BOOKMARK: &str = r#"<w:bookmarkStart w:id="86" w:name="_GoBack"/><w:bookmarkEnd w:id="86"/>"#;
const VALUE: &str = "<w:r><w:t>Invoice 27</w:t></w:r>";
const AFTER: &str = "<w:p><w:r><w:t>Approved</w:t></w:r></w:p>";
const EXT: &str = "http://schemas.microsoft.com/office/word/2012/wordml";

fn wrap(title: &str, properties: &str, contents: &str) -> String {
    format!(
        r#"<w:sdt xmlns:w15="{EXT}"><w:sdtPr><w:alias w:val="{title}"/>{properties}</w:sdtPr><w:sdtEndPr/><w:sdtContent>{contents}</w:sdtContent></w:sdt>"#
    )
}

fn model(doc: &Document) -> Vec<ContentControl> {
    let mut values = Vec::new();
    walk_controls(&doc.body, &mut |control| values.push(control.to_owned()));
    values
}

// Check the parent of every control in order. A level count alone cannot
// distinguish a table cell from the body or a sibling from a nested item.
fn ancestry<'a>(node: &'a El, path: &mut Vec<(&'a str, &'a str)>) {
    for el in node.elements() {
        if el.name == "w:sdt" {
            let properties = el.child("w:sdtPr").expect("control properties");
            let label = properties.child_attr("w:alias", "w:val").expect("named field");
            path.push((label, &node.name));
            if label == "Row" {
                assert!(properties.child("w15:repeatingSectionItem").is_some());
                assert!(el.child("w:sdtContent").unwrap().child("w:p").is_some());
            }
        }
        ancestry(el, path);
    }
}

fn check(source: &str, expect: &[(&str, &str)]) {
    let mut current = fixture(source, None, &[]);
    let expected = model(&current);
    assert_eq!(expected.len(), expect.len());
    let text = current.plain_text(StoryRef::Body);
    assert!(text.contains("Invoice 27"));
    let blocks = current.body.len();
    for _ in 0..2 {
        let bytes = write(&current).unwrap();
        let xml = part(&bytes, "word/document.xml");
        let root = skaf_docs_xml::parse(xml.as_bytes()).unwrap();
        let mut edges = Vec::new();
        ancestry(&root, &mut edges);
        assert_eq!(edges, expect, "{xml}");
        if source.contains(BOOKMARK) {
            let count = root.descendants().filter(|n| n.name == "w:bookmarkStart" && n.attr("w:name") == Some("_GoBack")).count();
            assert_eq!(count, 1);
        }
        current = read(&bytes).unwrap();
        assert_eq!(current.body.len(), blocks);
        assert_eq!(current.plain_text(StoryRef::Body), text);
        assert_eq!(model(&current), expected);
    }
}

fn nested() -> String {
    let inner = wrap("Amount", r#"<w:id w:val="812"/>"#, &format!("<w:p>{VALUE}</w:p>"));
    wrap("Total", r#"<w:id w:val="811"/>"#, &inner)
}

#[test]
fn adjacent_body_paragraph_does_not_absorb_the_last_control() {
    check(&format!("{}{AFTER}", nested()), &[("Total", "w:body"), ("Amount", "w:sdtContent")]);
}

#[test]
fn trailing_bookmark_survives_after_a_pair_of_rich_text_controls() {
    check(&format!("{AFTER}{}{BOOKMARK}", nested()), &[("Total", "w:body"), ("Amount", "w:sdtContent")]);
}

#[test]
fn one_cell_can_hold_two_nested_block_controls() {
    let table = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="6400"/></w:tblGrid><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>{AFTER}"#, nested());
    check(&table, &[("Total", "w:tc"), ("Amount", "w:sdtContent")]);
}

#[test]
fn inline_controls_stay_with_adjacent_runs() {
    let field = wrap("Number", r#"<w:id w:val="80"/><w:text/>"#, VALUE);
    check(&format!("<w:p><w:r><w:t>Ref.</w:t></w:r>{field}</w:p>"), &[("Number", "w:p")]);
}

fn form(bound: bool, suffix: &str, ids: bool) {
    let binding = |prefix: &str, path: &str| {
        if bound {
            format!(r#"<{prefix}:dataBinding w:prefixMappings="" w:xpath="{path}" w:storeItemID="{{508AAA8A-44BD-4AAD-86F8-B2FAA4FA48DC}}"/>"#)
        } else {
            String::new()
        }
    };
    let meta =
        |id: u8| if ids { format!(r#"<w:id w:val="{id}"/>"#) } else { format!(r#"<w:placeholder><w:docPart w:val="Hint_{id}"/></w:placeholder>"#) };
    let text = wrap("Number", &format!("{}{}<w:text/>", meta(3), binding("w", "/ledger/invoice[1]/number")), VALUE);
    let row = wrap(
        "Row",
        &format!("{}<w15:repeatingSectionItem/>", meta(2)),
        &format!(r#"<w:p>{text}<w:r><w:t xml:space="preserve">   </w:t></w:r></w:p>"#),
    );
    let outer =
        wrap("Invoices", &format!("{}{}<w15:repeatingSection/>", if ids { meta(1) } else { String::new() }, binding("w15", "/ledger/invoice")), &row);
    check(
        &format!(r#"{AFTER}{outer}{suffix}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>"#),
        &[("Invoices", "w:body"), ("Row", "w:sdtContent"), ("Number", "w:p")],
    );
}
#[test]
fn repeated_single_paragraph_between_body_paragraphs() {
    form(false, AFTER, true);
}
#[test]
fn last_body_element_can_hold_a_bound_repeat() {
    form(true, "", false);
}
#[test]
fn bound_repeat_before_word_return_marker() {
    form(true, BOOKMARK, false);
}
#[test]
fn placeholder_repeat_before_word_return_marker() {
    form(false, BOOKMARK, false);
}
#[test]
fn unbound_repeat_as_the_last_body_element() {
    form(false, "", true);
}
