//! Recovery bookkeeping for sibling backups and staged files that a share refused to remove.
use super::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const RETAINED_BACKUP_MAX_AGE: Duration = Duration::from_secs(86_400);
pub(super) const MAX_RETAINED_BACKUP_DIRS_PER_FOLDER: usize = 2;
const PROBE_GRACE_PERIOD: Duration = Duration::from_secs(60);
const RETIREMENT_LIMIT: usize = 64;
const BACKUP_PREFIX: &str = ".skaf-docs-save-backup-dir-";
const BACKUP_SUFFIX: &str = ".tmp";

// Use shared snapshots so probing a slow drive does not hold the registry
// lock, and expiry cannot discard a newer registration for the same path.
static RETAINED: Mutex<VecDeque<Arc<UndeletableInPlaceRecord>>> = Mutex::new(VecDeque::new());

#[derive(Clone, PartialEq, Eq)]
pub(super) struct UndeletableInPlaceRecord {
    pub(super) path: PathBuf,
    pub(super) leftover_temp: PathBuf,
    pub(super) leftover_dir: Option<PathBuf>,
    #[cfg(unix)]
    destination: RegularId,
    #[cfg(unix)]
    staged: RegularId,
    #[cfg(windows)]
    pub(super) file_id: (u32, u64),
    #[cfg(windows)]
    pub(super) leftover_temp_file_id: (u32, u64),
    pub(super) leftover_temp_fingerprint: FileFingerprint,
}

pub(super) fn dest_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

/// Only regular files with a matching device and inode may be reused.
/// Metadata from a symbolic link must never qualify as its target.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RegularId {
    volume: u64,
    inode: u64,
}

#[cfg(unix)]
impl RegularId {
    pub(super) fn read(meta: &Metadata) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        if !meta.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(Self { volume: meta.dev(), inode: meta.ino() })
    }

    pub(super) fn names(self, path: &Path) -> io::Result<bool> {
        let entry = path.symlink_metadata()?;
        Ok(Self::read(&entry).is_ok_and(|actual| actual == self))
    }

    fn verify(self, meta: &Metadata) -> io::Result<()> {
        if Self::read(meta)? != self {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(super) fn windows_file_id(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use winsafe::co::FILE_SHARE;
    let share = FILE_SHARE::READ | FILE_SHARE::WRITE | FILE_SHARE::DELETE;
    let handle = windows_entry_options(share).access_mode(0).open(path).ok()?;
    windows_handle_id(&handle)
}

#[cfg(windows)]
pub(super) fn windows_entry_options(share: winsafe::co::FILE_SHARE) -> OpenOptions {
    use std::os::windows::fs::OpenOptionsExt;
    use winsafe::co::FILE_FLAG;
    let mut options = File::options();
    options.share_mode(share.raw()).custom_flags(FILE_FLAG::OPEN_REPARSE_POINT.raw());
    options
}

#[cfg(windows)]
fn windows_handle_id(file: &File) -> Option<(u32, u64)> {
    use winsafe::co::FILE_ATTRIBUTE;
    let info = winapi_util::file::information(winapi_util::HandleRef::from_file(file)).ok()?;
    let unsupported = FILE_ATTRIBUTE::REPARSE_POINT | FILE_ATTRIBUTE::DIRECTORY;
    if info.file_attributes() & u64::from(unsupported.raw()) != 0 || info.file_index() == 0 {
        return None;
    }
    Some((u32::try_from(info.volume_serial_number()).ok()?, info.file_index()))
}

pub(super) fn record_undeletable_in_place_dest_with_dir(destination: &Path, leftover_temp: &Path, leftover_dir: Option<PathBuf>) {
    RECOVERY_GENERATION.publish();
    let record = (|| {
        let destination_meta = regular_file(destination).ok()?;
        let mut temporary = open_backup(leftover_temp).ok()?;
        #[cfg(not(unix))]
        let _ = destination_meta;
        Some(UndeletableInPlaceRecord {
            path: dest_key(destination),
            leftover_temp: leftover_temp.into(),
            leftover_dir,
            #[cfg(unix)]
            destination: RegularId::read(&destination_meta).ok()?,
            #[cfg(unix)]
            staged: RegularId::read(&temporary.metadata().ok()?).ok()?,
            #[cfg(windows)]
            file_id: windows_file_id(destination)?,
            #[cfg(windows)]
            leftover_temp_file_id: windows_handle_id(&temporary)?,
            leftover_temp_fingerprint: fingerprint_open_file(&mut temporary).ok()?,
        })
    })();
    if let Some(record) = record
        && let Ok(mut previous) = RETAINED.lock()
    {
        previous.retain(|item| item.path != record.path);
        if previous.len() == RETIREMENT_LIMIT {
            previous.pop_front();
        }
        previous.push_back(Arc::new(record));
    }
}

pub(super) fn clear_undeletable_in_place_dest(destination: &Path) {
    let key = dest_key(destination);
    if let Ok(mut records) = RETAINED.lock() {
        records.retain(|item| item.path != key);
    }
}

fn clear_undeletable_in_place_record(expected: &Arc<UndeletableInPlaceRecord>) {
    if let Ok(mut records) = RETAINED.lock() {
        records.retain(|item| !Arc::ptr_eq(item, expected));
    }
}

pub(super) fn is_regular_entry(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & winsafe::co::FILE_ATTRIBUTE::REPARSE_POINT.raw() != 0 {
            return false;
        }
    }
    metadata.is_file()
}

fn regular_file(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = path.symlink_metadata()?;
    if is_regular_entry(&metadata) { Ok(metadata) } else { Err(ErrorKind::InvalidInput.into()) }
}

fn current_destination(record: &UndeletableInPlaceRecord, path: &Path) -> bool {
    let Ok(metadata) = regular_file(path) else { return false };
    !metadata.permissions().readonly() && destination_id_matches(path, &metadata, record)
}

fn destination_id_matches(path: &Path, meta: &fs::Metadata, record: &UndeletableInPlaceRecord) -> bool {
    #[cfg(unix)]
    {
        let _ = path;
        record.destination.verify(meta).is_ok()
    }
    #[cfg(windows)]
    {
        let _ = meta;
        windows_file_id(path) == Some(record.file_id)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta, record);
        true
    }
}

