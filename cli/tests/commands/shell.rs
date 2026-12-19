use crate::support::{describe, invoke, successful_stdout};

#[test]
fn shell_help_aliases_show_the_same_usage() {
    let full_help = invoke(&["--help"], None);
    let help = successful_stdout(&full_help);
    assert!(!help.trim().is_empty());
    for alias in [&[][..], &["-h"], &["help"], &["text", "--help"]] {
        let output = invoke(alias, None);
        assert_eq!(successful_stdout(&output), help, "invocation {alias:?}");
    }
}

#[test]
fn release_help_exposes_each_public_command() {
    let full_help = invoke(&["--help"], None);
    let help = successful_stdout(&full_help);
    let documented_commands: Vec<_> = help
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("skaf-cli "))
        .filter_map(|usage| usage.split_whitespace().next())
        .collect();
    for command in [
        "audit", "batch", "check", "combine", "edit", "extract", "info", "render", "run", "split",
        "text", "tools",
    ] {
        assert!(
            documented_commands.contains(&command),
            "help is missing {command}:\n{help}",
        );
    }
}

#[test]
fn shell_version_reports_the_binary_name_and_a_version() {
    let output = invoke(&["--version"], None);
    let version = successful_stdout(&output)
        .trim_end()
        .strip_prefix("skaf-cli ")
        .expect("version must start with the executable name");
    let numeric_components = version
        .split_once(['-', '+'])
        .map_or(version, |(release, _)| release);
    let numbers: Vec<_> = numeric_components.split('.').collect();
    assert_eq!(numbers.len(), 3, "expected major.minor.patch: {version}");
    assert!(
        numbers.iter().all(|number| number.parse::<u64>().is_ok()),
        "version components must be numeric: {version}",
    );
}

#[test]
fn shell_unknown_command_fails_on_stderr() {
    let name = "unregistered-example";
    let output = invoke(&[name], None);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert!(output.stdout.is_empty(), "{}", describe(&output));
    let error = std::str::from_utf8(&output.stderr).unwrap();
    assert!(error.contains(name), "{}", describe(&output));
    assert!(error.contains("--help"), "{}", describe(&output));
}
