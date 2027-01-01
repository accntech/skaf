use crate::support::{FixtureDirectory, invoke, successful_stdout};
use serde_json::Value;

// This is a local regression fixture. The release verifier independently
// checks the qualified regression reference and its digest before promotion.
#[test]
fn candidate_commands_and_wire_contracts_match_the_checked_in_inventory() {
    let baseline: Value =
        serde_json::from_str(include_str!("../../../verification/BASELINE.json")).unwrap();
    let output = invoke(&["--help"], None);
    let commands: std::collections::BTreeSet<_> = successful_stdout(&output)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (program, command) = (words.next()?, words.next()?);
            (program == "skaf-cli" && !command.starts_with('-')).then_some(command)
        })
        .collect();
    assert_eq!(
        serde_json::json!(commands),
        baseline["reviewed_commands"]
    );

    let expected: std::collections::BTreeMap<String, Value> =
        serde_json::from_str(include_str!("tools.json")).unwrap();
    let output = invoke(&["tools"], None);
    let tools: Vec<Value> = serde_json::from_str(successful_stdout(&output)).unwrap();
    let mut remaining = expected;
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let contract = remaining
            .remove(name)
            .unwrap_or_else(|| panic!("new or duplicate tool {name}"));
        for key in ["command", "read_only", "input_schema"] {
            assert_eq!(tool.get(key), contract.get(key), "{name} changed {key}");
        }
    }
    assert!(
        remaining.is_empty(),
        "removed tools: {:?}",
        remaining.keys()
    );
}

#[test]
fn release_tool_registry_contains_the_reference_public_set() {
    let output = invoke(&["tools"], None);
    let tools: Vec<Value> = serde_json::from_str(successful_stdout(&output)).unwrap();
    let names: std::collections::BTreeSet<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), tools.len(), "duplicate tool name");
    assert_eq!(
        names.len(),
        233,
        "reference tool count has not been reached"
    );
    for name in [
        "doc_open",
        "doc_info",
        "doc_batch",
        "page_rotate",
        "js_enabled",
        "xfa_to_static",
    ] {
        assert!(names.contains(name), "missing reference tool {name}");
    }
}

#[test]
fn missing_required_arguments_fail_at_the_first_step_without_output_files() {
    let catalog = invoke(&["tools"], None);
    let tools: Vec<Value> = serde_json::from_str(successful_stdout(&catalog)).unwrap();
    let dir = FixtureDirectory::new();
    let mut unexpected = vec![];
    let mut checked = 0;
    for entry in tools {
        if !entry["input_schema"]["required"]
            .as_array()
            .is_some_and(|args| !args.is_empty())
        {
            continue;
        }
        let name = entry["name"].as_str().unwrap();
        assert!(!matches!(name, "sign_keychain_ids" | "sign_windows_ids"));
        let steps = serde_json::json!([{"tool":name,"args":{}},{"tool":"doc_list"}]);
        std::fs::write(dir.path().join("empty.json"), steps.to_string()).unwrap();
        let command = invoke(
            &["run", "--root", ".", "--script", "empty.json", "--report"],
            Some(&dir),
        );
        let report: Value = serde_json::from_slice(&command.stdout).unwrap_or_default();
        if command.status.success()
            || report["ok"] != false
            || report["steps"][0]["status"] != "error"
            || report["steps"][0]["tool"] != name
            || report["steps"][1]["status"] != "skipped"
        {
            unexpected.push(name.to_owned());
        }
        checked += 1;
    }
    assert_eq!(checked, 217);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(
        unexpected.is_empty(),
        "missing-argument behavior differed for {unexpected:?}"
    );
}

#[test]
fn omitted_and_null_arguments_use_defaults() {
    let dir = FixtureDirectory::new();
    let steps = serde_json::json!([
        {"tool":"doc_list"}, {"tool":"doc_list","args":null}, {"tool":"doc_list","args":{}}
    ]);
    std::fs::write(dir.path().join("defaults.json"), steps.to_string()).unwrap();
    let output = invoke(
        &["run", "--script", "defaults.json", "--report"],
        Some(&dir),
    );
    let report: Value = serde_json::from_str(successful_stdout(&output)).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["steps"].as_array().unwrap().len(), 3);
    for step in report["steps"].as_array().unwrap() {
        assert_eq!(step["result"], serde_json::json!([{"documents":[]}]));
    }
}

#[test]
fn arrays_never_dispatch_even_to_zero_argument_tools() {
    let catalog = invoke(&["tools"], None);
    let tools: Vec<Value> = serde_json::from_str(successful_stdout(&catalog)).unwrap();
    assert_eq!(tools.len(), 233);
    let dir = FixtureDirectory::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let steps = serde_json::json!([{"tool":name,"args":[]},{"tool":"doc_list"}]);
        std::fs::write(dir.path().join("array.json"), steps.to_string()).unwrap();
        let output = invoke(
            &["run", "--root", ".", "--script", "array.json", "--report"],
            Some(&dir),
        );
        assert!(!output.status.success(), "{name}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], false, "{name}");
        let bad = &report["steps"][0];
        assert_eq!(bad["tool"], name);
        assert_eq!(bad["status"], "error", "{name}");
        assert!(
            bad["error"].as_str().unwrap().contains("JSON object"),
            "{name}"
        );
        assert_eq!(report["steps"][1]["status"], "skipped", "{name}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
