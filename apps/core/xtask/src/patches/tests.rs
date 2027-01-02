use super::*;
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
    archive: PathBuf,
    patch: PathBuf,
    output: PathBuf,
    manifest: Value,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let archive = root.join("cargo/registry/cache/index.crates.io-test/demo-1.0.0.crate");
        fs::create_dir_all(archive.parent().unwrap())?;
        fs::create_dir(root.join("patches"))?;
        let patch = root.join("patches/demo.patch");
        fs::write(
            &patch,
            b"--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-before\n+after\n",
        )?;
        let output = root.join("vendor/.prepared");
        let tree = Sha256::new()
            .chain_update(b"src/lib.rs\0")
            .chain_update(Sha256::digest(b"after\n"))
            .finalize();
        let manifest = json!({"packages": [{
            "name": "demo", "version": "1.0.0", "source": "crates.io", "include": ["src"],
            "tree": format!("{tree:x}"), "patch_sha256": digest(&patch)?,
        }]});
        let mut fixture = Self {
            temp,
            archive,
            patch,
            output,
            manifest,
        };
        fixture.pack(false)?;
        Ok(fixture)
    }

    fn pack(&mut self, link: bool) -> Result<()> {
        let file = GzEncoder::new(File::create(&self.archive)?, Compression::fast());
        let mut tar = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        header.set_size(7);
        header.set_mode(0o644);
        tar.append_data(&mut header, "demo-1.0.0/src/lib.rs", &b"before\n"[..])?;
        if link {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            tar.append_link(&mut header, "demo-1.0.0/src/escape", "../../../outside")?;
        }
        tar.into_inner()?.finish()?;
        self.manifest["packages"][0]["sha256"] = json!(digest(&self.archive)?);
        self.save()
    }

    fn save(&self) -> Result<()> {
        fs::write(
            self.temp.path().join("patches/manifest.json"),
            serde_json::to_vec(&self.manifest)?,
        )?;
        Ok(())
    }

    fn prepare(&self, check: bool) -> Result<bool> {
        let root = self.temp.path();
        prepare_with_cache(root, &root.join("cargo"), true, check)
    }
}

#[test]
fn nested_includes_select_only_the_requested_path() -> Result<()> {
    let output = tempfile::tempdir()?;
    let mut archive = tar::Builder::new(Vec::new());
    for name in ["data/base", "data/base-extra", "data/other", "other/base"] {
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        archive.append_data(&mut header, format!("demo/{name}"), &b"x"[..])?;
    }
    let tar = archive.into_inner()?;
    unpack(
        tar.as_slice(),
        output.path(),
        "demo",
        &["data/base".into()],
        &[],
    )?;
    assert_eq!(fs::read(output.path().join("data/base"))?, b"x");
    assert_eq!(fs::read_dir(output.path().join("data"))?.count(), 1);
    assert!(!output.path().join("other").exists());
    Ok(())
}

#[test]
fn verifies_repairs_and_preserves_cached_sources() -> Result<()> {
    let f = Fixture::new()?;
    assert!(f.prepare(true).is_err());
    assert!(!f.temp.path().join("vendor").exists());
    assert!(f.prepare(false)?);
    let file = f.output.join("demo/src/lib.rs");
    assert_eq!(fs::read(&file)?, b"after\n");
    let modified = file.metadata()?.modified()?;
    assert!(!f.prepare(false)?);
    assert_eq!(file.metadata()?.modified()?, modified);
    assert_eq!(digest(&f.archive)?, f.manifest["packages"][0]["sha256"]);
    fs::write(&file, "damage")?;
    assert!(f.prepare(true).is_err());
    assert_eq!(fs::read(&file)?, b"damage");
    assert!(f.prepare(false)?);
    assert!(!f.prepare(true)?);
    assert_eq!(fs::read(file)?, b"after\n");
    Ok(())
}

