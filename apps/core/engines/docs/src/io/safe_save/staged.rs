//! Installation and rollback for a completely written sibling file.
use super::*;

const SHARING_RETRIES_MS: &[u64] = &[15, 30, 60];

fn delay(ms: u64) {
    if ms != 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

fn retry(waits: &[u64], mut operation: impl FnMut() -> io::Result<()>, transient: impl Fn(&io::Error) -> bool) -> io::Result<()> {
    for wait in waits {
        match operation() {
            Err(error) if transient(&error) => delay(*wait),
            result => return result,
        }
    }
    operation()
}

pub(super) fn retry_on_windows_sharing(operation: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let waits = if cfg!(windows) { SHARING_RETRIES_MS } else { &[] };
    retry(waits, operation, |err| is_windows_sharing_violation(cfg!(windows), err))
}

pub(super) fn no_replace_move_with(src: &Path, dest: &Path, ops: &impl SaveOps) -> io::Result<()> {
    match ops.os_noreplace_rename(src, dest) {
        Some(result) => result,
        None => {
            // The destination is published by the link itself. Removing the other
            // name is housekeeping and cannot make publication unsuccessful.
            ops.hard_link(src, dest)?;
            if let Err(err) = ops.remove_file(src) {
                log::warn!("Installed {}, but could not remove the link at {} ({err})", dest.display(), src.display());
            }
            Ok(())
        }
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
pub(super) fn try_os_noreplace_rename(src: &Path, dest: &Path) -> Option<io::Result<()>> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;

    let error = match renameat_with(CWD, src, CWD, dest, RenameFlags::NOREPLACE) {
        Ok(()) => return Some(Ok(())),
        Err(error) => error,
    };
    let unavailable = error == Errno::NOSYS || error == Errno::INVAL || error == Errno::OPNOTSUPP;
    #[cfg(target_vendor = "apple")]
    let unavailable = unavailable || error == Errno::NOTSUP;
    if unavailable {
        None
    } else if error == Errno::EXIST {
        Some(Err(io::ErrorKind::AlreadyExists.into()))
    } else {
        Some(Err(error.into()))
    }
}

fn is_vacant(path: &Path) -> bool {
    path.symlink_metadata().is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
}

pub(super) struct RenameAttempt<'a> {
    pub(super) from: &'a Path,
    pub(super) to: &'a Path,
    pub(super) stop_if_vacant: bool,
    pub(super) delays_ms: &'a [u64],
}

#[derive(Debug)]
pub(super) enum RenameFailure<Detail = io::Error> {
    Check { err: Detail, attempted_rename: bool },
    Rename { error: Detail, observed_vacancy: bool },
}

pub(super) fn retry_rename_with(
    attempt: RenameAttempt<'_>,
    transient: impl Fn(&io::Error) -> bool,
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
    mut validate: impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
    mut wait: impl FnMut(u64),
) -> Result<(), RenameFailure> {
    let mut delays = attempt.delays_ms.iter().copied();
    let mut attempts = 0usize;
    loop {
        validate(None).map_err(|err| RenameFailure::Check { err, attempted_rename: attempts > 0 })?;
        let error = match rename(attempt.from, attempt.to) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        if attempt.stop_if_vacant && is_vacant(attempt.to) {
            return Err(RenameFailure::Rename { error, observed_vacancy: true });
        }
        if let Some(ms) = delays.next()
            && transient(&error)
        {
            attempts += 1;
            wait(ms);
        } else {
            return Err(RenameFailure::Rename { error, observed_vacancy: false });
        }
    }
}

fn checked_rename(
    src: &Path,
    dest: &Path,
    protect_destination: bool,
    validate: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
    ops: &impl SaveOps,
) -> Result<(), RenameFailure> {
    retry_rename_with(
        RenameAttempt { from: src, to: dest, stop_if_vacant: protect_destination, delays_ms: ops.rename_retry_delays_ms() },
        |error| ops.is_retryable_rename_error(error),
        |source, destination| ops.rename(source, destination),
        validate,
        delay,
    )
}

pub(super) struct BackupHolder {
    pub(super) dir: PathBuf,
    file: PathBuf,
}

impl BackupHolder {
    pub(super) fn path(&self) -> &Path {
        &self.file
    }

    fn retire(&self, ops: &impl SaveOps) -> io::Result<()> {
        fn deleted(result: io::Result<()>) -> io::Result<()> {
            match result {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                outcome => outcome,
            }
        }
        // Cleanup can be retried after only the file was deleted. Keep a
        // directory containing any unexpected entries for later inspection.
        deleted(ops.remove_file(&self.file))?;
        deleted(ops.remove_dir(&self.dir))
    }
}

enum BackupRoute {
    Installed,
    Unavailable(Option<PathBuf>),
    Aborted(io::Error),
}

struct MovedOriginal {
    meta: fs::Metadata,
    guard: Option<File>,
}

impl MovedOriginal {
    #[cfg(unix)]
    fn open(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let stream = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
        let locked = stream.try_lock().is_ok();
        let meta = stream.metadata()?;
        Self::regular(meta, locked.then_some(stream))
    }

    #[cfg(windows)]
    fn open(path: &Path) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        let path_meta = path.symlink_metadata()?;
        if !path_meta.file_type().is_file() {
            return Err(Self::invalid_type());
        }
        const SHARE_READ_ONLY: u32 = 1;
        match OpenOptions::new().read(true).share_mode(SHARE_READ_ONLY).open(path) {
            Ok(stream) => Self::regular(stream.metadata()?, Some(stream)),
            Err(err) if is_windows_sharing_violation(true, &err) => Self::regular(path_meta, None),
            Err(err) => Err(err),
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn open(path: &Path) -> io::Result<Self> {
        Self::regular(path.symlink_metadata()?, None)
    }

    fn invalid_type() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, "The moved backup must be a regular file")
    }

    fn regular(meta: fs::Metadata, guard: Option<File>) -> io::Result<Self> {
        if meta.file_type().is_file() { Ok(Self { meta, guard }) } else { Err(Self::invalid_type()) }
    }

    fn validated(
        holder: &BackupHolder,
        check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
    ) -> io::Result<(Self, Option<FileFingerprint>)> {
        let mut original = Self::open(holder.path())?;
        check(Some(&original.meta))?;
        let mut identity = None;
        if let Some(stream) = original.guard.as_mut() {
            match fingerprint_open_file(stream) {
                Ok(fingerprint) => {
                    let meta = stream.metadata()?;
                    check(Some(&meta))?;
                    identity = Some(fingerprint);
                }
                Err(err) => log::warn!("Could not verify backup at {} ({err}). The backup will be retained.", holder.path().display()),
            }
        }
        Ok((original, identity))
    }

    fn finish(self, fingerprint: Option<FileFingerprint>, recovery_root: Option<&Path>, dest: &Path, holder: &BackupHolder, ops: &impl SaveOps) {
        let verification = match (self.guard, fingerprint) {
            (Some(mut stream), Some(expected)) => match fingerprint_open_file(&mut stream) {
                Ok(actual) if actual == expected => Some(actual),
                Ok(_) => {
                    log::warn!("The original at {} changed during the save. The backup will be retained.", holder.path().display());
                    None
                }
                Err(err) => {
                    log::warn!("Could not recheck the original at {} ({err}). The backup will be retained.", holder.path().display());
                    None
                }
            },
            (guard, _) => {
                let state = if guard.is_some() { "verification" } else { "exclusive protection" };
                log::warn!("The original at {} lacks {state}. The backup will be retained.", holder.path().display());
                None
            }
        };
        if cfg!(windows) && verification.is_some() {
            if let Err(err) = holder.retire(ops) {
                log::warn!("Saved {}, but could not remove the backup at {} ({err})", dest.display(), holder.path().display());
            }
            prune_retained_backup_dirs(dest, None, ops);
            return;
        }
        retain_move_aside_backup(recovery_root, dest, holder, verification, ops);
    }
}

