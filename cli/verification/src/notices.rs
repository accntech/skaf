//! Collect the licenses and checksums for the CLI's resolved target graph.
use crate::{digest, renderer, root, run};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub type Files = BTreeMap<String, PathBuf>;

fn manifest_dir(package: &Value) -> Result<&Path> {
    Path::new(
        package["manifest_path"]
            .as_str()
            .context("missing manifest path")?,
    )
    .parent()
    .context("manifest has no directory")
}

fn files_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file() {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn filename(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .context("invalid license file name")
}

pub fn collect(target: &str) -> Result<(Files, Value)> {
    let metadata: Value =
        serde_json::from_str(&run(Command::new("cargo").current_dir(root()).args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version=1",
            "--filter-platform",
            target,
        ]))?)?;
    let lock: toml::Value = toml::from_str(&fs::read_to_string(root().join("Cargo.lock"))?)?;
    let mut hashes = BTreeMap::new();
    for pkg in lock["package"]
        .as_array()
        .context("missing lockfile packages")?
    {
        if let Some(hash) = pkg.get("checksum").and_then(toml::Value::as_str) {
            hashes.insert(
                (
                    pkg["name"].as_str().context("package name")?,
                    pkg["version"].as_str().context("version")?,
                ),
                hash,
            );
        }
    }
    let sysroot = run(Command::new("rustc").args(["--print", "sysroot"]))?;
    let mut files = Files::from([
        ("LICENSE".into(), root().join("LICENSE")),
        (
            "notices/rust-library.html".into(),
            Path::new(sysroot.trim()).join("share/doc/rust/COPYRIGHT-library.html"),
        ),
    ]);
    let packages = metadata["packages"]
        .as_array()
        .context("missing metadata packages")?;
    let bindings = packages
        .iter()
        .find(|p| p["name"] == "rquickjs" && p["version"] == "0.15.0");
    let mut crates = Vec::new();
    let mut assets = Vec::new();
    let mut missing = Vec::new();
    for pkg in packages {
        if pkg["id"] == metadata["resolve"]["root"] {
            continue;
        }
        let name = pkg["name"].as_str().context("missing crate name")?;
        let version = pkg["version"].as_str().context("missing version")?;
        let key = format!("{name}-{version}");
        let dir = manifest_dir(pkg)?;
        let mut record = json!({});
        let checksum = if name == "pdfcer-3d" {
            record = json!({"source":"filtered MIT sources with Skaf numeric codec",
                "upstream_archive_sha256":renderer::UPSTREAM,"checksum_kind":"tree-sha256"});
            renderer::verify_manifest(pkg)?
        } else {
            ensure!(
                pkg["source"] == "registry+https://github.com/rust-lang/crates.io-index",
                "unexpected source for {key}"
            );
            hashes
                .get(&(name, version))
                .with_context(|| format!("missing checksum for {key}"))?
                .to_string()
        };
        let mut selected = Vec::new();
        for path in files_in(dir)? {
            let upper = filename(&path)?.to_ascii_uppercase();
            if ["LICENSE", "LICENCE", "COPYING", "NOTICE"]
                .iter()
                .any(|p| upper.starts_with(p))
            {
                selected.push(path);
            }
        }
        match (name, version) {
            ("alloc-stdlib", "0.2.4") => selected.push(root().join("notices/alloc-stdlib-BSD.txt")),
            ("rquickjs-core" | "rquickjs-sys", "0.15.0") => {
                selected.push(
                    manifest_dir(bindings.context("missing rquickjs bindings")?)?.join("LICENSE"),
                );
                if name == "rquickjs-sys" {
                    files.insert(
                        format!("notices/{key}/quickjs/LICENSE"),
                        dir.join("quickjs/LICENSE"),
                    );
                }
            }
            ("pdfcer-3d" | "pdfcer-json" | "pdfcer-vec3" | "pdfcer-jpeg-remux", "0.193.0") => {
                let origin: Value =
                    serde_json::from_slice(&fs::read(dir.join(".cargo_vcs_info.json"))?)?;
                ensure!(
                    origin["git"]["sha1"] == "2f2c86b7c6dcd8a8977fe6c30190c8bda59746c4",
                    "unreviewed revision of {key}"
                );
                if name == "pdfcer-3d" {
                    let supplemental = root().join("notices/prc-rs-MIT.txt");
                    ensure!(
                        digest(&supplemental)?
                            == "1070f0eac655b474adcad72b6216700fd55f19d213175b64f7bdc6c87a32fdd5",
                        "unreviewed PRC supplemental notice"
                    );
                    selected.push(supplemental);
                } else {
                    selected.push(root().join("notices/pdfcer-MIT.txt"));
                }
            }
            _ => {}
        }
        if selected.is_empty() {
            missing.push(key.clone());
        }
        for path in selected {
            files.insert(format!("notices/{key}/{}", filename(&path)?), path);
        }
        if matches!(name, "hayro-interpret" | "hayro-cmap") {
            for path in files_in(&dir.join("assets"))? {
                let base = filename(&path)?;
                assets.push(json!({"crate":key,"asset":base,"sha256":digest(&path)?}));
                if base.ends_with(".txt") || base.ends_with(".md") || base.starts_with("LICENSE") {
                    files.insert(format!("notices/{key}/assets/{base}"), path);
                }
            }
        }
        record["crate"] = json!(key);
        record["license"] = pkg["license"].clone();
        record["repository"] = pkg["repository"].clone();
        record["checksum"] = json!(checksum);
        crates.push(record);
    }
    Ok((
        files,
        json!({"target":target,"crates":crates,"assets":assets,
        "rust":run(Command::new("rustc").arg("-V"))?.trim(),"missing_license_files":missing}),
    ))
}
