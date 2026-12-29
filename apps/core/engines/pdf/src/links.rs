//! Validation and resolution of links embedded in documents.

mod path;

pub use path::RemotePathRefusal;

use platform::document_links::hides_text;
pub use platform::document_links::{BlockedLink, DOCUMENT_SCHEMES, HostDisplay, MAX_DOCUMENT_URL, display_host, document_url, host};
use std::path::{Path, PathBuf};

/// Maximum decoded GoToR file-spec size retained by inspection and accepted by the resolver.
pub const MAX_REMOTE_DOCUMENT_PATH_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteDocumentPathError {
    Empty,
    TooLong,
    Hidden,
    /// A URL, a network or device path, or a path that climbs above its root.
    NotLocal(RemotePathRefusal),
    MissingSourcePath,
    /// The target doesn't end in `.pdf`.
    NotPdf,
    /// The target is a directory, device, FIFO or socket rather than a regular file.
    NotAFile,
    /// The target is larger than [`MAX_REMOTE_DOCUMENT_BYTES`].
    TooLarge,
    /// The target couldn't be read.
    Read(String),
}

impl std::fmt::Display for RemoteDocumentPathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("the file specification is empty"),
            Self::TooLong => f.write_str("the file specification is too long"),
            Self::Hidden => f.write_str("the file specification contains hidden or control characters"),
            Self::NotLocal(r) => write!(f, "only local document paths are supported: {r}"),
            Self::MissingSourcePath => f.write_str("a relative link needs a source document path"),
            Self::NotPdf => f.write_str("the linked file is not a .pdf file"),
            Self::NotAFile => f.write_str("the linked path is not a regular file"),
            Self::TooLarge => f.write_str("the linked file is too large to open"),
            Self::Read(e) => write!(f, "the linked file couldn't be read: {e}"),
        }
    }
}

/// Whether the original GoToR file specification names an absolute path.
/// A leading backslash also specifies the root on Unix for PDF links.
/// Check this before resolving relative paths against the source document. This does no I/O;
/// the resolver must still reject URL/network paths and malformed file specifications.
pub fn remote_document_path_is_absolute(raw: &str) -> bool {
    path::is_absolute(raw)
}

/// Resolve a PDF remote-Go-To file specification to a local path without opening it.
/// Relative paths are based on the source document, which should be an absolute path; an
/// in-memory source has no fallback to CWD. URLs (including `file:`), network and device paths are
/// refused.
pub fn resolve_remote_document_path(source: Option<&Path>, raw: &str) -> Result<PathBuf, RemoteDocumentPathError> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err(RemoteDocumentPathError::Empty);
    }
    if raw.len() > MAX_REMOTE_DOCUMENT_PATH_BYTES {
        return Err(RemoteDocumentPathError::TooLong);
    }
    if raw.chars().any(hides_text) {
        return Err(RemoteDocumentPathError::Hidden);
    }
    // A GoToR file specification is a path, not a URL: any scheme of two or more characters is
    // refused (one letter is a drive), `file:` and names such as `custom:target.pdf` included.
    if let Some((scheme, _)) = raw.split_once(':') {
        let is_scheme = scheme.len() > 1
            && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if is_scheme {
            return Err(RemoteDocumentPathError::NotLocal(RemotePathRefusal::Url));
        }
    }
    path::resolve(source, raw)
}

/// Largest linked PDF a GoToR link may open, shared with direct file opens.
pub const MAX_REMOTE_DOCUMENT_BYTES: u64 = crate::input::MAX_INPUT_BYTES;

/// Read the PDF a GoToR link resolved to. The path comes from an untrusted document, so only a
/// regular `.pdf` file of at most [`MAX_REMOTE_DOCUMENT_BYTES`] is read: a directory, a device such
/// as `/dev/zero` or a FIFO is refused before it is opened, and a file that grows past the cap
/// while it is read is refused too.
pub fn read_remote_document(path: &Path) -> Result<Vec<u8>, RemoteDocumentPathError> {
    let is_pdf = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !is_pdf {
        return Err(RemoteDocumentPathError::NotPdf);
    }
    crate::input::read(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::InvalidInput => RemoteDocumentPathError::NotAFile,
        std::io::ErrorKind::FileTooLarge => RemoteDocumentPathError::TooLarge,
        _ => RemoteDocumentPathError::Read(error.to_string()),
    })
}

#[cfg(test)]
mod tests;
