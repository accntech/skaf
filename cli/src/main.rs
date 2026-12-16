//! baya-pdf-cli — headless Baya PDF.
//!
//! Usage: `baya-pdf-cli --help`, which prints `USAGE` below.
//!
//! `run` uses the local tool table (`baya-pdf-automation`). In `run`, values parse as
//! JSON when they can (`pages=[1,3]`, `degrees=90`) and are strings otherwise. A script runs its
//! steps in one session, so `doc_open` returns id 1, the next document id 2, and so on. A step's
//! `"out"` (like `--out`) saves its image there. With `--root DIR`, every path a tool or step
//! names, `"out"` included, must be inside DIR, and relative paths resolve inside it.
//!
//! `check` is the robustness harness: every file is opened, inspected and fully rendered in a
//! *separate child process* with a wall-clock timeout, so hangs, panics and aborts in any
//! dependency are observed and reported instead of taking the harness down.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]

mod all_or_none;
mod batch;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use baya_pdf_engine::export::ImageFormat;
use baya_pdf_engine::render::{PageRenderer, RenderConfig, RenderRequest, RequestKind, inspect};

mod check;
mod commands;
mod options;
mod run;

use check::{audit, check, check_one};
use commands::{combine, edit, extract, info, render, split, text};
use options::{OptionSpec, flag, validate_options};
use run::{automation, print_output, run, tools};

/// The full usage, printed by `--help` (also after a command, e.g. `render --help`).
const USAGE: &str = "\
Baya PDF command line

baya-pdf-cli info   <file.pdf> [--password PW]            document summary as JSON
                                                          (includes any declared PDF/A or PDF/UA level)
baya-pdf-cli render <file.pdf> --page N [--dpi 96] --out x.png [--password PW]
                      PNG, JPEG, TIFF or PAM output
baya-pdf-cli text   <file.pdf> [--page N] [--password PW]
                      extracted text with form feeds between pages
baya-pdf-cli edit   <in.pdf> --out out.pdf [--rotate 1,3:90] [--delete 2,4] [--move 5:1]
                      [--insert-blank 1] [--title T] [--author A] [--full] [--password PW]
                      (options run in order; page numbers refer to the document after the earlier options)
baya-pdf-cli combine <a.pdf> <b.pdf> … --out combined.pdf
baya-pdf-cli extract <in.pdf> --pages 1,3,5-8 --out out.pdf [--password PW]
                      pages and ranges in the order given
baya-pdf-cli split   <in.pdf> (--every N | --before 3,7) [--out-dir DIR] [--password PW]
baya-pdf-cli check  <files or dirs…> [--timeout 20] [--dpi 36] [--json out.json]
baya-pdf-cli audit  <file.pdf> [--password PW]            find faux redactions (fails when found)
baya-pdf-cli batch <files or dirs...> --steps convert,ocr,optimize --out-dir DIR
                      [--recursive] [--root DIR] [--stop-on-error]
                      [--ppi 150] [--quality 60] [--dpi 300] [--language en] [--ocr-all-pages] [--log FILE] [--dry-run]
baya-pdf-cli tools                                       local tools and their JSON Schemas
baya-pdf-cli run    <tool> [key=value …] [--root DIR] [--out image.png]
baya-pdf-cli run    --script steps.json [--root DIR] [--report]
                      Each script is a JSON array of tool calls. For example
                      [{\"tool\":\"doc_open\",\"args\":{\"path\":\"input.pdf\"}}]
                      With --root, relative tool paths resolve inside DIR.
                      Use --report to print one JSON document for the run.

Use --version to print the Baya PDF CLI version.";

fn main() -> ExitCode {
    // Before anything uses aws-lc: an `OPENSSL_ia32cap` naming a CPU feature this processor lacks
    // would stop it, so the CLI runs again without it (#2916, `baya_pdf_platform::crypto_env`).
    if let Some(code) = baya_pdf_platform::crypto_env::run_without_cpu_override() {
        std::process::exit(code);
    }
    // aws-lc detects the CPU's features here, where it used to before `main` (`init_crypto`).
    baya_pdf_engine::sign::init_crypto();
    // `std::env::args` panics on an argument that is not UTF-8 ("called `Result::unwrap()` on an
    // `Err` value"), which a Latin-1 file name is, and it panics while collecting them: even
    // `--help` ended that way. Such a name cannot be passed on either, since the paths here are
    // `str`, so it is a usage error (photocraft#1108).
    let mut args: Vec<String> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.into_string() {
            Ok(a) => args.push(a),
            Err(bad) => {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "baya-pdf-cli: `{}` is not valid UTF-8, so it cannot be used as an argument",
                    bad.to_string_lossy()
                );
                return ExitCode::FAILURE;
            }
        }
    }
    // `<command> --help` too; only right after the command, so a later `-h` (a value) still reaches it.
    let command = match args.get(1).map(String::as_str) {
        Some("--help" | "-h") => Some("--help"),
        _ => args.first().map(String::as_str),
    };
    let result = match command {
        None | Some("--help" | "-h" | "help") => stdout_line(format_args!("{USAGE}")),
        Some("info") => info(&args[1..]),
        Some("render") => render(&args[1..]),
        Some("text") => text(&args[1..]),
        Some("edit") => edit(&args[1..]),
        Some("combine") => combine(&args[1..]),
        Some("extract") => extract(&args[1..]),
        Some("split") => split(&args[1..]),
        Some("check") => check(&args[1..]),
        Some("check-one") => check_one(&args[1..]),
        Some("audit") => audit(&args[1..]),
        Some("tools") => tools(),
        Some("run") => run(&args[1..]),
        Some("batch") => batch::run(&args[1..]),
        Some("--version") => version(),
        Some(other) => Err(format!("unknown command '{other}'; see baya-pdf-cli --help").into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Stdout(e)) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(std::io::stderr().lock(), "baya-pdf-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

// Keep stdout errors typed: a closed pipe is normal, but file and command errors still fail.
#[derive(Debug)]
enum CliError {
    Message(String),
    Stdout(std::io::Error),
}

impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::Message(message.to_string())
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
            Self::Stdout(error) => write!(f, "stdout: {error}"),
        }
    }
}

fn stdout_line(line: std::fmt::Arguments<'_>) -> Result<(), CliError> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .map_err(CliError::Stdout)
}

fn version() -> Result<(), CliError> {
    stdout_line(format_args!("baya-pdf-cli {}", env!("CARGO_PKG_VERSION")))
}
