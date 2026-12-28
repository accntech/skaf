use crate::support::{FixtureDirectory, script};
use serde_json::json;

#[test]
fn commands_share_the_session_and_batch_stops_or_continues_as_requested() {
    let directory = FixtureDirectory::new();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":2}},
            {"tool":"command_list","args":{"doc":1,"filter":"page.rotate","enabled_only":true}},
            {"tool":"command_run","args":{"id":"page.rotate","params":{"doc":1,"degrees":90}}},
            {"tool":"command_batch","args":{"steps":[{"id":"edit.undo","params":{"doc":1}},
                {"id":"file.open"},{"id":"edit.redo","params":{"doc":1}}]}},
            {"tool":"command_batch","args":{"stop_on_error":false,"steps":[{"id":"file.open"},
                {"id":"edit.redo","params":{"doc":1}}]}}
        ]),
    );
    let steps = &report["steps"];
    assert!(
        steps[1]["result"][0]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["id"] == "page.rotate"
                && command["tool"] == "page_rotate"
                && command["enabled"] == true)
    );
    assert_eq!(steps[2]["result"][0]["rotated"], 2);
    let stop = &steps[3]["result"][0];
    assert_eq!(stop["completed"], 1);
    assert_eq!(stop["failed"], 1);
    assert_eq!(stop["results"].as_array().unwrap().len(), 2);
    assert_eq!(
        stop["results"][1]["error"],
        "doc_open: missing argument path"
    );
    assert_eq!(
        steps[4]["result"][0]["results"][1]["result"]["redone"],
        "Rotate pages"
    );
}
