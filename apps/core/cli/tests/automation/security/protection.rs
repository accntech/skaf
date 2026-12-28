use crate::support::{FixtureDirectory, one_page_pdf};
use lopdf::Document;
use serde_json::{Value, json};
use std::{path::Path, process::Command};

const OPEN: &str = "example-opening-pass";
const OWNER: &str = "example-permissions-pass";

fn run(root: &Path, steps: Value, succeeds: bool) -> Value {
    std::fs::write(root.join("protection.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args([
            "run",
            "--root",
            ".",
            "--script",
            "protection.json",
            "--report",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        succeeds,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8(output.stdout).unwrap();
    assert!(!report.contains(OPEN));
    assert!(!report.contains(OWNER));
    serde_json::from_str(&report).unwrap()
}

#[test]
fn encrypts_a_pdf_and_allows_its_authenticated_owner_to_save_it_unencrypted() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    std::fs::write(root.join("source.pdf"), one_page_pdf()).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"source.pdf"}},
            {"tool":"doc_protect","args":{"doc":1,"open_password":OPEN,"permissions_password":OWNER,"printing":"low"}},
            {"tool":"doc_save","args":{"doc":1,"path":"protected.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"protected.pdf","password":OWNER}},
            {"tool":"doc_unprotect","args":{"doc":2}},
            {"tool":"doc_save","args":{"doc":2,"path":"published.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"published.pdf"}}
        ]),
        true,
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(1)["undo"], "Protect with password");
    assert_eq!(result(1)["security"]["printing"], "low");
    assert_eq!(result(1)["security"]["method"], "AES, 256-bit");
    assert_eq!(result(1)["security"]["pending"], true);
    assert_eq!(result(2)["incremental"], false);
    assert_eq!(result(3)["encrypted"], true);
    assert_eq!(result(4)["security"]["protected"], false);
    assert_eq!(result(5)["incremental"], false);
    assert_eq!(result(6)["encrypted"], false);
    let protected = Document::load(root.join("protected.pdf")).unwrap();
    assert!(protected.is_encrypted());
    assert_eq!(protected.authenticate_owner_password(OWNER).ok(), Some(()));
    assert!(protected.authenticate_owner_password(OPEN).is_err());
    let published = Document::load(root.join("published.pdf")).unwrap();
    assert!(!published.is_encrypted() && !published.was_encrypted());
    assert_eq!(published.get_pages().len(), 1);
}

#[test]
fn opening_password_does_not_authorize_security_removal() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let report = run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"doc_protect","args":{"doc":1,"open_password":OPEN,"permissions_password":OWNER}},
            {"tool":"doc_save","args":{"doc":1,"path":"locked.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"locked.pdf","password":OPEN}},
            {"tool":"doc_unprotect","args":{"doc":2}},
            {"tool":"doc_save","args":{"doc":2,"path":"forbidden.pdf","full":true}}
        ]),
        false,
    );
    assert_eq!(report["steps"][4]["status"], "error");
    assert!(!root.join("forbidden.pdf").exists());
}

#[test]
fn checks_owner_password_for_documents_with_permissions_protection_only() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let report = run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"doc_protect","args":{"doc":1,"permissions_password":OWNER}},
            {"tool":"doc_save","args":{"doc":1,"path":"permissions.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"permissions.pdf","password":OWNER}},
            {"tool":"doc_unprotect","args":{"doc":2}},
            {"tool":"doc_save","args":{"doc":2,"path":"owner-copy.pdf","full":true}}
        ]),
        true,
    );
    assert_eq!(
        report["steps"][4]["result"][0]["security"]["protected"],
        false
    );
    let owner_copy = Document::load(root.join("owner-copy.pdf")).unwrap();
    assert!(!owner_copy.was_encrypted());
}

