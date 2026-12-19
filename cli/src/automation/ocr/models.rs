use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fmt::Write as _,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[cfg(unix)]
use cap_std::fs::OpenOptionsExt;
use cap_std::{
    ambient_authority,
    fs::{Dir, File, OpenOptions},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::automation::filesystem::Root;

const MANIFEST: &str = "skaf-ocr-model.txt";
const MAX_MANIFEST: u64 = 128 * 1024;
const MAX_FILE: u64 = 1 << 30;
const MAX_HASH_BYTES: u64 = 4 << 30;
const MAX_SCAN_ENTRIES: usize = 32_768;

pub(crate) fn schema() -> Value {
    json!({"folder":{"type":"string"},"verify":{"type":"boolean"}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    folder: Option<PathBuf>,
    verify: Option<bool>,
}

pub(crate) fn list(args: Value, root: Option<&Root>, roots: Vec<PathBuf>) -> Result<Value, String> {
    let args: Args = serde_json::from_value(args).map_err(|error| error.to_string())?;
    let explicit = args.folder.is_some();
    let candidates = args.folder.map_or_else(
        || {
            roots
                .into_iter()
                .map(|root| root.join("ocr-addons"))
                .collect()
        },
        |folder| vec![folder],
    );
    let mut scan = Scan {
        verify: args.verify.unwrap_or(true),
        confinement: root,
        outside: 0,
        remaining_bytes: MAX_HASH_BYTES,
        remaining_entries: MAX_SCAN_ENTRIES,
        models: Vec::new(),
        names: BTreeMap::new(),
        manifest_files: BTreeSet::new(),
        notes: Vec::new(),
        shadowed: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    let mut selected = Vec::new();
    for folder in candidates {
        match scan_root(&folder, root) {
            Ok((dir, display)) => {
                if seen.insert(display.clone()) {
                    scan.visit(&dir, &display, &display, 0);
                    selected.push(display);
                }
            }
            Err(RootError::Outside) if explicit => {
                let allowed = root.ok_or("OCR model folder cannot be read")?;
                return Err(format!(
                    "{} is outside the allowed directory {}",
                    folder.display(),
                    allowed.display_path().display()
                ));
            }
            Err(RootError::Outside) => scan.outside += 1,
            Err(RootError::Missing(display)) if explicit => {
                scan.notes.push(format!(
                    "could not find the OCR directory {}",
                    display.display()
                ));
                selected.push(display);
            }
            Err(RootError::Missing(_)) => {}
            Err(RootError::Inaccessible(display, error)) => {
                scan.notes
                    .push(format!("skipped {}: {error}", display.display()));
                if explicit {
                    selected.push(display);
                }
            }
        }
    }
    Ok(
        json!({"roots":selected,"models":scan.models,"notes":scan.notes,"outside":scan.outside,"shadowed":scan.shadowed}),
    )
}

enum RootError {
    Outside,
    Missing(PathBuf),
    Inaccessible(PathBuf, io::Error),
}

fn scan_root(path: &Path, root: Option<&Root>) -> Result<(Dir, PathBuf), RootError> {
    let error_at = |display: PathBuf, error: io::Error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => RootError::Missing(display),
        _ => RootError::Inaccessible(display, error),
    };
    if let Some(root) = root {
        let (base, relative) = root.scanner_base(path).map_err(|_| RootError::Outside)?;
        let initial = root.display_path().join(&relative);
        let resolved = base.canonicalize(&relative).map_err(|error| {
            if error.kind() == io::ErrorKind::PermissionDenied
                && relative.components().any(|c| c == Component::ParentDir)
            {
                RootError::Outside
            } else {
                error_at(initial, error)
            }
        })?;
        let display = root.display_path().join(&resolved);
        let mut directory = base;
        for part in resolved.components() {
            if let Component::Normal(name) = part {
                directory =
                    open_dir(&directory, name).map_err(|error| error_at(display.clone(), error))?;
            }
        }
        Ok((directory, display))
    } else {
        let dir = Dir::open_ambient_dir(path, ambient_authority())
            .map_err(|error| error_at(path.to_owned(), error))?;
        Ok((dir, path.to_owned()))
    }
}

fn open_dir(base: &Dir, name: &OsStr) -> io::Result<Dir> {
    #[cfg(unix)]
    {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_NONBLOCK);
        base.open_with(name, &options)
            .map(|file| Dir::from_std_file(file.into_std()))
    }
    #[cfg(not(unix))]
    {
        if !base.symlink_metadata(name)?.is_dir() {
            return Err(io::Error::from(io::ErrorKind::NotADirectory));
        }
        base.open_dir(name)
    }
}

fn plain_file(base: &Dir, name: &OsStr) -> io::Result<File> {
    let invalid =
        || io::Error::other("not a plain file in the add-on folder (links are not followed)");
    if !base.symlink_metadata(name)?.is_file() {
        return Err(invalid());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = base.open_with(name, &options)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

struct Scan<'a> {
    verify: bool,
    confinement: Option<&'a Root>,
    outside: usize,
    remaining_bytes: u64,
    remaining_entries: usize,
    models: Vec<Value>,
    names: BTreeMap<String, PathBuf>,
    manifest_files: BTreeSet<PathBuf>,
    notes: Vec<String>,
    shadowed: Vec<Value>,
}

impl Scan<'_> {
    fn points_outside(&self, path: &Path) -> bool {
        let Some(root) = self.confinement else {
            return false;
        };
        let Ok((base, relative)) = root.scanner_base(path) else {
            return true;
        };
        base.canonicalize(relative)
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
    }

    fn visit(&mut self, directory: &Dir, path: &Path, root: &Path, depth: usize) {
        let manifest_path = path.join(MANIFEST);
        let manifest = match plain_file(directory, OsStr::new(MANIFEST)) {
            Ok(file) => match read_manifest(file).and_then(|text| parse(&text)) {
                Ok(value) => Some(value),
                Err(error) => {
                    self.notes
                        .push(format!("skipped {}: {error}", manifest_path.display()));
                    None
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (depth == 1 && path.file_name() == Some(OsStr::new("ocrs"))).then(|| Manifest {
                    name: "ocrs".into(),
                    engine: "ocrs".into(),
                    ..Manifest::default()
                })
            }
            Err(error) => {
                self.notes
                    .push(format!("skipped {}: {error}", manifest_path.display()));
                None
            }
        };
        if let Some(manifest) = manifest {
            self.record(manifest, directory, path, root);
        }
        if depth >= 3 || self.remaining_entries == 0 {
            return;
        }
        let entries = match directory.entries() {
            Ok(entries) => entries,
            Err(error) => {
                self.notes
                    .push(format!("skipped {}: {error}", path.display()));
                return;
            }
        };
        let available = self.remaining_entries;
        let mut children: Vec<_> = entries.take(available + 1).collect();
        if children.len() > available {
            self.remaining_entries = 0;
            self.notes.push(format!(
                "skipped {}: directory scan exceeds {MAX_SCAN_ENTRIES} entries",
                path.display()
            ));
            return;
        }
        self.remaining_entries -= children.len();
        children.sort_by_key(|entry| entry.as_ref().ok().map(|entry| entry.file_name()));
        for child in children {
            match child {
                Ok(child) => {
                    let name = child.file_name();
                    let child_path = path.join(&name);
                    match child.file_type() {
                        Ok(kind) if kind.is_dir() => match open_dir(directory, &name) {
                            Ok(dir) => self.visit(&dir, &child_path, root, depth + 1),
                            Err(error) => self
                                .notes
                                .push(format!("skipped {}: {error}", child_path.display())),
                        },
                        Ok(kind)
                            if kind.is_symlink()
                                && name != MANIFEST
                                && !self.manifest_files.contains(&child_path) =>
                        {
                            if self.points_outside(&child_path) {
                                self.outside += 1;
                            } else {
                                self.notes.push(format!(
                                    "ignoring symbolic link {}",
                                    child_path.display()
                                ));
                            }
                        }
                        Ok(_) => {}
                        Err(error) => self
                            .notes
                            .push(format!("skipped {}: {error}", child_path.display())),
                    }
                }
                Err(error) => self
                    .notes
                    .push(format!("skipped {}: {error}", path.display())),
            }
            if self.remaining_entries == 0 {
                break;
            }
        }
    }

    fn record(&mut self, info: Manifest, directory: &Dir, path: &Path, root: &Path) {
        self.manifest_files
            .extend(info.files.iter().map(|(file, _)| path.join(file)));
        if !info.unknown.is_empty() {
            self.notes.push(format!(
                "{} has unrecognized manifest entries ({})",
                path.display(),
                info.unknown.join(", ")
            ));
        }
        if let Some(first) = self.names.get(&info.name) {
            self.shadowed
                .push(json!({"name":info.name,"folder":path,"shadowed_by":first}));
            return;
        }
        self.names.insert(info.name.clone(), path.to_owned());
        let verification = if info.files.is_empty() {
            Err("No SHA-256 checksums appear in the model manifest".into())
        } else if self.verify {
            info.files.iter().try_for_each(|(name, expected)| {
                let full = path.join(name);
                if self.points_outside(&full) {
                    return Err(format!(
                        "{} resolves outside the permitted model directories",
                        full.display()
                    ));
                }
                self.verify_file(directory, Path::new(name), expected)
                    .map_err(|error| format!("{}: {error}", full.display()))
            })
        } else {
            Err("verification was not requested".into())
        };
        let mut output = json!({"name":info.name,"engine":info.engine,"label":info.label,"languages":info.languages,
            "version":info.version,"licence":info.licence,"folder":path,"root":root,
            "listed_files":info.files.len(),"verified":verification.is_ok()});
        if let Err(reason) = verification {
            output["unverified"] = json!(reason);
        }
        self.models.push(output);
    }

    fn verify_file(&mut self, directory: &Dir, path: &Path, expected: &str) -> Result<(), String> {
        let mut directory = directory.try_clone().map_err(|error| error.to_string())?;
        let mut parts = path.components().peekable();
        let mut prefix = PathBuf::new();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err("invalid manifest file name".into());
            };
            prefix.push(name);
            if parts.peek().is_none() {
                let mut file = plain_file(&directory, name).map_err(|error| error.to_string())?;
                let length = file.metadata().map_err(|error| error.to_string())?.len();
                if length > MAX_FILE {
                    return Err("file exceeds 1 GiB verification limit".into());
                }
                if length > self.remaining_bytes {
                    return Err("total SHA-256 checks exceed 4 GiB".into());
                }
                let mut hasher = Sha256::new();
                let mut buffer = [0u8; 64 * 1024];
                let max = MAX_FILE.min(self.remaining_bytes);
                let mut remaining = max;
                loop {
                    let limit = buffer.len().min(remaining.saturating_add(1) as usize);
                    let count = file
                        .read(&mut buffer[..limit])
                        .map_err(|error| error.to_string())?;
                    if count == 0 {
                        break;
                    }
                    if count as u64 > remaining {
                        self.remaining_bytes = self.remaining_bytes.saturating_sub(count as u64);
                        return Err("file grew past the verification limit".into());
                    }
                    remaining -= count as u64;
                    self.remaining_bytes -= count as u64;
                    hasher.update(&buffer[..count]);
                }
                let mut actual = String::with_capacity(64);
                for byte in hasher.finalize() {
                    let _ = write!(actual, "{byte:02x}");
                }
                return if actual == expected {
                    Ok(())
                } else {
                    Err(format!("SHA-256 is {actual}, the manifest says {expected}"))
                };
            }
            directory = open_dir(&directory, name).map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    format!("{}: {error}", prefix.display())
                } else {
                    "not a plain file in the add-on folder (links are not followed)".into()
                }
            })?;
        }
        Err("empty manifest file name".into())
    }
}

