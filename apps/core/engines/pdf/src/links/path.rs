//! Lexical resolution of a local PDF file specification. Nothing here opens a path.

use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf},
};

/// Why a document file specification could not identify a local path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemotePathRefusal {
    Url,
    Network,
    Device,
    Invalid,
}

impl std::fmt::Display for RemotePathRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Url => "the link is not a file path",
            Self::Network => "the path is on another computer",
            Self::Device => "the path names a device, not a file",
            Self::Invalid => "the path is not valid",
        })
    }
}

use super::RemoteDocumentPathError::{self, MissingSourcePath, NotLocal};
use RemotePathRefusal::{Device, Invalid, Network};

fn reserved_device(name: &str) -> bool {
    let stem = name.split(['.', ':']).next().unwrap_or_default().trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].iter().any(|x| stem.eq_ignore_ascii_case(x)) {
        return true;
    }
    let Some(prefix) = stem.get(..3) else {
        return false;
    };
    (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!(stem.get(3..), Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

fn namespace_error(path: &str) -> Option<RemotePathRefusal> {
    if path.starts_with("/??/") || path.starts_with("//./") || path.starts_with("//?/") {
        Some(Device)
    } else if path.starts_with("//") {
        Some(Network)
    } else {
        None
    }
}

pub(super) fn is_absolute(raw: &str) -> bool {
    Path::new(raw).is_absolute() || (!cfg!(windows) && raw.starts_with('\\'))
}

pub(super) fn resolve(source: Option<&Path>, raw: &str) -> Result<PathBuf, RemoteDocumentPathError> {
    // A PDF can be carried between operating systems. Both separators in its
    // file specification have the same meaning, regardless of the host.
    let spelling = if raw.contains('\\') { Cow::Owned(raw.replace('\\', "/")) } else { Cow::Borrowed(raw) };
    if let Some(reason) = namespace_error(&spelling) {
        return Err(NotLocal(reason));
    }
    if !cfg!(windows) && spelling.get(..2).is_some_and(|head| head.as_bytes()[0].is_ascii_alphabetic() && head.ends_with(':')) {
        // This is a drive-qualified Windows spelling, rather than a Unix file.
        return if source.is_some_and(Path::is_absolute) { Err(NotLocal(Invalid)) } else { Err(MissingSourcePath) };
    }

    let raw_path = Path::new(spelling.as_ref());
    let mut components = raw_path.components().peekable();
    let prefix = components.next_if(|part| matches!(part, Component::Prefix(_)));
    let rooted = components.next_if_eq(&Component::RootDir).is_some();

    for component in components.clone() {
        if let Component::Normal(name) = component {
            let name = name.to_str().ok_or(NotLocal(Invalid))?;
            if name.trim().is_empty() {
                return Err(NotLocal(Invalid));
            }
            if reserved_device(name) {
                return Err(NotLocal(Device));
            }
            if cfg!(windows) && (name.contains([':', '<', '>', '"', '|', '?', '*']) || matches!(name.trim_end_matches(' '), "." | "..")) {
                return Err(NotLocal(Invalid));
            }
        }
    }

    let mut absolute = match (prefix, rooted) {
        (prefix, true) if !cfg!(windows) || prefix.is_some() => {
            let mut path = PathBuf::new();
            if let Some(prefix) = prefix {
                path.push(prefix.as_os_str());
            }
            path.push(std::path::MAIN_SEPARATOR_STR);
            path
        }
        (prefix, rooted) => {
            let source = source.filter(|path| path.is_absolute()).ok_or(MissingSourcePath)?;
            check_source(source)?;
            if let Some(prefix) = prefix
                && local_drive(source.components().next()) != local_drive(Some(prefix))
            {
                return Err(MissingSourcePath);
            }
            if rooted {
                source.ancestors().last().ok_or(NotLocal(Invalid))?.to_path_buf()
            } else {
                let mut path = PathBuf::new();
                let folder = source.parent().unwrap_or(source);
                append(&mut path, folder.components())?;
                path
            }
        }
    };
    append(&mut absolute, components)?;
    Ok(absolute)
}

#[cfg(windows)]
fn local_drive(component: Option<Component<'_>>) -> Option<u8> {
    use std::path::Prefix;
    match component {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => Some(drive.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(not(windows))]
fn local_drive(_component: Option<Component<'_>>) -> Option<u8> {
    None
}

#[cfg(windows)]
fn check_source(source: &Path) -> Result<(), RemoteDocumentPathError> {
    use std::path::Prefix;
    if local_drive(source.components().next()).is_some() {
        return Ok(());
    }
    let reason = match source.components().next() {
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) => Network,
        _ => Device,
    };
    Err(NotLocal(reason))
}

#[cfg(not(windows))]
fn check_source(source: &Path) -> Result<(), RemoteDocumentPathError> {
    if source.as_os_str().as_encoded_bytes().starts_with(b"//") { Err(NotLocal(Network)) } else { Ok(()) }
}

fn append<'a>(path: &mut PathBuf, components: impl Iterator<Item = Component<'a>>) -> Result<(), RemoteDocumentPathError> {
    for part in components {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !path.pop() {
                    return Err(NotLocal(Invalid));
                }
            }
            _ => path.push(part.as_os_str()),
        }
    }
    Ok(())
}
