use std::{fmt::Write as _, path::Path, process::Command};

use lopdf::{Document, Object, dictionary};
use serde_json::{Value, json};

fn classic_source() -> (Vec<u8>, usize) {
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, body) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 80] >>",
        "<< /Title (Before) >>",
    ]
    .into_iter()
    .enumerate()
    {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{body}\nendobj", index + 1).unwrap();
    }
    let xref = pdf.len();
    write!(pdf, "xref\n0 5\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<< /Size 5 /Root 1 0 R /Info 4 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    )
    .unwrap();
    (pdf.into_bytes(), xref)
}

fn run(path: &Path, script: Value) -> Vec<Value> {
    let directory = path.parent().unwrap();
    let mut calls = vec![
        json!({"tool":"doc_open","args":{"path":path.file_name().unwrap().to_str().unwrap()}}),
    ];
    calls.extend(script.as_array().unwrap().iter().cloned());
    std::fs::write(
        directory.join("revision.json"),
        serde_json::to_vec(&calls).unwrap(),
    )
    .unwrap();
    let output = Command::new(crate::support::program())
        .current_dir(directory)
        .args(["run", "--script", "revision.json", "--report"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["steps"]
        .as_array()
        .unwrap()
        .iter()
        .skip(1)
        .map(|step| step["result"][0].clone())
        .collect()
}

#[test]
fn incremental_revisions_report_real_byte_ends_and_open_without_a_live_path() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("record.pdf");
    let (first, prev) = classic_source();
    let mut source = String::from_utf8(first).unwrap();
    let first_end = source.len();
    let new_object = source.len();
    source.push_str("4 0 obj\n<< /Title (After) >>\nendobj\n");
    let xref = source.len();
    write!(source,"xref\n4 1\n{new_object:010} 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R /Info 4 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n").unwrap();
    std::fs::write(&path, source.as_bytes()).unwrap();
    let replies = run(
        &path,
        json!([
            {"tool":"doc_revisions","args":{"doc":1}},
            {"tool":"doc_open_revision","args":{"doc":1,"revision":1}},
            {"tool":"doc_info","args":{"doc":2}},
        ]),
    );
    assert_eq!(
        replies[0],
        json!({"unsaved_changes":false,"revisions":[
            {"revision":1,"end":first_end,"bytes":first_end,"signed_by":[]},
            {"revision":2,"end":source.len(),"bytes":source.len()-first_end,"signed_by":[]}
        ]})
    );
    assert_eq!(replies[1]["path"], Value::Null);
    assert_eq!(replies[1]["name"], "record (revision 1).pdf");
    assert_eq!(replies[1]["dirty"], false);
    assert_eq!(replies[2]["title"], "Before");
    assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());
}

#[test]
fn standalone_xref_stream_is_a_single_saved_revision() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("compressed.pdf");
    let mut pdf = Document::with_version("1.5");
    let pages = pdf.new_object_id();
    let page=pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),200.into(),80.into()]});
    pdf.set_object(
        pages,
        dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", catalog);
    pdf.save(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let replies = run(
        &path,
        json!([{"tool":"doc_revisions","args":{"doc":1}},{"tool":"doc_open_revision","args":{"doc":1,"revision":1}}]),
    );
    assert_eq!(
        replies[0]["revisions"],
        json!([{"revision":1,"end":bytes.len(),"bytes":bytes.len(),"signed_by":[]}])
    );
    assert_eq!(replies[1]["pages"], 1);
}
