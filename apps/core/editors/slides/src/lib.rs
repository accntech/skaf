//! Skaf Slides support for PowerPoint presentations.

/// Lowercase file extensions, including legacy and OpenDocument formats.
pub const EXTENSIONS: &[&str] = &[
    "ppt", "pptx", "pptm", "pot", "potx", "potm", "pps", "ppsx", "ppsm", "odp", "otp",
];

#[cfg(target_os = "macos")]
pub mod macos;
