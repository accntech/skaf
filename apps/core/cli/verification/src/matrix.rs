//! Measure only explicit tool outcomes, separately from uninstrumented acceptance.

use crate::{baseline::Baseline, contract, digest, package, preflight, run, write_json};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::symlink, process::CommandExt},
    path::Path,
    process::{self, Command, Stdio},
};

fn recorded_steps(args: &[OsString], stdout: &[u8], success: bool) -> Vec<(String, String)> {
    if args.iter().any(|arg| arg == "--report") {
        let Ok(report) = serde_json::from_slice::<Value>(stdout) else {
            return Vec::new();
        };
        report["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|step| {
                let tool = step["tool"].as_str()?;
                let status = step["status"].as_str()?;
                matches!(status, "ok" | "error").then(|| (tool.to_owned(), status.to_owned()))
            })
            .collect()
    } else if success
        && let Some(name) = args.get(1).and_then(|arg| arg.to_str())
        && !name.starts_with('-')
    {
        vec![(name.to_owned(), "ok".to_owned())]
    } else {
        vec![]
    }
}

/// A private copy of this verifier serves as the driver executable. The sibling
/// link is independent of the process environment, which some drivers clear.
pub fn observe() -> Result<()> {
    let launcher = env::current_exe()?;
    let target = fs::read_link(launcher.with_file_name("measured-cli"))?;
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mut cmd = Command::new(target);
    cmd.args(&args);
    if !args.first().is_some_and(|arg| arg == "run") {
        return Err(cmd.exec().into());
    }
    let child = cmd
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdout(Stdio::piped())
        .output()?;
    std::io::stdout().lock().write_all(&child.stdout)?;
    let records = recorded_steps(&args, &child.stdout, child.status.success());
    if !records.is_empty() {
        let mut log = fs::OpenOptions::new()
            .append(true)
            .open(launcher.with_file_name("steps.jsonl"))?;
        // A test binary can run several cases concurrently.
        log.lock()?;
        serde_json::to_writer(&mut log, &records)?;
        log.write_all(b"\n")?;
    }
    process::exit(child.status.code().unwrap_or(1));
}

fn measure(
    programs: &preflight::Drivers,
    executable: &Path,
    work: &Path,
    reference: bool,
) -> Result<Value> {
    let mut outcomes = json!({});
    for tool in contract::registry(executable)?.keys() {
        outcomes[tool] = json!({"ok":0, "error":0});
    }
    let capture = work.join("steps.jsonl");
    fs::File::create_new(&capture)?;
    let launcher = work.join("driver-cli");
    symlink(executable, work.join("measured-cli"))?;
    fs::copy(env::current_exe()?, &launcher)?;
    let results = preflight::acceptance(programs, &launcher, work, reference)?;
    for (name, result) in results.as_object().context("Missing driver results")? {
        ensure!(
            preflight::passed_cases(result).is_some(),
            "Instrumented driver {name} failed"
        );
    }
    for line in BufReader::new(fs::File::open(capture)?).lines() {
        let records: Vec<(String, String)> = serde_json::from_str(&line?)?;
        for (tool, status) in records {
            if let Some(row) = outcomes.get_mut(&tool) {
                row[&status] = json!(row[&status].as_u64().context("Invalid outcome")? + 1);
            }
        }
    }
    Ok(outcomes)
}

fn case_count(drivers: &Value) -> Result<usize> {
    drivers
        .as_object()
        .context("Missing driver results")?
        .values()
        .try_fold(0, |total, driver| {
            Ok(total + driver["cases"].as_array().context("Missing cases")?.len())
        })
}

