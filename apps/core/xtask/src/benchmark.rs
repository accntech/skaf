//! Run the local native backend and focused comparison benchmarks.

mod pdf;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{self, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::random::Random;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use toml::Table;

use crate::patches::digest;

const BACKEND_CASES: &[&str] = &[
    "open", "tabs", "text", "render", "edit", "combine", "split", "conflict", "replies",
];
const FOCUSED_CASES: &[&str] = &[
    "compare_local",
    "compare_sparse",
    "compare_repetitive",
    "binarize",
];
const METRICS: [&str; 2] = ["elapsed_ms", "peak_rss_mib"];

#[derive(clap::Args)]
pub struct Options {
    /// Previous source snapshot, required for focused measurements.
    #[arg(long)]
    baseline: Option<PathBuf>,
    /// Output JSON report.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Cargo target directory to reuse across runs.
    #[arg(long)]
    target_dir: Option<PathBuf>,
    /// Number of measured trials per build and case.
    #[arg(long, default_value_t = 10)]
    rounds: usize,
}

fn run_checked(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("running {command:?}"))?;
    ensure!(status.success(), "{command:?} exited with {status}");
    Ok(())
}

fn command_text(command: &mut Command) -> Result<String> {
    let output = command
        .output()
        .with_context(|| format!("running {command:?}"))?;
    ensure!(
        output.status.success(),
        "{command:?} exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn read_manifest(path: &Path) -> Result<Table> {
    let source = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&source).with_context(|| format!("parsing {}", path.display()))
}

fn compile_workload(
    root: &Path,
    target: &Path,
    project: &Path,
    source: &Path,
    workload: &str,
    dependency: &str,
    dependency_path: &str,
) -> Result<PathBuf> {
    // Give each snapshot a separate project and preserve its patch paths.
    let manifest = read_manifest(&root.join("Cargo.toml"))?;
    let mut patches = manifest
        .get("patch")
        .and_then(toml::Value::as_table)
        .context("missing [patch] entries in snapshot Cargo.toml")?
        .clone();
    for patch in patches
        .iter_mut()
        .map(|(_, value)| value)
        .filter_map(toml::Value::as_table_mut)
        .flat_map(|registry| {
            registry
                .iter_mut()
                .map(|(_, value)| value)
                .filter_map(toml::Value::as_table_mut)
        })
    {
        if let Some(path) = patch.get_mut("path") {
            let absolute = root.join(path.as_str().context("expected a patch path string")?);
            *path = toml::Value::String(
                absolute
                    .to_str()
                    .context("non-UTF-8 patch path")?
                    .to_owned(),
            );
        }
    }
    let dependency_path = root.join(dependency_path);
    let dependency_manifest = read_manifest(&dependency_path.join("Cargo.toml"))?;
    let dependency_package = dependency_manifest
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(toml::Value::as_str)
        .context("missing snapshot dependency package name")?;

    let mut project_manifest = toml::toml! {
        [package]
        name = (workload)
        version = "0.1.0"
        edition = "2024"
        publish = false

        [workspace]
    };
    project_manifest.insert(
        "dependencies".to_owned(),
        toml::Value::Table(Table::from_iter([(
            dependency.to_owned(),
            toml::Value::Table(toml::toml! {
                package = (dependency_package)
                path = (dependency_path.to_str().context("non-UTF-8 dependency path")?)
            }),
        )])),
    );
    project_manifest.insert("patch".to_owned(), toml::Value::Table(patches));

    fs::create_dir_all(project.join("src"))?;
    let manifest_path = project.join("Cargo.toml");
    fs::write(&manifest_path, toml::to_string(&project_manifest)?)?;
    fs::copy(root.join("Cargo.lock"), project.join("Cargo.lock"))?;
    fs::copy(source, project.join("src/main.rs"))?;
    run_checked(
        Command::new("cargo")
            .args(["build", "--release", "--manifest-path"])
            .arg(manifest_path)
            .arg("--target-dir")
            .arg(target)
            .current_dir(root),
    )?;
    Ok(target.join("release").join(workload))
}

fn build_backend(
    snapshot: &Path,
    target: &Path,
    project: &Path,
    sources: &Path,
) -> Result<PathBuf> {
    // Older baseline snapshots keep the PDF engine at the workspace root.
    let engine_path = if snapshot.join("engines/pdf/Cargo.toml").is_file() {
        "engines/pdf"
    } else {
        "engine"
    };
    let binary = compile_workload(
        snapshot,
        target,
        project,
        &sources.join("src/main.rs"),
        "backend-benchmark",
        "skaf-pdf-engine",
        engine_path,
    )?;
    let output = project.join("backend-benchmark");
    fs::copy(binary, &output)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&output, fs::Permissions::from_mode(0o700))?;
    }
    Ok(output)
}

