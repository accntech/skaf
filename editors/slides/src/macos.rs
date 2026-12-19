//! PowerPoint-specific parts of the macOS PDF export script used by Combine Files.

pub const BUNDLE_ID: &str = "com.microsoft.Powerpoint";
pub const COLLECTION: &str = "presentations";
pub const OPEN_AND_SAVE: (&str, &str) = (
    "open inputFile",
    "save ownedDoc in outputFile as save as PDF",
);
