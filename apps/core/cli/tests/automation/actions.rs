use std::path::Path;
use std::process::Command;

use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::{Document, decode_text_string, dictionary, text_string};
use serde_json::{Value, json};

fn run(directory: &Path, steps: Value) -> Value {
    std::fs::write(directory.join("actions.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args(["run", "--root", ".", "--script", "actions.json", "--report"])
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn applies_a_named_recipe_and_runs_custom_steps_with_safe_numbering() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("invoice.pdf"), one_page_pdf()).unwrap();
    let report = run(
        directory.path(),
        json!([
            {"tool":"action_list","args":{}},
            {"tool":"action_run","args":{"action":"Add Page Numbers","paths":["invoice.pdf"],"folder":"processed"}},
            {"tool":"action_run","args":{"paths":["invoice.pdf","absent.pdf"],"folder":"processed","steps":[
                {"step":"set_title","arg":"Invoice register"},{"step":"add_header","arg":"Accounts"}
            ]}},
            {"tool":"doc_open","args":{"path":"processed/invoice.pdf"}},
            {"tool":"doc_audit_space","args":{"doc":1}},
            {"tool":"doc_open","args":{"path":"processed/invoice (2).pdf"}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert!(
        result(0)["actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["name"] == "Add Page Numbers")
    );
    assert_eq!(result(1)["action"], "Add Page Numbers");
    assert_eq!(result(1)["files"][0]["log"], json!(["Add footer"]));
    assert_eq!(
        result(2)["files"][0]["log"],
        json!(["Set document title", "Add header"])
    );
    assert!(result(2)["files"][1]["error"].is_string());
    assert_eq!(result(6)["title"], "Invoice register");
    let categories = result(4)["categories"].as_array().unwrap();
    assert_eq!(categories.len(), 16);
    assert!(
        categories
            .iter()
            .any(|category| category["category"] == "Content Streams"
                && category["bytes"].as_u64().unwrap() > 0)
    );
    let pdf = Document::load(directory.path().join("processed/invoice.pdf")).unwrap();
    assert!(!pdf.get_page_contents(pdf.get_pages()[&1]).is_empty());
}

#[test]
fn optimizes_to_a_separate_pdf_and_removes_requested_metadata() {
    let directory = FixtureDirectory::new();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let info = pdf.add_object(dictionary! {"Title"=>text_string("Internal file")});
    pdf.trailer.set("Info", info);
    pdf.save(directory.path().join("source.pdf")).unwrap();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"reduced.pdf","discard":["metadata"],"object_streams":false}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"doc_open","args":{"path":"reduced.pdf"}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(1)["object_streams"], false);
    assert_eq!(
        result(1)["discarded"],
        json!([{"category":"metadata","count":1}])
    );
    let output = directory.path().join("reduced.pdf");
    assert_eq!(
        result(1)["bytes_after"].as_u64().unwrap(),
        std::fs::metadata(&output).unwrap().len()
    );
    assert_eq!(result(2)["title"], "Internal file");
    assert_eq!(result(4)["title"], Value::Null);
    let original = Document::load(directory.path().join("source.pdf")).unwrap();
    let info = original
        .dereference(original.trailer.get(b"Info").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    assert_eq!(
        decode_text_string(info.get(b"Title").unwrap()).unwrap(),
        "Internal file"
    );
    assert_eq!(Document::load(output).unwrap().get_pages().len(), 1);
}

#[test]
fn inventories_every_recipe_and_removes_private_data_in_fresh_outputs() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let report = run(
        root,
        json!([
            {"tool":"action_list","args":{}},
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"doc_set_info","args":{"doc":1,"key":"Title","value":"Draft information"}},
            {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","at":[50,60],"contents":"Private annotation"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","name":"draft_field","rect":[50,120,130,150]}},
            {"tool":"form_fill","args":{"doc":1,"values":{"draft_field":"Review code"}}},
            {"tool":"js_set_document_script","args":{"doc":1,"name":"draft_script","script":"console.println('Private script');"}},
            {"tool":"doc_save","args":{"doc":1,"path":"draft.pdf","full":true}},
            {"tool":"action_run","args":{"action":"Prepare for Distribution","paths":["draft.pdf"],"folder":"distribution"}},
            {"tool":"action_run","args":{"action":"Sanitize Documents","paths":["draft.pdf"],"folder":"sanitized"}},
            {"tool":"doc_open","args":{"path":"distribution/draft.pdf"}},
            {"tool":"doc_hidden_info","args":{"doc":2}},
            {"tool":"doc_open","args":{"path":"sanitized/draft.pdf"}},
            {"tool":"doc_hidden_info","args":{"doc":3}},
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"doc_info","args":{"doc":2}},
            {"tool":"doc_info","args":{"doc":3}}
        ]),
    );
    let result = |index: usize| &report["steps"][index]["result"][0];
    let recipe_names = result(0)["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        recipe_names,
        [
            "Prepare for Distribution",
            "Optimize Scanned Documents",
            "Add Page Numbers",
            "Mark as Confidential",
            "Sanitize Documents"
        ]
    );
    assert_eq!(result(0)["steps"].as_array().unwrap().len(), 12);
    assert_eq!(
        result(8)["files"][0]["log"],
        json!([
            "Remove hidden information",
            "Flatten comments",
            "Flatten form fields"
        ])
    );
    assert_eq!(result(9)["files"][0]["log"], json!(["Sanitize document"]));
    for index in [11, 13] {
        for category in result(index)["categories"].as_array().unwrap() {
            if category["category"] != "metadata" {
                assert_eq!(category["count"], 0, "{category}");
            }
        }
    }
    assert_eq!(result(14)["title"], "Draft information");
    assert_eq!(result(15)["title"], Value::Null);
    assert_eq!(result(16)["title"], Value::Null);
    for path in ["distribution/draft.pdf", "sanitized/draft.pdf"] {
        let doc = Document::load(root.join(path)).unwrap();
        assert!(!doc.trailer.has(b"Prev"));
        assert_eq!(doc.get_pages().len(), 1);
    }
}

#[test]
fn applies_script_only_after_opt_in_and_detects_an_empty_page() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("letter.pdf"), one_page_pdf()).unwrap();
    let script = json!([{"step":"run_javascript","arg":"console.println('Batch example');"}]);
    let report = run(
        directory.path(),
        json!([
            {"tool":"action_run","args":{"paths":["letter.pdf"],"folder":"disabled","steps":script}},
            {"tool":"js_enabled","args":{"enabled":true}},
            {"tool":"action_run","args":{"paths":["letter.pdf"],"folder":"enabled","steps":script}},
            {"tool":"action_run","args":{"paths":["letter.pdf"],"folder":"fields","steps":[{"step":"detect_form_fields"}]}}
        ]),
    );
    let file = |index: usize| &report["steps"][index]["result"][0]["files"][0];
    assert!(
        file(0)["error"]
            .as_str()
            .unwrap()
            .contains("JavaScript is turned off")
    );
    assert!(!directory.path().join("disabled/letter.pdf").exists());
    assert_eq!(file(2)["log"], json!(["Run a JavaScript"]));
    assert_eq!(file(3)["log"], json!(["Detect form fields: 0"]));
    for folder in ["enabled", "fields"] {
        let output = Document::load(directory.path().join(folder).join("letter.pdf")).unwrap();
        assert_eq!(output.get_pages().len(), 1);
    }
}

