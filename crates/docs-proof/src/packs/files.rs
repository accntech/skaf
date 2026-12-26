use std::fs::File;
use std::io::Read;
#[cfg(any(unix, windows))]
use std::path::Component;
use std::path::Path;

pub(super) fn verify_file(path: &Path, follow_links: bool) -> bool {
    let metadata = if follow_links { std::fs::metadata(path) } else { std::fs::symlink_metadata(path) };
    metadata.is_ok_and(|m| m.is_file())
}

fn read_file(mut file: File, cap: u64) -> Result<Vec<u8>, String> {
    let entry = file.metadata().map_err(|e| e.to_string())?;
    if !entry.is_file() {
        return Err("not a regular file".into());
    }
    if entry.len() > cap {
        return Err(format!("file exceeds {cap} bytes"));
    }
    let mut bytes = Vec::new();
    file.by_ref().take(cap.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > cap {
        return Err(format!("file exceeds {cap} bytes"));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_regular(path: &Path) -> Result<File, String> {
    // A path may be replaced between discovery and opening. NONBLOCK avoids waiting on a pipe
    // or terminal substituted for the expected file. The descriptor is checked before reading.
    use rustix::fs::{Mode, OFlags, open};
    open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).map(File::from).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn open_regular(path: &Path) -> Result<File, String> {
    if !verify_file(path, true) {
        return Err("not a regular file".into());
    }
    File::open(path).map_err(|e| e.to_string())
}

pub(crate) fn read_dictionary_path(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    open_regular(path).and_then(|file| read_file(file, cap)).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(unix)]
fn open_pack_entry(pack: &Path, relative: &Path) -> Result<File, String> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut dir = open(pack, flags | OFlags::DIRECTORY, Mode::empty()).map_err(|e| e.to_string())?;
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else { return Err("not a pack-relative path".into()) };
        let next_is_file = components.peek().is_none();
        let flags = if next_is_file { flags } else { flags | OFlags::DIRECTORY };
        let next = openat(&dir, part, flags, Mode::empty()).map_err(|e| e.to_string())?;
        if next_is_file {
            return Ok(File::from(next));
        }
        dir = next;
    }
    Err("empty pack-relative path".into())
}

#[cfg(windows)]
fn open_pack_entry(pack: &Path, relative: &Path) -> Result<File, String> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const REPARSE_ATTRIBUTE: u32 = 0x400;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut path = pack.to_owned();
    let mut components = relative.components().peekable();
    let directory =
        |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir() && metadata.file_attributes() & REPARSE_ATTRIBUTE == 0);
    if !directory(pack) {
        return Err("not a pack folder".into());
    }
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else { return Err("not a pack-relative path".into()) };
        path.push(part);
        if components.peek().is_none() {
            let file = std::fs::OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(path).map_err(|e| e.to_string())?;
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if metadata.is_file() && metadata.file_attributes() & REPARSE_ATTRIBUTE == 0 {
                return Ok(file);
            }
            return Err("not a regular pack file".into());
        }
        if !directory(&path) {
            return Err("not a pack folder".into());
        }
    }
    Err("empty pack-relative path".into())
}

#[cfg(not(any(unix, windows)))]
fn open_pack_entry(_: &Path, _: &Path) -> Result<File, String> {
    Err("local proofing packs are unavailable on this target".into())
}

pub(crate) fn read_pack_path(pack: &Path, relative: &Path, cap: u64) -> Result<Vec<u8>, String> {
    open_pack_entry(pack, relative).and_then(|file| read_file(file, cap)).map_err(|error| format!("{}: {error}", relative.display()))
}

pub(super) fn is_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}
