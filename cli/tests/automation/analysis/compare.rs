use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn two_page_pdf(path: &Path, text: [&str; 2], left: i64) {
    let mut pdf = Document::with_version("1.5");
    let pages = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let mut children = Vec::new();
    for line in text {
        let contents = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![left.into(), 100.into()]),
                Operation::new("Tj", vec![Object::string_literal(line)]),
                Operation::new("ET", vec![]),
            ],
        };
        let stream = pdf.add_object(Stream::new(dictionary! {}, contents.encode().unwrap()));
        let page = pdf.add_object(
            dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>stream,
            "MediaBox"=>vec![0.into(),0.into(),260.into(),120.into()],
            "Resources"=>dictionary! {"Font"=>dictionary! {"F1"=>font}}},
        );
        children.push(Object::Reference(page));
    }
    pdf.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Kids"=>children,"Count"=>2}.into(),
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", catalog);
    pdf.save(path).unwrap();
}

fn run(directory: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(directory.join("steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .current_dir(directory)
        .args(["run", "--script", "steps.json", "--report"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let wire: Value = serde_json::from_slice(&output.stdout).unwrap();
    wire["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            assert_eq!(step["status"], "ok", "{step}");
            step["result"][0].clone()
        })
        .collect()
}

#[test]
fn compares_reports_and_marks_a_revision() {
    let dir = tempfile::tempdir().unwrap();
    two_page_pdf(
        &dir.path().join("draft.pdf"),
        [
            "Invoice amount forty dollars",
            "Deliver on the third Tuesday",
        ],
        24,
    );
    two_page_pdf(
        &dir.path().join("final.pdf"),
        ["Invoice amount sixty dollars", "Deliver on Tuesday"],
        24,
    );
    let steps = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"draft.pdf"}},
            {"tool":"doc_open","args":{"path":"final.pdf"}},
            {"tool":"doc_compare","args":{"doc":2,"other":1,"limit":1,"visual":true}},
            {"tool":"doc_compare","args":{"doc":2,"other":1,"pages":[2]}},
            {"tool":"doc_compare","args":{"doc":2,"other":2,"visual":true}},
            {"tool":"doc_compare_report","args":{"doc":2,"other":1,"path":"comparison.pdf"}},
            {"tool":"doc_compare_mark","args":{"doc":2,"other":1}},
            {"tool":"doc_info","args":{"doc":2}},
            {"tool":"edit_undo","args":{"doc":2}},
            {"tool":"doc_info","args":{"doc":2}},
            {"tool":"edit_redo","args":{"doc":2}},
            {"tool":"doc_info","args":{"doc":2}},
            {"tool":"doc_save","args":{"doc":2,"path":"marked.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"marked.pdf"}},
            {"tool":"doc_info","args":{"doc":3}}
        ]),
    );
    let comparison = &steps[2];
    assert_eq!(comparison["old_words"], 9);
    assert_eq!(comparison["new_words"], 7);
    assert_eq!(comparison["replaced"], 1);
    assert_eq!(comparison["deleted"], 1);
    assert_eq!(comparison["inserted"], 0);
    assert_eq!(comparison["changes"].as_array().unwrap().len(), 1);
    let first = &comparison["changes"][0];
    assert_eq!(first["old"]["text"], "forty");
    assert_eq!(first["new"]["text"], "sixty");
    let [left, bottom, right, top]: [f64; 4] =
        serde_json::from_value(first["new"]["rects"][0].clone()).unwrap();
    assert!((100.0..112.0).contains(&left), "left={left}");
    assert!(right > left && bottom < 100.0 && top > 100.0);
    assert_eq!(comparison["similarity"].as_array().unwrap().len(), 2);
    assert!(comparison["similarity"][0]["ssim"].as_f64().unwrap() < 1.0);
    assert_eq!(comparison["visual"][0]["page"], 1);
    assert_eq!(steps[3]["changes"][0]["old"]["text"], "the third");
    assert_eq!(steps[3]["changes"][0]["new"]["page"], 2);
    assert_eq!(steps[4]["identical"], true);
    assert_eq!(steps[4]["similarity"][0]["ssim"], 1.0);
    assert_eq!(steps[4]["visual"], json!([]));
    assert_eq!(steps[5]["path"], "comparison.pdf");
    let report_path = dir.path().join("comparison.pdf");
    assert_eq!(
        steps[5]["bytes"].as_u64().unwrap(),
        std::fs::metadata(&report_path).unwrap().len()
    );
    let report = Document::load(report_path)
        .unwrap()
        .extract_text(&[1])
        .unwrap();
    assert!(report.contains("forty") && report.contains("sixty"));
    assert_eq!(steps[6]["comments"], 2);
    let annotations = |i: usize| steps[i]["annotations"].as_array().unwrap();
    assert_eq!(annotations(7).len(), 2);
    assert_eq!(annotations(7)[0]["author"], "Compare");
    assert_eq!(annotations(7)[0]["type"], "Highlight");
    assert_eq!(annotations(7)[1]["type"], "Text");
    assert_eq!(steps[7]["document"]["undo"], "Mark differences");
    assert_eq!(annotations(9).len(), 1);
    assert_eq!(annotations(11).len(), 2);
    assert_eq!(annotations(14).len(), 2);
}

#[test]
fn visual_changes_do_not_change_text_identity() {
    let dir = tempfile::tempdir().unwrap();
    two_page_pdf(
        &dir.path().join("left.pdf"),
        ["Centered row", "Second row"],
        24,
    );
    two_page_pdf(
        &dir.path().join("right.pdf"),
        ["Centered row", "Second row"],
        58,
    );
    let steps = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"left.pdf"}},
            {"tool":"doc_open","args":{"path":"right.pdf"}},
            {"tool":"doc_compare","args":{"doc":2,"other":1,"pages":[2],"visual":true}}
        ]),
    );
    assert_eq!(steps[2]["identical"], true);
    assert_eq!(steps[2]["changes"], json!([]));
    assert_eq!(steps[2]["visual"][0]["page"], 2);
    assert_eq!(steps[2]["similarity"].as_array().unwrap().len(), 1);
    assert!(steps[2]["similarity"][0]["ssim"].as_f64().unwrap() < 1.0);
}
