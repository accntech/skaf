//! Serialize publication with other writers to the same store. Keep a
//! recoverable copy of the previous directory until its receipt is durable.
use super::{Result, error};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

const STATE_LIMIT: u64 = 16 << 20;
const RECORD: &str = "language-packs.json";

fn simple(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.file_type().is_symlink()
}

pub(super) fn folder(path: &Path) -> Result<()> {
    crate::file_access::check_write(path.to_str().ok_or("Invalid language pack path")?)?;
    fs::create_dir_all(path).map_err(error)?;
    let meta = path.symlink_metadata().map_err(error)?;
    if meta.is_dir() && simple(&meta) { Ok(()) } else { Err(format!("Invalid pack directory {}", path.display())) }
}

fn options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000);
    }
    opts
}

pub(super) fn regular(path: &Path) -> Result<File> {
    crate::file_access::check_read(path.to_str().ok_or("Invalid language pack path")?)?;
    let file = options().open(path).map_err(error)?;
    let meta = file.metadata().map_err(error)?;
    if !simple(&meta) || !meta.is_file() {
        return Err(format!("Expected a regular file at {}", path.display()));
    }
    Ok(file)
}

pub(super) fn read(path: &Path, cap: u64) -> Result<Option<Vec<u8>>> {
    crate::file_access::check_read(path.to_str().ok_or("Invalid language pack path")?)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e)),
        Ok(meta) if !simple(&meta) || !meta.is_file() || meta.len() > cap => return Err(format!("Invalid or oversized file {}", path.display())),
        _ => {}
    }
    let mut bytes = Vec::new();
    regular(path)?.take(cap + 1).read_to_end(&mut bytes).map_err(error)?;
    if bytes.len() as u64 > cap {
        return Err("Language data exceeds the file size limit".into());
    }
    Ok(Some(bytes))
}

pub(super) fn object(path: &Path, cap: u64) -> Result<Value> {
    match read(path, cap)? {
        Some(raw) => serde_json::from_slice::<Value>(&raw)
            .map_err(error)
            .and_then(|v| if v.is_object() { Ok(v) } else { Err("Invalid settings object".into()) }),
        None => Ok(json!({})),
    }
}

pub(super) fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    crate::file_access::check_write(path.to_str().ok_or("Invalid language pack path")?)?;
    let parent = path.parent().ok_or("Invalid pack destination")?;
    folder(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(error)?;
    temp.write_all(data).map_err(error)?;
    temp.as_file().sync_all().map_err(error)?;
    temp.persist(path).map_err(error)?;
    Ok(())
}

// Serialize updates of one store, including alternate names for its
// directory. The fixed set of queues cannot grow with user-supplied paths.
// On systems without device/inode metadata use a single process queue.
fn queue(root: &Path) -> Result<&'static std::sync::Mutex<()>> {
    use std::sync::Mutex;
    const COUNT: usize = if cfg!(unix) { 16 } else { 1 };
    static QUEUES: [Mutex<()>; COUNT] = [const { Mutex::new(()) }; COUNT];
    let folder = root.symlink_metadata().map_err(error)?;
    if !folder.is_dir() {
        return Err("Invalid language store".into());
    }
    #[cfg(unix)]
    let index = {
        use std::hash::{BuildHasher, RandomState};
        use std::os::unix::fs::MetadataExt;
        use std::sync::LazyLock;
        static HASH: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        HASH.hash_one((folder.dev(), folder.ino())) as usize % COUNT
    };
    #[cfg(not(unix))]
    let index = 0;
    Ok(&QUEUES[index])
}

pub(super) fn lock(root: &Path) -> Result<(File, std::sync::MutexGuard<'static, ()>)> {
    folder(root)?;
    let writer = queue(root)?.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let lock = options().write(true).create(true).truncate(false).open(root.join(".lock")).map_err(error)?;
    let meta = lock.metadata().map_err(error)?;
    if !meta.is_file() || !simple(&meta) {
        return Err("Invalid language store lock".into());
    }
    lock.try_lock().map_err(|_| "Language storage is busy. Please try again.".to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let named = root.join(".lock").symlink_metadata().map_err(error)?;
        if !named.is_file() || (meta.dev(), meta.ino()) != (named.dev(), named.ino()) {
            return Err("Language store lock changed during acquisition".into());
        }
    }
    Ok((lock, writer))
}

