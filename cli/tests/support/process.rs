use std::path::PathBuf;
use std::process::{Command, Output};

use super::FixtureDirectory;

pub fn program() -> PathBuf {
    match std::env::var_os("SKAF_CLI_UNDER_TEST") {
        Some(path) => {
            let path = PathBuf::from(path);
            assert!(
                path.is_absolute(),
                "SKAF_CLI_UNDER_TEST needs an absolute path"
            );
            path
        }
        None => PathBuf::from(env!("CARGO_BIN_EXE_skaf-cli")),
    }
}

pub fn invoke(args: &[&str], directory: Option<&FixtureDirectory>) -> Output {
    let program = program();
    let mut command = Command::new(&program);
    command.args(args);
    if let Some(directory) = directory {
        command.current_dir(directory.path());
    }
    command
        .output()
        .unwrap_or_else(|error| panic!("cannot run {} {args:?}: {error}", program.display()))
}

pub fn describe(output: &Output) -> String {
    format!(
        "{}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

pub fn successful_stdout(output: &Output) -> &str {
    assert!(output.status.success(), "{}", describe(output));
    assert!(output.stderr.is_empty(), "{}", describe(output));
    std::str::from_utf8(&output.stdout).expect("stdout must be UTF-8")
}
