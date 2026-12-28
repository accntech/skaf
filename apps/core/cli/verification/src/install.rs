//! Install complete distribution members as a transaction under the packaging lock.

use anyhow::{Context, Result, bail};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io,
    path::{Component, Path, PathBuf},
};

pub fn install(dist: &Path, sources: &[(&str, PathBuf)], backups: &Path) -> Result<()> {
    let mut names = HashSet::with_capacity(sources.len());
    for (name, _) in sources {
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(Component::Normal(component)) if component == *name)
            || components.next().is_some()
            || !names.insert(name)
        {
            bail!("invalid distribution member {name:?}");
        }
    }

    fs::create_dir_all(dist)
        .with_context(|| format!("create distribution directory {}", dist.display()))?;
    fs::create_dir_all(backups)
        .with_context(|| format!("create backup directory {}", backups.display()))?;
    let lock_path = backups.join(".lock");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("open packaging lock {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("acquire packaging lock {}", lock_path.display()))?;

    let backup = tempfile::Builder::new()
        .prefix("previous-")
        .tempdir_in(backups)?;
    let mut saved = Vec::new();
    let mut installed = Vec::new();
    let result = (|| -> Result<()> {
        for (name, _) in sources {
            let destination = dist.join(name);
            // symlink_metadata sees a dangling link so we can restore it on failure too.
            match fs::symlink_metadata(&destination) {
                Ok(_) => {
                    rename(&destination, &backup.path().join(name))?;
                    saved.push(*name);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("inspect {}", destination.display()));
                }
            }
        }
        for (name, source) in sources {
            rename(source, &dist.join(name))?;
            installed.push((*name, source));
        }
        Ok(())
    })();

    if let Err(error) = result {
        let mut failed = Vec::new();
        for (name, source) in installed.into_iter().rev() {
            if let Err(rollback) = rename(&dist.join(name), source) {
                failed.push((name, rollback));
            }
        }
        for name in saved {
            // Preserve the old member in the backup if the newly installed member
            // could not be moved out of the distribution.
            if !failed.iter().any(|(member, _)| *member == name)
                && let Err(rollback) = rename(&backup.path().join(name), &dist.join(name))
            {
                failed.push((name, rollback));
            }
        }
        if failed.is_empty() {
            return Err(error);
        }
        let preserved = backup.keep();
        let failures = failed
            .into_iter()
            .map(|(_, error)| format!("{error:#}"))
            .collect::<Vec<_>>();
        return Err(error).context(format!(
            "package installation failed and rollback was incomplete. Backup kept at {}. {}",
            preserved.display(),
            failures.join(". ")
        ));
    }

    if !saved.is_empty() {
        println!("Previous package saved in {}", backup.keep().display());
    }
    Ok(())
}

fn rename(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to).with_context(|| format!("move {} to {}", from.display(), to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _root: tempfile::TempDir,
        dist: PathBuf,
        backups: PathBuf,
        sources: Vec<(&'static str, PathBuf)>,
    }

    impl Fixture {
        fn new() -> Result<Self> {
            let root = tempfile::tempdir()?;
            let dist = root.path().join("dist");
            let backups = root.path().join("backups");
            fs::create_dir_all(dist.join("Skaf.app"))?;
            fs::write(dist.join("Skaf.app/LICENSE-MIT"), "desktop")?;
            fs::write(dist.join("skaf-cli"), "previous")?;
            fs::create_dir(dist.join("skaf-cli-licenses"))?;
            fs::write(dist.join("skaf-cli-licenses/NOTICE.md"), "previous notice")?;

            let binary = root.path().join("binary");
            let licenses = root.path().join("licenses");
            fs::write(&binary, "standalone")?;
            fs::create_dir(&licenses)?;
            fs::write(licenses.join("LICENSE"), "standalone license")?;
            let sources = vec![("skaf-cli", binary), ("skaf-cli-licenses", licenses)];
            Ok(Self {
                _root: root,
                dist,
                backups,
                sources,
            })
        }
    }

    #[test]
    fn old_notices_are_never_merged_and_desktop_is_preserved() -> Result<()> {
        let fixture = Fixture::new()?;
        install(&fixture.dist, &fixture.sources, &fixture.backups)?;
        assert_eq!(
            fs::read_to_string(fixture.dist.join("skaf-cli"))?,
            "standalone"
        );
        let notices = fixture.dist.join("skaf-cli-licenses");
        assert_eq!(
            fs::read_to_string(notices.join("LICENSE"))?,
            "standalone license"
        );
        assert_eq!(fs::read_dir(notices)?.count(), 1);
        assert_eq!(
            fs::read_to_string(fixture.dist.join("Skaf.app/LICENSE-MIT"))?,
            "desktop"
        );

        let backup = fs::read_dir(fixture.backups)?
            .filter_map(std::result::Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().starts_with("previous-"))
            .context("expected the previous package backup")?
            .path();
        assert_eq!(fs::read_to_string(backup.join("skaf-cli"))?, "previous");
        assert_eq!(
            fs::read_to_string(backup.join("skaf-cli-licenses/NOTICE.md"))?,
            "previous notice"
        );
        Ok(())
    }

    #[test]
    fn failed_install_restores_both_products() -> Result<()> {
        let mut fixture = Fixture::new()?;
        fixture
            .sources
            .push(("Skaf.app", fixture._root.path().join("missing")));
        let error = install(&fixture.dist, &fixture.sources, &fixture.backups).unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().map(io::Error::kind),
            Some(io::ErrorKind::NotFound)
        );
        assert_eq!(
            fs::read_to_string(fixture.dist.join("skaf-cli"))?,
            "previous"
        );
        assert_eq!(
            fs::read_to_string(fixture.dist.join("skaf-cli-licenses/NOTICE.md"))?,
            "previous notice"
        );
        assert_eq!(
            fs::read_to_string(fixture.dist.join("Skaf.app/LICENSE-MIT"))?,
            "desktop"
        );
        assert_eq!(fs::read_to_string(&fixture.sources[0].1)?, "standalone");
        assert_eq!(
            fs::read_to_string(fixture.sources[1].1.join("LICENSE"))?,
            "standalone license"
        );
        Ok(())
    }
}
