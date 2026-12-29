use anyhow::{Context, Result, ensure};
use confined_files::Root;
use std::path::{Component, Path};

const MAX_FILE_BYTES: u64 = 64 << 20;

pub struct Folder(Root);

impl Folder {
    pub fn open(path: &Path) -> Result<Self> {
        Root::open(path).map(Self).map_err(anyhow::Error::msg)
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.0
            .read(relative(path)?, MAX_FILE_BYTES)
            .map(|(_, bytes)| bytes)
            .map_err(anyhow::Error::msg)
    }

    pub fn create(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let path = relative(path)?;
        path.file_name().context("Choose an output filename.")?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "The output exceeds 64 MiB."
        );
        self.0
            .save_bytes(path, bytes)
            .map(drop)
            .map_err(anyhow::Error::msg)
    }
}

fn relative(raw: &str) -> Result<&Path> {
    let path = Path::new(raw);
    ensure!(
        !raw.is_empty()
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "Use a path relative to the configured folder without parent components."
    );
    #[cfg(windows)]
    ensure!(
        path.components().all(|component| match component {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                let stem = name
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .trim_end()
                    .to_ascii_uppercase();
                !name.contains(':')
                    && !name.ends_with(['.', ' '])
                    && !matches!(
                        stem.as_str(),
                        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
                    )
                    && !["COM", "LPT"].iter().any(|prefix| {
                        stem.strip_prefix(prefix).is_some_and(|n| {
                            matches!(
                                n,
                                "1" | "2"
                                    | "3"
                                    | "4"
                                    | "5"
                                    | "6"
                                    | "7"
                                    | "8"
                                    | "9"
                                    | "¹"
                                    | "²"
                                    | "³"
                            )
                        })
                    })
            }
            _ => false,
        }),
        "Choose a regular file."
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn roots_only_read_and_publish_named_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("root");
        fs::create_dir(&root)?;
        fs::write(temp.path().join("private.txt"), "private")?;
        let folder = Folder::open(&root)?;
        assert!(folder.read("../private.txt").is_err());
        assert!(folder.create("../private.txt", b"new").is_err());
        assert!(folder.read(".").is_err());
        folder.create("saved.txt", b"new")?;
        assert!(folder.create("saved.txt", b"replace").is_err());
        assert_eq!(folder.read("saved.txt")?, b"new");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn links_to_other_folders_cannot_grant_access() -> Result<()> {
        let root = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        fs::write(other.path().join("private.txt"), "private")?;
        std::os::unix::fs::symlink(other.path(), root.path().join("elsewhere"))?;
        let folder = Folder::open(root.path())?;
        assert!(folder.read("elsewhere/private.txt").is_err());
        assert!(folder.create("elsewhere/new.txt", b"no").is_err());
        Ok(())
    }
}