fn build_focused(snapshot: &Path, target: &Path, project: &Path, sources: &Path) -> Result<()> {
    fs::create_dir(project)?;
    let library = project.join("libskaf_compare.rlib");
    let compiler_flags = ["--edition=2024", "-C", "opt-level=3"];
    run_checked(
        Command::new("rustc")
            .args(compiler_flags)
            .args(["--crate-name", "compare", "--crate-type", "rlib"])
            .arg(snapshot.join("crates/compare/src/lib.rs"))
            .arg("-o")
            .arg(&library)
            .current_dir(snapshot),
    )?;
    let mut external = OsString::from("compare=");
    external.push(library);
    run_checked(
        Command::new("rustc")
            .args(compiler_flags)
            .arg(sources.join("compare.rs"))
            .arg("--extern")
            .arg(external)
            .arg("-o")
            .arg(project.join("compare"))
            .current_dir(snapshot),
    )?;

    let binary = compile_workload(
        snapshot,
        target,
        project,
        &sources.join("ocr.rs"),
        "ocr-benchmark",
        "ocr",
        "crates/ocr",
    )?;
    fs::copy(binary, project.join("binarize"))?;
    Ok(())
}

#[derive(Serialize)]
struct Trial {
    elapsed_ms: f64,
    peak_rss_mib: f64,
    digest: String,
}

impl Trial {
    fn metric(&self, metric: &str) -> f64 {
        match metric {
            "elapsed_ms" => self.elapsed_ms,
            "peak_rss_mib" => self.peak_rss_mib,
            _ => unreachable!("unknown benchmark metric"),
        }
    }
}

enum TrialOutcome {
    Measured(Trial),
    ExitFailure(String),
}

fn peak_rss(stderr: &str, macos: bool) -> Result<f64> {
    let size = stderr
        .lines()
        .find_map(|line| {
            let line = line.trim();
            if macos {
                line.strip_suffix("maximum resident set size")
                    .map(str::trim)
            } else {
                line.strip_prefix("Maximum resident set size (kbytes):")
                    .map(str::trim)
            }
        })
        .context("benchmark time command returned no peak RSS")?;
    let size: u64 = size
        .parse()
        .context("invalid peak RSS from benchmark time command")?;
    Ok(size as f64 / if macos { 1_048_576.0 } else { 1024.0 })
}