fn receipt(root: &Path, locale: &str, update: Option<Value>) -> Result<Vec<u8>> {
    let mut record = object(&root.join(RECORD), STATE_LIMIT)?;
    if record.get("version").is_some_and(|v| v != 1) {
        return Err("Unsupported pack registry version".into());
    }
    record["version"] = json!(1);
    if record.get("packs").is_none() {
        record["packs"] = json!([]);
    }
    let list = record["packs"].as_array_mut().ok_or("Invalid installed pack list")?;
    list.retain(|item| item["locale"] != locale);
    if let Some(entry) = update {
        list.push(entry)
    }
    let bytes = serde_json::to_vec(&record).map_err(error)?;
    if bytes.len() as u64 > STATE_LIMIT {
        return Err("Pack registry limit reached".into());
    }
    Ok(bytes)
}

fn regular_dir(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) if simple(&meta) && meta.is_dir() => Ok(true),
        Ok(_) => Err(format!("Invalid pack destination {}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(error(e)),
    }
}

pub(super) fn directory(root: &Path) -> PathBuf {
    root.join("language-packs")
}

pub(super) fn publish(root: &Path, locale: &str, replacement: Option<(&Path, Value)>, cancel: &super::Cancel) -> Result<()> {
    if !super::safe_locale(locale) {
        return Err("Invalid pack locale".into());
    }
    let _lock = lock(root)?;
    cancel.check()?;
    let dir = directory(root);
    folder(&dir)?;
    let dest = dir.join(locale);
    let old = regular_dir(&dest)?;
    if !old && replacement.is_none() {
        return Err("Language pack is already absent".into());
    }
    let (new, update) = replacement.unzip();
    let bytes = receipt(root, locale, update)?;
    let recovery = tempfile::Builder::new().prefix(".pack-save-").tempdir_in(root).map_err(error)?;
    let prior = recovery.path().join(locale);
    if old {
        // A locale-shaped directory alone does not establish ownership.
        skaf_docs_proof::packs::validate_directory(&dest, locale)?;
        // Never discard a user's unrelated files during an update or removal.
        for item in fs::read_dir(&dest).map_err(error)? {
            let item = item.map_err(error)?;
            let name = item.file_name();
            let kind = item.file_type().map_err(error)?;
            if !(kind.is_file() || kind.is_dir()) || !name.to_str().is_some_and(|n| super::archive::permitted(n, kind.is_dir())) {
                return Err("Move unrelated files out of the language pack directory before continuing".into());
            }
            if kind.is_dir() {
                for credit in fs::read_dir(item.path()).map_err(error)? {
                    let credit = credit.map_err(error)?;
                    let key = format!("LICENCES/{}", credit.file_name().to_string_lossy());
                    if !credit.file_type().map_err(error)?.is_file() || !super::archive::permitted(&key, false) {
                        return Err("Unexpected file in the language pack credits".into());
                    }
                }
            }
        }
        cancel.check()?;
        fs::rename(&dest, &prior).map_err(error)?;
    }
    let mut installed = false;
    let result = (|| {
        if let Some(staged) = new {
            fs::rename(staged, &dest).map_err(error)?;
            installed = true;
        }
        atomic(&root.join(RECORD), &bytes)
    })();
    if let Err(reason) = result {
        let restore = (|| -> std::io::Result<()> {
            if let Some(staged) = new.filter(|_| installed) {
                fs::rename(&dest, staged)?;
            }
            if old {
                fs::rename(&prior, &dest)?;
            }
            Ok(())
        })();
        if let Err(e) = restore {
            let saved = recovery.keep();
            return Err(format!("{reason}. Restore failed ({e}). Recovery folder {}", saved.display()));
        }
        return Err(reason);
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[test]
fn aliases_of_the_same_pack_store_join_one_queue() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("child");
    fs::create_dir(&child).unwrap();
    assert!(std::ptr::eq(queue(root.path()).unwrap(), queue(&child.join("..")).unwrap()));
    let shortcut = root.path().join("link");
    std::os::unix::fs::symlink(&child, &shortcut).unwrap();
    assert!(queue(&shortcut).is_err());
}
