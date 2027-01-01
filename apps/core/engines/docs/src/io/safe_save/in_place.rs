//! Private recovery copies for saves that must keep the destination file in place.

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn persistent_recovery_root() -> Option<PathBuf> {
    persistent_recovery_root_with(|name| std::env::var_os(name))
}

pub(super) fn persistent_recovery_root_with(mut env: impl FnMut(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let mut absolute = |name| env(name).map(PathBuf::from).filter(|path| path.is_absolute());
    if let Some(profile) = absolute("SKAF_DOCS_PROFILE_DIR") {
        return Some(profile.join("recovery"));
    }
    let profile = if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support/Skaf Docs")
    } else if cfg!(windows) {
        absolute("APPDATA")
            .or_else(|| absolute("LOCALAPPDATA"))
            .or_else(|| absolute("USERPROFILE").map(|path| path.join("AppData/Local")))?
            .join("Skaf Docs")
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|path| path.join(".config")))?.join("skaf-docs")
    };
    Some(profile.join("recovery"))
}

/// Uses the requested mode at creation time so a newly created recovery root has no public interval.
fn backup_base(override_root: Option<&Path>) -> io::Result<PathBuf> {
    let default_root;
    let root = if let Some(root) = override_root {
        root
    } else {
        default_root = persistent_recovery_root()
            .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "No persistent backup directory is available for this user"))?;
        &default_root
    };
    if matches!(fs::symlink_metadata(root), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(root)?;
    }
    check_folder(root, "recovery backup folder")?;
    let base = in_place_dir(root);
    match create_private_dir_mode(&base) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = check_folder(&base, "in-place backup folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Unsafe permissions on the parent of the recovery directory"));
        }
    }
    #[cfg(not(unix))]
    drop(metadata);
    Ok(base)
}

fn check_folder(path: &Path, label: &str) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        Ok(metadata)
    } else {
        let problem = if metadata.file_type().is_symlink() { "is a symlink" } else { "is not a directory" };
        Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{label} {problem}")))
    }
}

fn new_record_directory(base: &Path) -> io::Result<(String, PathBuf)> {
    for _ in 0..128 {
        let id = new_record_id().map_err(io::Error::other)?;
        let dir = base.join(&id);
        match create_private_dir_mode(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "Cannot create a private directory for backups"))
}

struct RecoveryRecord {
    dir: PathBuf,
    owner_lock: Option<File>,
}

impl RecoveryRecord {
    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn lock(dir: &Path, base: &Path) -> io::Result<File> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let record = check_folder(dir, "private backup folder")?;
            let parent = check_folder(base, "recovery backup parent folder")?;
            if record.mode() & 0o077 != 0 || parent.mode() & 0o077 != 0 || record.uid() != parent.uid() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Unsafe permissions on the private backup directory"));
            }
        }
        #[cfg(not(unix))]
        let _ = base;
        let lock = open_private_file_rw(&dir.join("owner.lock"), true)?;
        lock.try_lock().map_err(|error| io::Error::other(format!("cannot lock in-place backup: {error}")))?;
        Ok(lock)
    }

    /// The recovery scanner takes the registration lock before examining new directories.
    /// Publish each directory under its owner lock, then allow registrations to proceed concurrently.
    fn publish(base: &Path, destination: &Path, prepare: impl FnOnce(&Self, &mut InPlaceBackupManifest) -> io::Result<()>) -> io::Result<Self> {
        let registration = lock_in_place_registration(base)?;
        let (id, dir) = new_record_directory(base)?;
        let owner_lock = match Self::lock(&dir, base) {
            Ok(owner) => owner,
            Err(error) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(error);
            }
        };
        drop(registration);

        let mut manifest = InPlaceBackupManifest {
            version: 1,
            id,
            destination: canonical_or_original(destination),
            name: destination.file_name().unwrap_or(destination.as_os_str()).to_string_lossy().into_owned(),
            saved_at: crate::cmd::now_iso(),
            external_backup: None,
            expires_at_unix_secs: None,
            routine_retention: false,
            backup_fingerprint: None,
        };
        let record = Self { dir, owner_lock: Some(owner_lock) };
        if let Err(error) = prepare(&record, &mut manifest).and_then(|()| write_in_place_manifest(&record.dir, &manifest)) {
            let dir = record.dir;
            drop(record.owner_lock);
            let _ = fs::remove_dir_all(dir);
            return Err(error);
        }
        let _ = sync_dir(base);
        RECOVERY_GENERATION.publish();
        Ok(record)
    }
}