#[test]
fn concurrent_cold_starts_build_once() -> Result<()> {
    let f = Fixture::new()?;
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..4).map(|_| scope.spawn(|| f.prepare(false))).collect();
        assert_eq!(
            jobs.into_iter()
                .map(|j| j.join().unwrap().unwrap())
                .filter(|built| *built)
                .count(),
            1
        );
    });
    f.prepare(true)?;
    Ok(())
}

#[test]
fn failed_reconstruction_preserves_previous_files() -> Result<()> {
    let mut f = Fixture::new()?;
    f.prepare(false)?;
    f.manifest["packages"][0]["tree"] = json!("0".repeat(64));
    f.save()?;
    assert!(f.prepare(false).is_err());
    assert_eq!(fs::read(f.output.join("demo/src/lib.rs"))?, b"after\n");
    Ok(())
}

#[test]
fn rejects_bad_archives_links_and_modified_patches() -> Result<()> {
    let mut f = Fixture::new()?;
    fs::write(&f.archive, "damage")?;
    assert!(f.prepare(false).is_err());
    fs::remove_file(&f.archive)?;
    assert!(f.prepare(false).is_err());
    f.pack(true)?;
    assert!(f.prepare(false).is_err());
    assert!(!f.output.exists());
    f.pack(false)?;
    f.prepare(false)?;
    fs::write(&f.patch, "damage")?;
    assert!(f.prepare(false).is_err());
    Ok(())
}

#[test]
fn rejects_unsafe_paths_and_unmanaged_directories() -> Result<()> {
    for name in ["/tmp", ".", "../foo", "src//bar", "x\\foo", "C:/foo"] {
        assert!(safe_path(name).is_err());
    }
    let mut f = Fixture::new()?;
    f.manifest["packages"][0]["name"] = json!("../other");
    f.save()?;
    assert!(f.prepare(false).is_err());
    f.manifest["packages"][0]["name"] = json!("demo");
    f.save()?;
    fs::create_dir_all(&f.output)?;
    fs::write(f.output.join("keep"), "mine")?;
    assert!(f.prepare(false).is_err());
    assert_eq!(fs::read(f.output.join("keep"))?, b"mine");
    Ok(())
}

