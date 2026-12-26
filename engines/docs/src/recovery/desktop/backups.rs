//! In-place saves may leave two different files after a crash. A staged
//! edit becomes a new recovery record before we retire its original.
use super::*;
use std::{ffi::OsStr, io::ErrorKind, time::SystemTime};

pub(super) fn unix_secs_now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs()
}
pub(super) fn is_pending_in_place_manifest(name: &OsStr) -> bool {
    temporary("manifest-", name)
}
pub(super) fn write_in_place_manifest_with(
    dir: &Path,
    data: &InPlaceBackupManifest,
    write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(io::Error::new(ErrorKind::InvalidData, "recovery manifest too large"));
    }
    let (pending, mut file) = Pending::start(dir, "manifest")?;
    write(&mut file, &bytes)?;
    file.sync_all()?;
    unchanged(pending.path()?, &file)?;
    drop(file);
    pending.commit(dir, &dir.join("manifest.json"))
}
pub(super) fn read_in_place_manifest(path: &Path, key: &str) -> Result<InPlaceBackupManifest, String> {
    let bytes = read_bounded_bytes(path, MAX_MANIFEST_BYTES)?;
    let data: InPlaceBackupManifest = serde_json::from_slice(&bytes).map_err(describe)?;
    checked(&data.id)?;
    if data.version != 1 || data.id != key {
        return Err("invalid backup registration".into());
    }
    if let Some(path) = &data.external_backup {
        backup_folder(path)?;
    }
    Ok(data)
}

fn backup_folder(path: &Path) -> Result<&Path, String> {
    let folder = path.parent().ok_or("missing backup folder")?;
    let valid =
        folder.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with(".skaf-docs-save-backup-dir-") && name.ends_with(".tmp"));
    if !valid
        || !path.is_absolute()
        || path.file_name() != Some(OsStr::new("backup.orig"))
        || path.components().any(|part| part == std::path::Component::ParentDir)
    {
        return Err("invalid external backup location".into());
    }
    directory(folder).map_err(describe)?;
    if metadata(path).map_err(describe)?.is_some_and(|meta| !meta.is_file()) {
        return Err("invalid backup file type".into());
    }
    Ok(folder)
}

impl InPlaceEntry {
    fn from_manifest(dir: &Path, manifest: InPlaceBackupManifest) -> Self {
        let backup_path = manifest.external_backup.clone().unwrap_or_else(|| dir.join("backup.bin"));
        let info = RecoveryInfo { id: manifest.id.clone(), name: manifest.name.clone(), saved_at: manifest.saved_at.clone() };
        Self { dir: dir.into(), manifest, backup_path, info }
    }

    /// A retained file changed by its owner becomes a regular recovery item.
    /// Persist that decision before clearing the save marker.
    fn modified(&mut self, handle: &mut File) -> Result<bool, String> {
        let Some(expected) = &self.manifest.backup_fingerprint else { return Ok(false) };
        if crate::io::backup_open_file_fingerprint(handle).map_err(describe)? == *expected {
            return Ok(false);
        }
        unchanged(&self.backup_path, handle).map_err(describe)?;
        self.demote()?;
        Ok(true)
    }

    fn demote(&mut self) -> Result<(), String> {
        self.manifest.routine_retention = false;
        self.manifest.expires_at_unix_secs = None;
        write_in_place_manifest(&self.dir, &self.manifest).map_err(describe)?;
        if let Some(parent) = self.backup_path.parent() {
            let _ = unlink(&parent.join("committed"));
        }
        Ok(())
    }

