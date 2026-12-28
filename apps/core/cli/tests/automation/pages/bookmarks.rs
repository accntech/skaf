use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn run(directory: &Path, steps: Value) -> Value {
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
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn edits_nested_bookmarks_and_preserves_outline_through_save_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":3,"width":300,"height":200}},
            {"tool":"bookmark_add","args":{"doc":1,"title":"Overview","page":1}},
            {"tool":"bookmark_add","args":{"doc":1,"title":"Details","page":2,"parent":[1],"top":20}},
            {"tool":"bookmark_add","args":{"doc":1,"title":"Appendix","page":3}},
            {"tool":"bookmark_move","args":{"doc":1,"path":[2],"parent":[1],"position":1}},
            {"tool":"bookmark_set_style","args":{"doc":1,"path":[1,2],"bold":true,"italic":true,"color":[0.25,0.5,0.75]}},
            {"tool":"bookmark_set_page","args":{"doc":1,"path":[1,1],"page":2}},
            {"tool":"bookmark_rename","args":{"doc":1,"path":[1,2],"title":"Port detail"}},
            {"tool":"bookmark_delete","args":{"doc":1,"path":[1,1]}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"bookmark_export","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"outline.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"outline.pdf"}},
            {"tool":"bookmark_export","args":{"doc":2}}
        ]),
    );
    let before = &result["steps"][10]["result"][0];
    let after = &result["steps"][13]["result"][0];
    assert_eq!(before, after);
    let children = &before["bookmarks"][0]["children"];
    assert_eq!(before["bookmarks"][0]["open"], true);
    assert_eq!(children[0]["title"], "Appendix");
    assert_eq!(children[0]["page"], 2);
    assert_eq!(children[1]["title"], "Port detail");
    assert_eq!(children[1]["view"]["values"], json!([null, 180.0, null]));
    assert_eq!(children[1]["color"], json!([0.25, 0.5, 0.75]));
    assert_eq!(children[1]["bold"], true);
    assert_eq!(children[1]["italic"], true);
}

#[test]
fn exports_json_and_copies_a_tree_with_unmapped_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank","pages":3}},
            {"tool":"bookmark_import","args":{"doc":1,"bookmarks":[{"title":"Branch","page":3,"open":true,
                "view":{"type":"Fit","values":[]},"children":[{"title":"Leaf","page":1}]}]}},
            {"tool":"bookmark_export","args":{"doc":1,"path":[1],"out":"outline.json"}},
            {"tool":"doc_create","args":{"from":"blank","pages":1}},
            {"tool":"bookmark_copy","args":{"doc":2,"from":1,"path":[1]}},
            {"tool":"bookmark_export","args":{"doc":2}},
            {"tool":"bookmark_import","args":{"doc":2,"replace":true,"file":"outline.json"}},
            {"tool":"bookmark_export","args":{"doc":2}}
        ]),
    );
    let steps = &result["steps"];
    let disk: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("outline.json")).unwrap()).unwrap();
    assert_eq!(disk["bookmarks"][0]["page"], 3);
    assert_eq!(steps[2]["result"][0]["path"], "outline.json");
    assert_eq!(steps[4]["result"][0]["unmapped"], json!([[1]]));
    assert_eq!(steps[6]["result"][0]["unmapped"], json!([[1]]));
    let first = &steps[5]["result"][0]["bookmarks"][0];
    assert_eq!(first, &steps[7]["result"][0]["bookmarks"][0]);
    assert!(first["page"].is_null());
    assert_eq!(first["children"][0]["page"], 1);
}

#[test]
fn generates_outline_suggestions_and_applies_styled_or_tagged_headings() {
    use lopdf::{Document, Object, Stream, dictionary};

    fn fixture(path: &Path, tagged: bool) {
        let mut pdf = Document::with_version("1.7");
        let pages = pdf.new_object_id();
        let font =
            pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
        let heading = "BT /F1 24 Tf 20 240 Td (Soundings) Tj ET";
        let body = " BT /F1 10 Tf 20 180 Td (Field measurements for a tidal survey.) Tj 0 -12 Td (Recorded before the afternoon tide.) Tj ET";
        let drawing = if tagged {
            format!("/H1 <</MCID 0>> BDC {heading} EMC {body}")
        } else {
            format!("{heading}{body}")
        };
        let stream = pdf.add_object(Stream::new(dictionary! {}, drawing.into_bytes()));
        let page = pdf.add_object(
            dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>stream,
            "MediaBox"=>vec![0.into(),0.into(),300.into(),300.into()],
            "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font}}},
        );
        pdf.objects.insert(
            pages,
            Object::Dictionary(
                dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
            ),
        );
        let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        pdf.trailer.set("Root", root);
        if tagged {
            let tree = pdf.new_object_id();
            let element = pdf.add_object(
                dictionary! {"Type"=>"StructElem","S"=>"H1","P"=>tree,"Pg"=>page,"K"=>0},
            );
            pdf.objects.insert(tree,Object::Dictionary(dictionary!{"Type"=>"StructTreeRoot","K"=>vec![Object::Reference(element)],
                "ParentTree"=>dictionary!{"Nums"=>vec![Object::Integer(0),Object::Array(vec![Object::Reference(element)])]}}));
            let catalog = pdf.get_dictionary_mut(root).unwrap();
            catalog.set("StructTreeRoot", tree);
            catalog.set("MarkInfo", dictionary! {"Marked"=>true});
            pdf.get_dictionary_mut(page)
                .unwrap()
                .set("StructParents", 0);
        }
        pdf.save(path).unwrap();
    }

    let dir = tempfile::tempdir().unwrap();
    fixture(&dir.path().join("layout.pdf"), false);
    fixture(&dir.path().join("tagged.pdf"), true);
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"layout.pdf"}},
            {"tool":"bookmark_suggest","args":{"doc":1}},
            {"tool":"bookmark_from_text_styles","args":{"doc":1,"levels":[{"font":"Courier","size":24}]}},
            {"tool":"doc_open","args":{"path":"tagged.pdf"}},
            {"tool":"bookmark_suggest","args":{"doc":2}},
            {"tool":"bookmark_from_structure","args":{"doc":2}},
            {"tool":"bookmark_export","args":{"doc":2}}
        ]),
    );
    let steps = &result["steps"];
    assert_eq!(steps[1]["result"][0]["source"], "layout");
    assert_eq!(steps[1]["result"][0]["bookmarks"][0]["title"], "Soundings");
    assert_eq!(
        steps[2]["result"][0]["bookmarks"][0]["children"][0]["title"],
        "Soundings"
    );
    assert_eq!(steps[4]["result"][0]["source"], "structure");
    assert_eq!(steps[4]["result"][0]["bookmarks"][0]["title"], "Soundings");
    assert_eq!(
        steps[5]["result"][0]["undo"],
        "New bookmarks from structure"
    );
    assert_eq!(
        steps[6]["result"][0]["bookmarks"][0]["children"][0]["page"],
        1
    );
}
