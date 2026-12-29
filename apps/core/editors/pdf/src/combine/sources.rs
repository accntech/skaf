use crate::document;
use anyhow::{Context as _, Result, anyhow, ensure};
use skaf_pdf_engine::{
    DocId, OfficeKind, Session, SourceKind, combine_source_check, input,
    render::{PageRenderer, RenderConfig},
    source_kind,
};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

type CopyJob = Box<dyn FnOnce() -> Result<(Session, DocId), skaf_pdf_engine::EditError> + Send>;

pub(super) enum InputFile {
    Disk(PathBuf),
    Open(CopyJob),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum FileLogo {
    Docs(String),
    Sheets(String),
    Slides(String),
    Pdf,
    Image,
    Text,
}

impl FileLogo {
    pub(super) fn for_source(name: &str, kind: Option<SourceKind>) -> Self {
        match kind {
            Some(SourceKind::Office) => match OfficeKind::for_filename(name) {
                Some((OfficeKind::Docs, ext)) => Self::Docs(ext.to_ascii_uppercase()),
                Some((OfficeKind::Sheets, ext)) => Self::Sheets(ext.to_ascii_uppercase()),
                Some((OfficeKind::Slides, ext)) => Self::Slides(ext.to_ascii_uppercase()),
                None => Self::Docs(unsupported_extension(name)),
            },
            Some(SourceKind::Image) => Self::Image,
            Some(SourceKind::Text) => Self::Text,
            // An already-open document or a legacy PDF without its header is still a PDF.
            Some(SourceKind::Pdf) | None => Self::Pdf,
        }
    }
}

fn unsupported_extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty() && ext.chars().all(char::is_alphanumeric))
        .map_or_else(|| "FILE".into(), str::to_uppercase)
}

pub(super) struct Ready {
    pub(super) snapshot: Arc<Snapshot>,
    pub(super) password: Option<String>,
    pub(super) render: PreviewSource,
    pub(super) logo: FileLogo,
}

/// A private temporary file preserves the revision the user previewed, even if
/// a file on disk or an open tab changes before Combine is pressed.
pub(super) struct Snapshot {
    path: tempfile::TempPath,
    length: usize,
}

impl Snapshot {
    pub(super) fn new(bytes: &[u8]) -> std::io::Result<Arc<Self>> {
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(bytes)?;
        Ok(Arc::new(Self {
            path: file.into_temp_path(),
            length: bytes.len(),
        }))
    }

    pub(super) fn read(&self) -> std::io::Result<Arc<Vec<u8>>> {
        let mut file = std::fs::File::open(&self.path)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(self.length)
            .map_err(std::io::Error::other)?;
        Read::by_ref(&mut file)
            .take(self.length as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() != self.length || file.read(&mut [0])? != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the staged PDF changed size",
            ));
        }
        Ok(Arc::new(bytes))
    }
}

#[derive(Clone)]
pub(super) struct PreviewSource {
    pub(super) snapshot: Arc<Snapshot>,
    config: RenderConfig,
    pub(super) sizes: Arc<[(f32, f32)]>,
}

impl PreviewSource {
    pub(super) fn renderer(&self) -> std::io::Result<PageRenderer> {
        Ok(PageRenderer::new(
            self.snapshot.read()?,
            self.config.clone(),
        ))
    }
}

pub(super) enum SourceStatus {
    Loading,
    QueuedOffice(FileLogo),
    Ready(Ready),
    Failed(SourceFailure),
}

pub(super) struct SourceFailure {
    pub(super) message: String,
    pub(super) unsupported_extension: Option<String>,
}

pub(super) struct Source {
    pub(super) name: String,
    pub(super) path: Option<PathBuf>,
    pub(super) doc: Option<DocId>,
    pub(super) status: SourceStatus,
}

pub(super) use desktop_shell::combine::{Item, Pages, can_toggle, folder_files, toggle_pages};
pub(super) fn prepare(name: &str, file: InputFile) -> Result<SourceStatus> {
    let from_open_tab = matches!(&file, InputFile::Open(_));
    let (session, id, logo) = match file {
        InputFile::Open(job) => {
            let (session, id) = job()?;
            (session, id, FileLogo::Pdf)
        }
        InputFile::Disk(path) => {
            let raw = Arc::new(input::read(&path).context("Couldn’t read the file")?);
            let kind = source_kind(name, &raw);
            let logo = FileLogo::for_source(name, kind);
            if kind == Some(SourceKind::Office) {
                return Ok(SourceStatus::QueuedOffice(logo));
            }
            let mut session = document::session();
            // Let the engine try headerless PDFs before classifying an unknown format.
            let bytes = match session.as_pdf_inline(name, &raw) {
                Err(error) if kind.is_none() => {
                    return Ok(SourceStatus::Failed(SourceFailure {
                        message: format!("{error:#}"),
                        unsupported_extension: Some(unsupported_extension(name)),
                    }));
                }
                result => result?,
            };
            combine_source_check(&bytes, None).map_err(|error| anyhow!("{error}"))?;
            let id = session.open(name, None, bytes, None)?;
            (session, id, logo)
        }
    };
    let doc = session.get(id).context("Couldn’t open the source PDF.")?;
    if from_open_tab {
        combine_source_check(&doc.bytes, doc.password.as_deref())
            .map_err(|error| anyhow!("{error}"))?;
    }
    let render = doc.export_source();
    ensure!(render.pages > 0, "This file has no pages.");
    let snapshot = Snapshot::new(&doc.bytes).context("Couldn’t stage the source PDF")?;
    let display = if Arc::ptr_eq(&doc.bytes, &render.bytes) {
        snapshot.clone()
    } else {
        Snapshot::new(&render.bytes).context("Couldn’t stage the preview PDF")?
    };
    Ok(SourceStatus::Ready(Ready {
        snapshot,
        password: doc.password.clone(),
        render: PreviewSource {
            snapshot: display,
            config: render.config,
            sizes: render.sizes.into(),
        },
        logo,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn snapshot_rejects_truncation_and_appended_data() {
        let snapshot = super::Snapshot::new(b"abc").unwrap();
        for corrupt in [b"ab".as_slice(), b"abcd"] {
            std::fs::write(&snapshot.path, corrupt).unwrap();
            assert_eq!(
                snapshot.read().unwrap_err().kind(),
                std::io::ErrorKind::InvalidData
            );
        }
    }
}