fn reader_fixture(root: &Path, copy: bool, changes: &str, printing: &str) {
    let mut steps = vec![
        json!({"tool":"doc_create","args":{"from":"blank","width":260,"height":160}}),
        json!({"tool":"page_add_text","args":{"doc":1,"page":1,"at":[20,40],"text":"Reader permission fixture"}}),
    ];
    if changes == "fill-sign" {
        steps.push(json!({"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[35,80,180,105],"name":"Record"}}));
    }
    steps.extend([
        json!({"tool":"doc_protect","args":{"doc":1,"open_password":OPEN,"permissions_password":OWNER,"copy":copy,"changes":changes,"printing":printing}}),
        json!({"tool":"doc_save","args":{"doc":1,"path":"reader.pdf","full":true}}),
    ]);
    run(root, json!(steps), true);
}

fn opening_reader() -> Value {
    json!({"tool":"doc_open","args":{"path":"reader.pdf","password":OPEN}})
}

fn assert_encryption_preserved(path: &Path, permissions: lopdf::Permissions) {
    let encrypted = Document::load(path).unwrap();
    assert!(encrypted.is_encrypted());
    assert!(encrypted.authenticate_user_password(OPEN).is_ok());
    assert!(encrypted.authenticate_owner_password(OWNER).is_ok());
    assert!(encrypted.authenticate_owner_password(OPEN).is_err());
    assert!(
        encrypted
            .authenticate_password("fixture-wrong-password")
            .is_err()
    );
    let opened = Document::load_with_password(path, OPEN).unwrap();
    assert_eq!(opened.encryption_state.unwrap().permissions(), permissions);
}

#[test]
fn reader_can_inspect_metadata_and_save_an_encrypted_copy_without_copy_permission() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "none", "none");
    let report = run(
        root,
        json!([
            opening_reader(),
            {"tool":"doc_info","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"reader-copy.pdf","full":true}},
        ]),
        true,
    );
    let security = &report["steps"][1]["result"][0]["security"];
    assert_eq!(security["opened_as_owner"], false);
    assert_eq!(security["printing"], "none");
    assert_eq!(security["copy"], false);
    let pdf = Document::load_with_password(root.join("reader.pdf"), OPEN).unwrap();
    assert_encryption_preserved(
        &root.join("reader-copy.pdf"),
        pdf.encryption_state.unwrap().permissions(),
    );
}

#[test]
fn reader_copy_permissions_allow_text_and_raster_output_but_do_not_allow_rotation() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, true, "none", "none");
    let report = run(
        root,
        json!([
            opening_reader(),
            {"tool":"text_extract","args":{"doc":1}},
            {"tool":"doc_export_text","args":{"doc":1,"path":"copy.txt"}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"page.png"},
            {"tool":"page_rotate","args":{"doc":1,"degrees":90}},
            {"tool":"doc_save","args":{"doc":1,"path":"unexpected.pdf","full":true}}
        ]),
        false,
    );
    assert!(
        report["steps"][1]["result"]
            .to_string()
            .contains("Reader permission fixture")
    );
    assert!(
        std::fs::read_to_string(root.join("copy.txt"))
            .unwrap()
            .contains("Reader permission fixture")
    );
    let pixels = image::open(root.join("page.png")).unwrap();
    assert_eq!((pixels.width(), pixels.height()), (260, 160));
    assert_eq!(report["steps"][4]["status"], "error");
    assert_eq!(report["steps"][5]["status"], "skipped");
    assert!(!root.join("unexpected.pdf").exists());
}

#[test]
fn assembly_permission_allows_rotation_and_encrypted_save() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "pages", "none");
    run(
        root,
        json!([
            opening_reader(),
            {"tool":"page_rotate","args":{"doc":1,"degrees":90}},
            {"tool":"doc_save","args":{"doc":1,"path":"rotated.pdf","full":true}}
        ]),
        true,
    );
    let before = Document::load_with_password(root.join("reader.pdf"), OPEN).unwrap();
    let rotated = root.join("rotated.pdf");
    assert_encryption_preserved(&rotated, before.encryption_state.unwrap().permissions());
    let after = Document::load_with_password(rotated, OWNER).unwrap();
    let page = after.get_dictionary(after.get_pages()[&1]).unwrap();
    assert_eq!(page.get(b"Rotate").unwrap().as_i64().unwrap(), 90);
}