#[test]
fn mobile_optimizer_resamples_a_large_photo_and_reports_size_targets() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let side = 420u32;
    let mut seed = 19u32;
    let photo = image::RgbImage::from_fn(side, side, |_, _| {
        let mut channels = [0; 3];
        for channel in &mut channels {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *channel = (seed >> 24) as u8;
        }
        image::Rgb(channels)
    });
    photo.save(root.join("photo.png")).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"images","paths":["photo.png"],"dpi":300}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"standard.pdf","preset":"standard"}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"mobile.pdf","preset":"mobile","target_bytes":250_000}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"tight.pdf","target_bytes":100}}
        ]),
    );
    let result = |index: usize| &report["steps"][index]["result"][0];
    let w = |path: &str| {
        let pdf = Document::load(root.join(path)).unwrap();
        assert_eq!(pdf.get_pages().len(), 1);
        let image = pdf
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .find(|s| {
                s.dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image")
            })
            .unwrap();
        image.dict.get(b"Width").unwrap().as_i64().unwrap()
    };
    assert_eq!(w("standard.pdf"), 210);
    assert_eq!(w("mobile.pdf"), 134);
    assert!(w("tight.pdf") < 134);
    assert_eq!(result(1)["images_resampled"], 1);
    assert_eq!(result(2)["images_resampled"], 1);
    assert_eq!(result(2)["target_reached"], true);
    assert_eq!(result(2)["attempts"], 1);
    assert_eq!(result(3)["target_reached"], false);
    assert_eq!(result(3)["attempts"], 6);
}

