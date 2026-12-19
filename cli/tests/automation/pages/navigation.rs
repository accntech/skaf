use std::path::Path;
use std::process::Command;

use lopdf::{Document, Object, Stream, dictionary, text_string};
use serde_json::{Value, json};

fn navigation_pdf(path: &Path) {
    let mut pdf = Document::with_version("1.4");
    let catalog = pdf.new_object_id();
    let page_tree = pdf.new_object_id();
    let map = pdf.new_object_id();
    let portrait = pdf.new_object_id();
    let branches = pdf.new_object_id();
    let entry = pdf.new_object_id();
    let nested = pdf.new_object_id();
    let peer = pdf.new_object_id();
    let web = pdf.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![10.into(), 18.into(), 26.into(), 24.into()],
        "QuadPoints" => vec![11.into(), 19.into(), 21.into(), 19.into(), 11.into(), 22.into(), 21.into(), 22.into()],
        "A" => dictionary! {"S" => "URI", "URI" => text_string("map.html")},
    });
    let jump = pdf.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![21.into(), 29.into(), 31.into(), 36.into()],
        "Dest" => vec![Object::Reference(portrait), Object::Name(b"XYZ".to_vec()), 19.into(), Object::Null, 1.5_f32.into()],
    });
    pdf.set_object(catalog, dictionary! {
        "Type" => "Catalog", "Pages" => page_tree, "Outlines" => branches,
        "URI" => dictionary! {"Base" => text_string("https://example.net/guide/")},
        "Names" => dictionary! {
            "Templates" => dictionary! {"Names" => vec![text_string("Worksheet"), Object::Reference(portrait)]},
            "Pages" => dictionary! {"Names" => vec![text_string("Map"), Object::Reference(map)]},
        },
    });
    pdf.set_object(
        page_tree,
        dictionary! {
            "Type" => "Pages", "Count" => 2,
            "Kids" => vec![Object::Reference(map), Object::Reference(portrait)],
            "MediaBox" => vec![0.into(),0.into(),150.into(),90.into()],
        },
    );
    let raster = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        },
        vec![70, 90, 110],
    ));
    let form = pdf.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 25.into(), 10.into()],
        "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 2.into(), 4.into()],
    }, b"0 0 25 10 re f".to_vec()));
    let drawing = pdf.add_object(Stream::new(
        lopdf::Dictionary::new(),
        b"q /Opacity gs 60 0 0 40 120 60 cm /Tile Do Q q 2 0 0 3 10 12 cm /Legend Do Q".to_vec(),
    ));
    pdf.set_object(
        map,
        dictionary! {
            "Type" => "Page", "Parent" => page_tree,
            "Annots" => vec![Object::Reference(web)],
            "Contents" => drawing,
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Tile" => raster, "Legend" => form },
                "ExtGState" => dictionary! { "Opacity" => dictionary! {"ca" => 0.5_f32} },
            },
        },
    );
    let note = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(),0.into(),5.into(),5.into()] });
    pdf.set_object(
        portrait,
        dictionary! {
            "Type" => "Page", "Parent" => page_tree, "Rotate" => 90,
            "Annots" => vec![Object::Reference(note),Object::Reference(jump)],
        },
    );
    pdf.set_object(
        branches,
        dictionary! {"Type" => "Outlines", "First" => entry, "Last" => peer, "Count" => 3},
    );
    pdf.set_object(entry, dictionary! {
        "Title" => text_string("Read first"), "Parent" => branches, "First" => nested, "Last" => nested, "Next" => peer, "Count" => 1,
        "Dest" => vec![Object::Reference(map), Object::Name(b"XYZ".to_vec()), 4.into(),28.into(),1.25_f32.into()],
        "F" => 3, "C" => vec![0.25_f32.into(),0.5_f32.into(),0.75_f32.into()],
    });
    pdf.set_object(
        nested,
        dictionary! {
            "Title" => text_string("Worksheet"), "Parent" => entry,
            "Dest" => vec![Object::Reference(portrait), Object::Name(b"Fit".to_vec())],
        },
    );
    pdf.set_object(
        peer,
        dictionary! {
            "Title" => text_string("Map"), "Parent" => branches, "Prev" => entry,
            "A" => dictionary! {"S" => "URI", "URI" => text_string("https://example.net/map")},
        },
    );
    pdf.trailer.set("Root", catalog);
    pdf.save(path).unwrap();
}

