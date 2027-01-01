//! Produce the qualified archive and validate the extracted payload before installation.
use crate::{
    contract, digest, install,
    notices::{self, Files},
    repo_root, root, run, write_json,
};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, GzBuilder, read::GzDecoder};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::Command,
};

const LIBRARIES: &[&str] = &[
    "/usr/lib/libSystem.B.dylib",
    "/usr/lib/libiconv.2.dylib",
    "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
];

fn mode(name: &str) -> u32 {
    if name == "skaf-cli" { 0o755 } else { 0o644 }
}

// The release digest covers the container as well as its contents. Use USTAR
// with fixed ownership, six octal checksum digits, and 20-block record padding.
fn archive(path: &Path, files: &Files) -> Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    let stream = GzBuilder::new()
        .filename("evaluation.tar")
        .mtime(0)
        .operating_system(255)
        .write(File::create_new(path)?, Compression::best());
    let mut tar = tar::Builder::new(stream);
    let mut size = 1024;
    for (name, source) in files {
        ensure!(
            source.symlink_metadata()?.is_file(),
            "invalid source for {name}"
        );
        hashes.insert(name.clone(), digest(source)?);
        let file = File::open(source)?;
        let length = file.metadata()?.len();
        let mut header = tar::Header::new_ustar();
        header.set_path(name)?;
        header.set_size(length);
        header.set_mode(mode(name));
        header.set_entry_type(tar::EntryType::Regular);
        header.set_uid(0);
        header.set_gid(0);
        header.set_cksum();
        let checksum = format!("{:06o}\0 ", header.cksum()?);
        header
            .as_old_mut()
            .cksum
            .copy_from_slice(checksum.as_bytes());
        tar.append(&header, file)?;
        size += 512 + length.next_multiple_of(512);
    }
    let mut stream = tar.into_inner()?;
    stream.write_all(&vec![0; (size.next_multiple_of(10240) - size) as usize])?;
    stream.finish()?;
    Ok(hashes)
}

fn extract(
    archive: &Path,
    destination: &Path,
    expected: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<String>>> {
    fs::create_dir(destination)?;
    let prefixes = [
        env::home_dir().context("missing home")?,
        repo_root().to_owned(),
    ]
    .map(|path| path.as_os_str().as_encoded_bytes().to_ascii_lowercase());
    let mut markers = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut tar = tar::Archive::new(GzDecoder::new(File::open(archive)?));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let relative = entry.path()?.into_owned();
        let name = relative.to_str().context("invalid archive name")?;
        let hash = expected.get(name).context("unexpected archive member")?;
        ensure!(
            relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
                && seen.insert(name.to_string()),
            "unsafe or repeated archive entry {name}"
        );
        let h = entry.header();
        ensure!(
            h.entry_type().is_file() && h.mode()? == mode(name),
            "invalid member or permissions for {name}"
        );
        ensure!(
            h.uid()? == 0
                && h.gid()? == 0
                && h.mtime()? == 0
                && h.username()?.unwrap_or("").is_empty()
                && h.groupname()?.unwrap_or("").is_empty(),
            "local account or timestamp in {name}"
        );
        let path = destination.join(&relative);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut payload = name.as_bytes().to_vec();
        payload.push(0);
        entry.read_to_end(&mut payload)?;
        File::create_new(&path)?.write_all(&payload[name.len() + 1..])?;
        fs::set_permissions(&path, fs::Permissions::from_mode(mode(name)))?;
        ensure!(
            digest(&path)? == *hash,
            "archive digest mismatch for {name}"
        );
        payload.make_ascii_lowercase();
        let contains = |needle: &[u8]| memchr::memmem::find(&payload, needle).is_some();
        ensure!(
            !prefixes.iter().any(|p| contains(p)),
            "local build path in {name}"
        );
        let found: Vec<_> = contract::DESKTOP_MARKERS
            .iter()
            .filter(|m| contains(m.as_bytes()))
            .map(|s| s.to_string())
            .collect();
        if !found.is_empty() {
            markers.insert(name.to_owned(), found);
        }
    }
    ensure!(seen.len() == expected.len(), "missing archive members");
    Ok(markers)
}

