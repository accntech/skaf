use std::{path::Path, process::Command};

use serde_json::{Value, json};

const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

fn run(directory: &Path, root: Option<&Path>, steps: Value) -> Vec<Value> {
    std::fs::write(directory.join("models.json"), steps.to_string()).unwrap();
    let program = crate::support::program();
    let mut command = Command::new(program);
    command
        .current_dir(directory)
        .args(["run", "--script", "models.json", "--report"]);
    if let Some(root) = root {
        command.arg("--root").arg(root);
    }
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["ok"], true);
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"][0].clone())
        .collect()
}

fn manifest(root: &Path, folder: &str, body: &str) {
    let folder = root.join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("skaf-ocr-model.txt"), body).unwrap();
}

#[test]
fn lists_models_in_order_and_reports_verification_and_shadowing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "models/a",
        &format!(
            "name=grande\nengine=tesseract\nlabel=Grande OCR\nlanguages=en, fr\nlicense=MIT\nversion=2\nsha256 = data/a model.bin {HELLO}\noptional=example\n"
        ),
    );
    std::fs::create_dir(root.join("models/a/data")).unwrap();
    std::fs::write(root.join("models/a/data/a model.bin"), b"hello").unwrap();
    manifest(root, "models/b", "name=grande\nengine=ocrs\n");
    manifest(
        root,
        "models/c",
        &format!("name=petit\nengine=tesseract\nsha256 = output.bin {HELLO}\n"),
    );
    std::fs::write(root.join("models/c/output.bin"), b"changed").unwrap();
    manifest(
        root,
        "models/d",
        &format!("name=refused\nengine=tesseract\nsha256 = ../../output.bin {HELLO}\n"),
    );
    std::fs::create_dir(root.join("models/ocrs")).unwrap();
    let list = run(
        root,
        None,
        json!([
            {"tool":"ocr_models","args":{"folder":"models"}},
            {"tool":"ocr_models","args":{"folder":"models","verify":false}}
        ]),
    );
    let scan = &list[0];
    assert_eq!(scan["roots"], json!(["models"]));
    assert_eq!(
        scan["models"][0],
        json!({"name":"grande","engine":"tesseract","label":"Grande OCR","languages":["en","fr"],
        "licence":"MIT","version":"2","folder":"models/a","root":"models","listed_files":1,"verified":true})
    );
    assert_eq!(scan["models"][1]["verified"], false);
    assert!(
        scan["models"][1]["unverified"]
            .as_str()
            .unwrap()
            .contains(&format!("the manifest says {HELLO}"))
    );
    assert_eq!(scan["models"][2]["name"], "ocrs");
    assert_eq!(
        scan["shadowed"],
        json!([{"name":"grande","folder":"models/b","shadowed_by":"models/a"}])
    );
    assert!(scan["notes"][0].as_str().unwrap().contains("optional"));
    assert!(
        scan["notes"][1]
            .as_str()
            .unwrap()
            .contains("must be a relative path")
    );
    assert_eq!(
        list[1]["models"][0]["unverified"],
        "verification was not requested"
    );
}

#[cfg(unix)]
#[test]
fn scan_reports_outside_roots_and_refuses_linked_models_and_files() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    manifest(dir.path(), "outside", "name=external\nengine=tesseract\n");
    manifest(
        &root,
        "models/linked-file",
        &format!("name=linked\nengine=tesseract\nsha256 = model.bin {HELLO}\n"),
    );
    symlink(dir.path().join("outside"), root.join("models/alias")).unwrap();
    let external = dir.path().join("outside/model.bin");
    std::fs::write(&external, b"hello").unwrap();
    symlink(external, root.join("models/linked-file/model.bin")).unwrap();
    let list = run(
        dir.path(),
        Some(&root),
        json!([
            {"tool":"ocr_models","args":{"folder":"models"}}
        ]),
    );
    assert_eq!(list[0]["models"].as_array().unwrap().len(), 1);
    assert_eq!(list[0]["models"][0]["name"], "linked");
    assert_eq!(list[0]["models"][0]["verified"], false);
    let refusal = list[0]["models"][0]["unverified"].as_str().unwrap();
    assert!(refusal.contains("model.bin") && refusal.contains("outside"));
    assert_eq!(list[0]["outside"], 1);
}
