use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use lopdf::{Document, Object, ObjectId, decode_text_string, dictionary};

fn run(folder: &Path, arguments: &[&str]) -> Output {
    let program = crate::support::program();
    Command::new(program)
        .current_dir(folder)
        .arg("edit")
        .args(arguments)
        .output()
        .unwrap()
}

fn fixture(path: &Path) {
    let mut doc = Document::with_version("1.5");
    let root = doc.new_object_id();
    let group = doc.new_object_id();
    let pages: Vec<_> = [111_i64, 222, 333]
        .into_iter()
        .map(|width| {
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => group,
                "CropBox" => vec![0.into(), 0.into(), width.into(), 120.into()],
                "MediaBox" => vec![0.into(), 0.into(), width.into(), 175.into()],
            })
        })
        .collect();
    doc.set_object(
        group,
        dictionary! {
            "Type" => "Pages",
            "Parent" => root,
            "Kids" => pages.iter().copied().map(Object::Reference).collect::<Vec<_>>(),
            "Count" => 3,
            "Rotate" => 90,
        },
    );
    doc.set_object(
        root,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(group)],
            "Count" => 3,
        },
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => root});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

fn rotation(document: &Document, mut id: ObjectId) -> i64 {
    loop {
        let node = document.get_dictionary(id).unwrap();
        if let Ok(angle) = node.get(b"Rotate") {
            return angle.as_i64().unwrap();
        }
        match node.get(b"Parent").and_then(Object::as_reference) {
            Ok(parent) => id = parent,
            Err(_) => return 0,
        }
    }
}

#[test]
fn edit_applies_options_to_the_current_page_order() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("source.pdf");
    fixture(&input);
    let output = run(
        folder.path(),
        &[
            "source.pdf",
            "--out",
            "edited.pdf",
            "--move",
            "3:1",
            "--rotate",
            "2:-90",
            "--insert-blank",
            "2",
            "--delete",
            "4,4",
            "--title",
            "Order study",
        ],
    );
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    let document = Document::load(folder.path().join("edited.pdf")).unwrap();
    let geometry: Vec<_> = document
        .page_iter()
        .map(|id| {
            let page = document.get_dictionary(id).unwrap();
            let width = page.get(b"MediaBox").unwrap().as_array().unwrap()[2]
                .as_i64()
                .unwrap();
            (width, rotation(&document, id))
        })
        .collect();
    assert_eq!(geometry, [(333, 90), (612, 0), (111, 0)]);
    let metadata = document
        .trailer
        .get_deref(b"Info", &document)
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(
        decode_text_string(metadata.get(b"Title").unwrap()).unwrap(),
        "Order study"
    );
    assert_eq!(Document::load(&input).unwrap().get_pages().len(), 3);
}

#[test]
fn edit_uses_incremental_save_except_when_full_is_requested() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("source.pdf");
    fixture(&input);
    let original = fs::read(&input).unwrap();
    for (target, full) in [("updated.pdf", false), ("rewritten.pdf", true)] {
        let mut args = vec![
            "source.pdf",
            "--out",
            target,
            "--author",
            "Author Example",
            "--move",
            "1:3",
        ];
        if full {
            args.push("--full");
        }
        let output = run(folder.path(), &args);
        assert!(output.status.success(), "{:?}", output);
        let bytes = fs::read(folder.path().join(target)).unwrap();
        assert_ne!(bytes.starts_with(&original), full);
        let document = Document::load_mem(&bytes).unwrap();
        let first_page = document
            .get_dictionary(document.page_iter().next().unwrap())
            .unwrap();
        assert_eq!(
            first_page.get(b"MediaBox").unwrap().as_array().unwrap()[2]
                .as_i64()
                .unwrap(),
            222
        );
        let metadata = document
            .trailer
            .get_deref(b"Info", &document)
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(
            decode_text_string(metadata.get(b"Author").unwrap()).unwrap(),
            "Author Example"
        );
    }
}

#[test]
fn edit_validation_does_not_replace_an_existing_file() {
    let folder = tempfile::tempdir().unwrap();
    fixture(&folder.path().join("source.pdf"));
    let target = folder.path().join("existing.pdf");
    fs::write(&target, b"original contents").unwrap();
    let output = run(
        folder.path(),
        &["source.pdf", "--out", "existing.pdf", "--delete", "1-3"],
    );
    assert!(!output.status.success());
    assert_eq!(fs::read(target).unwrap(), b"original contents");
}
