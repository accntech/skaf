use std::process::Command;

use serde_json::{Value, json};

fn script(steps: Value) -> Value {
    let directory = tempfile::tempdir().unwrap();
    script_in(directory.path(), steps)
}

fn script_in(directory: &std::path::Path, steps: Value) -> Value {
    std::fs::write(directory.join("steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args(["run", "--root", ".", "--script", "steps.json", "--report"])
        .current_dir(directory)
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
fn creates_edits_replies_and_removes_a_comment_thread_with_undo() {
    let report = script(json!([
        {"tool":"doc_create","args":{"from":"blank","pages":2}},
        {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[10,20],"contents":"first","author":"Ann"}},
        {"tool":"comment_add","args":{"doc":1,"page":1,"type":"rectangle","rect":[20,40,100,120],"color":"#123456"}},
        {"tool":"comment_edit","args":{"doc":1,"page":1,"index":1,"contents":"changed","move":[2,3]}},
        {"tool":"comment_reply","args":{"doc":1,"page":1,"index":1,"text":"response","author":"Bob"}},
        {"tool":"comment_list","args":{"doc":1,"page":1}},
        {"tool":"comment_delete","args":{"doc":1,"page":1,"index":1}},
        {"tool":"comment_list","args":{"doc":1,"page":1}},
        {"tool":"edit_undo","args":{"doc":1}},
        {"tool":"comment_list","args":{"doc":1}}
    ]));
    let result = |index: usize| &report["steps"][index]["result"][0];
    assert_eq!(result(1)["comment"]["index"], 1);
    assert_eq!(result(2)["comment"]["index"], 3);
    assert_eq!(result(3)["undo"], "Edit comment");
    assert_eq!(result(4)["undo"], "Reply");
    let note = &result(5)["comments"][0];
    assert_eq!(note["contents"], "changed");
    assert_eq!(note["author"], "Ann");
    assert_eq!(note["rect"], json!([12.0, 23.0, 32.0, 43.0]));
    assert_eq!(note["popup"]["rect"], json!([42.0, 23.0, 242.0, 143.0]));
    assert_eq!(note["replies"][0]["contents"], "response");
    assert_eq!(result(5)["comments"][1]["color"], "#123456");
    assert_eq!(result(7)["count"], 1);
    assert_eq!(result(7)["comments"][0]["type"], "Square");
    assert_eq!(result(9)["count"], 2);
    assert_eq!(result(9)["comments"][0]["replies"][0]["author"], "Bob");
}

#[test]
fn changes_popup_visibility_and_comment_lock_and_retains_them_after_save() {
    let report = script(json!([
        {"tool":"doc_create","args":{"from":"blank"}},
        {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[10,20]}},
        {"tool":"comment_popup","args":{"doc":1,"page":1,"index":1,"open":true}},
        {"tool":"comment_list","args":{"doc":1}},
        {"tool":"comment_lock","args":{"doc":1,"page":1,"index":1,"locked":true}},
        {"tool":"doc_save","args":{"doc":1,"path":"saved.pdf","full":true}},
        {"tool":"doc_open","args":{"path":"saved.pdf"}},
        {"tool":"comment_list","args":{"doc":2}}
    ]));
    let result = |index: usize| &report["steps"][index]["result"][0];
    assert_eq!(result(2)["undo"], "Open comment pop-up");
    assert_eq!(result(3)["comments"][0]["popup"]["open"], true);
    assert_eq!(result(4)["undo"], "Lock comment");
    assert_eq!(result(7)["comments"][0]["locked"], true);
    assert_eq!(result(7)["comments"][0]["popup"]["open"], true);
}

#[test]
fn reports_per_author_marks_and_review_statuses_without_turning_them_into_replies() {
    let report = script(json!([
        {"tool":"doc_create","args":{"from":"blank"}},
        {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[10,20]}},
        {"tool":"comment_mark","args":{"doc":1,"page":1,"index":1,"author":"Ann"}},
        {"tool":"comment_mark","args":{"doc":1,"page":1,"index":1,"author":"Bob"}},
        {"tool":"comment_mark","args":{"doc":1,"page":1,"index":1,"author":"Ann","marked":false}},
        {"tool":"comment_set_status","args":{"doc":1,"page":1,"index":1,"author":"Ann","status":"accepted"}},
        {"tool":"comment_set_status","args":{"doc":1,"page":1,"index":1,"author":"Bob","status":"rejected"}},
        {"tool":"comment_set_status","args":{"doc":1,"page":1,"index":1,"author":"Ann","status":"none"}},
        {"tool":"comment_list","args":{"doc":1}}
    ]));
    let note = &report["steps"][8]["result"][0]["comments"][0];
    assert_eq!(note["marked"], true);
    assert_eq!(note["marked_by"], json!(["Bob"]));
    assert_eq!(note["status"], "None");
    assert_eq!(
        note["statuses"],
        json!([
            {"author":"Ann","status":"None"},{"author":"Bob","status":"Rejected"}
        ])
    );
    assert_eq!(note["replies"], json!([]));
}

