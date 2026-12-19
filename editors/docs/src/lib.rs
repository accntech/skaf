//! Skaf Docs support for Word documents.

/// Lowercase file extensions, including legacy and OpenDocument formats.
pub const EXTENSIONS: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf",
];

#[cfg(target_os = "macos")]
pub mod macos;

pub mod live;
pub mod mail;
mod pdf;
mod replies;
mod storage;
mod strict;
pub use storage::Storage;
pub use wordcraft_engine::{Selection, Session, doc, layout, render};
