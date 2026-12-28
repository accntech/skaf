use crate::support::{FixtureDirectory, one_page_pdf};
use serde_json::{Value, json};
use std::{path::Path, process::Command};

fn run(root: &Path, steps: Value) -> Value {
    std::fs::write(root.join("form-data.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args([
            "run",
            "--root",
            ".",
            "--script",
            "form-data.json",
            "--report",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn moves_fields_and_a_note_between_documents_using_xfdf() {
    let directory = FixtureDirectory::new();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","name":"Ship To","rect":[20,30,120,60]}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Ship To":"A & B"}}},
            {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[30,80],"contents":"Check <label>"}},
            {"tool":"doc_export_data","args":{"doc":1,"path":"shipping.xfdf"}},
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":2,"page":1,"type":"text","name":"Ship To","rect":[20,30,120,60]}},
            {"tool":"form_focus","args":{"doc":2,"field":"Ship To","event":"enter"}},
            {"tool":"doc_import_data","args":{"doc":2,"path":"shipping.xfdf"}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"comment_list","args":{"doc":2}},
            {"tool":"edit_undo","args":{"doc":2}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"comment_list","args":{"doc":2}}
        ]),
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(
        result(7),
        &json!({"alerts":[],"changed":false,"console":[],"errors":[],"requests":[]})
    );
    assert_eq!(result(8)["filled_fields"], 1);
    assert_eq!(result(8)["comments"], 1);
    assert_eq!(result(9)["fields"][0]["value"], "A & B");
    assert_eq!(result(10)["comments"][0]["contents"], "Check <label>");
    assert_eq!(result(12)["fields"][0]["value"], Value::Null);
    assert_eq!(result(13)["count"], 0);
}

#[test]
fn merges_external_xfdf_and_exported_fdf_without_losing_columns() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    std::fs::write(root.join("base.pdf"), one_page_pdf()).unwrap();
    std::fs::write(root.join("other.xfdf"),
        "<xfdf xmlns=\"http://ns.adobe.com/xfdf/\"><fields><field name=\"City\"><value>Reno</value></field><field name=\"Code\"><value>NV</value></field></fields></xfdf>").unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"base.pdf"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","name":"City","rect":[25,35,145,65]}},
            {"tool":"form_fill","args":{"doc":1,"values":{"City":"Portland"}}},
            {"tool":"doc_export_data","args":{"doc":1,"path":"first.fdf","what":"fields"}},
            {"tool":"form_merge_data","args":{"paths":["first.fdf","other.xfdf"],"path":"cities.csv"}},
            {"tool":"form_reset","args":{"doc":1}},
            {"tool":"doc_import_data","args":{"doc":1,"path":"cities.csv"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"doc_export_data","args":{"doc":1,"path":"city.xml","what":"fields"}},
            {"tool":"form_reset","args":{"doc":1}},
            {"tool":"doc_import_data","args":{"doc":1,"path":"city.xml"}},
            {"tool":"form_fields","args":{"doc":1}}
        ]),
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(4)["rows"], 2);
    assert_eq!(result(4)["columns"], 2);
    let rows = std::fs::read_to_string(root.join("cities.csv")).unwrap();
    assert_eq!(
        rows.lines().collect::<Vec<_>>(),
        vec!["City,Code", "Portland,", "Reno,NV"]
    );
    assert_eq!(result(7)["fields"][0]["value"], "Portland");
    assert_eq!(result(11)["fields"][0]["value"], "Portland");
}