pub fn stage(work: &Path, target: &str, binary: Option<&Path>) -> Result<(PathBuf, Value)> {
    let work = work.canonicalize()?;
    let binary = match binary {
        Some(path) => path.to_owned(),
        None => contract::build_candidate(target, true)?,
    };
    let (mut files, inventory) = notices::collect(target)?;
    let inventory_path = work.join("inventory.json");
    write_json(&inventory_path, &inventory)?;
    files.insert("skaf-cli".to_string(), binary);
    files.insert("notices/inventory.json".to_string(), inventory_path);
    let path = work.join("evaluation.tar.gz");
    let expected = archive(&path, &files)?;
    let extracted = work.join("extracted");
    let markers = extract(&path, &extracted, &expected)?;
    let staged = extracted.join("skaf-cli");
    ensure!(
        staged.metadata()?.permissions().mode() & 0o111 != 0,
        "extracted CLI is not executable"
    );
    let output = run(Command::new("otool").arg("-L").arg(&staged))?;
    let linked: Vec<_> = output
        .lines()
        .skip(1)
        .map(|s| s.trim().split(" (").next().unwrap())
        .collect();
    ensure!(!linked.is_empty(), "no native library information");
    let unreviewed: BTreeSet<_> = linked
        .iter()
        .filter(|name| !LIBRARIES.contains(name))
        .collect();
    let report = json!({"archive_sha256":digest(path)?,"members":files.len(),"member_hashes":expected,
        "inventory":inventory, "binary_sha256":digest(&staged)?,"dependencies":inventory["crates"].as_array().unwrap().len(),
        "renderer_asset_files":inventory["assets"].as_array().unwrap().len(),"linked":linked,"unreviewed_libraries":unreviewed,
        "binary_markers":markers.get("skaf-cli").cloned().unwrap_or_default(),"unexpected_member_markers":markers,
        "build_paths_found":false,"missing_license_files":inventory["missing_license_files"]});
    Ok((staged, report))
}

fn complete_tool_outcomes(snapshot: &Value, tools: &BTreeMap<String, Value>) -> bool {
    let Some(rows) = snapshot["tool_outcomes"].as_array() else {
        return false;
    };
    rows.len() == tools.len()
        && rows.iter().zip(tools.keys()).all(|(row, name)| {
            let Some(row) = row.as_array() else {
                return false;
            };
            row.len() == 5
                && row[0].as_str() == Some(name.as_str())
                && row[1..]
                    .iter()
                    .all(|count| count.as_u64().is_some_and(|n| n > 0))
        })
}

fn check_release(snapshot: &Value, target: &str, package: &Value) -> Result<()> {
    let baseline = crate::baseline::Baseline::load()?;
    let identity = &snapshot["identity"];
    ensure!(
        identity["target"] == target
            && target == baseline.target
            && identity["reference_sha256"] == baseline.reference_sha256
            && snapshot["baseline"] == baseline.identity()
            && snapshot["provenance"] == baseline.provenance()
            && snapshot["source_inventory"] == contract::source_inventory()?
            && snapshot["reviewed_commands"] == json!(baseline.reviewed_commands)
            && snapshot["identical_tool_descriptions"] == json!([])
            && identity["lockfile_sha256"] == digest(root().join("Cargo.lock"))?
            && identity["candidate_sha256"].is_string()
            && identity["candidate_sha256"] == package["binary_sha256"]
            && snapshot["package"]["archive_sha256"].is_string()
            && snapshot["package"]["archive_sha256"] == package["archive_sha256"]
            && snapshot["prior_notice_retained"] == false
            && snapshot["failed_drivers"] == json!([])
            && snapshot["changed_tool_contracts"] == json!([])
            && snapshot["keychain"]["passed"] == true
            && snapshot["registered_tools"] == 233
            && complete_tool_outcomes(snapshot, &baseline.tools()?)
            && ["reference", "candidate"]
                .iter()
                .all(|side| ["distinct_success", "distinct_error"]
                    .iter()
                    .all(|metric| snapshot["outcomes"][side][metric] == 233)),
        "release differs from QUALIFICATION.json, requalify it before packaging"
    );
    Ok(())
}