#[test]
fn checks_copy_assembly_and_print_permissions_before_publishing_outputs() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "pages", "none");
    for step in [
        json!({"tool":"text_extract","args":{"doc":1}}),
        json!({"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"forbidden.png"}),
        json!({"tool":"doc_export_text","args":{"doc":1,"path":"forbidden.txt"}}),
        json!({"tool":"page_extract","args":{"doc":1,"pages":[1],"out":"forbidden-extract.pdf"}}),
        json!({"tool":"doc_print","args":{"doc":1,"path":"forbidden-print.pdf"}}),
        json!({"tool":"doc_unprotect","args":{"doc":1}}),
    ] {
        let report = run(
            root,
            json!([opening_reader(),step,{"tool":"doc_list"}]),
            false,
        );
        assert_eq!(report["steps"][0]["status"], "ok");
        assert_eq!(report["steps"][1]["status"], "error");
        assert_eq!(report["steps"][2]["status"], "skipped");
    }
    for name in [
        "forbidden.png",
        "forbidden.txt",
        "forbidden-extract.pdf",
        "forbidden-print.pdf",
    ] {
        assert!(!root.join(name).exists());
    }
}

#[test]
fn fill_permission_allows_form_values_to_survive_reopening_without_owner_access() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "fill-sign", "none");
    run(
        root,
        json!([
            opening_reader(),
            {"tool":"form_fill","args":{"doc":1,"values":{"Record":"Qualified reader"}}},
            {"tool":"doc_save","args":{"doc":1,"path":"filled.pdf","full":true}}
        ]),
        true,
    );
    let before = Document::load_with_password(root.join("reader.pdf"), OPEN).unwrap();
    assert_encryption_preserved(
        &root.join("filled.pdf"),
        before.encryption_state.unwrap().permissions(),
    );
    let owner = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"filled.pdf","password":OWNER}},
            {"tool":"form_fields","args":{"doc":1}}
        ]),
        true,
    );
    assert!(
        owner["steps"][1]["result"]
            .to_string()
            .contains("Qualified reader")
    );
}

#[test]
fn rejects_wrong_passwords_before_exposing_document_content() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, true, "none", "none");
    for password in ["", "fixture-incorrect"] {
        let report = run(
            root,
            json!([
                {"tool":"doc_open","args":{"path":"reader.pdf","password":password}},
                {"tool":"text_extract","args":{"doc":1}}
            ]),
            false,
        );
        assert_eq!(report["steps"][0]["status"], "error");
        assert_eq!(report["steps"][1]["status"], "skipped");
    }
}

#[test]
fn assembly_and_copy_permissions_allow_extracting_a_page() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, true, "pages", "none");
    run(
        root,
        json!([
            opening_reader(),
            {"tool":"page_extract","args":{"doc":1,"pages":[1],"out":"extract.pdf"}}
        ]),
        true,
    );
    let extracted = Document::load_with_password(root.join("extract.pdf"), OPEN).unwrap();
    assert!(
        extracted
            .extract_text(&[1])
            .unwrap()
            .contains("Reader permission fixture")
    );
}

#[test]
fn annotation_permission_allows_notes_and_preserves_security_after_save() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "comment-fill-sign", "none");
    run(
        root,
        json!([
            opening_reader(),
            {"tool":"comment_add","args":{"doc":1,"page":1,"type":"note","contents":"Reader note","at":[20,70]}},
            {"tool":"doc_save","args":{"doc":1,"path":"annotated.pdf","full":true}}
        ]),
        true,
    );
    let before = Document::load_with_password(root.join("reader.pdf"), OPEN).unwrap();
    assert_encryption_preserved(
        &root.join("annotated.pdf"),
        before.encryption_state.unwrap().permissions(),
    );
    let owner = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"annotated.pdf","password":OWNER}},
            {"tool":"comment_list","args":{"doc":1}}
        ]),
        true,
    );
    assert!(
        owner["steps"][1]["result"]
            .to_string()
            .contains("Reader note")
    );
}

