use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use image::{ImageBuffer, Rgb};
use serde_json::{Value, json};

fn call(path: &Path, args: &[&str]) -> Output {
    let output = Command::new(crate::support::program())
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn script(path: &Path, steps: Value) -> Value {
    fs::write(path.join("steps.json"), serde_json::to_vec(&steps).unwrap()).unwrap();
    serde_json::from_slice(&call(path, &["run", "--script", "steps.json", "--report"]).stdout)
        .unwrap()
}

#[test]
fn creates_pdfs_from_inline_and_file_text() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path();
    fs::write(path.join("notes.txt"), "Stored words\nA second line").unwrap();
    let result = script(
        path,
        json!([
            {"tool":"doc_create","args":{"from":"text","text":"Inline words","path":"ignored.txt"}},
            {"tool":"doc_save","args":{"doc":1,"path":"inline.pdf","full":true}},
            {"tool":"doc_create","args":{"from":"text","path":"notes.txt"}},
            {"tool":"doc_save","args":{"doc":2,"path":"stored.pdf","full":true}}
        ]),
    );
    assert_eq!(result["steps"][0]["result"][0]["name"], "Text.pdf");
    assert_eq!(result["steps"][2]["result"][0]["name"], "notes.pdf");
    let output = call(path, &["text", "inline.pdf"]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "Inline words"
    );
    let output = call(path, &["text", "stored.pdf"]);
    let decoded = String::from_utf8(output.stdout).unwrap();
    assert!(
        decoded.contains("Stored words") && decoded.contains("A second line"),
        "{decoded}"
    );
}

#[test]
fn images_keep_order_and_follow_requested_paper_orientation() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path();
    ImageBuffer::from_pixel(80, 40, Rgb([38u8, 99, 148]))
        .save(path.join("wide.png"))
        .unwrap();
    ImageBuffer::from_pixel(30, 60, Rgb([80u8, 9, 2]))
        .save(path.join("tall.png"))
        .unwrap();
    let result = script(
        path,
        json!([
            {"tool":"doc_create","args":{"from":"images","paths":["wide.png","tall.png"],"page_size":[200,300]}},
            {"tool":"doc_info","args":{"doc":1,"box_pages":[1,2]}},
            {"tool":"doc_create","args":{"from":"images","paths":["wide.png"],"dpi":144}},
            {"tool":"doc_info","args":{"doc":2,"box_pages":[1]}}
        ]),
    );
    assert_eq!(result["steps"][0]["result"][0]["name"], "Images.pdf");
    let pages = &result["steps"][1]["result"][0]["pages"];
    assert_eq!(pages[0]["width"], 300.0);
    assert_eq!(pages[0]["height"], 200.0);
    assert_eq!(pages[1]["width"], 200.0);
    assert_eq!(pages[1]["height"], 300.0);
    assert_eq!(result["steps"][2]["result"][0]["name"], "wide.pdf");
    let page = &result["steps"][3]["result"][0]["pages"][0];
    assert_eq!(page["width"], 40.0);
    assert_eq!(page["height"], 20.0);
}
