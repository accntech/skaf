use lopdf::{Document, Object, Stream, dictionary, text_string};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

struct Fixture {
    paragraph: u32,
    figure: u32,
    table: u32,
}

fn fixture(path: &Path) -> Fixture {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let root = pdf.new_object_id();
    let page = pdf.new_object_id();
    let paragraph = pdf.add_object(dictionary! {
        "Type"=>"StructElem","S"=>"P","P"=>root,"Pg"=>page,"K"=>0
    });
    let figure = pdf.add_object(dictionary! {
        "Type"=>"StructElem","S"=>"Figure","P"=>root,"Pg"=>page,"K"=>1
    });
    let table = pdf.add_object(dictionary! {
        "Type"=>"StructElem","S"=>"Table","P"=>root,"Pg"=>page,
        "A"=>vec![Object::Dictionary(dictionary!{"O"=>"Table","Summary"=>text_string("Dispatch dates")}),
            Object::Dictionary(dictionary!{"O"=>"Layout","Placement"=>"Block"})]
    });
    let font = pdf.add_object(dictionary! {
        "Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"
    });
    let stream = pdf.add_object(Stream::new(
        dictionary! {},
        b"/P <</MCID 0>> BDC BT /F1 12 Tf 24 130 Td (Dispatch dates) Tj ET EMC\n          /Figure <</MCID 1>> BDC 15 20 45 10 re f EMC\n          BT /F1 8 Tf 24 45 Td (Registration dots) Tj ET\n          90 18 20 2 re f\n"
            .to_vec(),
    ));
    pdf.objects.insert(
        page,
        dictionary! {
            "Type"=>"Page","Parent"=>pages,"StructParents"=>0,"Contents"=>stream,
            "MediaBox"=>vec![0.into(),0.into(),220.into(),160.into()],
            "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font}}
        }
        .into(),
    );
    pdf.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]}.into(),
    );
    let parents = pdf.add_object(
        dictionary! {"Nums"=>vec![0.into(),Object::Array(vec![paragraph.into(),figure.into()])]},
    );
    pdf.objects.insert(
        root,
        dictionary! {"Type"=>"StructTreeRoot","ParentTree"=>parents,"ParentTreeNextKey"=>1,
        "K"=>vec![Object::Reference(paragraph),Object::Reference(figure),Object::Reference(table)]}
        .into(),
    );
    let catalog = pdf.add_object(dictionary! {
        "Type"=>"Catalog","Pages"=>pages,"StructTreeRoot"=>root,"MarkInfo"=>dictionary!{"Marked"=>true}
    });
    pdf.trailer.set("Root", catalog);
    pdf.save(path).unwrap();
    Fixture {
        paragraph: paragraph.0,
        figure: figure.0,
        table: table.0,
    }
}

fn run(directory: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(directory.join("steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .current_dir(directory)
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
fn edits_structure_and_metadata_with_undo_and_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        paragraph,
        figure,
        table,
    } = fixture(&dir.path().join("dispatch.pdf"));
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"dispatch.pdf"}},
            {"tool":"accessibility_tag_content","args":{"doc":1,"object":paragraph,"generation":0}},
            {"tool":"accessibility_set_alt","args":{"doc":1,"figure":figure,"alt":"Schedule bar"}},
            {"tool":"accessibility_set_tag_property","args":{"doc":1,"object":table,"generation":0,"property":"summary","value":"Dispatch dates and destinations"}},
            {"tool":"accessibility_move_tag","args":{"doc":1,"object":figure,"generation":0,"anchor":paragraph,"anchor_generation":0,"placement":"before"}},
            {"tool":"accessibility_layout_table_to_blocks","args":{"doc":1,"object":table,"generation":0}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"accessibility_tags","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"accessibility_fix","args":{"doc":1,"rule":"primary-language","value":"en-GB"}},
            {"tool":"accessibility_fix","args":{"doc":1,"rule":"title","value":"Weekly dispatch"}},
            {"tool":"accessibility_fix","args":{"doc":1,"rule":"tab-order"}},
            {"tool":"doc_save","args":{"doc":1,"path":"edited.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"edited.pdf"}},
            {"tool":"accessibility_tags","args":{"doc":2}},
            {"tool":"accessibility_check","args":{"doc":2,"rules":["primary-language","title","tab-order"]}}
        ]),
    );
    assert_eq!(
        result[1],
        json!({"count":1,"content":[{"page":1,"mcid":0,"text":"Dispatch dates"}]})
    );
    assert_eq!(result[2]["figures"][0]["alt"], "Schedule bar");
    assert_eq!(
        result[3]["tags"][2]["summary"],
        "Dispatch dates and destinations"
    );
    assert_eq!(result[4]["tags"][0]["type"], "Figure");
    assert_eq!(result[5]["tags"][2]["type"], "Div");
    assert_eq!(result[5]["tags"][2]["summary"], Value::Null);
    assert_eq!(result[7]["tags"][2]["type"], "Table");
    assert_eq!(
        result[7]["tags"][2]["summary"],
        "Dispatch dates and destinations"
    );
    assert_eq!(result[14]["tags"][0]["type"], "Figure");
    assert_eq!(result[14]["tags"][2]["type"], "Div");
    assert_eq!(result[15]["passed"], 3);
    let saved = Document::load(dir.path().join("edited.pdf")).unwrap();
    let page = saved.get_pages()[&1];
    assert_eq!(
        saved
            .get_dictionary(page)
            .unwrap()
            .get(b"Tabs")
            .unwrap()
            .as_name()
            .unwrap(),
        b"S"
    );
}

