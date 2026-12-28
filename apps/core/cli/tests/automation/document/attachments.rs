use std::path::Path;
use std::process::Command;

use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::{Document, Object, dictionary, text_string};
use serde_json::{Value, json};

fn run(directory: &Path, steps: Value) -> Value {
    std::fs::write(directory.join("run.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .args(["run", "--root", ".", "--script", "run.json", "--report"])
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn manages_embedded_attachments_with_unique_keys_and_undo() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("item.txt"), b"notes").unwrap();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"attachment_add","args":{"doc":1,"path":"item.txt"}},
            {"tool":"attachment_add","args":{"doc":1,"path":"item.txt","description":"duplicate"}},
            {"tool":"attachment_edit","args":{"doc":1,"key":"item.txt","description":"updated"}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"attachment_delete","args":{"doc":1,"name":"item.txt (2)"}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"files.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"files.pdf"}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
    );
    let read = |index: usize| &report["steps"][index]["result"][0];
    assert_eq!(read(1)["name"], "item.txt");
    assert_eq!(read(2)["name"], "item.txt (2)");
    assert_eq!(read(4)["attachments"][0]["description"], "updated");
    assert_eq!(read(4)["attachments"][1]["size"], 5);
    assert_eq!(read(6)["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(read(10)["attachments"].as_array().unwrap().len(), 2);
    assert_eq!(read(10)["attachments"][1]["description"], "duplicate");
}

#[test]
fn editing_embedded_files_preserves_other_name_trees() {
    let directory = FixtureDirectory::new();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    pdf.catalog_mut().unwrap().set(
        "Names",
        dictionary! {
            "Dests" => dictionary! {"Names" => vec![
                text_string("source"),
                Object::Array(vec![Object::Reference(page), Object::Name(b"Fit".to_vec())])
            ]}
        },
    );
    pdf.save(directory.path().join("source.pdf")).unwrap();
    std::fs::write(directory.path().join("item.txt"), b"retain this attachment").unwrap();
    run(
        directory.path(),
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"attachment_add","args":{"doc":1,"path":"item.txt"}},
            {"tool":"doc_save","args":{"doc":1,"path":"output.pdf","full":true}}
        ]),
    );
    let saved = Document::load(directory.path().join("output.pdf")).unwrap();
    let (_, names) = saved
        .dereference(saved.catalog().unwrap().get(b"Names").unwrap())
        .unwrap();
    let names = names.as_dict().unwrap();
    assert!(names.has(b"Dests"));
    assert!(names.has(b"EmbeddedFiles"));
}

#[test]
fn edits_a_direct_file_specification_in_a_nested_name_tree() {
    let directory = FixtureDirectory::new();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let contents = pdf.add_object(lopdf::Stream::new(
        dictionary! {"Type" => "EmbeddedFile"},
        b"retained text".to_vec(),
    ));
    let specification = dictionary! {
        "Type" => "Filespec",
        "UF" => text_string("display.txt"),
        "Desc" => text_string("description to clear"),
        "EF" => dictionary! {"UF" => contents},
    };
    let leaf = pdf.add_object(dictionary! {
        "Limits" => vec![text_string("lookup-key"), text_string("lookup-key")],
        "Names" => vec![text_string("lookup-key"), Object::Dictionary(specification)],
    });
    pdf.catalog_mut().unwrap().set(
        "Names",
        dictionary! {
            "EmbeddedFiles" => dictionary! {"Kids" => vec![Object::Reference(leaf)]}
        },
    );
    pdf.save(directory.path().join("source.pdf")).unwrap();

    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"attachment_edit","args":{"doc":1,"name":"display.txt","description":""}},
            {"tool":"doc_info","args":{"doc":1}}
        ]),
    );
    let info = &report["steps"][2]["result"][0]["attachments"][0];
    assert_eq!(info["key"], "lookup-key");
    assert_eq!(info["name"], "display.txt");
    assert_eq!(info["size"], 13);
    assert!(info["description"].is_null());
}
