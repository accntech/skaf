use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, OpenOptions};
#[cfg(unix)]
use cap_std::fs::{OpenOptionsExt, PermissionsExt};
use cap_tempfile::TempDir;

pub(crate) struct Root {
    directory: Dir,
    supplied: PathBuf,
    display: PathBuf,
}

impl Root {
    pub(crate) fn scanner_base(&self, path: &Path) -> Result<(Dir, PathBuf), String> {
        Ok((
            self.directory
                .try_clone()
                .map_err(|error| self.path_error(path, error))?,
            self.relative(path)?.to_path_buf(),
        ))
    }

    pub(crate) fn display_path(&self) -> &Path {
        &self.display
    }

    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let supplied = std::path::absolute(path).map_err(|error| describe(path, error))?;
        let directory = Dir::open_ambient_dir(&supplied, ambient_authority())
            .map_err(|error| describe(path, error))?;
        // The ambient path is used only to label results and recognize absolute
        // operands. Operations are all relative to the already opened directory.
        let display = std::fs::canonicalize(&supplied).map_err(|error| describe(path, error))?;
        Ok(Self {
            directory,
            supplied,
            display,
        })
    }

    pub(crate) fn read(&self, path: &Path, limit: u64) -> Result<(PathBuf, Vec<u8>), String> {
        let relative = self.relative(path)?;
        let resolved = self
            .directory
            .canonicalize(relative)
            .map_err(|error| self.path_error(path, error))?;
        let expected = self
            .directory
            .symlink_metadata(&resolved)
            .map_err(|error| self.path_error(path, error))?;
        let check = |metadata: &cap_std::fs::Metadata| {
            if !metadata.is_file() {
                Err(format!("{}: expected a regular file", path.display()))
            } else if metadata.len() > limit {
                Err(format!("{}: file exceeds {limit} bytes", path.display()))
            } else {
                Ok(())
            }
        };
        check(&expected)?;

        let mut options = OpenOptions::new();
        options.read(true);
        // A FIFO substituted between metadata and open must not block before
        // we can check the type of the opened handle.
        #[cfg(unix)]
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        let file = self
            .directory
            .open_with(&resolved, &options)
            .map_err(|error| self.path_error(path, error))?;
        check(
            &file
                .metadata()
                .map_err(|error| self.path_error(path, error))?,
        )?;
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| self.path_error(path, error))?;
        if bytes.len() as u64 > limit {
            return Err(format!("{}: file exceeds {limit} bytes", path.display()));
        }
        Ok((self.display.join(resolved), bytes))
    }

    pub(crate) fn save_document_bytes(&self, path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
        self.save_with(path, true, |file| file.write_all(bytes))
    }

    pub(crate) fn save_bytes(&self, path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
        self.save_with(path, false, |file| file.write_all(bytes))
    }

    pub(crate) fn create_directories(&self, path: &Path) -> Result<(), String> {
        let relative = self.relative(path)?;
        self.directory
            .create_dir_all(relative)
            .map_err(|error| self.path_error(path, error))
    }

    pub(crate) fn exists(&self, path: &Path) -> Result<bool, String> {
        let relative = self.relative(path)?;
        match self.directory.symlink_metadata(relative) {
            Ok(metadata) if metadata.is_file() => Ok(true),
            Ok(_) => Err(format!("{}: expected a regular file", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(self.path_error(path, e)),
        }
    }

    pub(crate) fn check_fresh_output(&self, path: &Path) -> Result<(), String> {
        self.fresh_path(path).map(|_| ())
    }

    pub(crate) fn fresh_path(&self, path: &Path) -> Result<PathBuf, String> {
        let relative = self.relative(path)?;
        let parent = relative
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = relative
            .file_name()
            .ok_or_else(|| format!("{}: expected an output filename", path.display()))?;
        let directory = self
            .directory
            .open_dir(parent)
            .map_err(|error| self.path_error(path, error))?;
        match directory.symlink_metadata(name) {
            Ok(_) => Err(format!("{} already exists", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let resolved = self
                    .directory
                    .canonicalize(parent)
                    .map_err(|e| self.path_error(path, e))?;
                Ok(self.display.join(resolved).join(name))
            }
            Err(error) => Err(self.path_error(path, error)),
        }
    }

    fn save_with(
        &self,
        path: &Path,
        replace: bool,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> Result<PathBuf, String> {
        let relative = self.relative(path)?;
        let name = relative
            .file_name()
            .ok_or_else(|| format!("{}: expected an output filename", path.display()))?;
        let parent = relative
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let resolved = self
            .directory
            .canonicalize(parent)
            .map_err(|error| self.path_error(path, error))?;
        let destination = self
            .directory
            .open_dir(&resolved)
            .map_err(|error| self.path_error(path, error))?;
        let existing_permissions = if replace {
            match destination.symlink_metadata(name) {
                Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
                Ok(_) => {
                    return Err(format!(
                        "{}: expected a regular output file",
                        path.display()
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(self.path_error(path, error)),
            }
        } else {
            None
        };
        let scratch =
            TempDir::new_in(&destination).map_err(|error| self.path_error(path, error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let permissions = scratch
                .dir_metadata()
                .map_err(|error| self.path_error(path, error))?
                .permissions();
            if permissions.mode() & 0o022 != 0 {
                return Err(format!(
                    "{}: staging directory is writable by other users",
                    path.display()
                ));
            }
            scratch
                .try_clone()
                .and_then(|directory| {
                    directory
                        .into_std_file()
                        .set_permissions(std::fs::Permissions::from_mode(0o700))
                })
                .map_err(|error| self.path_error(path, error))?;
        }

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = scratch
            .open_with("payload", &options)
            .map_err(|error| self.path_error(path, error))?;
        write(&mut file)
            .and_then(|()| file.sync_all())
            .map_err(|error| self.path_error(path, error))?;
        if let Some(permissions) = &existing_permissions {
            file.set_permissions(permissions.clone())
                .map_err(|error| self.path_error(path, error))?;
        }
        drop(file);

        // A hard link publishes the complete file and fails if the destination
        // already exists. Both operands are held directory capabilities.
        if existing_permissions.is_some() {
            scratch
                .rename("payload", &destination, name)
                .map_err(|error| self.path_error(path, error))?;
        } else {
            scratch
                .hard_link("payload", &destination, name)
                .map_err(|error| self.path_error(path, error))?;
        }
        let directory = if resolved == Path::new(".") {
            self.display.clone()
        } else {
            self.display.join(resolved)
        };
        Ok(directory.join(name))
    }

    fn relative<'a>(&self, path: &'a Path) -> Result<&'a Path, String> {
        if path.is_absolute() {
            return path
                .strip_prefix(&self.display)
                .or_else(|_| path.strip_prefix(&self.supplied))
                .map(|p| {
                    if p.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        p
                    }
                })
                .map_err(|_| self.outside(path));
        }
        if path
            .components()
            .any(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
        {
            return Err(self.outside(path));
        }
        Ok(path)
    }

    fn outside(&self, path: &Path) -> String {
        format!(
            "{}: path is outside --root {}",
            path.display(),
            self.display.display()
        )
    }

    fn path_error(&self, path: &Path, error: io::Error) -> String {
        if error.kind() == io::ErrorKind::PermissionDenied {
            format!(
                "{}: {error} (path must be accessible inside --root {})",
                path.display(),
                self.display.display()
            )
        } else {
            describe(path, error)
        }
    }
}

fn describe(path: &Path, error: io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// Publish a new leaf name without replacing a file created by another writer.
pub(crate) fn rename_pdf(
    root: Option<&Root>,
    path: &Path,
    requested: &str,
) -> Result<PathBuf, String> {
    let name = requested.trim();
    if matches!(name, "" | "." | "..") || name.contains(['/', '\\', '\0', ':']) {
        return Err("doc_rename requires a single file name".into());
    }
    let name = if name.to_ascii_lowercase().ends_with(".pdf") {
        name.to_owned()
    } else {
        format!("{name}.pdf")
    };
    let leaf = path.file_name().ok_or("document has no file name")?;
    let parent = path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = match root {
        Some(root) => root
            .directory
            .open_dir(root.relative(parent)?)
            .map_err(|e| root.path_error(path, e))?,
        None => {
            Dir::open_ambient_dir(parent, ambient_authority()).map_err(|e| describe(path, e))?
        }
    };
    if !directory
        .symlink_metadata(leaf)
        .map_err(|e| describe(path, e))?
        .is_file()
    {
        return Err("doc_rename needs a regular file".into());
    }
    if leaf == std::ffi::OsStr::new(&name) {
        return Ok(path.to_owned());
    }
    let output = path.with_file_name(&name);
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        rustix::fs::renameat_with(
            &directory,
            leaf,
            &directory,
            name.as_str(),
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|e| describe(&output, e.into()))?;
        Ok(output)
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    {
        Err(format!(
            "exclusive rename is unavailable for {}",
            output.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_reads_a_regular_file_with_a_size_limit() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("report.txt");
        std::fs::write(&source, b"sample").unwrap();
        let root = Root::open(directory.path()).unwrap();

        let (reported, bytes) = root.read(Path::new("report.txt"), 6).unwrap();
        assert_eq!(reported, source.canonicalize().unwrap());
        assert_eq!(bytes, b"sample");
        assert_eq!(root.read(&source, 6).unwrap().1, b"sample");
        assert!(root.read(&source, 5).unwrap_err().contains("exceeds"));
        assert!(
            root.read(Path::new("."), 6)
                .unwrap_err()
                .contains("regular")
        );
    }

    #[test]
    fn publishing_an_output_fails_when_the_destination_already_exists() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::open(directory.path()).unwrap();
        let output = Path::new("image.png");

        let saved = root.save_bytes(output, b"new output").unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"new output");
        assert!(root.save_bytes(output, b"replacement").is_err());
        assert_eq!(std::fs::read(saved).unwrap(), b"new output");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
