use crate::support::{FixtureDirectory, script};
use serde_json::json;

#[test]
fn running_text_and_translucent_marks_are_removable_and_reversible() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let result = script(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":2,"width":180,"height":120}},
            {"tool":"doc_header_footer","args":{"doc":1,"header_left":"Section <<1>>","pages":[2]}},
            {"tool":"doc_header_footers","args":{"doc":1}},
            {"tool":"doc_background","args":{"doc":1,"color":"#336699"}},
            {"tool":"doc_watermark","args":{"doc":1,"text":"Preview","rotation":0,"opacity":0.4}},
            {"tool":"doc_save","args":{"doc":1,"path":"review.pdf"}},
            {"tool":"doc_remove_marks","args":{"doc":1,"kind":"watermark"}},
            {"tool":"doc_remove_marks","args":{"doc":1,"kind":"header_footer"}},
            {"tool":"doc_header_footers","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_header_footers","args":{"doc":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"color.png"},
            {"tool":"doc_remove_marks","args":{"doc":1,"kind":"background"}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"white.png"}
        ]),
    );
    let steps = &result["steps"];
    assert_eq!(
        steps[2]["result"][0]["header_footers"][0]["pages"],
        json!([2])
    );
    assert_eq!(
        steps[2]["result"][0]["header_footers"][0]["text"]["header_left"],
        "Section <<1>>"
    );
    assert_eq!(steps[8]["result"][0]["header_footers"], json!([]));
    assert_eq!(
        steps[10]["result"][0]["header_footers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let pixel = |file: &str| {
        image::open(root.join(file))
            .unwrap()
            .to_rgb8()
            .get_pixel(5, 5)
            .0
    };
    assert_eq!(pixel("color.png"), [51, 102, 153]);
    assert_eq!(pixel("white.png"), [255; 3]);
    let pdf = lopdf::Document::load(root.join("review.pdf")).unwrap();
    assert_eq!(pdf.get_pages().len(), 2);
}

#[test]
fn bates_numbering_validates_then_allocates_one_sequence_across_files() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let files =
        json!([{"input":"a.pdf","output":"first.pdf"},{"input":"b.pdf","output":"second.pdf"}]);
    let setup = json!([
        {"tool":"doc_create","args":{"from":"blank","pages":2}},
        {"tool":"doc_save","args":{"doc":1,"path":"a.pdf"}},
        {"tool":"doc_create","args":{"from":"blank","pages":3}},
        {"tool":"doc_save","args":{"doc":2,"path":"b.pdf"}},
        {"tool":"doc_bates_multi","args":{"files":files,"dry_run":true,"start_number":91}}
    ]);
    let planned = script(root, setup);
    let report = &planned["steps"][4]["result"][0];
    assert_eq!(report["files"][0]["last"], 92);
    assert_eq!(report["files"][1]["first"], 93);
    assert!(!root.join("first.pdf").exists());
    let result = script(
        root,
        json!([
            {"tool":"doc_bates_multi","args":{"files":files,"start_number":91,"prefix":"BX","digits":4}},
            {"tool":"doc_open","args":{"path":"second.pdf"}},
            {"tool":"doc_remove_marks","args":{"doc":3,"kind":"bates"}}
        ]),
    );
    assert_eq!(result["steps"][0]["result"][0]["completed"], 2);
    assert_eq!(result["steps"][0]["result"][0]["files"][1]["last"], 95);
    for (name, n) in [("first.pdf", 2), ("second.pdf", 3)] {
        let pdf = lopdf::Document::load(root.join(name)).unwrap();
        assert_eq!(pdf.get_pages().len(), n);
    }
}

#[test]
fn backdrop_scan_distinguishes_a_full_bleed_picture_from_a_blank_page() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    image::RgbImage::from_pixel(64, 48, image::Rgb([130, 140, 150]))
        .save(root.join("photo.png"))
        .unwrap();
    let result = script(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"images","paths":["photo.png"]}},
            {"tool":"doc_backdrops","args":{"doc":1}},
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"doc_backdrops","args":{"doc":2}}
        ]),
    );
    assert_eq!(
        result["steps"][1]["result"][0]["pages"],
        json!([{"page":1,"backdrop":"image"}])
    );
    assert_eq!(result["steps"][3]["result"][0]["pages"], json!([]));
}
