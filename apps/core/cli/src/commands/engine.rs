//! Adapter for optional, version-matched Skaf engines. The standalone CLI
//! remains buildable without the desktop dependency graph or an MCP runtime.
use crate::Error;
use std::process::Command;

pub(super) fn execute(command: &str, options: &[String]) -> Result<(), Error> {
    let mut args = options.iter();
    let mut service = std::env::current_exe().map_err(|error| error.to_string())?;
    service.set_file_name(format!("skaf-mcp{}", std::env::consts::EXE_SUFFIX));
    let mut process = Command::new(&service);
    if command == "tools" {
        process.arg("--list");
    } else {
        let name = args
            .next()
            .filter(|name| !name.starts_with('-'))
            .ok_or_else(|| "run --engine requires a tool name".to_owned())?;
        process.arg("--call").arg(name);
    }
    // Only pass folder switches. In particular an argument may never change
    // the service mode or start a long-running stdio connection.
    while let Some(flag) = args.next() {
        if !matches!(flag.as_str(), "--root" | "--write-root") {
            return Err(format!("unknown engine option {flag}").into());
        }
        let folder = args
            .next()
            .ok_or_else(|| format!("{flag} needs a folder"))?;
        process.arg(flag).arg(folder);
    }
    let status = process.status().map_err(|error| {
        format!(
            "cannot launch {} ({error}). Install skaf-mcp beside skaf-cli.",
            service.display()
        )
    })?;
    if !status.success() {
        return Err("engine command failed".to_owned().into());
    }
    Ok(())
}