#[test]
fn removes_only_selected_document_structure_settings() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":350,"height":240}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","name":"registered","rect":[20,35,140,57]}},
            {"tool":"form_set_actions","args":{"doc":1,"field":"registered","actions":[{"trigger":"mouse_up","reset":["registered"]},{"trigger":"on_focus","javascript":"console.println('Preview');"}]}},
            {"tool":"doc_save","args":{"doc":1,"path":"form.pdf","full":true}}
        ]),
    );
    let mut fixture = Document::load(root.join("form.pdf")).unwrap();
    fixture.catalog_mut().unwrap().set(
        "ViewerPreferences",
        dictionary! {"PrintScaling"=>"None","HideToolbar"=>true},
    );
    fixture.save(root.join("form.pdf")).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"form.pdf"}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"prepared.pdf","discard_form_actions":true,"discard_print_settings":true}},
            {"tool":"doc_open","args":{"path":"prepared.pdf"}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"form_actions","args":{"doc":2,"field":"registered"}}
        ]),
    );
    let result = |index: usize| &report["steps"][index]["result"][0];
    assert!(result(1)["form_actions"].as_u64().unwrap_or_default() > 0);
    assert!(result(1)["print_settings"].as_u64().unwrap_or_default() > 0);
    assert_eq!(result(3)["fields"][0]["name"], "registered");
    assert_eq!(
        result(4)["actions"],
        json!([{"trigger":"on_focus","javascript":"console.println('Preview');"}])
    );
    let package = Document::load(root.join("prepared.pdf")).unwrap();
    let catalog = package.catalog().unwrap();
    let preferences = catalog
        .get_deref(b"ViewerPreferences", &package)
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(preferences.get(b"HideToolbar").unwrap().as_bool().unwrap());
    assert!(!preferences.has(b"PrintScaling"));
}

#[test]
fn optimizes_a_scan_or_reports_that_the_default_ocr_provider_is_unavailable() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let report = run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","height":135,"width":300}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Harbor inventory","at":[20,40],"size":28}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":150},"out":"scan.png"},
            {"tool":"doc_create","args":{"from":"images","paths":["scan.png"],"dpi":150}},
            {"tool":"doc_save","args":{"doc":2,"path":"shipment.pdf","full":true}},
            {"tool":"action_run","args":{"action":"Optimize Scanned Documents","paths":["shipment.pdf"],"folder":"searchable"}}
        ]),
    );
    let item = &report["steps"][5]["result"][0]["files"][0];
    if let Some(error) = item["error"].as_str() {
        assert!(error.starts_with("Recognize text:"), "{error}");
        assert!(
            error.contains("unavailable") || error.contains("No text recognition models"),
            "{error}"
        );
        if std::env::var_os("SKAF_VERIFY_CANDIDATE").is_some() {
            panic!("the candidate's default OCR provider failed: {error}");
        }
        assert!(!root.join("searchable/shipment.pdf").exists());
    } else {
        let pdf = Document::load(root.join("searchable/shipment.pdf")).unwrap();
        let text = pdf.extract_text(&[1]).unwrap();
        assert!(text.contains("Harbor"), "{text}");
        assert!(text.contains("inventory"), "{text}");
    }
}

