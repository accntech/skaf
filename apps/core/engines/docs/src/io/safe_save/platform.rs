//! Platform-specific permission, durability and rename rules.
use super::*;

pub(super) fn not_supported(err: &Error) -> bool {
    if err.kind() == ErrorKind::Unsupported {
        return true;
    }
    match err.raw_os_error() {
        Some(25 | 95) => cfg!(any(target_os = "linux", target_os = "android")),
        Some(45) => cfg!(any(target_vendor = "apple", target_os = "openbsd", target_os = "netbsd", target_os = "freebsd", target_os = "dragonfly")),
        Some(102) => cfg!(target_vendor = "apple"),
        Some(91) => cfg!(target_os = "openbsd"),
        Some(86) => cfg!(target_os = "netbsd"),
        _ => false,
    }
}
pub(super) fn keep_permissions_on(windows: bool, result: io::Result<()>) -> io::Result<()> {
    result.or_else(|err| {
        let acl_only = windows && err.kind() == ErrorKind::PermissionDenied;
        if acl_only || not_supported(&err) { Ok(()) } else { Err(err) }
    })
}
pub(super) fn keep_permissions(result: io::Result<()>) -> io::Result<()> {
    keep_permissions_on(cfg!(windows), result)
}
#[cfg(any(test, windows))]
pub(super) fn filter_kept_windows_attributes(flags: u32) -> u32 {
    flags & 0b110
}
pub(super) fn kept_windows_attributes(state: Option<&Metadata>) -> u32 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        filter_kept_windows_attributes(state.map(MetadataExt::file_attributes).unwrap_or_default())
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        0
    }
}

pub(super) fn check_writable_destination(windows: bool, mode: Option<&Permissions>, validate: &mut impl FnMut() -> io::Result<()>) -> io::Result<()> {
    if !windows || mode.is_none_or(|perm| !perm.readonly()) {
        return Ok(());
    }
    validate()?;
    Err(Error::new(ErrorKind::PermissionDenied, "Destination is read-only"))
}
pub(super) fn or_plain_fsync(attempt: io::Result<()>, retry: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    attempt.or_else(|err| if cfg!(target_vendor = "apple") && matches!(err.raw_os_error(), Some(22 | 25 | 45)) { retry() } else { Err(err) })
}
pub(super) fn sync_file(stream: &File) -> io::Result<()> {
    or_plain_fsync(stream.sync_all(), || {
        #[cfg(target_vendor = "apple")]
        rustix::fs::fsync(stream)?;
        Ok(())
    })
}
pub(super) fn is_windows_sharing_violation(windows: bool, err: &Error) -> bool {
    matches!((windows, err.raw_os_error()), (true, Some(32..=33)))
}
pub(super) fn is_transient_rename_error(windows: bool, err: &Error) -> bool {
    (windows && err.kind() == ErrorKind::PermissionDenied) || is_windows_sharing_violation(windows, err)
}
pub(super) fn should_fallback_replace(err: &Error) -> bool {
    err.kind() == ErrorKind::AlreadyExists || err.kind() == ErrorKind::PermissionDenied || is_windows_sharing_violation(cfg!(windows), err)
}
pub(super) fn eligible_existing_regular_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.file_type().is_file() && (!cfg!(windows) || !m.permissions().readonly()))
}
pub(super) fn pick_temp_path<T>(dest: &Path, kind: &str, reason: &str, mut reserve: impl FnMut(PathBuf) -> io::Result<Option<T>>) -> io::Result<T> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let prefix = format!(".skaf-docs-save-{kind}{}-", std::process::id());
    for _ in 0..128 {
        let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let name = dest.with_file_name(format!("{prefix}{seq}.tmp"));
        if let Some(resource) = reserve(name)? {
            return Ok(resource);
        }
    }
    Err(Error::new(ErrorKind::AlreadyExists, reason.to_owned()))
}

pub(super) fn create_private_dir_mode(path: &Path) -> io::Result<()> {
    let mut create = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    create.recursive(false).create(path)
}
pub(super) fn open_private_file_rw(path: &Path, exclusive: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let handle = options.create_new(exclusive).create(!exclusive).truncate(false).write(true).read(true).open(path)?;
    if handle.metadata()?.is_file() { Ok(handle) } else { Err(ErrorKind::InvalidInput.into()) }
}

pub(super) trait SaveOps {
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    fn remove_dir(&self, path: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn restore_no_replace(&self, source: &Path, dest: &Path) -> io::Result<()>;
    fn hard_link(&self, source: &Path, dest: &Path) -> io::Result<()>;
    fn rename(&self, source: &Path, dest: &Path) -> io::Result<()>;

    fn os_noreplace_rename(&self, source: &Path, dest: &Path) -> Option<io::Result<()>> {
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        {
            try_os_noreplace_rename(source, dest)
        }
        #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
        {
            let _ = (source, dest);
            None
        }
    }
    fn is_network_volume(&self, entry: &Path) -> bool {
        is_network_volume_real(entry)
    }
    fn is_retryable_rename_error(&self, failure: &Error) -> bool {
        is_transient_rename_error(cfg!(windows), failure)
    }
    fn rename_retry_delays_ms(&self) -> &'static [u64] {
        match cfg!(windows) {
            true => &[15, 30, 60],
            false => &[],
        }
    }
    fn verify_after_close(&self) -> bool {
        true
    }
    fn write_new(&mut self, input: &Path, output: &mut File) -> Result<(), WriteNewError> {
        default_write_new(input, output)
    }
    fn write_new_bytes(&mut self, input: &[u8], output: &mut File) -> Result<(), WriteNewError> {
        default_write_new_bytes(input, output)
    }
}
pub(super) struct RealOps;
impl SaveOps for RealOps {
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        create_private_dir_mode(path)
    }
    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        let mut attempts = if cfg!(windows) { 10 } else { 0 };
        loop {
            let outcome = retry_on_windows_sharing(|| fs::remove_dir(path));
            if attempts == 0 || !outcome.as_ref().is_err_and(|err| err.kind() == ErrorKind::DirectoryNotEmpty) {
                return outcome;
            }
            attempts -= 1;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        if cfg!(windows) {
            return retry_on_windows_sharing(|| fs::remove_file(path));
        }
        fs::remove_file(path)
    }
    fn rename(&self, source: &Path, dest: &Path) -> io::Result<()> {
        fs::rename(source, dest)
    }
    fn restore_no_replace(&self, source: &Path, dest: &Path) -> io::Result<()> {
        no_replace_move_with(source, dest, self)
    }
    fn hard_link(&self, source: &Path, dest: &Path) -> io::Result<()> {
        fs::hard_link(source, dest)
    }
}

/// Exclusive creation is the same for new documents and replacements.
/// Existing documents keep staging contents private until mode restoration.
pub(super) fn staging_options(private: bool, attributes: u32) -> OpenOptions {
    let mut create = File::options();
    create.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        create.mode(if private { 0o600 } else { 0o666 }).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if attributes != 0 {
            create.attributes(attributes);
        }
    }
    let _ = (private, attributes);
    create
}
