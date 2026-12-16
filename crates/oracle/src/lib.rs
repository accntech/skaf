//! Find independent PDF tools for tests. Every missing tool produces a diagnostic.
//!
//! ```no_run
//! # fn main() {
//! let qpdf = baya_pdf_oracle::or_skip!(baya_pdf_oracle::qpdf());
//! let result = qpdf.command().arg("--check").arg("sample.pdf").status();
//! # let _ = result;
//! # }
//! ```

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod pixels;

use std::fmt::{Display, Formatter};
use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Presence of this variable makes missing tools fail their tests.
pub const REQUIRED_VAR: &str = "BAYA_PDF_ORACLES_REQUIRED";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Oracle {
    program: &'static str,
    version: String,
}

impl Oracle {
    pub fn program(&self) -> &'static str {
        self.program
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn command(&self) -> Command {
        Command::new(self.program)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Absent {
    program: &'static str,
    cause: String,
    required: bool,
}

impl Absent {
    pub fn program(&self) -> &'static str {
        self.program
    }

    pub fn required(&self) -> bool {
        self.required
    }

    fn install_hint(program: &str) -> &'static str {
        match program {
            "pdftoppm" | "pdftotext" => "apt install poppler-utils or brew install poppler",
            "qpdf" => "apt install qpdf or brew install qpdf",
            _ => "install the tool and add it to PATH",
        }
    }
}

impl Display for Absent {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let heading = if self.required { "required oracle failure" } else { "skipping test" };
        write!(f, "{heading}: {:?} {}; {}. Policy variable: {REQUIRED_VAR}", self.program, self.cause, Self::install_hint(self.program))
    }
}

const PROBE_WAIT: Duration = Duration::from_secs(3);
const VERSION_LIMIT: u64 = 4096;

struct Probe(Child);

impl Drop for Probe {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Capture a single bounded line on a separate thread so one pipe cannot block the other.
fn report_version(pipe: impl Read + Send + 'static) -> io::Result<mpsc::Receiver<String>> {
    let (send, recv) = mpsc::channel();
    std::thread::Builder::new().name("baya-pdf-oracle-version".into()).spawn(move || {
        let mut line = Vec::new();
        let _ = BufReader::new(pipe.take(VERSION_LIMIT)).read_until(b'\n', &mut line);
        let version = String::from_utf8_lossy(&line);
        let _ = send.send(version.trim().chars().flat_map(char::escape_debug).collect());
    })?;
    Ok(recv)
}

fn probe_version(mut command: Command, wait: Duration) -> io::Result<String> {
    let mut probe = Probe(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?);
    let missing_pipe = || io::Error::other("version output capture was unavailable");
    let stdout = report_version(probe.0.stdout.take().ok_or_else(missing_pipe)?)?;
    let stderr = report_version(probe.0.stderr.take().ok_or_else(missing_pipe)?)?;
    let start = Instant::now();
    while probe.0.try_wait()?.is_none() {
        let remaining = wait.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "version process did not exit"));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }

    let line = |pipe: &mpsc::Receiver<_>| pipe.recv_timeout(wait.saturating_sub(start.elapsed())).unwrap_or_default();
    let version: String = line(&stdout);
    // qpdf writes to stdout. Poppler reports the version on stderr.
    Ok(if version.is_empty() { line(&stderr) } else { version })
}

/// Resolve a tool name through the process search path and check that it can run.
/// The version is informational. A nonzero exit code can still identify an available tool.
pub fn find(program: &'static str, version_arg: &str) -> Result<Oracle, Absent> {
    let absent = |cause| Absent {
        program,
        cause,
        required: std::env::var_os(REQUIRED_VAR).or_else(|| std::env::var_os("PDFOX_ORACLES_REQUIRED")).is_some(),
    };
    let valid = !program.is_empty()
        && program.bytes().any(|b| b.is_ascii_alphanumeric())
        && program.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    if !valid {
        return Err(absent("requires a simple executable name for PATH lookup".into()));
    }

    let mut command = Command::new(program);
    command.arg(version_arg);
    let version = probe_version(command, PROBE_WAIT).map_err(|error| {
        let reason = match error.kind() {
            io::ErrorKind::NotFound => "is not on PATH",
            io::ErrorKind::TimedOut => "did not answer its version check",
            _ => "could not be used",
        };
        absent(format!("{reason} ({error})"))
    })?;
    Ok(Oracle { program, version })
}

