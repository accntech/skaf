use serde_json::{Value, json};
use std::{path::Path, process::Command};
fn call(dir: &Path, steps: Value, success: bool) -> Vec<Value> {
    std::fs::write(dir.join("flow.json"), steps.to_string()).unwrap();
    let out = Command::new(crate::support::program())
        .current_dir(dir)
        .args(["run", "--script", "flow.json", "--report", "--root", "."])
        .output()
        .unwrap();
    let log = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{log} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let data: Value = serde_json::from_str(&log).unwrap();
    assert_eq!(data["ok"], success);
    data["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["result"][0].clone())
        .collect()
}
#[test]
fn named_functions_are_inert_until_opt_in_and_timers_use_document_time() {
    let temp = tempfile::tempdir().unwrap();
    let results = call(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"js_enabled","args":{}},
            {"tool":"js_set_document_script","args":{"doc":1,"name":"Pricing","script":"function total(p){return p*3}"}},
            {"tool":"doc_save","args":{"doc":1,"path":"priced.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"priced.pdf"}},
            {"tool":"js_document_scripts","args":{"doc":2}},
            {"tool":"js_enabled","args":{"enabled":true}},
            {"tool":"js_run","args":{"doc":2,"script":"console.println(total(7)); app.setTimeOut('console.println(99)', 25); app.alert('Continue?',2,2);","answers":["4"]}},
            {"tool":"js_advance","args":{"doc":2,"ms":10}},
            {"tool":"js_advance","args":{"doc":2,"ms":16}},
            {"tool":"js_page","args":{"doc":2,"page":1}},
            {"tool":"js_set_document_script","args":{"doc":2,"name":"Pricing"}},
            {"tool":"edit_undo","args":{"doc":2}},
            {"tool":"js_document_scripts","args":{"doc":2}}
        ]),
        true,
    );
    assert_eq!(results[1]["enabled"], false);
    assert_eq!(results[5], results[2]);
    assert_eq!(results[7]["console"], json!(["21"]));
    assert_eq!(results[7]["result"], "4");
    assert_eq!(results[8]["next_timer_in_ms"], 15.0);
    assert_eq!(results[9]["console"], json!(["99"]));
    assert_eq!(results[10]["clock_ms"], 26.0);
    assert_eq!(results[11]["scripts"], json!([]));
    assert_eq!(results[13], results[5]);
    call(
        temp.path(),
        json!([
            {"tool":"doc_open","args":{"path":"priced.pdf"}},
            {"tool":"js_run","args":{"doc":1,"script":"total(4)"}}
        ]),
        false,
    );
}
#[test]
fn widget_actions_respect_the_session_switch_and_journal_field_changes() {
    let temp = tempfile::tempdir().unwrap();
    let results = call(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"rect":[50,100,160,125],"type":"button","name":"Check"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"rect":[50,200,160,225],"type":"text","name":"Status"}},
            {"tool":"form_set_actions","args":{"doc":1,"field":"Check","actions":[{"trigger":"mouse_up","javascript":"console.println(5);"}]}},
            {"tool":"form_actions","args":{"doc":1,"field":"Check"}},
            {"tool":"js_event","args":{"doc":1,"field":"Check","event":"mouse_up"}},
            {"tool":"form_set_script","args":{"doc":1,"field":"Check","event":"mouse_up","script":"console.println('on');"}},
            {"tool":"js_enabled","args":{"enabled":true}},
            {"tool":"js_event","args":{"doc":1,"field":"Check","event":"mouse_up"}},
            {"tool":"js_run","args":{"doc":1,"script":"this.getField('Status').value='ready';"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"form_fields","args":{"doc":1}}
        ]),
        true,
    );
    assert_eq!(results[3], results[4]);
    assert_eq!(results[5]["console"], json!([]));
    assert_eq!(results[8]["console"], json!(["on"]));
    let status = |index: usize| {
        results[index]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "Status")
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(status(10), "ready");
    assert_ne!(status(12), "ready");
}
#[test]
fn candidate_realm_is_bounded_and_has_no_system_bridge() {
    let temp = tempfile::tempdir().unwrap();
    let results = call(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"js_enabled","args":{"enabled":true}},
            {"tool":"js_run","args":{"doc":1,"script":"[typeof process,typeof require,typeof fetch,typeof std,typeof os].join(',')"}},
            {"tool":"js_run","args":{"doc":1,"script":"while(true){}"}}
        ]),
        false,
    );
    assert_eq!(
        results[2]["result"],
        "undefined,undefined,undefined,undefined,undefined"
    );
}
