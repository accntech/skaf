use crate::support::{FixtureDirectory, one_page_pdf, script};
use serde_json::json;

#[test]
fn reduce_writes_a_smaller_copy_and_keeps_the_drawing() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let mut pdf = lopdf::Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let mut drawing = pdf.get_page_content(page);
    drawing.extend_from_slice(b"\n0 0 50 60 re f\n");
    drawing.extend_from_slice(&[b' '; 32768]);
    let content = pdf.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), drawing));
    pdf.get_object_mut(page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Contents", content);
    pdf.save(root.join("original.pdf")).unwrap();
    let original = std::fs::read(root.join("original.pdf")).unwrap();
    let result = script(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"original.pdf"}},
            {"tool":"doc_reduce","args":{"doc":1,"path":"smaller.pdf"}}
        ]),
    );
    let reduced = std::fs::read(root.join("smaller.pdf")).unwrap();
    assert_eq!(result["steps"][1]["result"][0]["written"], true);
    assert!(reduced.len() < original.len());
    assert_eq!(std::fs::read(root.join("original.pdf")).unwrap(), original);
    let reopened = lopdf::Document::load_mem(&reduced).unwrap();
    let ops = reopened
        .get_and_decode_page_content(reopened.get_pages()[&1])
        .unwrap();
    assert!(
        ops.operations.iter().any(|op| op.operator == "re"
            && op.operands == vec![0.into(), 0.into(), 50.into(), 60.into()])
    );
}
