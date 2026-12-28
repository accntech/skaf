//! A generation is eligible for publication only after a round trip through
//! the same bounded reader used at startup. Keep the last readable generation.
use super::*;

const PARTIAL: &str = "Skaf could not read every backup. The list includes earlier readable copies where available.";
const SPACE: &str = "A snapshot or its directory exceeds the recovery size limit";

pub(super) fn generation(path: &Path) -> Option<u64> {
    let digits = path.file_name()?.to_str()?.strip_prefix("snapshot-")?.strip_suffix(".json")?;
    digits.bytes().all(|byte| byte.is_ascii_digit()).then(|| digits.parse().ok()).flatten()
}
pub(super) fn read_snapshot(path: &Path) -> Result<Snapshot, String> {
    let file = bounded(path, MAX_BYTES)?;
    let data: Snapshot = crate::io::read_json_file_bounded(file, MAX_BYTES, crate::io::NATIVE_MAX_DEPTH + 1)?;
    if data.verified_version() && id_ok(&data.info.id) { Ok(data) } else { Err("Unrecognized recovery format".into()) }
}
fn validated(path: &Path, key: &str) -> Result<Snapshot, String> {
    let data = read_snapshot(path)?;
    if data.info.id != key || generation(path) != Some(data.format.generation) {
        return Err("recovery record does not match its filename".into());
    }
    Ok(data)
}

pub(super) struct Limited<W> {
    pub(super) remaining: u64,
    pub(super) inner: W,
    pub(super) exceeded: bool,
}
impl<W: Write> Write for Limited<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.remaining < buf.len() as u64 {
            self.exceeded = true;
            return Err(io::Error::other(SPACE));
        }
        let count = self.inner.write(buf)?;
        self.remaining -= count as u64;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn stage(dir: &Path, data: &Snapshot, room: u64) -> Result<Pending, SaveError> {
    let (pending, file) = Pending::start(dir, "pending")?;
    {
        let mut writer = Limited { inner: io::BufWriter::new(&file), exceeded: false, remaining: room.min(MAX_BYTES) };
        if let Err(error) = serde_json::to_writer(&mut writer, data) {
            return Err(SaveError { permanent: writer.exceeded || !error.is_io(), message: describe(error) });
        }
        writer.flush()?;
    }
    file.sync_all()?;
    let path = pending.path()?;
    let check = read_snapshot(path).map_err(SaveError::permanent)?;
    if check.document != data.document || check.info.id != data.info.id || check.format.generation != data.format.generation {
        return Err(SaveError::permanent("recovery copy could not preserve the document"));
    }
    unchanged(path, &file)?;
    Ok(pending)
}

pub(super) fn records_under(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    require_dir(root).map_err(describe)?;
    let mut dirs = Vec::new();
    for item in fs::read_dir(root).map_err(describe)? {
        let item = item.map_err(describe)?;
        let Ok(key) = item.file_name().into_string() else { continue };
        if !id_ok(&key) {
            continue;
        }
        let dir = item.path();
        if directory(&dir).map_err(describe)? {
            if dirs.len() >= MAX_RECORDS {
                return Err("too many recovery records".into());
            }
            dirs.push((key, dir));
        }
    }
    Ok(dirs)
}

/// First inventory all children. Avoid partially deleting a directory
/// containing unrecognized files or links.
pub(super) fn contents(dir: &Path, kind: LockKind) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for item in fs::read_dir(dir).map_err(describe)? {
        let item = item.map_err(describe)?;
        let name = item.file_name();
        let path = item.path();
        let owned = match kind {
            LockKind::Snapshot => generation(&path).is_some() || temporary("pending-", &name),
            LockKind::InPlace => matches!(name.to_str(), Some("backup.bin" | "staged.bin" | "manifest.json")) || is_pending_in_place_manifest(&name),
        };
        if name == "owner.lock" {
            continue;
        }
        if !owned || !item.file_type().map_err(describe)?.is_file() || paths.len() >= MAX_FILES * 2 {
            return Err("unexpected recovery folder contents".into());
        }
        paths.push(path);
    }
    Ok(paths)
}
impl Store {
    pub(super) fn directories(&self) -> Result<Vec<(String, PathBuf)>, String> {
        records_under(&self.root)
    }
    pub(super) fn erase(&mut self, key: &str, dir: &Path, kind: LockKind, paths: Vec<PathBuf>) -> Result<(), String> {
        for file in paths {
            unlink(&file).map_err(describe)?;
        }
        sync_dir(dir).map_err(describe)?;
        self.locks.remove(&(kind, key.into()));
        unlink(&dir.join("owner.lock")).map_err(describe)?;
        remove_record_dir(dir, |target| fs::remove_dir(target)).map_err(describe)?;
        if let Some(base) = dir.parent() {
            sync_dir(base).map_err(describe)?;
        }
        Ok(())
    }
    pub(super) fn remove_snapshot(&mut self, key: &str, dir: &Path) -> Result<(), String> {
        self.acquire_record(LockKind::Snapshot, key, dir)?;
        let paths = contents(dir, LockKind::Snapshot)?;
        self.erase(key, dir, LockKind::Snapshot, paths)
    }

