use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

fn script(path: &Path, steps: Value) -> Value {
    let binary = crate::support::program();
    fs::write(path.join("draft.json"), serde_json::to_vec(&steps).unwrap()).unwrap();
    let output = Command::new(binary)
        .current_dir(path)
        .args(["run", "--script", "draft.json", "--report"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn has_mark(path: &Path) -> bool {
    image::open(path)
        .unwrap()
        .into_luma8()
        .pixels()
        .any(|pixel| pixel[0] < 180)
}

#[test]
fn a_preview_can_hide_added_text_without_changing_the_document() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path();
    let result = script(
        path,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":240.0,"height":140.0}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"at":[30,40],"text":"Preview sample","font":"courier"}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"original.png"},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72,"hide_added_text":1},"out":"concealed.png"},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"again.png"}
        ]),
    );
    assert_eq!(result["steps"][1]["result"][0]["index"], 1);
    assert_eq!(result["steps"][3]["result"][0]["width"], 240);
    assert!(has_mark(&path.join("original.png")));
    assert!(!has_mark(&path.join("concealed.png")));
    assert!(has_mark(&path.join("again.png")));
}

#[test]
fn added_text_can_be_undone_and_redone() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path();
    let result = script(
        path,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":240.0,"height":140.0}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"rect":[10,20,160,75],"text":"Draft note"}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"undone.png"},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"redone.png"}
        ]),
    );
    assert_eq!(result["steps"][2]["result"][0]["undone"], "Add text");
    assert_eq!(result["steps"][4]["result"][0]["redone"], "Add text");
    assert!(!has_mark(&path.join("undone.png")));
    assert!(has_mark(&path.join("redone.png")));
}
