//! Publish completed saves through a sibling file. Never write an existing
//! destination directly unless the protected network transaction is eligible.
//! A create-only request must stay exclusive through every fallback.
use crate::recovery::{
    InPlaceBackupManifest, MAX_IN_PLACE_BACKUP_BYTES, in_place_dir, lock_in_place_registration, new_record_id, write_in_place_manifest,
};
use std::{
    fs::{self, File, Metadata, OpenOptions, Permissions},
    io::{self, Error, ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) mod export;
mod failure;
mod fingerprint;
mod platform;
pub(super) use failure::has_error;
use failure::*;
#[cfg(test)]
pub(crate) use fingerprint::backup_file_fingerprint;
pub(crate) use fingerprint::backup_open_file_fingerprint;
use fingerprint::*;
use platform::*;

struct RecoveryGeneration(AtomicU64);

impl RecoveryGeneration {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    fn publish(&self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

static RECOVERY_GENERATION: RecoveryGeneration = RecoveryGeneration::new();

pub(crate) fn recovery_record_events() -> u64 {
    RECOVERY_GENERATION.current()
}

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub(super) enum FallbackPolicy {
    /// An encrypted save cannot leave an unencrypted copy behind.
    AtomicOnly,
    /// Permit an exclusive move of the old file while installing the new one.
    ReplaceOnly,
    /// Also permit verified in-place commits on confirmed network drives.
    AllowInPlace,
}
#[derive(Copy, Clone)]
struct SavePolicy<'a> {
    recovery_root: Option<&'a Path>,
    conditional: bool,
    fallback: FallbackPolicy,
}

fn stage_bytes(file: &mut File, bytes: &[u8], permissions: Option<Permissions>) -> io::Result<()> {
    file.write_all(bytes)?;
    if let Some(desired) = permissions {
        #[cfg(unix)]
        let change = !file.metadata().is_ok_and(|state| state.permissions() == desired);
        #[cfg(not(unix))]
        let change = true;
        if change {
            keep_permissions(file.set_permissions(desired))?;
        }
    }
    sync_file(file)
}
pub(super) fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let emit = |file: &mut File| stage_bytes(file, bytes, None);
    let direct = |reason| create_directly(path, reason, emit).map(drop);
    let mut pending = match Temporary::create_with_attributes(path, false, 0) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return direct(e),
        attempt => attempt?,
    };
    if let Err(error) = pending.file().and_then(emit) {
        return Err(pending.discard_reporting(error, &RealOps));
    }
    pending.close_for_publication()?;
    if let Err(reason) = pending.publish_exclusive(path, &RealOps) {
        if not_supported(&reason) || (cfg!(windows) && matches!(reason.raw_os_error(), Some(1 | 50))) {
            pending.cleanup_temp(&RealOps)?;
            return direct(reason);
        }
        return Err(pending.discard_reporting(reason, &RealOps));
    }
    pending.committed = true;
    Ok(())
}
/// Application profile files are unconditional replacements. They never
/// participate in in-place document saves or create recovery copies.
pub(super) fn publish_profile_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let policy = SavePolicy { conditional: false, recovery_root: None, fallback: FallbackPolicy::ReplaceOnly };
    write_checked_with_ops(path, bytes, policy, |_| Ok(()), &mut RealOps)?;
    Ok(())
}
pub(super) fn write_checked(
    path: &Path,
    bytes: &[u8],
    fallback: FallbackPolicy,
    conditional: bool,
    recovery_root: Option<&Path>,
    validate: impl FnMut(Option<&Metadata>) -> io::Result<()>,
) -> io::Result<Metadata> {
    let options = SavePolicy { conditional, recovery_root, fallback };
    write_checked_with_ops(path, bytes, options, validate, &mut RealOps)
}
fn write_checked_with_ops(
    path: &Path,
    bytes: &[u8],
    save: SavePolicy<'_>,
    mut validate: impl FnMut(Option<&Metadata>) -> io::Result<()>,
    ops: &mut impl SaveOps,
) -> io::Result<Metadata> {
    let metadata = match path.metadata() {
        Ok(state) => state.is_file().then_some(state),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mode = metadata.as_ref().map(Metadata::permissions);
    check_writable_destination(cfg!(windows), mode.as_ref(), &mut || validate(None))?;
    let reuse_allowed = matches!(save.fallback, FallbackPolicy::AllowInPlace) && (cfg!(windows) || !save.conditional);
    if reuse_allowed
        && ops.is_network_volume(path)
        && let Some(prior) = reusable_undeletable_in_place_record(path, ops)
    {
        match overwrite_in_place_from_bytes(path, bytes, save, &prior, &mut validate, ops) {
            Err(InPlaceBytesError::OpenFailed) => clear_undeletable_in_place_dest(path),
            Err(InPlaceBytesError::Other(e)) => return Err(explain(e)),
            Ok(state) => return Ok(state),
        }
    }
    let flags = kept_windows_attributes(metadata.as_ref());
    let emit = |file: &mut File| stage_bytes(file, bytes, mode);
    replace_with_ops(path, metadata.is_some(), flags, save, &mut validate, emit, ops).map_err(explain)
}

fn replace_with_ops(
    path: &Path,
    private: bool,
    flags: u32,
    policy: SavePolicy<'_>,
    validate: &mut impl FnMut(Option<&Metadata>) -> io::Result<()>,
    emit: impl FnOnce(&mut File) -> io::Result<()>,
    ops: &mut impl SaveOps,
) -> io::Result<Metadata> {
    match Temporary::create_with_attributes(path, private, flags) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            validate(None)?;
            create_directly(path, e, emit)
        }
        Err(e) => Err(e),
        Ok(mut pending) => match pending.file().and_then(emit) {
            Ok(()) => pending.commit_with_ops(path, policy, validate, ops),
            Err(cause) => Err(pending.discard_reporting(cause, ops)),
        },
    }
}

// This path is also used when the OS grants access only to the file
// selected in the save panel. Never truncate a pre-existing entry.
fn create_directly(path: &Path, denial: Error, emit: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<Metadata> {
    let mut opened = File::create_new(path).map_err(|why| match why.kind() {
        ErrorKind::AlreadyExists => guided(denial, "The existing file was left unchanged because temporary files are blocked in this folder."),
        ErrorKind::PermissionDenied => guided(why, "Creating a document in this folder requires write access."),
        _ => why,
    })?;
    match emit(&mut opened) {
        Ok(()) => opened.metadata(),
        Err(primary) => {
            // Do not unlink another writer's replacement on a late write failure.
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let owned = opened.metadata().and_then(|file| {
                    fs::symlink_metadata(path).map(|entry| entry.is_file() && (file.dev(), file.ino()) == (entry.dev(), entry.ino()))
                });
                if !matches!(owned, Ok(true)) {
                    return Err(attach_cleanup_error(primary, "The new file changed during cleanup"));
                }
            }
            drop(opened);
            match fs::remove_file(path) {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(attach_cleanup_error(primary, &format!("Could not remove incomplete file ({cleanup})"))),
            }
        }
    }
}

mod retained;
use retained::*;
mod in_place;
use in_place::*;
mod staged;
use staged::*;
#[cfg(test)]
mod tests;