pub(super) fn opened_destination_matches_record(_file: &File, path: &Path, metadata: &fs::Metadata, record: &UndeletableInPlaceRecord) -> bool {
    #[cfg(windows)]
    {
        if windows_handle_id(_file) != Some(record.file_id) {
            return false;
        }
    }
    destination_id_matches(path, metadata, record)
}

fn retired_temp_matches(record: &UndeletableInPlaceRecord) -> io::Result<()> {
    let path = &record.leftover_temp;
    // Compare the fingerprint on the handle whose identity was checked,
    // then check the directory entry again after the potentially long read.
    let mut input = open_backup(path)?;
    let metadata = input.metadata()?;
    #[cfg(unix)]
    record.staged.verify(&metadata)?;
    #[cfg(windows)]
    if windows_handle_id(&input) != Some(record.leftover_temp_file_id) {
        return Err(ErrorKind::InvalidData.into());
    }
    if metadata.len() != record.leftover_temp_fingerprint.len || fingerprint_open_file(&mut input)? != record.leftover_temp_fingerprint {
        return Err(ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    if !record.staged.names(path)? {
        return Err(ErrorKind::InvalidData.into());
    }
    #[cfg(windows)]
    if windows_file_id(path) != Some(record.leftover_temp_file_id) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

pub(super) fn reusable_undeletable_in_place_record(destination: &Path, ops: &impl SaveOps) -> Option<Arc<UndeletableInPlaceRecord>> {
    let key = dest_key(destination);
    let record = RETAINED.lock().ok()?.iter().find(|item| item.path == key).cloned()?;
    if current_destination(&record, destination) {
        match retired_temp_matches(&record) {
            Ok(()) => match ops.remove_file(&record.leftover_temp) {
                Ok(()) => remove_retired_probe(&record, ops),
                Err(error) if error.kind() == ErrorKind::NotFound => remove_retired_probe(&record, ops),
                Err(error) if error.kind() == ErrorKind::PermissionDenied => return Some(record),
                Err(_) => {}
            },
            Err(error) if error.kind() == ErrorKind::NotFound => remove_retired_probe(&record, ops),
            Err(_) => {}
        }
    }
    clear_undeletable_in_place_record(&record);
    None
}

fn remove_retired_probe(record: &UndeletableInPlaceRecord, ops: &impl SaveOps) {
    if let Some(folder) = &record.leftover_dir {
        cleanup_verified_backup(folder, None, ops);
    }
}

pub(super) fn is_backup_dir_name(name: &std::ffi::OsStr) -> bool {
    backup_name_fields(name).is_some()
}

fn backup_name_fields(name: &std::ffi::OsStr) -> Option<&str> {
    name.to_str()?.strip_prefix(BACKUP_PREFIX)?.strip_suffix(BACKUP_SUFFIX)
}

fn backup_sequence(folder: &Path) -> Option<(u64, u64)> {
    let (pid, sequence) = backup_name_fields(folder.file_name()?)?.rsplit_once('-')?;
    Some((pid.parse().ok()?, sequence.parse().ok()?))
}

fn current_directory(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(metadata)
}

#[cfg(unix)]
pub(super) fn unix_entry_options() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut opts = File::options();
    opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    opts
}

pub(super) fn open_backup(path: &Path) -> io::Result<File> {
    let named = regular_file(path)?;
    #[cfg(unix)]
    let mut options = unix_entry_options();
    #[cfg(windows)]
    let mut options = windows_entry_options(winsafe::co::FILE_SHARE::READ | winsafe::co::FILE_SHARE::DELETE);
    #[cfg(not(any(unix, windows)))]
    let mut options = File::options();
    let handle = options.read(true).open(path)?;
    let opened = handle.metadata()?;
    if !is_regular_entry(&opened) {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    RegularId::read(&named)?.verify(&opened)?;
    #[cfg(not(unix))]
    let _ = named;
    Ok(handle)
}

fn try_backup_lock(path: &Path) -> Result<Option<File>, ()> {
    match open_backup(path) {
        Ok(file) => {
            #[cfg(unix)]
            match file.try_lock() {
                Ok(()) => {}
                Err(_) => return Err(()),
            }
            Ok(Some(file))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

#[cfg(test)]
pub(super) fn cleanup_backup_dir(dir: &Path, ops: &impl SaveOps) -> bool {
    let expected = match fingerprint_file(&dir.join("backup.orig")) {
        Ok(expected) => Some(expected),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(_) => return false,
    };
    cleanup_verified_backup(dir, expected, ops)
}

/// When pruning, recheck the bytes under the same guard used for deletion.
/// Probe cleanup is permitted to remove only directories with no backup copy.
fn cleanup_verified_backup(dir: &Path, expected: Option<FileFingerprint>, ops: &impl SaveOps) -> bool {
    let Some(name) = dir.file_name() else { return false };
    if !is_backup_dir_name(name) || current_directory(dir).is_err() {
        return false;
    }
    let backup = dir.join("backup.orig");
    let Ok(mut guard) = try_backup_lock(&backup) else { return false };
    let remove = |path: &Path| ops.remove_file(path).map_or_else(|e| e.kind() == ErrorKind::NotFound, |()| true);
    if let Some(input) = guard.as_mut() {
        let Some(expected) = expected else { return false };
        if !fingerprint_open_file(input).is_ok_and(|actual| expected == actual) {
            return false;
        }
        #[cfg(unix)]
        if !input.metadata().and_then(|meta| RegularId::read(&meta)?.names(&backup)).is_ok_and(|same| same) {
            return false;
        }
        if !remove(&backup) {
            return false;
        }
    }
    let cleaned = ["probe-1", "probe-2", "committed"].into_iter().all(|name| remove(&dir.join(name)));
    drop(guard);
    cleaned && ops.remove_dir(dir).map_or_else(|e| e.kind() == ErrorKind::NotFound, |()| true)
}

fn committed_fingerprint(path: &Path) -> Option<FileFingerprint> {
    let mut encoded = String::new();
    // Encoded fingerprints fit well under 128 bytes. Bound reads of untrusted marker files.
    let max_marker_bytes = 128;
    open_backup(path).ok()?.take(max_marker_bytes + 1).read_to_string(&mut encoded).ok()?;
    if encoded.len() as u64 > max_marker_bytes {
        return None;
    }
    FileFingerprint::decode(&encoded)
}

struct BackupCandidate {
    path: PathBuf,
    activity: SystemTime,
    sequence: Option<(u64, u64)>,
    expected: FileFingerprint,
}

impl BackupCandidate {
    fn rank(&self) -> (SystemTime, Option<(u64, u64)>, &Path) {
        (self.activity, self.sequence, self.path.as_path())
    }
}

fn inspect_candidate(path: PathBuf, now: SystemTime, ops: &impl SaveOps) -> Option<BackupCandidate> {
    let meta = current_directory(&path).ok()?;
    let original = path.join("backup.orig");
    let original_meta = match regular_file(&original) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if meta.modified().ok().and_then(|time| now.duration_since(time).ok()).is_some_and(|age| age >= PROBE_GRACE_PERIOD) {
                cleanup_verified_backup(&path, None, ops);
            }
            return None;
        }
        Err(_) => return None,
    };
    let marker = path.join("committed");
    let expected = committed_fingerprint(&marker)?;
    let mut snapshot = try_backup_lock(&original).ok()??;
    let verified = original_meta.len() == expected.len && fingerprint_open_file(&mut snapshot).is_ok_and(|actual| actual == expected);
    if !verified {
        let _ = ops.remove_file(&marker);
        return None;
    }
    drop(snapshot);
    let activity = [meta, original_meta].iter().filter_map(|info| info.modified().ok()).max().unwrap_or(UNIX_EPOCH);
    if now.duration_since(activity).is_ok_and(|age| age >= RETAINED_BACKUP_MAX_AGE) {
        cleanup_verified_backup(&path, Some(expected), ops);
        return None;
    }
    let sequence = backup_sequence(&path);
    Some(BackupCandidate { path, activity, sequence, expected })
}

pub(super) fn prune_retained_backup_dirs(destination: &Path, keep_dir: Option<&Path>, ops: &impl SaveOps) {
    let parent = destination.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let Ok(entries) = fs::read_dir(parent) else { return };
    let now = SystemTime::now();
    let retain = MAX_RETAINED_BACKUP_DIRS_PER_FOLDER - usize::from(keep_dir.is_some());
    let mut newest = Vec::<BackupCandidate>::with_capacity(retain);
    for entry in entries.flatten().filter(|entry| is_backup_dir_name(&entry.file_name())) {
        let path = entry.path();
        if keep_dir == Some(path.as_path()) {
            continue;
        }
        let Some(candidate) = inspect_candidate(path, now, ops) else { continue };
        let index = newest.partition_point(|previous| previous.rank() > candidate.rank());
        if index >= retain {
            cleanup_verified_backup(&candidate.path, Some(candidate.expected), ops);
        } else {
            if newest.len() == retain
                && let Some(oldest) = newest.pop()
            {
                cleanup_verified_backup(&oldest.path, Some(oldest.expected), ops);
            }
            newest.insert(index, candidate);
        }
    }
}

/// An uncertain result must leave in-place writes disabled.
pub(super) fn is_network_volume_real(path: &Path) -> bool {
    #[cfg(windows)]
    return windows_remote_volume(path);

    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "freebsd", target_os = "openbsd", target_os = "dragonfly"))]
    return unix_remote_volume(path);

    #[cfg(not(any(windows, target_vendor = "apple", target_os = "linux", target_os = "freebsd", target_os = "openbsd", target_os = "dragonfly")))]
    {
        let _ = path;
        false
    }
}

#[cfg(any(windows, test))]
pub(super) fn is_windows_network_path_str(path: &str) -> bool {
    let components = path.split(['\\', '/']);
    let mut name = components.peekable();
    if name.next() != Some("") {
        return false;
    }
    match name.next() {
        Some("??") => {}
        Some("") => match name.peek().copied() {
            Some("?" | ".") => {
                name.next();
            }
            Some(server) => return !server.is_empty() && !server.starts_with(['?', '.']),
            None => return false,
        },
        _ => return false,
    }
    name.next().is_some_and(|kind| kind.eq_ignore_ascii_case("UNC")) && name.next().is_some_and(|server| !server.is_empty())
}

#[cfg(windows)]
fn windows_remote_volume(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let resolved = fs::canonicalize(path).ok().or_else(|| path.parent().and_then(|p| fs::canonicalize(p).ok()));
    let absolute = resolved.as_deref().unwrap_or(path);
    if [path, absolute].into_iter().any(|p| is_windows_network_path_str(&p.to_string_lossy())) {
        return true;
    }
    let Some(Component::Prefix(prefix)) = absolute.components().next() else { return false };
    let drive = match prefix.kind() {
        Prefix::Disk(c) | Prefix::VerbatimDisk(c) => format!("{}:\\", char::from(c)),
        Prefix::Verbatim(id) => {
            let Some(id) = id.to_str() else { return false };
            if !id.get(..7).is_some_and(|opening| opening.eq_ignore_ascii_case("Volume{")) {
                return false;
            }
            format!(r"\\?\{id}\")
        }
        _ => return false,
    };
    winsafe::GetDriveType(Some(&drive)) == winsafe::co::DRIVE::REMOTE
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "freebsd", target_os = "openbsd", target_os = "dragonfly"))]
fn volume_handle(path: &Path) -> Option<File> {
    let mut options = unix_entry_options();
    options.read(true);
    options.open(path).ok().or_else(|| path.parent().and_then(|parent| options.open(parent).ok()))
}