#[test]
fn copies_and_pastes_xfdf_threads_with_fresh_identifiers_and_positioning() {
    let first = script(json!([
        {"tool":"doc_create","args":{"from":"blank"}},
        {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[10,20],"contents":"quote & <text>","author":"Ann"}},
        {"tool":"comment_reply","args":{"doc":1,"page":1,"index":1,"text":"answer"}},
        {"tool":"comments_copy","args":{"doc":1,"comments":[[1,1]]}}
    ]));
    let xml = first["steps"][3]["result"][0]["xfdf"].as_str().unwrap();
    assert!(xml.contains("quote &amp; &lt;text&gt;"));
    assert!(xml.contains("inreplyto="));
    assert_eq!(first["steps"][3]["result"][0]["comments"], 1);
    let report = script(json!([
        {"tool":"doc_create","args":{"from":"blank"}},
        {"tool":"comments_paste","args":{"doc":1,"page":1,"xfdf":xml}},
        {"tool":"comments_paste","args":{"doc":1,"page":1,"xfdf":xml,"at":[80,90]}},
        {"tool":"comment_list","args":{"doc":1}},
        {"tool":"edit_undo","args":{"doc":1}},
        {"tool":"comment_list","args":{"doc":1}}
    ]));
    assert_eq!(report["steps"][1]["result"][0]["comments"], 2);
    let entries = report["steps"][3]["result"][0]["comments"]
        .as_array()
        .unwrap();
    assert_eq!(entries.len(), 2);
    assert_ne!(entries[0]["id"], entries[1]["id"]);
    assert!(
        entries
            .iter()
            .any(|entry| entry["rect"] == json!([70.0, 80.0, 90.0, 100.0]))
    );
    for entry in entries {
        assert_eq!(entry["contents"], "quote & <text>");
        assert_eq!(entry["replies"][0]["contents"], "answer");
    }
    assert_eq!(report["steps"][5]["result"][0]["count"], 1);
}

#[test]
fn hiding_comments_keeps_the_file_clean_and_generates_a_readable_summary() {
    let directory = tempfile::tempdir().unwrap();
    let report = script_in(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[10,20],"contents":"Review result","author":"Ann"}},
            {"tool":"doc_save","args":{"doc":1,"path":"original.pdf"}},
            {"tool":"comments_hide","args":{"doc":1}},
            {"tool":"doc_list","args":{}},
            {"tool":"comments_summarize","args":{"doc":1,"out":"summary.pdf","open":true}}
        ]),
    );
    assert_eq!(report["steps"][3]["result"][0]["hidden"], true);
    assert_eq!(
        report["steps"][4]["result"][0]["documents"][0]["dirty"],
        false
    );
    assert_eq!(
        report["steps"][5]["result"][0]["document"]["name"],
        "Summary of comments on original.pdf"
    );
    let output = Command::new(crate::support::program())
        .args(["text", "summary.pdf"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Summary of Comments on original.pdf"));
    assert!(text.contains("Review result"));
}
