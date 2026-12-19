//! Word-specific parts of the macOS PDF export script used by Combine Files.

pub const BUNDLE_ID: &str = "com.microsoft.Word";
pub const COLLECTION: &str = "documents";
pub const OPEN_AND_SAVE: (&str, &str) = (
    "open inputFile confirm conversions false read only true add to recent files false password document \"\" password template \"\"",
    "save as ownedDoc file name outputPath file format format PDF add to recent files false",
);