fn canonical_or_original(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub(super) struct PrivateBackup(RecoveryRecord);

fn backup_limit_error() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("The file exceeds the in-place backup limit of {} MiB", MAX_IN_PLACE_BACKUP_BYTES >> 20))
}

impl PrivateBackup {
    pub(super) fn create_from(source: &mut File, destination: &Path, root: Option<&Path>) -> io::Result<Self> {
        if source.metadata()?.len() > MAX_IN_PLACE_BACKUP_BYTES {
            return Err(backup_limit_error());
        }
        let base = backup_base(root)?;
        RecoveryRecord::publish(&base, destination, |record, _| {
            let mut backup = open_private_file_rw(&record.file("backup.bin"), true)?;
            source.rewind()?;
            let copied = io::copy(&mut source.take(MAX_IN_PLACE_BACKUP_BYTES + 1), &mut backup)?;
            if copied > MAX_IN_PLACE_BACKUP_BYTES {
                return Err(backup_limit_error());
            }
            backup.flush()?;
            sync_file(&backup)
        })
        .map(Self)
    }

    pub(super) fn persist_staged_bytes(&self, bytes: &[u8]) -> io::Result<PathBuf> {
        let location = self.0.file("staged.bin");
        let mut staged = open_private_file_rw(&location, true)?;
        staged.write_all(bytes)?;
        staged.flush()?;
        sync_file(&staged)?;
        let _ = sync_dir(&self.0.dir);
        Ok(location)
    }

    pub(super) fn preserve_for_recovery(self) -> PathBuf {
        self.0.file("backup.bin")
    }

    pub(super) fn cleanup(mut self, ops: &impl SaveOps) -> io::Result<()> {
        fn forget_file(ops: &impl SaveOps, path: &Path) -> io::Result<()> {
            match fs::symlink_metadata(path).and_then(|_| ops.remove_file(path)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        }

        // Hide completed records from the scanner before deleting their contents.
        let manifest = self.0.file("manifest.json");
        let mut error = None;
        if let Err(remove_error) = forget_file(ops, &manifest) {
            let id = self.0.dir.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            if fs::rename(manifest, self.0.file(&format!("manifest-{id}.tmp"))).is_err() {
                return Err(remove_error);
            }
            error = Some(remove_error);
        }

        for name in ["backup.bin", "staged.bin", "owner.lock"] {
            if name == "owner.lock" {
                drop(self.0.owner_lock.take());
            }
            if let Err(remove_error) = forget_file(ops, &self.0.file(name)) {
                error.get_or_insert(remove_error);
            }
        }
        let folder = ops.remove_dir(&self.0.dir);
        error.map_or(folder, Err)
    }
}

pub(super) fn retain_move_aside_backup(
    recovery_root: Option<&Path>,
    destination: &Path,
    holder: &BackupHolder,
    verified: Option<FileFingerprint>,
    ops: &impl SaveOps,
) {
    let fingerprint = verified.map(|version| version.encode());
    if let Some(value) = &fingerprint
        && let Ok(mut marker) = OpenOptions::new().create_new(true).write(true).open(holder.dir.join("committed"))
    {
        let _ = marker.write_all(value.as_bytes());
    }

    if let Some(root) = recovery_root {
        let registered = backup_base(Some(root)).and_then(|base| {
            RecoveryRecord::publish(&base, destination, |_, manifest| {
                manifest.external_backup = Some(canonical_or_original(holder.path()));
                let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                manifest.expires_at_unix_secs = Some(now.as_secs().saturating_add(RETAINED_BACKUP_MAX_AGE.as_secs()));
                manifest.routine_retention = fingerprint.is_some();
                manifest.backup_fingerprint = fingerprint;
                Ok(())
            })
        });
        if let Err(error) = registered {
            log::warn!(
                "saved to {}, and retained backup at {}, but registering it with recovery failed ({error})",
                destination.display(),
                holder.path().display()
            );
        }
    }
    prune_retained_backup_dirs(destination, Some(&holder.dir), ops);
}

pub(super) enum WriteNewError {
    BeforeWrite(io::Error),
    Io(io::Error),
    ConcurrentChange(io::Error),
}

impl WriteNewError {
    pub(super) fn into_io(self) -> io::Error {
        match self {
            Self::BeforeWrite(cause) | Self::Io(cause) | Self::ConcurrentChange(cause) => cause,
        }
    }

