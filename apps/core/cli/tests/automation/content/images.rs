use crate::support::{FixtureDirectory, script};
use serde_json::json;
use std::path::Path;

#[test]
fn exports_images_from_current_pages_in_requested_order() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let report = script(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":2,"width":72,"height":144}},
            {"tool":"page_rotate","args":{"doc":1,"pages":[2],"degrees":90}},
            {"tool":"doc_export_images","args":{"doc":1,"folder":"proofs","pages":[2,1,2],"format":"jpeg","quality":90,"dpi":72}},
            {"tool":"doc_export_images","args":{"doc":1,"folder":"proofs","pages":[1]}},
            {"tool":"doc_export_images","args":{"doc":1,"folder":"proofs","pages":[1],"format":"tiff","dpi":36}}
        ]),
    );
    let result = &report["steps"][2]["result"][0];
    assert_eq!(result["count"], 3);
    let names: Vec<_> = result["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            Path::new(p.as_str().unwrap())
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        })
        .collect();
    assert_eq!(
        names,
        [
            "Untitled_page_2.jpg",
            "Untitled_page_1.jpg",
            "Untitled_page_2.jpg"
        ]
    );
    for (file, size) in [
        ("2.jpg", (144, 72)),
        ("1.jpg", (72, 144)),
        ("1.png", (150, 300)),
        ("1.tif", (36, 72)),
    ] {
        assert_eq!(
            image::image_dimensions(root.join(format!("proofs/Untitled_page_{file}"))).unwrap(),
            size
        );
    }
}

#[test]
fn extracted_images_keep_original_samples_after_placement_edits() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let source = image::RgbImage::from_fn(60, 40, |x, y| image::Rgb([x as u8, y as u8, 158]));
    source.save(root.join("spectrum.png")).unwrap();
    let report = script(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"images","paths":["spectrum.png"],"dpi":72}},
            {"tool":"image_hit","args":{"doc":1,"page":1,"point":[2,2]}},
            {"tool":"image_edit","args":{"doc":1,"page":1,"image":1,"action":"move","rect":[5,6,45,36]}},
            {"tool":"image_hit","args":{"doc":1,"page":1,"point":[2,2]}},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"image_save","args":{"doc":1,"page":1,"image":1,"path":"original.png"}},
            {"tool":"doc_export_all_images","args":{"doc":1,"folder":"raw","pages":[1,1],"min_size":1}},
            {"tool":"image_edit","args":{"doc":1,"page":1,"image":1,"action":"delete"}},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"moved.pdf"}},
            {"tool":"doc_open","args":{"path":"moved.pdf"}},
            {"tool":"page_images","args":{"doc":2,"page":1}}
        ]),
    );
    let steps = &report["steps"];
    assert_eq!(steps[1]["result"][0]["images"], json!([1]));
    assert_eq!(steps[3]["result"][0]["images"], json!([]));
    for index in [4, 12] {
        assert_eq!(
            steps[index]["result"][0]["images"][0]["rect"],
            json!([5.0, 6.0, 45.0, 36.0])
        );
    }
    assert_eq!(steps[6]["result"][0]["count"], 1);
    assert_eq!(steps[8]["result"][0]["count"], 0);
    for file in ["original.png", "raw/spectrum_Page_1_Image_0001.png"] {
        assert_eq!(image::open(root.join(file)).unwrap().to_rgb8(), source);
    }
}

#[test]
fn image_rotation_and_replacement_are_independently_reversible() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    for (name, w, h) in [("before.png", 60, 40), ("after.png", 20, 10)] {
        image::RgbImage::from_pixel(w, h, image::Rgb([20, 30, 40]))
            .save(root.join(name))
            .unwrap();
    }
    let report = script(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"images","paths":["before.png"],"dpi":72}},
            {"tool":"image_edit","args":{"doc":1,"page":1,"image":1,"action":"rotate","quarters":1}},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"image_edit","args":{"doc":1,"page":1,"image":1,"action":"opacity","opacity":0.5}},
            {"tool":"image_edit","args":{"doc":1,"page":1,"image":1,"action":"replace","path":"after.png"}},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"page_images","args":{"doc":1,"page":1}}
        ]),
    );
    let steps = &report["steps"];
    assert_eq!(
        steps[2]["result"][0]["images"][0]["rect"],
        json!([10.0, -10.0, 50.0, 50.0])
    );
    assert_eq!(
        steps[5]["result"][0]["images"][0]["pixels"],
        json!([20, 10])
    );
    assert_eq!(steps[7]["result"][0]["images"][0]["opacity"], 0.5);
    assert_eq!(
        steps[7]["result"][0]["images"][0]["pixels"],
        json!([60, 40])
    );
}
