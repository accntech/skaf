//! Check the exact reviewed tree, with an optional comparison to the pinned crate archive.
use crate::{digest, root};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub const VERSION: &str = "0.193.0";
pub const UPSTREAM: &str = "998d175d8816bc96173b80e6bf7f7b0712a38687337d2a6625136512a2680136";
const TREE: &str = "3c3be2f99dab3687fc3755565e94ca32088ce76a7df600f127abb0e9b9a49ed9";
pub const CODEC: &str = "src/prc/acof.rs";

pub fn directory() -> PathBuf {
    root().join("third_party/pdfcer-3d")
}

fn files(dir: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    ensure!(dir.canonicalize()? == dir, "Renderer path is a link");
    let mut files = BTreeMap::new();
    for entry in WalkDir::new(dir).follow_root_links(false) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(
            entry.file_type().is_file(),
            "Unexpected renderer entry {}",
            entry.path().display()
        );
        let relative = entry.path().strip_prefix(dir)?.to_owned();
        files.insert(relative, fs::read(entry.path())?);
    }
    Ok(files)
}

fn check_tree(dir: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    // The reviewed digest orders paths by component, with slash separators on all platforms.
    for (name, bytes) in files(dir)? {
        hash.update(
            name.to_str()
                .context("Invalid renderer filename")?
                .replace(std::path::MAIN_SEPARATOR, "/"),
        );
        hash.update([0]);
        hash.update(Sha256::digest(bytes));
    }
    let actual = crate::hex(&hash.finalize());
    ensure!(actual == TREE, "Unreviewed renderer tree {actual}");
    Ok(actual)
}

pub fn verify_tree() -> Result<String> {
    check_tree(&directory())
}

pub fn verify_manifest(package: &Value) -> Result<String> {
    ensure!(
        package["name"] == "pdfcer-3d"
            && package["version"] == VERSION
            && package.get("source") == Some(&Value::Null)
            && package["manifest_path"]
                .as_str()
                .map(Path::new)
                .is_some_and(|p| p == directory().join("Cargo.toml")),
        "Unexpected renderer resolution"
    );
    verify_tree()
}

pub fn compare_upstream(archive: &Path) -> Result<()> {
    ensure!(digest(archive)? == UPSTREAM, "Unreviewed renderer archive");
    let mut expected = BTreeMap::from([
        (
            PathBuf::from("LICENSE"),
            fs::read(root().join("notices/pdfcer-MIT.txt"))?,
        ),
        (
            PathBuf::from("prc-rs-MIT.txt"),
            fs::read(root().join("notices/prc-rs-MIT.txt"))?,
        ),
    ]);
    let prefix = format!("pdfcer-3d-{VERSION}");
    let mut tar = tar::Archive::new(GzDecoder::new(fs::File::open(archive)?));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.strip_prefix(&prefix)?.to_owned();
        if name == Path::new(CODEC) {
            continue;
        }
        if name == Path::new(".cargo_vcs_info.json")
            || (name.starts_with("src") && name.extension().is_some_and(|ext| ext == "rs"))
        {
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            expected.insert(name, data);
        } else if name == Path::new("Cargo.toml") {
            let mut manifest = String::new();
            entry.read_to_string(&mut manifest)?;
            let filtered = manifest
                .split("[dev-dependencies.")
                .next()
                .unwrap_or_default()
                .replace("[[test]]\nname = \"all\"\npath = \"tests/all.rs\"\n\n", "")
                .replace("readme = \"README.md\"\n", "")
                .replace("publish = true", "publish = false");
            expected.insert(name, filtered.into_bytes());
        }
    }
    let mut actual = files(&directory())?;
    ensure!(
        actual.remove(Path::new(CODEC)).is_some(),
        "Missing independent numeric codec"
    );
    for name in actual.keys().chain(expected.keys()) {
        ensure!(
            actual.get(name) == expected.get(name),
            "Unexpected source difference in {}",
            name.display()
        );
    }
    println!(
        "Verified {} renderer inputs excluding the independent numeric codec",
        expected.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_shadow_package() {
        let package = json!({"name":"pdfcer-3d","version":VERSION,"source":null,"manifest_path":root().join("Cargo.toml")});
        assert!(
            verify_manifest(&package)
                .unwrap_err()
                .to_string()
                .contains("resolution")
        );
    }

    #[test]
    fn unreviewed_asset_changes_the_digest() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let copy = dir.path().canonicalize()?;
        for (name, bytes) in files(&directory())? {
            let target = copy.join(name);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::write(target, bytes)?;
        }
        assert_eq!(check_tree(&copy)?, TREE);
        fs::create_dir(copy.join("data"))?;
        fs::write(copy.join("data/table.csv"), "unexpected")?;
        assert!(check_tree(&copy).unwrap_err().to_string().contains("tree"));
        Ok(())
    }
}
