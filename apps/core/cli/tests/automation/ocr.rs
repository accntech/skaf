mod models;

use serde_json::{Value, json};
use std::{path::Path, process::Command};

fn binary() -> Command {
    Command::new(crate::support::program())
}
fn run(path: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(path.join("sequence.json"), steps.to_string()).unwrap();
    let result = binary()
        .current_dir(path)
        .args([
            "run",
            "--script",
            "sequence.json",
            "--report",
            "--root",
            ".",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"][0].clone())
        .collect()
}
#[test]
fn language_dictionary_round_trips_normalized_entries() {
    let temp = tempfile::tempdir().unwrap();
    let steps = run(
        temp.path(),
        json!([
            {"tool":"ocr_dictionary","args":{"path":"ocr-dictionary-en.txt","add":["July","JULY","Bridge"]}},
            {"tool":"ocr_dictionary","args":{"path":"ocr-dictionary-en.txt","remove":["july"]}},
            {"tool":"ocr_dictionary","args":{"path":"ocr-dictionary-en.txt"}}
        ]),
    );
    assert_eq!(steps[0]["words"], json!(["bridge", "july"]));
    assert_eq!(steps[2]["count"], 1);
    assert_eq!(
        std::fs::read_to_string(temp.path().join("ocr-dictionary-en.txt")).unwrap(),
        "bridge\n"
    );
}

#[test]
fn provider_listing_and_word_review_use_a_locally_generated_scan() {
    let temp = tempfile::tempdir().unwrap();
    let probe = run(
        temp.path(),
        json!([{"tool":"ocr_status","args":{}},{"tool":"ocr_engines","args":{}}]),
    );
    let program = probe[0]["engines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "tesseract");
    if !program.is_some_and(|entry| entry["available"] == true) {
        assert!(
            std::env::var_os("SKAF_REQUIRE_OCR").is_none(),
            "Tesseract must be present in the provider-enabled qualification run"
        );
        return;
    }
    assert!(
        probe[1]["engines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["engine"] == "tesseract" && v["runnable"] == true)
    );
    let steps = run(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","height":135,"width":300}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Summer travel","at":[20,40],"size":28}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":150},"out":"scan.png"},
            {"tool":"doc_create","args":{"from":"images","paths":["scan.png"],"dpi":150}},
            {"tool":"doc_save","args":{"doc":2,"path":"guide.pdf"}},
            {"tool":"ocr_words","args":{"doc":2,"engine":"tesseract","dpi":150,"retain_review":true}},
            {"tool":"ocr_review_apply","args":{"doc":2,"review":1,"corrections":[{"page":1,"word":1,"text":"Autumn"}]}},
            {"tool":"doc_save","args":{"doc":2,"path":"corrected.pdf","full":true}},
            {"tool":"edit_undo","args":{"doc":2}},
            {"tool":"ocr_recognize","args":{"doc":2,"engine":"tesseract","dpi":150}},
            {"tool":"ocr_recognize_files","args":{"paths":["guide.pdf"],"folder":"output","engine":"tesseract","dpi":150}}
        ]),
    );
    assert_eq!(steps[5]["pages"][0]["words"][0]["text"], "Summer");
    assert_eq!(steps[6]["applied"], 2);
    assert_eq!(steps[9]["words"], 2);
    assert_eq!(steps[10]["recognized"], 1);
    for (file, word) in [("corrected.pdf", "Autumn"), ("output/guide.pdf", "Summer")] {
        let text = binary()
            .current_dir(temp.path())
            .args(["text", file])
            .output()
            .unwrap();
        assert!(text.status.success());
        let extracted = String::from_utf8(text.stdout).unwrap();
        assert!(extracted.contains(word), "{file} contained {extracted:?}");
    }
}

#[test]
fn candidate_provider_absence_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let result = binary()
        .env("PATH", temp.path())
        .args(["run", "ocr_status"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["available"], false);
}
