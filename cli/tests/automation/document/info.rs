use std::process::Command;

use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::{Document, dictionary, text_string};
use serde_json::{Value, json};

#[test]
fn doc_info_reports_user_and_display_coordinates_after_rotation() {
    let fixture = FixtureDirectory::new();
    let mut document = Document::load_mem(&one_page_pdf()).unwrap();
    let id = document.get_pages()[&1];
    let page = document.get_dictionary_mut(id).unwrap();
    page.set("Rotate", 90);
    page.set("CropBox", vec![12.into(), 8.into(), 160.into(), 68.into()]);
    let note = document.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Contents" => text_string("Check the upper edge."),
        "Rect" => vec![20.into(), 10.into(), 28.into(), 18.into()]
    });
    document
        .get_dictionary_mut(id)
        .unwrap()
        .set("Annots", vec![note.into()]);
    let metadata = document.add_object(dictionary! {
        "Title" => text_string("Rotation sample"),
        "Subject" => text_string("Coordinate systems"),
        "Reviewer" => text_string("Engineering"),
    });
    document.trailer.set("Info", metadata);
    let path = fixture.path().join("rotated.pdf");
    document.save(&path).unwrap();
    std::fs::write(
        fixture.path().join("inspection.json"),
        r#"[{"tool":"doc_open","args":{"path":"rotated.pdf"}},
             {"tool":"doc_info","args":{"doc":1,"box_pages":[1]}}]"#,
    )
    .unwrap();

    let execution = Command::new(crate::support::program())
        .current_dir(fixture.path())
        .args(["run", "--script", "inspection.json", "--report"])
        .output()
        .unwrap();
    assert!(
        execution.status.success(),
        "{}",
        String::from_utf8_lossy(&execution.stderr)
    );
    let result: Value = serde_json::from_slice(&execution.stdout).unwrap();
    let info = &result["steps"][1]["result"][0];
    assert_eq!(result["ok"], true);
    assert_eq!(info["document"]["doc"], 1);
    assert_eq!(info["file_size"], std::fs::metadata(&path).unwrap().len());
    assert_eq!(info["title"], "Rotation sample");
    assert_eq!(info["subject"], "Coordinate systems");
    assert_eq!(
        info["custom"],
        json!([{"name":"Reviewer","value":"Engineering"}])
    );
    assert_eq!(info["pages"][0]["rotation"], 90);
    assert_eq!(info["pages"][0]["width"], 60.0);
    assert_eq!(info["pages"][0]["height"], 148.0);
    assert_eq!(
        info["pages"][0]["boxes_user"]["crop"],
        json!([12.0, 8.0, 160.0, 68.0])
    );
    assert_eq!(
        info["pages"][0]["boxes"]["media"],
        json!([-8.0, -12.0, 64.0, 168.0])
    );
    assert_eq!(info["annotations"][0]["contents"], "Check the upper edge.");
    assert_eq!(
        info["annotations"][0]["rect"],
        json!([2.0, 8.0, 10.0, 16.0])
    );
    assert_eq!(info["fonts"][0]["name"], "Helvetica");
}
