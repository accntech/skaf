use std::path::Path;
use std::process::Command;

use crate::support::{FixtureDirectory, one_page_pdf};
use serde_json::{Value, json};

fn script(directory: &Path, steps: Value) -> Value {
    std::fs::write(directory.join("steps.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .args(["run", "--script", "steps.json", "--report"])
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn combines_pdf_and_image_then_splits_the_session_document() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("source.pdf"), one_page_pdf()).unwrap();
    image::RgbImage::from_pixel(48, 24, image::Rgb([10, 60, 90]))
        .save(directory.path().join("sample.png"))
        .unwrap();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_combine","args":{"paths":["source.pdf","sample.png"],"out":"joined.pdf","open":true}},
            {"tool":"bookmark_list","args":{"doc":1}},
            {"tool":"doc_split","args":{"doc":1,"out_dir":"parts","before":[2]}}
        ]),
    );
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps[0]["result"][0]["document"]["pages"], 2);
    assert_eq!(steps[0]["result"][0]["path"], "joined.pdf");
    assert_eq!(steps[1]["result"][0]["bookmarks"][1]["title"], "sample");
    assert_eq!(steps[2]["result"][0]["files"][1]["first_page"], 2);
    let part = lopdf::Document::load(directory.path().join("parts/Combined-part2.pdf")).unwrap();
    assert_eq!(part.get_pages().len(), 1);
}

#[test]
fn converts_individual_images_and_reports_pdf_skips_in_input_order() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("source.pdf"), one_page_pdf()).unwrap();
    image::RgbImage::from_pixel(32, 21, image::Rgb([220, 210, 200]))
        .save(directory.path().join("sample.png"))
        .unwrap();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_create_multiple","args":{"paths":["source.pdf","sample.png"],
                "mode":"separate","out_dir":"converted"}},
            {"tool":"doc_list","args":{}}
        ]),
    );
    let files = &report["steps"][0]["result"][0]["files"];
    assert_eq!(files[0]["skipped"], "already a PDF");
    assert_eq!(files[1]["output"], "converted/sample.pdf");
    assert_eq!(report["steps"][1]["result"][0]["documents"], json!([]));
    assert_eq!(
        lopdf::Document::load(directory.path().join("converted/sample.pdf"))
            .unwrap()
            .get_pages()
            .len(),
        1
    );
}

#[test]
fn batches_a_dry_run_from_automation_and_can_inspect_an_open_pdf() {
    let directory = FixtureDirectory::new();
    let mut document = lopdf::Document::load_mem(&one_page_pdf()).unwrap();
    document
        .get_dictionary_mut((4, 0))
        .unwrap()
        .set("BaseFont", "Courier");
    let mut input = Vec::new();
    document.save_to(&mut input).unwrap();
    std::fs::write(directory.path().join("source.pdf"), &input).unwrap();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_batch","args":{"paths":["source.pdf"],"out_dir":"planned","steps":["optimize"],"dry_run":true}},
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_audit_redactions","args":{"doc":1}}
        ]),
    );
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps[0]["result"][0]["files"][0]["status"], "planned");
    assert_eq!(
        steps[0]["result"][0]["files"][0]["steps"],
        json!(["optimize"])
    );
    assert!(!directory.path().join("planned/source.pdf").exists());
    assert_eq!(steps[2]["result"][0], json!({"count":0,"findings":[]}));
    assert_eq!(
        std::fs::read(directory.path().join("source.pdf")).unwrap(),
        input
    );
}
