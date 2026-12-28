//! Independent bootstrap for commands that must run before Cargo can resolve Skaf.
#![forbid(unsafe_code)]

mod benchmark;
mod check;
mod generate;
mod guide;
mod licenses;
mod native_word;
mod patches;
mod random;
mod upstreams;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use clap::Parser;

#[derive(Parser)]
#[command(
    name = "cargo xtask",
    bin_name = "cargo xtask",
    about = "Skaf development tools"
)]
enum Task {
    /// Verify or reconstruct the patched Cargo dependencies.
    Prepare {
        /// Only use existing source caches.
        #[arg(long)]
        offline: bool,
        /// Verify without writing files or downloading sources.
        #[arg(long)]
        check: bool,
    },
    /// Build the desktop workspace and the independently locked CLI.
    Build {
        /// Build only the desktop app and its dependencies.
        #[arg(long)]
        desktop_only: bool,
        #[arg(long)]
        release: bool,
        #[arg(long)]
        offline: bool,
    },
    /// Prepare dependencies and pass the remaining arguments to Cargo.
    #[command(disable_help_flag = true)]
    Cargo {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    /// Collect notices for the native desktop build.
    Licenses { output: PathBuf },
    /// Generate the six-page Alpine Field Notes sample document.
    Guide { output: PathBuf },
    /// Rebuild or verify generated document data.
    Generate(generate::Options),
    /// Check desktop package boundaries, formatting and tests.
    Check {
        /// Also format, lint and test the desktop workspace, and test the CLI and its qualification workspace.
        #[arg(long)]
        full: bool,
        /// Only use existing source caches.
        #[arg(long)]
        offline: bool,
    },
    /// Check local Word codec dependencies, builds and tests.
    CheckNativeWord,
    /// Measure the engine, optionally against another source snapshot.
    Benchmark(benchmark::Options),
    /// Benchmark word matching and OCR against a baseline snapshot.
    Focused(benchmark::Options),
    /// Check upstream releases and revisions without changing any pins.
    Upstreams {
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        fail_on_updates: bool,
    },
    /// Print SHA-256 digests for patch files and reconstructed directories.
    Hash {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
}

fn cargo_offline(args: &[OsString]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--offline" || arg == "--frozen")
}

fn run_cargo(root: &Path, args: &[OsString], offline: bool) -> Result<i32> {
    patches::prepare(root, offline || cargo_offline(args), false)?;
    let mut cargo = Command::new("cargo");
    cargo.current_dir(root).args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cargo.exec()).context("Cannot start Cargo")
    }
    #[cfg(not(unix))]
    Ok(cargo.status()?.code().unwrap_or(1))
}

fn run(root: &Path, task: Task) -> Result<i32> {
    let offline = std::env::var("CARGO_NET_OFFLINE").is_ok_and(|s| s == "true");
    match task {
        Task::Prepare {
            offline: flag,
            check,
        } => patches::prepare(root, flag || offline, check)?,
        Task::Build {
            desktop_only,
            release,
            offline: flag,
        } => {
            let mut args = vec!["build".into(), "--locked".into()];
            if release {
                args.push("--release".into());
            }
            if flag {
                args.push("--offline".into());
            }
            if desktop_only {
                args.extend(["-p".into(), "skaf".into()]);
                return run_cargo(root, &args, offline);
            }
            // The CLI has its own lockfile and must never pick up the desktop patches.
            args.push("--workspace".into());
            let status = Command::new("cargo")
                .current_dir(root.join("cli"))
                .args(&args)
                .status()
                .context("Cannot start standalone CLI build")?;
            if !status.success() {
                return Ok(status.code().unwrap_or(1));
            }
            return run_cargo(root, &args, offline);
        }
        Task::Cargo { args } => return run_cargo(root, &args, offline),
        Task::Licenses { output } => {
            patches::prepare(root, offline, false)?;
            licenses::collect(root, &output)?;
        }
        Task::Guide { output } => {
            guide::generate(&output)?;
        }
        Task::Generate(options) => options.run(root)?,
        Task::Check {
            full,
            offline: flag,
        } => check::run(root, full, flag || offline)?,
        Task::CheckNativeWord => native_word::check(root)?,
        Task::Benchmark(options) => {
            patches::prepare(root, offline, false)?;
            benchmark::run(root, options, false)?;
        }
        Task::Focused(options) => {
            patches::prepare(root, offline, false)?;
            benchmark::run(root, options, true)?;
        }
        Task::Upstreams {
            manifest,
            json,
            fail_on_updates,
        } => {
            return match manifest {
                Some(path) => upstreams::check_manifest_path(&path, json, fail_on_updates),
                None => upstreams::check(root, json, fail_on_updates),
            };
        }
        Task::Hash { paths } => {
            for path in paths {
                println!("{}  {}", patches::digest(&path)?, path.display());
            }
        }
    }
    Ok(0)
}

fn main() -> Result<ExitCode> {
    // Cargo may reuse a binary built for another checkout in a shared target directory.
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let root = manifest_dir.parent().context("Missing project root")?;
    Ok(ExitCode::from(run(root, Task::parse())? as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_arguments_and_respects_separator() {
        for (input, expected) in [
            (vec!["test", "--offline"], true),
            (vec!["check", "--frozen"], true),
            (vec!["run", "--", "--offline"], false),
            (vec!["--help"], false),
        ] {
            let Task::Cargo { args } =
                Task::parse_from(["xtask", "cargo"].into_iter().chain(input.iter().copied()))
            else {
                panic!()
            };
            assert_eq!(args, input);
            assert_eq!(cargo_offline(&args), expected);
        }
    }

    #[test]
    fn bad_preparation_stops_cargo() {
        let temp = tempfile::tempdir().unwrap();
        let task = Task::Cargo {
            args: vec!["--version".into()],
        };
        assert!(run(temp.path(), task).is_err());
    }
}
