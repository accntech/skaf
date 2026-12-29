//! Connect Docs file operations to the shared desktop window.
use crate::{Editor, file_picker, outputs};
use anyhow::Result;
use gpui::{App, Context, PathPromptOptions, Task, Window};
use skaf_docs::{Session, mail::MergeState};
use skaf_docs_ui::files::{FileHost, FileTypes};
use skaf_pdf_engine::print::spool::{Paper, printer_papers, printer_queues};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

impl FileHost for Editor {
    fn choose(
        window: &Window,
        cx: &App,
        options: PathPromptOptions,
        types: Option<FileTypes>,
    ) -> Task<Result<Option<Vec<PathBuf>>>> {
        file_picker::choose(
            window,
            cx,
            options,
            types.map(|types| match types {
                FileTypes::Docs => {
                    file_picker::FileTypes::Office(skaf_pdf_engine::OfficeKind::Docs)
                }
                FileTypes::Images => file_picker::FileTypes::Images,
                FileTypes::Recipients => file_picker::FileTypes::Recipients,
            }),
        )
    }

    fn export_copy(
        &self,
        name: String,
        source: Option<&Path>,
        export: impl FnOnce() -> Result<Vec<u8>> + Send + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_export_copy(name, source, move || Ok((export()?, 0)), w, cx);
    }

    fn open_files(&self) -> Vec<PathBuf> {
        self.workspace
            .primary
            .session
            .docs()
            .iter()
            .filter_map(|document| document.path.as_deref())
            .map(PathBuf::from)
            .collect()
    }

    fn save_pdfs(
        folder: &Path,
        template_name: &str,
        template: &Session,
        source: &MergeState,
        matches: &HashMap<String, usize>,
        included: &[bool],
        open_files: &[PathBuf],
    ) -> Result<usize> {
        outputs::autofill::save_pdfs(
            folder,
            template_name,
            template,
            source,
            matches,
            included,
            open_files,
        )
    }

    fn printer_papers() -> Vec<(String, f32, f32)> {
        let queues = printer_queues();
        let Some(printer) = queues
            .iter()
            .find(|printer| printer.default)
            .or(queues.first())
        else {
            return Vec::new();
        };
        printer_papers(&printer.name)
            .into_iter()
            .filter_map(page_size)
            .collect()
    }

    fn name(path: &Path) -> String {
        crate::document::name(path)
    }
}

fn page_size((name, (width, height)): Paper) -> Option<(String, f32, f32)> {
    let (width, height) = (width as f32, height as f32);
    let name = name.trim();
    if name.is_empty()
        || name.chars().any(char::is_control)
        || [width, height]
            .into_iter()
            .any(|side| !side.is_finite() || side <= 0.)
    {
        return None;
    }
    Some((name.into(), width.min(height), width.max(height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printer_paper_uses_portrait_dimensions_in_points() {
        assert_eq!(
            page_size(("  8.5 × 13  ".into(), (936., 612.))),
            Some(("8.5 × 13".into(), 612., 936.))
        );
    }

    #[test]
    fn printer_paper_rejects_unusable_records() {
        for (name, size) in [
            ("", (72., 144.)),
            ("Bad\nName", (72., 144.)),
            ("Paper", (0., 144.)),
            ("Paper", (72., -1.)),
            ("Paper", (f64::NAN, 144.)),
            ("Paper", (72., f64::MAX)),
        ] {
            assert!(page_size((name.into(), size)).is_none());
        }
    }
}
