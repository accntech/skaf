use std::path::Path;
use std::process::{Command, Output};

use lopdf::{Document, LoadOptions};
use serde_json::{Value, json};

use crate::support::FixtureDirectory;

const OPEN: &str = "example-opening-pass";
const OWNER: &str = "example-permissions-pass";

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(crate::support::program())
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn successful(root: &Path, args: &[&str]) -> Output {
    let output = run(root, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn protected_pdf(root: &Path, copy: bool) {
    super::audit::fixture(
        &root.join("source.pdf"),
        b"BT /F1 12 Tf 28 52 Td (Example label) Tj ET",
        None,
    );
    let steps = json!([
        {"tool":"doc_open","args":{"path":"source.pdf"}},
        {"tool":"doc_protect","args":{
            "doc":1,"open_password":OPEN,"permissions_password":OWNER,"copy":copy,"changes":"pages"
        }},
        {"tool":"doc_save","args":{"doc":1,"path":"protected.pdf","full":true}}
    ]);
    std::fs::write(root.join("protection.json"), steps.to_string()).unwrap();
    successful(root, &["run", "--script", "protection.json"]);
}

#[test]
fn candidate_top_level_commands_open_protected_pdfs_with_the_supplied_password() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    protected_pdf(root, true);

    for (args, expected) in [
        (vec!["info", "protected.pdf"], "requires --password"),
        (
            vec!["info", "protected.pdf", "--password", "wrong"],
            "password is incorrect",
        ),
    ] {
        let output = run(root, &args);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }

    let output = successful(root, &["info", "protected.pdf", "--password", OPEN]);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["encrypted"], true);
    assert_eq!(report["pages"], 1);
    successful(root, &["text", "protected.pdf", "--password", OPEN]);
    successful(root, &["audit", "protected.pdf", "--password", OWNER]);
    successful(
        root,
        &[
            "render",
            "protected.pdf",
            "--password",
            OPEN,
            "--page",
            "1",
            "--out",
            "page.png",
        ],
    );
    assert!(root.join("page.png").is_file());
    successful(
        root,
        &[
            "extract",
            "protected.pdf",
            "--password",
            OPEN,
            "--pages",
            "1",
            "--out",
            "part.pdf",
        ],
    );
    assert_eq!(
        Document::load(root.join("part.pdf"))
            .unwrap()
            .get_pages()
            .len(),
        1
    );
    successful(
        root,
        &["split", "protected.pdf", "--password", OPEN, "--every", "1"],
    );
    assert!(root.join("protected-p1.pdf").is_file());
    successful(
        root,
        &[
            "edit",
            "protected.pdf",
            "--password",
            OWNER,
            "--rotate",
            "1:90",
            "--out",
            "edited.pdf",
        ],
    );
    assert!(
        Document::load(root.join("edited.pdf"))
            .unwrap()
            .is_encrypted()
    );
    let edited =
        Document::load_with_options(root.join("edited.pdf"), LoadOptions::with_password(OPEN))
            .unwrap();
    let page = edited.get_pages()[&1];
    assert_eq!(
        edited
            .get_dictionary(page)
            .unwrap()
            .get(b"Rotate")
            .unwrap()
            .as_i64()
            .unwrap(),
        90
    );
}

#[test]
fn candidate_a_valid_opening_password_does_not_grant_restricted_operations() {
    let directory = FixtureDirectory::new();
    let root = directory.path();
    protected_pdf(root, false);

    let output = run(root, &["text", "protected.pdf", "--password", OPEN]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("don't allow copying"));
    let output = run(
        root,
        &[
            "edit",
            "protected.pdf",
            "--password",
            OPEN,
            "--out",
            "edited.pdf",
        ],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("permissions password"));
    assert!(!root.join("edited.pdf").exists());
}
