use serde_json::{Value, json};
use std::process::Command;

fn session(steps: Value) -> Value {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("link-test.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .args(["run", "--script", "link-test.json", "--report"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn adds_and_edits_destinations_and_visible_borders() {
    let output = session(json!([
        {"tool":"doc_create","args":{"from":"blank","width":300,"height":200,"pages":2}},
        {"tool":"link_add","args":{"doc":1,"page":1,"rect":[10,20,80,30],"to_page":2,"zoom":"fit_width","visible":true,"color":"#ff0000","width":2,"highlight":"outline"}},
        {"tool":"link_add","args":{"doc":1,"page":1,"rect":[50,70,90,90],"url":"https://example.org"}},
        {"tool":"link_list","args":{"doc":1}},
        {"tool":"link_edit","args":{"doc":1,"page":1,"index":1,"zoom":125}},
        {"tool":"link_list","args":{"doc":1}},
        {"tool":"link_edit","args":{"doc":1,"page":1,"index":2,"visible":true,"rect":[40,40,65,65]}},
        {"tool":"link_list","args":{"doc":1}}
    ]));
    let outcomes = &output["steps"];
    assert_eq!(outcomes[1]["result"][0]["undo"], "Add link");
    assert_eq!(outcomes[3]["result"][0]["links"][0]["to_page"], 2);
    assert_eq!(outcomes[3]["result"][0]["links"][0]["zoom"], "fit_width");
    assert_eq!(outcomes[3]["result"][0]["links"][0]["visible"], true);
    assert_eq!(outcomes[3]["result"][0]["links"][1]["visible"], false);
    assert_eq!(outcomes[5]["result"][0]["links"][0]["zoom"], 125.0);
    assert_eq!(outcomes[5]["result"][0]["links"][0]["to_page"], 2);
    let changed = &outcomes[7]["result"][0]["links"][1];
    assert_eq!(changed["url"], "https://example.org");
    assert_eq!(changed["rect"], json!([40.0, 40.0, 65.0, 65.0]));
    assert_eq!(changed["visible"], true);
}

#[test]
fn deletes_links_with_undo_and_scopes_removal_to_selected_pages() {
    let output = session(json!([
        {"tool":"doc_create","args":{"from":"blank","width":300,"height":200,"pages":2}},
        {"tool":"link_add","args":{"doc":1,"page":1,"rect":[10,20,80,30],"url":"https://example.org/one"}},
        {"tool":"link_add","args":{"doc":1,"page":2,"rect":[20,30,90,40],"to_page":1,"zoom":"fit_visible"}},
        {"tool":"link_delete","args":{"doc":1,"page":1,"index":1}},
        {"tool":"link_list","args":{"doc":1}},
        {"tool":"edit_undo","args":{"doc":1}},
        {"tool":"link_list","args":{"doc":1}},
        {"tool":"links_remove","args":{"doc":1,"pages":[2]}},
        {"tool":"link_list","args":{"doc":1}},
        {"tool":"edit_undo","args":{"doc":1}},
        {"tool":"link_list","args":{"doc":1}}
    ]));
    let steps = &output["steps"];
    assert_eq!(steps[4]["result"][0]["count"], 1);
    assert_eq!(steps[4]["result"][0]["links"][0]["page"], 2);
    assert_eq!(steps[5]["result"][0]["undone"], "Delete link");
    assert_eq!(steps[6]["result"][0]["count"], 2);
    assert_eq!(steps[7]["result"][0]["removed"], 1);
    assert_eq!(steps[8]["result"][0]["links"][0]["page"], 1);
    assert_eq!(steps[9]["result"][0]["undone"], "Remove all links");
    assert_eq!(steps[10]["result"][0]["links"][1]["zoom"], "fit_visible");
}

#[test]
fn converts_text_web_addresses_into_invisible_links() {
    use lopdf::{Document, Object, Stream, dictionary};

    let directory = tempfile::tempdir().unwrap();
    let mut pdf = Document::with_version("1.7");
    let tree = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
    let contents = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 18 135 Td (Go to https://example.org, then www.example.net.) Tj ET".to_vec(),
    ));
    let page = pdf.add_object(
        dictionary! {"Type"=>"Page","Parent"=>tree,"Contents"=>contents,
        "MediaBox"=>vec![0.into(),0.into(),400.into(),160.into()],
        "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font}}},
    );
    pdf.objects.insert(
        tree,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
        ),
    );
    let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    pdf.trailer.set("Root", root);
    pdf.save(directory.path().join("urls.pdf")).unwrap();
    let steps = json!([
        {"tool":"doc_open","args":{"path":"urls.pdf"}},
        {"tool":"links_from_urls","args":{"doc":1}},
        {"tool":"link_list","args":{"doc":1}},
        {"tool":"edit_undo","args":{"doc":1}},
        {"tool":"link_list","args":{"doc":1}}
    ]);
    std::fs::write(directory.path().join("links.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .args(["run", "--script", "links.json", "--report"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    let steps = &result["steps"];
    assert_eq!(
        steps[1]["result"][0]["created"],
        json!(["https://example.org", "http://www.example.net"])
    );
    assert_eq!(steps[2]["result"][0]["count"], 2);
    assert_eq!(steps[2]["result"][0]["links"][0]["visible"], false);
    assert_eq!(steps[3]["result"][0]["undone"], "Create links");
    assert_eq!(steps[4]["result"][0]["count"], 0);
}

#[test]
fn follows_local_and_embedded_pdf_links_without_activating_other_link_types() {
    use lopdf::{Document, Object, Stream, dictionary, text_string};

    fn fixture() -> (Document, lopdf::ObjectId, lopdf::ObjectId) {
        let mut pdf = Document::with_version("1.7");
        let pages = pdf.new_object_id();
        let page = pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,
        "MediaBox"=>vec![0.into(),0.into(),300.into(),180.into()]});
        pdf.objects.insert(
            pages,
            Object::Dictionary(
                dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
            ),
        );
        let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        pdf.trailer.set("Root", root);
        (pdf, root, page)
    }
    fn link(pdf: &mut Document, action: lopdf::Dictionary) -> Object {
        Object::Reference(
            pdf.add_object(dictionary! {"Type"=>"Annot","Subtype"=>"Link",
            "Rect"=>vec![10.into(),20.into(),80.into(),45.into()],"A"=>action}),
        )
    }

    let directory = tempfile::tempdir().unwrap();
    let (mut target, target_root, dest_page) = fixture();
    let chapter = vec![
        Object::Reference(dest_page),
        Object::Name(b"FitH".to_vec()),
        Object::Real(144.0),
    ];
    target.get_dictionary_mut(target_root).unwrap().set(
        "Names",
        dictionary! {
            "Dests"=>dictionary!{"Names"=>vec![text_string("chapter"),Object::Array(chapter)]}
        },
    );
    let mut bytes = Vec::new();
    target.save_to(&mut bytes).unwrap();
    std::fs::write(directory.path().join("neighbor.pdf"), &bytes).unwrap();

    let (mut source, source_root, source_page) = fixture();
    let embedded = source.add_object(Stream::new(dictionary! {"Type"=>"EmbeddedFile"}, bytes));
    let file = source.add_object(
        dictionary! {"Type"=>"Filespec","F"=>text_string("embedded.pdf"),
        "EF"=>dictionary!{"F"=>embedded}},
    );
    source.get_dictionary_mut(source_root).unwrap().set("Names",dictionary!{
        "EmbeddedFiles"=>dictionary!{ "Names"=>vec![text_string("child"),Object::Reference(file)] }
    });
    let remote = link(
        &mut source,
        dictionary! {"S"=>"GoToR","F"=>text_string("neighbor.pdf"),"D"=>text_string("chapter")},
    );
    let child = link(
        &mut source,
        dictionary! {"S"=>"GoToE","T"=>dictionary!{"R"=>"C","N"=>text_string("child")},
        "D"=>vec![Object::Integer(0),Object::Name(b"Fit".to_vec())],"NewWindow"=>true},
    );
    source
        .get_dictionary_mut(source_page)
        .unwrap()
        .set("Annots", vec![remote, child]);
    source.save(directory.path().join("source.pdf")).unwrap();

    let steps = json!([
        {"tool":"doc_open","args":{"path":"source.pdf"}},
        {"tool":"link_open","args":{"doc":1,"page":1,"index":1}},
        {"tool":"link_open","args":{"doc":1,"page":1,"index":2}}
    ]);
    std::fs::write(directory.path().join("open.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .args(["run", "--script", "open.json", "--report", "--root", "."])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    let remote = &result["steps"][1]["result"][0];
    assert_eq!(remote["document"]["doc"], 2);
    assert_eq!(remote["document"]["name"], "neighbor.pdf");
    assert_eq!(remote["path"], "neighbor.pdf");
    assert_eq!(
        remote["destination"],
        json!({"kind":"named","name":"chapter","page":1,"view":{"kind":"fit_h","top":144.0}})
    );
    assert_eq!(remote["destination_applied"], true);
    let child = &result["steps"][2]["result"][0];
    assert_eq!(child["document"]["doc"], 3);
    assert!(child["document"]["path"].is_null());
    assert_eq!(child["embedded_file"], "embedded.pdf");
    assert_eq!(
        child["destination"],
        json!({"kind":"page","page":1,"view":{"kind":"fit"}})
    );
    assert_eq!(child["new_window_hint"], true);
}
