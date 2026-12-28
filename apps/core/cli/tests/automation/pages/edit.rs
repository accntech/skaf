use std::process::Command;

use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::{Document, Object, dictionary, text_string};
use serde_json::{Value, json};

fn run(directory: &FixtureDirectory, script: Value) -> Vec<Value> {
    std::fs::write(directory.path().join("steps.json"), script.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args(["run", "--script", "steps.json", "--report"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], true);
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"][0].clone())
        .collect()
}

fn widths(value: &Value) -> Vec<f64> {
    value["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|page| page["width"].as_f64().unwrap())
        .collect()
}

#[test]
fn reorders_pages_and_undoes_the_changes() {
    let directory = FixtureDirectory::new();
    let result = run(
        &directory,
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":4,"width":200,"height":300}},
            {"tool":"page_set_box","args":{"doc":1,"box":"crop","pages":[1],"rect":[0,0,70,100]}},
            {"tool":"page_set_box","args":{"doc":1,"box":"crop","pages":[2],"rect":[0,0,90,130]}},
            {"tool":"page_set_box","args":{"doc":1,"box":"crop","pages":[3],"rect":[0,0,110,160]}},
            {"tool":"page_set_box","args":{"doc":1,"box":"crop","pages":[4],"rect":[0,0,130,190]}},
            {"tool":"page_move","args":{"doc":1,"pages":[3,1],"to":4}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"page_reverse","args":{"doc":1,"pages":[3,1]}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"page_delete","args":{"doc":1,"pages":[2,4]}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_info","args":{"doc":1}}
        ]),
    );
    assert_eq!(widths(&result[6]), [90.0, 130.0, 70.0, 110.0]);
    assert_eq!(widths(&result[8]), [70.0, 130.0, 90.0, 110.0]);
    assert_eq!(widths(&result[11]), [90.0, 70.0]);
    assert_eq!(widths(&result[13]), [90.0, 130.0, 70.0, 110.0]);
}

#[test]
fn duplicates_and_imports_ordered_pages() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("source.pdf"), one_page_pdf()).unwrap();
    let result = run(
        &directory,
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":2,"width":200,"height":300}},
            {"tool":"page_insert_blank","args":{"doc":1,"at":2,"width":100}},
            {"tool":"page_duplicate","args":{"doc":1,"pages":[2,1,2]}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"page_insert_file","args":{"doc":1,"path":"source.pdf","at":2,"pages":[1,1]}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"page_replace","args":{"doc":1,"pages":[1],"path":"source.pdf"}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_info","args":{"doc":1}}
        ]),
    );
    assert_eq!(widths(&result[3]), [200.0, 100.0, 200.0, 100.0, 200.0]);
    assert_eq!(
        widths(&result[5]),
        [200.0, 180.0, 180.0, 100.0, 200.0, 100.0, 200.0]
    );
    assert_eq!(
        widths(&result[7]),
        [180.0, 180.0, 180.0, 100.0, 200.0, 100.0, 200.0]
    );
    assert_eq!(widths(&result[9]), widths(&result[5]));
}

#[test]
fn extracts_into_a_file_and_a_second_document_and_can_restore_the_original() {
    let directory = FixtureDirectory::new();
    let result = run(
        &directory,
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":3,"width":200,"height":300}},
            {"tool":"page_extract","args":{"doc":1,"pages":[3,1,3],"out":"copy.pdf","open":true,"delete":true}},
            {"tool":"edit_undo","args":{"doc":1}}
        ]),
    );
    assert_eq!(result[1]["path"], "copy.pdf");
    assert_eq!(result[1]["document"]["pages"], 3);
    assert!(result[1]["document"]["path"].is_null());
    assert_eq!(result[1]["original"]["pages"], 1);
    assert_eq!(result[2]["document"]["pages"], 3);
    assert_eq!(
        lopdf::Document::load(directory.path().join("copy.pdf"))
            .unwrap()
            .get_pages()
            .len(),
        3
    );
}

