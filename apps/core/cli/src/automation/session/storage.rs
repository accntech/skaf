use std::borrow::Cow;
use std::cell::Cell;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use lopdf::{Document, IncrementalDocument, Object};

use super::{MAX_OPEN_BYTES, SessionDocument, SessionEdit};
use crate::automation::filesystem::Root;
use crate::automation::security::protection;

pub(super) fn output_directory(root: Option<&Root>, path: &Path) -> Result<(), String> {
    if let Some(root) = root {
        return root.create_directories(path);
    }
    fs::create_dir_all(path).map_err(|error| format!("{}: {error}", path.display()))
}

pub(super) fn publish_parts(
    root: Option<&Root>,
    parts: &[crate::automation::document::assembly::Part],
) -> Result<Vec<PathBuf>, String> {
    if parts.iter().map(|part| part.bytes.len()).sum::<usize>() as u64 > MAX_OPEN_BYTES {
        return Err(String::from(
            "combined outputs exceed the session file budget",
        ));
    }
    for part in parts {
        if let Some(root) = root {
            root.check_fresh_output(&part.path)?;
        } else {
            match fs::symlink_metadata(&part.path) {
                Ok(_) => return Err(format!("{} already exists", part.path.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", part.path.display())),
            }
        }
    }
    parts
        .iter()
        .map(|part| write_fresh_output(root, &part.path, &part.bytes))
        .collect()
}

pub(super) fn read_checked(
    root: Option<&Root>,
    path: &Path,
    remaining: &Cell<u64>,
) -> Result<Vec<u8>, String> {
    let (_, bytes) = read_source(root, path, remaining.get())?;
    remaining.set(remaining.get() - bytes.len() as u64);
    Ok(bytes)
}

pub(super) fn read_source(
    root: Option<&Root>,
    path: &Path,
    limit: u64,
) -> Result<(PathBuf, Vec<u8>), String> {
    if let Some(root) = root {
        return root.read(path, limit);
    }
    let explain = |error: std::io::Error| format!("{}: {error}", path.display());
    let metadata = fs::metadata(path).map_err(explain)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!(
            "{}: expected a regular file of at most {limit} bytes",
            path.display()
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(explain)?;
    let metadata = file.metadata().map_err(explain)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!(
            "{}: expected a regular file of at most {limit} bytes",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(explain)?;
    if bytes.len() as u64 > limit {
        return Err(format!("{}: file exceeds {limit} bytes", path.display()));
    }
    Ok((path.to_owned(), bytes))
}

pub(super) fn write_fresh_output(
    root: Option<&Root>,
    path: &Path,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    if let Some(root) = root {
        return root.save_bytes(path, bytes);
    }
    let mut output = staged_file(path)?;
    let explain = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    output.write_all(bytes).map_err(|error| explain(&error))?;
    output
        .persist_noclobber(path)
        .map_err(|error| explain(&error))?;
    Ok(path.to_owned())
}

pub(super) fn filename(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

pub(super) fn document_bytes(
    item: &SessionDocument,
    full: bool,
) -> Result<(Vec<u8>, bool), String> {
    let mut output = Vec::new();
    if let Some(active) = item.protection() {
        if item.restricted() && !item.dirty() && !item.source.is_empty() {
            return Ok((item.source.clone(), false));
        }
        return Ok((protection::encode(&item.pdf, active)?, false));
    }
    if !full
        && !item.encrypted
        && !item.security_changed()
        && !item
            .history
            .iter()
            .any(|change| matches!(change, SessionEdit::Standards(_)))
        && !item.pending_removal()
        && !item.source.is_empty()
    {
        let previous = Document::load_mem(&item.source).map_err(|error| error.to_string())?;
        let only_changed = previous.xref_start != 0
            && previous
                .objects
                .keys()
                .all(|id| item.pdf.objects.contains_key(id));
        if only_changed {
            if !item.dirty() {
                return Ok((item.source.clone(), true));
            }
            let changes = item
                .pdf
                .objects
                .iter()
                .filter(|(id, object)| previous.objects.get(id) != Some(object))
                .map(|(id, object)| (*id, object.clone()))
                .collect();
            let mut writer = IncrementalDocument::create_from(item.source.clone(), previous);
            writer.new_document.max_id = item.pdf.max_id;
            writer.new_document.objects = changes;
            if let Ok(info) = item.pdf.trailer.get(b"Info") {
                writer.new_document.trailer.set("Info", info.clone());
            } else {
                writer.new_document.trailer.set("Info", Object::Null);
            }
            writer
                .save_to(&mut output)
                .map_err(|error| error.to_string())?;
            return Ok((output, true));
        }
    }
    let mut snapshot = item.pdf.clone();
    snapshot.prune_objects();
    snapshot
        .save_to(&mut output)
        .map_err(|error| error.to_string())?;
    Ok((output, false))
}

pub(super) fn write_document(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let explain = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let mut scratch = staged_file(path)?;
    let replace = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            scratch
                .as_file()
                .set_permissions(metadata.permissions())
                .map_err(|error| explain(&error))?;
            true
        }
        Ok(_) => {
            return Err(format!(
                "{}: expected a regular output file",
                path.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(explain(&error)),
    };
    scratch.write_all(bytes).map_err(|error| explain(&error))?;
    scratch
        .as_file()
        .sync_all()
        .map_err(|error| explain(&error))?;
    if replace {
        scratch.persist(path).map_err(|error| explain(&error))?;
    } else {
        scratch
            .persist_noclobber(path)
            .map_err(|error| explain(&error))?;
    }
    Ok(path.to_owned())
}

fn staged_file(path: &Path) -> Result<tempfile::NamedTempFile, String> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::NamedTempFile::new_in(directory)
        .map_err(|error| format!("{}: {error}", path.display()))
}

pub(super) fn access_bytes(item: &SessionDocument) -> Result<Cow<'_, [u8]>, String> {
    item.allow_document_access()?;
    if item.dirty() || item.source.is_empty() {
        Ok(Cow::Owned(document_bytes(item, true)?.0))
    } else {
        Ok(Cow::Borrowed(&item.source))
    }
}
