use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wait_timeout::ChildExt;

const INDEX: &str = "https://index.crates.io/";
const USER_AGENT: &str = "baya-pdf-patch-upstream-check";
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Request {
    Git {
        repository: String,
        reference: String,
    },
    Registry(String),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Target {
    name: String,
    request: Request,
    pinned: String,
}

#[derive(Default, Serialize)]
struct Report {
    candidates: Vec<Entry>,
    current: Vec<Entry>,
    failures: Vec<Entry>,
}

#[derive(Serialize)]
struct Entry {
    name: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upstream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub fn check(root: &Path, json: bool, fail_on_updates: bool) -> Result<i32> {
    check_manifest_path(&root.join("patches/manifest.json"), json, fail_on_updates)
}

pub fn check_manifest_path(path: &Path, json: bool, fail_on_updates: bool) -> Result<i32> {
    check_path(path, json, fail_on_updates, io::stdout().lock(), fetch)
}

fn check_path(
    path: &Path,
    json: bool,
    fail_on_updates: bool,
    mut out: impl Write,
    lookup: impl Fn(&Request) -> Result<String> + Sync,
) -> Result<i32> {
    let report = match fs::read(path)
        .context("could not read patch manifest")
        .and_then(|body| serde_json::from_slice(&body).context("invalid patch manifest JSON"))
        .and_then(|manifest| targets(&manifest))
    {
        Ok(targets) => check_targets(&targets, lookup)?,
        Err(error) => Report {
            failures: vec![Entry {
                name: path.display().to_string(),
                kind: "manifest",
                source: None,
                pinned: None,
                reference: None,
                upstream: None,
                error: Some(format!("{error:#}")),
            }],
            ..Report::default()
        },
    };
    if json {
        serde_json::to_writer_pretty(&mut out, &report)?;
        writeln!(out)?;
    } else {
        print_report(&report, out)?;
    }
    if !report.failures.is_empty() {
        return Ok(2);
    }
    Ok(i32::from(fail_on_updates && !report.candidates.is_empty()))
}

fn index_path(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "invalid crate name {name:?}"
    );
    let name = name.to_ascii_lowercase();
    Ok(match name.len() {
        1 | 2 => format!("{}/{name}", name.len()),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    })
}

fn stable_key(version: &str) -> Option<(u64, u64, u64)> {
    let version = Version::parse(version).ok()?;
    version
        .pre
        .is_empty()
        .then_some((version.major, version.minor, version.patch))
}

fn latest_stable(body: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Record {
        vers: String,
        yanked: bool,
    }

    let mut latest = None;
    for (line_index, line) in body.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let record: Record = serde_json::from_str(line)
            .with_context(|| format!("invalid registry record on line {}", line_index + 1))?;
        if !record.yanked
            && let Some(key) = stable_key(&record.vers)
        {
            let release = (key, record.vers);
            if latest.as_ref().is_none_or(|current| &release > current) {
                latest = Some(release);
            }
        }
    }
    let (_, version) = latest.context("no non-yanked stable release")?;
    Ok(version)
}

fn registry_latest(name: &str) -> Result<String> {
    let url = format!("{INDEX}{}", index_path(name)?);
    let mut body = String::new();
    ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .get(&url)
        .call()
        .map_err(|error| anyhow::anyhow!("crates.io index lookup failed: {error}"))?
        .into_reader()
        .read_to_string(&mut body)
        .context("could not read crates.io index response")?;
    latest_stable(&body)
}

fn is_commit(revision: &str) -> bool {
    matches!(revision.len(), 40 | 64)
        && revision
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn git_command(repository: &str, reference: &str) -> Result<Command> {
    static GIT_URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\Ahttps://[A-Za-z0-9.-]+/[A-Za-z0-9_./-]+\z").expect("valid Git URL pattern")
    });
    ensure!(
        GIT_URL.is_match(repository),
        "expected an HTTPS Git repository URL, got {repository:?}"
    );
    let mut command = Command::new("git");
    command
        .args(["ls-remote", "--exit-code", repository, reference])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_SSL_NO_VERIFY");
    Ok(command)
}

fn git_revision(output: &str, reference: &str) -> Result<String> {
    let mut matches = output
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, actual_ref)| *actual_ref == reference)
        .map(|(revision, _)| revision);
    let revision = matches
        .next()
        .filter(|revision| is_commit(revision) && matches.next().is_none())
        .with_context(|| format!("Git repository returned an invalid {reference}"))?;
    Ok(revision.to_owned())
}

