//! Skaf Sheets support for Excel workbooks.

/// Lowercase file extensions, including legacy and OpenDocument formats.
pub const EXTENSIONS: &[&str] = &["xls", "xlsx", "xlsm", "xlt", "xltx", "xltm", "ods", "ots"];

#[cfg(target_os = "macos")]
pub mod macos;
