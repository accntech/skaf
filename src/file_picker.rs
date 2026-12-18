use anyhow::{Result, bail};
use baya_pdf_engine::{CONVERTIBLE, IMAGE_EXTENSIONS, OFFICE_EXTENSIONS};
use gpui::{App, PathPromptOptions, Task, Window};
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub(crate) enum FileTypes {
    Images,
    Documents,
    Pdfs,
}

impl FileTypes {
    fn filter(self) -> (&'static str, Vec<&'static str>) {
        match self {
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