fn git_head(repository: &str, reference: &str) -> Result<String> {
    let mut command = git_command(repository, reference)?;
    let output =
        run_with_timeout(&mut command, TIMEOUT).context("could not complete git ls-remote")?;
    git_revision(&successful_stdout(output, "git ls-remote")?, reference)
}

fn run_with_timeout(command: &mut Command, timeout: Duration) -> Result<Output> {
    // Files keep both streams writable while the parent polls the child.
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()?;
    let status = match child.wait_timeout(timeout) {
        Ok(Some(status)) => status,
        result => {
            // Reap the child even if it exited between polling and killing it.
            let _ = child.kill();
            let _ = child.wait();
            result?;
            bail!("process timed out after {} seconds", timeout.as_secs());
        }
    };

    let mut output = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    stdout.seek(SeekFrom::Start(0))?;
    stdout.read_to_end(&mut output.stdout)?;
    stderr.seek(SeekFrom::Start(0))?;
    stderr.read_to_end(&mut output.stderr)?;
    Ok(output)
}

fn successful_stdout(output: Output, action: &str) -> Result<String> {
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        bail!("{action} failed ({}): {}", output.status, message.trim());
    }
    String::from_utf8(output.stdout).with_context(|| format!("{action} returned non-UTF-8 output"))
}

fn required_str<'a>(entry: &'a Value, key: &str) -> Result<&'a str> {
    entry
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("expected a string in {key}"))
}

fn targets(manifest: &Value) -> Result<Vec<Target>> {
    ensure!(manifest.is_object(), "expected a manifest object");
    let mut checks = Vec::new();
    let mut names = HashSet::new();
    for section in ["packages", "watch"] {
        let Some(entries) = manifest.get(section) else {
            continue;
        };
        let entries = entries
            .as_array()
            .with_context(|| format!("expected a list in {section}"))?;
        for entry in entries {
            let name = required_str(entry, "name")?;
            index_path(name)?;
            ensure!(
                names.insert(name.to_ascii_lowercase()),
                "duplicate package {name:?}"
            );
            let source = required_str(entry, "source")?;
            match source {
                "git" => {
                    let revision = required_str(entry, "rev")?;
                    ensure!(is_commit(revision), "{name} requires a full Git revision");
                    let reference = match entry.get("pull_request") {
                        Some(number) => {
                            let number =
                                number.as_u64().filter(|number| *number > 0).with_context(
                                    || format!("{name} requires a positive pull request number"),
                                )?;
                            format!("refs/pull/{number}/head")
                        }
                        None => "HEAD".to_owned(),
                    };
                    checks.push(Target {
                        name: name.to_owned(),
                        request: Request::Git {
                            repository: required_str(entry, "repository")?.to_owned(),
                            reference,
                        },
                        pinned: revision.to_owned(),
                    });
                }
                "crates.io" => {}
                _ => bail!("unrecognized source {source:?} for {name}"),
            }
            if source == "crates.io" || entry.get("registry_baseline").is_some() {
                let baseline = match entry.get("registry_baseline") {
                    Some(_) => required_str(entry, "registry_baseline")?,
                    None => required_str(entry, "version")?,
                };
                ensure!(
                    stable_key(baseline).is_some(),
                    "{name} requires a stable registry baseline"
                );
                checks.push(Target {
                    name: name.to_owned(),
                    request: Request::Registry(name.to_owned()),
                    pinned: baseline.to_owned(),
                });
            }
        }
    }
    ensure!(!checks.is_empty(), "the manifest has no upstreams to check");
    checks.sort_unstable();
    Ok(checks)
}

fn fetch(request: &Request) -> Result<String> {
    match request {
        Request::Git {
            repository,
            reference,
        } => git_head(repository, reference),
        Request::Registry(name) => registry_latest(name),
    }
}

