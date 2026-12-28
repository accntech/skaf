use crate::support::{FixtureDirectory, describe, invoke, one_page_pdf};
use serde_json::Value;

#[test]
fn backend_check_writes_a_report_from_the_child_result() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("ready.pdf"), one_page_pdf()).unwrap();
    let output = invoke(
        &["check", "ready.pdf", "--json", "report.json"],
        Some(&directory),
    );
    assert!(output.status.success(), "{}", describe(&output));
    assert!(output.stdout.is_empty(), "{}", describe(&output));
    assert!(String::from_utf8_lossy(&output.stderr).contains("checked 1 files"));
    let report: Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("report.json")).unwrap())
            .unwrap();
    assert_eq!(report.as_array().unwrap().len(), 1);
    assert_eq!(report[0]["file"], "ready.pdf");
    assert_eq!(report[0]["status"], "ok");
    assert_eq!(report[0]["pages"], 1);
    assert_eq!(report[0]["failed_pages"], 0);
}

#[test]
fn candidate_check_preserves_an_input_used_as_the_report_path() {
    let directory = FixtureDirectory::new();
    let path = directory.path().join("input.pdf");
    let input = one_page_pdf();
    std::fs::write(&path, &input).unwrap();
    let output = invoke(
        &["check", "input.pdf", "--json", "./input.pdf"],
        Some(&directory),
    );
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert_eq!(std::fs::read(path).unwrap(), input);
}
