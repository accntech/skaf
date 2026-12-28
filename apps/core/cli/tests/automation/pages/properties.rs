use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn script(path: &Path, steps: Value) -> Value {
    let binary = crate::support::program();
    fs::write(
        path.join("page-settings.json"),
        serde_json::to_vec(&steps).unwrap(),
    )
    .unwrap();
    let output = Command::new(binary)
        .current_dir(path)
        .args(["run", "--script", "page-settings.json", "--report"])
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
fn sets_crop_margins_and_remaps_a_trim_box_on_a_rotated_page() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path();
    let report = script(
        path,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":240,"height":140,"pages":2}},
            {"tool":"page_set_box","args":{"doc":1,"pages":[1],"margins":[10,15,20,25]}},
            {"tool":"page_rotate","args":{"doc":1,"pages":[2],"degrees":90}},
            {"tool":"page_set_box","args":{"doc":1,"pages":[2],"box":"trim","rect":[20,30,60,110]}},
            {"tool":"doc_info","args":{"doc":1,"box_pages":[1,2]}}
        ]),
    );
    assert_eq!(
        report["steps"][1]["result"][0]["page_sizes"],
        json!([[210.0, 100.0], [240.0, 140.0]])
    );
    let pages = &report["steps"][4]["result"][0]["pages"];
    let crop = pages[0]["boxes_user"]["crop"].as_array().unwrap();
    let trim = pages[1]["boxes_user"]["trim"].as_array().unwrap();
    for (actual, want) in crop
        .iter()
        .zip([10.0, 15.0, 220.0, 115.0])
        .chain(trim.iter().zip([30.0, 20.0, 110.0, 60.0]))
    {
        assert!(
            (actual.as_f64().unwrap() - want).abs() < 0.01,
            "{actual} != {want}"
        );
    }
}

#[test]
fn labels_preserve_existing_numbering_beyond_the_replaced_range() {
    let workspace = tempfile::tempdir().unwrap();
    let report = script(
        workspace.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":6}},
            {"tool":"page_number","args":{"doc":1,"from":2,"to":5,"prefix":"App-","start":10}},
            {"tool":"page_number","args":{"doc":1,"from":3,"to":4,"style":"lower-roman"}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}}
        ]),
    );
    assert_eq!(
        report["steps"][2]["result"][0]["labels"],
        json!(["1", "App-10", "i", "ii", "App-13", "6"])
    );
    assert_eq!(report["steps"][3]["result"][0]["undone"], "Number pages");
    assert_eq!(report["steps"][4]["result"][0]["redone"], "Number pages");
}

#[test]
fn transition_and_display_time_have_independent_pdf_fields() {
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path();
    let report = script(
        path,
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":2}},
            {"tool":"page_transition_set","args":{"doc":1,"pages":[1],"style":"Fly","motion":"outward","direction":"none","scale":0.5,"opaque":true,"display":3}},
            {"tool":"page_transition_set","args":{"doc":1,"pages":[2],"style":"none","display":2}},
            {"tool":"doc_save","args":{"doc":1,"path":"presentation.pdf","full":true}},
            {"tool":"doc_info","args":{"doc":1}}
        ]),
    );
    assert_eq!(
        report["steps"][2]["result"][0]["undo"],
        "Set page transitions"
    );
    let transitions = &report["steps"][4]["result"][0]["transitions"];
    assert_eq!(transitions[0]["style"], "Fly");
    assert!(transitions[0]["direction"].is_null());
    assert_eq!(transitions[1]["display"], 2.0);
    assert!(transitions[1]["style"].is_null());
    let pdf = lopdf::Document::load(path.join("presentation.pdf")).unwrap();
    let pages = pdf.get_pages();
    let first = pdf.get_dictionary(pages[&1]).unwrap();
    let second = pdf.get_dictionary(pages[&2]).unwrap();
    let (_, transition) = pdf.dereference(first.get(b"Trans").unwrap()).unwrap();
    let transition = transition.as_dict().unwrap();
    assert_eq!(transition.get(b"S").unwrap().as_name().unwrap(), b"Fly");
    assert_eq!(transition.get(b"M").unwrap().as_name().unwrap(), b"O");
    assert_eq!(transition.get(b"Di").unwrap().as_name().unwrap(), b"None");
    assert_eq!(first.get(b"Dur").unwrap().as_float().unwrap(), 3.0);
    assert_eq!(second.get(b"Dur").unwrap().as_float().unwrap(), 2.0);
    assert!(!second.has(b"Trans"));
}
