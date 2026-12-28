use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn run(directory: &Path, steps: Value, report: bool) -> Value {
    std::fs::write(directory.join("steps.json"), steps.to_string()).unwrap();
    let bin = crate::support::program();
    let mut command = Command::new(bin);
    command
        .current_dir(directory)
        .args(["run", "--script", "steps.json"]);
    if report {
        command.arg("--report");
    }
    let output = command.output().unwrap();
    assert!(
        report || output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fixture(path: &Path, tagged: bool) {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let text = "BT /F1 18 Tf 20 200 Td (Orbital survey) Tj ET";
    let content = if tagged {
        format!("/H1 <</MCID 0>> BDC {text} EMC")
    } else {
        text.to_owned()
    };
    let stream = pdf.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page = pdf.add_object(dictionary! {
        "Type"=>"Page", "Parent"=>pages, "Contents"=>stream,
        "MediaBox"=>vec![0.into(),0.into(),260.into(),240.into()],
        "Resources"=>dictionary! {"Font"=>dictionary! {"F1"=>font}}
    });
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
        let section = pdf.new_object_id();
        let heading = pdf.add_object(dictionary! {
            "Type"=>"StructElem","S"=>"H1","P"=>section,"Pg"=>page,"K"=>0,"T"=>Object::string_literal("Survey")
        });
        let figure = pdf.add_object(dictionary! {
            "Type"=>"StructElem","S"=>"Figure","P"=>section,"Pg"=>page,
            "Alt"=>Object::string_literal("Survey coverage")
        });
        pdf.objects.insert(
            section,
            Object::Dictionary(dictionary! {
                "Type"=>"StructElem","S"=>"Sect","P"=>tree,
                "K"=>vec![Object::Reference(heading),Object::Reference(figure)]
            }),
        );
        pdf.objects.insert(tree,Object::Dictionary(dictionary! {
            "Type"=>"StructTreeRoot","K"=>vec![Object::Reference(section)],
            "ParentTree"=>dictionary!{"Nums"=>vec![Object::Integer(0),Object::Array(vec![Object::Reference(heading)])]}
        }));
        let info = pdf.add_object(dictionary! {"Title"=>Object::string_literal("Orbital survey")});
        pdf.trailer.set("Info", info);
        let catalog = pdf.get_dictionary_mut(root).unwrap();
        catalog.set("StructTreeRoot", tree);
        catalog.set("MarkInfo", dictionary! {"Marked"=>true});
        catalog.set("Lang", Object::string_literal("en-US"));
        catalog.set("ViewerPreferences", dictionary! {"DisplayDocTitle"=>true});
        pdf.get_dictionary_mut(page)
            .unwrap()
            .set("StructParents", 0);
    }
    pdf.save(path).unwrap();
}

#[test]
fn reports_current_evidence_and_writes_review_comparisons() {
    let dir = tempfile::tempdir().unwrap();
    fixture(&dir.path().join("original.pdf"), false);
    fixture(&dir.path().join("reviewed.pdf"), true);
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"original.pdf"}},
            {"tool":"doc_open","args":{"path":"reviewed.pdf"}},
            {"tool":"accessibility_check","args":{"doc":1}},
            {"tool":"accessibility_report","args":{"doc":2,"path":"report.html","rules":["tagged-pdf","title","primary-language"]}},
            {"tool":"accessibility_review_record","args":{"before":1,"after":2,"path":"compare.json"}},
            {"tool":"accessibility_review_html","args":{"before":1,"after":2,"path":"compare.html"}},
            {"tool":"accessibility_figures","args":{"doc":2}},
            {"tool":"accessibility_tags","args":{"doc":2,"limit":2}},
            {"tool":"accessibility_tags","args":{"doc":2,"types":["Figure"]}},
            {"tool":"accessibility_check","args":{"doc":2,"rules":["tagged-content","alt-text-associated"]}}
        ]),
        true,
    );
    let steps = result["steps"].as_array().expect("script report");
    for step in steps {
        assert_eq!(step["status"], "ok", "{step}");
    }
    let output = |step: usize| &steps[step]["result"][0];
    assert_eq!(output(9)["passed"], 1);
    assert_eq!(output(9)["failed"], 1);
    let report = output(2);
    assert_eq!(report["failed"], 4);
    assert_eq!(report["manual"], 5);
    assert_eq!(report["passed"], 22);
    assert_eq!(report["skipped"], 1);
    assert_eq!(output(3)["path"], "report.html");
    assert_eq!(output(3)["passed"], 3);
    let compare = output(4);
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("compare.json")).unwrap()).unwrap();
    assert_eq!(compare["record"], record);
    assert_eq!(record["before"]["name"], "original.pdf");
    assert_eq!(record["after"]["name"], "reviewed.pdf");
    assert_ne!(record["before"]["sha256"], record["after"]["sha256"]);
    assert_eq!(
        record["changed"],
        json!([
            "tagged-pdf",
            "primary-language",
            "title",
            "tagged-content",
            "alt-text-associated"
        ])
    );
    for (file, word) in [
        ("report.html", "Accessibility"),
        ("compare.html", "reviewed.pdf"),
    ] {
        assert!(
            std::fs::read_to_string(dir.path().join(file))
                .unwrap()
                .contains(word)
        );
    }
    let figure = &output(6)["figures"][0];
    assert_eq!(figure["alt"], "Survey coverage");
    assert_eq!(figure["page"], 1);
    let tags = output(7);
    assert_eq!(tags["count"], 3);
    assert_eq!(tags["next"], 2);
    assert_eq!(tags["tags"][0]["type"], "Sect");
    assert_eq!(tags["tags"][1]["title"], "Survey");
    assert_eq!(tags["tags"][1]["depth"], 1);
    assert_eq!(
        tags["tags"][1]["parent"]["object"],
        tags["tags"][0]["object"]
    );
    assert_eq!(output(8)["tags"][0]["alternate_text"], "Survey coverage");
}

#[test]
fn loads_decisions_for_the_same_pdf_and_rejects_a_different_pdf() {
    let dir = tempfile::tempdir().unwrap();
    fixture(&dir.path().join("first.pdf"), false);
    fixture(&dir.path().join("other.pdf"), true);
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"first.pdf"}},
            {"tool":"doc_open","args":{"path":"other.pdf"}},
            {"tool":"accessibility_review_save","args":{"doc":1,"path":"decisions.json","decisions":[
                {"rule":"tagged-pdf","decision":"needs_work","note":"Review the figure caption"},
                {"rule":"logical-reading-order","page":1,"decision":"accepted"}
            ]}},
            {"tool":"accessibility_review_load","args":{"doc":1,"path":"decisions.json"}},
            {"tool":"accessibility_review_load","args":{"doc":2,"path":"decisions.json"}}
        ]),
        true,
    );
    let steps = result["steps"].as_array().expect("script report");
    let review = &steps[2]["result"][0];
    assert_eq!(review, &steps[3]["result"][0]);
    assert_eq!(review["path"], "decisions.json");
    assert_eq!(review["review"]["schema"], 1);
    assert_eq!(review["review"]["pages"], 1);
    assert_eq!(review["review"]["decisions"][0]["decision"], "needs_work");
    assert_eq!(review["review"]["decisions"][1]["page"], 1);
    assert_eq!(steps[4]["status"], "error");
}