    pub(super) fn files(dir: &Path) -> Result<Vec<PathBuf>, String> {
        let mut versions = Vec::new();
        for child in fs::read_dir(dir).map_err(describe)? {
            let child = child.map_err(describe)?;
            let path = child.path();
            let Some(number) = generation(&path) else { continue };
            if !child.file_type().map_err(describe)?.is_file() {
                return Err("invalid snapshot file".into());
            }
            if versions.len() >= MAX_FILES {
                return Err("too many recovery generations".into());
            }
            versions.push((number, path));
        }
        versions.sort_unstable_by(|a, b| b.cmp(a));
        Ok(versions.into_iter().map(|(_, path)| path).collect())
    }
    fn discover(&mut self, key: &str, dir: &Path, partial: &mut bool) -> Result<Option<Entry>, String> {
        let guard = match self.borrow_lock(LockKind::Snapshot, key, dir) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            r => r.map_err(describe)?,
        };
        let files = Self::files(dir)?;
        for item in fs::read_dir(dir).map_err(describe)? {
            let item = item.map_err(describe)?;
            if temporary("pending-", &item.file_name()) && item.file_type().map_err(describe)?.is_file() {
                unlink(&item.path()).map_err(describe)?;
            }
        }
        if files.is_empty() {
            if let Some(handle) = guard {
                let paths = contents(dir, LockKind::Snapshot)?;
                if paths.is_empty() {
                    self.locks.insert((LockKind::Snapshot, key.into()), handle);
                    self.erase(key, dir, LockKind::Snapshot, paths)?;
                }
            }
            return Ok(None);
        }
        for path in files {
            match validated(&path, key) {
                Ok(data) => return Ok(Some(Entry { path, info: data.info })),
                Err(error) => {
                    *partial = true;
                    log::warn!("Skipping unreadable generation: {error}");
                }
            }
        }
        Ok(None)
    }
    pub(super) fn rescan(&mut self) -> Result<bool, String> {
        let mut partial = false;
        let mut found = BTreeMap::new();
        for (key, dir) in self.directories()? {
            match self.discover(&key, &dir, &mut partial) {
                Ok(Some(entry)) => {
                    found.insert(key, entry);
                }
                Ok(None) => (),
                Err(e) => {
                    partial = true;
                    log::warn!("Recovery record unavailable: {e}");
                }
            }
        }
        self.entries = found;
        Ok(self.scan_in_place()? || partial)
    }
    pub(super) fn scan(&mut self) -> Result<(), String> {
        if self.rescan()? { Err(PARTIAL.into()) } else { Ok(()) }
    }
    fn room(&self, key: &str) -> Result<u64, SaveError> {
        let mut room = DISK_BUDGET;
        let dirs = self.directories()?;
        if dirs.len() >= MAX_RECORDS && !dirs.iter().any(|(name, _)| name == key) {
            return Err(SaveError::permanent("too many recovery records"));
        }
        for (_, dir) in dirs {
            for path in Self::files(&dir)? {
                if let Some(meta) = metadata(&path)? {
                    room = room.saturating_sub(meta.len());
                }
            }
        }
        for backup in self.in_place_entries.values() {
            if backup.manifest.external_backup.is_some() {
                continue;
            }
            for file in ["backup.bin", "staged.bin"] {
                if let Some(meta) = metadata(&backup.dir.join(file))? {
                    room = room.saturating_sub(meta.len());
                }
            }
        }
        Ok(room)
    }
    pub(super) fn save(&mut self, mut data: Snapshot) -> Result<(), SaveError> {
        let key = data.info.id.clone();
        checked(&key).map_err(SaveError::permanent)?;
        let dir = self.record(LockKind::Snapshot, &key)?;
        let room = self.room(&key)?;
        private_dir(&dir)?;
        self.acquire_record(LockKind::Snapshot, &key, &dir)?;
        let files = Self::files(&dir)?;
        if files.len() >= MAX_FILES {
            return Err("too many recovery generations".to_string().into());
        }
        let latest = files.first().and_then(|path| generation(path)).unwrap_or(0);
        data.format.generation = latest.checked_add(1).ok_or_else(|| SaveError::permanent("recovery sequence exhausted"))?;
        let path = dir.join(format!("snapshot-{:020}.json", data.format.generation));
        let write = stage(&dir, &data, room).and_then(|temp| temp.commit(&dir, &path).map_err(Into::into));
        if let Err(error) = write {
            if files.is_empty() && contents(&dir, LockKind::Snapshot).is_ok_and(|paths| paths.is_empty()) {
                let _ = self.erase(&key, &dir, LockKind::Snapshot, vec![]);
            }
            return Err(error);
        }
        let previous = self.entries.insert(key.clone(), Entry { path, info: data.info });
        drop(data.document);
        for old in files {
            if previous.as_ref().is_none_or(|entry| entry.path != old)
                && let Err(e) = unlink(&old)
            {
                log::warn!("Old snapshot could not be pruned: {e}");
            }
        }
        if let Err(error) = self.retire(&key) {
            log::warn!("Kept backup after snapshot: {error}");
        }
        Ok(())
    }
    pub(super) fn load(&mut self, key: &str) -> Result<Snapshot, String> {
        if let Some(row) = self.entries.get(key) {
            let path = row.path.clone();
            let dir = self.record(LockKind::Snapshot, key)?;
            self.acquire_record(LockKind::Snapshot, key, &dir)?;
            return validated(&path, key);
        }
        let backup = self.in_place_entries.get(key).cloned().ok_or("no such recovery copy")?;
        self.acquire_record(LockKind::InPlace, key, &backup.dir)?;
        let external = backup.manifest.external_backup.is_some();
        let cap = if external { crate::io::MAX_READ_FILE } else { MAX_IN_PLACE_BACKUP_BYTES };
        let direct = || format!("Open {} directly to recover this backup.", backup.backup_path.display());
        let bytes = read_bounded_bytes(&backup.backup_path, cap).map_err(|e| if external { direct() } else { e })?;
        let (document, _) = crate::io::open_bytes_with(&backup.manifest.name, &bytes, None)
            .map_err(|e| if crate::io::needs_password(&e) { direct() } else { describe(e) })?;
        Ok(Snapshot::new(backup.info, document))
    }
}