    /// False means that the registration must stay in the inventory.
    fn release(&mut self, automatic: bool, expected: Option<&str>) -> Result<bool, String> {
        if automatic && (!self.manifest.routine_retention || self.manifest.backup_fingerprint.as_deref() != expected) {
            return Ok(false);
        }
        if self.manifest.external_backup.is_none() {
            return Ok(expected.is_none());
        }
        match cleanup_external_backup(&self.backup_path, automatic, expected)? {
            ExternalBackupCleanup::Removed => Ok(true),
            ExternalBackupCleanup::Busy => Err("Backup is currently in use".into()),
            ExternalBackupCleanup::PreservedModified => {
                self.demote()?;
                Ok(false)
            }
        }
    }
}
pub(super) enum ExternalBackupCleanup {
    Busy,
    Removed,
    PreservedModified,
}
pub(super) fn cleanup_external_backup(path: &Path, automatic: bool, expected: Option<&str>) -> Result<ExternalBackupCleanup, String> {
    let dir = backup_folder(path)?;
    match external(path, automatic) {
        Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(ExternalBackupCleanup::Busy),
        Err(err) if err.kind() == ErrorKind::NotFound => (),
        Err(err) => return Err(describe(err)),
        Ok(mut handle) => {
            if let Some(digest) = expected
                && crate::io::backup_open_file_fingerprint(&mut handle).map_err(describe)? != digest
            {
                return Ok(ExternalBackupCleanup::PreservedModified);
            }
            unchanged(path, &handle).map_err(describe)?;
            #[cfg(windows)]
            drop(handle);
            unlink(path).map_err(describe)?;
        }
    }
    for marker in ["probe-1", "probe-2", "committed"] {
        unlink(&dir.join(marker)).map_err(describe)?;
    }
    match fs::remove_dir(dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(describe(e)),
        _ => Ok(ExternalBackupCleanup::Removed),
    }
}

enum Action {
    Keep(Box<InPlaceEntry>),
    Remove,
    Offline,
}

fn inspect(dir: &Path, key: &str) -> Result<Action, String> {
    for item in fs::read_dir(dir).map_err(describe)? {
        let item = item.map_err(describe)?;
        if is_pending_in_place_manifest(&item.file_name()) && item.file_type().map_err(describe)?.is_file() {
            unlink(&item.path()).map_err(describe)?;
        }
    }
    let index = dir.join("manifest.json");
    if metadata(&index).map_err(describe)?.is_none() {
        // A torn registration can still contain the only copy of a draft.
        if !contents(dir, LockKind::InPlace)?.is_empty() {
            return Err("backup is missing its recovery manifest".into());
        }
        return Ok(Action::Remove);
    }
    let mut entry = InPlaceEntry::from_manifest(dir, read_in_place_manifest(&index, key)?);
    if entry.manifest.external_backup.is_none() {
        bounded(&entry.backup_path, MAX_IN_PLACE_BACKUP_BYTES)?;
    } else {
        let expired = entry.manifest.routine_retention && entry.manifest.expires_at_unix_secs.is_some_and(|end| end <= unix_secs_now());
        if metadata(&entry.backup_path).map_err(describe)?.is_none() {
            let mounted = entry.backup_path.parent().and_then(Path::parent).is_some_and(Path::is_dir);
            return Ok(if mounted || expired { Action::Remove } else { Action::Offline });
        }
        if expired {
            // Hash once while holding the writer lock, and retain busy files.
            contents(dir, LockKind::InPlace)?;
            match cleanup_external_backup(&entry.backup_path, true, entry.manifest.backup_fingerprint.as_deref())? {
                ExternalBackupCleanup::Removed => return Ok(Action::Remove),
                ExternalBackupCleanup::PreservedModified => entry.demote()?,
                ExternalBackupCleanup::Busy => (),
            }
        } else if entry.manifest.routine_retention && entry.manifest.backup_fingerprint.is_some() {
            match external(&entry.backup_path, true) {
                Err(err) if err.kind() == ErrorKind::WouldBlock => (),
                Err(err) => return Err(describe(err)),
                Ok(mut file) => {
                    entry.modified(&mut file)?;
                }
            }
        }
    }
    Ok(Action::Keep(Box::new(entry)))
}

