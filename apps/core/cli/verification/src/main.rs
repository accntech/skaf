//! Release and compatibility tooling. This crate never links into skaf-cli.
mod baseline;
mod compare_sources;
mod contract;
mod fonts;
#[cfg(unix)]
mod install;
#[cfg(unix)]
mod matrix;
#[cfg(unix)]
mod notices;
#[cfg(unix)]
mod package;
#[cfg(unix)]
mod preflight;
mod renderer;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;

#[derive(Parser)]
#[command(about = "Check, qualify and package the standalone Skaf CLI")]
struct Options {
    #[command(subcommand)]
    action: Action,
}

#[cfg(unix)]
#[derive(Clone, Copy, clap::ValueEnum)]
enum Profile {
    Debug,
    Release,
}

#[derive(Subcommand)]
enum Action {
    /// Verify the source tree and optionally compare against the original crate archive.
    VerifyRenderer { archive: Option<PathBuf> },
    /// Compare authored code with the pinned revision in a local Git repository.
    CompareSources { repository: PathBuf },
    /// Regenerate the two small TrueType embedding fixtures.
    MakeFont {
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Compare the command and automation contracts against the pinned reference.
    VerifyContract {
        #[arg(long)]
        reference: PathBuf,
        #[arg(long)]
        candidate: PathBuf,
        #[arg(long)]
        upstream: PathBuf,
        #[arg(long)]
        upstream_source: PathBuf,
        #[arg(long)]
        target: String,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Verify a disposable macOS archive, including isolated acceptance tests.
    #[cfg(unix)]
    Preflight {
        #[arg(long)]
        reference: PathBuf,
        #[arg(long)]
        upstream: PathBuf,
        #[arg(long)]
        upstream_source: PathBuf,
        #[arg(long)]
        output: PathBuf,
        /// Compare public identity lists in memory. Only pass/fail and counts are saved.
        #[arg(long)]
        compare_keychain: bool,
    },
    /// Measure successful and rejected calls for every tool on both binaries.
    #[cfg(unix)]
    ExerciseMatrix {
        #[arg(long)]
        preflight: PathBuf,
        #[arg(long)]
        reference: PathBuf,
        #[arg(long)]
        candidate: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        summary: Option<PathBuf>,
        #[arg(long)]
        archive: Option<PathBuf>,
    },
    /// Stage, verify and install the CLI with its matching licenses and archive.
    #[cfg(unix)]
    PackageMacos {
        profile: Profile,
        #[arg(long)]
        desktop: Option<PathBuf>,
        #[arg(long, requires = "desktop")]
        dmg: Option<PathBuf>,
        #[arg(long)]
        skip_build: bool,
        /// Run every packaging check without installing anything.
        #[arg(long, conflicts_with = "desktop")]
        check: bool,
    },
    /// Install a verified macOS desktop bundle and its optional disk image.
    #[cfg(unix)]
    InstallDesktopMacos {
        app: PathBuf,
        #[arg(long)]
        dmg: Option<PathBuf>,
    },
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

fn repo_root() -> &'static Path {
    root()
        .ancestors()
        .nth(3)
        .expect("CLI lives under apps/core/")
}

fn digest(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32768];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(&hash.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(encoded, "{byte:02x}").unwrap();
    }
    encoded
}

fn write_json(path: &Path, data: &Value) -> Result<()> {
    let mut contents = serde_json::to_vec_pretty(data)?;
    contents.push(b'\n');
    fs::write(path, contents).with_context(|| format!("writing {}", path.display()))
}

fn drain(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn capture(command: &mut Command, timeout_secs: u64) -> Result<Output> {
    let program = command.get_program().to_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {program:?}"))?;
    // Drain both pipes while the process runs, including large Cargo JSON streams.
    let stdout = drain(child.stdout.take().unwrap());
    let stderr = drain(child.stderr.take().unwrap());
    let status = match child.wait_timeout(Duration::from_secs(timeout_secs)) {
        Ok(Some(status)) => status,
        other => {
            let _ = child.kill();
            let _ = child.wait();
            other?;
            bail!("{program:?} exceeded {timeout_secs} seconds")
        }
    };
    Ok(Output {
        status,
        stdout: stdout
            .join()
            .map_err(|_| anyhow::anyhow!("stdout reader panicked"))??,
        stderr: stderr
            .join()
            .map_err(|_| anyhow::anyhow!("stderr reader panicked"))??,
    })
}

fn checked(command: &mut Command, timeout_secs: u64) -> Result<String> {
    let result = capture(command, timeout_secs)?;
    ensure!(
        result.status.success(),
        "{:?} exited with {}: {}",
        command.get_program(),
        result.status,
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(String::from_utf8(result.stdout)?)
}

fn run(command: &mut Command) -> Result<String> {
    checked(command, 120)
}

fn main() -> Result<()> {
    #[cfg(unix)]
    if std::env::current_exe()?
        .file_stem()
        .is_some_and(|name| name == "driver-cli")
    {
        return matrix::observe();
    }
    match Options::parse().action {
        Action::VerifyRenderer { archive } => {
            if let Some(path) = archive {
                renderer::compare_upstream(&path)?;
            }
            println!("{}", renderer::verify_tree()?);
            Ok(())
        }
        Action::CompareSources { repository } => compare_sources::compare(&repository),
        Action::MakeFont { output } => {
            fonts::generate(&output.unwrap_or_else(|| root().join("tests/support")))
        }
        Action::VerifyContract {
            reference,
            candidate,
            upstream,
            upstream_source,
            target,
            output,
        } => {
            let report = contract::verify(
                &reference.canonicalize()?,
                &candidate.canonicalize()?,
                &upstream.canonicalize()?,
                &upstream_source,
                &target,
            )?;
            if let Some(path) = output {
                write_json(&path, &report)?;
            }
            ensure!(contract::passed(&report), "contract verification failed");
            Ok(())
        }
        #[cfg(unix)]
        Action::Preflight {
            reference,
            upstream,
            upstream_source,
            output,
            compare_keychain,
        } => preflight::execute(
            &reference,
            &upstream,
            &upstream_source,
            &output,
            compare_keychain,
        ),
        #[cfg(unix)]
        Action::ExerciseMatrix {
            preflight,
            reference,
            candidate,
            output,
            summary,
            archive,
        } => matrix::execute(
            &preflight,
            &reference,
            &candidate,
            &output,
            summary.as_deref(),
            archive.as_deref(),
        ),
        #[cfg(unix)]
        Action::PackageMacos {
            profile,
            desktop,
            dmg,
            skip_build,
            check,
        } => package::execute(
            matches!(profile, Profile::Release),
            desktop,
            dmg,
            skip_build,
            check,
        ),
        #[cfg(unix)]
        Action::InstallDesktopMacos { app, dmg } => package::install_desktop(app, dmg),
    }
}
