//! Materialize and verify Cargo path overrides without changing Cargo's caches.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use wait_timeout::ChildExt;
use walkdir::WalkDir;

const MARKER: &str = ".skaf-generated";
const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const SHARED: [&str; 3] = ["LICENSE-APACHE", "LICENSE-MIT", "NOTICE"];

#[derive(Deserialize)]
struct Manifest {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    include: Vec<String>,
    patch_sha256: String,
    tree: String,
    #[serde(flatten)]
    source: Source,
}

#[derive(Deserialize)]
#[serde(tag = "source")]
enum Source {
    #[serde(rename = "crates.io")]
    Registry { sha256: String },
    #[serde(rename = "git")]
    Git {
        repository: String,
        rev: String,
        path: String,
    },
}

fn file_hash(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(
        &mut File::open(path).with_context(|| path.display().to_string())?,
        &mut hash,
    )?;
    Ok(hash.finalize().into())
}

pub fn digest(path: &Path) -> Result<String> {
    // Tree hashes include normalized relative paths and raw file digests, never modes.
    let bytes = if path.is_dir() {
        let mut files = Vec::new();
        for entry in WalkDir::new(path).follow_root_links(false) {
            let entry = entry?;
            ensure!(
                !entry.file_type().is_symlink(),
                "Unexpected link: {}",
                entry.path().display()
            );
            if entry.file_type().is_file() && entry.file_name() != ".DS_Store" {
                let name = entry
                    .path()
                    .strip_prefix(path)?
                    .to_str()
                    .context("Non-UTF8 path")?;
                files.push((
                    name.replace(std::path::MAIN_SEPARATOR, "/"),
                    entry.into_path(),
                ));
            }
        }
        files.sort_unstable();
        let mut hash = Sha256::new();
        for (name, file) in files {
            hash.update(name);
            hash.update([0]);
            hash.update(file_hash(&file)?);
        }
        hash.finalize().into()
    } else {
        file_hash(path)?
    };
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn safe_path(name: &str) -> Result<()> {
    ensure!(
        !name.contains(['\\', ':']) && name.split('/').all(|part| !matches!(part, "" | "." | "..")),
        "Unsafe source path {name:?}"
    );
    Ok(())
}

fn packages(root: &Path) -> Result<Vec<Package>> {
    let patches = root.join("patches");
    let manifest: Manifest = serde_json::from_slice(&fs::read(patches.join("manifest.json"))?)?;
    ensure!(!manifest.packages.is_empty(), "No dependency patches");
    let mut names = BTreeSet::new();
    for package in &manifest.packages {
        let name = &package.name;
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && names.insert(name.to_ascii_lowercase()),
            "Invalid or duplicate package {name:?}"
        );
        let version = semver::Version::parse(&package.version)?;
        ensure!(
            version.pre.is_empty() && version.build.is_empty(),
            "Invalid version for {name}"
        );
        ensure!(
            digest(&patches.join(format!("{name}.patch")))? == package.patch_sha256,
            "Patch checksum mismatch for {name}"
        );
        for item in &package.include {
            safe_path(item)?;
        }
        if let Source::Git {
            repository,
            rev,
            path,
        } = &package.source
        {
            safe_path(path)?;
            ensure!(
                repository.starts_with("https://")
                    && rev.len() == 40
                    && rev.bytes().all(|b| b.is_ascii_hexdigit()),
                "Expected a pinned HTTPS source for {name}"
            );
        }
    }
    Ok(manifest.packages)
}

struct Sources<'a> {
    cargo: &'a Path,
    cache: &'a Path,
    offline: bool,
}