fn trial(binary: &Path, side: &str, case: &str, path: &Path) -> Result<TrialOutcome> {
    let macos = cfg!(target_os = "macos");
    let output = Command::new("/usr/bin/time")
        .arg(if macos { "-l" } else { "-v" })
        .env("LC_ALL", "C")
        .arg(binary)
        .arg(case)
        .arg(path)
        .output()
        .with_context(|| format!("running {side} {case}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        eprint!("{stderr}");
        let status = output
            .status
            .code()
            .map_or_else(|| output.status.to_string(), |code| code.to_string());
        return Ok(TrialOutcome::ExitFailure(format!(
            "{side} {case} failed: {status}"
        )));
    }
    let stdout = String::from_utf8(output.stdout)
        .with_context(|| format!("decoding {side} {case} output"))?;
    let mut fields = stdout.split_whitespace();
    let (Some(ns), Some(digest), None) = (fields.next(), fields.next(), fields.next()) else {
        bail!("invalid result from {side} {case}: {stdout:?}");
    };
    let elapsed_ns: u128 = ns
        .parse()
        .with_context(|| format!("invalid runtime from {side} {case}"))?;
    Ok(TrialOutcome::Measured(Trial {
        elapsed_ms: elapsed_ns as f64 / 1_000_000.0,
        peak_rss_mib: peak_rss(&stderr, macos)?,
        digest: digest.to_owned(),
    }))
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    let mid = samples.len() / 2;
    if samples.len().is_multiple_of(2) {
        (samples[mid - 1] + samples[mid]) / 2.0
    } else {
        samples[mid]
    }
}

fn percent_change(before: f64, after: f64) -> Result<f64> {
    ensure!(before > 0.0, "baseline measurement is zero");
    Ok((after / before - 1.0) * 100.0)
}

fn paired_change(before: &[Trial], after: &[Trial], metric: &str) -> Result<Value> {
    ensure!(
        !before.is_empty() && before.len() == after.len(),
        "expected one observation per build for every pair"
    );
    let mut deltas: Vec<_> = before
        .iter()
        .zip(after)
        .map(|(a, b)| percent_change(a.metric(metric), b.metric(metric)))
        .collect::<Result<_>>()?;
    // Resample complete pairs so each estimate preserves the pairing.
    let mut rng = Random::new(20261215);
    let mut estimates = Vec::with_capacity(10_000);
    let mut sample = vec![0.0; deltas.len()];
    for _ in 0..10_000 {
        for value in &mut sample {
            *value = deltas[(rng.random() * deltas.len() as f64) as usize];
        }
        estimates.push(median(&mut sample));
    }
    estimates.sort_unstable_by(f64::total_cmp);
    Ok(json!({
        "median_percent": median(&mut deltas),
        "bootstrap_95_percent_ci": [estimates[250], estimates[9750]],
    }))
}

fn measure(
    binaries: &[(&str, PathBuf)],
    case: &str,
    path: &Path,
    rounds: usize,
    focused: bool,
) -> Result<Value> {
    let mut runs = binaries
        .iter()
        .map(|(side, _)| (*side, Vec::with_capacity(rounds)))
        .collect::<BTreeMap<_, _>>();
    let mut warmup = BTreeMap::new();
    let mut rejected = BTreeMap::new();
    for pair in 0..=rounds {
        for index in 0..binaries.len() {
            let index = if pair % 2 == 0 {
                binaries.len() - 1 - index
            } else {
                index
            };
            let (side, binary) = &binaries[index];
            let Some(samples) = runs.get_mut(side) else {
                continue;
            };
            match trial(binary, side, case, path)? {
                TrialOutcome::Measured(result) if pair == 0 => {
                    warmup.insert(*side, result);
                }
                TrialOutcome::Measured(result) => samples.push(result),
                TrialOutcome::ExitFailure(error) if focused && pair == 0 && *side == "before" => {
                    println!("Rejecting baseline for {case} ({error})");
                    rejected.insert(*side, error);
                    runs.remove(side);
                }
                TrialOutcome::ExitFailure(error) => bail!("{error}"),
            }
        }
    }

    let expected = &warmup["after"].digest;
    ensure!(
        runs.values()
            .flatten()
            .chain(warmup.values())
            .all(|trial| trial.digest == *expected),
        "{case}: output mismatch between trials or engines"
    );
    let medians = runs
        .iter()
        .map(|(&side, samples)| {
            let metrics = METRICS
                .into_iter()
                .map(|metric| {
                    (
                        metric,
                        median(
                            &mut samples
                                .iter()
                                .map(|sample| sample.metric(metric))
                                .collect::<Vec<_>>(),
                        ),
                    )
                })
                .collect::<BTreeMap<_, _>>();
            (side, metrics)
        })
        .collect::<BTreeMap<_, _>>();
    println!("{case} {}", serde_json::to_string(&medians)?);
    std::io::stdout().flush()?;

    let mut result = json!({ "medians": medians, "runs": runs, "warmup": warmup });
    let paired = if let Some(before) = runs.get("before").filter(|_| rounds > 1) {
        let mut changes = BTreeMap::new();
        for metric in METRICS {
            changes.insert(metric, paired_change(before, &runs["after"], metric)?);
        }
        serde_json::to_value(changes)?
    } else {
        Value::Null
    };
    if focused {
        result["rejected"] = serde_json::to_value(rejected)?;
        result["paired_change"] = paired;
    } else {
        result["digest"] = json!(expected);
        if let Some(before) = medians.get("before") {
            let mut changes = BTreeMap::new();
            for metric in METRICS {
                changes.insert(
                    metric,
                    percent_change(before[metric], medians["after"][metric])?,
                );
            }
            result["median_change_percent"] = serde_json::to_value(changes)?;
            if rounds > 1 {
                result["paired_change"] = paired;
            }
        }
    }
    Ok(result)
}

fn backend_report(
    root: &Path,
    sources: &Path,
    work: &Path,
    target: &Path,
    baseline: Option<&Path>,
    rounds: usize,
) -> Result<Value> {
    let mut binaries = Vec::new();
    if let Some(baseline) = baseline {
        binaries.push((
            "before",
            build_backend(baseline, target, &work.join("before"), sources)?,
        ));
    }
    binaries.push((
        "after",
        build_backend(root, target, &work.join("after"), sources)?,
    ));

    let sample = work.join("sample.pdf");
    crate::guide::generate(&sample)?;
    let large = work.join("images.pdf");
    let seeds: Vec<_> = (0..24).collect();
    pdf::image_pdf(&large, &seeds)?;
    for seed in seeds {
        pdf::image_pdf(&work.join(format!("{seed}.pdf")), &[seed])?;
    }
    let replies = work.join("replies.pdf");
    pdf::reply_pdf(&replies)?;

    let mut report = json!({
        "platform": command_text(Command::new("uname").arg("-srm"))?,
        "rust": command_text(Command::new("rustc").arg("--version").current_dir(root))?,
        "sample_bytes": fs::metadata(&sample)?.len(),
        "image_pdf_bytes": fs::metadata(&large)?.len(),
        "sample_sha256": digest(&sample)?,
        "image_pdf_sha256": digest(&large)?,
        "replies_sha256": digest(&replies)?,
        "rounds": rounds,
        "cases": {},
    });
    for &case in BACKEND_CASES {
        let path = match case {
            "combine" => work,
            "split" | "conflict" => &large,
            "replies" => &replies,
            _ => &sample,
        };
        report["cases"][case] = measure(&binaries, case, path, rounds, false)?;
    }
    Ok(report)
}

fn focused_report(
    root: &Path,
    sources: &Path,
    work: &Path,
    target: &Path,
    baseline: &Path,
    rounds: usize,
) -> Result<Value> {
    let sides = [("before", baseline), ("after", root)];
    for (side, snapshot) in sides {
        build_focused(snapshot, target, &work.join(side), sources)?;
    }

    let mut cases = BTreeMap::new();
    let unused = work.join("unused");
    for &case in FOCUSED_CASES {
        let binary = if case == "binarize" {
            "binarize"
        } else {
            "compare"
        };
        let binaries = sides.map(|(side, _)| (side, work.join(side).join(binary)));
        cases.insert(case, measure(&binaries, case, &unused, rounds, true)?);
    }

    let mut raster_hashes = BTreeMap::new();
    for (side, _) in sides {
        let folder = work.join(side);
        let image = folder.join("output.rgba");
        run_checked(
            Command::new(folder.join("binarize"))
                .arg("dump")
                .arg(&image)
                .stdout(Stdio::null()),
        )?;
        raster_hashes.insert(side, digest(&image)?);
    }
    ensure!(
        raster_hashes["before"] == raster_hashes["after"],
        "OCR raster SHA-256 mismatch"
    );
    Ok(json!({ "cases": cases, "raster_sha256": raster_hashes }))
}

pub fn run(root: &Path, options: Options, focused: bool) -> Result<()> {
    ensure!(
        cfg!(any(target_os = "macos", target_os = "linux")),
        "benchmark peak RSS measurement requires macOS or Linux"
    );
    ensure!(options.rounds > 0, "rounds must be positive");
    if focused {
        ensure!(
            options.baseline.is_some(),
            "--baseline is required for focused benchmarks"
        );
        ensure!(
            options.rounds >= 2,
            "at least two rounds are required for a paired interval"
        );
    }
    let root = root.canonicalize()?;
    let baseline = options
        .baseline
        .map(|path| {
            path.canonicalize()
                .with_context(|| format!("resolving baseline {}", path.display()))
        })
        .transpose()?
        .map(|path| {
            let core = path.join("apps/core");
            if core.join("Cargo.toml").is_file() {
                core
            } else {
                path
            }
        });
    let work = tempfile::Builder::new()
        .prefix(if focused {
            "skaf-focused-"
        } else {
            "skaf-bench-"
        })
        .tempdir()?;
    let target = match options.target_dir {
        Some(target) => path::absolute(target)?,
        None => work.path().join("target"),
    };
    let sources = root.join("scripts/benchmark");
    let report = if focused {
        focused_report(
            &root,
            &sources,
            work.path(),
            &target,
            baseline.as_deref().context("missing baseline")?,
            options.rounds,
        )?
    } else {
        backend_report(
            &root,
            &sources,
            work.path(),
            &target,
            baseline.as_deref(),
            options.rounds,
        )?
    };
    let output = options.output.unwrap_or_else(|| {
        root.join(if focused {
            "target/focused.json"
        } else {
            "target/benchmark.json"
        })
    });
    if let Some(parent) = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut report = serde_json::to_string_pretty(&report)?;
    report.push('\n');
    fs::write(&output, report)
        .with_context(|| format!("writing benchmark report {}", output.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_peak_rss_in_host_units() -> Result<()> {
        assert_eq!(
            peak_rss("  2097152 maximum resident set size\n", true)?,
            2.0
        );
        assert_eq!(
            peak_rss("\tMaximum resident set size (kbytes): 1536\n", false)?,
            1.5
        );
        Ok(())
    }
}