fn read_manifest(file: File) -> Result<String, String> {
    let mut data = Vec::new();
    file.take(MAX_MANIFEST + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_MANIFEST {
        return Err(format!("manifest exceeds {MAX_MANIFEST} bytes"));
    }
    String::from_utf8(data).map_err(|error| error.to_string())
}

#[derive(Default)]
struct Manifest {
    name: String,
    engine: String,
    label: Option<String>,
    languages: Vec<String>,
    version: Option<String>,
    licence: Option<String>,
    files: Vec<(String, String)>,
    unknown: Vec<String>,
}

fn valid_model_path(name: &str) -> bool {
    name.len() <= 1024
        && !name.contains(['\\', ':', '\0'])
        && name.split('/').all(|part| {
            if part.is_empty()
                || matches!(part, "." | "..")
                || part.ends_with(['.', ' '])
                || part.chars().any(char::is_control)
            {
                return false;
            }
            let name = part
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            !matches!(
                name.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !matches!(
                name.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
        })
}

fn parse(text: &str) -> Result<Manifest, String> {
    let mut output = Manifest::default();
    let mut seen = BTreeSet::new();
    let mut files = BTreeSet::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let error = |reason: String| format!("line {}: {reason}", index + 1);
        let (key, value) = line.split_once('=').ok_or_else(|| {
            error(format!(
                "expected an assignment in the manifest, got {line:?}"
            ))
        })?;
        let key = match key.trim() {
            "license" => "licence",
            key => key,
        };
        let value = value.trim();
        if matches!(
            key,
            "name" | "engine" | "label" | "languages" | "version" | "licence"
        ) && !seen.insert(key)
        {
            return Err(error(format!("{key} is set twice")));
        }
        if value.is_empty() {
            return Err(error(format!("{key} has no value")));
        }
        match key {
            "name" => {
                if value.len() > 64
                    || !value.as_bytes()[0].is_ascii_alphanumeric()
                    || !value
                        .bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'_' | b'-'))
                {
                    return Err(error(format!(
                        "name is {value:?}; use 1-64 letters, digits, `.`, `_` or `-`, starting with a letter or digit"
                    )));
                }
                output.name = value.into();
            }
            "engine" => {
                if value.len() > 32
                    || !value.bytes().all(|ch| {
                        ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, b'_' | b'-')
                    })
                {
                    return Err(error(format!(
                        "engine is {value:?}; use 1-32 lower-case letters, digits, `_` or `-`"
                    )));
                }
                output.engine = value.into();
            }
            "label" => output.label = Some(value.into()),
            "languages" => {
                output.languages = value
                    .split(|ch: char| ch.is_whitespace() || ch == ',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
            "version" => output.version = Some(value.into()),
            "licence" => output.licence = Some(value.into()),
            "sha256" => {
                let (file, digest) = value.rsplit_once(char::is_whitespace).ok_or_else(|| {
                    error(format!(
                        "expected a file name and hexadecimal digest, got {value:?}"
                    ))
                })?;
                let file = file.trim_end();
                if !valid_model_path(file) {
                    return Err(error(format!(
                        "sha256 file {file:?} must be a relative path inside the add-on folder, `/`-separated, with no device names"
                    )));
                }
                if digest.len() != 64 || !digest.bytes().all(|ch| ch.is_ascii_hexdigit()) {
                    return Err(error(format!(
                        "sha256 for {file:?}: {digest:?} is not 64 hex digits"
                    )));
                }
                if !files.insert(file) {
                    return Err(error(format!("duplicate SHA-256 entry for {file:?}")));
                }
                output
                    .files
                    .push((file.into(), digest.to_ascii_lowercase()));
            }
            _ => output.unknown.push(key.into()),
        }
    }
    if output.name.is_empty() {
        return Err("the manifest has no `name` line".into());
    }
    if output.engine.is_empty() {
        return Err("the manifest has no `engine` line".into());
    }
    Ok(output)
}
