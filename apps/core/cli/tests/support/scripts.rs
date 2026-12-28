use std::{fs, path::Path, process::Command};

use serde_json::Value;

use super::program;

fn report(directory: &Path, steps: Value, expect_success: bool) -> Value {
    fs::write(directory.join("steps.json"), steps.to_string()).unwrap();
    let output = Command::new(program())
        .args(["run", "--root", ".", "--script", "steps.json", "--report"])
        .current_dir(directory)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        expect_success,
        "{}",
        super::describe(&output)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn first_results(report: &Value) -> Vec<Value> {
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"][0].clone())
        .collect()
}

pub fn script(directory: &Path, steps: Value) -> Value {
    report(directory, steps, true)
}

pub fn script_results(directory: &Path, steps: Value, expect_success: bool) -> Vec<Value> {
    first_results(&report(directory, steps, expect_success))
}

pub fn run_with_local_home(dir: &Path, steps: Value) -> Vec<Value> {
    fs::write(dir.join("test.json"), steps.to_string()).unwrap();
    let output = Command::new(program())
        .current_dir(dir)
        .env("HOME", dir)
        .args(["run", "--script", "test.json", "--report", "--root", "."])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", super::describe(&output));
    first_results(&serde_json::from_slice(&output.stdout).unwrap())
}
