use std::path::Path;
use std::process::{Command, Output};

use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use serde_json::Value;

pub(super) fn fixture(path: &Path, paint: &[u8], annotation: Option<Dictionary>) {
    let mut doc = Document::with_version("1.5");
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });
    let pages = doc.new_object_id();
    let content = doc.add_object(Stream::new(Dictionary::new(), paint.to_vec()));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages,
        "MediaBox" => vec![0.into(), 0.into(), 210.into(), 120.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "Contents" => content,
    };
    if let Some(annotation) = annotation {
        page.set("Annots", vec![doc.add_object(annotation).into()]);
    }
    let page = doc.add_object(page);
    doc.set_object(
        pages,
        dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        },
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

fn run(input: &Path) -> Output {
    let program = crate::support::program();
    Command::new(program)
        .arg("audit")
        .arg(input)
        .output()
        .unwrap()
}

fn audit_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("{error}: {}", String::from_utf8_lossy(&output.stderr));
    })
}

#[test]
fn audit_distinguishes_cover_from_background() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("audit.pdf");
    let caption = b"BT /F1 12 Tf 28 52 Td (Example label) Tj ET";
    let rectangle = b"0 g 25 46 100 17 re f";
    let cover = [caption.as_slice(), b"\n", rectangle].concat();
    fixture(&input, &cover, None);
    let output = run(&input);
    assert!(!output.status.success());
    let report = audit_json(&output);
    assert_eq!(report["count"], 1);
    let finding = &report["findings"][0];
    assert_eq!(finding["page"], 1);
    assert_eq!(finding["kind"], "covered-text");
    assert_eq!(finding["covered_text"], "Example label");
    assert_eq!(
        finding["rect"],
        serde_json::json!([25.0, 57.0, 125.0, 74.0])
    );

    let background = [rectangle.as_slice(), b"\n", caption].concat();
    fixture(&input, &background, None);
    let output = run(&input);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(audit_json(&output)["findings"], serde_json::json!([]));
}

#[test]
fn audit_reports_an_unapplied_redaction_even_without_text_under_it() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("mark.pdf");
    fixture(
        &input,
        b"BT /F1 12 Tf 30 56 Td (Outside mark) Tj ET",
        Some(dictionary! {
            "Type" => "Annot", "Subtype" => "Redact",
            "Rect" => vec![3.into(), 3.into(), 22.into(), 19.into()],
        }),
    );
    let output = run(&input);
    assert!(!output.status.success());
    let report = audit_json(&output);
    assert_eq!(report["count"], 1);
    assert_eq!(report["findings"][0]["kind"], "unapplied-mark");
    assert_eq!(report["findings"][0]["covered_text"], "");
}

#[test]
fn audit_distinguishes_opaque_and_translucent_annotations() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("annotation.pdf");
    let caption = b"BT /F1 12 Tf 28 52 Td (Example label) Tj ET";
    for (opacity, found) in [(1.0, true), (0.5, false)] {
        fixture(
            &input,
            caption,
            Some(dictionary! {
                "Type" => "Annot", "Subtype" => "Square",
                "Rect" => vec![25.into(), 46.into(), 125.into(), 63.into()],
                "IC" => vec![0.into(), 0.into(), 0.into()],
                "CA" => Object::Real(opacity),
            }),
        );
        let output = run(&input);
        assert_eq!(output.status.success(), !found, "{output:?}");
        let report = audit_json(&output);
        assert_eq!(report["count"], if found { 1 } else { 0 });
        if found {
            assert_eq!(report["findings"][0]["kind"], "covered-text");
        }
    }
}

#[test]
fn audit_requires_font_selection_in_each_text_object_and_closed_paths() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("unfinished.pdf");
    for (paint, error) in [
        (
            b"BT /F1 12 Tf ET BT 28 52 Td (No font) Tj ET".as_slice(),
            "unsupported PDF audit operator",
        ),
        (b"0 g 25 46 100 17 re", "unfinished PDF drawing sequence"),
    ] {
        fixture(&input, paint, None);
        let output = run(&input);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(error),
            "{output:?}"
        );
    }
}
