//! Browser callers supply bytes. Host paths are unavailable on this target.
use super::{Document, ExportOptions, FileCheckError, FileStamp, Opened, Path, Region, wasm_read_file_fallback};
pub fn is_empty_file(_: &Path) -> bool {
    false
}
pub(crate) fn canonical(_: &Path) -> Option<std::path::PathBuf> {
    None
}
pub fn file_stamp(_: &Path) -> Option<FileStamp> {
    None
}
pub fn read_regular_file(_: &Path, _: u64) -> Option<Vec<u8>> {
    None
}
pub use super::wasm_read_file_fallback as read_file;
pub use read_regular_file as read_regular_file_within;
pub fn read_file_capped(path: &str, _: u64, _: &str) -> Result<Vec<u8>, String> {
    wasm_read_file_fallback(path)
}
pub fn read_file_head(path: &str, _: u64) -> Result<Vec<u8>, String> {
    wasm_read_file_fallback(path)
}
pub fn check_regular_file_setting(path: &Path, _: u64, _: &str) -> Result<(), FileCheckError> {
    Err(FileCheckError::new(super::FileCheckKind::Access, browser_open(path)))
}
pub fn open_path_in(path: &Path, key: Option<&str>, region: &Region) -> Opened {
    open_path_with_region(path, key, Some(region))
}

pub(super) fn open_path_with_region(path: &Path, _: Option<&str>, _: Option<&Region>) -> Opened {
    Err(browser_open(path))
}
fn browser_open(path: &Path) -> String {
    format!("Select {} with the file picker. Local files are opened through the browser on the web", path.display())
}
fn browser(path: &str) -> String {
    format!("Use the browser to download {path}")
}
pub fn write_export(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    write_file(path.to_str().unwrap_or_default(), bytes)
}
pub fn write_file(path: &str, _: &[u8]) -> Result<(), String> {
    Err(browser(path))
}
pub(crate) fn write_dictionary_file(path: &str, _: &[u8], _: Option<FileStamp>) -> Result<(), String> {
    Err(browser(path))
}
pub fn write_file_beside_open(path: &str, _: &[u8], _: &[std::path::PathBuf]) -> Result<(), String> {
    Err(browser(path))
}
pub fn save_path_with(file: &Path, _: &Document, _: Option<&str>, _: &ExportOptions) -> Result<(), String> {
    Err(browser(&file.to_string_lossy()))
}

pub fn save_path_checked(file: &Path, _: &Document, _: Option<&str>, _: &ExportOptions, _: Option<FileStamp>) -> Result<FileStamp, String> {
    Err(browser(&file.to_string_lossy()))
}
pub(crate) fn save_path_checked_for_document(
    file: &Path,
    book: &Document,
    key: Option<&str>,
    opts: &ExportOptions,
    prior: Option<FileStamp>,
    _: bool,
) -> Result<FileStamp, String> {
    save_path_checked(file, book, key, opts, prior)
}
pub fn save_text_path_checked(file: &Path, _: &str, _: Option<FileStamp>) -> Result<FileStamp, String> {
    Err(browser(&file.to_string_lossy()))
}
pub(crate) fn save_text_path_checked_for_document(file: &Path, value: &str, prior: Option<FileStamp>, _: bool) -> Result<FileStamp, String> {
    save_text_path_checked(file, value, prior)
}
pub(crate) fn save_pdf_with_font_notices(
    file: &Path,
    _: &Document,
    _: &ExportOptions,
    _: Option<FileStamp>,
) -> Result<(FileStamp, Vec<(&'static str, String)>), String> {
    Err(browser(&file.to_string_lossy()))
}
