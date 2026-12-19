use std::{path::Path, process::Command};

use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};

fn run(dir: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(dir.join("widgets.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(dir)
        .args(["run", "--script", "widgets.json", "--report"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"].clone())
        .collect()
}

fn sample(path: &Path) {
    let mut pdf = Document::with_version("1.4");
    let pages = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
    let layout=b"BT /Body 12 Tf 72 700 Td (Name: ____________) Tj ET BT /Body 12 Tf 72 650 Td (Address:) Tj ET 140 650 m 350 650 l S 80 600 10 10 re S BT /Body 12 Tf 100 598 Td (I confirm) Tj ET 220 500 180 25 re S BT /Body 12 Tf 72 440 Td (Signature:) Tj ET 150 440 m 350 440 l S";
    let stream = pdf.add_object(Stream::new(dictionary! {}, layout.to_vec()));
    let page = pdf.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>stream,
        "MediaBox"=>vec![0i64.into(),0.into(),612.into(),792.into()],
        "Resources"=>dictionary!{"Font"=>dictionary!{"Body"=>font}}},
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
fn proposed_printed_fields_can_be_created_with_the_correct_labels() {
    let dir = tempfile::tempdir().unwrap();
    sample(&dir.path().join("form.pdf"));
    let outputs = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"form.pdf"}},
            {"tool":"form_detect_fields","args":{"doc":1,"add":false}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"form_detect_fields","args":{"doc":1}},
            {"tool":"form_fields","args":{"doc":1}}
        ]),
    );
    assert_eq!(outputs[2][0]["count"], 0);
    assert_eq!(outputs[1][0]["fields"], outputs[3][0]["fields"]);
    let values = outputs[4][0]["fields"].as_array().unwrap();
    let labels: Vec<_> = values
        .iter()
        .map(|field| {
            (
                field["name"].as_str().unwrap(),
                field["type"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        labels,
        [
            ("Name", "text"),
            ("Address", "text"),
            ("I confirm", "checkbox"),
            ("Text1", "text"),
            ("Signature", "signature")
        ]
    );
}

#[test]
fn builds_viewable_image_stamps_field_appearances_and_signature_layers() {
    let dir = tempfile::tempdir().unwrap();
    let im = image::RgbaImage::from_pixel(16, 8, image::Rgba([20, 30, 150, 190]));
    im.save(dir.path().join("mark.png")).unwrap();
    let outputs = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"fill_sign_add","args":{"doc":1,"page":1,"type":"signature","at":[50,70],"path":"mark.png"}},
            {"tool":"comment_image_preview","args":{"doc":1,"page":1,"index":1,"layer":"image"}},
            {"tool":"stamp_custom","args":{"doc":1,"page":1,"at":[200,100],"path":"mark.png","name":"Reviewed"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"button","name":"Logo","rect":[50,120,130,180]}},
            {"tool":"form_set_image","args":{"doc":1,"field":"Logo","path":"mark.png"}},
            {"tool":"comment_list","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"output.pdf","full":true}},
            {"tool":"doc_save","args":{"doc":1,"path":"flat.pdf","flatten_fill_sign":true}},
            {"tool":"doc_open","args":{"path":"flat.pdf"}},
            {"tool":"comment_list","args":{"doc":2}}
        ]),
    );
    assert_eq!(outputs[2].as_array().unwrap().len(), 2);
    let descriptor = &outputs[2][1];
    assert!(outputs[2][0].get("image").is_none());
    assert_eq!(
        outputs[2][0]["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_f64)
            .collect::<Vec<_>>(),
        vec![Some(50.0), Some(54.0), Some(114.0), Some(86.0)]
    );
    assert_eq!(outputs[2][0]["image_rotation"], 0);
    assert_eq!(descriptor["image"], "png");
    assert_eq!(descriptor["width"], 16);
    assert_eq!(descriptor["height"], 8);
    assert_eq!(outputs[2][0]["layer"], "image");
    assert_eq!(outputs[5][0]["undo"], "Set the image of Logo");
    assert_eq!(outputs[6][0]["count"], 2);
    assert_eq!(outputs[10][0]["count"], 1);
    let pdf = Document::load(dir.path().join("output.pdf")).unwrap();
    let anns = pdf.get_page_annotations(pdf.get_pages()[&1]).unwrap();
    assert!(
        anns.iter().any(
            |a| a.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget") && a.has(b"AP")
        )
    );
}
