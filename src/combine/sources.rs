use crate::document;
use anyhow::{Context as _, Result, anyhow, ensure};
use baya_pdf_engine::{
    DocId, Session, SourceKind, combine_source_check, input,
    render::{PageRenderer, RenderConfig},
    source_kind,
};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

type CopyJob = Box<dyn FnOnce() -> Result<(Session, DocId), baya_pdf_engine::EditError> + Send>;

pub(super) enum InputFile {
    Disk(PathBuf),
    Open(CopyJob),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum FileLogo {
    Word(String),
    Excel(String),
    PowerPoint(String),
    Pdf,
    Image,
    Text,
}

impl FileLogo {
    pub(super) fn for_source(name: &str, kind: Option<SourceKind>) -> Self {
        match kind {
            Some(SourceKind::Office) => {
                // Office detection has already verified the suffix against OFFICE_EXTENSIONS.
                let extension = name
                    .rsplit_once('.')
                    .map_or("", |(_, suffix)| suffix)
                    .to_ascii_uppercase();
                match extension.as_str() {
                    "XLS" | "XLSX" | "XLSM" | "XLT" | "XLTX" | "XLTM" | "ODS" | "OTS" => {
                        Self::Excel(extension)
                    }
                    "PPT" | "PPTX" | "PPTM" | "POT" | "POTX" | "POTM" | "PPS" | "PPSX" | "PPSM"
                    | "ODP" | "OTP" => Self::PowerPoint(extension),
                    _ => Self::Word(extension),
                }
            }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Pages {
    File(Vec<usize>),
    Page(usize),
}

impl Pages {
    pub(super) fn included(&self) -> &[usize] {
        match self {
            Self::File(pages) => pages,
            Self::Page(page) => std::slice::from_ref(page),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) source: usize,
    pub(super) pages: Pages,
}

impl Item {
    fn is_page_of(&self, source: usize) -> bool {
        self.source == source && matches!(self.pages, Pages::Page(_))
    }
}

pub(super) fn toggle_pages(items: &mut Vec<Item>, index: usize) -> Option<usize> {
    if !can_toggle(items, index) {
        return None;
    }
    let item = &items[index];
    let source = item.source;
    let selected = match &item.pages {
        Pages::File(pages) => {
            let expanded = pages
                .iter()
                .map(|&page| Item {
                    source,
                    pages: Pages::Page(page),
                })
                .collect::<Vec<_>>();
            items.splice(index..=index, expanded);
            index
        }
        Pages::Page(_) => {
            let first = (0..index)
                .rev()
                .take_while(|&i| items[i].is_page_of(source))
                .last()
                .unwrap_or(index);
            let last = (index + 1..items.len())
                .take_while(|&i| items[i].is_page_of(source))
                .last()
                .unwrap_or(index);
            let pages = items[first..=last]
                .iter()
                .flat_map(|item| item.pages.included().iter().copied())
                .collect();
            items.splice(
                first..=last,
                [Item {
                    source,
                    pages: Pages::File(pages),
                }],
            );
            first
        }
    };
    Some(selected)
}

pub(super) fn can_toggle(items: &[Item], index: usize) -> bool {
    let Some(item) = items.get(index) else {
        return false;
    };
    match &item.pages {
        Pages::File(pages) => pages.len() > 1,
        Pages::Page(_) => [index.checked_sub(1), index.checked_add(1)]
            .into_iter()
            .flatten()
            .filter_map(|i| items.get(i))
            .any(|other| other.is_page_of(item.source)),
    }
}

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

pub(super) fn folder_files(folders: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for folder in folders {
        let mut files = std::fs::read_dir(&folder)?.collect::<std::io::Result<Vec<_>>>()?;
        files.sort_by_cached_key(|entry| entry.file_name());
        paths.extend(files.into_iter().filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name();
            (path.is_file() && !name.to_string_lossy().starts_with('.')).then_some(path)
        }));
    }
    ensure!(!paths.is_empty(), "The selected folders have no files.");
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::{Item, Pages, toggle_pages};

    #[test]
    fn collapsing_pages_keeps_order_and_only_groups_adjacent_pages_of_the_source() {
        let page = |source, page| Item {
            source,
            pages: Pages::Page(page),
        };
        let mut items = vec![page(0, 3), page(0, 1), page(1, 0), page(0, 2)];
        assert!(super::can_toggle(&items, 1));
        assert!(!super::can_toggle(&items, 2));
        assert_eq!(toggle_pages(&mut items, 1), Some(0));
        assert_eq!(
            items,
            [
                Item {
                    source: 0,
                    pages: Pages::File(vec![3, 1])
                },
                page(1, 0),
                page(0, 2),
            ]
        );
        assert!(super::can_toggle(&items, 0));
        assert_eq!(toggle_pages(&mut items, 0), Some(0));
        assert_eq!(items, [page(0, 3), page(0, 1), page(1, 0), page(0, 2)]);
        assert_eq!(toggle_pages(&mut items, 3), None);
        items.push(Item {
            source: 0,
            pages: Pages::File(vec![7]),
        });
        let original = items.clone();
        for index in [4, 5, usize::MAX] {
            assert!(!super::can_toggle(&items, index));
            assert_eq!(toggle_pages(&mut items, index), None);
            assert_eq!(items, original);
        }
    }

    #[test]
    fn folder_selection_sorts_each_folder_and_skips_hidden_or_nested_entries() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("more");
        assert!(super::folder_files(vec![folder.clone()]).is_err());
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(root.path().join(".hidden"), []).unwrap();
        assert!(super::folder_files(vec![root.path().into()]).is_err());
        let paths = [
            root.path().join("b"),
            root.path().join("c"),
            folder.join("a"),
        ];
        for path in paths.iter().rev() {
            std::fs::write(path, []).unwrap();
        }
        assert_eq!(
            super::folder_files(vec![root.path().into(), folder]).unwrap(),
            paths
        );
    }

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