impl Store {
    fn registration(&self, key: &str, dir: &Path) -> io::Result<Option<File>> {
        let _serial = lock_in_place_registration(&in_place_dir(&self.root))?;
        self.borrow_lock(LockKind::InPlace, key, dir)
    }
    pub(super) fn scan_in_place(&mut self) -> Result<bool, String> {
        let base = in_place_dir(&self.root);
        if !directory(&base).map_err(describe)? {
            self.in_place_entries.clear();
            return Ok(false);
        }
        let mut next = BTreeMap::new();
        let mut partial = false;
        for (id, folder) in records_under(&base)? {
            let guard = match self.registration(&id, &folder) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                Err(e) => {
                    log::warn!("Cannot lock recovery registration: {e}");
                    partial = true;
                    continue;
                }
                Ok(handle) => handle,
            };
            match inspect(&folder, &id) {
                Ok(Action::Keep(entry)) => {
                    next.insert(id, *entry);
                }
                Ok(Action::Offline) => (),
                Ok(Action::Remove) => {
                    if let Some(handle) = guard {
                        self.locks.insert((LockKind::InPlace, id.clone()), handle);
                    }
                    if let Err(e) = contents(&folder, LockKind::InPlace).and_then(|paths| self.erase(&id, &folder, LockKind::InPlace, paths)) {
                        self.locks.remove(&(LockKind::InPlace, id));
                        log::warn!("Stale recovery registration could not be removed: {e}");
                        partial = true;
                    }
                }
                Err(e) => {
                    partial = true;
                    log::warn!("Could not read recovery registration: {e}");
                }
            }
        }
        self.in_place_entries = next;
        Ok(partial)
    }
    pub(super) fn discard_in_place_dir_checked(&mut self, key: &str, dir: &Path, automatic: bool, fp: Option<&str>) -> Result<(), String> {
        let lease = (LockKind::InPlace, key.to_string());
        if self.record(LockKind::InPlace, key)? != dir {
            return Err("unexpected backup directory".into());
        }
        if !directory(dir).map_err(describe)? {
            self.locks.remove(&lease);
            self.in_place_entries.remove(key);
            return Ok(());
        }
        let borrowed = self.registration(key, dir).map_err(describe)?;
        let paths = contents(dir, LockKind::InPlace)?;
        let index = dir.join("manifest.json");
        if metadata(&index).map_err(describe)?.is_some() {
            let mut current = InPlaceEntry::from_manifest(dir, read_in_place_manifest(&index, key)?);
            if !current.release(automatic, fp)? {
                self.in_place_entries.insert(key.into(), current);
                return Ok(());
            }
        } else if automatic {
            return Err("missing backup registration".into());
        }
        if let Some(handle) = borrowed {
            self.locks.insert(lease, handle);
        }
        self.erase(key, dir, LockKind::InPlace, paths)?;
        self.in_place_entries.remove(key);
        Ok(())
    }
    pub(super) fn reclaim_retained_backups(&mut self) -> Result<(), String> {
        let partial = self.rescan()?;
        let targets: Vec<_> = self
            .in_place_entries
            .values()
            .filter(|row| row.manifest.routine_retention)
            .map(|row| (row.info.id.clone(), row.dir.clone(), row.manifest.backup_fingerprint.clone()))
            .collect();
        let mut issue = None;
        for (key, path, fp) in targets {
            if let Err(error) = self.discard_in_place_dir_checked(&key, &path, true, fp.as_deref()) {
                issue.get_or_insert(error);
            }
        }
        if let Some(error) = issue {
            return Err(error);
        }
        if partial {
            return Err("Some recovery files could not be read.".into());
        }
        Ok(())
    }
    pub(super) fn retire(&mut self, key: &str) -> Result<(), String> {
        let base = in_place_dir(&self.root);
        if !directory(&base).map_err(describe)? {
            return Ok(());
        }
        let folder = base.join(key);
        if !directory(&folder).map_err(describe)? {
            return Ok(());
        }
        if let Some(guard) = self.registration(key, &folder).map_err(describe)? {
            self.locks.insert((LockKind::InPlace, key.into()), guard);
        }
        let staged = folder.join("staged.bin");
        if metadata(&staged).map_err(describe)?.is_some() {
            bounded(&staged, MAX_IN_PLACE_BACKUP_BYTES)?;
            let source = read_in_place_manifest(&folder.join("manifest.json"), key)?;
            let fresh = new_id()?;
            let promoted = InPlaceBackupManifest {
                id: fresh.clone(),
                routine_retention: false,
                backup_fingerprint: None,
                external_backup: None,
                expires_at_unix_secs: None,
                ..source
            };
            let dest = base.join(&fresh);
            let serial = lock_in_place_registration(&base).map_err(describe)?;
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&dest).map_err(describe)?;
            let owner = disk::lock(&dest.join("owner.lock"), 10).map_err(describe)?;
            drop(serial);
            let entry = InPlaceEntry::from_manifest(&dest, promoted);
            if let Err(e) = write_in_place_manifest(&dest, &entry.manifest).and_then(|_| fs::rename(&staged, &entry.backup_path)) {
                drop(owner);
                let _ = unlink(&dest.join("manifest.json"));
                let _ = unlink(&dest.join("owner.lock"));
                let _ = fs::remove_dir(&dest);
                return Err(describe(e));
            }
            sync_dir(&dest).and_then(|_| sync_dir(&base)).map_err(describe)?;
            self.in_place_entries.insert(fresh, entry);
        }
        self.discard_in_place_dir_checked(key, &folder, false, None)
    }
}