    fn mismatch() -> Self {
        Self::ConcurrentChange(io::Error::other("The file was modified concurrently. Save a copy before retrying"))
    }
}

fn copy_and_sync(source: &mut File, output: &mut File) -> io::Result<()> {
    let length = io::copy(source, output)?;
    output.set_len(length)?;
    sync_file(output)
}

const VERIFY_BYTES: usize = 16 * 1024;

pub(super) fn streams_equal(left: &mut File, right: &mut File) -> Result<(), WriteNewError> {
    left.rewind().map_err(WriteNewError::Io)?;
    right.rewind().map_err(WriteNewError::Io)?;
    let mut expected = [0; VERIFY_BYTES];
    let mut actual = [0; VERIFY_BYTES];
    loop {
        let a = read_full_or_eof(left, &mut expected).map_err(WriteNewError::Io)?;
        let b = read_full_or_eof(right, &mut actual).map_err(WriteNewError::Io)?;
        if a != b || expected[..a] != actual[..b] {
            return Err(WriteNewError::mismatch());
        }
        if a < VERIFY_BYTES {
            return Ok(());
        }
    }
}

pub(super) fn file_equals_bytes(file: &mut File, bytes: &[u8]) -> Result<(), WriteNewError> {
    file.rewind().map_err(WriteNewError::Io)?;
    let mut actual = [0; VERIFY_BYTES];
    for expected in bytes.chunks(VERIFY_BYTES) {
        let read = read_full_or_eof(file, &mut actual[..expected.len()]).map_err(WriteNewError::Io)?;
        if &actual[..read] != expected {
            return Err(WriteNewError::mismatch());
        }
    }
    if read_full_or_eof(file, &mut actual[..1]).map_err(WriteNewError::Io)? != 0 {
        return Err(WriteNewError::mismatch());
    }
    Ok(())
}

pub(super) fn default_write_new(source: &Path, output: &mut File) -> Result<(), WriteNewError> {
    let mut input = read_staging(source).map_err(WriteNewError::BeforeWrite)?;
    copy_and_sync(&mut input, output).map_err(WriteNewError::Io)?;
    streams_equal(&mut input, output).map_err(|err| WriteNewError::ConcurrentChange(err.into_io()))
}

pub(super) fn default_write_new_bytes(bytes: &[u8], output: &mut File) -> Result<(), WriteNewError> {
    let write = (|| {
        output.write_all(bytes)?;
        output.set_len(bytes.len() as u64)?;
        sync_file(output)
    })();
    write.map_err(WriteNewError::Io)?;
    file_equals_bytes(output, bytes).map_err(|err| WriteNewError::ConcurrentChange(err.into_io()))
}

#[cfg(unix)]
pub(super) fn try_lock_bounded(file: &File, delays_ms: &[u64]) -> io::Result<()> {
    for delay in delays_ms.iter().copied().map(Some).chain(std::iter::once(None)) {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::Error(error)) => return Err(error),
            Err(fs::TryLockError::WouldBlock) => {
                let Some(wait) = delay else { break };
                if wait != 0 {
                    std::thread::sleep(std::time::Duration::from_millis(wait));
                }
            }
        }
    }
    Err(io::ErrorKind::WouldBlock.into())
}

fn writable_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let info = fs::symlink_metadata(path)?;
    if !is_regular_entry(&info) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Saving requires a writable regular file"));
    }
    if info.permissions().readonly() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "file is read-only"));
    }
    Ok(info)
}

#[cfg(unix)]
fn verify_path(metadata: &fs::Metadata, path: &Path, error: &'static str) -> io::Result<()> {
    if RegularId::read(metadata)?.names(path)? { Ok(()) } else { Err(io::Error::other(error)) }
}

pub(super) fn open_protected_destination_handle(path: &Path) -> io::Result<(File, fs::Metadata)> {
    if !eligible_existing_regular_file(path) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Saving requires a writable regular file"));
    }
    writable_metadata(path)?;

    #[cfg(unix)]
    let mut open = unix_entry_options();
    #[cfg(windows)]
    let mut open = windows_entry_options(winsafe::co::FILE_SHARE::READ);
    #[cfg(not(any(unix, windows)))]
    let mut open = File::options();
    let file = open.read(true).write(true).open(path)?;
    #[cfg(unix)]
    try_lock_bounded(&file, &[15, 30, 60, 120])?;
    let metadata = file.metadata()?;
    if !is_regular_entry(&metadata) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "The target must be a regular file"));
    }
    #[cfg(unix)]
    verify_path(&metadata, path, "The file changed before Skaf could lock it")?;
    #[cfg(windows)]
    writable_metadata(path)?;
    if metadata.permissions().readonly() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "file is read-only"));
    }
    Ok((file, metadata))
}

