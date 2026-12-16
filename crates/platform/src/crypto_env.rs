//! Keep user-supplied CPU flags out of the crypto runtime before initialization.

use std::ffi::OsStr;

pub const IA32CAP: &str = "OPENSSL_ia32cap";
pub const DROPPED: &str = "BAYA_PDF_DROPPED_OPENSSL_IA32CAP";

/// Start with the OS-detected crypto features on eligible x86 hosts. macOS keeps
/// the process launched by Finder because document events are addressed to it.
pub fn run_without_cpu_override() -> Option<i32> {
    if cfg!(not(all(any(target_arch = "x86", target_arch = "x86_64"), not(target_os = "macos")))) {
        return None;
    }
    let original = std::env::var_os(IA32CAP)?;
    match std::env::current_exe().and_then(|exe| restart(exe, &original)) {
        Ok(exit) => Some(exit),
        Err(error) => {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "Baya PDF could not restart without {IA32CAP}: {error}");
            None
        }
    }
}

fn restart(exe: std::path::PathBuf, original: &OsStr) -> std::io::Result<i32> {
    let mut command = std::process::Command::new(exe);
    command.args(std::env::args_os().skip(1)).env_remove(IA32CAP).env(DROPPED, shown(original));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        Ok(command.status()?.code().unwrap_or(1))
    }
}

/// A bounded diagnostic containing the removed override.
pub fn dropped() -> Option<String> {
    // The parent has already escaped the value. Cap and remove control
    // characters as well when this environment variable comes from outside Baya PDF.
    let flag = std::env::var_os(DROPPED)?;
    Some(flag.to_string_lossy().chars().take(640).filter(|c| !c.is_control()).collect())
}

fn shown(value: &OsStr) -> String {
    let value = value.to_string_lossy();
    let mut output = String::new();
    for ch in value.chars().take(64) {
        output.extend(ch.escape_debug());
    }
    output
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostic_does_not_inject_log_lines() {
        assert_eq!(super::shown(super::OsStr::new("x\ny")), "x\\ny");
        assert_eq!(super::shown(super::OsStr::new(&"0".repeat(500))).len(), 64);
    }
}