fn run(script: Value) -> Vec<Value> {
    let directory = tempfile::tempdir().unwrap();
    navigation_pdf(&directory.path().join("atlas.pdf"));
    let script_path = directory.path().join("tasks.json");
    let mut calls = vec![json!({"tool":"doc_open","args":{"path":"atlas.pdf"}})];
    calls.extend(script.as_array().unwrap().iter().cloned());
    std::fs::write(&script_path, serde_json::to_vec(&calls).unwrap()).unwrap();
    let run = Command::new(crate::support::program())
        .current_dir(directory.path())
        .args(["run", "--script", "tasks.json", "--report"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    serde_json::from_slice::<Value>(&run.stdout).unwrap()["steps"]
        .as_array()
        .unwrap()
        .iter()
        .skip(1)
        .map(|step| step["result"][0].clone())
        .collect()
}

#[test]
fn outlines_preserve_paths_style_and_nesting_across_pages() {
    let results = run(json!([
        {"tool":"bookmark_list","args":{"doc":1}},
        {"tool":"bookmark_list","args":{"doc":1,"offset":1,"limit":1}},
        {"tool":"bookmark_list","args":{"doc":1,"offset":2,"limit":1}},
    ]));
    let outline = &results[0]["bookmarks"];
    assert_eq!(outline[0]["children"][0]["path"], json!([1, 1]));
    assert_eq!(outline[0]["children"][0]["page"], 2);
    assert_eq!(outline[0]["open"], true);
    assert_eq!(outline[0]["italic"], true);
    assert_eq!(outline[0]["bold"], true);
    assert_eq!(outline[0]["color"], json!([0.25, 0.5, 0.75]));
    assert_eq!(
        outline[0]["destination"],
        json!({"fit":"XYZ","left":4.0,"top":62.0,"zoom":1.25})
    );
    assert_eq!(results[1]["bookmarks"][0]["title"], "Worksheet");
    assert_eq!(results[1]["next"], 2);
    assert_eq!(results[2]["bookmarks"][0]["page"], Value::Null);
    assert_eq!(results[2]["next"], Value::Null);
}

#[test]
fn link_rectangles_use_display_coordinates_and_resolve_relative_uris() {
    let results = run(json!([{"tool":"link_list","args":{"doc":1}}]));
    let links = &results[0]["links"];
    assert_eq!(results[0]["count"], 2);
    assert_eq!(
        links[0]["resolved_url"],
        "https://example.net/guide/map.html"
    );
    assert_eq!(links[0]["rect"], json!([10.0, 66.0, 26.0, 72.0]));
    assert_eq!(links[0]["active_areas"], json!([[11.0, 68.0, 21.0, 71.0]]));
    assert_eq!(links[1]["index"], 2);
    assert_eq!(links[1]["to_page"], 2);
    assert_eq!(links[1]["rect"], json!([29.0, 21.0, 36.0, 31.0]));
    assert_eq!(
        links[1]["destination"],
        json!({"fit":"XYZ","left":null,"top":19.0,"zoom":1.5})
    );
}

#[test]
fn page_template_listing_preserves_hidden_and_visible_groups() {
    let results = run(json!([{"tool":"page_templates","args":{"doc":1}}]));
    assert_eq!(
        results[0],
        json!({"templates":[{"hidden":true,"name":"Worksheet"},{"hidden":false,"name":"Map"}]})
    );
}

#[test]
fn page_images_reports_draw_order_transforms_opacity_and_page_clipping() {
    let results = run(json!([{"tool":"page_images","args":{"doc":1,"page":1}}]));
    assert_eq!(
        results[0],
        json!({"page":1,"count":2,"images":[
            {"image":1,"kind":"image","name":"Tile","pixels":[1,1],"opacity":0.5,
                "rect":[120.0,-10.0,180.0,30.0],"visible_rect":[120.0,0.0,150.0,30.0],"has_editor_crop":false},
            {"image":2,"kind":"form","name":"Legend","pixels":[0,0],"opacity":1.0,
                "rect":[14.0,36.0,64.0,66.0],"visible_rect":[14.0,36.0,64.0,66.0],"has_editor_crop":false}
        ]})
    );
}
