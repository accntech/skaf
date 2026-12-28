use anyhow::{Result, bail};
use gpui::{App, PathPromptOptions, Task, Window};
use skaf_pdf_engine::{CONVERTIBLE, IMAGE_EXTENSIONS, OFFICE_EXTENSIONS, OfficeKind};
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;

const CHOOSE_FOLDER: &str = "Choose folder";

#[derive(Clone, Copy)]
pub(crate) enum FileTypes {
    Images,
    Recipients,
    Documents,
    Pdfs,
    Office(OfficeKind),
}

pub(crate) fn open_format(format: ::ui::home::Format) -> (&'static str, FileTypes) {
    use ::ui::home::Format;
    match format {
        Format::Pdf => ("Open PDF", FileTypes::Pdfs),
        Format::Docs => ("Open Word document", FileTypes::Office(OfficeKind::Docs)),
        Format::Sheets => (
            "Open Excel workbook as PDF",
            FileTypes::Office(OfficeKind::Sheets),
        ),
        Format::Slides => (
            "Open PowerPoint presentation as PDF",
            FileTypes::Office(OfficeKind::Slides),
        ),
    }
}

impl FileTypes {
    fn filter(self) -> (&'static str, Vec<&'static str>) {
        match self {
            Self::Recipients => ("Spreadsheets and CSV files", vec!["xlsx", "csv"]),
            Self::Images => ("Supported images", IMAGE_EXTENSIONS.to_vec()),
            Self::Documents => (
                "Supported files",
                ["pdf"]
                    .into_iter()
                    .chain(CONVERTIBLE)
                    .chain(OFFICE_EXTENSIONS.iter().copied())
                    .collect(),
            ),
            Self::Pdfs => ("PDF files", vec!["pdf"]),
            Self::Office(kind) => {
                let label = match kind {
                    OfficeKind::Docs => "Word documents",
                    OfficeKind::Sheets => "Excel workbooks",
                    OfficeKind::Slides => "PowerPoint presentations",
                };
                (label, kind.extensions().to_vec())
            }
        }
    }
}

pub(crate) fn choose(
    window: &Window,
    cx: &App,
    options: PathPromptOptions,
    types: Option<FileTypes>,
) -> Task<Result<Option<Vec<PathBuf>>>> {
    let filter = types.map(FileTypes::filter);
    // Headless GPUI tests supply a simulated dialog response.
    let Some((label, extensions)) = filter.as_ref().filter(|_| !cx.is_test()) else {
        let answer = cx.prompt_for_paths(options);
        return cx.spawn(async move |_| validate(answer.await.unwrap_or(Ok(None))?, filter));
    };
    let dialog = rfd::AsyncFileDialog::new()
        .set_parent(window)
        .set_title(options.prompt.as_deref().unwrap_or("Open"));
    #[cfg(target_os = "linux")]
    let dialog = dialog.add_filter(*label, &portal_patterns(extensions));
    #[cfg(not(target_os = "linux"))]
    let dialog = dialog.add_filter(*label, extensions);

    let multiple = options.multiple;
    cx.spawn(async move |_| {
        let files = if multiple {
            dialog.pick_files().await
        } else {
            dialog.pick_file().await.map(|file| vec![file])
        };
        validate(
            files.map(|files| files.into_iter().map(Into::into).collect()),
            filter,
        )
    })
}

pub(crate) fn save(
    _window: &Window,
    cx: &App,
    directory: &Path,
    suggested_name: &str,
) -> Task<Result<Option<PathBuf>>> {
    // GPUI's macOS save panel opens without an owner. Attach it as a sheet
    // so a click in the editor cannot put the save panel behind the window.
    #[cfg(target_os = "macos")]
    if !cx.is_test() {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(_window)
            .set_directory(directory)
            .set_file_name(suggested_name);
        return cx.spawn(async move |_| Ok(dialog.save_file().await.map(Into::into)));
    }

    let answer = cx.prompt_for_new_path(directory, Some(suggested_name));
    cx.spawn(async move |_| answer.await?)
}

