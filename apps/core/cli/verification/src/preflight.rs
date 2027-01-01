//! Run the same integration test executables against both builds and the isolated package.

use crate::{
    baseline::Baseline, capture, checked, contract, digest, package, renderer, repo_root, root,
    run, write_json,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) type Drivers = BTreeMap<String, PathBuf>;

pub(crate) fn drivers(target: &str) -> Result<Drivers> {
    let output = checked(
        Command::new("cargo").current_dir(root()).args([
            "test",
            "--offline",
            "--locked",
            "--tests",
            "--no-run",
            "--target",
            target,
            "--message-format=json-render-diagnostics",
        ]),
        1800,
    )?;
    let mut found = Drivers::new();
    for line in output.lines() {
        let item: Value = serde_json::from_str(line)?;
        if item["reason"] == "compiler-artifact"
            && let Some(path) = item["executable"].as_str()
            && item["target"]["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind == "test"))
        {
            let name = item["target"]["name"]
                .as_str()
                .context("Unnamed test driver")?;
            ensure!(
                found.insert(name.to_owned(), PathBuf::from(path)).is_none(),
                "Duplicate test driver {name}"
            );
        }
    }
    let mut expected = BTreeSet::new();
    for entry in fs::read_dir(root().join("tests"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            expected.insert(
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .context("Invalid test name")?
                    .to_owned(),
            );
        }
    }
    ensure!(
        !found.is_empty() && expected.iter().eq(found.keys()),
        "Integration driver inventory differs from standalone tests"
    );
    Ok(found)
}

pub(crate) fn acceptance(
    programs: &Drivers,
    executable: &Path,
    work: &Path,
    reference: bool,
) -> Result<Value> {
    run_drivers(programs, executable, work, reference, |path| {
        Command::new(path)
    })
}

fn run_drivers(
    programs: &Drivers,
    executable: &Path,
    work: &Path,
    reference: bool,
    command: impl Fn(&Path) -> Command,
) -> Result<Value> {
    let mut results = json!({});
    for (name, path) in programs {
        let mut cmd = command(path);
        cmd.current_dir(work)
            .env("SKAF_CLI_UNDER_TEST", executable)
            .env("SKAF_REQUIRE_OCR", "1");
        if reference {
            cmd.args(["--skip", "candidate_"])
                .env_remove("SKAF_VERIFY_CANDIDATE");
        } else {
            cmd.env("SKAF_VERIFY_CANDIDATE", "1");
        }
        let result = capture(&mut cmd, 300).with_context(|| format!("Running {name}"))?;
        let stdout = String::from_utf8(result.stdout)?;
        let summary: Vec<_> = stdout
            .lines()
            .filter(|s| s.starts_with("test result:"))
            .collect();
        let cases: Vec<_> = stdout
            .lines()
            .filter(|s| s.starts_with("test ") && s.contains(" ... "))
            .collect();
        results[name] =
            json!({"exit": result.status.code().unwrap_or(-1), "summary": summary, "cases": cases});
        if !result.status.success() {
            eprintln!(
                "Driver {name} failed\n{stdout}\n{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
    Ok(results)
}

pub(crate) fn passed_cases(driver: &Value) -> Option<BTreeSet<&str>> {
    let cases = driver["cases"].as_array()?;
    if driver["exit"] != 0 || driver["summary"].as_array()?.len() != 1 || cases.is_empty() {
        return None;
    }
    let mut result = BTreeSet::new();
    for case in cases {
        let line = case.as_str()?;
        if !line.ends_with(" ... ok") || !result.insert(line) {
            return None;
        }
    }
    Some(result)
}

pub(crate) fn failed_drivers(report: &Value) -> Result<Vec<String>> {
    let mut names = BTreeSet::new();
    for side in ["reference", "candidate", "isolated"] {
        names.extend(
            report[side]
                .as_object()
                .context("Missing driver results")?
                .keys(),
        );
    }
    ensure!(!names.is_empty(), "No integration drivers were run");
    let mut failures = Vec::new();
    for name in names {
        let [reference, candidate, isolated] = ["reference", "candidate", "isolated"].map(|side| {
            let cases = passed_cases(&report[side][name]);
            if cases.is_none() {
                failures.push(format!("{side}/{name}"));
            }
            cases
        });
        if let (Some(mut a), Some(mut b)) = (reference, candidate.as_ref().cloned()) {
            let shared = |case: &&str| {
                let name = case.strip_prefix("test ").unwrap_or(case);
                let leaf = name.rsplit_once("::").map_or(name, |(_, leaf)| leaf);
                !leaf.starts_with("candidate_")
            };
            a.retain(shared);
            b.retain(shared);
            if a != b {
                failures.push(format!("mismatched cases/{name}"));
            }
        }
        if isolated.is_some() && isolated != candidate {
            failures.push(format!("isolated/{name}"));
        }
    }
    Ok(failures)
}

// Provider output must never escape this comparison, including on parsing errors.
fn identity_result(mut query: impl FnMut() -> Option<Value>) -> Value {
    let mut summary = json!({"passed": false});
    let mut records = Vec::new();
    for side in ["reference", "candidate"] {
        let Some(data) = query() else { return summary };
        let Some(rows) = data["ids"].as_array() else {
            return summary;
        };
        if data["count"] != rows.len() {
            return summary;
        }
        summary[format!("{side}_count")] = json!(rows.len());
        let mut indexed = BTreeMap::new();
        for row in rows {
            let Some(sha) = row["certificate"]["sha256"].as_str() else {
                return summary;
            };
            let Some(id) = row["id"].as_str() else {
                return summary;
            };
            // Certificate descriptions separate bytes with spaces, while the ID
            // uses contiguous lowercase hex. Only allow whitespace between bytes.
            let mut fingerprint = String::with_capacity(64);
            for part in sha.split_ascii_whitespace() {
                if !part.len().is_multiple_of(2) || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return summary;
                }
                fingerprint.push_str(part);
            }
            if fingerprint.len() != 64
                || id != format!("keychain:{}", fingerprint.to_ascii_lowercase())
                || indexed.insert(id.to_owned(), row.clone()).is_some()
            {
                return summary;
            }
        }
        records.push(indexed);
    }
    summary["passed"] = json!(records[0] == records[1]);
    summary
}

fn compare_identities(reference: &Path, candidate: &Path) -> Value {
    let mut binaries = [reference, candidate].into_iter();
    identity_result(|| {
        let result = capture(
            Command::new(binaries.next()?).args(["run", "sign_keychain_ids"]),
            90,
        )
        .ok()?;
        if !result.status.success() {
            return None;
        }
        serde_json::from_slice(&result.stdout).ok()
    })
}

fn provider(name: &str) -> Option<PathBuf> {
    let search = match name {
        "lpstat" | "lp" | "security" => "/usr/bin".into(),
        _ => env::var_os("PATH")?,
    };
    env::split_paths(&search)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

pub(crate) fn provider_inventory() -> Result<Value> {
    let mut inventory = json!({});
    for name in ["tesseract", "openssl", "lpstat", "lp", "security"] {
        let Some(path) = provider(name) else {
            inventory[name] = json!({"available":false});
            continue;
        };
        let mut record = json!({"available": true, "path": path, "sha256": digest(&path)?});
        if matches!(name, "tesseract" | "openssl") {
            let flag = if name == "tesseract" {
                "--version"
            } else {
                "version"
            };
            let version = run(Command::new(&path).arg(flag))?;
            record["version"] = json!(version.lines().next().context("Missing provider version")?);
        }
        inventory[name] = record;
    }
    Ok(inventory)
}

fn isolated_acceptance(
    programs: &Drivers,
    binary: &Path,
    work: &Path,
    reference: &Path,
) -> Result<Value> {
    let folder = work.join("isolated");
    let home = folder.join("home");
    let temp = folder.join("temporary");
    let providers = folder.join("bin");
    for path in [&folder, &home, &temp, &providers] {
        fs::create_dir(path)?;
    }
    for name in ["openssl", "tesseract"] {
        let path = provider(name).with_context(|| format!("{name} required for isolation"))?;
        symlink(path.canonicalize()?, providers.join(name))?;
    }
    let user_home = env::home_dir().context("Missing home directory")?;
    let mut paths = BTreeSet::from([
        repo_root().to_owned(),
        reference
            .parent()
            .context("Missing reference directory")?
            .to_owned(),
        user_home.join(".cargo"),
        user_home.join(".rustup"),
        user_home.join("Library/Keychains"),
        PathBuf::from(run(Command::new("rustc").args(["--print", "sysroot"]))?.trim()),
    ]);
    let mut copies = Drivers::new();
    for (name, program) in programs {
        let target = folder.join(name);
        fs::copy(program, &target)?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
        ensure!(
            digest(&target)? == digest(program)?,
            "Driver changed during staging"
        );
        copies.insert(name.clone(), target);
        paths.insert(
            program
                .canonicalize()?
                .ancestors()
                .nth(4)
                .context("Invalid driver directory")?
                .to_owned(),
        );
    }
    let mut policy = String::from(
        r#"(version 1)(allow default)(deny network-outbound (remote ip "*:*"))(deny file-read*"#,
    );
    for path in paths {
        let canonical = match path.canonicalize() {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => path,
            Err(e) => return Err(e.into()),
        };
        policy.push_str(&format!(
            " (subpath {})",
            serde_json::to_string(&canonical)?
        ));
    }
    policy.push(')');
    let sandbox = |path: &Path| {
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p")
            .arg(&policy)
            .arg(path)
            .current_dir(&folder)
            .env_clear()
            .env("HOME", &home)
            .env("TMPDIR", &temp)
            .env("PATH", &providers)
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .env("USER", "qualification");
        cmd
    };
    run(&mut sandbox(Path::new("/usr/bin/true")))?;
    for marker in [
        root().join("Cargo.toml").as_path(),
        reference,
        programs.values().next().context("No drivers")?.as_path(),
    ] {
        let read = capture(
            sandbox(Path::new("/usr/bin/head"))
                .args(["-c", "1"])
                .arg(marker),
            30,
        )?;
        ensure!(
            !read.status.success()
                && String::from_utf8_lossy(&read.stderr).contains("Operation not permitted"),
            "Isolation did not deny access to a development input"
        );
    }
    let results = run_drivers(&copies, binary, &folder, false, sandbox)?;
    let probe = checked(
        sandbox(binary)
            .args(["run", "ocr_status"])
            .env("PATH", &home),
        30,
    )?;
    ensure!(
        serde_json::from_str::<Value>(&probe)?["available"] == false,
        "Undeclared OCR provider in isolated package"
    );
    Ok(results)
}

fn check_numeric_codec() -> Result<Value> {
    let oracle = root().join("verification/prc");
    checked(
        Command::new("cargo")
            .current_dir(&oracle)
            .args(["run", "--offline", "--locked"])
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS"),
        600,
    )?;
    Ok(json!({
        "exponents":2048, "fixed":29, "proper_prefixes_checked":true,
        "oracle_lock_sha256":digest(oracle.join("Cargo.lock"))?,
        "codec_sha256":digest(root().join("third_party/pdfcer-3d").join(renderer::CODEC))?,
    }))
}

pub(crate) fn package_summary(package: &Value) -> Result<Value> {
    let mut summary = package.as_object().context("Missing package")?.clone();
    summary.remove("inventory");
    summary.remove("member_hashes");
    Ok(Value::Object(summary))
}

pub fn execute(
    reference: &Path,
    upstream: &Path,
    upstream_source: &Path,
    output: &Path,
    compare_keychain: bool,
) -> Result<()> {
    let baseline = Baseline::load()?;
    ensure!(
        env::var_os("SKAF_OPENSSL").is_none() && env::var_os("SKAF_TESSERACT").is_none(),
        "For release verification, select providers through PATH so both executables use the same recorded tools."
    );
    let reference = reference.canonicalize()?;
    ensure!(
        digest(&reference)? == baseline.reference_sha256,
        "Unrecognized reference executable"
    );
    let target = run(Command::new("rustc").args(["--print", "host-tuple"]))?;
    let target = target.trim();
    ensure!(
        target.ends_with("-apple-darwin"),
        "Native library inspection requires macOS"
    );
    let sources = contract::dependency_check("all")?;
    ensure!(
        sources["unexpected_sources"] == json!([]),
        "Unexpected dependency sources"
    );
    let numeric_codec = check_numeric_codec()?;
    let scratch = tempfile::Builder::new()
        .prefix("skaf-evaluation-")
        .tempdir()?;
    let work = scratch.path().canonicalize()?;
    let inputs = contract::source_inventory()?;
    let (binary, package) = package::stage(&work, target, None)?;
    let comparison = contract::verify(
        &reference,
        &binary,
        &upstream.canonicalize()?,
        upstream_source,
        target,
    )?;
    let programs = drivers(target)?;
    let mut report = json!({
        "numeric_codec":numeric_codec, "package":package, "contract":comparison, "all_targets":sources,
        "providers":provider_inventory()?,
        "reference":acceptance(&programs, &reference, &work, true)?,
        "candidate":acceptance(&programs, &binary, &work, false)?,
        "isolated":isolated_acceptance(&programs, &binary, &work, &reference)?,
    });
    if compare_keychain {
        report["keychain"] = compare_identities(&reference, &binary);
    }
    ensure!(
        package["binary_sha256"] == digest(&binary)?
            && digest(&reference)? == baseline.reference_sha256,
        "Tested executable changed during verification"
    );
    renderer::verify_tree()?;
    ensure!(
        inputs == contract::source_inventory()?,
        "Implementation or acceptance fixtures changed during preflight"
    );
    let mut failed = failed_drivers(&report)?;
    if compare_keychain && report["keychain"]["passed"] != true {
        failed.push("live/sign_keychain_ids".to_owned());
    }
    let passed = failed.is_empty()
        && contract::passed(&comparison)
        && package["missing_license_files"] == json!([])
        && package["unreviewed_libraries"] == json!([])
        && package["unexpected_member_markers"] == json!({});
    report["failed_drivers"] = json!(failed);
    report["preflight_passed"] = json!(passed);
    write_json(output, &report)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&package_summary(&package)?)?
    );
    println!(
        "{} integration drivers per executable, {} failures",
        programs.len(),
        failed.len()
    );
    ensure!(passed, "Preflight failed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_or_ignored_common_cases_fail_qualification() {
        let row = |cases: &[&str]| json!({"driver": {"exit":0, "summary":["test result: ok"], "cases":cases}});
        let full = row(&["test shared ... ok", "test candidate_local ... ok"]);
        let mut report =
            json!({"reference":row(&["test shared ... ok"]), "candidate": full, "isolated":full});
        assert!(failed_drivers(&report).unwrap().is_empty());
        for bad in [
            row(&[]),
            row(&["test shared ... ignored"]),
            row(&["test other ... ok"]),
            json!({}),
        ] {
            report["reference"] = bad;
            assert!(!failed_drivers(&report).unwrap().is_empty());
        }
        report["reference"] = row(&["test shared ... ok"]);
        report["isolated"] = report["reference"].clone();
        assert_eq!(failed_drivers(&report).unwrap(), ["isolated/driver"]);
    }

    #[test]
    fn only_the_test_name_marks_a_nested_case_as_candidate_only() {
        let common = "test automation::candidate_checks::shared ... ok";
        let local = "test automation::session::candidate_local ... ok";
        let row = |cases: &[&str]| json!({"compatibility": {"exit":0, "summary":["test result: ok"], "cases":cases}});
        let full = row(&[common, local]);
        let mut report = json!({"reference":row(&[common]), "candidate":full, "isolated":full});
        assert!(failed_drivers(&report).unwrap().is_empty());
        report["reference"] = row(&["test automation::candidate_checks::other ... ok"]);
        assert_eq!(
            failed_drivers(&report).unwrap(),
            ["mismatched cases/compatibility"]
        );
    }

    #[test]
    fn identities_are_compared_without_exporting_certificate_fields() {
        let row = |name: &str, hash: &str| {
            json!({
                "id":format!("keychain:{}",hash.repeat(32)),
                "certificate":{"name":name, "sha256":hash.repeat(32)}
            })
        };
        let mut a = row("Example A", "aa");
        a["certificate"]["sha256"] = json!(["AA"; 32].join(" "));
        let b = row("Example B", "bb");
        let compare = |ids: Vec<Value>| {
            let mut results = [
                json!({"count":2,"ids":[a,b]}),
                json!({"count":ids.len(),"ids":ids}),
            ]
            .into_iter();
            identity_result(|| results.next())
        };
        assert_eq!(
            compare(vec![b.clone(), a.clone()]),
            json!({"passed":true,"candidate_count":2,"reference_count":2})
        );
        for ids in [
            vec![row("Different", "aa"), b.clone()],
            vec![a.clone(), a.clone()],
            vec![],
            vec![json!({})],
        ] {
            let result = compare(ids);
            assert_eq!(result["passed"], false);
            assert!(
                result.as_object().unwrap().keys().all(|k| matches!(
                    k.as_str(),
                    "passed" | "candidate_count" | "reference_count"
                ))
            );
        }
    }
}