#[test]
fn optimizer_removes_broken_and_external_links_and_unused_destinations() {
    use lopdf::Object;
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let destination = vec![Object::Reference(page), "Fit".into()];
    pdf.catalog_mut().unwrap().set(
        "Names",
        dictionary! {"Dests"=>dictionary! {
        "Names"=>vec![text_string("first"),Object::Array(destination.clone()),
                text_string("unused"),Object::Array(destination)]}},
    );
    pdf.catalog_mut().unwrap().set(
        "PieceInfo",
        dictionary! {"SearchINDEX"=>dictionary!{"Private"=>text_string("empty")},
        "OtherApp"=>dictionary!{"Private"=>text_string("preserved")}},
    );
    let outlines = pdf.new_object_id();
    let bookmark = pdf.add_object(dictionary! {"Title"=>text_string("Proof"),
        "Parent"=>outlines,"A"=>dictionary!{"S"=>"GoToR","F"=>text_string("proof.pdf"),"D"=>vec![0.into(),"Fit".into()]}});
    pdf.set_object(
        outlines,
        dictionary! {"Type"=>"Outlines","First"=>bookmark,"Last"=>bookmark,"Count"=>1},
    );
    pdf.catalog_mut().unwrap().set("Outlines", outlines);
    let mut annotations = Vec::<Object>::new();
    for annotation in [
        dictionary! {"Dest"=>text_string("first")},
        dictionary! {"Dest"=>text_string("missing")},
        dictionary! {"A"=>dictionary!{"S"=>"URI","URI"=>text_string("https://example.invalid/")}},
        dictionary! {"A"=>dictionary!{"S"=>"GoToR","F"=>text_string("proof.pdf"),"D"=>vec![0.into(),"Fit".into()]}},
    ] {
        let mut annotation = annotation;
        annotation.set("Type", "Annot");
        annotation.set("Subtype", "Link");
        annotation.set("Rect", vec![20.into(), 20.into(), 50.into(), 50.into()]);
        annotations.push(Object::Reference(pdf.add_object(annotation)));
    }
    pdf.get_dictionary_mut(page)
        .unwrap()
        .set("Annots", annotations);
    pdf.save(root.join("source.pdf")).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"reduced.pdf","object_streams":false,"discard_external_refs":true,"discard_search_index":true}}
        ]),
    );
    let result = &report["steps"][1]["result"][0];
    assert_eq!(result["external_links"], 1);
    assert_eq!(result["invalid_links"], 1);
    assert_eq!(result["unreferenced_dests"], 1);
    assert_eq!(result["external_bookmarks"], 1);
    assert_eq!(result["search_indexes"], 1);
    let cleaned = Document::load(root.join("reduced.pdf")).unwrap();
    assert_eq!(
        cleaned
            .get_page_annotations(cleaned.get_pages()[&1])
            .unwrap()
            .len(),
        2
    );
    let catalog = cleaned.catalog().unwrap();
    let pieces = catalog
        .get_deref(b"PieceInfo", &cleaned)
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(pieces.has(b"OtherApp") && !pieces.has(b"SearchINDEX"));
    let outlines = catalog
        .get_deref(b"Outlines", &cleaned)
        .unwrap()
        .as_dict()
        .unwrap();
    let bookmark = outlines
        .get_deref(b"First", &cleaned)
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(
        decode_text_string(bookmark.get(b"Title").unwrap()).unwrap(),
        "Proof"
    );
    assert!(!bookmark.has(b"A"));
    let source = Document::load(root.join("source.pdf")).unwrap();
    assert_eq!(
        source
            .get_page_annotations(source.get_pages()[&1])
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn optimizer_uses_the_largest_image_scale_across_nested_forms() {
    use lopdf::{Object, Stream};
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let side = 480;
    let mut state = 237u32;
    let rgb = (0..side * side * 3)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect::<Vec<_>>();
    let image = pdf.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject", "Subtype"=>"Image","ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8,
            "Width"=>side,"Height"=>side
        },
        rgb,
    ));
    let form = pdf.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),1.into(),1.into()],
            "Resources"=>dictionary!{"XObject"=>dictionary!{"Pixels"=>image}},
            "Matrix"=>vec![2.into(),0.into(),0.into(),2.into(),0.into(),0.into()]
        },
        b"/Pixels Do".to_vec(),
    ));
    let unused = pdf.add_object(Stream::new(dictionary!{
        "Type"=>"XObject","Subtype"=>"Image","Width"=>1,"Height"=>1,"BitsPerComponent"=>8,"ColorSpace"=>"DeviceGray"
    },vec![99]));
    let page_content = pdf.add_object(Stream::new(
        dictionary! {},
        b"q 18 0 0 18 50 50 cm /Picture Do Q q 36 0 0 36 150 150 cm /Picture Do Q".to_vec(),
    ));
    let page_dict = pdf.get_dictionary_mut(page).unwrap();
    page_dict.set("Contents", page_content);
    page_dict.set(
        "Resources",
        dictionary! {"XObject"=>dictionary!{"Picture"=>form,"Unused"=>unused}},
    );
    pdf.save(root.join("source.pdf")).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"reduced.pdf","preset":"mobile"}}
        ]),
    );
    assert_eq!(report["steps"][1]["result"][0]["unused_xobjects"], 1);
    assert_eq!(report["steps"][1]["result"][0]["images_resampled"], 1);
    let optimized = Document::load(root.join("reduced.pdf")).unwrap();
    let image = optimized
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .unwrap();
    assert_eq!(image.dict.get(b"Width").unwrap().as_i64().unwrap(), 96);
}