fn qualification(report: &Value, stats: &Value) -> Result<Value> {
    let contract = &report["contract"];
    let package = &report["package"];
    ensure!(
        report["preflight_passed"] == true && report["failed_drivers"] == json!([]),
        "Qualification requires passing checks"
    );
    ensure!(
        contract["source_inventory"] == contract::source_inventory()?,
        "The tested inputs have changed"
    );
    ensure!(
        package["binary_sha256"] == contract["identity"]["candidate_sha256"],
        "The package is not the tested build"
    );
    let mut providers = report["providers"].clone();
    for provider in providers
        .as_object_mut()
        .context("Missing providers")?
        .values_mut()
    {
        provider
            .as_object_mut()
            .context("Invalid provider")?
            .remove("path");
    }
    let mut keychain = json!({});
    for field in ["passed", "candidate_count", "reference_count"] {
        if let Some(value) = report["keychain"].get(field) {
            keychain[field] = value.clone();
        }
    }
    let mut snapshot = json!({
        "release_promoted":false,
        "prior_notice_retained":package["member_hashes"].get("notices/legacy-MIT.txt").is_some(),
        "identity":contract["identity"],
        "baseline":contract["baseline"],
        "provenance":contract["provenance"],
        "source_inventory":contract["source_inventory"],
        "toolchain":package["inventory"]["rust"],
        "first_party_files":contract["source_inventory"]["sha256"].as_object().context("Missing source hashes")?.len(),
        "marker_findings":contract["source_inventory"]["findings"],
        "reviewed_commands":contract["reference_commands"],
        "registered_tools":contract["candidate_tool_count"],
        "changed_tool_contracts":contract["changed_tool_contracts"],
        "identical_tool_descriptions":contract["repeated_tool_descriptions"],
        "all_targets":report["all_targets"],
        "numeric_codec":report["numeric_codec"],
        "package":preflight::package_summary(package)?,
        "providers":providers,
        "keychain":keychain,
        "driver_count_per_binary":report["candidate"].as_object().context("Missing drivers")?.len(),
        "failed_drivers": report["failed_drivers"],
        "isolated_candidate_cases":case_count(&report["isolated"])?,
        "outcomes":{},
    });
    let tools: BTreeSet<String> = serde_json::from_value(contract["candidate_tools"].clone())?;
    for side in ["candidate", "reference"] {
        let rows = stats[side].as_object().context("Missing outcome counts")?;
        ensure!(
            rows.len() == tools.len() && rows.keys().all(|name| tools.contains(name)),
            "Coverage and registry have different tool sets"
        );
        let success = rows.values().filter(|r| r["ok"] != 0).count();
        let errors = rows.values().filter(|r| r["error"] != 0).count();
        ensure!(
            success == 233 && errors == 233 && tools.len() == 233,
            "Every tool needs a successful and a rejected call on both binaries"
        );
        snapshot["outcomes"][side] = json!({
            "integration_cases_passed":case_count(&report[side])?,
            "distinct_success":success,
            "distinct_error":errors,
            "unobserved_success":[],
        });
    }
    snapshot["tool_outcome_columns"] = json!([
        "tool",
        "candidate_ok",
        "candidate_error",
        "reference_ok",
        "reference_error"
    ]);
    snapshot["tool_outcomes"] = Value::Array(
        tools
            .iter()
            .map(|name| {
                let candidate = &stats["candidate"][name];
                let reference = &stats["reference"][name];
                json!([
                    name,
                    candidate["ok"],
                    candidate["error"],
                    reference["ok"],
                    reference["error"]
                ])
            })
            .collect(),
    );
    Ok(snapshot)
}

// Keep each tool on one line so coverage changes are easy to review.
fn snapshot_text(mut snapshot: Value) -> Result<String> {
    let rows = snapshot
        .as_object_mut()
        .and_then(|s| s.remove("tool_outcomes"))
        .context("Missing coverage rows")?;
    let mut text = serde_json::to_string_pretty(&snapshot)?;
    text.truncate(text.len() - 2);
    text.push_str(",\n  \"tool_outcomes\": [");
    for (index, row) in rows
        .as_array()
        .context("Invalid coverage rows")?
        .iter()
        .enumerate()
    {
        if index != 0 {
            text.push(',');
        }
        text.push_str("\n    [");
        for (column, value) in row
            .as_array()
            .context("Invalid coverage row")?
            .iter()
            .enumerate()
        {
            if column != 0 {
                text.push_str(", ");
            }
            text.push_str(&serde_json::to_string(value)?);
        }
        text.push(']');
    }
    text.push_str("\n  ]\n}\n");
    Ok(text)
}

fn save_verified_archive(
    path: &Path,
    report: &Value,
    restage: impl FnOnce(&Path, &str) -> Result<Value>,
) -> Result<()> {
    ensure!(
        report["keychain"]["passed"] == true && report["preflight_passed"] == true,
        "Cannot export without a complete preflight"
    );
    let scratch = tempfile::Builder::new().prefix("skaf-recheck-").tempdir()?;
    let target = report["contract"]["identity"]["target"]
        .as_str()
        .context("Missing target")?;
    let rebuilt = restage(scratch.path(), target)?;
    ensure!(
        rebuilt == report["package"],
        "Restaged package differs from the preflight archive"
    );
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent)?;
    let ready = staging.path().join("verified.tar.gz");
    fs::copy(scratch.path().join("evaluation.tar.gz"), &ready)?;
    ensure!(
        rebuilt["archive_sha256"] == digest(&ready)?,
        "Archive changed while copying"
    );
    fs::hard_link(ready, path)?;
    Ok(())
}