#[cfg(target_os = "linux")]
fn unix_remote_volume(path: &Path) -> bool {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::MetadataExt;

    let Some(file) = volume_handle(path) else { return false };
    let Ok(info) = rustix::fs::fstatfs(&file) else { return false };
    match info.f_type as u32 {
        0x6969 | 0x517b | 0xfe53_4d42 | 0xff53_4d42 | 0x0102_1997 | 0x5346_414f | 0x00c3_6400 | 0x564c => true,
        0x6573_5546 => {
            let Ok(metadata) = file.metadata() else { return false };
            let Ok(mounts) = File::open("/proc/self/mountinfo") else { return false };
            let device = metadata.dev();
            let major = ((device >> 8) & 0xfff) | ((device >> 32) & !0xfff);
            let minor = (device & 0xff) | ((device >> 12) & !0xff);
            let mut reader = BufReader::new(mounts);
            let mut row = String::new();
            while let Ok(size) = reader.read_line(&mut row) {
                if size == 0 {
                    break;
                }
                if mount_is_remote(major, minor, &row) {
                    return true;
                }
                row.clear();
            }
            false
        }
        _ => false,
    }
}

#[cfg(any(target_os = "linux", test))]
fn mount_is_remote(major: u64, minor: u64, row: &str) -> bool {
    let Some((fields, kind)) = row.split_once(" - ") else { return false };
    let Some(device) = fields.split_ascii_whitespace().nth(2) else { return false };
    let Some((a, b)) = device.split_once(':') else { return false };
    if a.parse() != Ok(major) || b.parse() != Ok(minor) {
        return false;
    }
    matches!(
        kind.split_ascii_whitespace().next(),
        Some(
            "cifs"
                | "smb3"
                | "smbfs"
                | "nfs"
                | "nfs4"
                | "9p"
                | "davfs"
                | "fuse.gvfsd-fuse"
                | "fuse.kio-fuse"
                | "fuse.sshfs"
                | "fuse.davfs"
                | "fuse.curlftpfs"
                | "fuse.smbnetfs"
                | "fuse.s3fs"
                | "fuse.gcsfuse"
                | "fuse.fuse-smb"
                | "fuse.rclone"
        )
    )
}