pub(super) fn open_protected_destination(
    path: &Path,
    check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
) -> io::Result<(File, fs::Metadata)> {
    let locked = open_protected_destination_handle(path)?;
    check(Some(&locked.1))?;
    Ok(locked)
}

pub(super) fn restore_destination_from_backup(
    destination: &mut File,
    backup: &PrivateBackup,
    path: &Path,
    modified: Option<SystemTime>,
) -> io::Result<()> {
    #[cfg(unix)]
    verify_path(&destination.metadata()?, path, "The target file changed while restoring the backup")?;
    let mut previous = File::open(backup.0.file("backup.bin"))?;
    destination.rewind()?;
    copy_and_sync(&mut previous, destination)?;
    if let Some(timestamp) = modified
        && let Err(error) = destination.set_modified(timestamp)
    {
        log::warn!("restored {}, but preserving its modification time failed ({error})", path.display());
    }
    #[cfg(unix)]
    verify_path(&destination.metadata()?, path, "The target file changed while restoring the backup")?;
    streams_equal(&mut previous, destination).map_err(WriteNewError::into_io)
}

pub(super) fn capture_protected_stamp(
    destination: File,
    path: &Path,
    verify: bool,
    verify_content: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<fs::Metadata> {
    #[cfg(unix)]
    {
        let mut destination = destination;
        let stamp = destination.metadata()?;
        if verify {
            verify_content(&mut destination)?;
        }
        verify_path(&stamp, path, "File replaced during in-place save. Skaf stopped writing")?;
        Ok(stamp)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_READ: u32 = 1;
        const SHARE_WRITE: u32 = 2;

        // Keep deletion prohibited while closing the write handle so the final timestamp can settle.
        let mut pinned = OpenOptions::new().read(true).share_mode(SHARE_READ | SHARE_WRITE).open(path)?;
        drop(destination);
        let _reader_excluding_writes = OpenOptions::new().read(true).share_mode(SHARE_READ).open(path)?;
        if verify {
            verify_content(&mut pinned)?;
        }
        pinned.metadata()
    }
}

pub(super) enum InPlaceBytesError {
    OpenFailed,
    Other(io::Error),
}

enum SaveInterruption<'a> {
    RestoreFailed(io::Error),
    ContentChanged(&'a Path),
    StampFailed,
}

impl SaveInterruption<'_> {
    fn retain(self, original: io::Error, backup: PrivateBackup, replacement: Replacement<'_>) -> io::Error {
        let staged = replacement.persist(&backup);
        let previous = backup.preserve_for_recovery();
        let kind = original.kind();
        match self {
            Self::RestoreFailed(restore) => match staged {
                Ok(new) => both_copies_left_error(original, restore, &previous, &new),
                Err(stage) => io::Error::new(
                    kind,
                    format!(
                        "{original}; restoring the previous file from {} also failed ({restore}); saving the new copy also failed ({stage})",
                        previous.display()
                    ),
                ),
            },
            other => {
                let destination = match other {
                    Self::ContentChanged(path) => format!("{} was left as written, ", path.display()),
                    _ => String::new(),
                };
                let replacement = match staged {
                    Ok(new) => format!("and the new copy is at {}", new.display()),
                    Err(stage) => format!("and saving the new copy failed ({stage})"),
                };
                io::Error::new(kind, format!("{original}; {destination}the previous copy was kept at {} {replacement}", previous.display()))
            }
        }
    }
}

pub(super) fn overwrite_in_place_from_bytes(
    destination: &Path,
    bytes: &[u8],
    save: SavePolicy<'_>,
    expected: &UndeletableInPlaceRecord,
    check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
    ops: &mut impl SaveOps,
) -> Result<fs::Metadata, InPlaceBytesError> {
    use InPlaceBytesError::{OpenFailed, Other};
    if save.conditional && cfg!(not(windows)) {
        return Err(OpenFailed);
    }
    let (mut file, before) = open_protected_destination_handle(destination)
        .map_err(|error| if is_windows_sharing_violation(cfg!(windows), &error) { Other(error) } else { OpenFailed })?;
    if !opened_destination_matches_record(&file, destination, &before, expected) {
        return Err(OpenFailed);
    }
    check(Some(&before)).map_err(Other)?;
    let original = PrivateBackup::create_from(&mut file, destination, save.recovery_root).map_err(Other)?;

    publish_locked(destination, file, before, original, Replacement::Buffer(bytes), ops).map_err(Other)
}