fn install_distribution(sources: &[(&str, PathBuf)]) -> Result<()> {
    let repo = repo_root();
    let dist = repo.join("dist");
    install::install(&dist, sources, &repo.join("target/package-rollback"))?;
    println!("Installed packages in {}", dist.display());
    Ok(())
}

pub fn install_desktop(app: PathBuf, dmg: Option<PathBuf>) -> Result<()> {
    ensure!(
        cfg!(target_os = "macos"),
        "macOS packaging requires a native Apple target"
    );
    let mut sources = vec![("Skaf.app", app)];
    if let Some(dmg) = dmg {
        sources.push(("Skaf.dmg", dmg));
    }
    install_distribution(&sources)
}

pub fn execute(
    release: bool,
    desktop: Option<PathBuf>,
    dmg: Option<PathBuf>,
    skip_build: bool,
    check: bool,
) -> Result<()> {
    let target = run(Command::new("rustc").args(["--print", "host-tuple"]))?;
    let target = target.trim();
    ensure!(
        target.ends_with("-apple-darwin"),
        "macOS packaging requires a native Apple target"
    );
    let snapshot: Value = serde_json::from_slice(&fs::read(root().join("QUALIFICATION.json"))?)?;
    if !skip_build && env::var("CARGO_NET_OFFLINE").as_deref() != Ok("true") {
        ensure!(
            Command::new("cargo")
                .current_dir(root())
                .args(["fetch", "--locked"])
                .status()?
                .success(),
            "cargo fetch failed"
        );
    }
    let inputs = contract::source_inventory()?;
    ensure!(
        inputs["findings"] == json!([]),
        "unexpected CLI source markers: {}",
        inputs["findings"]
    );
    let dependencies = contract::dependency_check("all")?;
    ensure!(
        dependencies["unexpected_sources"] == json!([]),
        "unexpected CLI dependencies: {}",
        dependencies["unexpected_sources"]
    );
    let binary = if release && skip_build {
        let metadata: Value =
            serde_json::from_str(&run(Command::new("cargo").current_dir(root()).args([
                "metadata",
                "--locked",
                "--offline",
                "--no-deps",
                "--format-version=1",
            ]))?)?;
        Path::new(
            metadata["target_directory"]
                .as_str()
                .context("missing Cargo target directory")?,
        )
        .join(target)
        .join("release/skaf-cli")
    } else {
        contract::build_candidate(target, release)?
    };
    let repo = repo_root();
    let dist = repo.join("dist");
    let mut builder = tempfile::Builder::new();
    builder.prefix(".cli-stage-");
    let temp = if check {
        builder.tempdir()?
    } else {
        fs::create_dir_all(&dist)?;
        builder.tempdir_in(&dist)?
    };
    let work = temp.path();
    let (staged, package) = stage(work, target, Some(&binary))?;
    ensure!(
        package["missing_license_files"] == json!([])
            && package["unreviewed_libraries"] == json!([])
            && package["unexpected_member_markers"] == json!({}),
        "unreviewed dependencies, notices or markers in package"
    );
    if release {
        check_release(&snapshot, target, &package)?;
    }
    ensure!(
        json!(contract::help_commands(&staged)?) == snapshot["reviewed_commands"]
            && contract::registry(&staged)?.len()
                == snapshot["registered_tools"]
                    .as_u64()
                    .context("missing tool count")? as usize
            && inputs == contract::source_inventory()?
            && contract::dependency_check(target)?["unexpected_sources"] == json!([]),
        "standalone build changed or command inventory is incomplete"
    );
    println!(
        "Verified {} members, archive SHA-256 {}",
        package["members"], package["archive_sha256"]
    );
    if check {
        return Ok(());
    }
    let licenses = work.join("skaf-cli-licenses");
    fs::create_dir(&licenses)?;
    for name in ["LICENSE", "notices"] {
        fs::rename(staged.with_file_name(name), licenses.join(name))?;
    }
    let mut sources = vec![
        ("skaf-cli", staged),
        ("skaf-cli-licenses", licenses),
        ("skaf-cli-macos.tar.gz", work.join("evaluation.tar.gz")),
    ];
    if let Some(app) = desktop {
        sources.push(("Skaf.app", app));
    }
    if let Some(dmg) = dmg {
        sources.push(("Skaf.dmg", dmg));
    }
    install_distribution(&sources)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_is_reproducible_and_extraction_checks_each_member() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let exe = dir.join("binary");
        let notice = dir.join("notice");
        fs::write(&exe, b"fixture executable")?;
        fs::write(&notice, b"fixture notice")?;
        let files = Files::from([
            ("skaf-cli".into(), exe.clone()),
            ("notices/example/LICENSE".into(), notice),
        ]);
        let first = dir.join("first.tar.gz");
        let second = dir.join("second.tar.gz");
        let mut expected = archive(&first, &files)?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        archive(&second, &files)?;
        assert_eq!(fs::read(&first)?, fs::read(&second)?);

        let extracted = dir.join("payload");
        assert!(extract(&first, &extracted, &expected)?.is_empty());
        for (name, hash) in &expected {
            let path = extracted.join(name);
            assert_eq!(digest(&path)?, *hash);
            assert_eq!(path.metadata()?.permissions().mode() & 0o777, mode(name));
        }
        expected.insert("skaf-cli".into(), "changed".into());
        assert!(extract(&first, &dir.join("invalid"), &expected).is_err());
        Ok(())
    }

    #[test]
    fn archive_rejects_symbolic_links_and_detects_unexpected_notice_markers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let notice = dir.join("notice");
        let link = dir.join("link");
        fs::write(
            &notice,
            "Automation on this platform uses unreviewed Skaf_Engine and Skaf_Pdf_Engine dependencies",
        )?;
        std::os::unix::fs::symlink(&notice, &link)?;
        let name = "notices/example/LICENSE";
        let mut files = Files::from([(name.into(), link)]);
        assert!(archive(&dir.join("link.tar.gz"), &files).is_err());
        files.insert(name.into(), notice);
        let path = dir.join("notice.tar.gz");
        let expected = archive(&path, &files)?;
        let markers = extract(&path, &dir.join("out"), &expected)?;
        assert_eq!(markers[name], ["skaf_engine", "skaf_pdf_engine"]);
        Ok(())
    }

    #[test]
    fn release_requires_qualified_payload_and_complete_results() -> Result<()> {
        let mut snapshot: Value = serde_json::from_str(include_str!("../../QUALIFICATION.json"))?;
        // Model a qualification for the current inputs in the test fixture.
        let baseline = crate::baseline::Baseline::load()?;
        snapshot["baseline"] = baseline.identity();
        snapshot["provenance"] = baseline.provenance();
        snapshot["source_inventory"] = contract::source_inventory()?;
        snapshot["identity"]["reference_sha256"] = json!(baseline.reference_sha256);
        snapshot["identity"]["lockfile_sha256"] = json!(digest(root().join("Cargo.lock"))?);
        let target = snapshot["identity"]["target"].as_str().unwrap();
        let package = &snapshot["package"];
        check_release(&snapshot, target, package)?;
        for key in ["binary_sha256", "archive_sha256"] {
            let mut changed = package.clone();
            changed[key] = json!("wrong");
            assert!(check_release(&snapshot, target, &changed).is_err());
        }
        for key in ["baseline", "provenance", "source_inventory"] {
            let mut missing_evidence = snapshot.clone();
            missing_evidence.as_object_mut().unwrap().remove(key);
            assert!(check_release(&missing_evidence, target, package).is_err());
        }
        let mut stale_reference = snapshot.clone();
        stale_reference["identity"]["reference_sha256"] = json!("wrong");
        assert!(check_release(&stale_reference, target, package).is_err());
        let mut incomplete = snapshot.clone();
        incomplete["outcomes"]["reference"]["distinct_error"] = json!(232);
        assert!(check_release(&incomplete, target, package).is_err());
        let mut missing_case = snapshot.clone();
        missing_case["tool_outcomes"][0][4] = json!(0);
        assert!(check_release(&missing_case, target, package).is_err());
        let mut stale = snapshot.clone();
        stale["identity"]["lockfile_sha256"] = json!("wrong");
        assert!(check_release(&stale, target, package).is_err());
        Ok(())
    }
}
