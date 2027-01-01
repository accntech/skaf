//! A single writer owns each recovery record. Discovery borrows a record
//! lock only while checking it. Loading or saving keeps it for the session.
use super::RecoveryInfo;
use document::Document;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

mod backups;
mod disk;
mod snapshots;
mod worker;
use backups::*;
use disk::*;
use snapshots::*;
pub(crate) use worker::{Applied, BlankTarget, DocRecovery, Event, Recovery, Request, RestoreDelivery, Slot};
#[cfg(test)]
mod tests;

const INTERVAL: Duration = Duration::from_secs(10);
pub(crate) const MAX_IN_PLACE_BACKUP_BYTES: u64 = 300 * 1024 * 1024;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 65536;
const MAX_FILES: usize = 16;
const DISK_BUDGET: u64 = 2 * 1024 * 1024 * 1024;
const MAX_RECORDS: usize = 128;
const REMOVE_RETRIES: u32 = 100;

pub(crate) fn new_record_id() -> Result<String, String> {
    new_id()
}
fn new_id() -> Result<String, String> {
    let mut entropy = [0; 16];
    getrandom::fill(&mut entropy).map_err(describe)?;
    Ok(format!("{:032x}", u128::from_be_bytes(entropy)))
}
fn id_ok(key: &str) -> bool {
    key.as_bytes().iter().all(u8::is_ascii_hexdigit) && key.len() == 32
}
fn checked(key: &str) -> Result<(), String> {
    if id_ok(key) { Ok(()) } else { Err("invalid recovery id".into()) }
}
fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn in_place_dir(root: &Path) -> PathBuf {
    root.join("in-place")
}
pub(crate) fn lock_in_place_registration(base: &Path) -> io::Result<File> {
    disk::lock(&base.with_file_name("in-place.lock"), 50)
}
pub(crate) fn write_in_place_manifest(dir: &Path, manifest: &InPlaceBackupManifest) -> io::Result<()> {
    write_in_place_manifest_with(dir, manifest, File::write_all)
}

/// Field names and order are part of the existing snapshot format.
#[derive(Deserialize)]
pub(crate) struct Snapshot<Book = Document> {
    #[serde(flatten)]
    format: SnapshotFormat,
    pub info: RecoveryInfo,
    pub document: Book,
}

/// A recovery payload carries an independent version and a monotonic generation.
#[derive(Deserialize, Serialize)]
struct SnapshotFormat {
    version: u32,
    generation: u64,
}

impl<Book> Snapshot<Book> {
    fn new(info: RecoveryInfo, document: Book) -> Self {
        Self { format: SnapshotFormat { version: 1, generation: 0 }, info, document }
    }

    fn verified_version(&self) -> bool {
        self.format.version == 1
    }
}

impl<Book: Serialize> Serialize for Snapshot<Book> {
    fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut saved = output.serialize_struct("Snapshot", 4)?;
        saved.serialize_field("version", &self.format.version)?;
        saved.serialize_field("info", &self.info)?;
        saved.serialize_field("generation", &self.format.generation)?;
        saved.serialize_field("document", &self.document)?;
        saved.end()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InPlaceBackupManifest {
    pub version: u32,
    pub id: String,
    pub destination: PathBuf,
    pub name: String,
    pub saved_at: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub external_backup: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub expires_at_unix_secs: Option<u64>,
    #[serde(default)]
    pub routine_retention: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub backup_fingerprint: Option<String>,
}

#[derive(Debug)]
struct SaveError {
    permanent: bool,
    message: String,
}
impl SaveError {
    fn permanent(message: impl Into<String>) -> Self {
        Self { permanent: true, message: message.into() }
    }
}
impl From<String> for SaveError {
    fn from(message: String) -> Self {
        Self { permanent: false, message }
    }
}
impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        describe(e).into()
    }
}

struct Entry {
    path: PathBuf,
    info: RecoveryInfo,
}
#[derive(Clone)]
struct InPlaceEntry {
    dir: PathBuf,
    backup_path: PathBuf,
    manifest: InPlaceBackupManifest,
    info: RecoveryInfo,
}

#[derive(Debug, Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
enum LockKind {
    Snapshot,
    InPlace,
}
type Lease = (LockKind, String);
#[derive(Default)]
struct Store {
    root: PathBuf,
    locks: BTreeMap<Lease, File>,
    in_place_entries: BTreeMap<String, InPlaceEntry>,
    entries: BTreeMap<String, Entry>,
}
impl Store {
    fn new(root: PathBuf) -> Result<Self, String> {
        private_dir(&root).map_err(describe)?;
        Ok(Self { root, ..Default::default() })
    }

    fn record(&self, kind: LockKind, key: &str) -> Result<PathBuf, String> {
        checked(key)?;
        let mut dir = self.root.clone();
        if kind == LockKind::InPlace {
            dir.push("in-place");
            if !directory(&dir).map_err(describe)? {
                return Err("Expected a directory for in-place recovery".into());
            }
        }
        dir.push(key);
        Ok(dir)
    }

    /// Empty option means this worker already owns the lease.
    fn borrow_lock(&self, kind: LockKind, key: &str, dir: &Path) -> io::Result<Option<File>> {
        require_dir(dir)?;
        if let Some(owner) = self.locks.get(&(kind, key.to_owned())) {
            unchanged(&dir.join("owner.lock"), owner)?;
            return Ok(None);
        }
        disk::lock(&dir.join("owner.lock"), 10).map(Some)
    }

    fn acquire_record(&mut self, kind: LockKind, key: &str, dir: &Path) -> Result<(), String> {
        if self.record(kind, key)? != dir {
            return Err("invalid recovery directory".into());
        }
        if let Some(handle) = self.borrow_lock(kind, key, dir).map_err(|err| format!("recovery copy is in use or cannot be locked: {err}"))? {
            self.locks.insert((kind, key.to_owned()), handle);
        }
        Ok(())
    }

    fn inventory_and_retained(&self) -> (Vec<RecoveryInfo>, usize) {
        let mut records: Vec<_> = self.entries.values().map(|row| row.info.clone()).collect();
        let mut retained = 0;
        for (id, backup) in &self.in_place_entries {
            if backup.manifest.routine_retention {
                retained += 1;
            } else if !self.entries.contains_key(id) {
                records.push(backup.info.clone());
            }
        }
        records.sort_unstable_by(|x, y| y.saved_at.cmp(&x.saved_at).then_with(|| x.id.cmp(&y.id)));
        (records, retained)
    }

    #[cfg(test)]
    fn inventory(&self) -> Vec<RecoveryInfo> {
        self.inventory_and_retained().0
    }

    #[cfg(test)]
    fn retained_backup_count(&self) -> usize {
        self.inventory_and_retained().1
    }
    fn discard(&mut self, key: &str) -> Result<(), String> {
        let dir = self.record(LockKind::Snapshot, key)?;
        if directory(&dir).map_err(describe)? {
            self.remove_snapshot(key, &dir)?;
        }
        self.entries.remove(key);
        self.locks.remove(&(LockKind::Snapshot, key.to_owned()));
        let base = in_place_dir(&self.root);
        if directory(&base).map_err(describe)? {
            self.discard_in_place_dir_checked(key, &base.join(key), false, None)?;
        }
        Ok(())
    }
}
