//! Files are opened without truncation. Check both the directory entry
//! and the handle before reading, locking or publishing anything.
use super::*;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{Metadata, OpenOptions},
    io::{ErrorKind, Read},
};

fn link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    if meta.file_attributes() & 0x400 != 0 {
        return true;
    }
    meta.file_type().is_symlink()
}

pub(super) fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Ok(entry) if link(&entry) => Err(io::Error::new(ErrorKind::InvalidInput, "recovery paths cannot be links")),
        other => other.map(Some),
    }
}
pub(super) fn directory(path: &Path) -> io::Result<bool> {
    match metadata(path)? {
        Some(info) if !info.is_dir() => Err(io::Error::new(ErrorKind::NotADirectory, format!("{} is not a directory", path.display()))),
        Some(_) => Ok(true),
        None => Ok(false),
    }
}
pub(super) fn require_dir(dir: &Path) -> io::Result<()> {
    if directory(dir)? { Ok(()) } else { Err(ErrorKind::NotFound.into()) }
}

pub(super) fn private_dir(path: &Path) -> io::Result<()> {
    let mut options = fs::DirBuilder::new();
    #[cfg(unix)]
    options.mode(0o700);
    options.recursive(true).create(path)?;
    require_dir(path)
}

pub(super) fn unchanged(path: &Path, handle: &File) -> io::Result<Metadata> {
    let actual = handle.metadata()?;
    let entry = metadata(path)?.ok_or(ErrorKind::NotFound)?;
    if !(entry.is_file() && actual.is_file()) {
        return Err(io::Error::new(ErrorKind::InvalidInput, "expected regular recovery file"));
    }
    #[cfg(unix)]
    if (actual.dev(), actual.ino()) != (entry.dev(), entry.ino()) {
        return Err(io::Error::other("recovery file changed while opening"));
    }
    Ok(actual)
}
fn open(path: &Path, opts: &mut OpenOptions) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        require_dir(parent)?;
    }
    if metadata(path)?.is_some_and(|meta| !meta.is_file()) {
        return Err(io::Error::new(ErrorKind::InvalidInput, "invalid recovery file type"));
    }
    #[cfg(unix)]
    opts.mode(0o600).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    #[cfg(windows)]
    opts.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    let handle = opts.read(true).open(path)?;
    unchanged(path, &handle)?;
    Ok(handle)
}
pub(super) fn private_file(path: &Path, exclusive: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).create_new(exclusive);
    open(path, &mut opts)
}

pub(super) fn lock(path: &Path, attempts: u32) -> io::Result<File> {
    let owner = private_file(path, false)?;
    for n in 0..=attempts {
        match owner.try_lock() {
            Ok(()) => {
                unchanged(path, &owner)?;
                return Ok(owner);
            }
            Err(fs::TryLockError::Error(err)) => return Err(err),
            Err(fs::TryLockError::WouldBlock) if n != attempts => std::thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
    Err(ErrorKind::WouldBlock.into())
}
pub(super) fn external(path: &Path, exclusive: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    #[cfg(windows)]
    opts.share_mode(1);
    #[cfg(not(windows))]
    let input = open(path, &mut opts)?;
    #[cfg(windows)]
    let input = open(path, &mut opts).map_err(|err| {
        if exclusive && matches!(err.raw_os_error(), Some(32 | 33)) {
            return io::Error::from(ErrorKind::WouldBlock);
        }
        err
    })?;
    #[cfg(not(windows))]
    if exclusive {
        input.try_lock().map_err(|err| match err {
            fs::TryLockError::Error(e) => e,
            fs::TryLockError::WouldBlock => ErrorKind::WouldBlock.into(),
        })?;
    }
    Ok(input)
}

pub(super) fn bounded(path: &Path, limit: u64) -> Result<File, String> {
    let handle = open(path, &mut OpenOptions::new()).map_err(describe)?;
    if handle.metadata().map_err(describe)?.len() > limit {
        return Err(format!("recovery file exceeds {} MiB", limit >> 20));
    }
    Ok(handle)
}
pub(super) fn read_bounded_bytes(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    let input = bounded(path, cap)?;
    let mut bytes = Vec::new();
    let initial = input.metadata().map_err(describe)?.len().min(1024 * 1024);
    bytes.try_reserve(initial as usize).map_err(describe)?;
    input.take(cap.saturating_add(1)).read_to_end(&mut bytes).map_err(describe)?;
    if bytes.len() as u64 > cap {
        return Err("recovery file grew beyond its size limit".into());
    }
    Ok(bytes)
}
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    require_dir(dir)?;
    #[cfg(unix)]
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY).open(dir)?.sync_all()?;
    Ok(())
}
pub(super) fn remove_record_dir(dir: &Path, mut try_remove: impl FnMut(&Path) -> io::Result<()>) -> io::Result<()> {
    for remaining in (0..=REMOVE_RETRIES).rev() {
        match try_remove(dir) {
            Err(error) if remaining != 0 && error.kind() == ErrorKind::DirectoryNotEmpty => std::thread::sleep(Duration::from_millis(10)),
            other => return other,
        }
    }
    Err(ErrorKind::DirectoryNotEmpty.into())
}

pub(super) fn unlink(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn temporary(label: &str, name: &std::ffi::OsStr) -> bool {
    name.to_str().and_then(|raw| raw.strip_suffix(".tmp")).and_then(|base| base.strip_prefix(label)).is_some_and(id_ok)
}

/// Remove only a temporary file this process actually created. In particular,
/// a failed exclusive create must never unlink somebody else's file.
pub(super) struct Pending(Publication);

enum Publication {
    Staged(PathBuf),
    Published,
}

impl Pending {
    pub(super) fn start(dir: &Path, prefix: &str) -> io::Result<(Self, File)> {
        let key = new_id().map_err(io::Error::other)?;
        let path = dir.join(format!("{prefix}-{key}.tmp"));
        let file = private_file(&path, true)?;
        Ok((Self(Publication::Staged(path)), file))
    }
    pub(super) fn path(&self) -> io::Result<&Path> {
        match &self.0 {
            Publication::Staged(path) => Ok(path.as_path()),
            Publication::Published => Err(io::Error::other("recovery record already committed")),
        }
    }
    pub(super) fn commit(mut self, dir: &Path, destination: &Path) -> io::Result<()> {
        fs::rename(self.path()?, destination)?;
        self.0 = Publication::Published;
        sync_dir(dir)
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        if let Publication::Staged(path) = &self.0
            && let Err(error) = unlink(path)
        {
            log::warn!("recovery temporary file cleanup failed: {error}")
        }
    }
}
