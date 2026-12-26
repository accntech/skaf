//! Opt-in live editing over a shared filesystem with advisory locks and
//! atomic rename. The session owns its own DOCX, never the input document.
use crate::{Storage, doc::Document};
use anyhow::{Context, Result, ensure};
use skaf_docs_engine::io;
use std::{
    fs::{self, File, TryLockError},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const WORKING: &str = "Working.docx";
const MARKER: &str = ".skaf-live-v1";
const LIMIT: u64 = 32 * 1024 * 1024;
const VERIFY_INTERVAL: Duration = Duration::from_secs(30);

pub struct Peer {
    folder: PathBuf,
    base: Document,
    storage: Storage,
    marker: io::FileStamp,
    verified: Option<(WorkingStamp, Instant)>,
}

/// A cheap check for the read-only poll. The inode catches atomic replacement
/// and ctime catches in-place writes that restore the original mtime on Unix.
#[derive(PartialEq, Eq)]
struct WorkingStamp {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
}

impl WorkingStamp {
    fn read(path: &Path) -> Result<Option<Self>> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_file(), "Expected a regular working copy.");
        ensure!(meta.len() <= LIMIT, "Live copies must be at most 32 MiB.");
        Ok(meta.modified().ok().map(|modified| Self {
            len: meta.len(),
            modified,
            created: meta.created().ok(),
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        }))
    }
}

fn check_folder(folder: &Path) -> Result<()> {
    ensure!(
        folder.extension().is_some_and(|e| e == "skaflive"),
        "Choose a .skaflive folder."
    );
    Ok(())
}

fn read_copy(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a regular working copy."
    );
    io::read_regular_file_within(path, LIMIT)
        .context("Cannot read the shared copy. Live copies must be at most 32 MiB.")
}

fn open_copy(path: &Path, bytes: Vec<u8>) -> Result<(Storage, Document)> {
    let (storage, doc) = Storage::open(path, bytes)?;
    ensure!(
        storage.can_overwrite(),
        "This copy requires Save As. Open it separately to protect the original."
    );
    Ok((storage, doc))
}

impl Peer {
    /// Publish a new copy in an unused directory. A failed setup never
    /// removes an existing session or replaces an unrelated file.
    pub fn create(folder: &Path, doc: &Document) -> Result<(Self, Document)> {
        check_folder(folder)?;
        ensure!(
            doc.settings.protection.is_none() && !doc.settings.protect_formatting,
            "Protected documents cannot start live editing."
        );
        let parent = folder.parent().context("Missing session parent folder.")?;
        let stage = tempfile::tempdir_in(parent)?;
        let path = stage.path().join(WORKING);
        Storage::default().save(&path, doc, true)?;
        open_copy(&path, read_copy(&path)?)?;
        fs::create_dir(folder).context("Choose a new folder name for live editing.")?;
        // Create the marker last. Readers never join an incomplete session.
        let mut working = File::create_new(folder.join(WORKING))?;
        std::io::copy(&mut File::open(path)?, &mut working)?;
        working.sync_all()?;
        drop(working);
        let mut lock = File::create_new(folder.join(MARKER))?;
        lock.write_all(MARKER.as_bytes())?;
        lock.sync_all()?;
        Self::join(folder)
    }

    pub fn join(folder: &Path) -> Result<(Self, Document)> {
        check_folder(folder)?;
        ensure!(
            folder.symlink_metadata()?.is_dir(),
            "Choose the live folder itself."
        );
        let folder = folder.canonicalize()?;
        let marker_path = folder.join(MARKER);
        let marker = io::file_stamp(&marker_path).context("Missing live session marker.")?;
        ensure!(
            marker_path.symlink_metadata()?.is_file()
                && io::read_regular_file_within(&marker_path, MARKER.len() as u64).as_deref()
                    == Some(MARKER.as_bytes()),
            "Invalid live editing folder."
        );
        let path = folder.join(WORKING);
        let (storage, base) = open_copy(&path, read_copy(&path)?)?;
        let doc = base.clone();
        Ok((
            Self {
                folder,
                base,
                storage,
                marker,
                verified: None,
            },
            doc,
        ))
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every writer locks the stable marker, not the DOCX inode replaced
    /// during save. The final stamp/byte check also covers nonparticipants.
    pub fn sync(&mut self, local: &Document) -> Result<Option<Document>> {
        self.exchange(Some(local))
    }

    /// Check for a remote update when the editor still has the last synced revision.
    pub fn poll(&mut self) -> Result<Option<Document>> {
        self.exchange(None)
    }

    fn exchange(&mut self, local: Option<&Document>) -> Result<Option<Document>> {
        let marker = self.folder.join(MARKER);
        ensure!(
            self.folder.symlink_metadata()?.is_dir()
                && marker.symlink_metadata()?.is_file()
                && io::file_stamp(&marker) == Some(self.marker),
            "The live folder changed."
        );
        let file = File::options().read(true).write(true).open(marker)?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => std::io::Error::from(std::io::ErrorKind::WouldBlock),
            TryLockError::Error(e) => e,
        })?;
        let path = self.folder.join(WORKING);
        let stamp = if local.is_none() {
            let stamp = WorkingStamp::read(&path)?;
            if let Some((verified, when)) = &self.verified
                && stamp.as_ref() == Some(verified)
                && when.elapsed() < VERIFY_INTERVAL
            {
                return Ok(None);
            }
            stamp
        } else {
            None
        };
        self.verified = None;
        let bytes = read_copy(&path)?;
        // Only cache metadata observed on both sides of a read. A periodic
        // byte comparison also covers filesystems with coarse timestamps.
        let verified = if let Some(stamp) = stamp
            && WorkingStamp::read(&path)?.as_ref() == Some(&stamp)
        {
            Some((stamp, Instant::now()))
        } else {
            None
        };
        let edited = local.filter(|doc| **doc != self.base);
        if self.storage.matches_original(&bytes) {
            if let Some(local) = edited {
                self.storage.save_live(&path, local, LIMIT)?;
                self.base = local.clone();
            }
            self.verified = verified;
            return Ok(None);
        }
        let (mut storage, mut remote) = open_copy(&path, bytes)?;
        if let Some(local) = edited {
            // Word normalizes some properties during serialization. Compare
            // remote changes with the persisted base and local edits with
            // the original in-memory base, without confusing the two.
            let old = self.storage.original_document()?;
            merge(&self.base, local, &old, &mut remote)?;
            storage.save_live(&path, &remote, LIMIT)?;
        }
        self.storage = storage;
        self.base = remote.clone();
        self.verified = verified;
        Ok(Some(remote))
    }
}

const CONFLICT: &str = "Concurrent edits overlap. Your edits remain in this tab.";

// Only merge independent paragraphs. Re-indexing a picture, a comment or
// a revision between independently edited documents could corrupt its ID.
fn merge(base: &Document, local: &Document, old: &Document, remote: &mut Document) -> Result<()> {
    let mut metadata = local.clone();
    metadata.body.clone_from(&base.body);
    ensure!(
        metadata == *base
            && base.body.len() == local.body.len()
            && old.body.len() == base.body.len()
            && old.body.len() == remote.body.len(),
        CONFLICT
    );
    for (i, block) in local.body.iter().enumerate() {
        if block == &base.body[i] || block == &remote.body[i] {
            continue;
        }
        ensure!(
            remote.body[i] == old.body[i]
                && base.body[i].as_para().is_some_and(|p| p.objects.is_empty())
                && block.as_para().is_some_and(|p| p.objects.is_empty()),
            CONFLICT
        );
        remote.body[i] = block.clone();
    }
    Ok(())
}