fn check_targets(
    targets: &[Target],
    lookup: impl Fn(&Request) -> Result<String> + Sync,
) -> Result<Report> {
    let requests: Vec<_> = targets
        .iter()
        .map(|target| &target.request)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let next_request = AtomicUsize::new(0);
    let results = thread::scope(|scope| {
        let workers: Vec<_> = (0..requests.len().min(4))
            .map(|_| {
                scope.spawn(|| {
                    let mut results = Vec::new();
                    while let Some(request) =
                        requests.get(next_request.fetch_add(1, Ordering::Relaxed))
                    {
                        results.push((*request, lookup(request)));
                    }
                    results
                })
            })
            .collect();
        let mut results = HashMap::new();
        for worker in workers {
            results.extend(
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("upstream lookup worker stopped unexpectedly"))?,
            );
        }
        Ok::<_, anyhow::Error>(results)
    })?;

    let mut report = Report::default();
    for Target {
        name,
        request,
        pinned,
    } in targets
    {
        let (kind, source, reference) = match request {
            Request::Git {
                repository,
                reference,
            } => ("git", repository, Some(reference.clone())),
            Request::Registry(name) => ("registry", name, None),
        };
        let mut entry = Entry {
            name: name.clone(),
            kind,
            source: Some(source.clone()),
            pinned: Some(pinned.clone()),
            reference,
            upstream: None,
            error: None,
        };
        match &results[request] {
            Ok(upstream) => {
                let changed = match request {
                    Request::Git { .. } => upstream != pinned,
                    Request::Registry(_) => stable_key(upstream) > stable_key(pinned),
                };
                entry.upstream = Some(upstream.clone());
                if changed {
                    report.candidates.push(entry);
                } else {
                    report.current.push(entry);
                }
            }
            Err(error) => {
                entry.error = Some(format!("{error:#}"));
                report.failures.push(entry);
            }
        }
    }
    Ok(report)
}

