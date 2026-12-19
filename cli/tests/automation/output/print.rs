use std::{path::Path, process::Command};

use lopdf::{Document, Object};
use serde_json::{Value, json};

fn run(dir: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(dir.join("print.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(dir)
        .args(["run", "--script", "print.json", "--report"])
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
        .map(|step| step["result"][0].clone())
        .collect()
}

fn sizes(pdf: &Document) -> Vec<[f32; 2]> {
    pdf.get_pages()
        .into_values()
        .map(|id| {
            let page = pdf.get_dictionary(id).unwrap();
            let values = page.get(b"MediaBox").and_then(Object::as_array).unwrap();
            [values[2].as_float().unwrap(), values[3].as_float().unwrap()]
        })
        .collect()
}

#[test]
fn print_to_file_filters_source_pages_and_places_vectors_on_one_landscape_sheet() {
    let dir = tempfile::tempdir().unwrap();
    let values = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"page_insert_blank","args":{"doc":1,"at":2}},
            {"tool":"page_insert_blank","args":{"doc":1,"at":3}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Front","at":[30,34]}},
            {"tool":"page_add_text","args":{"doc":1,"page":3,"text":"Back","at":[30,34]}},
            {"tool":"doc_print","args":{"doc":1,"path":"print.pdf","layout":"multiple","per_sheet":2,"pages":"1-","subset":"odd","reverse":true,"border":true}}
        ]),
    );
    assert_eq!(values[5]["pages"], 2);
    assert_eq!(values[5]["sheets"], 1);
    let printed = Document::load(dir.path().join("print.pdf")).unwrap();
    assert_eq!(sizes(&printed), vec![[792., 612.]]);
    let sheet = printed.get_page_content(printed.get_pages()[&1]);
    let ops = lopdf::content::Content::decode(&sheet).unwrap().operations;
    assert_eq!(ops.iter().filter(|op| op.operator == "Do").count(), 2);
}

#[test]
fn print_booklet_includes_blank_sides_and_poster_reuses_one_source_per_tile() {
    let dir = tempfile::tempdir().unwrap();
    let values = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Plan","at":[50,60]}},
            {"tool":"doc_print","args":{"doc":1,"path":"booklet.pdf","layout":"booklet"}},
            {"tool":"doc_print","args":{"doc":1,"path":"poster.pdf","layout":"poster","scale":200,"overlap":10}}
        ]),
    );
    assert_eq!(values[2]["sheets"], 2);
    assert_eq!(values[3]["sheets"], 9);
    let booklet = Document::load(dir.path().join("booklet.pdf")).unwrap();
    assert_eq!(sizes(&booklet), vec![[792., 612.]; 2]);
    let poster = Document::load(dir.path().join("poster.pdf")).unwrap();
    assert_eq!(sizes(&poster), vec![[612., 792.]; 9]);
}

#[test]
fn print_modes_render_the_document_and_keep_the_session_editable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let profile = moxcms::ColorProfile::new_srgb().encode().unwrap();
    std::fs::write(root.join("test.icc"), profile).unwrap();
    let values = run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":240,"height":144}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Proof","at":[30,40],"size":24}},
            {"tool":"doc_print","args":{"doc":1,"path":"image.pdf","as_image":true,"dpi":72}},
            {"tool":"doc_print","args":{"doc":1,"path":"black.pdf","black_only":true,"dpi":72}},
            {"tool":"doc_print","args":{"doc":1,"path":"gray.pdf","grayscale":true}},
            {"tool":"doc_print","args":{"doc":1,"path":"marks.pdf","marks":["all"],"marks_weight":0.5}},
            {"tool":"doc_print","args":{"doc":1,"path":"icc.pdf","color_management":"app","color_profile":"test.icc","dpi":72,"rendering_intent":"relative"}},
            {"tool":"doc_save","args":{"doc":1,"path":"source.pdf","full":true}}
        ]),
    );
    for (i, name) in ["image", "black", "gray", "marks", "icc"]
        .iter()
        .enumerate()
    {
        assert_eq!(values[i + 2]["sheets"], 1);
        let pdf = Document::load(root.join(format!("{name}.pdf"))).unwrap();
        let images = pdf
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
            .collect::<Vec<_>>();
        if matches!(*name, "gray" | "marks") {
            assert!(images.is_empty());
            if *name == "marks" {
                assert!(
                    pdf.objects
                        .values()
                        .filter_map(|o| o.as_stream().ok())
                        .any(|s| s
                            .get_plain_content()
                            .is_ok_and(|b| b.windows(3).any(|w| w == b" re")))
                );
            }
        } else {
            assert_eq!(images.len(), 1);
            let picture = images[0];
            assert_eq!(picture.dict.get(b"Width").unwrap().as_i64().unwrap(), 240);
            assert_eq!(picture.dict.get(b"Height").unwrap().as_i64().unwrap(), 144);
            let bytes = picture.get_plain_content().unwrap();
            assert!(bytes.contains(&0) && bytes.contains(&255));
            if *name == "black" {
                assert!(bytes.iter().all(|&b| b == 0 || b == 255));
            }
            assert!(!pdf.objects.values().any(|o| {
                o.as_dict()
                    .is_ok_and(|d| d.get(b"Type").and_then(Object::as_name).ok() == Some(b"Font"))
            }));
        }
    }
    let source = Document::load(root.join("source.pdf")).unwrap();
    assert_eq!(sizes(&source), vec![[240., 144.]]);
    assert!(source.extract_text(&[1]).unwrap().contains("Proof"));
}

