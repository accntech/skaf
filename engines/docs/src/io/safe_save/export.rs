//! Atomic-only publication for automation jobs. A failed rename must never
//! trigger a non-atomic copy over the customer's current export.
use super::*;

pub(in crate::io) fn install(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let old = match path.symlink_metadata() {
        Ok(m) if m.is_file() => Some(m),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
        Ok(_) => return Err(Error::new(ErrorKind::InvalidInput, "Export target is not a regular file")),
    };
    let perms = old.as_ref().map(Metadata::permissions);
    check_writable_destination(cfg!(windows), perms.as_ref(), &mut || Ok(()))?;
    let flags = kept_windows_attributes(old.as_ref());
    let mut stage = Temporary::create_with_attributes(path, old.is_some(), flags)?;
    let result = stage.file().and_then(|file| {
        file.write_all(bytes)?;
        if let Some(previous) = &old {
            retain(path, previous, file)?;
            let original = previous.permissions();
            if file.metadata()?.permissions() != original {
                file.set_permissions(original)?;
            }
        }
        sync_file(file)
    });
    if let Err(e) = result {
        return Err(stage.discard_reporting(e, &RealOps));
    }
    let policy = SavePolicy { conditional: false, recovery_root: None, fallback: FallbackPolicy::AtomicOnly };
    stage.commit_with_ops(path, policy, &mut |_| Ok(()), &mut RealOps)?;
    #[cfg(unix)]
    {
        let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let synced = match File::open(parent) {
            Ok(dir) => rust_sync(&dir),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = synced
            && !not_supported(&e)
            && e.kind() != ErrorKind::InvalidInput
        {
            return Err(Error::new(e.kind(), format!("Export saved, but the directory could not be synchronized ({e})")));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn rust_sync(directory: &File) -> io::Result<()> {
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        rustix::fs::fsync(directory)?;
        Ok(())
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    {
        directory.sync_all()
    }
}

fn retain(_path: &Path, _old: &Metadata, _file: &File) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let source = File::options().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW).open(_path)?;
        let snapshot = source.metadata()?;
        if (snapshot.dev(), snapshot.ino()) != (_old.dev(), _old.ino()) {
            return Err(Error::other("The export destination changed during the save"));
        }
        copy_metadata(&source, _file)?;
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Ok(created) = _old.created() {
        #[cfg(target_os = "macos")]
        use std::os::macos::fs::FileTimesExt;
        #[cfg(windows)]
        use std::os::windows::fs::FileTimesExt;
        if let Err(e) = _file.set_times(fs::FileTimes::new().set_created(created))
            && !not_supported(&e)
            && e.kind() != ErrorKind::InvalidInput
        {
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn copy_metadata(source: &File, output: &File) -> io::Result<()> {
    use rustix::fs::{XattrFlags, fgetxattr, fgetxattr_query, flistxattr, flistxattr_query, fsetxattr};
    let limit = || Error::new(ErrorKind::InvalidData, "The file attributes exceed the export limit");
    let size = match flistxattr_query(source) {
        Ok(0) => return Ok(()),
        Ok(n) if n <= 65_536 => n,
        Ok(_) => return Err(limit()),
        Err(e) if not_supported(&e.into()) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut names = vec![0u8; size];
    let used = flistxattr(source, names.as_mut_slice())?;
    let mut remaining = 64 * 1024 * 1024usize;
    let mut buffer = Vec::new();
    for (i, name) in names[..used].split(|&b| b == 0).filter(|n| !n.is_empty()).enumerate() {
        if i >= 1024 {
            return Err(limit());
        }
        let length = fgetxattr_query(source, name)?;
        if length > 16 * 1024 * 1024 {
            return Err(limit());
        }
        remaining = remaining.checked_sub(length).ok_or_else(limit)?;
        buffer.resize(length.max(1), 0);
        if fgetxattr(source, name, buffer.as_mut_slice())? != length {
            return Err(Error::other("The file attributes changed during the save"));
        }
        fsetxattr(output, name, &buffer[..length], XattrFlags::empty())?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn copy_metadata(source: &File, output: &File) -> io::Result<()> {
    use rustix::{
        fs::{XattrFlags, fgetxattr, fremovexattr, fsetxattr},
        io::Errno,
    };
    const ACL: &str = "system.posix_acl_access";
    let mut bytes = vec![0u8; 65536];
    match fgetxattr(source, ACL, bytes.as_mut_slice()) {
        Ok(length) => fsetxattr(output, ACL, &bytes[..length], XattrFlags::empty())?,
        Err(Errno::NODATA | Errno::NOTSUP) => match fremovexattr(output, ACL) {
            Ok(()) | Err(Errno::NODATA | Errno::NOTSUP) => {}
            Err(e) => return Err(e.into()),
        },
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[test]
    fn export_retains_finder_metadata() -> io::Result<()> {
        use rustix::fs::{XattrFlags, fgetxattr, fsetxattr};
        let root = tempfile::tempdir()?;
        let path = root.path().join("proof.pdf");
        let key = "com.skaf.export-test";
        install(&path, b"draft")?;
        fsetxattr(File::open(&path)?, key, b"checked", XattrFlags::empty())?;
        install(&path, b"final")?;
        let mut stored = [0; 16];
        let n = fgetxattr(File::open(&path)?, key, stored.as_mut_slice())?;
        assert_eq!(&stored[..n], b"checked");
        assert_eq!(fs::read(&path)?, b"final");
        Ok(())
    }
}
