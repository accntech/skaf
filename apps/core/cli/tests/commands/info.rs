use std::process::Command;

use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::{Document, Object, Stream, dictionary, text_string};
use serde_json::json;

#[test]
fn info_reports_inherited_page_geometry_and_document_metadata() {
    let folder = FixtureDirectory::new();
    let path = folder.path().join("inspection.pdf");
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let parent = pdf
        .get_dictionary(page)
        .unwrap()
        .get(b"Parent")
        .unwrap()
        .as_reference()
        .unwrap();
    let page_tree = pdf.get_dictionary_mut(parent).unwrap();
    page_tree.set("Rotate", 90);
    page_tree.set("CropBox", vec![10.into(), 12.into(), 156.into(), 60.into()]);
    let info = pdf.add_object(dictionary! {
        "Title" => text_string("独立した記録"),
        "Author" => text_string("Inspection author"),
        "Survey" => text_string("Original fixture"),
    });
    pdf.trailer.set("Info", info);
    let label = dictionary! {"P" => text_string("Sheet "), "S" => "R", "St" => 3};
    pdf.catalog_mut().unwrap().set(
        "PageLabels",
        dictionary! {
            "Nums" => vec![0.into(), Object::Dictionary(label)],
        },
    );
    let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" xmlns:pdfuaid="http://www.aiim.org/pdfua/ns/id/" pdfaid:part="2" pdfaid:conformance="B"><pdfuaid:part>1</pdfuaid:part></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let xmp = pdf.add_object(Stream::new(
        dictionary! {"Type" => "Metadata", "Subtype" => "XML"},
        xmp.to_vec(),
    ));
    pdf.catalog_mut().unwrap().set("Metadata", xmp);
    pdf.save(&path).unwrap();

    let outcome = Command::new(crate::support::program())
        .current_dir(folder.path())
        .args(["info", "inspection.pdf"])
        .output()
        .unwrap();
    assert!(
        outcome.status.success(),
        "{}",
        String::from_utf8_lossy(&outcome.stderr)
    );
    assert!(outcome.stderr.is_empty());

    let report: serde_json::Value = serde_json::from_slice(&outcome.stdout).unwrap();
    assert_eq!(report["file"], "inspection.pdf");
    assert_eq!(report["file_size"], std::fs::metadata(&path).unwrap().len());
    assert_eq!(report["pages"], 1);
    assert_eq!(report["pdf_pages"], 1);
    assert_eq!(report["first_page_pt"], json!([48.0, 146.0]));
    assert_eq!(report["page_labels"], json!(["Sheet III"]));
    assert_eq!(report["title"], "独立した記録");
    assert_eq!(report["author"], "Inspection author");
    assert_eq!(report["custom_properties"], 1);
    assert_eq!(report["encrypted"], false);
    assert_eq!(report["pdfa"], "PDF/A-2b");
    assert_eq!(report["pdfua"], 1);
}
