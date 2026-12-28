use std::{path::Path, process::Command};

use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};

fn run(dir: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(dir.join("font-test.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(dir)
        .args(["run", "--script", "font-test.json", "--report"])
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
fn prepares_form_text_and_round_trips_script_toggles() {
    let dir = tempfile::tempdir().unwrap();
    let mut pdf = Document::with_version("1.4");
    let pages = pdf.new_object_id();
    let courier =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
    let grouped_text = pdf.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form",
        "BBox"=>vec![0i64.into(),0.into(),350.into(),225.into()],
        "Resources"=>dictionary!{"Font"=>dictionary!{"Body"=>courier}}},
        b"BT /Body 12 Tf 50 120 Td (CO2) Tj ET".to_vec(),
    ));
    let drawing = pdf.add_object(Stream::new(
        dictionary! {},
        b"q 1 0 0 1 20 450 cm /Section Do Q".to_vec(),
    ));
    let sheet = pdf.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>drawing,
        "MediaBox"=>vec![0i64.into(),0.into(),612.into(),792.into()],
        "Resources"=>dictionary!{"XObject"=>dictionary!{"Section"=>grouped_text}}},
    );
    pdf.set_object(
        pages,
        dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(sheet)],"Count"=>1},
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", catalog);
    pdf.save(dir.path().join("grouped.pdf")).unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"grouped.pdf"}},
            {"tool":"text_fonts","args":{"doc":1,"page":1}},
            {"tool":"text_prepare","args":{"doc":1,"page":1}},
            {"tool":"text_paragraphs","args":{"doc":1,"page":1}},
            {"tool":"text_script","args":{"doc":1,"page":1,"paragraph":1,"range":[2,3],"script":"superscript"}},
            {"tool":"text_extract","args":{"doc":1}},
            {"tool":"text_script","args":{"doc":1,"page":1,"paragraph":1,"range":[2,4],"script":"superscript"}},
            {"tool":"text_extract","args":{"doc":1}}
        ]),
    );
    assert_eq!(result[1]["fonts"], json!([]));
    assert_eq!(result[2]["prepared_groups"], 1);
    assert_eq!(result[2]["refused_groups"], json!([]));
    assert_eq!(result[3]["paragraphs"][0]["rect"][0].as_f64(), Some(70.0));
    assert_eq!(result[4]["paragraph"]["text"], "CO²");
    assert_eq!(result[5]["pages"][0]["text"], "CO²");
    assert_eq!(result[6]["paragraph"]["text"], "CO2");
    assert_eq!(result[7]["pages"][0]["text"], "CO2");
}

#[test]
fn discovery_omits_invalid_fonts_and_unsupported_licence_declarations() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("fonts")).unwrap();
    std::fs::write(dir.path().join("fonts/broken.ttf"), b"invalid font").unwrap();
    std::fs::write(
        dir.path().join("fonts/unsupported.ttf"),
        crate::support::UNSUPPORTED_FONT,
    )
    .unwrap();
    let result = run(
        dir.path(),
        json!([{"tool":"text_font_files","args":{"directories":["fonts","missing"]}}]),
    );
    assert_eq!(result[0]["fonts"], json!([]));
}

#[test]
fn imports_and_persists_a_complete_truetype_face() {
    let dir = tempfile::tempdir().unwrap();
    let face = crate::support::TRIANGLE_FONT;
    std::fs::write(dir.path().join("triangle.ttf"), face).unwrap();
    run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":300,"height":200}},
            {"tool":"text_font_import","args":{"doc":1,"page":1,"path":"triangle.ttf"}},
            {"tool":"doc_save","args":{"doc":1,"path":"font.pdf","full":true}}
        ]),
    );
    let pdf = Document::load(dir.path().join("font.pdf")).unwrap();
    let fonts = pdf.get_page_fonts(pdf.get_pages()[&1]).unwrap();
    assert!(
        fonts
            .values()
            .any(|f| f.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0"))
    );
    assert!(
        pdf.objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .any(|s| s.get_plain_content().is_ok_and(|bytes| bytes == face))
    );
}