fn probe_backup_location(dir: &Path, ops: &impl SaveOps) -> bool {
    let source = dir.join("probe-1");
    let dest = dir.join("probe-2");
    if open_private_file_rw(&source, true).is_err() {
        return false;
    }
    // Close the test handle before moving its directory entry.
    let moved = ops.restore_no_replace(&source, &dest).is_ok();
    let target_removed = ops.remove_file(&dest).is_ok();
    let source_removed = is_vacant(&source) || ops.remove_file(&source).is_ok();
    moved && target_removed && source_removed
}

fn remove_empty(dir: PathBuf, ops: &impl SaveOps) -> Option<PathBuf> {
    ops.remove_dir(&dir).err().map(|_| dir)
}

/// A staged file owns cleanup until publication or until a failed save needs it
/// as a recovery copy. Close its handle before installation or cleanup.
pub(super) struct Temporary {
    pub(super) path: PathBuf,
    #[cfg(unix)]
    identity: RegularId,
    #[cfg(windows)]
    identity: Option<(u32, u64)>,
    state: StagingFile,
}

enum StagingFile {
    Writing(File),
    Sealed,
    Published,
    Preserved,
    CleanupAttempted,
}

impl Temporary {
    #[cfg(test)]
    pub(super) fn create(dest: &Path, private: bool) -> io::Result<Self> {
        Self::create_with_attributes(dest, private, 0)
    }

