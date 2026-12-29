use anyhow::Result;
use gpui::{App, PathPromptOptions, Task, Window};
use skaf_pdf_engine::{CONVERTIBLE, IMAGE_EXTENSIONS, OFFICE_EXTENSIONS, OfficeKind};
use std::path::PathBuf;

pub(crate) use desktop_shell::file_picker::{choose_folder, confirm_replace, save};

#[derive(Clone, Copy)]
pub(crate) enum FileTypes {
    Images,
    Recipients,
    Documents,
    Pdfs,
    SigningIdentities,
    Office(OfficeKind),
}

pub(crate) fn open_format(format: ::ui::home::Format) -> (&'static str, FileTypes) {
    use ::ui::home::Format;
    match format {
        Format::Pdf => ("Open PDF", FileTypes::Pdfs),
        Format::Docs => ("Open Word document", FileTypes::Office(OfficeKind::Docs)),
        Format::Sheets => ("Open Excel workbook", FileTypes::Office(OfficeKind::Sheets)),
        Format::Slides => (
            "Open PowerPoint presentation",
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
                ["pdf", skaf_office_ui::RECOVERY_EXTENSION]
                    .into_iter()
                    .chain(CONVERTIBLE)
                    .chain(OFFICE_EXTENSIONS.iter().copied())
                    .collect(),
            ),
            Self::Pdfs => ("PDF files", vec!["pdf"]),
            Self::SigningIdentities => ("Digital identity files", vec!["p12", "pfx"]),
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
    desktop_shell::file_picker::choose(window, cx, options, types.map(FileTypes::filter))
}

#[cfg(test)]
mod tests {
    use super::*;
    use desktop_shell::file_picker::validate;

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
}