fn matching_dirs(parent: &Path, prefix: &str) -> Result<Vec<PathBuf>> {
    let mut dirs = vec![];
    if parent.is_dir() {
        for entry in fs::read_dir(parent)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(prefix) && entry.path().is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    Ok(dirs)
}

impl Sources<'_> {
    fn registry_archive(&self, pkg: &Package, sha256: &str) -> Result<File> {
        let name = &pkg.name;
        let filename = format!("{name}-{}.crate", pkg.version);
        let cached = self.cache.join(&filename);
        let directories = matching_dirs(&self.cargo.join("registry/cache"), "index.crates.io-")?;
        for path in
            std::iter::once(cached.clone()).chain(directories.iter().map(|d| d.join(&filename)))
        {
            if path.is_file() && digest(&path)? == sha256 {
                return Ok(File::open(path)?);
            }
        }
        ensure!(!self.offline, "Verified {filename} unavailable offline");
        let url = format!("https://static.crates.io/crates/{name}/{filename}");
        let response = ureq::get(&url).timeout(Duration::from_secs(60)).call()?;
        let mut temp = NamedTempFile::new_in(self.cache)?;
        let len = io::copy(&mut response.into_reader().take(MAX_ARCHIVE + 1), &mut temp)?;
        ensure!(
            len <= MAX_ARCHIVE && digest(temp.path())? == sha256,
            "Archive checksum mismatch for {filename}"
        );
        temp.persist(&cached)?;
        Ok(File::open(cached)?)
    }

    fn git_store(&self, repo: &str, rev: &str) -> Result<PathBuf> {
        let stem = repo
            .rsplit('/')
            .next()
            .context("Missing repository name")?
            .trim_end_matches(".git");
        let cached = self
            .cache
            .join(format!("{:x}", Sha256::digest(repo.as_bytes())));
        let stores = matching_dirs(&self.cargo.join("git/db"), &format!("{stem}-"))?;
        for store in std::iter::once(&cached).chain(&stores) {
            if store.is_dir()
                && Command::new("git")
                    .current_dir(store)
                    .args(["cat-file", "-e", &format!("{rev}^{{commit}}")])
                    .output()?
                    .status
                    .success()
            {
                return Ok(store.to_owned());
            }
        }
        ensure!(!self.offline, "Git commit {rev} unavailable offline");
        ensure!(
            Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(&cached)
                .status()?
                .success(),
            "Cannot initialize cache for {repo}"
        );
        let mut fetch = Command::new("git")
            .current_dir(&cached)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_SSL_NO_VERIFY")
            .args(["fetch", "--depth=1", "--no-tags", repo, rev])
            .spawn()?;
        let Some(status) = fetch.wait_timeout(Duration::from_secs(300))? else {
            let _ = fetch.kill();
            fetch.wait()?;
            bail!("Timed out fetching {repo}");
        };
        ensure!(status.success(), "Cannot fetch {rev} from {repo}");
        Ok(cached)
    }

    fn extract(&self, pkg: &Package, directory: &Path) -> Result<()> {
        match &pkg.source {
            Source::Registry { sha256 } => {
                let archive = GzDecoder::new(self.registry_archive(pkg, sha256)?);
                unpack(
                    archive,
                    directory,
                    &format!("{}-{}", pkg.name, pkg.version),
                    &pkg.include,
                    &[],
                )
            }
            Source::Git {
                repository,
                rev,
                path,
            } => {
                // Read objects by commit, never from a potentially modified checkout.
                let store = self.git_store(repository, rev)?;
                let output = Command::new("git")
                    .current_dir(store)
                    // Archive uses checkout line endings unless explicitly configured.
                    .args([
                        "-c",
                        "core.autocrlf=false",
                        "-c",
                        "core.eol=lf",
                        "archive",
                        rev,
                        "--",
                    ])
                    .args(SHARED)
                    .args(pkg.include.iter().map(|part| format!("{path}/{part}")))
                    .output()?;
                ensure!(
                    output.status.success(),
                    "git archive: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                unpack(&output.stdout[..], directory, path, &pkg.include, &SHARED)
            }
        }
    }
}

fn unpack(
    reader: impl Read,
    directory: &Path,
    prefix: &str,
    include: &[String],
    shared: &[&str],
) -> Result<()> {
    let mut remaining = MAX_ARCHIVE;
    let prefix = format!("{prefix}/");
    for entry in tar::Archive::new(reader).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let bytes = entry.path_bytes();
        let name = std::str::from_utf8(&bytes)?;
        safe_path(name)?;
        let relative = if let Some(part) = name.strip_prefix(&prefix) {
            if !include.iter().any(|i| Path::new(part).starts_with(i)) {
                continue;
            }
            part
        } else if shared.contains(&name) {
            name
        } else {
            continue;
        };
        ensure!(
            entry.header().entry_type().is_file() && entry.size() <= remaining,
            "Unexpected archive entry {name}"
        );
        remaining -= entry.size();
        let target = directory.join(relative);
        fs::create_dir_all(target.parent().context("Missing archive parent")?)?;
        let mut file = File::create_new(&target)?;
        ensure!(
            io::copy(&mut entry, &mut file)? == entry.size(),
            "Truncated archive"
        );
        #[cfg(unix)]
        if entry.header().mode()? & 0o111 != 0 {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

fn current(output: &Path, packages: &[Package]) -> Result<bool> {
    ensure!(
        !output.is_symlink() && (!output.exists() || output.join(MARKER).is_file()),
        "Refusing to replace unmanaged directory {}",
        output.display()
    );
    if !output.exists() {
        return Ok(false);
    }
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(output)? {
        let name = entry?.file_name();
        if name != MARKER && name != ".DS_Store" {
            names.insert(name);
        }
    }
    if names.len() != packages.len() {
        return Ok(false);
    }
    for pkg in packages {
        let dir = output.join(&pkg.name);
        if !dir.is_dir() || dir.is_symlink() || digest(&dir)? != pkg.tree {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn prepare(root: &Path, offline: bool, check: bool) -> Result<()> {
    prepare_with_cache(root, &home::cargo_home()?, offline, check)?;
    Ok(())
}

enum PreviousTree {
    Absent,
    Stashed(PathBuf),
}

fn publish_tree(stage: &Path, output: &Path, workspace: tempfile::TempDir) -> Result<()> {
    let previous = if output.exists() {
        let backup = workspace.path().join("previous");
        fs::rename(output, &backup)?;
        PreviousTree::Stashed(backup)
    } else {
        PreviousTree::Absent
    };
    if let Err(error) = fs::rename(stage, output) {
        if let PreviousTree::Stashed(backup) = previous
            && backup.exists()
            && fs::rename(&backup, output).is_err()
        {
            let retained = workspace.keep();
            bail!(
                "{error}. Could not restore previous output from {}",
                retained.display()
            );
        }
        return Err(error.into());
    }
    Ok(())
}

fn prepare_with_cache(root: &Path, cargo: &Path, offline: bool, check: bool) -> Result<bool> {
    let cache = root.join("vendor/.patch-cache");
    let output = root.join("vendor/.prepared");
    // The OS releases the lock on every exit, including an interrupted cold start.
    let _lock = if check {
        None
    } else {
        fs::create_dir_all(&cache)?;
        let lock = File::options()
            .create(true)
            .append(true)
            .read(true)
            .open(cache.join("prepare.lock"))?;
        lock.lock()?;
        Some(lock)
    };
    let packages = packages(root)?;
    if current(&output, &packages)? {
        eprintln!("Verified {} prepared packages.", packages.len());
        return Ok(false);
    }
    ensure!(
        !check,
        "Prepared files missing or stale. Run cargo xtask prepare"
    );
    let sources = Sources {
        cargo,
        cache: &cache,
        offline,
    };
    let temp = tempfile::tempdir_in(&cache)?;
    let stage = temp.path().join("ready");
    fs::create_dir(&stage)?;
    for pkg in &packages {
        let name = &pkg.name;
        eprintln!("Preparing {name} {}", pkg.version);
        let directory = stage.join(name);
        fs::create_dir(&directory)?;
        sources
            .extract(pkg, &directory)
            .with_context(|| format!("Extracting {name}"))?;
        let status = Command::new("git")
            .current_dir(&directory)
            .env("GIT_CEILING_DIRECTORIES", &stage)
            .args([
                "-c",
                "core.autocrlf=false",
                "apply",
                "--no-index",
                "--whitespace=nowarn",
            ])
            .arg(root.join(format!("patches/{name}.patch")))
            .status()?;
        ensure!(status.success(), "Cannot apply {name}.patch");
        ensure!(
            digest(&directory)? == pkg.tree,
            "Reconstructed files differ for {name}"
        );
    }
    File::create(stage.join(MARKER))?;
    publish_tree(&stage, &output, temp)?;
    eprintln!("Prepared {} verified packages.", packages.len());
    Ok(true)
}

#[cfg(test)]
mod tests;
