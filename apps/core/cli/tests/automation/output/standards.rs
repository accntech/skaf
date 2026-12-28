use lopdf::{Document, Object};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn run(path: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(path.join("steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .current_dir(path)
        .args(["run", "--script", "steps.json", "--report"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            assert_eq!(step["status"], "ok", "{step}");
            step["result"][0].clone()
        })
        .collect()
}

fn clauses(result: &Value) -> Vec<&str> {
    result["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["clause"].as_str().unwrap())
        .collect()
}

#[test]
fn repairs_archival_metadata_and_reports_unembedded_fonts() {
    let dir = tempfile::tempdir().unwrap();
    let results = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"text","text":"Library lending ledger"}},
            {"tool":"pdfa_verify","args":{"doc":1}},
            {"tool":"pdfa_convert","args":{"doc":1}},
            {"tool":"pdfa_verify","args":{"doc":1,"level":"3b"}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"pdfa_verify","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"archive.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"archive.pdf"}},
            {"tool":"pdfa_verify","args":{"doc":2}}
        ]),
    );
    assert_eq!(results[1]["level"], "PDF/A-2b");
    assert_eq!(results[1]["declared"]["pdfa"], Value::Null);
    assert!(clauses(&results[1]).contains(&"6.6.2.1"));
    assert_eq!(results[2]["compliant"], false);
    assert_eq!(results[2]["declared"]["pdfa"], "PDF/A-2b");
    assert_eq!(
        results[2]["declared"]["output_intents"],
        json!(["sRGB IEC61966-2.1"])
    );
    assert_eq!(clauses(&results[2]), ["6.2.11.4"]);
    assert!(clauses(&results[3]).contains(&"6.6.4"));
    assert_eq!(results[5]["declared"]["pdfa"], Value::Null);
    assert_eq!(results[9]["declared"]["pdfa"], "PDF/A-2b");
    assert_eq!(clauses(&results[9]), ["6.2.11.4"]);
    let archive = Document::load(dir.path().join("archive.pdf")).unwrap();
    let intents = archive
        .catalog()
        .unwrap()
        .get_deref(b"OutputIntents", &archive)
        .unwrap()
        .as_array()
        .unwrap();
    let profile = archive
        .dereference(&intents[0])
        .unwrap()
        .1
        .as_dict()
        .unwrap()
        .get_deref(b"DestOutputProfile", &archive)
        .unwrap()
        .as_stream()
        .unwrap();
    assert_eq!(profile.dict.get(b"N").unwrap().as_i64().unwrap(), 3);
    let bytes = profile.get_plain_content_with_limit(200_000).unwrap();
    assert_eq!(&bytes[16..20], b"RGB ");
    assert_eq!(&bytes[36..40], b"acsp");
    assert_eq!(
        archive.extract_text(&[1]).unwrap().trim(),
        "Library lending ledger"
    );
}

#[test]
fn removes_disallowed_actions_and_adds_a_file_identifier() {
    let dir = tempfile::tempdir().unwrap();
    let mut pdf = Document::with_version("1.4");
    let pages = pdf.new_object_id();
    let page=pdf.add_object(lopdf::dictionary!{"Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),220.into(),160.into()]});
    pdf.objects.insert(
        pages,
        lopdf::dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]}
            .into(),
    );
    let root = pdf.add_object(lopdf::dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", root);
    let open = pdf
        .add_object(lopdf::dictionary! {"S"=>"JavaScript","JS"=>Object::string_literal("void 0")});
    pdf.catalog_mut().unwrap().set("OpenAction", open);
    pdf.trailer.remove(b"ID");
    pdf.save(dir.path().join("actions.pdf")).unwrap();
    let results = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"actions.pdf"}},
            {"tool":"pdfa_verify","args":{"doc":1,"level":"3b"}},
            {"tool":"pdfa_convert","args":{"doc":1,"level":"3b"}},
            {"tool":"doc_save","args":{"doc":1,"path":"archive.pdf"}}
        ]),
    );
    assert!(clauses(&results[1]).contains(&"6.1.3"));
    assert!(clauses(&results[1]).contains(&"6.5.1"));
    assert_eq!(results[2]["declared"]["pdfa"], "PDF/A-3b");
    assert!(!clauses(&results[2]).contains(&"6.5.1"));
    let output = std::fs::read(dir.path().join("archive.pdf")).unwrap();
    assert!(output.starts_with(b"%PDF-"));
    let second = output.split(|&byte| byte == b'\n').nth(1).unwrap();
    assert!(
        second.strip_prefix(b"%").is_some_and(|body| body
            .iter()
            .filter(|&&byte| byte >= 128)
            .count()
            >= 4)
    );
    let archive = Document::load(dir.path().join("archive.pdf")).unwrap();
    assert!(!archive.catalog().unwrap().has(b"OpenAction"));
    assert_eq!(
        archive
            .trailer
            .get(b"ID")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