#[cfg(test)]
pub(super) fn is_linux_network_fuse_mount(major: u64, minor: u64, lines: &str) -> bool {
    lines.lines().any(|line| mount_is_remote(major, minor, line))
}

#[cfg(any(target_vendor = "apple", target_os = "freebsd", target_os = "openbsd", target_os = "dragonfly"))]
fn unix_remote_volume(path: &Path) -> bool {
    volume_handle(path)
        .and_then(|handle| rustix::fs::fstatfs(&handle).ok())
        .is_some_and(|status| (status.f_flags as u64) & (libc::MNT_LOCAL as u64) == 0)
}

pub(super) fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retiring_a_snapshot_keeps_a_new_registration_of_the_same_file() {
        let area = tempfile::tempdir().unwrap();
        let destination = area.path().join("report.docx");
        let temp = area.path().join("retained.tmp");
        fs::write(&destination, b"report").unwrap();
        fs::write(&temp, b"retained copy").unwrap();

        let key = dest_key(&destination);
        let snapshot = || RETAINED.lock().unwrap().iter().find(|entry| entry.path == key).unwrap().clone();
        record_undeletable_in_place_dest_with_dir(&destination, &temp, None);
        let old = snapshot();
        record_undeletable_in_place_dest_with_dir(&destination, &temp, None);
        let current = snapshot();
        assert!(old.as_ref() == current.as_ref());
        assert!(!Arc::ptr_eq(&old, &current));

        clear_undeletable_in_place_record(&old);
        let surviving = snapshot();
        clear_undeletable_in_place_dest(&destination);
        assert!(Arc::ptr_eq(&surviving, &current));
    }

    #[test]
    fn pruning_keeps_a_backup_changed_since_it_was_ranked() {
        let area = tempfile::tempdir().unwrap();
        let holder = area.path().join(".skaf-docs-save-backup-dir-80000-90000.tmp");
        fs::create_dir(&holder).unwrap();
        let backup = holder.join("backup.orig");
        fs::write(&backup, b"original version").unwrap();
        let expected = fingerprint_file(&backup).unwrap();
        fs::write(holder.join("committed"), expected.encode()).unwrap();
        let ranked = inspect_candidate(holder.clone(), SystemTime::now(), &RealOps).unwrap();

        fs::write(&backup, b"changed version with additional data").unwrap();
        assert!(!cleanup_verified_backup(&ranked.path, Some(ranked.expected), &RealOps));
        assert_eq!(fs::read(&backup).unwrap(), b"changed version with additional data");
        assert!(!cleanup_verified_backup(&holder, None, &RealOps));

        let updated = fingerprint_file(&backup).unwrap();
        assert!(cleanup_verified_backup(&holder, Some(updated), &RealOps));
        assert!(!holder.exists());
    }
}