#[test]
fn black_point_compensation_preserves_shadows_and_respects_absolute_intent() {
    use lopdf::{Stream, dictionary};
    use moxcms::{ColorProfile, ToneReprCurve};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut source = Document::with_version("1.7");
    let pages = source.new_object_id();
    let patches = source.add_object(Stream::new(
        dictionary! {},
        b"0.125 g 0 0 16 16 re f 0.25 g 16 0 16 16 re f 1 g 32 0 16 16 re f".to_vec(),
    ));
    let page = source.add_object(dictionary! {
        "Type"=>"Page", "Parent"=>pages, "Resources"=>dictionary! {},
        "MediaBox"=>vec![0.into(), 0.into(), 48.into(), 16.into()], "Contents"=>patches,
    });
    source.set_object(
        pages,
        dictionary! {
            "Type"=>"Pages", "Count"=>1, "Kids"=>vec![Object::Reference(page)],
        },
    );
    let catalog = source.add_object(dictionary! {"Type"=>"Catalog", "Pages"=>pages});
    source.trailer.set("Root", catalog);
    source.save(root.join("source.pdf")).unwrap();

    let mut profile = ColorProfile::new_srgb();
    profile.cicp = None;
    let raised = ToneReprCurve::Lut(
        (0..=255)
            .map(|sample| {
                ((0.1 + 0.9 * (f64::from(sample) / 255.).powf(2.2)) * 65535.).round() as u16
            })
            .collect(),
    );
    profile.red_trc = Some(raised.clone());
    profile.green_trc = Some(raised.clone());
    profile.blue_trc = Some(raised);
    std::fs::write(root.join("raised.icc"), profile.encode().unwrap()).unwrap();

    let mut steps = vec![json!({"tool":"doc_open", "args":{"path":"source.pdf"}})];
    let intents = ["relative", "absolute", "perceptual", "saturation"];
    for intent in intents {
        for compensate in [false, true] {
            steps.push(json!({"tool":"doc_print", "args":{
                "doc":1, "path":format!("{intent}-{compensate}.pdf"), "dpi":72,
                "color_management":"app", "color_profile":"raised.icc",
                "rendering_intent":intent, "black_point_compensation":compensate,
            }}));
        }
    }
    let result = run(root, json!(steps));
    assert!(result[1..].iter().all(|row| row["sheets"] == 1));
    let pixels = |intent, compensate| {
        let print = Document::load(root.join(format!("{intent}-{compensate}.pdf"))).unwrap();
        let image = print
            .objects
            .values()
            .filter_map(|object| object.as_stream().ok())
            .find(|stream| {
                stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
            })
            .unwrap();
        let data = image.get_plain_content().unwrap();
        assert_eq!(data.len(), 48 * 16 * 3);
        [8, 24, 40].map(|x| data[x * 3])
    };
    for intent in intents {
        let [first, second, white] = pixels(intent, true);
        if intent == "absolute" {
            assert_eq!([first, second, white], pixels(intent, false));
        } else {
            let [unmapped_first, unmapped_second, _] = pixels(intent, false);
            assert!(first > unmapped_first + 10);
            assert!(second > unmapped_second + 20 && second > first + 10);
            assert!(white >= 250);
        }
    }
}
