use crate::support::{FixtureDirectory, one_page_pdf, script};
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn save_selects_full_or_incremental_output_and_preserves_the_source_prefix() {
    let directory = FixtureDirectory::new();
    let source = directory.path().join("source.pdf");
    let original = one_page_pdf();
    std::fs::write(&source, &original).unwrap();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf","password":"ignored-on-open-document"}},
            {"tool":"page_rotate","args":{"doc":1,"degrees":90}},
            {"tool":"doc_save","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"other.pdf","full":false}},
            {"tool":"doc_save","args":{"doc":1,"path":"full.pdf","full":true,"flatten_fill_sign":true}}
        ]),
    );
    assert_eq!(report["steps"][2]["result"][0]["incremental"], true);
    assert_eq!(report["steps"][3]["result"][0]["incremental"], true);
    assert_eq!(report["steps"][4]["result"][0]["incremental"], false);
    let updated = std::fs::read(source).unwrap();
    assert!(updated.len() > original.len());
    assert!(updated.starts_with(&original));
    assert!(
        std::fs::read(directory.path().join("other.pdf"))
            .unwrap()
            .starts_with(&original)
    );
    for name in ["source.pdf", "other.pdf", "full.pdf"] {
        let pdf = lopdf::Document::load(directory.path().join(name)).unwrap();
        let page = pdf.get_pages()[&1];
        assert_eq!(
            pdf.get_dictionary(page)
                .unwrap()
                .get(b"Rotate")
                .unwrap()
                .as_i64()
                .unwrap(),
            90
        );
    }
}

#[test]
fn document_inspection_tracks_information_edits_and_undo() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("source.pdf"), one_page_pdf()).unwrap();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_set_info","args":{"doc":1,"key":"Title","value":"Project notes"}},
            {"tool":"doc_inspect","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_inspect","args":{}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"doc_inspect","args":{"doc":1}}
        ]),
    );
    assert_eq!(report["steps"][1]["result"][0]["undo"], "Change Title");
    assert_eq!(report["steps"][2]["result"][0]["title"], "Project notes");
    assert!(report["steps"][4]["result"][0]["documents"][0]["title"].is_null());
    assert_eq!(report["steps"][6]["result"][0]["title"], "Project notes");
}

#[test]
fn rename_moves_the_saved_pdf_and_redirects_subsequent_saves() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    std::fs::write(root.join("draft.pdf"), one_page_pdf()).unwrap();
    let report = script(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"draft.pdf"}},
            {"tool":"doc_rename","args":{"doc":1,"name":"new.edition"}},
            {"tool":"doc_set_info","args":{"doc":1,"key":"Title","value":"Final"}},
            {"tool":"doc_save","args":{"doc":1}},
            {"tool":"doc_open","args":{"path":"new.edition.pdf"}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
    );
    let updated = root.join("new.edition.pdf").canonicalize().unwrap();
    assert!(!root.join("draft.pdf").exists());
    assert_eq!(report["steps"][1]["result"][0]["name"], "new.edition.pdf");
    assert_eq!(report["steps"][3]["result"][0]["path"], json!(updated));
    assert_eq!(report["steps"][5]["result"][0]["title"], "Final");
}

#[test]
fn rename_rejects_collisions_and_directory_components_without_losing_files() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let data = one_page_pdf();
    std::fs::write(root.join("source.pdf"), &data).unwrap();
    std::fs::write(root.join("taken.pdf"), b"preserve").unwrap();
    for name in ["taken.pdf", "nested/file.pdf"] {
        let steps = json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_rename","args":{"doc":1,"name":name}}
        ]);
        std::fs::write(root.join("bad.json"), steps.to_string()).unwrap();
        let result = Command::new(crate::support::program())
            .current_dir(root)
            .args(["run", "--script", "bad.json", "--report", "--root", "."])
            .output()
            .unwrap();
        assert!(!result.status.success());
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["steps"][1]["status"], "error");
        assert_eq!(std::fs::read(root.join("source.pdf")).unwrap(), data);
        assert_eq!(std::fs::read(root.join("taken.pdf")).unwrap(), b"preserve");
    }
}
