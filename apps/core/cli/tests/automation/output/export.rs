use crate::support::run_with_local_home;
use serde_json::json;
use std::fs;

#[test]
fn exports_have_parseable_containers_and_readable_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut steps = vec![
        json!({"tool":"doc_create","args":{"from":"blank"}}),
        json!({"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Sailboat","at":[52,64]}}),
    ];
    for suffix in ["md", "html", "rtf", "docx", "pptx"] {
        steps.push(
            json!({"tool":"doc_export_office","args":{"doc":1,"path":format!("notes.{suffix}")}}),
        )
    }
    let results = run_with_local_home(root, json!(steps));
    for (index, suffix) in ["md", "html", "rtf", "docx", "pptx"].iter().enumerate() {
        let path = root.join(format!("notes.{suffix}"));
        assert_eq!(
            results[index + 2]["bytes"],
            fs::metadata(&path).unwrap().len()
        );
        if matches!(*suffix, "docx" | "pptx") {
            let zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
            let part = if *suffix == "docx" {
                "word/document.xml"
            } else {
                "ppt/slides/slide1.xml"
            };
            assert!(zip.file_names().any(|p| p == part));
            assert!(zip.file_names().any(|p| p == "[Content_Types].xml"));
        } else {
            let bytes = fs::read(path).unwrap();
            assert!(String::from_utf8_lossy(&bytes).contains("Sailboat"));
        }
    }
}
