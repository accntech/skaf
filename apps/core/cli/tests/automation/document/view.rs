use crate::support::{FixtureDirectory, script};
use serde_json::json;

#[test]
fn viewer_preferences_survive_reopening_and_do_not_replace_navigation() {
    let directory = FixtureDirectory::new();
    let report = script(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":2}},
            {"tool":"doc_initial_view","args":{"doc":1}},
            {"tool":"bookmark_add","args":{"doc":1,"title":"Overview","page":1}},
            {"tool":"link_add","args":{"doc":1,"page":1,"rect":[5,5,55,60],"to_page":2}},
            {"tool":"doc_initial_view","args":{"doc":1,"page":2,"magnification":125,"language":"en",
                "layout":"continuous","navigation":"bookmarks","hide_toolbar":true,"display_title":true}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_initial_view","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"view.pdf"}},
            {"tool":"doc_open","args":{"path":"view.pdf"}},
            {"tool":"doc_initial_view","args":{"doc":2}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
    );
    let steps = &report["steps"];
    assert_eq!(steps[1]["result"][0], steps[6]["result"][0]);
    assert_eq!(steps[4]["result"][0]["undo"], "Change initial view");
    let view = &steps[10]["result"][0]["initial_view"];
    assert_eq!(view["layout"], "SinglePageContinuous");
    assert_eq!(view["page"], 2);
    assert_eq!(view["navigation"], "Bookmarks");
    assert_eq!(view["hide_toolbar"], true);
    assert_eq!(view["language"], "en");
    let info = &steps[11]["result"][0];
    assert_eq!(info["outline"][0]["title"], "Overview");
    assert_eq!(info["links"][0]["target"]["page"], 2);
    assert_eq!(info["open_destination"]["destination"]["zoom"], 1.25);
}
