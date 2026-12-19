//! Excel-specific parts of the macOS PDF export script used by Combine Files.

pub const BUNDLE_ID: &str = "com.microsoft.Excel";
pub const COLLECTION: &str = "workbooks";
pub const OPEN_AND_SAVE: (&str, &str) = (
    "open workbook workbook file name inputFile update links do not update links read only true password \"\" write reserved password \"\" ignore read only recommended true editable true add to mru false",
    include_str!("excel.applescript"),
);
