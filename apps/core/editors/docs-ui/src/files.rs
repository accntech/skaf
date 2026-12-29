//! File operations supplied by the window hosting the Docs editor.
use anyhow::Result;
use gpui::{App, Context, PathPromptOptions, Task, Window};
use skaf_docs::{Session, mail::MergeState};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub use desktop_shell::file_picker::{choose_folder, confirm_replace, save};

/// The file formats that Docs requests from the native picker.
#[derive(Clone, Copy)]
pub enum FileTypes {
    Docs,
    Images,
    Recipients,
}

pub trait FileHost: Sized + 'static {
    fn choose(
        window: &Window,
        cx: &App,
        options: PathPromptOptions,
        types: Option<FileTypes>,
    ) -> Task<Result<Option<Vec<PathBuf>>>>;

    fn export_copy(
        &self,
        name: String,
        source: Option<&Path>,
        export: impl FnOnce() -> Result<Vec<u8>> + Send + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    );

    fn open_files(&self) -> Vec<PathBuf>;

    fn save_pdfs(
        folder: &Path,
        template_name: &str,
        template: &Session,
        source: &MergeState,
        matches: &HashMap<String, usize>,
        included: &[bool],
        open_files: &[PathBuf],
    ) -> Result<usize>;

    /// Read the default printer's media catalog. Call from a background task.
    fn printer_papers() -> Vec<(String, f32, f32)>;

    fn name(path: &Path) -> String;
}