#[test]
fn patch_inventory_matches_cargo_and_lockfile() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let cargo: toml::Table = fs::read_to_string(root.join("Cargo.toml"))?.parse()?;
    let overrides = cargo["patch"].as_table().unwrap();
    let registry = overrides["crates-io"].as_table().unwrap();
    let lock: toml::Table = fs::read_to_string(root.join("Cargo.lock"))?.parse()?;
    let locked = lock["package"].as_array().unwrap();
    let manifest: Value = serde_json::from_slice(&fs::read(root.join("patches/manifest.json"))?)?;
    let packages = packages(root)?;
    let names: BTreeSet<_> = packages.iter().map(|p| p.name.clone()).collect();
    let files: BTreeSet<_> = fs::read_dir(root.join("patches"))?
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "patch"))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, files);
    let paths: BTreeSet<_> = overrides
        .values()
        .flat_map(|t| t.as_table().unwrap().iter())
        .filter(|(_, dep)| {
            dep.get("path")
                .and_then(|p| p.as_str())
                .is_some_and(|p| p.starts_with("vendor/.prepared/"))
        })
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(names, paths);
    let mut repos = BTreeSet::new();
    for pkg in &packages {
        let source = match &pkg.source {
            Source::Registry { .. } => "crates-io",
            Source::Git {
                repository, rev, ..
            } => {
                repos.insert(repository.as_str());
                let manifest_pin = registry
                    .values()
                    .chain(cargo["workspace"]["dependencies"].get(&pkg.name))
                    .any(|pin| {
                        pin.get("git").and_then(|s| s.as_str()) == Some(repository)
                            && pin["rev"].as_str() == Some(rev)
                    });
                // A patched transitive package can inherit its source from
                // another package in the same pinned Git checkout.
                let git_source = format!("git+{repository}?rev={rev}#{rev}");
                let locked_pin = locked.iter().any(|package| {
                    package.get("source").and_then(|s| s.as_str()) == Some(git_source.as_str())
                });
                assert!(manifest_pin || locked_pin, "{}", pkg.name);
                repository.as_str()
            }
        };
        assert_eq!(
            overrides[source][&pkg.name]["path"].as_str().unwrap(),
            format!("vendor/.prepared/{}", pkg.name)
        );
        assert!(
            locked.iter().any(|p| p["name"].as_str() == Some(&pkg.name)
                && p["version"].as_str() == Some(&pkg.version)
                && p.get("source").is_none()),
            "{}",
            pkg.name
        );
    }
    let mut watched = BTreeSet::new();
    for entry in manifest["watch"].as_array().unwrap() {
        let name = entry["name"].as_str().unwrap();
        let source = if entry["source"] == "git" {
            let repo = entry["repository"].as_str().unwrap();
            let rev = entry["rev"].as_str().unwrap();
            watched.insert(name);
            if let Some(pin) = registry.get(name) {
                assert_eq!(pin["git"].as_str(), Some(repo));
                assert_eq!(pin["rev"].as_str(), Some(rev));
            }
            format!("git+{repo}?rev={rev}#{rev}")
        } else {
            "registry+https://github.com/rust-lang/crates.io-index".to_owned()
        };
        assert!(
            locked.iter().any(|p| p["name"].as_str() == Some(name)
                && p["version"].as_str() == entry["version"].as_str()
                && p.get("source").and_then(|s| s.as_str()) == Some(&source)),
            "{name}"
        );
    }
    for (name, pin) in registry {
        if let Some(repo) = pin.get("git").and_then(|s| s.as_str()) {
            assert!(
                repos.contains(repo) || watched.contains(name.as_str()),
                "{name}"
            );
        }
    }
    // Keep Chrono limited to document formats and the pinned office engines.
    for package in locked {
        if package
            .get("dependencies")
            .and_then(|v| v.as_array())
            .is_some_and(|deps| deps.iter().any(|d| d.as_str() == Some("chrono")))
        {
            let name = package["name"].as_str().unwrap();
            let source = package
                .get("source")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            let deckcraft = source.starts_with("git+https://github.com/storytold/deckcraft?rev=")
                && matches!(name, "deckcraft-engine" | "deckcraft-text");
            let gridcraft = source.starts_with("git+https://github.com/storytold/gridcraft?rev=")
                && name == "gridcraft-core";
            let craft_support = source
                .starts_with("git+https://github.com/storytold/craft-libs?rev=")
                && matches!(name, "craft-i18n" | "craft-mime");
            assert!(
                matches!(
                    name,
                    "skaf-docs-engine"
                        | "formats"
                        | "pdf-export"
                        | "craft-doc-binary"
                        | "craft-odf"
                        | "craft-docx"
                        | "craft-drawingml"
                ) || deckcraft
                    || gridcraft
                    || craft_support,
                "{name}"
            );
        }
    }
    // DeckCraft's Rustybuzz shaper uses this parser. The native Skaf font
    // stack continues to use its existing parser dependencies.
    for package in locked {
        if package["name"].as_str() == Some("ttf-parser") {
            assert_eq!(package["version"].as_str(), Some("0.25.1"));
        }
        if package
            .get("dependencies")
            .and_then(|value| value.as_array())
            .is_some_and(|deps| {
                deps.iter().any(|dep| {
                    dep.as_str()
                        .and_then(|value| value.split_ascii_whitespace().next())
                        == Some("ttf-parser")
                })
            })
        {
            assert_eq!(package["name"].as_str(), Some("rustybuzz"));
            assert_eq!(package["version"].as_str(), Some("0.20.1"));
        }
    }
    for name in [
        "paste",
        "proc-macro-error",
        "zbus_names",
        "zvariant",
        "zvariant_derive",
    ] {
        assert!(
            !locked.iter().any(|p| p["name"].as_str() == Some(name)),
            "{name}"
        );
    }
    Ok(())
}
