use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn fixture(path: &Path) {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let tint=pdf.add_object(dictionary! {"FunctionType"=>2,"Domain"=>vec![0.into(),1.into()],
        "C0"=>vec![0.into(),0.into(),0.into(),0.into()],"C1"=>vec![1.into(),0.into(),0.2.into(),0.into()],"N"=>1});
    let spot = pdf.add_object(vec![
        Object::Name(b"Separation".to_vec()),
        Object::Name(b"Mooring Blue".to_vec()),
        Object::Name(b"DeviceCMYK".to_vec()),
        Object::Reference(tint),
    ]);
    let stream=pdf.add_object(Stream::new(dictionary!{},b"0 w 25 20 m 90 20 l S\n0.1 w 25 40 m 100 40 l S\n        0.5 w 25 60 m 110 60 l S\n/Plate cs 0.75 scn 25 80 50 10 re f\n0.8 0.1 0.2 rg 25 115 30 8 re f\n".to_vec()));
    let page = pdf.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>stream,
        "MediaBox"=>vec![0.into(),0.into(),250.into(),180.into()],
        "TrimBox"=>vec![12.into(),10.into(),238.into(),170.into()],
        "BleedBox"=>vec![10.into(),8.into(),240.into(),172.into()],
        "Resources"=>dictionary!{"ColorSpace"=>dictionary!{"Plate"=>spot}}},
    );
    pdf.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]}.into(),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", root);
    pdf.save(path).unwrap();
}

fn run(p: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(p.join("steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .current_dir(p)
        .args(["run", "--script", "steps.json", "--report"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            assert_eq!(step["status"], "ok", "{step}");
            step["result"][0].clone()
        })
        .collect()
}

#[test]
fn inspects_ink_geometry_and_repairs_thin_strokes() {
    let p = tempfile::tempdir().unwrap();
    fixture(&p.path().join("plate.pdf"));
    let steps = run(
        p.path(),
        json!([
            {"tool":"doc_open","args":{"path":"plate.pdf"}},
            {"tool":"print_inks","args":{"doc":1}},
            {"tool":"print_readiness","args":{"doc":1}},
            {"tool":"doc_fix_hairlines","args":{"doc":1}},
            {"tool":"doc_fix_hairlines","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_rename_ink","args":{"doc":1,"from":"Mooring#20Blue","to":"Dock Red"}},
            {"tool":"print_inks","args":{"doc":1}},
            {"tool":"doc_printer_marks","args":{"doc":1,"trim":true,"bleed":false,"registration":false,"color_bars":false,"page_info":true,"label":"Dock proofs","date":"2026-12-05"}},
            {"tool":"doc_save","args":{"doc":1,"path":"marked.pdf","full":true}},
            {"tool":"doc_remove_marks","args":{"doc":1,"kind":"printer_marks"}},
            {"tool":"doc_save","args":{"doc":1,"path":"clean.pdf","full":true}}
        ]),
    );
    assert_eq!(
        steps[1],
        json!({"complete":true,"dropped":0,"inks":[
            {"name":"Mooring Blue","process":false,"alternates":["DeviceCMYK"],"pages":[1]}
        ]})
    );
    assert_eq!(steps[2]["pages"][0]["trim_set"], true);
    let bleed = steps[2]["pages"][0]["bleed_margin_mm"][0].as_f64().unwrap();
    assert!((bleed - 2. * 25.4 / 72.).abs() < 0.001);
    assert_eq!(steps[2]["findings"][0]["id"], "page-bleed");
    assert_eq!(steps[3]["fixed"], 2);
    assert_eq!(steps[3]["pages"], 1);
    assert_eq!(steps[4]["fixed"], 0);
    assert_eq!(steps[6]["spaces"], 1);
    assert_eq!(steps[7]["inks"][0]["name"], "Dock Red");
    let with_marks = Document::load(p.path().join("marked.pdf"))
        .unwrap()
        .extract_text(&[1])
        .unwrap();
    let clean = Document::load(p.path().join("clean.pdf"))
        .unwrap()
        .extract_text(&[1])
        .unwrap();
    assert!(with_marks.contains("Dock proofs"));
    assert!(!clean.contains("Dock proofs"));
}

#[test]
fn converts_device_and_selected_spot_paints() {
    let p = tempfile::tempdir().unwrap();
    fixture(&p.path().join("plate.pdf"));
    let steps = run(
        p.path(),
        json!([
            {"tool":"doc_open","args":{"path":"plate.pdf"}},
            {"tool":"doc_open","args":{"path":"plate.pdf"}},
            {"tool":"doc_convert_spots","args":{"doc":1,"inks":["Mooring#20Blue"]}},
            {"tool":"doc_convert_colours","args":{"doc":2,"to":"gray"}},
            {"tool":"doc_save","args":{"doc":1,"path":"cmyk.pdf","full":true}},
            {"tool":"doc_save","args":{"doc":2,"path":"grayscale.pdf","full":true}}
        ]),
    );
    assert_eq!(steps[2]["paints"], 2);
    assert_eq!(steps[2]["spaces"], 1);
    assert_eq!(steps[2]["refused"], json!([]));
    assert_eq!(steps[3]["colours"], 3);
    assert_eq!(steps[3]["pages"], 1);
    for (path, operator) in [("cmyk.pdf", "k"), ("grayscale.pdf", "g")] {
        let pdf = Document::load(p.path().join(path)).unwrap();
        let operations =
            lopdf::content::Content::decode(&pdf.get_page_content(pdf.get_pages()[&1]))
                .unwrap()
                .operations;
        assert!(
            operations
                .iter()
                .filter(|op| op.operator == operator)
                .count()
                >= 2
        );
        assert!(!operations.iter().any(|op| op.operator == "scn"));
    }
}