pub(crate) fn confirm_replace(window: &mut Window, cx: &mut App, path: &Path) -> Task<bool> {
    let answer = window.prompt(
        gpui::PromptLevel::Warning,
        &format!("Replace {}?", crate::document::name(path)),
        Some(&path.to_string_lossy()),
        &[
            gpui::PromptButton::Cancel("Cancel".into()),
            gpui::PromptButton::Ok("Replace".into()),
        ],
        cx,
    );
    cx.spawn(async move |_| {
        // GPUI forwards the NSAlert response code on macOS.
        answer
            .await
            .is_ok_and(|choice| choice == 1 || (cfg!(target_os = "macos") && choice == 1001))
    })
}

pub(crate) fn choose_folder(
    _window: &Window,
    cx: &App,
    _directory: &Path,
) -> Task<Result<Option<PathBuf>>> {
    #[cfg(target_os = "macos")]
    if !cx.is_test() {
        let answer = macos::choose_folder(_window, _directory);
        return cx.spawn(async move |_| Ok(answer?.recv().await.unwrap_or(None)));
    }

    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(CHOOSE_FOLDER.into()),
    });
    cx.spawn(async move |_| {
        Ok(answer
            .await
            .unwrap_or(Ok(None))?
            .and_then(|paths| paths.into_iter().next()))
    })
}

fn validate(
    paths: Option<Vec<PathBuf>>,
    filter: Option<(&str, Vec<&str>)>,
) -> Result<Option<Vec<PathBuf>>> {
    if let (Some(paths), Some((label, extensions))) = (&paths, filter)
        && let Some(path) = paths.iter().find(|path| {
            !path.extension().is_some_and(|ext| {
                extensions
                    .iter()
                    .any(|candidate| ext.eq_ignore_ascii_case(candidate))
            })
        })
    {
        bail!(
            "{} has an unsupported file type. Choose a file that matches the {label} filter.",
            crate::document::name(path)
        );
    }
    Ok(paths)
}

#[cfg(any(target_os = "linux", test))]
fn portal_patterns(extensions: &[&str]) -> Vec<String> {
    // XDG portal globs are case-sensitive. rfd prepends `*.` to each pattern.
    extensions
        .iter()
        .map(|ext| {
            let mut pattern = String::new();
            for ch in ext.chars() {
                if ch.is_ascii_lowercase() {
                    pattern.extend(['[', ch, ch.to_ascii_uppercase(), ']']);
                } else {
                    pattern.push(ch);
                }
            }
            pattern
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_enforce_the_workflow_formats() {
        let select = |types: FileTypes, paths: &[&str]| {
            validate(
                Some(paths.iter().map(PathBuf::from).collect()),
                Some(types.filter()),
            )
        };
        assert!(select(FileTypes::Images, &["photo.PNG", "scan.Jp2", "image.pcx"]).is_ok());
        assert!(select(FileTypes::Images, &["photo.png", "document.pdf"]).is_err());
        assert!(
            select(
                FileTypes::Documents,
                &["letter.DOCX", "notes.txt", "scan.webp", "file.PDF"]
            )
            .is_ok()
        );
        assert!(select(FileTypes::Documents, &["script.sh"]).is_err());
        for (kind, allowed, other) in [
            (OfficeKind::Docs, ["report.DoCx", "letter.odt"], "data.xlsx"),
            (
                OfficeKind::Sheets,
                ["data.XLSX", "budget.ods"],
                "slides.pptx",
            ),
            (OfficeKind::Slides, ["deck.Pptx", "talk.odp"], "report.docx"),
        ] {
            let types = FileTypes::Office(kind);
            assert!(select(types, &allowed).is_ok());
            assert!(select(types, &[allowed[0], other]).is_err());
            assert!(select(types, &["other.pdf"]).is_err());
        }
        assert!(select(FileTypes::Pdfs, &["file.PdF"]).is_ok());
        assert!(select(FileTypes::Pdfs, &["file", "photo.bmp"]).is_err());
        assert!(
            validate(None, Some(FileTypes::Images.filter()))
                .unwrap()
                .is_none()
        );
        assert!(validate(Some(vec![PathBuf::from("archive.zip")]), None).is_ok());
    }

    #[test]
    fn portal_patterns_match_mixed_case_extensions() {
        assert_eq!(
            portal_patterns(&["png", "j2k"]),
            ["[pP][nN][gG]", "[jJ]2[kK]"]
        );
    }
}
