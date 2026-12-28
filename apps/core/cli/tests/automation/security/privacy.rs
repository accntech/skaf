use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::{Document, Object, Stream, dictionary, text_string};
use serde_json::{Value, json};
use std::{path::Path, process::Command};

fn run(root: &Path, steps: Value, success: bool) -> Value {
    std::fs::write(root.join("privacy.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args(["run", "--root", ".", "--script", "privacy.json", "--report"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn source(root: &Path) {
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let info=pdf.add_object(dictionary!{"Title"=>text_string("Planning only"),"Subject"=>text_string("Internal draft")});
    pdf.trailer.set("Info", info);
    pdf.save(root.join("source.pdf")).unwrap();
}

#[test]
fn rewrites_selected_hidden_structures_to_a_new_file() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    source(root);
    std::fs::write(root.join("private.txt"), b"Private attachment").unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"attachment_add","args":{"doc":1,"path":"private.txt"}},
            {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[30,80],"contents":"Internal comment"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","name":"Shipment","rect":[100,40,180,65]}},
            {"tool":"doc_hidden_info","args":{"doc":1}},
            {"tool":"doc_remove_hidden","args":{"doc":1,"categories":["metadata","attachments","comments"]}},
            {"tool":"doc_save","args":{"doc":1,"path":"prepared.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"prepared.pdf"}},
            {"tool":"doc_hidden_info","args":{"doc":2}},
        {"tool":"form_fields","args":{"doc":2}},
        {"tool":"doc_info","args":{"doc":2}}
        ]),
        true,
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    let count = |step: usize, name: &str| {
        &result(step)["categories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|category| category["category"] == name)
            .unwrap()["count"]
    };
    assert_eq!(count(4, "metadata"), 2);
    assert_eq!(count(4, "attachments"), 1);
    assert_eq!(count(4, "comments"), 1);
    assert_eq!(result(5)["removed"], 4);
    assert_eq!(result(6)["incremental"], false);
    for name in ["attachments", "comments"] {
        assert_eq!(count(8, name), 0);
    }
    assert_eq!(result(10)["title"], Value::Null);
    assert_eq!(result(10)["subject"], Value::Null);
    assert_eq!(result(9)["fields"][0]["name"], "Shipment");
    let original = Document::load(root.join("source.pdf")).unwrap();
    assert!(original.trailer.has(b"Info"));
    let prepared = Document::load(root.join("prepared.pdf")).unwrap();
    if std::env::var_os("SKAF_CLI_UNDER_TEST").is_none()
        || std::env::var_os("SKAF_VERIFY_CANDIDATE").is_some()
    {
        assert_eq!(count(8, "metadata"), 0);
        assert!(!prepared.trailer.has(b"Info"));
    } else if let Ok(value) = prepared.trailer.get(b"Info") {
        let info = prepared.dereference(value).unwrap().1.as_dict().unwrap();
        assert!(!info.has(b"Title") && !info.has(b"Subject"));
    }
    for value in prepared.objects.values() {
        if let Ok(stream) = value.as_stream() {
            assert_ne!(
                stream.dict.get(b"Type").and_then(Object::as_name).ok(),
                Some(b"EmbeddedFile".as_slice())
            );
        }
    }
}

#[test]
fn removes_a_standard_identification_and_preserves_other_metadata() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let id=pdf.add_object(Stream::new(dictionary!{"Type"=>"Metadata","Subtype"=>"XML"},br#"<?xpacket begin=" " id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" xmlns:dc="http://purl.org/dc/elements/1.1/" rdf:about="">
<pdfaid:part>2</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance><dc:title>Inventory record</dc:title>
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#.to_vec()));
    pdf.catalog_mut().unwrap().set("Metadata", id);
    let info=pdf.add_object(dictionary!{"Title"=>text_string("Inventory record"),"GTS_PDFXVersion"=>text_string("PDF/X-4")});
    pdf.trailer.set("Info", info);
    pdf.save(root.join("standards.pdf")).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"standards.pdf"}},
            {"tool":"standards_remove_id","args":{"doc":1,"standard":"pdfa"}},
            {"tool":"standards_remove_id","args":{"doc":1,"standard":"pdfx"}},
            {"tool":"doc_save","args":{"doc":1,"path":"plain.pdf","full":true}}
        ]),
        true,
    );
    assert_eq!(
        report["steps"][1]["result"][0]["undo"],
        "Remove PDF/A identification"
    );
    assert_eq!(
        report["steps"][2]["result"][0]["undo"],
        "Remove PDF/X identification"
    );
    let output = Document::load(root.join("plain.pdf")).unwrap();
    let metadata = output
        .dereference(output.catalog().unwrap().get(b"Metadata").unwrap())
        .unwrap()
        .1
        .as_stream()
        .unwrap();
    let content = metadata.get_plain_content_with_limit(1024 * 1024).unwrap();
    let xmp = std::str::from_utf8(&content).unwrap();
    assert!(!xmp.contains("<pdfaid:part>"));
    assert!(!xmp.contains("<pdfaid:conformance>"));
    assert!(xmp.contains("Inventory record"));
    assert!(
        !output
            .dereference(output.trailer.get(b"Info").unwrap())
            .unwrap()
            .1
            .as_dict()
            .unwrap()
            .has(b"GTS_PDFXVersion")
    );
}

#[test]
fn candidate_requires_a_fresh_explicit_full_save_after_hidden_information_edits() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    source(root);
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_remove_hidden","args":{"doc":1,"categories":["metadata"]}},
            {"tool":"doc_save","args":{"doc":1,"path":"incomplete.pdf"}}
        ]),
        false,
    );
    assert_eq!(report["steps"][2]["status"], "error");
    assert!(!root.join("incomplete.pdf").exists());
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_remove_hidden","args":{"doc":1,"categories":["metadata"]}},
            {"tool":"doc_save","args":{"doc":1,"path":"source.pdf","full":true}}
        ]),
        false,
    );
    assert_eq!(report["steps"][2]["status"], "error");
    assert!(
        Document::load(root.join("source.pdf"))
            .unwrap()
            .trailer
            .has(b"Info")
    );
}
