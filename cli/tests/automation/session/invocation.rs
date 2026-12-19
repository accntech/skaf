use crate::support::{FixtureDirectory, describe, invoke, one_page_pdf, successful_stdout};
use serde_json::Value;

#[test]
fn release_run_saves_a_session_edit_for_a_second_open() {
    let directory = FixtureDirectory::new();
    let input = one_page_pdf();
    let source = directory.path().join("source.pdf");
    std::fs::write(&source, &input).unwrap();
    std::fs::write(
        directory.path().join("rotate.json"),
        r#"[
  {"tool":"doc_open","args":{"path":"source.pdf"}},
  {"tool":"page_rotate","args":{"doc":1,"pages":[1],"degrees":90}},
  {"tool":"doc_save","args":{"doc":1,"path":"turned.pdf","full":true}},
  {"tool":"doc_open","args":{"path":"turned.pdf"}}
]"#,
    )
    .unwrap();

    let output = invoke(&["run", "--script", "rotate.json"], Some(&directory));
    assert!(output.status.success(), "{}", describe(&output));
    let rendered = invoke(
        &[
            "render",
            "turned.pdf",
            "--page",
            "1",
            "--dpi",
            "72",
            "--out",
            "turned.png",
        ],
        Some(&directory),
    );
    assert!(rendered.status.success(), "{}", describe(&rendered));
    let png = std::fs::read(directory.path().join("turned.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!((width, height), (72, 180));
    assert_eq!(std::fs::read(source).unwrap(), input);
}

#[test]
fn backend_run_reports_results_and_stops_after_an_error() {
    let directory = FixtureDirectory::new();
    let single = invoke(&["run", "doc_list"], Some(&directory));
    let single: Value = serde_json::from_str(successful_stdout(&single)).unwrap();
    assert_eq!(single, serde_json::json!({"documents":[]}));

    std::fs::write(directory.path().join("input.pdf"), one_page_pdf()).unwrap();
    std::fs::write(
        directory.path().join("session.json"),
        r#"[
  {"tool":"doc_open","args":{"path":"input.pdf"}},
  {"tool":"doc_list","args":{}},
  {"tool":"doc_close","args":{"doc":1}},
  {"tool":"doc_close","args":{"doc":1}},
  {"tool":"doc_list","args":{}}
]"#,
    )
    .unwrap();
    let output = invoke(
        &["run", "--script", "session.json", "--report"],
        Some(&directory),
    );
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["ok"], false);
    assert_eq!(json["steps"][1]["result"][0]["documents"][0]["doc"], 1);
    assert_eq!(json["steps"][2]["result"][0]["closed"], 1);
    assert_eq!(json["steps"][3]["status"], "error");
    assert_eq!(json["steps"][4]["status"], "skipped");
}

#[test]
fn backend_run_creates_and_renders_a_new_document_in_the_same_session() {
    let directory = FixtureDirectory::new();
    std::fs::write(
        directory.path().join("draw.json"),
        r#"[
  {"tool":"doc_create","args":{"from":"blank","width":200,"height":120,"pages":2}},
  {"tool":"page_render","args":{"doc":1,"page":2,"dpi":72},"out":"page.png"}
]"#,
    )
    .unwrap();
    let result = invoke(
        &["run", "--script", "draw.json", "--report"],
        Some(&directory),
    );
    let report: Value = serde_json::from_str(successful_stdout(&result)).unwrap();
    assert_eq!(report["steps"][0]["result"][0]["pages"], 2);
    assert!(report["steps"][0]["result"][0]["path"].is_null());
    let image = &report["steps"][1]["result"][0];
    assert_eq!(image["width"], 200);
    assert_eq!(image["height"], 120);
    assert_eq!(image["image"], "page.png");
    assert!(
        std::fs::read(directory.path().join("page.png"))
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );
}

#[test]
fn backend_run_rotates_only_pages_matching_orientation_and_parity() {
    let directory = FixtureDirectory::new();
    std::fs::write(
        directory.path().join("rotate.json"),
        r#"[
  {"tool":"doc_create","args":{"from":"blank","width":180,"height":72,"pages":2}},
  {"tool":"page_rotate","args":{"doc":1,"degrees":90,"subset":"even","orientation":"landscape"}},
  {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72}},
  {"tool":"page_render","args":{"doc":1,"page":2,"dpi":72}}
]"#,
    )
    .unwrap();
    let output = invoke(
        &["run", "--script", "rotate.json", "--report"],
        Some(&directory),
    );
    let results: Value = serde_json::from_str(successful_stdout(&output)).unwrap();
    assert_eq!(results["steps"][1]["result"][0]["rotated"], 1);
    assert_eq!(results["steps"][2]["result"][0]["width"], 180);
    assert_eq!(results["steps"][3]["result"][0]["width"], 72);
}

#[test]
fn backend_run_undoes_and_redoes_rotation_in_the_session() {
    let directory = FixtureDirectory::new();
    std::fs::write(
        directory.path().join("history.json"),
        r#"[
  {"tool":"doc_create","args":{"from":"blank","width":180,"height":72}},
  {"tool":"page_rotate","args":{"doc":1,"degrees":90}},
  {"tool":"edit_undo","args":{"doc":1}},
  {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72}},
  {"tool":"edit_redo","args":{"doc":1}},
  {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72}}
]"#,
    )
    .unwrap();
    let output = invoke(
        &["run", "--script", "history.json", "--report"],
        Some(&directory),
    );
    let report: Value = serde_json::from_str(successful_stdout(&output)).unwrap();
    assert_eq!(
        report["steps"][2]["result"][0]["document"]["redo"],
        "Rotate page"
    );
    assert_eq!(report["steps"][3]["result"][0]["width"], 180);
    assert_eq!(
        report["steps"][4]["result"][0]["document"]["undo"],
        "Rotate page"
    );
    assert_eq!(report["steps"][5]["result"][0]["width"], 72);
}

#[test]
fn backend_run_resolves_pdf_inputs_and_outputs_relative_to_the_requested_root() {
    let directory = FixtureDirectory::new();
    let root = directory.path().join("documents");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("source.pdf"), one_page_pdf()).unwrap();
    std::fs::write(directory.path().join("unrelated.pdf"), one_page_pdf()).unwrap();
    std::fs::write(
        directory.path().join("rooted.json"),
        r#"[
  {"tool":"doc_open","args":{"path":"source.pdf"}},
  {"tool":"doc_save","args":{"doc":1,"path":"copy.pdf","full":true}},
  {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"view.png"}
]"#,
    )
    .unwrap();

    let output = invoke(
        &[
            "run",
            "--root",
            "documents",
            "--script",
            "rooted.json",
            "--report",
        ],
        Some(&directory),
    );
    let report: Value = serde_json::from_str(successful_stdout(&output)).unwrap();
    let canonical = std::fs::canonicalize(&root).unwrap();
    assert_eq!(
        report["steps"][0]["result"][0]["path"],
        canonical.join("source.pdf").to_str().unwrap()
    );
    assert_eq!(
        report["steps"][2]["result"][0]["image"],
        canonical.join("view.png").to_str().unwrap()
    );
    assert!(root.join("copy.pdf").is_file());
    assert!(root.join("view.png").is_file());
    assert!(!directory.path().join("copy.pdf").exists());

    let outside = directory.path().join("unrelated.pdf");
    let option = format!("path={}", outside.display());
    let output = invoke(
        &["run", "doc_open", &option, "--root", "documents"],
        Some(&directory),
    );
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert!(output.stdout.is_empty());
}