#[test]
fn marks_existing_tags_and_unclaimed_paint_as_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        paragraph, figure, ..
    } = fixture(&dir.path().join("dispatch.pdf"));
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"dispatch.pdf"}},
            {"tool":"accessibility_mark_tag_artifact","args":{"doc":1,"object":paragraph,"generation":0}},
            {"tool":"accessibility_set_alt","args":{"doc":1,"figure":figure,"decorative":true}},
            {"tool":"accessibility_find_untagged","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"accessibility_mark_untagged_artifact","args":{"doc":1}},
            {"tool":"accessibility_find_untagged","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"artifacts.pdf","full":true}}
        ]),
    );
    assert_eq!(result[1]["count"], 2);
    assert_eq!(result[2], json!({"count":0,"figures":[]}));
    assert_eq!(result[3]["failed"], 1);
    assert_eq!(result[5]["changed"], true);
    assert_eq!(result[5]["items"], 2);
    assert_eq!(result[5]["sequences"], 1);
    assert_eq!(
        result[5]["pages"],
        json!([{"page":1,"items":2,"sequences":1}])
    );
    assert_eq!(result[6]["passed"], 3);
    let pdf = Document::load(dir.path().join("artifacts.pdf")).unwrap();
    let words = pdf.extract_text(&[1]).unwrap();
    assert!(words.contains("Dispatch dates") && words.contains("Registration dots"));
}

#[test]
fn previews_and_applies_text_tags_and_allows_undo() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"text","text":"Warehouse inventory"}},
            {"tool":"accessibility_autotag_preview","args":{"doc":1,"page":1}},
            {"tool":"accessibility_autotag_apply","args":{"doc":1}},
            {"tool":"accessibility_find_untagged","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"accessibility_tags","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"accessibility_tags","args":{"doc":1}}
        ]),
    );
    assert_eq!(result[1]["existing_structure"], false);
    assert_eq!(result[1]["candidates"][0]["text"], "Warehouse inventory");
    assert_eq!(result[1]["candidates"][0]["needs_review"], true);
    assert_eq!(result[2]["count"], 2);
    assert_eq!(result[2]["tags"][0]["type"], "Document");
    assert_eq!(result[2]["tags"][1]["type"], "P");
    assert_eq!(result[2]["tags"][1]["page"], 1);
    assert_eq!(result[3]["passed"], 3);
    assert_eq!(result[5]["count"], 0);
    assert_eq!(result[7]["count"], 2);
}

#[test]
fn tags_form_widgets_through_the_parent_tree() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[18,20,125,43],"name":"City"}},
            {"tool":"accessibility_autotag_form_fields","args":{"doc":1}},
            {"tool":"accessibility_tags","args":{"doc":1,"types":["Form"]}},
            {"tool":"doc_save","args":{"doc":1,"path":"form.pdf","full":true}}
        ]),
    );
    assert_eq!(result[2]["status"], "passed");
    assert_eq!(result[2]["remaining_findings"], 0);
    assert_eq!(result[3]["count"], 1);
    assert_eq!(result[3]["tags"][0]["page"], 1);
    let pdf = Document::load(dir.path().join("form.pdf")).unwrap();
    let page = pdf.get_pages()[&1];
    assert!(
        pdf.get_page_annotations(page)
            .unwrap()
            .iter()
            .any(|annot| annot.get(b"StructParent").and_then(Object::as_i64).is_ok())
    );
}