fn print_report(report: &Report, mut out: impl Write) -> io::Result<()> {
    let checked = report.candidates.len() + report.current.len() + report.failures.len();
    writeln!(out, "Checked {checked} upstream references.")?;
    writeln!(out, "Update candidates ({})", report.candidates.len())?;
    for entry in &report.candidates {
        let update = entry.reference.as_ref().map_or_else(
            || "new stable release".to_owned(),
            |reference| format!("{reference} differs"),
        );
        let pinned = entry.pinned.as_deref().unwrap_or_default();
        let upstream = entry.upstream.as_deref().unwrap_or_default();
        writeln!(out, "  {} ({update})  {pinned} -> {upstream}", entry.name)?;
    }
    if !report.candidates.is_empty() {
        writeln!(
            out,
            "Review the candidate with the workspace tests and audit before retiring its patch."
        )?;
    }
    writeln!(out, "Lookup failures ({})", report.failures.len())?;
    for entry in &report.failures {
        let error = entry.error.as_deref().unwrap_or_default();
        writeln!(out, "  {} ({})  {error}", entry.name, entry.kind)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const URL: &str = "https://example.org/project";
    const PIN: &str = "1111111111111111111111111111111111111111";
    const HEAD: &str = "2222222222222222222222222222222222222222";

    #[test]
    fn sparse_index_paths() -> Result<()> {
        for (name, path) in [
            ("a", "1/a"),
            ("ab", "2/ab"),
            ("syn", "3/s/syn"),
            ("GPUI_Component", "gp/ui/gpui_component"),
        ] {
            assert_eq!(index_path(name)?, path);
        }
        assert!(index_path("../invalid").is_err());
        Ok(())
    }

    #[test]
    fn newest_stable_uses_numeric_order_and_ignores_yanks() -> Result<()> {
        let body = r#"
            {"vers":"1.2.4","yanked":false}
            {"vers":"1.10.0","yanked":false}
            {"vers":"2.0.0-rc.1","yanked":false}
            {"vers":"1.11.0","yanked":true}
        "#;
        assert_eq!(latest_stable(body)?, "1.10.0");
        Ok(())
    }

    #[test]
    fn build_metadata_does_not_make_a_new_release() {
        assert_eq!(stable_key("1.2.3+abc"), stable_key("1.2.3"));
    }

    #[test]
    fn no_non_yanked_stable_release_is_a_lookup_failure() {
        let error = latest_stable(r#"{"vers":"1.0.0-beta.1","yanked":false}"#).unwrap_err();
        assert!(error.to_string().contains("no non-yanked stable release"));
    }

    #[test]
    fn reads_exact_head_line() -> Result<()> {
        let command = git_command(URL, "HEAD")?;
        assert_eq!(command.get_program(), "git");
        assert!(
            command
                .get_args()
                .eq(["ls-remote", "--exit-code", URL, "HEAD"])
        );
        assert_eq!(git_revision(&format!("{HEAD}\tHEAD\n"), "HEAD")?, HEAD);
        Ok(())
    }

    #[test]
    fn ignores_branch_with_the_same_name_as_head() -> Result<()> {
        let output = format!("{HEAD}\tHEAD\n{PIN}\trefs/heads/HEAD\n");
        assert_eq!(git_revision(&output, "HEAD")?, HEAD);
        Ok(())
    }

    #[test]
    fn pull_request_pin_checks_the_pr_ref() -> Result<()> {
        let targets = targets(&json!({"watch": [{
            "name": "demo", "source": "git", "repository": URL, "rev": PIN, "pull_request": 42,
        }]}))?;
        let report = check_targets(&targets, |request| {
            let Request::Git {
                repository,
                reference,
            } = request
            else {
                panic!("expected a Git request");
            };
            assert_eq!(repository, URL);
            assert_eq!(reference, "refs/pull/42/head");
            assert_eq!(
                git_command(repository, reference)?
                    .get_args()
                    .last()
                    .unwrap(),
                "refs/pull/42/head"
            );
            git_revision(&format!("{HEAD}\trefs/pull/42/head\n"), reference)
        })?;
        let candidate = &report.candidates[0];
        assert_eq!(candidate.upstream.as_deref(), Some(HEAD));
        assert_eq!(candidate.reference.as_deref(), Some("refs/pull/42/head"));
        Ok(())
    }

    #[test]
    fn invalid_pull_request_numbers_are_rejected() {
        for invalid in [
            json!(0),
            json!(-1),
            json!(true),
            json!("1/head"),
            Value::Null,
        ] {
            let result = targets(&json!({"watch": [{
                "name": "demo", "source": "git", "repository": URL, "rev": PIN, "pull_request": invalid,
            }]}));
            assert!(result.is_err());
        }
    }

    #[test]
    fn malformed_head_is_a_lookup_failure() {
        let error = git_revision("not-a-sha\tHEAD\n", "HEAD").unwrap_err();
        assert!(error.to_string().contains("invalid HEAD"));
    }

    #[test]
    fn checks_shared_git_head_once_and_reports_in_name_order() -> Result<()> {
        let targets = targets(&json!({"packages": [
            {"name": "foo", "source": "git", "repository": URL, "rev": PIN},
            {"name": "bar", "source": "git", "repository": URL, "rev": PIN},
        ]}))?;
        let calls = AtomicUsize::new(0);
        let report = check_targets(&targets, |request| {
            calls.fetch_add(1, Ordering::Relaxed);
            let Request::Git {
                repository,
                reference,
            } = request
            else {
                panic!("expected a Git request");
            };
            assert_eq!(repository, URL);
            assert_eq!(reference, "HEAD");
            Ok(HEAD.to_owned())
        })?;
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(report.failures.is_empty());
        assert!(
            report
                .candidates
                .iter()
                .map(|entry| &entry.name)
                .eq(["bar", "foo"])
        );
        Ok(())
    }

    #[test]
    fn git_watch_compares_registry_against_last_release() -> Result<()> {
        let targets = targets(&json!({"watch": [{
            "name": "foo", "source": "git", "version": "0.2.0", "registry_baseline": "0.1.0",
            "rev": PIN, "repository": URL,
        }]}))?;
        let report = check_targets(&targets, |request| {
            Ok(match request {
                Request::Git { .. } => PIN.to_owned(),
                Request::Registry(_) => "0.2.0".to_owned(),
            })
        })?;
        assert_eq!(report.current.len(), 1);
        assert_eq!(report.current[0].name, "foo");
        assert_eq!(report.current[0].kind, "git");
        assert_eq!(report.candidates[0].pinned.as_deref(), Some("0.1.0"));
        assert_eq!(report.candidates[0].kind, "registry");
        Ok(())
    }

    #[test]
    fn json_exit_codes_distinguish_candidates_and_lookup_failures() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("manifest.json");
        fs::write(
            &path,
            json!({"packages": [{"name": "foo", "version": "0.1.0", "source": "crates.io"}]})
                .to_string(),
        )?;
        for (fail_on_updates, expected) in [(false, 0), (true, 1)] {
            let mut out = Vec::new();
            let status = check_path(&path, true, fail_on_updates, &mut out, |_| {
                Ok("1.0.0".into())
            })?;
            assert_eq!(status, expected);
            let report: Value = serde_json::from_slice(&out)?;
            assert_eq!(report["candidates"][0]["upstream"], "1.0.0");
            assert!(report["candidates"][0].get("ref").is_none());
        }

        let mut out = Vec::new();
        let status = check_path(&path, true, true, &mut out, |_| bail!("network timed out"))?;
        assert_eq!(status, 2);
        let report: Value = serde_json::from_slice(&out)?;
        assert_eq!(report["failures"][0]["name"], "foo");
        assert_eq!(report["failures"][0]["error"], "network timed out");
        assert_eq!(report["candidates"], json!([]));
        Ok(())
    }
}