#[test]
fn shifts_template_visibility_and_spawns_a_copy_without_spending_the_template() {
    let directory = FixtureDirectory::new();
    let mut fixture = Document::load_mem(&one_page_pdf()).unwrap();
    let visible = fixture.get_pages()[&1];
    let hidden = fixture.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
        "Resources" => dictionary! {},
    });
    let catalog = fixture
        .trailer
        .get(b"Root")
        .unwrap()
        .as_reference()
        .unwrap();
    fixture.get_dictionary_mut(catalog).unwrap().set("Names", dictionary! {
        "Pages" => dictionary! { "Names" => vec![text_string("Visible"), Object::Reference(visible)] },
        "Templates" => dictionary! { "Names" => vec![text_string("Hidden"), Object::Reference(hidden)] },
    });
    fixture.save(directory.path().join("template.pdf")).unwrap();
    let results = run(
        &directory,
        json!([
            {"tool":"doc_open","args":{"path":"template.pdf"}},
            {"tool":"page_template_spawn","args":{"doc":1,"name":"Hidden","at":1}},
            {"tool":"page_template_set_hidden","args":{"doc":1,"name":"Hidden","hidden":false}},
            {"tool":"page_template_set_hidden","args":{"doc":1,"name":"Visible","hidden":true}},
            {"tool":"page_templates","args":{"doc":1}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"page_templates","args":{"doc":1}}
        ]),
    );
    assert_eq!(results[1]["undo"], "Add a page from template Hidden");
    assert_eq!(results[2]["pages"], 3);
    assert_eq!(results[3]["pages"], 2);
    assert_eq!(
        results[4]["templates"],
        json!([
            {"name":"Visible","hidden":true},
            {"name":"Hidden","hidden":false}
        ])
    );
    assert_eq!(widths(&results[5]), [300.0, 300.0]);
    assert_eq!(results[6]["document"]["pages"], 3);
    assert_eq!(
        results[7]["templates"],
        json!([
            {"name":"Hidden","hidden":false},
            {"name":"Visible","hidden":false}
        ])
    );
}

#[test]
fn image_and_text_share_added_indices_and_image_placement_survives_redo() {
    let directory = FixtureDirectory::new();
    let image = image::RgbImage::from_pixel(20, 10, image::Rgb([240, 10, 0]));
    image.save(directory.path().join("tile.png")).unwrap();
    let results = run(
        &directory,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":200,"height":150}},
            {"tool":"page_add_image","args":{"doc":1,"page":1,"path":"tile.png","rect":[10,20,60,50]}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"at":[80,30],"text":"Label"}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72,"hide_added_text":2},"out":"preview.png"}
        ]),
    );
    assert_eq!(results[1]["index"], 1);
    assert_eq!(results[1]["rect"], json!([10.0, 20.0, 60.0, 50.0]));
    assert_eq!(results[2]["index"], 2);
    assert_eq!(results[5]["count"], 0);
    assert_eq!(
        results[7]["images"][0]["rect"],
        json!([10.0, 20.0, 60.0, 50.0])
    );
    let raster = image::open(directory.path().join("preview.png"))
        .unwrap()
        .to_rgb8();
    assert_eq!(*raster.get_pixel(34, 35), image::Rgb([240, 10, 0]));
    assert!(
        (75..130).all(|x| (18..48).all(|y| *raster.get_pixel(x, y) == image::Rgb([255, 255, 255])))
    );
}

#[test]
fn scan_cleanup_changes_raster_pixels_and_camera_crop_changes_page_size() {
    let directory = FixtureDirectory::new();
    let raster = image::RgbImage::from_fn(50, 60, |x, _| {
        if x < 20 {
            image::Rgb([159, 127, 111])
        } else {
            image::Rgb([255, 255, 255])
        }
    });
    raster.save(directory.path().join("scan.png")).unwrap();
    let results = run(
        &directory,
        json!([
            {"tool":"doc_create","args":{"from":"images","paths":["scan.png"]}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"original.png"},
            {"tool":"page_enhance_scan","args":{"doc":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"cleaned.png"},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"page_enhance_camera","args":{
                "doc":1,"page":1,"corners":[10,10,40,10,40,50,10,50],"mode":"original"
            }},
            {"tool":"page_images","args":{"doc":1,"page":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"cropped.png"}
        ]),
    );
    assert_eq!(results[2]["pages_cleaned"], json!([1]));
    assert_eq!(results[2]["images"], 1);
    assert_eq!(results[4]["undone"], "Enhance scanned file");
    assert_eq!(results[5]["detected"], false);
    assert_eq!(results[6]["images"][0]["pixels"], json!([30, 40]));
    let read = |name: &str| image::open(directory.path().join(name)).unwrap().to_rgb8();
    assert_ne!(
        read("original.png").get_pixel(10, 20),
        read("cleaned.png").get_pixel(10, 20)
    );
    let cropped = read("cropped.png");
    assert_eq!(cropped.dimensions(), (30, 40));
    let close = |x, expected: [u8; 3]| {
        cropped
            .get_pixel(x, 10)
            .0
            .into_iter()
            .zip(expected)
            .all(|(actual, expected)| actual.abs_diff(expected) <= 2)
    };
    assert!(close(4, [159, 127, 111]));
    assert!(close(25, [255, 255, 255]));
}

#[test]
fn scan_reports_an_unscanned_blank_page_without_creating_undo_history() {
    let directory = FixtureDirectory::new();
    let results = run(
        &directory,
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"page_enhance_scan","args":{"doc":1}}
        ]),
    );
    assert_eq!(results[1]["images"], 0);
    assert_eq!(results[1]["not_scanned"], json!([1]));
    assert!(results[1]["undo"].is_null());
}
