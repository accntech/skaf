use std::{path::Path, process::Command};

use serde_json::{Value, json};

fn run(directory: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(directory.join("content.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(directory)
        .args(["run", "--script", "content.json", "--report"])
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
fn added_text_is_editable_and_deleting_it_drops_private_source_text() {
    let temp = tempfile::tempdir().unwrap();
    let values = run(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"PRIVATE-Q91JK","at":[20,30]}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Heading","at":[50,80],"font":"times","italic":true}},
            {"tool":"content_copy","args":{"doc":1,"page":1,"index":2}},
            {"tool":"content_update","args":{"doc":1,"page":1,"index":2,"text":"Chapter heading","rect":[60,90,220,150],"gray":0.25}},
            {"tool":"content_delete","args":{"doc":1,"page":1,"index":1}},
            {"tool":"content_list","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"updated.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"updated.pdf"}},
            {"tool":"content_list","args":{"doc":2}}
        ]),
    );
    assert_eq!(values[3]["index"], 3);
    let original = &values[6]["items"][0];
    assert_eq!(original["index"], 1);
    assert_eq!(original["text"], "Chapter heading");
    assert_eq!(original["gray"], 0.25);
    assert_eq!(original["italic"], true);
    assert_eq!(original["rect"][0].as_f64(), Some(60.0));
    let copied = &values[6]["items"][1];
    assert_eq!(copied["index"], 2);
    assert_eq!(copied["text"], "Heading");
    assert_eq!(copied["rect"][0].as_f64(), Some(68.0));
    assert_eq!(values[9], values[6]);

    let pdf = lopdf::Document::load(temp.path().join("updated.pdf")).unwrap();
    for object in pdf.objects.values() {
        if let Ok(stream) = object.as_stream() {
            assert!(!format!("{:?}", stream.dict).contains("PRIVATE-Q91JK"));
            assert!(
                !String::from_utf8_lossy(&stream.get_plain_content().unwrap())
                    .contains("PRIVATE-Q91JK")
            );
        }
    }
}

#[test]
fn added_images_can_be_transformed_copied_and_removed() {
    let temp = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(4, 3, image::Rgb([80, 130, 180]))
        .save(temp.path().join("img.png"))
        .unwrap();
    let values = run(
        temp.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"page_add_image","args":{"doc":1,"page":1,"path":"img.png","rect":[20,30,140,120]}},
            {"tool":"content_update","args":{"doc":1,"page":1,"index":1,"rotate":90,"flip_h":true,"crop":[0.25,0,0,0.1]}},
            {"tool":"content_copy","args":{"doc":1,"page":1,"index":1,"at":[10,20]}},
            {"tool":"content_delete","args":{"doc":1,"page":1,"index":1}},
            {"tool":"content_list","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"updated.pdf","full":true}}
        ]),
    );
    assert_eq!(values[3]["index"], 2);
    let item = &values[5]["items"][0];
    assert_eq!(item["type"], "image");
    assert_eq!(item["index"], 1);
    assert_eq!(
        item["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_f64)
            .collect::<Vec<_>>(),
        vec![Some(10.0), Some(20.0), Some(130.0), Some(110.0)]
    );
    let pdf = lopdf::Document::load(temp.path().join("updated.pdf")).unwrap();
    let stream = pdf.get_page_content(pdf.get_pages()[&1]);
    let operations = lopdf::content::Content::decode(&stream).unwrap().operations;
    assert_eq!(
        operations.iter().filter(|op| op.operator == "Do").count(),
        1
    );
    assert!(
        operations
            .iter()
            .any(|op| op.operator == "cm"
                && op.operands[1].as_float().is_ok_and(|value| value != 0.0))
    );
}

#[test]
fn source_courier_text_preview_replacement_and_moves_change_the_pdf() {
    use lopdf::{Document, Object, Stream, dictionary};
    let temp = tempfile::tempdir().unwrap();
    let mut fixture = Document::with_version("1.4");
    let pages = fixture.new_object_id();
    let font =
        fixture.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
    let drawing = fixture.add_object(Stream::new(
        dictionary! {},
        b"BT /C 12 Tf 72 700 Td (Red fox and red fox.) Tj ET".to_vec(),
    ));
    let page = fixture.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>drawing,
        "Resources"=>dictionary!{"Font"=>dictionary!{"C"=>font}},
        "MediaBox"=>vec![0i64.into(),0.into(),612.into(),792.into()]},
    );
    fixture.set_object(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
    );
    let catalog = fixture.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    fixture.trailer.set("Root", catalog);
    fixture.save(temp.path().join("source.pdf")).unwrap();

    let values = run(
        temp.path(),
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"text_edit_layout","args":{"doc":1,"page":1,"paragraph":1,"text":"Cat cat cat cat cat.","width":40}},
            {"tool":"text_replace","args":{"doc":1,"find":"red fox","replace":"black cat","whole_words":true}},
            {"tool":"text_edit","args":{"doc":1,"page":1,"paragraph":1,"text":"A gray cat","dx":10,"dy":5}},
            {"tool":"text_lines","args":{"doc":1,"page":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"edited.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"edited.pdf"}},
            {"tool":"text_extract","args":{"doc":2}}
        ]),
    );
    assert_eq!(values[1]["overflow"], true);
    assert!(values[1]["draft_rect"][3].as_f64().unwrap() > 150.0);
    assert_eq!(values[2]["replaced"], 2);
    assert_eq!(values[3]["paragraph"]["text"], "A gray cat");
    assert_eq!(values[4]["lines"][0]["rect"][0].as_f64(), Some(82.0));
    assert_eq!(values[7]["pages"][0]["text"], "A gray cat");
}
