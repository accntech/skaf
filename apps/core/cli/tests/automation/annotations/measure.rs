use std::{path::Path, process::Command};

use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};

fn run(directory: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(directory.join("measure.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(directory)
        .args(["run", "--script", "measure.json", "--report"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["ok"], true);
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"][0].clone())
        .collect()
}

#[test]
fn measurement_scale_and_geometry_are_used_by_marks_and_queries() {
    let temp = tempfile::tempdir().unwrap();
    let values = run(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"measure_scale","args":{"doc":1,"page":1,"page_distance":1,"page_unit":"in","distance":"4'-7 1/2\""}},
            {"tool":"measure_scale","args":{"doc":1,"page":1,"units_per_point":2,"unit":"mm","precision":1}},
            {"tool":"measure_distance","args":{"doc":1,"page":1,"points":[[0,0],[3,4]],"label":"Crossing"}},
            {"tool":"measure_perimeter","args":{"doc":1,"page":1,"points":[[0,0],[3,0],[3,4]]}},
            {"tool":"measure_area","args":{"doc":1,"page":1,"points":[[0,0],[3,0],[3,4]]}},
            {"tool":"measure_angle","args":{"doc":1,"page":1,"points":[[3,0],[0,0],[0,4]]}},
            {"tool":"measure_radius","args":{"doc":1,"page":1,"points":[[2,0],[4,2],[2,4],[0,2]]}},
            {"tool":"measure_diameter","args":{"doc":1,"page":1,"points":[[2,0],[4,2],[2,4],[0,2]]}},
            {"tool":"measure_info","args":{"doc":1,"page":1,"points":[[0,0],[3,4]]}},
            {"tool":"measure_list","args":{"doc":1,"page":1}}
        ]),
    );
    assert_eq!(values[1]["scale"]["ratio"], "1 in = 4.625 ft");
    assert_eq!(values[9]["reading"]["label"], "10.0 mm");
    assert_eq!(values[10]["count"], 6);
    for (index, wanted) in [10.0, 14.0, 24.0, 90.0, 4.0, 8.0].into_iter().enumerate() {
        assert_eq!(values[10]["measurements"][index]["author"], "User");
        assert_eq!(
            values[10]["measurements"][index]["reading"]["value"],
            wanted
        );
    }
}

#[test]
fn measurement_groups_and_marks_survive_save_and_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let values = run(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"measure_distance","args":{"doc":1,"page":1,"points":[[0,0],[3,4]],"label":"Span, A","author":"Jordan"}},
            {"tool":"measure_group_add","args":{"doc":1,"name":"Roof"}},
            {"tool":"measure_group_assign","args":{"doc":1,"group":1,"members":[{"page":1,"index":1}]}},
            {"tool":"measure_group_rename","args":{"doc":1,"group":1,"name":"Roof plan"}},
            {"tool":"doc_save","args":{"doc":1,"path":"sheet.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"sheet.pdf"}},
            {"tool":"measure_groups","args":{"doc":2}},
            {"tool":"measure_list","args":{"doc":2}},
            {"tool":"measure_export","args":{"doc":2,"out":"measurements.csv"}},
            {"tool":"measure_group_delete","args":{"doc":2,"group":1,"move_to":0}},
            {"tool":"measure_groups","args":{"doc":2}}
        ]),
    );
    assert_eq!(
        values[7]["groups"][1],
        json!({"id":1,"name":"Roof plan","count":1,"members":[{"index":1,"page":1}]})
    );
    assert_eq!(values[8]["measurements"][0]["author"], "Jordan");
    assert_eq!(values[9]["count"], 1);
    assert_eq!(values[11]["groups"][0]["count"], 1);
    let contents = std::fs::read_to_string(temp.path().join("measurements.csv")).unwrap();
    assert!(contents.contains("\"Span, A\",\"Jordan\""));
}

#[test]
fn measurement_rejects_a_non_text_author() {
    let temp = tempfile::tempdir().unwrap();
    let steps = json!([
        {"tool":"doc_create","args":{"from":"blank"}},
        {"tool":"measure_distance","args":{"doc":1,"page":1,"points":[[0,0],[3,4]],"author":42}},
        {"tool":"measure_list","args":{"doc":1,"page":1}},
    ]);
    std::fs::write(temp.path().join("measure.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(temp.path())
        .args(["run", "--script", "measure.json", "--report"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["steps"][1]["status"], "error");
    assert_eq!(report["steps"][2]["status"], "skipped");
}

#[test]
fn snaps_to_vector_endpoints_midpoints_and_intersections() {
    let temp = tempfile::tempdir().unwrap();
    let mut fixture = Document::with_version("1.4");
    let tree = fixture.new_object_id();
    let stream = fixture.add_object(Stream::new(
        dictionary! {},
        b"20 20 m 100 20 l 100 100 l S 20 80 m 100 0 l S".to_vec(),
    ));
    let page=fixture.add_object(dictionary!{"Type"=>"Page","Parent"=>tree,"Contents"=>stream,"MediaBox"=>vec![0i64.into(),0.into(),200.into(),200.into()]});
    fixture.set_object(
        tree,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
    );
    let catalog = fixture.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    fixture.trailer.set("Root", catalog);
    fixture.save(temp.path().join("paths.pdf")).unwrap();
    let values = run(
        temp.path(),
        json!([
            {"tool":"doc_open","args":{"path":"paths.pdf"}},
            {"tool":"measure_snap","args":{"doc":1,"page":1,"at":[21,180]}},
            {"tool":"measure_snap","args":{"doc":1,"page":1,"at":[60,180]}},
            {"tool":"measure_snap","args":{"doc":1,"page":1,"at":[80,181]}},
            {"tool":"measure_snap","args":{"doc":1,"page":1,"at":[150,150]}}
        ]),
    );
    assert_eq!(values[1]["snap"]["kind"], "endpoint");
    assert_eq!(values[2]["snap"]["kind"], "midpoint");
    assert_eq!(
        values[3]["snap"],
        json!({"kind":"intersection","point":[80.0,180.0],"distance":1.0})
    );
    assert!(values[4]["snap"].is_null());
}
