use std::env;
use std::fs::{self, File};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::super::native::{OUTPUT_LIMIT, Run, WorkDir, oversized, read_pdf, run_bounded};
use super::{Application, CreateError, log_message};

enum ConversionOutcome {
    Unavailable,
    Exported,
    Failed(String),
    RetainForRecovery(String),
}

impl ConversionOutcome {
    fn from_run(result: std::io::Result<Run>, log: &Path, recovery: &Path, timeout: Duration) -> Self {
        let reason = match result {
            Ok(Run::Exited(status)) if status.code() == Some(42) => return Self::Unavailable,
            Ok(Run::Exited(status)) if status.success() => return Self::Exported,
            Ok(Run::Exited(status)) => {
                let log = log_message(log);
                if log.is_empty() { format!("couldn't export a PDF ({status})") } else { format!("couldn't export a PDF: {log}") }
            }
            Ok(Run::TimedOut) => format!("didn't finish within {} seconds", timeout.as_secs()),
            Ok(Run::TooLarge) => format!("export was stopped because {}", oversized()),
            Err(err) => format!("couldn't complete PowerShell automation: {err}"),
        };
        if recovery.is_file() { Self::RetainForRecovery(reason) } else { Self::Failed(reason) }
    }
}

pub(super) fn convert(
    app: Application,
    extension: &str,
    bytes: &[u8],
    timeout: Duration,
    error: &impl Fn(String) -> CreateError,
) -> Result<Option<Vec<u8>>, CreateError> {
    let prepare_error = |err| error(format!("couldn't prepare its temporary conversion files: {err}"));
    let mut job = WorkDir::new().map_err(prepare_error)?;
    let input = job.0.join(format!("document.{extension}"));
    let output_dir = job.0.join("out");
    let output = output_dir.join("document.pdf");
    let script = job.0.join("convert.ps1");
    let recovery = job.0.join("recovery.json");
    let log_path = job.0.join("conversion.log");
    fs::write(&input, bytes).map_err(prepare_error)?;
    fs::create_dir(&output_dir).map_err(prepare_error)?;
    fs::write(&script, include_str!("windows.ps1")).map_err(prepare_error)?;
    let log = File::create(&log_path).map_err(prepare_error)?;
    let root = env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let mut command = Command::new(root.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-STA", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .env("SKAF_OFFICE_APP", app.to_string())
        .env("SKAF_OFFICE_INPUT", input)
        .env("SKAF_OFFICE_OUTPUT", &output)
        .env("SKAF_OFFICE_RECOVERY", &recovery)
        .env("SKAF_OFFICE_TIMEOUT_MS", timeout.as_millis().to_string())
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(prepare_error)?)
        .stderr(log)
        .creation_flags(0x0800_0000);
    // COM may reuse an Office process with a user's open work. Stop only the automation worker.
    let result = run_bounded(command, timeout, Some((&output_dir, OUTPUT_LIMIT)), false);
    match ConversionOutcome::from_run(result, &log_path, &recovery, timeout) {
        ConversionOutcome::Unavailable => Ok(None),
        ConversionOutcome::Exported => read_pdf(&output, error).map(Some),
        ConversionOutcome::Failed(reason) => Err(error(reason)),
        ConversionOutcome::RetainForRecovery(reason) => {
            job.retain();
            Err(error(format!("{reason}. Office settings and the staged copy were retained at {}", job.0.display())))
        }
    }
}