pub fn qpdf() -> Result<Oracle, Absent> {
    find("qpdf", "--version")
}

pub fn pdftoppm() -> Result<Oracle, Absent> {
    find("pdftoppm", "-v")
}

pub fn pdftotext() -> Result<Oracle, Absent> {
    find("pdftotext", "-v")
}

/// Bind an available tool. Missing optional tools return early from the calling test.
#[macro_export]
macro_rules! or_skip {
    ($probe:expr $(,)?) => {{
        let checked: ::core::result::Result<$crate::Oracle, $crate::Absent> = $probe;
        let ::core::result::Result::Ok(tool) = checked else {
            if let ::core::result::Result::Err(reason) = checked {
                if reason.required() {
                    ::core::panic!("{reason}");
                }
                ::std::eprintln!("{reason}");
            }
            return;
        };
        tool
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_reader_keeps_the_first_line_and_caps_output() {
        let version = report_version(&b"first\nsecond"[..]).unwrap();
        assert_eq!(version.recv().unwrap(), "first");
        let large = "x".repeat(64_000).into_bytes();
        let capped = report_version(std::io::Cursor::new(large)).unwrap();
        assert_eq!(capped.recv().unwrap().len(), VERSION_LIMIT as usize);
    }

    #[test]
    #[cfg(unix)]
    fn probe_cancels_a_tool_that_does_not_exit() {
        let mut command = Command::new("sleep");
        command.arg("60");
        let error = probe_version(command, Duration::from_millis(50)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    /// The one behaviour the crate exists for: absence is never silent, and which of the two loud
    /// forms it takes is decided by the environment variable.
    #[test]
    fn a_missing_oracle_is_fatal_exactly_when_it_is_required() {
        let optional = Absent { program: "qpdf", cause: "is not on PATH".into(), required: false };
        let required = Absent { required: true, ..optional.clone() };

        assert!(!optional.required());
        assert!(required.required());

        // Both say what is wrong and how to fix it; only the required one calls itself a failure.
        let (opt, req) = (optional.to_string(), required.to_string());
        assert!(opt.contains("skipping"), "{opt}");
        assert!(opt.contains("apt install qpdf"), "{opt}");
        assert!(opt.contains(REQUIRED_VAR), "{opt}");
        assert!(req.contains("required"), "{req}");
        assert!(req.contains("failure"), "{req}");
        assert!(!req.contains("skipping"), "{req}");
    }

    /// A tool that does not exist is reported as absent rather than hanging or panicking, and the
    /// reason names the program.
    #[test]
    fn a_program_that_does_not_exist_is_absent_with_a_reason() {
        let Err(absent) = find("baya-pdf-no-such-oracle-binary", "--version") else {
            panic!("a nonexistent program must not be reported as present");
        };
        assert_eq!(absent.program(), "baya-pdf-no-such-oracle-binary");
        let text = absent.to_string();
        assert!(text.contains("baya-pdf-no-such-oracle-binary"), "{text}");
        assert!(text.contains("not on PATH"), "{text}");
    }

    /// Hostile and odd program names must not panic, hang or be mistaken for a working oracle.
    #[test]
    fn hostile_program_names_are_absent_not_a_panic() {
        for name in ["", " ", "\0bad", "../../etc/passwd", &"x".repeat(4096)] {
            // `find` takes a 'static str; leak the generated ones, which is fine in a test.
            let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
            let found = find(name, "--version");
            if let Ok(o) = found {
                // Nothing by these names should run; if one somehow does, it must still be sane.
                assert_eq!(o.program(), name);
            }
        }
    }

    /// The install hint is specific per tool, so a skip notice is actionable.
    #[test]
    fn every_known_oracle_has_an_install_hint() {
        for p in ["qpdf", "pdftoppm", "pdftotext"] {
            let hint = Absent::install_hint(p);
            assert!(hint.contains("install"), "{p}: {hint}");
            assert_ne!(hint, Absent::install_hint("something-else"), "{p} needs its own hint");
        }
    }

    /// Probing is read-only and repeatable: asking twice gives the same answer.
    #[test]
    fn probing_is_stable() {
        let a = qpdf().map(|o| o.program());
        let b = qpdf().map(|o| o.program());
        assert_eq!(a.is_ok(), b.is_ok());
        if let (Ok(a), Ok(b)) = (a, b) {
            assert_eq!(a, b);
        }
    }
}
