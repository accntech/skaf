use std::path::Path;
use std::process::Command;

use lopdf::{Document, Object, Stream, dictionary};

fn document(directory: &Path, filename: &str, widths: &[i64]) {
    let mut document = Document::with_version("1.5");
    let pages_root = document.new_object_id();
    let ink = document.add_object(Stream::new(dictionary! {}, b"0 0 10 10 re f\n".to_vec()));
    let pages = widths
        .iter()
        .map(|width| {
            Object::Reference(document.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_root,
                "MediaBox" => vec![0.into(), 0.into(), (*width).into(), 60.into()],
                "Contents" => ink,
            }))
        })
        .collect::<Vec<_>>();
    document.objects.insert(
        pages_root,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => pages,
            "Count" => widths.len() as i64,
            "Resources" => dictionary! {},
        }),
    );
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_root });
    document.trailer.set("Root", catalog);
    document.save(directory.join(filename)).unwrap();
}

fn invoke(directory: &Path, args: &[&str]) -> std::process::Output {
    let output = Command::new(crate::support::program())
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn widths(directory: &Path, filename: &str) -> Vec<i64> {
    let document = Document::load(directory.join(filename)).unwrap();
    document
        .get_pages()
        .values()
        .map(|id| {
            let page = document.get_dictionary(*id).unwrap();
            let dimensions = page
                .get_deref(b"MediaBox", &document)
                .unwrap()
                .as_array()
                .unwrap();
            let width = |index: usize| match dimensions[index] {
                Object::Integer(value) => value,
                Object::Real(value) => value as i64,
                ref other => panic!("expected a page dimension, got {other:?}"),
            };
            width(2) - width(0)
        })
        .collect()
}

#[test]
fn combines_sources_in_operand_order() {
    let directory = tempfile::tempdir().unwrap();
    document(directory.path(), "north.pdf", &[100, 150]);
    document(directory.path(), "south.pdf", &[72, 144]);
    invoke(
        directory.path(),
        &["combine", "south.pdf", "north.pdf", "--out", "joined.pdf"],
    );
    assert_eq!(widths(directory.path(), "joined.pdf"), [72, 144, 100, 150]);
}

#[test]
fn extracts_ranges_in_requested_order_with_repeated_pages() {
    let directory = tempfile::tempdir().unwrap();
    document(directory.path(), "sheets.pdf", &[100, 200, 300]);
    invoke(
        directory.path(),
        &[
            "extract",
            "sheets.pdf",
            "--pages",
            "3,1-2,3",
            "--out",
            "sample.pdf",
        ],
    );
    assert_eq!(widths(directory.path(), "sample.pdf"), [300, 100, 200, 300]);
}

#[test]
fn splits_at_a_boundary_and_prints_the_new_files_in_order() {
    let directory = tempfile::tempdir().unwrap();
    document(directory.path(), "manual.pdf", &[75, 150, 225, 300]);
    let output = invoke(
        directory.path(),
        &["split", "manual.pdf", "--before", "3", "--out-dir", "parts"],
    );
    let filenames = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        filenames.lines().collect::<Vec<_>>(),
        ["parts/manual-p1-2.pdf", "parts/manual-p3-4.pdf"]
    );
    assert_eq!(widths(directory.path(), "parts/manual-p1-2.pdf"), [75, 150]);
    assert_eq!(
        widths(directory.path(), "parts/manual-p3-4.pdf"),
        [225, 300]
    );
}

#[test]
fn split_rejects_a_later_directory_before_replacing_any_part() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    document(root, "manual.pdf", &[120, 240]);
    std::fs::create_dir_all(root.join("parts/manual-p2.pdf")).unwrap();
    std::fs::write(root.join("parts/manual-p1.pdf"), b"previous output").unwrap();

    let output = Command::new(crate::support::program())
        .args(["split", "manual.pdf", "--every", "1", "--out-dir", "parts"])
        .current_dir(root)
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "split must reject a directory destination"
    );
    assert!(
        output.stdout.is_empty(),
        "split must not report any completed parts"
    );
    assert_eq!(
        std::fs::read(root.join("parts/manual-p1.pdf")).unwrap(),
        b"previous output"
    );
    assert!(root.join("parts/manual-p2.pdf").is_dir());
    assert_eq!(std::fs::read_dir(root.join("parts")).unwrap().count(), 2);
}

#[test]
fn candidate_assembly_refuses_to_discard_live_catalog_structures() {
    // These fixtures exercise the candidate's temporary preservation gate.
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    document(root, "base.pdf", &[96, 120]);
    let binary = crate::support::program();
    for structure in [
        "form",
        "xfa",
        "tags",
        "legacy destination",
        "destination name tree",
    ] {
        let mut pdf = Document::load(root.join("base.pdf")).unwrap();
        let page = pdf.get_pages()[&1];
        let destination = vec![Object::Reference(page), Object::Name(b"Fit".to_vec())];
        match structure {
            "form" => {
                let field = pdf.add_object(dictionary! {
                    "FT" => "Tx", "T" => lopdf::text_string("name"),
                    "V" => lopdf::text_string("Sample"),
                });
                pdf.catalog_mut().unwrap().set(
                    "AcroForm",
                    dictionary! {
                        "Fields" => vec![Object::Reference(field)],
                    },
                );
            }
            "xfa" => {
                let packet = pdf.add_object(Stream::new(dictionary! {}, b"<xdp/>".to_vec()));
                pdf.catalog_mut()
                    .unwrap()
                    .set("AcroForm", dictionary! { "XFA" => packet });
            }
            "tags" => {
                let tree = pdf.add_object(dictionary! { "Type" => "StructTreeRoot" });
                pdf.catalog_mut().unwrap().set("StructTreeRoot", tree);
            }
            "legacy destination" => {
                pdf.catalog_mut().unwrap().set(
                    "Dests",
                    dictionary! {
                        "start" => destination,
                    },
                );
            }
            _ => {
                let name_tree = pdf.add_object(dictionary! {
                    "Names" => vec![lopdf::text_string("start"), Object::Array(destination)],
                });
                pdf.catalog_mut()
                    .unwrap()
                    .set("Names", dictionary! { "Dests" => name_tree });
            }
        }
        pdf.save(root.join("source.pdf")).unwrap();
        let result = Command::new(&binary)
            .args([
                "extract",
                "source.pdf",
                "--pages",
                "1",
                "--out",
                "result.pdf",
            ])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            !result.status.success(),
            "{structure} must be handled explicitly before writing output"
        );
        assert!(!root.join("result.pdf").exists());
    }
}
