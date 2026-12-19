//! Skaf Docs support for Word documents.

/// Lowercase file extensions, including legacy and OpenDocument formats.
pub const EXTENSIONS: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf",
];

#[cfg(target_os = "macos")]
pub mod macos;
