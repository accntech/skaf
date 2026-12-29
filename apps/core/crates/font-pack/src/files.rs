//! Check manifest and asset paths before emitting compile-time file references.
use std::{
    fs::{self, File},
    io::Read as _,
    path::{Path, PathBuf},
};

pub struct PackRoot(PathBuf);

impl PackRoot {
    pub fn open(root: &Path) -> Result<Self, String> {
        let canonical = root.canonicalize().map_err(|error| format!("{}: {error}", root.display()))?;
        if !canonical.is_dir() {
            return Err(format!("{} is not a directory", root.display()));
        }
        Ok(Self(canonical))
    }

    pub fn file(&self, name: &Path) -> Result<Asset, String> {
        let explain = |error: std::io::Error| format!("{}: {error}", name.display());
        let path = self.0.join(name).canonicalize().map_err(explain)?;
        if !path.starts_with(&self.0) || path.to_str().is_none_or(|utf8| utf8.contains(['\r', '\n'])) {
            return Err(format!("invalid font pack path {}", name.display()));
        }
        let metadata = fs::metadata(&path).map_err(explain)?;
        if !metadata.is_file() {
            return Err(format!("{} is not a regular font pack file", name.display()));
        }
        Ok(Asset { path, size: metadata.len() })
    }
}

pub struct Asset {
    pub path: PathBuf,
    pub size: u64,
}

impl Asset {
    /// Bound the read itself, even if the file grows after its size was checked.
    pub fn read_manifest(&self, limit: usize) -> Result<String, String> {
        let explain = |error: std::io::Error| format!("{}: {error}", self.path.display());
        let mut text = String::new();
        File::open(&self.path).map_err(explain)?.take((limit as u64).saturating_add(1)).read_to_string(&mut text).map_err(explain)?;
        if text.len() > limit {
            return Err(format!("font manifest exceeds {limit} bytes"));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_pack_and_manifest_reads_are_bounded() -> Result<(), Box<dyn std::error::Error>> {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let scratch = std::env::temp_dir().join(format!("skaf-font-pack-{}", std::process::id()));
        fs::create_dir(&scratch)?;
        let scratch = Scratch(scratch);
        let root_path = scratch.0.join("fonts");
        fs::create_dir(&root_path)?;
        fs::write(root_path.join("manifest.txt"), "sample")?;
        let outside = scratch.0.join("outside.txt");
        fs::write(&outside, "outside")?;

        let root = PackRoot::open(&root_path)?;
        let manifest = root.file(Path::new("manifest.txt"))?;
        assert_eq!(manifest.read_manifest(6)?, "sample");
        assert!(manifest.read_manifest(5).is_err());
        assert!(root.file(&outside).is_err());
        assert!(root.file(Path::new("../outside.txt")).is_err());
        assert!(root.file(Path::new(".")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root_path.join("outside-link"))?;
            assert!(root.file(Path::new("outside-link")).is_err());
        }
        Ok(())
    }
}