#[test]
fn optimizer_rejoins_adjacent_image_strips_in_sample_order() {
    use lopdf::Stream;
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let mut images = lopdf::Dictionary::new();
    for (index, color) in [
        [230, 22, 30],
        [23, 222, 45],
        [12, 39, 203],
        [13, 18, 20],
        [80, 100, 21],
        [56, 81, 99],
        [67, 75, 21],
        [91, 122, 81],
    ]
    .into_iter()
    .enumerate()
    {
        let raster = color.repeat(400 * 40);
        let mut stream = Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image",
            "ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8,"Width"=>400,"Height"=>40},
            raster,
        );
        stream.compress().unwrap();
        let id = pdf.add_object(stream);
        images.set(format!("Part{index}"), id);
    }
    let strip_paints = (0..8)
        .map(|n| format!("q 400 0 0 40 50 {} cm /Part{n} Do Q\n", 370 - 40 * n))
        .collect::<String>();
    let content = pdf.add_object(Stream::new(dictionary! {}, strip_paints.into_bytes()));
    let page_dict = pdf.get_dictionary_mut(page).unwrap();
    page_dict.set("Resources", dictionary! {"XObject"=>images});
    page_dict.set("Contents", content);
    pdf.save(root.join("source.pdf")).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_optimize","args":{"doc":1,"path":"out.pdf","merge_fragments":true,"color":{"compression":"zip"}}}
        ]),
    );
    let result = &report["steps"][1]["result"][0];
    assert_eq!(result["merged_images"], 1, "{result}");
    assert_eq!(result["fragments_merged"], 8);
    let pdf = Document::load(root.join("out.pdf")).unwrap();
    let picture = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|o| o.dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image"))
        .unwrap();
    let samples = picture.get_plain_content().unwrap();
    assert_eq!(samples.len(), 400 * 320 * 3);
    assert_eq!(&samples[0..3], &[230, 22, 30]);
    assert_eq!(&samples[400 * 40 * 3..400 * 40 * 3 + 3], &[23, 222, 45]);
    assert_eq!(&samples[400 * 80 * 3..400 * 80 * 3 + 3], &[12, 39, 203]);
}