// Both the original staging route and subsequent saves to a share with
// undeletable temporary files run the same rollback and verification rules.
enum Replacement<'a> {
    Buffer(&'a [u8]),
    Staged(&'a mut Temporary),
}
impl Replacement<'_> {
    fn persist(self, backup: &PrivateBackup) -> io::Result<PathBuf> {
        match self {
            Self::Buffer(bytes) => backup.persist_staged_bytes(bytes),
            Self::Staged(temp) => {
                temp.preserve_for_recovery();
                Ok(temp.path.clone())
            }
        }
    }
    fn install(&self, file: &mut File, ops: &mut impl SaveOps) -> Result<(), WriteNewError> {
        file.rewind().map_err(WriteNewError::BeforeWrite)?;
        match self {
            Self::Buffer(bytes) => ops.write_new_bytes(bytes, file),
            Self::Staged(temp) => {
                temp.verify_owned().map_err(WriteNewError::BeforeWrite)?;
                ops.write_new(&temp.path, file)
            }
        }
    }
    fn verify(&self, current: &mut File) -> io::Result<()> {
        match self {
            Self::Buffer(bytes) => file_equals_bytes(current, bytes),
            Self::Staged(temp) => streams_equal(&mut read_staging(&temp.path)?, current),
        }
        .map_err(WriteNewError::into_io)
    }
}

fn read_staging(path: &Path) -> io::Result<File> {
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let handle = opts.open(path)?;
    if !handle.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(handle)
}

fn publish_locked(
    path: &Path,
    mut stream: File,
    prior: Metadata,
    backup: PrivateBackup,
    source: Replacement<'_>,
    ops: &mut impl SaveOps,
) -> io::Result<Metadata> {
    match source.install(&mut stream, ops) {
        Err(WriteNewError::BeforeWrite(cause)) => {
            // Nothing from this transaction reached the destination. Rolling back
            // could overwrite an edit from a writer outside the advisory lock.
            drop(stream);
            Err(retire_after_failure(backup, cause, ops))
        }
        Err(WriteNewError::ConcurrentChange(cause)) => {
            drop(stream);
            Err(SaveInterruption::ContentChanged(path).retain(cause, backup, source))
        }
        Err(WriteNewError::Io(cause)) => {
            let result = restore_destination_from_backup(&mut stream, &backup, path, prior.modified().ok());
            drop(stream);
            if let Err(second) = result {
                return Err(SaveInterruption::RestoreFailed(second).retain(cause, backup, source));
            }
            Err(retire_after_failure(backup, cause, ops))
        }
        Ok(()) => {
            let result = capture_protected_stamp(stream, path, ops.verify_after_close(), |handle| source.verify(handle));
            match result {
                Err(error) => Err(SaveInterruption::StampFailed.retain(error, backup, source)),
                Ok(info) => {
                    if let Err(error) = backup.cleanup(ops) {
                        log::warn!("Saved {} but could not retire the recovery file ({error})", path.display());
                    }
                    Ok(info)
                }
            }
        }
    }
}

fn retire_after_failure(backup: PrivateBackup, cause: io::Error, ops: &impl SaveOps) -> io::Error {
    match backup.cleanup(ops) {
        Ok(()) => cause,
        Err(error) => attach_cleanup_error(cause, &format!("Removing the recovery file failed ({error})")),
    }
}

impl Temporary {
    pub(super) fn overwrite_in_place_with(
        mut self,
        path: &Path,
        denial: Error,
        policy: SavePolicy<'_>,
        remnant: Option<PathBuf>,
        validate: &mut impl FnMut(Option<&Metadata>) -> io::Result<()>,
        ops: &mut impl SaveOps,
    ) -> io::Result<Metadata> {
        if !cfg!(windows) && policy.conditional {
            let reason = attach_cleanup_error(denial, "Conditional save cannot exclude concurrent writers on this share");
            return Err(self.discard_reporting(reason, ops));
        }
        let attempt = (|| {
            let (mut stream, prior) = open_protected_destination(path, validate)?;
            let backup = PrivateBackup::create_from(&mut stream, path, policy.recovery_root)
                .map_err(|why| attach_cleanup_error(denial, &format!("Cannot prepare a recovery copy ({why})")))?;
            publish_locked(path, stream, prior, backup, Replacement::Staged(&mut self), ops)
        })();
        match attempt {
            Err(cause) => Err(self.discard_reporting(cause, ops)),
            Ok(info) => {
                if let Err(error) = self.cleanup_temp(ops) {
                    if error.kind() == ErrorKind::PermissionDenied {
                        record_undeletable_in_place_dest_with_dir(path, &self.path, remnant);
                    }
                    log::warn!("Saved {} but could not remove {} ({error})", path.display(), self.path.display());
                }
                Ok(info)
            }
        }
    }
}
