use crate::support::{FixtureDirectory, one_page_pdf};
use serde_json::{Value, json};
use std::{path::Path, process::Command};

const PASSWORD: &str = "ephemeral-example-password";

fn run(root: &Path, steps: Value) -> Value {
    std::fs::write(root.join("signature-steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args([
            "run",
            "--root",
            ".",
            "--script",
            "signature-steps.json",
            "--report",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8(output.stdout).unwrap();
    assert!(!report.contains(PASSWORD));
    serde_json::from_str(&report).unwrap()
}

#[test]
fn signs_with_a_temporary_file_identity_and_checks_explicit_trust() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    std::fs::write(root.join("letter.pdf"), one_page_pdf()).unwrap();
    let report = run(
        root,
        json!([
            {"tool":"sign_id_create","args":{"name":"Ephemeral QA Identity","password":PASSWORD,"path":"test.p12","key":"p256","years":1}},
            {"tool":"doc_open","args":{"path":"letter.pdf"}},
            {"tool":"sign_list","args":{"doc":1}},
            {"tool":"sign_document","args":{"doc":1,"id":"test.p12","password":PASSWORD,"out":"signed.pdf","reason":"Reviewed"}},
            {"tool":"sign_list","args":{"doc":1}},
            {"tool":"sign_trust","args":{"paths":["test.p12"],"password":PASSWORD}},
            {"tool":"sign_list","args":{"doc":1}},
            {"tool":"sign_trust","args":{"clear":true}},
            {"tool":"sign_list","args":{"doc":1}}
        ]),
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(0)["certificate"]["name"], "Ephemeral QA Identity");
    assert_eq!(result(2)["signed"], 0);
    assert_eq!(result(3)["signature"]["sub_filter"], "ETSI.CAdES.detached");
    assert_eq!(result(3)["signature"]["reason"], "Reviewed");
    assert_eq!(result(4)["signed"], 1);
    assert_eq!(result(4)["signatures"][0]["status"], "unknown");
    assert_eq!(
        result(5)["trusted"][0]["sha256"],
        result(0)["certificate"]["sha256"]
    );
    assert_eq!(result(6)["all_valid"], true);
    assert_eq!(result(8)["all_valid"], false);
    assert!(root.join("signed.pdf").is_file());
}

#[test]
fn candidate_modifying_signed_pdf_bytes_invalidates_the_signature() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    run(
        root,
        json!([
            {"tool":"sign_id_create","args":{"name":"Integrity Fixture","password":PASSWORD,"path":"integrity.p12","key":"p256"}},
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"doc_set_info","args":{"doc":1,"key":"Title","value":"PDF-Verification-Fixture"}},
            {"tool":"sign_document","args":{"doc":1,"id":"integrity.p12","password":PASSWORD,"out":"signed.pdf"}}
        ]),
    );
    let mut bytes = std::fs::read(root.join("signed.pdf")).unwrap();
    let known = b"PDF-Verification-Fixture";
    let position = bytes
        .windows(known.len())
        .position(|region| region == known)
        .unwrap();
    bytes[position] = b'p';
    std::fs::write(root.join("changed.pdf"), bytes).unwrap();
    let result = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"changed.pdf"}},
            {"tool":"sign_list","args":{"doc":1}}
        ]),
    );
    let row = &result["steps"][1]["result"][0];
    assert_eq!(row["all_valid"], false);
    assert_eq!(row["signatures"][0]["status"], "invalid");
    assert_eq!(row["signatures"][0]["integrity_verified"], false);
}

// Only call the foreign provider. The current user's identity store stays private.
#[test]
fn foreign_native_identity_provider_is_empty() {
    let dir = FixtureDirectory::new();
    let provider = if cfg!(windows) {
        "sign_keychain_ids"
    } else {
        "sign_windows_ids"
    };
    let report = run(dir.path(), json!([{"tool":provider,"args":{}}]));
    let result = &report["steps"][0]["result"][0];
    assert_eq!(result["count"], 0);
    assert_eq!(result["ids"], json!([]));
}

#[test]
fn visible_certificate_binds_the_widget_and_document_permissions() {
    let dir = FixtureDirectory::new();
    let root = dir.path();
    let result = run(
        root,
        json!([
            {"tool":"sign_id_create","args":{"name":"Proof Reader","password":PASSWORD,"path":"proof.p12","key":"p256"}},
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"sign_document","args":{"doc":1,"password":PASSWORD,"id":"proof.p12","out":"proof.pdf","rect":[20,50,320,140],"page":1,"reason":"Reviewed","appearance":{"reason":true},"graphic":{"strokes":[[[0.1,0.1],[0.2,0.4],[0.8,0.2]]]},"certify":"form_fill"}},
            {"tool":"doc_open","args":{"path":"proof.pdf"}},
            {"tool":"sign_trust","args":{"paths":["proof.p12"],"password":PASSWORD}},
            {"tool":"sign_list","args":{"doc":2}}
        ]),
    );
    let signed = &result["steps"][5]["result"][0];
    assert_eq!(signed["all_valid"], true);
    let entry = &signed["signatures"][0];
    assert_eq!(entry["certify"], 2);
    assert_eq!(entry["visible"], true);
    assert_eq!(entry["reason"], "Reviewed");
    let pdf = lopdf::Document::load(root.join("proof.pdf")).unwrap();
    let permissions = pdf
        .catalog()
        .unwrap()
        .get_deref(b"Perms", &pdf)
        .unwrap()
        .as_dict()
        .unwrap();
    let certification = permissions
        .get_deref(b"DocMDP", &pdf)
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(certification.has(b"ByteRange"));
    let annots = pdf.get_page_annotations(pdf.get_pages()[&1]).unwrap();
    let appearance = annots
        .iter()
        .find_map(|a| a.get_deref(b"AP", &pdf).ok())
        .unwrap()
        .as_dict()
        .unwrap()
        .get_deref(b"N", &pdf)
        .unwrap()
        .as_stream()
        .unwrap();
    assert!(!appearance.get_plain_content().unwrap().is_empty());
}
