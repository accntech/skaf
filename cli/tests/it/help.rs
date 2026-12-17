//! `--help` prints the full usage to stdout and succeeds; an unknown command fails with
//! a pointer to `--help` on stderr.

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_baya-pdf-cli");

fn run(args: &[&str]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn help_flags_print_full_usage_to_stdout() {
    for args in [
        &["--help"][..],
        &["-h"],
        &["help"],
        &["render", "--help"],
        &["check", "-h"],
    ] {
        let out = run(args);
        assert!(out.status.success(), "{args:?} exited {:?}", out.status);
        let stdout = text(&out.stdout);
        // Per-command options, not just the command list.
        assert!(
            stdout.contains("baya-pdf-cli render <file.pdf> --page N"),
            "{args:?}: {stdout}"
        );
        assert!(stdout.contains("--every N"), "{args:?}: {stdout}");
        assert!(out.stderr.is_empty(), "{args:?}: {}", text(&out.stderr));
    }
}

#[test]
fn no_command_prints_usage() {
    let out = run(&[]);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert!(text(&out.stdout).contains("baya-pdf-cli render <file.pdf> --page N"));
}

#[test]
fn headless_cli_lists_and_dispatches_local_commands() {
    let out = run(&["--help"]);
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("baya-pdf-cli run    --script steps.json"),
        "{stdout}"
    );
    for name in ["mcp", "ui"] {
        assert!(
            !stdout.contains(&format!("baya-pdf-cli {name} ")),
            "{stdout}"
        );
        let out = run(&[name]);
        assert!(!out.status.success());
        assert!(text(&out.stderr).contains(&format!("unknown command '{name}'")));
    }
}

#[test]
fn tools_lists_local_json_schemas() {
    let out = run(&["tools"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let tools: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    for name in ["doc_open", "doc_batch"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["input_schema"]["type"], "object");
    }
}

#[test]
fn unknown_command_names_it_and_points_to_help() {
    let out = run(&["frobnicate"]);
    assert!(!out.status.success());
    let stderr = text(&out.stderr);
    assert!(stderr.contains("unknown command 'frobnicate'"), "{stderr}");
    assert!(stderr.contains("baya-pdf-cli --help"), "{stderr}");
}
