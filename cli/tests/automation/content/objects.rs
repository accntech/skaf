use std::{path::Path, process::Command};

use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};

fn run(dir: &Path, steps: Value) -> Value {
    std::fs::write(dir.join("objects.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(dir)
        .args(["run", "--script", "objects.json", "--report"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&result.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&result.stderr)));
    assert_eq!(result.status.success(), report["ok"].as_bool().unwrap());
    report
}

fn fixture(path: &Path) {
    let mut pdf = Document::with_version("1.4");
    let pages = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
    let stream = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /Letter 12 Tf 100 500 Td (Building plan) Tj ET".to_vec(),
    ));
    let page = pdf.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>stream,
        "MediaBox"=>vec![0i64.into(),0.into(),612.into(),792.into()],
        "Resources"=>dictionary!{"Font"=>dictionary!{"Letter"=>font}}},
    );
    pdf.set_object(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", catalog);
    pdf.save(path).unwrap();
}

#[test]
fn moves_objects_atomically_and_rejects_a_stale_generation() {
    let dir = tempfile::tempdir().unwrap();
    fixture(&dir.path().join("input.pdf"));
    let report = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"input.pdf"}},
            {"tool":"object_list","args":{"doc":1,"page":1}},
            {"tool":"object_move","args":{"doc":1,"page":1,"objects":[{"kind":"text","index":1}],"generation":0,"offset":[12,18]}},
            {"tool":"object_list","args":{"doc":1,"page":1}},
            {"tool":"object_move","args":{"doc":1,"page":1,"all":true,"generation":0,"offset":[12,18]}}
        ]),
    );
    assert_eq!(report["ok"], false);
    let step = |index: usize| report["steps"][index]["result"][0].clone();
    assert_eq!(step(1)["objects"][0]["text"], "Building plan");
    assert_eq!(step(2)["moved"], 1);
    assert_eq!(step(3)["generation"], 1);
    let before = step(1)["objects"][0]["rect"].clone();
    let after = step(3)["objects"][0]["rect"].clone();
    for (index, delta) in [12.0, 18.0, 12.0, 18.0].into_iter().enumerate() {
        assert!(
            (after[index].as_f64().unwrap() - before[index].as_f64().unwrap() - delta).abs()
                < 0.001
        );
    }
    let rejected = &report["steps"][4];
    assert_eq!(rejected["status"], "error");
    assert_eq!(rejected["tool"], "object_move");
    let message = rejected["error"].as_str().unwrap();
    assert!(message.contains("object_list") && message.contains("document change"));
}

#[test]
fn cuts_text_and_pastes_it_after_the_source_document_closes() {
    let dir = tempfile::tempdir().unwrap();
    fixture(&dir.path().join("input.pdf"));
    let report = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"input.pdf"}},
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"object_copy","args":{"doc":1,"page":1,"objects":[{"kind":"text","index":1}],"cut":true}},
            {"tool":"object_list","args":{"doc":1,"page":1}},
            {"tool":"doc_close","args":{"doc":1,"discard_changes":true}},
            {"tool":"object_paste","args":{"doc":2,"page":1}},
            {"tool":"object_list","args":{"doc":2,"page":1}},
            {"tool":"doc_save","args":{"doc":2,"path":"copied.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"copied.pdf"}},
            {"tool":"text_extract","args":{"doc":3}}
        ]),
    );
    assert_eq!(report["ok"], true, "{report}");
    let step = |index: usize| report["steps"][index]["result"][0].clone();
    assert_eq!(step(2)["text"], "Building plan");
    assert_eq!(step(3)["count"], 0);
    assert_eq!(step(5)["pasted"], 1);
    assert_eq!(step(6)["objects"][0]["text"], "Building plan");
    assert_eq!(step(9)["pages"][0]["text"], "Building plan");
}