#[test]
fn reader_low_quality_prints_are_rasterized_with_a_resolution_limit() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "none", "low");
    run(
        root,
        json!([
            opening_reader(),
            {"tool":"doc_print","args":{"doc":1,"path":"low.pdf","as_image":true,"dpi":150}},
            {"tool":"doc_print","args":{"doc":1,"path":"requested-high.pdf","as_image":true,"dpi":600}}
        ]),
        true,
    );

    let low = raster_print_dimensions(&root.join("low.pdf"));
    // A US Letter sheet rasterized at 150 dpi is at most 1,650 pixels per side.
    assert!(
        low.iter()
            .all(|&(width, height)| width <= 1650 && height <= 1650)
    );
    assert_eq!(
        low,
        raster_print_dimensions(&root.join("requested-high.pdf"))
    );
}

fn raster_print_dimensions(path: &Path) -> Vec<(i64, i64)> {
    let pdf = Document::load(path).unwrap();
    let mut sizes = Vec::new();
    assert_eq!(pdf.get_pages().len(), 1);
    for value in pdf.objects.values() {
        assert!(!value.as_dict().is_ok_and(|dict| dict.has_type(b"Font")));
        let Ok(stream) = value.as_stream() else {
            continue;
        };
        if stream
            .dict
            .get(b"Subtype")
            .and_then(lopdf::Object::as_name)
            .ok()
            == Some(b"Image")
        {
            let dimension = |key| stream.dict.get(key).unwrap().as_i64().unwrap();
            sizes.push((dimension(b"Width"), dimension(b"Height")));
        } else if let Ok(plain) = stream.get_plain_content() {
            assert!(
                !plain
                    .windows(b"Reader permission fixture".len())
                    .any(|w| w == b"Reader permission fixture")
            );
        }
    }
    assert!(!sizes.is_empty());
    sizes.sort_unstable();
    sizes
}

#[test]
fn candidate_printing_does_not_produce_copyable_page_objects_when_copy_is_denied() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    reader_fixture(root, false, "none", "high");
    run(
        root,
        json!([
            opening_reader(),
            {"tool":"doc_print","args":{"doc":1,"path":"automatic.pdf","dpi":150}},
            {"tool":"doc_print","args":{"doc":1,"path":"raster.pdf","as_image":true,"dpi":150}}
        ]),
        true,
    );
    assert_eq!(
        raster_print_dimensions(&root.join("automatic.pdf")),
        raster_print_dimensions(&root.join("raster.pdf"))
    );
}

#[test]
fn aes128_protection_on_a_new_document_reopens_with_both_passwords() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    let report = run(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":260,"height":160}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"at":[20,40],"text":"AES compatibility fixture"}},
            {"tool":"doc_protect","args":{"doc":1,"open_password":OPEN,"permissions_password":OWNER,"copy":true,"printing":"none","compatibility":"aes-128","encrypt_metadata":false}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"reader.pdf","full":true}},
            {"tool":"doc_close","args":{"doc":1}},
            opening_reader(),
            {"tool":"doc_info","args":{"doc":2}}
        ]),
        true,
    );
    let file = root.join("reader.pdf");
    let opened = Document::load_with_password(&file, OPEN).unwrap();
    assert!(opened.trailer.get(b"ID").unwrap().as_array().is_ok());
    let state = opened.encryption_state.unwrap();
    assert!(!state.encrypt_metadata());
    assert_eq!(state.revision(), 4);
    assert!(state.permissions().contains(lopdf::Permissions::COPYABLE));
    assert_encryption_preserved(&file, state.permissions());
    let security = &report["steps"][8]["result"][0]["security"];
    assert_eq!(security["method"], "AES, 128-bit");
    assert_eq!(security["opened_as_owner"], false);
}