    pub(super) fn create_with_attributes(dest: &Path, private: bool, windows_attrs: u32) -> io::Result<Self> {
        if dest.file_name().is_none() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "A save destination needs a file name"));
        }
        let options = staging_options(private, windows_attrs);
        pick_temp_path(dest, "", "Could not reserve a temporary save file", |path| match options.open(&path) {
            Ok(file) => {
                #[cfg(unix)]
                let identity = RegularId::read(&file.metadata()?)?;
                #[cfg(windows)]
                let identity = windows_file_id(&path);
                Ok(Some(Self {
                    path,
                    state: StagingFile::Writing(file),
                    #[cfg(any(unix, windows))]
                    identity,
                }))
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(err) => Err(err),
        })
    }

    pub(super) fn file(&mut self) -> io::Result<&mut File> {
        match &mut self.state {
            StagingFile::Writing(file) => Ok(file),
            _ => Err(io::Error::other("The temporary save file is closed")),
        }
    }

    // A directory entry may be exchanged between preparation and publication,
    // including while a conflict callback runs. Do not claim a replacement.
    pub(super) fn verify_owned(&self) -> io::Result<Metadata> {
        let entry = self.path.symlink_metadata()?;
        #[cfg(unix)]
        let same = RegularId::read(&entry).is_ok_and(|id| id == self.identity);
        #[cfg(windows)]
        let same = self.identity.is_none_or(|expected| windows_file_id(&self.path) == Some(expected));
        #[cfg(not(any(unix, windows)))]
        let same = true;
        if same && entry.file_type().is_file() { Ok(entry) } else { Err(Error::other("The temporary save file was replaced")) }
    }
    pub(super) fn publish_exclusive(&self, dest: &Path, ops: &impl SaveOps) -> io::Result<()> {
        retry(
            ops.rename_retry_delays_ms(),
            || {
                self.verify_owned()?;
                ops.restore_no_replace(&self.path, dest)
            },
            |error| ops.is_retryable_rename_error(error),
        )
    }

    fn close(&mut self) {
        if matches!(self.state, StagingFile::Writing(_)) {
            self.state = StagingFile::Sealed;
        }
    }

    pub(super) fn close_for_publication(&mut self) -> io::Result<Metadata> {
        self.close();
        self.verify_owned()
    }
    pub(super) fn cleanup_temp(&mut self, ops: &impl SaveOps) -> io::Result<()> {
        self.state = StagingFile::CleanupAttempted;
        self.verify_owned()?;
        ops.remove_file(&self.path)
    }

    pub(super) fn discard_reporting(mut self, error: io::Error, ops: &impl SaveOps) -> io::Error {
        if !matches!(self.state, StagingFile::Writing(_) | StagingFile::Sealed) {
            return error;
        }
        match self.cleanup_temp(ops) {
            Ok(()) => error,
            Err(cleanup) => attach_cleanup_error(error, &format!("Removing the temporary copy at {} also failed ({cleanup})", self.path.display())),
        }
    }

    #[cfg(test)]
    pub(super) fn commit(self, dest: &Path, check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>) -> io::Result<fs::Metadata> {
        self.commit_with_ops(
            dest,
            SavePolicy { fallback: FallbackPolicy::AllowInPlace, conditional: false, recovery_root: None },
            check,
            &mut RealOps,
        )
    }

    pub(super) fn commit_with_ops(
        mut self,
        dest: &Path,
        policy: SavePolicy<'_>,
        check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
        ops: &mut impl SaveOps,
    ) -> io::Result<fs::Metadata> {
        // On Windows the metadata sent back to the editor must reflect the last write
        // after closing the handle, including the final timestamp.
        let metadata = match self.close_for_publication() {
            Ok(meta) => meta,
            Err(err) => return Err(self.discard_reporting(err, ops)),
        };
        let had_destination = dest.symlink_metadata().is_ok();
        let replace_error = match checked_rename(
            &self.path,
            dest,
            had_destination,
            &mut |state| {
                check(state)?;
                self.verify_owned().map(drop)
            },
            ops,
        ) {
            Ok(()) => return Ok(self.installed(dest, metadata)),
            Err(RenameFailure::Rename { error: err, observed_vacancy: true }) => return self.recover_vacant(dest, metadata, err, check, ops),
            Err(RenameFailure::Check { err, attempted_rename }) => {
                if attempted_rename && had_destination && is_vacant(dest) {
                    return Err(self.keep_after_check_error(err));
                }
                return Err(self.discard_reporting(err, ops));
            }
            Err(RenameFailure::Rename { error: err, .. }) if had_destination && is_vacant(dest) => {
                return self.recover_vacant(dest, metadata, err, check, ops);
            }
            Err(RenameFailure::Rename { error, .. }) => error,
        };
        if !had_destination
            || policy.fallback == FallbackPolicy::AtomicOnly
            || !should_fallback_replace(&replace_error)
            || !eligible_existing_regular_file(dest)
        {
            return Err(self.discard_reporting(replace_error, ops));
        }
        let leftover = match self.install_by_move_aside(dest, policy.recovery_root, check, ops) {
            BackupRoute::Installed => return Ok(self.installed(dest, metadata)),
            BackupRoute::Aborted(err) => return Err(self.discard_reporting(err, ops)),
            BackupRoute::Unavailable(leftover) => leftover,
        };

        if policy.fallback != FallbackPolicy::AllowInPlace || !ops.is_network_volume(dest) {
            let error = attach_leftover_dir(replace_error, leftover.as_deref());
            return Err(self.discard_reporting(error, ops));
        }
        let result = self.overwrite_in_place_with(dest, replace_error, policy, leftover.clone(), check, ops);
        if let Some(dir) = leftover {
            match result {
                Ok(stamp) => {
                    log::warn!("Saved {}, but could not remove the temporary folder {}", dest.display(), dir.display());
                    Ok(stamp)
                }
                Err(err) => Err(attach_leftover_dir(err, Some(&dir))),
            }
        } else {
            result
        }
    }

    pub(super) fn mark_published(&mut self) {
        self.state = StagingFile::Published;
    }

    pub(super) fn preserve_for_recovery(&mut self) {
        self.state = StagingFile::Preserved;
    }

    fn installed(&mut self, dest: &Path, stamp: fs::Metadata) -> fs::Metadata {
        self.mark_published();
        clear_undeletable_in_place_dest(dest);
        stamp
    }

    fn keep_after_check_error(&mut self, err: io::Error) -> io::Error {
        self.preserve_for_recovery();
        attach_cleanup_error(err, &format!("The file is no longer in its folder, and a complete copy was kept at {}", self.path.display()))
    }

    pub(super) fn recover_vacant(
        &mut self,
        dest: &Path,
        stamp: fs::Metadata,
        initial_error: io::Error,
        check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
        ops: &impl SaveOps,
    ) -> io::Result<fs::Metadata> {
        if let Err(err) = check(None) {
            return Err(self.keep_after_check_error(err));
        }
        self.verify_owned()?;
        self.preserve_for_recovery();
        match ops.restore_no_replace(&self.path, dest) {
            Ok(()) => Ok(self.installed(dest, stamp)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "{initial_error}. Another file appeared at {} before the save could finish. A complete copy was kept at {}",
                    dest.display(),
                    self.path.display()
                ),
            )),
            Err(err) => Err(guided(
                initial_error,
                &format!("The file is no longer in its folder, and a complete copy is at {} ({err}).", self.path.display()),
            )),
        }
    }

    fn install_by_move_aside(
        &mut self,
        dest: &Path,
        recovery_root: Option<&Path>,
        check: &mut impl FnMut(Option<&fs::Metadata>) -> io::Result<()>,
        ops: &impl SaveOps,
    ) -> BackupRoute {
        let reserve = pick_temp_path(dest, "backup-dir-", "Could not reserve a save backup folder", |dir| match ops.create_dir(&dir) {
            Ok(()) => Ok(Some(dir)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(err) => Err(err),
        });
        let Ok(dir) = reserve else {
            return BackupRoute::Unavailable(None);
        };
        if !probe_backup_location(&dir, ops) {
            return BackupRoute::Unavailable(remove_empty(dir, ops));
        }
        let previous = BackupHolder { file: dir.join("backup.orig"), dir };
        match checked_rename(dest, previous.path(), false, check, ops) {
            Ok(()) => {}
            Err(RenameFailure::Check { err, .. }) => {
                let leftover = remove_empty(previous.dir, ops);
                return BackupRoute::Aborted(attach_leftover_dir(err, leftover.as_deref()));
            }
            Err(RenameFailure::Rename { .. }) => {
                return BackupRoute::Unavailable(remove_empty(previous.dir, ops));
            }
        }
        let (original, fingerprint) = match MovedOriginal::validated(&previous, check) {
            Ok(state) => state,
            Err(err) => return BackupRoute::Aborted(self.restore_original(dest, previous, err, ops)),
        };
        if let Err(err) = self.publish_exclusive(dest, ops) {
            drop(original);
            return BackupRoute::Aborted(self.restore_original(dest, previous, err, ops));
        }
        self.mark_published();
        original.finish(fingerprint, recovery_root, dest, &previous, ops);
        BackupRoute::Installed
    }

    fn restore_original(&mut self, dest: &Path, previous: BackupHolder, cause: io::Error, ops: &impl SaveOps) -> io::Error {
        match ops.restore_no_replace(previous.path(), dest) {
            Ok(()) => {
                if let Err(err) = ops.remove_dir(&previous.dir) {
                    return attach_cleanup_error(cause, &format!("Removing the backup folder {} also failed ({err})", previous.dir.display()));
                }
                cause
            }
            Err(err) => {
                self.preserve_for_recovery();
                both_copies_left_error(cause, err, previous.path(), &self.path)
            }
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        self.close();
        if matches!(self.state, StagingFile::Sealed) && self.verify_owned().is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