pub fn execute(
    preflight: &Path,
    reference: &Path,
    candidate: &Path,
    output: &Path,
    summary: Option<&Path>,
    archive: Option<&Path>,
) -> Result<()> {
    let baseline = Baseline::load()?;
    let report: Value = serde_json::from_slice(&fs::read(preflight)?)?;
    let identity = &report["contract"]["identity"];
    let target = run(Command::new("rustc").args(["--print", "host-tuple"]))?;
    let target = target.trim();
    ensure!(
        report["preflight_passed"] == true
            && report["failed_drivers"] == json!([])
            && target == baseline.target
            && identity["reference_sha256"] == baseline.reference_sha256
            && report["contract"]["baseline"] == baseline.identity()
            && report["contract"]["provenance"] == baseline.provenance()
            && report["providers"] == preflight::provider_inventory()?
            && env::var_os("SKAF_OPENSSL").is_none()
            && env::var_os("SKAF_TESSERACT").is_none()
            && contract::passed(&report["contract"])
            && identity["target"] == target
            && report["contract"]["source_inventory"] == contract::source_inventory()?
            && preflight::failed_drivers(&report)?.is_empty(),
        "Use a passing preflight for this target and these inputs"
    );
    let programs = preflight::drivers(target)?;
    let mut stats = json!({});
    for (side, path) in [("candidate", candidate), ("reference", reference)] {
        let executable = path.canonicalize()?;
        let expected = &identity[format!("{side}_sha256")];
        ensure!(
            *expected == digest(&executable)?,
            "Different {side} binary from preflight"
        );
        let scratch = tempfile::Builder::new()
            .prefix("skaf-coverage-")
            .tempdir()?;
        let mut outcomes = measure(
            &programs,
            &executable,
            &scratch.path().canonicalize()?,
            side == "reference",
        )?;
        if report["keychain"]["passed"] == true {
            let n = outcomes["sign_keychain_ids"]["ok"]
                .as_u64()
                .context("Missing identity tool")?;
            outcomes["sign_keychain_ids"]["ok"] = json!(n + 1);
        }
        let missing: Vec<_> = outcomes
            .as_object()
            .context("Missing outcomes")?
            .iter()
            .filter(|(_, row)| row["ok"] == 0)
            .map(|(name, _)| name)
            .collect();
        println!(
            "{side}: {} tools without recorded success: {missing:?}",
            missing.len()
        );
        ensure!(
            *expected == digest(&executable)?,
            "{side} changed during testing"
        );
        stats[side] = outcomes;
    }
    write_json(output, &stats)?;
    let snapshot = qualification(&report, &stats)?;
    if let Some(path) = archive {
        save_verified_archive(path, &report, |work, target| {
            Ok(package::stage(work, target, None)?.1)
        })?;
    }
    if let Some(path) = summary {
        fs::write(path, snapshot_text(snapshot)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_identical_archives_can_be_exported_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("release.tar.gz");
        let built = dir.path().join("built");
        fs::write(&built, b"independent build").unwrap();
        let expected = json!({"archive_sha256":digest(&built).unwrap()});
        let report = json!({"preflight_passed":true, "keychain":{"passed":true}, "package":expected,
            "contract":{"identity":{"target":"fixture"}}});
        let mismatch = save_verified_archive(&path, &report, |_, _| Ok(json!({}))).unwrap_err();
        assert!(mismatch.to_string().contains("differs"));
        assert!(!path.exists());
        let stage = |work: &Path, target: &str| {
            assert_eq!(target, "fixture");
            fs::copy(&built, work.join("evaluation.tar.gz"))?;
            Ok(expected.clone())
        };
        save_verified_archive(&path, &report, stage).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"independent build");
        let duplicate = save_verified_archive(&path, &report, stage).unwrap_err();
        assert_eq!(
            duplicate.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn observation_excludes_arguments_documents_and_unreported_failures() {
        let args = |tokens: &[&str]| tokens.iter().map(OsString::from).collect::<Vec<_>>();
        let report = br#"{"steps":[{"tool":"info","status":"ok","result":"private"},{"tool":"edit","status":"error"},{"tool":"skip","status":"skipped"}]}"#;
        assert_eq!(
            recorded_steps(&args(&["run", "--report"]), report, false),
            vec![
                ("info".into(), "ok".into()),
                ("edit".into(), "error".into())
            ]
        );
        for body in [b"not json".as_slice(), b"{\"steps\":null}"] {
            assert!(recorded_steps(&args(&["run", "--report"]), body, true).is_empty());
        }
        let direct = args(&["run", "info", "private"]);
        assert!(recorded_steps(&direct, b"", false).is_empty());
        assert_eq!(
            recorded_steps(&direct, b"", true),
            vec![("info".into(), "ok".into())]
        );
    }
}
