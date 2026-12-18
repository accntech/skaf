use super::*;
use baya_pdf_engine::{
    FieldConflicts, GroupedCombineSource, OfficeMerge, SourceKind, combine_source_check, input,
    render::{PageRenderer, RenderConfig, RenderRequest},
    source_kind,
};
use canvas::{DRAG_SOURCE_OPACITY, PageDragPreview, ReorderMotion};
use gpui::ObjectFit;
use gpui_component::FocusTrapElement as _;
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

const CARD_WIDTH: f32 = 166.;
const CARD_HEIGHT: f32 = 218.;
const LIST_HEIGHT: f32 = 64.;
const GAP: f32 = 16.;
const INSET: f32 = 24.;
const DROP_AREA: &str = "combine-drop-area";

/// 160 thumbnails at up to 321 × 321 plus four detail previews at up to
/// 1,441 × 1,441 bound cached 32-bit pixels to about 95 MiB.
const MAX_COMBINE_THUMBNAILS: usize = 160;

type CopyJob = Box<dyn FnOnce() -> Result<(Session, DocId), baya_pdf_engine::EditError> + Send>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PreviewSize {
    Thumbnail,
    Detail,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PreviewKey {
    source: usize,
    page: usize,
    size: PreviewSize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Sources,
    OpenFiles,
    Options,
    Preview(PreviewKey),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Options {
    reduce_size: bool,
    skip_unavailable: bool,
}

enum InputFile {
    Disk(PathBuf),
    Open(CopyJob),
}

#[derive(Debug, Eq, PartialEq)]
enum FileLogo {
    Word(SharedString),
    Excel(SharedString),
    PowerPoint(SharedString),
    Pdf,
    Image,
    Text,
}

impl FileLogo {
    fn for_source(name: &str, kind: Option<SourceKind>) -> Self {
        match kind {
            Some(SourceKind::Office) => {
                // Office detection has already verified the suffix against OFFICE_EXTENSIONS.
                let extension = name
                    .rsplit_once('.')
                    .map_or("", |(_, suffix)| suffix)
                    .to_ascii_uppercase();
                match extension.as_str() {
                    "XLS" | "XLSX" | "XLSM" | "XLT" | "XLTX" | "XLTM" | "ODS" | "OTS" => {
                        Self::Excel(extension.into())
                    }
                    "PPT" | "PPTX" | "PPTM" | "POT" | "POTX" | "POTM" | "PPS" | "PPSX" | "PPSM"
                    | "ODP" | "OTP" => Self::PowerPoint(extension.into()),
                    _ => Self::Word(extension.into()),
                }
            }
            Some(SourceKind::Image) => Self::Image,
            Some(SourceKind::Text) => Self::Text,
            // An already-open document or a legacy PDF without its header is still a PDF.
            Some(SourceKind::Pdf) | None => Self::Pdf,
        }
    }

    fn view(&self, list: bool, dark: bool) -> Div {
        let side = if list { 25. } else { 46. };
        let (label, accent, paper, rule) = match self {
            Self::Word(ext) => return file_extension_icon(ext, 0x066fd1, list, dark),
            Self::Excel(ext) => return file_extension_icon(ext, 0x00852f, list, dark),
            Self::PowerPoint(ext) => return file_extension_icon(ext, 0xc34c00, list, dark),
            Self::Pdf => (Some("PDF"), 0xb13737, 0xffe2e2, 0xe3a1a1),
            Self::Image => (None, 0x6041a5, 0xece4fb, 0xb9a3e3),
            Self::Text => (Some("TXT"), 0x475569, 0xe2e8f0, 0xaebad0),
        };
        div()
            .relative()
            .size(px(side))
            .flex_none()
            .child(
                col()
                    .absolute()
                    .right_0()
                    .top(px(side * 0.04))
                    .w(px(side * 0.70))
                    .h(px(side * 0.90))
                    .rounded(px(side * 0.10))
                    .border_1()
                    .border_color(rgb(rule))
                    .bg(rgb(paper))
                    .items_end()
                    .pt(px(side * 0.17))
                    .pr(px(side * 0.10))
                    .gap(px(side * 0.09))
                    .children((0..2).map(|_| {
                        div()
                            .w(px(side * 0.39))
                            .h(px(side * 0.045))
                            .rounded_full()
                            .bg(rgb(rule))
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .bottom(px(side * 0.10))
                    .size(px(side * 0.68))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(side * 0.10))
                    .bg(rgb(accent))
                    .text_color(rgb(0xffffff))
                    .child(match label {
                        Some(label) => div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(side * 0.27))
                            .line_height(px(side * 0.55))
                            .child(label)
                            .into_any_element(),
                        None => icon("image", side * 0.40)
                            .text_color(rgb(0xffffff))
                            .into_any_element(),
                    }),
            )
    }
}

fn unsupported_extension(name: &str) -> SharedString {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty() && ext.chars().all(char::is_alphanumeric))
        .map_or_else(|| "FILE".into(), |ext| ext.to_uppercase().into())
}

// Tabler UI file-icon proportions. GPUI tints SVGs as masks, so draw the paper
// and its outline separately and keep the extension as native text.
fn file_extension_icon(extension: &SharedString, accent: u32, list: bool, dark: bool) -> Div {
    let side = if list { 30. } else { 49. };
    let long = extension.chars().count() > 4;
    let font_size = side * if long { 0.21 } else { 0.25 };
    let layer = |data: &'static [u8], color| {
        svg()
            .data(data)
            .absolute()
            .inset_0()
            .size_full()
            .text_color(color)
    };
    div()
        .relative()
        .flex_none()
        .size(px(side))
        .child(layer(
            include_bytes!("../assets/tabler/file-paper.svg"),
            rgb(if dark { 0x171717 } else { 0xffffff }),
        ))
        .child(layer(
            include_bytes!("../assets/tabler/file-outline.svg"),
            rgb(if dark { 0x525252 } else { 0xd4d4d4 }),
        ))
        .child(
            row()
                .absolute()
                .left(px(if long { -0.13 * side } else { 0. }))
                .bottom(px(side * 0.15))
                .max_w(px(if long { 1.26 * side } else { side }))
                .px(px(side * 0.10))
                .h(px(side * 0.35))
                .rounded(px(side * 0.10))
                .bg(rgb(accent))
                .text_color(rgb(0xffffff))
                .font_weight(FontWeight::BOLD)
                .text_size(px(font_size))
                .line_height(px(side * 0.35))
                .child(div().min_w_0().truncate().child(extension.clone())),
        )
}

struct Ready {
    snapshot: Arc<Snapshot>,
    password: Option<String>,
    render: PreviewSource,
    logo: FileLogo,
}

/// A private temporary file preserves the revision the user previewed, even if
/// a file on disk or an open tab changes before Combine is pressed.
struct Snapshot {
    path: tempfile::TempPath,
    length: usize,
}

impl Snapshot {
    fn new(bytes: &[u8]) -> std::io::Result<Arc<Self>> {
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(bytes)?;
        Ok(Arc::new(Self {
            path: file.into_temp_path(),
            length: bytes.len(),
        }))
    }

    fn read(&self) -> std::io::Result<Arc<Vec<u8>>> {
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
struct PreviewSource {
    snapshot: Arc<Snapshot>,
    config: RenderConfig,
    sizes: Arc<[(f32, f32)]>,
}

impl PreviewSource {
    fn renderer(&self) -> std::io::Result<PageRenderer> {
        Ok(PageRenderer::new(
            self.snapshot.read()?,
            self.config.clone(),
        ))
    }
}

enum SourceStatus {
    Loading,
    QueuedOffice(FileLogo),
    Ready(Ready),
    Failed(SourceFailure),
}

struct SourceFailure {
    message: String,
    unsupported_extension: Option<SharedString>,
}

struct Source {
    name: String,
    path: Option<PathBuf>,
    doc: Option<DocId>,
    status: SourceStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pages {
    File(Vec<usize>),
    Page(usize),
}

impl Pages {
    fn included(&self) -> &[usize] {
        match self {
            Self::File(pages) => pages,
            Self::Page(page) => std::slice::from_ref(page),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    source: usize,
    pages: Pages,
}

impl Item {
    fn key(&self) -> SharedString {
        match &self.pages {
            Pages::File(pages) => format!(
                "combine-file-{}-{}",
                self.source,
                pages.first().copied().unwrap_or(0)
            ),
            Pages::Page(page) => format!("combine-page-{}-{page}", self.source),
        }
        .into()
    }

    fn preview(&self) -> Option<PreviewKey> {
        Some(PreviewKey {
            source: self.source,
            page: *self.pages.included().first()?,
            size: PreviewSize::Thumbnail,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DropPosition {
    item: usize,
    after: bool,
}

struct CombineItemDrag {
    workspace: u64,
    index: usize,
    columns: usize,
    preview_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pickup_image: Option<Arc<RenderImage>>,
}

fn item_label(item: &Item, source: &Source) -> String {
    match item.pages {
        Pages::File(_) => source.name.clone(),
        Pages::Page(page) => format!("{} · page {}", source.name, page + 1),
    }
}

#[derive(Clone, Copy)]
struct DragItem {
    workspace: u64,
    index: usize,
}

struct CombineReorder {
    from: usize,
    to: usize,
    columns: usize,
    motion: ReorderMotion,
}

impl CombineReorder {
    fn tile(&self, index: usize, list: bool, t: f32) -> Option<(Point<Pixels>, f32)> {
        let old = if index == self.to {
            self.from
        } else if self.from < self.to && (self.from..self.to).contains(&index) {
            index + 1
        } else if self.to < self.from && (self.to + 1..=self.from).contains(&index) {
            index - 1
        } else {
            return None;
        };
        let pitch = if list {
            Some(point(px(0.), px(LIST_HEIGHT)))
        } else {
            (old / self.columns == index / self.columns)
                .then_some(point(px(CARD_WIDTH + GAP), px(0.)))
        };
        ReorderMotion::tile(old, index, index == self.to, pitch, t)
    }
}

pub(super) struct Workspace {
    id: u64,
    focus: FocusHandle,
    overlay_focus: FocusHandle,
    sources: HashMap<usize, Source>,
    next_source: usize,
    items: Vec<Item>,
    selected: Option<usize>,
    mode: ViewMode,
    scroll: UniformListScrollHandle,
    drop: Option<DropPosition>,
    dragging: Option<usize>,
    reorder: Option<CombineReorder>,
    overlay: Option<Overlay>,
    overlay_return_focus: Option<FocusHandle>,
    open_selection: std::collections::HashSet<DocId>,
    options: Options,
    choosing: bool,
    merging: bool,
    cancelled: Arc<AtomicBool>,
    error: Option<String>,
    images: HashMap<PreviewKey, Option<Arc<RenderImage>>>,
    preview_busy: bool,
    presented_preview: Option<PreviewKey>,
}

impl Workspace {
    fn new(focus: FocusHandle, overlay_focus: FocusHandle, options: Options) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            focus,
            overlay_focus,
            sources: HashMap::new(),
            next_source: 0,
            items: Vec::new(),
            selected: None,
            mode: ViewMode::Grid,
            scroll: UniformListScrollHandle::new(),
            drop: None,
            dragging: None,
            reorder: None,
            overlay: None,
            overlay_return_focus: None,
            open_selection: Default::default(),
            options,
            choosing: false,
            merging: false,
            cancelled: Arc::default(),
            error: None,
            images: HashMap::new(),
            preview_busy: false,
            presented_preview: None,
        }
    }

    fn has_open_doc(&self, doc: &Document) -> bool {
        self.sources.values().any(|source| {
            source.doc == Some(doc.id)
                || doc
                    .path
                    .as_deref()
                    .map(Path::new)
                    .is_some_and(|path| source.path.as_deref() == Some(path))
        })
    }

    fn can_combine(&self) -> bool {
        !self.merging
            && !self.choosing
            && self.items.iter().any(|item| {
                !item.pages.included().is_empty()
                    || matches!(
                        self.sources[&item.source].status,
                        SourceStatus::QueuedOffice(_)
                    )
            })
            && self.sources.values().all(|source| match source.status {
                SourceStatus::Loading => false,
                SourceStatus::Failed(_) => self.options.skip_unavailable,
                SourceStatus::Ready(_) | SourceStatus::QueuedOffice(_) => true,
            })
    }

    fn add(&mut self, name: String, path: Option<PathBuf>, doc: Option<DocId>) -> usize {
        let source = self.next_source;
        self.next_source += 1;
        self.sources.insert(
            source,
            Source {
                name,
                path,
                doc,
                status: SourceStatus::Loading,
            },
        );
        self.items.push(Item {
            source,
            pages: Pages::File(Vec::new()),
        });
        source
    }

    fn install(&mut self, source: usize, result: Result<SourceStatus>) {
        let Some(entry) = self.sources.get_mut(&source) else {
            return;
        };
        entry.status = match result {
            Ok(status) => {
                if let SourceStatus::Ready(ready) = &status
                    && let Some(item) = self.items.iter_mut().find(|item| item.source == source)
                {
                    item.pages = Pages::File((0..ready.render.sizes.len()).collect());
                }
                status
            }
            Err(error) => SourceStatus::Failed(SourceFailure {
                message: format!("{error:#}"),
                unsupported_extension: None,
            }),
        };
    }

    fn clear_drag(&mut self) -> bool {
        let had_source = self.dragging.take().is_some();
        self.drop.take().is_some() || had_source
    }

    fn move_item(&mut self, from: usize, boundary: usize) -> Option<usize> {
        self.clear_drag();
        if from >= self.items.len() || boundary > self.items.len() {
            return None;
        }
        self.reorder = None;
        let to = boundary - usize::from(boundary > from);
        if from != to {
            let item = self.items.remove(from);
            self.items.insert(to, item);
        }
        self.selected = Some(to);
        self.error = None;
        (from != to).then_some(to)
    }

    fn toggle_pages(&mut self, index: usize) {
        let Some(item) = self.items.get(index) else {
            return;
        };
        let source = item.source;
        let selected = match &item.pages {
            Pages::File(pages) if pages.len() > 1 => {
                let expanded = pages
                    .iter()
                    .map(|&page| Item {
                        source,
                        pages: Pages::Page(page),
                    })
                    .collect::<Vec<_>>();
                self.items.splice(index..=index, expanded);
                index
            }
            Pages::Page(_) => {
                let same_run =
                    |item: &Item| item.source == source && matches!(item.pages, Pages::Page(_));
                let first = (0..index)
                    .rev()
                    .take_while(|&i| same_run(&self.items[i]))
                    .last()
                    .unwrap_or(index);
                let last = (index + 1..self.items.len())
                    .take_while(|&i| same_run(&self.items[i]))
                    .last()
                    .unwrap_or(index);
                if first == last {
                    return;
                }
                let pages = self.items[first..=last]
                    .iter()
                    .flat_map(|item| item.pages.included().iter().copied())
                    .collect();
                self.items.splice(
                    first..=last,
                    [Item {
                        source,
                        pages: Pages::File(pages),
                    }],
                );
                first
            }
            Pages::File(_) => return,
        };
        self.clear_drag();
        self.reorder = None;
        self.selected = Some(selected);
    }

    fn can_toggle(&self, index: usize) -> bool {
        let item = &self.items[index];
        match &item.pages {
            Pages::File(pages) => pages.len() > 1,
            Pages::Page(_) => [index.checked_sub(1), index.checked_add(1)]
                .into_iter()
                .flatten()
                .filter_map(|i| self.items.get(i))
                .any(|other| item.source == other.source && matches!(other.pages, Pages::Page(_))),
        }
    }

    fn remove(&mut self, index: usize, cx: &mut App) {
        if index >= self.items.len() {
            return;
        }
        self.clear_drag();
        self.reorder = None;
        let source = self.items.remove(index).source;
        if !self.items.iter().any(|item| item.source == source) {
            self.sources.remove(&source);
            self.retain_images(|key| key.source != source, cx);
        }
        self.selected = self.items.len().checked_sub(1).map(|last| index.min(last));
        self.error = None;
    }

    fn retain_images(&mut self, mut predicate: impl FnMut(&PreviewKey) -> bool, cx: &mut App) {
        for (_, image) in self.images.extract_if(|key, _| !predicate(key)) {
            if let Some(image) = image {
                cx.drop_image(image, None);
            }
        }
    }

    fn refresh_presented_preview(&mut self) {
        let Some(Overlay::Preview(requested)) = self.overlay else {
            self.presented_preview = None;
            return;
        };
        if self.images.contains_key(&requested) {
            self.presented_preview = Some(requested);
        } else if self
            .presented_preview
            .is_none_or(|shown| shown.source != requested.source)
        {
            let thumbnail = PreviewKey {
                size: PreviewSize::Thumbnail,
                ..requested
            };
            self.presented_preview = self
                .images
                .get(&thumbnail)
                .is_some_and(Option::is_some)
                .then_some(thumbnail);
        }
    }

    fn detail_preview_keys(&self) -> Vec<PreviewKey> {
        let Some(Overlay::Preview(requested)) = self.overlay else {
            return Vec::new();
        };
        let SourceStatus::Ready(ready) = &self.sources[&requested.source].status else {
            return Vec::new();
        };
        let mut keys = vec![requested];
        keys.extend(
            [requested.page.checked_add(1), requested.page.checked_sub(1)]
                .into_iter()
                .flatten()
                .filter(|&page| page < ready.render.sizes.len())
                .map(|page| PreviewKey { page, ..requested }),
        );
        keys
    }

    fn merge_plan(&self) -> MergePlan {
        let mut plan = MergePlan {
            inputs: Vec::new(),
            skipped: self
                .sources
                .values()
                .filter(|s| matches!(s.status, SourceStatus::Failed(_)))
                .count(),
            options: self.options,
        };
        let mut index = 0;
        while let Some(item) = self.items.get(index) {
            let source = &self.sources[&item.source];
            let start = index;
            index += 1;
            while self
                .items
                .get(index)
                .is_some_and(|next| next.source == item.source)
            {
                index += 1;
            }
            let file = match &source.status {
                SourceStatus::Ready(ready) => {
                    let pages = self.items[start..index]
                        .iter()
                        .flat_map(|item| item.pages.included().iter().copied());
                    let range = page_range(pages, ready.render.sizes.len());
                    MergeFile::Ready {
                        name: source.name.clone(),
                        snapshot: ready.snapshot.clone(),
                        range,
                        password: ready.password.clone(),
                    }
                }
                SourceStatus::QueuedOffice(_) => MergeFile::Office {
                    name: source.name.clone(),
                    path: source
                        .path
                        .clone()
                        .expect("queued Office input has a disk path"),
                },
                SourceStatus::Loading | SourceStatus::Failed(_) => continue,
            };
            plan.inputs.push((item.source as u64, file));
        }
        plan
    }
}

fn page_range(pages: impl Iterator<Item = usize>, total: usize) -> Option<String> {
    let mut pages = pages.peekable();
    let mut parts = Vec::new();
    while let Some(first) = pages.next() {
        let mut last = first;
        while pages.next_if_eq(&(last + 1)).is_some() {
            last += 1;
        }
        if first == 0 && last + 1 == total && parts.is_empty() && pages.peek().is_none() {
            return None;
        }
        parts.push(if first == last {
            (first + 1).to_string()
        } else {
            format!("{}-{}", first + 1, last + 1)
        });
    }
    Some(parts.join(","))
}

enum MergeFile {
    Ready {
        name: String,
        snapshot: Arc<Snapshot>,
        range: Option<String>,
        password: Option<String>,
    },
    Office {
        name: String,
        path: PathBuf,
    },
}

struct MergePlan {
    inputs: Vec<(u64, MergeFile)>,
    skipped: usize,
    options: Options,
}

impl MergePlan {
    fn run(self, cancelled: &AtomicBool) -> Result<(Arc<Vec<u8>>, usize)> {
        let mut office = OfficeMerge::default();
        self.run_with_office(cancelled, |name, path| {
            convert_office(&mut office, name, path)
        })
    }

    fn run_with_office(
        self,
        cancelled: &AtomicBool,
        mut convert: impl FnMut(&str, &Path) -> Result<Arc<Vec<u8>>>,
    ) -> Result<(Arc<Vec<u8>>, usize)> {
        let mut skipped = self.skipped;
        let mut first_unavailable = None;
        let mut load = |file: &MergeFile| {
            ensure!(!cancelled.load(Ordering::Relaxed), "Combine cancelled.");
            let result = match file {
                MergeFile::Ready { name, snapshot, .. } => snapshot
                    .read()
                    .with_context(|| format!("Couldn’t read the staged copy of {name}.")),
                MergeFile::Office { name, path } => {
                    convert(name, path).with_context(|| format!("Couldn’t convert {name}."))
                }
            };
            match result {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if self.options.skip_unavailable => {
                    skipped += 1;
                    first_unavailable.get_or_insert(error);
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        };
        let mut session = document::session();
        let runs = grouped_runs(&self.inputs);
        let combined = if runs.iter().all(|group| group.len() == 1) {
            let sources = self.inputs.iter().filter_map(|(_, file)| match load(file) {
                Ok(Some(bytes)) => {
                    let (name, range, password) = file.selection();
                    Some(Ok(((name.to_owned(), bytes, range), password)))
                }
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            });
            session
                .combine_each_reporting(sources, FieldConflicts::Rename)?
                .map(|result| result.bytes)
        } else {
            let sources = runs.into_iter().filter_map(|group| {
                let (position, file) = group[0];
                match load(file) {
                    Ok(Some(bytes)) => {
                        let (name, range, password) = file.selection();
                        let runs = std::iter::once((position, range))
                            .chain(
                                group[1..]
                                    .iter()
                                    .map(|&(at, file)| (at, file.selection().1)),
                            )
                            .collect();
                        Some(Ok(GroupedCombineSource {
                            title: name.to_owned(),
                            bytes,
                            password,
                            runs,
                        }))
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            });
            session.combine_grouped_each(sources)?
        };
        ensure!(!cancelled.load(Ordering::Relaxed), "Combine cancelled.");
        let bytes = combined.ok_or_else(|| {
            first_unavailable.unwrap_or_else(|| anyhow!("No files are available to combine."))
        })?;
        if self.options.reduce_size && !cancelled.load(Ordering::Relaxed) {
            let id = session.open_new("Combined.pdf", bytes)?;
            return Ok((session.reduced_bytes(id)?.0, skipped));
        }
        Ok((bytes, skipped))
    }
}

impl MergeFile {
    fn selection(&self) -> (&str, Option<String>, Option<&str>) {
        match self {
            Self::Ready {
                name,
                range,
                password,
                ..
            } => (name, range.clone(), password.as_deref()),
            Self::Office { name, .. } => (name, None, None),
        }
    }
}

fn grouped_runs(inputs: &[(u64, MergeFile)]) -> Vec<Vec<(usize, &MergeFile)>> {
    let mut index = HashMap::new();
    let mut groups: Vec<Vec<_>> = Vec::new();
    for (position, (key, file)) in inputs.iter().enumerate() {
        let at = *index.entry(key).or_insert_with(|| {
            let at = groups.len();
            groups.push(Vec::new());
            at
        });
        groups[at].push((position, file));
    }
    groups
}

fn convert_office(office: &mut OfficeMerge, name: &str, path: &Path) -> Result<Arc<Vec<u8>>> {
    let raw = input::read(path).context("Couldn’t read the file")?;
    ensure!(
        source_kind(name, &raw) == Some(SourceKind::Office),
        "The file is no longer an Office document."
    );
    let bytes = Arc::new(office.convert(name, &raw)?);
    combine_source_check(&bytes, None).map_err(|error| anyhow!("{error}"))?;
    Ok(bytes)
}

fn prepare(name: &str, file: InputFile) -> Result<SourceStatus> {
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

fn render_previews(
    requests: Vec<(PreviewKey, PreviewSource)>,
) -> Vec<(PreviewKey, Option<Arc<RenderImage>>)> {
    // Keep one renderer across adjacent requests from the same source. Drop
    // its decoded objects before opening a different source.
    let mut current = None;
    requests
        .into_iter()
        .map(|(key, source)| {
            let (width, height) = source.sizes[key.page];
            let longest = match key.size {
                PreviewSize::Thumbnail => 320,
                PreviewSize::Detail => 1440,
            };
            if !current.as_ref().is_some_and(|(id, _)| *id == key.source) {
                drop(current.take());
                current = Some((key.source, source.renderer().ok()));
            }
            let Some((_, Some(renderer))) = &mut current else {
                return (key, None);
            };
            let result = renderer.render(RenderRequest {
                page: key.page,
                scale: longest as f32 / width.max(height).max(1.),
                preview: key.size == PreviewSize::Thumbnail,
                ..Default::default()
            });
            let image = (result.error.is_none() && result.width.max(result.height) <= longest + 1)
                .then(|| content::raster(result.width, result.height, result.rgba.to_vec()).ok())
                .flatten();
            (key, image)
        })
        .collect()
}

impl Editor {
    pub(super) fn combine_open(&self) -> bool {
        self.combine.is_some()
    }

    pub(super) fn open_combine(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.combine.get_or_insert_with(|| {
            Workspace::new(cx.focus_handle(), cx.focus_handle(), self.prefs.combine)
        });
        let focus = if workspace.overlay.is_some() {
            &workspace.overlay_focus
        } else {
            &workspace.focus
        };
        w.focus(focus, cx);
        cx.notify();
    }

    pub(super) fn close_combine(&mut self, cx: &mut Context<Self>) {
        if let Some(mut workspace) = self.combine.take() {
            workspace.cancelled.store(true, Ordering::Relaxed);
            workspace.retain_images(|_| false, cx);
            cx.notify();
        }
    }

    fn combine_workspace(&mut self, id: u64) -> Option<&mut Workspace> {
        self.combine.as_mut().filter(|workspace| workspace.id == id)
    }

    fn load_combine_files(
        &mut self,
        pending: Vec<(usize, String, InputFile)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.combine.as_ref() else {
            return;
        };
        let id = workspace.id;
        let cancelled = workspace.cancelled.clone();
        cx.spawn_in(w, async move |this, cx| {
            for (source, name, file) in pending {
                if cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let result = cx
                    .background_spawn(async move { prepare(&name, file) })
                    .await;
                let _ = cx.update(|_, cx| {
                    this.update(cx, |editor, cx| {
                        if let Some(workspace) = editor.combine_workspace(id) {
                            workspace.install(source, result);
                            cx.notify();
                        }
                    })
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn add_combine_paths(
        &mut self,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self
            .combine
            .as_mut()
            .filter(|ws| !ws.merging && ws.overlay.is_none())
        else {
            return;
        };
        workspace.error = None;
        let mut pending = Vec::new();
        for path in paths {
            if workspace
                .sources
                .values()
                .any(|source| source.path.as_ref() == Some(&path))
            {
                continue;
            }
            let name = document::name(&path);
            let source = workspace.add(name.clone(), Some(path.clone()), None);
            pending.push((source, name, InputFile::Disk(path)));
        }
        self.load_combine_files(pending, w, cx);
    }

    fn add_open_sources(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.combine.as_mut().filter(|ws| !ws.merging) else {
            return;
        };
        let selected = std::mem::take(&mut ws.open_selection);
        let mut pending = Vec::new();
        for doc in self
            .session
            .docs()
            .iter()
            .filter(|doc| selected.contains(&doc.id))
        {
            if ws.has_open_doc(doc) {
                continue;
            }
            let name = doc.name.clone();
            let id = ws.add(
                name.clone(),
                doc.path.as_ref().map(PathBuf::from),
                Some(doc.id),
            );
            match self.session.output_copy_job(doc.id) {
                Ok(job) => pending.push((id, name, InputFile::Open(Box::new(job)))),
                Err(error) => ws.install(id, Err(error.into())),
            }
        }
        ws.error = None;
        self.dismiss_combine_overlay(w, cx);
        self.load_combine_files(pending, w, cx);
    }

    fn choose_combine_paths(&mut self, folders: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_combine_overlay(w, cx);
        let Some(ws) = self
            .combine
            .as_mut()
            .filter(|ws| !ws.choosing && !ws.merging)
        else {
            return;
        };
        ws.choosing = true;
        let id = ws.id;
        let chosen = crate::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: !folders,
                directories: folders,
                multiple: true,
                prompt: Some(if folders { "Add folders" } else { "Add files" }.into()),
            },
            (!folders).then_some(crate::file_picker::FileTypes::Documents),
        );
        cx.spawn_in(w, async move |this, cx| {
            let result = match chosen.await {
                Ok(Some(paths)) if folders => {
                    cx.background_spawn(async move { folder_files(paths) })
                        .await
                }
                result => result.map(|paths| paths.unwrap_or_default()),
            };
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    let Some(ws) = editor.combine_workspace(id) else {
                        return;
                    };
                    ws.choosing = false;
                    match result {
                        Ok(paths) if !paths.is_empty() => editor.add_combine_paths(paths, w, cx),
                        Ok(_) => (),
                        Err(error) => ws.error = Some(format!("{error:#}")),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn queue_combine_previews(
        &mut self,
        mut keys: Vec<PreviewKey>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self
            .combine
            .as_mut()
            .filter(|ws| !ws.preview_busy && !ws.merging)
        else {
            return;
        };
        let id = ws.id;
        let detail = ws.detail_preview_keys();
        let presented = ws.presented_preview;
        let mut visible = std::collections::HashSet::new();
        keys.retain(|key| visible.insert(*key));
        // Leave room for a thumbnail shown while the replacement detail loads.
        let reserved = usize::from(presented.is_some_and(|key| key.size == PreviewSize::Thumbnail));
        keys.truncate(MAX_COMBINE_THUMBNAILS - reserved);
        visible.clear();
        visible.extend(keys.iter().copied());
        let mut idle_slots = MAX_COMBINE_THUMBNAILS - keys.len() - reserved;
        ws.retain_images(
            |key| {
                if Some(*key) == presented || detail.contains(key) || visible.contains(key) {
                    true
                } else if key.size == PreviewSize::Thumbnail && idle_slots > 0 {
                    // Use spare slots for previously visible tiles until new requests need them.
                    idle_slots -= 1;
                    true
                } else {
                    false
                }
            },
            cx,
        );
        // Publish the requested page before spending time on adjacent pages or grid thumbnails.
        if let Some(&requested) = detail.first().filter(|key| !ws.images.contains_key(key)) {
            keys = vec![requested];
        } else {
            keys.splice(..0, detail);
        }
        let mut requests = Vec::new();
        let mut added = BTreeSet::new();
        for key in keys.into_iter().filter(|key| !ws.images.contains_key(key)) {
            if let Some(Source {
                status: SourceStatus::Ready(ready),
                ..
            }) = ws.sources.get(&key.source)
                && added.insert((key.source, key.page, key.size == PreviewSize::Detail))
            {
                requests.push((key, ready.render.clone()));
            }
            if requests.len() == 20 {
                break;
            }
        }
        if requests.is_empty() {
            return;
        }
        ws.preview_busy = true;
        let task = cx.background_spawn(async move { render_previews(requests) });
        cx.spawn_in(w, async move |this, cx| {
            let results = task.await;
            let _ = cx.update(|_, cx| {
                this.update(cx, |editor, cx| {
                    let Some(ws) = editor.combine_workspace(id) else {
                        return;
                    };
                    ws.preview_busy = false;
                    ws.images.extend(
                        results
                            .into_iter()
                            .filter(|(key, _)| ws.sources.contains_key(&key.source)),
                    );
                    ws.refresh_presented_preview();
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub(super) fn start_combine(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self
            .combine
            .as_mut()
            .filter(|ws| ws.can_combine() && ws.overlay.is_none())
        else {
            return;
        };
        let plan = ws.merge_plan();
        let id = ws.id;
        let cancelled = ws.cancelled.clone();
        ws.merging = true;
        ws.error = None;
        let task = cx.background_spawn(async move { plan.run(&cancelled) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    let Some(ws) = editor.combine_workspace(id) else {
                        return;
                    };
                    ws.merging = false;
                    let used = |name: &str| {
                        editor
                            .session
                            .docs()
                            .iter()
                            .any(|doc| doc.name.eq_ignore_ascii_case(name))
                    };
                    let name = if used("Combined.pdf") {
                        (2..)
                            .map(|n| format!("Combined {n}.pdf"))
                            .find(|name| !used(name))
                            .expect("finite document tabs")
                    } else {
                        "Combined.pdf".into()
                    };
                    match result.and_then(|(bytes, skipped)| {
                        Ok((editor.session.open_new(name, bytes)?, skipped))
                    }) {
                        Ok((doc, skipped)) => {
                            editor.close_combine(cx);
                            editor.switch(Some(doc), cx);
                            w.focus(&editor.focus, cx);
                            if skipped > 0 {
                                editor.message(
                                    format!(
                                        "Skipped {skipped} unavailable {}",
                                        if skipped == 1 { "file" } else { "files" }
                                    ),
                                    cx,
                                );
                            }
                        }
                        Err(error) => {
                            if let Some(ws) = editor.combine_workspace(id) {
                                ws.error = Some(format!("Couldn’t combine the files. {error:#}"));
                            }
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn show_combine_overlay(&mut self, overlay: Overlay, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.combine.as_mut().filter(|ws| !ws.merging) else {
            return;
        };
        if ws.overlay.is_none() {
            ws.overlay_return_focus = w.focused(cx);
        }
        if overlay == Overlay::OpenFiles {
            ws.open_selection = self
                .session
                .docs()
                .iter()
                .filter(|doc| !ws.has_open_doc(doc))
                .map(|doc| doc.id)
                .collect();
        }
        let turning_page = matches!((ws.overlay, overlay), (Some(Overlay::Preview(current)), Overlay::Preview(next)) if current.source == next.source);
        ws.overlay = Some(overlay);
        ws.refresh_presented_preview();
        if !turning_page {
            w.focus(&ws.overlay_focus, cx);
        }
        cx.notify();
    }

    fn dismiss_combine_overlay(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.combine.as_mut() else {
            return false;
        };
        let Some(overlay) = ws.overlay.take() else {
            return false;
        };
        ws.refresh_presented_preview();
        if overlay == Overlay::Options && self.prefs.combine != ws.options {
            let mut prefs = self.prefs.clone();
            prefs.combine = ws.options;
            match prefs.persist() {
                Ok(()) => self.prefs = prefs,
                Err(error) => ws.error = Some(format!("Couldn’t save Combine options. {error:#}")),
            }
        }
        let focus = ws
            .overlay_return_focus
            .take()
            .unwrap_or_else(|| ws.focus.clone());
        w.focus(&focus, cx);
        cx.notify();
        true
    }

    pub(super) fn combine_escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.dismiss_combine_overlay(w, cx) {
            self.close_combine(cx);
            w.focus(&self.focus, cx);
        }
    }

    pub(super) fn combine_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.combine.as_mut() else {
            return;
        };
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            self.combine_escape(w, cx);
        } else if key == "tab" && ws.overlay.is_none() {
            if ev.keystroke.modifiers.shift {
                w.focus_prev(cx);
            } else {
                w.focus_next(cx);
            }
        } else if ev.keystroke.modifiers.secondary(cx) && key == "o" && ws.overlay.is_none() {
            self.choose_combine_paths(false, w, cx);
        } else {
            if ws.overlay.is_some() || ws.merging {
                return;
            }
            let Some(selected) = ws.selected else { return };
            match key {
                "backspace" | "delete" => ws.remove(selected, cx),
                "up" | "left" if ev.keystroke.modifiers.alt && selected > 0 => {
                    ws.move_item(selected, selected - 1);
                }
                "down" | "right" if ev.keystroke.modifiers.alt && selected + 1 < ws.items.len() => {
                    ws.move_item(selected, selected + 2);
                }
                _ => return,
            }
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

fn folder_files(folders: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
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

impl Editor {
    pub(super) fn combine_view(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !cx.has_active_drag()
            && let Some(ws) = &mut self.combine
        {
            ws.clear_drag();
        }
        let ws = self.combine.as_ref().expect("active combine workspace");
        let c = self.colors();
        let compact = ui::compact_workspace(width);
        let locked = ws.merging || ws.overlay.is_some();
        let toolbar = row()
            .flex_none()
            .when(!compact, |s| s.h(px(53.)).px(px(INSET)).gap(px(8.)))
            .when(compact, |s| s.flex_wrap().px(px(8.)).py(px(4.)).gap(px(4.)))
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .when(!compact, |s| {
                s.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .mr(px(10.))
                        .child("Combine files"),
                )
            })
            .child(
                row()
                    .gap(px(2.))
                    .child(
                        combine_button(
                            "combine-add",
                            "Add files",
                            "file-plus",
                            cx,
                            |editor, w, cx| {
                                editor.choose_combine_paths(false, w, cx);
                            },
                        )
                        .enabled(!locked && !ws.choosing)
                        .outline(),
                    )
                    .child(
                        combine_icon(
                            "combine-sources",
                            "More ways to add files",
                            "chevron-down",
                            cx,
                            |editor, w, cx| {
                                editor.show_combine_overlay(Overlay::Sources, w, cx);
                            },
                        )
                        .enabled(!locked && !ws.choosing),
                    ),
            )
            .when(!compact, |s| {
                s.child(div().w(px(1.)).h(px(22.)).mx(px(2.)).bg(c.line))
            })
            .child(
                combine_icon(
                    "combine-remove",
                    "Remove selected item",
                    "trash",
                    cx,
                    |editor, _, cx| {
                        if let Some(ws) = editor.combine.as_mut()
                            && let Some(selected) = ws.selected
                        {
                            ws.remove(selected, cx);
                        }
                    },
                )
                .enabled(!locked && ws.selected.is_some()),
            )
            .child(
                row().gap(px(2.)).children(
                    [
                        (
                            ViewMode::Grid,
                            "combine-grid",
                            "Thumbnail view",
                            "layout-grid",
                        ),
                        (ViewMode::List, "combine-list", "List view", "list"),
                    ]
                    .map(|(mode, id, label, glyph)| {
                        combine_icon(id, label, glyph, cx, move |editor, _, _| {
                            if let Some(ws) = editor.combine.as_mut() {
                                ws.mode = mode;
                                ws.scroll = UniformListScrollHandle::new();
                                ws.clear_drag();
                                ws.reorder = None;
                            }
                        })
                        .enabled(!locked)
                        .selected(ws.mode == mode)
                    }),
                ),
            )
            .child(
                combine_icon(
                    "combine-options",
                    "Combine options",
                    "settings-2",
                    cx,
                    |editor, w, cx| {
                        editor.show_combine_overlay(Overlay::Options, w, cx);
                    },
                )
                .enabled(!locked),
            )
            .when(!compact, |s| s.child(div().flex_1()))
            .child(
                combine_button("combine-close", "Close", "x", cx, |editor, w, cx| {
                    editor.combine_escape(w, cx);
                })
                .enabled(ws.overlay.is_none()),
            )
            .child(
                combine_button(
                    "combine-submit",
                    if ws.merging {
                        "Combining…"
                    } else {
                        "Combine"
                    },
                    "combine",
                    cx,
                    |editor, w, cx| {
                        editor.start_combine(w, cx);
                    },
                )
                .primary()
                .enabled(!locked && ws.can_combine()),
            );

        let has_open = self.session.docs().iter().any(|doc| !ws.has_open_doc(doc));
        let body = col()
            .id(DROP_AREA)
            .group(DROP_AREA)
            .flex_1()
            .min_h_0()
            .relative()
            .bg(c.canvas)
            .border_1()
            .border_color(transparent_black())
            .can_drop(move |data, _, _| !locked && data.is::<ExternalPaths>())
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.border_color(rgb(0xea580c)).bg(c.footer)
            })
            .on_drop(cx.listener(|editor, paths: &ExternalPaths, w, cx| {
                editor.add_combine_paths(paths.paths().to_vec(), w, cx);
                cx.stop_propagation();
            }))
            .child(if ws.items.is_empty() {
                combine_empty(
                    has_open,
                    locked || ws.choosing,
                    self.prefs.dark,
                    compact,
                    cx,
                )
                .into_any_element()
            } else {
                self.combine_items(width, cx).into_any_element()
            });

        let pages: usize = ws
            .items
            .iter()
            .map(|item| item.pages.included().len())
            .sum();
        let file_count = ws.sources.len();
        let pending = ws
            .sources
            .values()
            .filter(|source| matches!(source.status, SourceStatus::Loading))
            .count();
        let errors = ws
            .sources
            .values()
            .filter(|source| matches!(source.status, SourceStatus::Failed(_)))
            .count();
        let office_queued = ws
            .sources
            .values()
            .any(|source| matches!(source.status, SourceStatus::QueuedOffice(_)));
        let files = if file_count == 1 { "file" } else { "files" };
        let summary = if office_queued {
            format!("{file_count} {files}")
        } else {
            format!(
                "{file_count} {files}  ·  {pages} {}",
                if pages == 1 { "page" } else { "pages" }
            )
        };
        let status = if let Some(error) = &ws.error {
            error.clone()
        } else if ws.merging && office_queued {
            "Converting Office files and combining pages…".into()
        } else if ws.merging {
            "Creating the combined PDF…".into()
        } else if pending > 0 {
            format!(
                "Preparing {pending} {}",
                if pending == 1 { "file…" } else { "files…" }
            )
        } else if errors > 0 {
            let label = if errors == 1 { "file" } else { "files" };
            if ws.options.skip_unavailable {
                format!("{errors} unavailable {label} will be skipped")
            } else {
                format!("Remove {errors} unavailable {label} to combine")
            }
        } else {
            String::new()
        };

        col()
            .id("combine-workspace")
            .track_focus(&ws.focus)
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .bg(c.bg)
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, _, cx| {
                    if let Some(ws) = editor.combine.as_mut()
                        && ws.clear_drag()
                    {
                        cx.notify();
                    }
                }),
            )
            .child(toolbar)
            .child(body)
            .when(file_count > 0 || !status.is_empty(), |root| {
                root.child(
                    row()
                        .flex_none()
                        .min_h(px(37.))
                        .py(px(9.))
                        .px(px(INSET))
                        .gap(px(14.))
                        .border_t_1()
                        .border_color(c.line)
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(div().flex_none().child(summary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(ws.error.is_none(), |status| status.truncate())
                                .text_color(if ws.error.is_some() || errors > 0 {
                                    c.danger
                                } else {
                                    c.muted
                                })
                                .child(status),
                        ),
                )
            })
            .when_some(ws.overlay, |root, panel| {
                root.child(self.combine_overlay(panel, width, c, window, cx))
            })
    }

    fn combine_items(&self, width: f32, cx: &Context<Self>) -> UniformList {
        let ws = self.combine.as_ref().unwrap();
        let list = ws.mode == ViewMode::List;
        let columns = if list {
            1
        } else {
            ((width - 2. * INSET + GAP) / (CARD_WIDTH + GAP))
                .floor()
                .max(1.) as usize
        };
        let rows = ws.items.len().div_ceil(columns);
        uniform_list(
            "combine-items",
            rows,
            cx.processor(
                move |editor, range: Range<usize>, w: &mut Window, cx: &mut Context<Editor>| {
                    let Some(ws) = editor.combine.as_ref() else {
                        return Vec::new();
                    };
                    let row_height = if list { LIST_HEIGHT } else { CARD_HEIGHT };
                    let first = range.start * columns;
                    let end = (range.end * columns).min(ws.items.len());
                    if first >= end {
                        return Vec::new();
                    }
                    let reorder = ws
                        .reorder
                        .as_ref()
                        .filter(|reorder| reorder.columns == columns)
                        .and_then(|reorder| reorder.motion.progress(w, cx).map(|t| (reorder, t)));
                    let previews = ws.items[first..end]
                        .iter()
                        .filter_map(Item::preview)
                        .collect();
                    let owner = cx.weak_entity();
                    let id = ws.id;
                    w.defer(cx, move |w, cx| {
                        let _ = owner.update(cx, |editor, cx| {
                            if editor.combine_workspace(id).is_some() {
                                editor.queue_combine_previews(previews, w, cx);
                            }
                        });
                    });
                    range
                        .map(|r| {
                            let start = r * columns;
                            let last = (start + columns).min(ws.items.len());
                            row()
                                .h(px(row_height))
                                .px(px(INSET))
                                .pt(px(8.))
                                .pb(px(8.))
                                .gap(px(GAP))
                                .items_stretch()
                                .children((start..last).map(|i| {
                                    let settle =
                                        reorder.and_then(|(reorder, t)| reorder.tile(i, list, t));
                                    editor.combine_item(i, columns, settle, cx)
                                }))
                        })
                        .collect::<Vec<_>>()
                },
            ),
        )
        .track_scroll(&ws.scroll)
        .flex_1()
        .min_h_0()
        .w_full()
        .py(px(12.))
    }

    fn combine_item(
        &self,
        index: usize,
        columns: usize,
        settle: Option<(Point<Pixels>, f32)>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let ws = self.combine.as_ref().unwrap();
        let c = self.colors();
        let item = &ws.items[index];
        let source = &ws.sources[&item.source];
        let list = ws.mode == ViewMode::List;
        let locked = ws.merging || ws.overlay.is_some();
        let selected = ws.selected == Some(index);
        let focus_id = item.key();
        let moving = cx.has_active_drag() && ws.dragging == Some(index);
        let workspace = ws.id;
        let label = item_label(item, source);
        let caption = match &source.status {
            SourceStatus::Ready(_) => match &item.pages {
                Pages::File(pages) => {
                    if pages.len() == 1 {
                        "1 page".into()
                    } else {
                        format!("{} pages", pages.len())
                    }
                }
                Pages::Page(page) => format!("Page {}", page + 1),
            },
            SourceStatus::Failed(error) if error.unsupported_extension.is_some() => {
                "Unsupported format".into()
            }
            SourceStatus::Failed(error) => error.message.clone(),
            SourceStatus::Loading => "Preparing preview…".into(),
            SourceStatus::QueuedOffice(_) => "Converts when you combine".into(),
        };
        let description: SharedString = match &source.status {
            SourceStatus::Failed(error) => format!("{} — {}", source.name, error.message).into(),
            _ => label.clone().into(),
        };
        let art = item
            .preview()
            .and_then(|key| ws.images.get(&key))
            .and_then(Clone::clone);
        let preview_key = item.preview().map(|key| PreviewKey {
            size: PreviewSize::Detail,
            ..key
        });
        let display_name = source.name.clone();
        let pickup_image = art.clone();
        let preview_bounds = Rc::new(Cell::<Option<Bounds<Pixels>>>::default());
        let measured_bounds = preview_bounds.clone();
        let face = row()
            .id("combine-card-face")
            .size_full()
            .relative()
            .rounded(px(8.))
            .border_1()
            .border_color(if selected { rgb(0xea580c) } else { c.line })
            .bg(c.bg)
            .hover(|card| card.border_color(if selected { rgb(0xea580c) } else { c.ring }))
            .when_some(settle, |face, (offset, opacity)| {
                face.left(offset.x).top(offset.y).opacity(opacity)
            })
            .when(moving, |face| face.opacity(DRAG_SOURCE_OPACITY))
            .child(
                ui::control(format!("select-{focus_id}"), label, c)
                    .without_pressed_fill()
                    .size_full()
                    .flex_shrink(1.)
                    .min_w_0()
                    .aria_selected(selected)
                    .when(list, |control| control.px(px(9.)).gap(px(12.)))
                    .when(!list, |control| control.flex_col().items_stretch())
                    .child(self.combine_item_art(&source.status, list, art, measured_bounds))
                    .child(
                        col()
                            .min_w_0()
                            .when(list, |s| s.flex_1())
                            .when(!list, |s| s.flex_none().px(px(10.)).pb(px(8.)))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(px(18.))
                                    .child(display_name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(
                                        if matches!(source.status, SourceStatus::Failed(_)) {
                                            c.danger
                                        } else {
                                            c.muted
                                        },
                                    )
                                    .child(caption),
                            ),
                    )
                    .on_click(cx.listener(move |editor, event: &ClickEvent, w, cx| {
                        let Some(ws) = editor
                            .combine_workspace(workspace)
                            .filter(|ws| !ws.merging && ws.overlay.is_none())
                        else {
                            return;
                        };
                        ws.selected = Some(index);
                        if event.click_count() > 1 && ws.can_toggle(index) {
                            ws.toggle_pages(index);
                        } else if event.click_count() > 1
                            && let Some(key) = preview_key
                        {
                            editor.show_combine_overlay(Overlay::Preview(key), w, cx);
                        }
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(move |editor, event: &KeyDownEvent, w, cx| {
                        let Some(ws) = editor
                            .combine_workspace(workspace)
                            .filter(|ws| !ws.merging && ws.overlay.is_none())
                        else {
                            return;
                        };
                        match event.keystroke.key.as_str() {
                            "space" => ws.selected = Some(index),
                            "enter" if ws.can_toggle(index) => ws.toggle_pages(index),
                            "enter" if let Some(key) = preview_key => {
                                editor.show_combine_overlay(Overlay::Preview(key), w, cx)
                            }
                            _ => return,
                        }
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .when(!locked, |card| {
                card.child(self.combine_item_actions(ws, index, preview_key, cx))
            });
        let card = row()
            .id(focus_id.clone())
            .debug_selector(|| focus_id.to_string())
            .tooltip(move |_, cx| ui::tooltip(description.clone(), cx))
            .relative()
            .when(list, |card| card.w_full())
            .when(!list, |card| card.w(px(CARD_WIDTH)).flex_none())
            .child(face)
            .when_some(
                ws.drop
                    .filter(|drop| drop.item == index && cx.has_active_drag()),
                |card, drop| {
                    card.child(
                        div()
                            .absolute()
                            .bg(rgb(0xea580c))
                            .rounded_full()
                            .when(list, |marker| {
                                marker
                                    .left_0()
                                    .right_0()
                                    .h(px(3.))
                                    .when(drop.after, |marker| marker.bottom(px(-5.)))
                                    .when(!drop.after, |marker| marker.top(px(-5.)))
                            })
                            .when(!list, |marker| {
                                marker
                                    .top_0()
                                    .bottom_0()
                                    .w(px(3.))
                                    .when(drop.after, |marker| marker.right(px(-10.)))
                                    .when(!drop.after, |marker| marker.left(px(-10.)))
                            }),
                    )
                },
            );
        if locked {
            return card;
        }
        self.attach_combine_drag(
            card,
            CombineItemDrag {
                workspace,
                index,
                columns,
                preview_bounds,
                pickup_image,
            },
            cx,
        )
    }

    fn combine_item_art(
        &self,
        status: &SourceStatus,
        list: bool,
        art: Option<Arc<RenderImage>>,
        measured_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    ) -> Div {
        let c = self.colors();
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .bg(c.footer)
            .overflow_hidden()
            .when(list, |art| {
                art.flex_none().w(px(44.)).h(px(35.)).rounded(px(3.))
            })
            .when(!list, |art| {
                art.flex_1().min_h_0().m(px(7.)).rounded(px(4.)).p(px(7.))
            })
            .child(match art {
                Some(art) => img(art)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => {
                    let size = if list { 17. } else { 32. };
                    match status {
                        SourceStatus::Failed(SourceFailure {
                            unsupported_extension: Some(ext),
                            ..
                        }) => file_extension_icon(ext, 0x626b77, list, self.prefs.dark)
                            .into_any_element(),
                        SourceStatus::Failed(_) => icon("triangle-alert", size)
                            .text_color(c.danger)
                            .into_any_element(),
                        SourceStatus::Loading => {
                            icon("loader", size).text_color(c.muted).into_any_element()
                        }
                        SourceStatus::Ready(ready) => {
                            ready.logo.view(list, self.prefs.dark).into_any_element()
                        }
                        SourceStatus::QueuedOffice(logo) => {
                            logo.view(list, self.prefs.dark).into_any_element()
                        }
                    }
                }
            })
            .child(
                canvas(
                    move |bounds, _, _| measured_bounds.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset(px(if list { 0. } else { 7. })),
            )
    }

    fn combine_item_actions(
        &self,
        ws: &Workspace,
        index: usize,
        preview_key: Option<PreviewKey>,
        cx: &Context<Self>,
    ) -> Div {
        let workspace = ws.id;
        let item = &ws.items[index];
        let source = &ws.sources[&item.source];
        let preview_title = item_label(item, source);
        let expanding = matches!(item.pages, Pages::File(_));
        let list = ws.mode == ViewMode::List;
        let c = self.colors();
        row()
            .gap(px(2.))
            .when(list, |s| s.flex_none().mr(px(8.)))
            .when(!list, |s| {
                s.absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .rounded(px(5.))
                    .bg(c.bg)
                    .border_1()
                    .border_color(c.line)
            })
            .when(ws.can_toggle(index), |actions| {
                actions.child(item_action(
                    index,
                    "expand",
                    if expanding {
                        "Expand pages"
                    } else {
                        "Collapse pages"
                    },
                    if expanding {
                        "maximize-2"
                    } else {
                        "minimize-2"
                    },
                    cx,
                    move |editor, _, _| {
                        if let Some(ws) = editor.combine_workspace(workspace) {
                            ws.toggle_pages(index);
                        }
                    },
                ))
            })
            .when_some(preview_key, |actions, key| {
                actions.child(item_action(
                    index,
                    "preview",
                    format!("Preview {preview_title}"),
                    "zoom-in",
                    cx,
                    move |editor, w, cx| {
                        editor.show_combine_overlay(Overlay::Preview(key), w, cx);
                    },
                ))
            })
            .when(list, |actions| {
                actions
                    .child(
                        item_action(
                            index,
                            "move-up",
                            "Move up",
                            "arrow-up",
                            cx,
                            move |editor, _, _| {
                                if let Some(ws) = editor.combine_workspace(workspace) {
                                    ws.move_item(index, index.saturating_sub(1));
                                }
                            },
                        )
                        .enabled(index > 0),
                    )
                    .child(
                        item_action(
                            index,
                            "move-down",
                            "Move down",
                            "arrow-down",
                            cx,
                            move |editor, _, _| {
                                if let Some(ws) = editor.combine_workspace(workspace) {
                                    ws.move_item(index, index + 2);
                                }
                            },
                        )
                        .enabled(index + 1 < ws.items.len()),
                    )
            })
            .child(item_action(
                index,
                "remove",
                "Remove",
                "trash",
                cx,
                move |editor, _, cx| {
                    if let Some(ws) = editor.combine_workspace(workspace) {
                        ws.remove(index, cx);
                    }
                },
            ))
    }

    fn attach_combine_drag(
        &self,
        card: Stateful<Div>,
        drag: CombineItemDrag,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let CombineItemDrag {
            workspace,
            index,
            columns,
            preview_bounds,
            pickup_image,
        } = drag;
        let c = self.colors();
        let list = self
            .combine
            .as_ref()
            .is_some_and(|ws| ws.mode == ViewMode::List);
        let editor = cx.weak_entity();
        card.on_drag(DragItem { workspace, index }, move |drag, grab, w, cx| {
            let _ = editor.update(cx, |editor, cx| {
                if let Some(ws) = editor.combine_workspace(drag.workspace) {
                    ws.dragging = Some(drag.index);
                    ws.drop = None;
                    ws.reorder = None;
                    cx.notify();
                }
            });
            let pointer = w.mouse_position();
            let frame = preview_bounds.get().unwrap_or_else(|| {
                Bounds::new(pointer - point(px(15.), px(20.)), size(px(30.), px(40.)))
            });
            let image_size = pickup_image.as_ref().map_or_else(
                || size(DevicePixels::from(3u32), DevicePixels::from(4u32)),
                |image| image.size(0),
            );
            let paper = ObjectFit::Contain.get_bounds(frame, image_size);
            let center = paper.center() - (pointer - grab);
            cx.new(|_| PageDragPreview::new(paper.size, center, grab, pickup_image.clone(), 1, c))
        })
        .on_drag_move(
            cx.listener(move |editor, drag: &DragMoveEvent<DragItem>, _, cx| {
                let from = *drag.drag(cx);
                if from.workspace != workspace {
                    return;
                }
                let Some(ws) = editor
                    .combine_workspace(workspace)
                    .filter(|ws| ws.dragging == Some(from.index))
                else {
                    return;
                };
                let point = drag.event.position;
                if drag.bounds.contains(&point) {
                    let center = drag.bounds.center();
                    let after = if list {
                        point.y > center.y
                    } else {
                        point.x > center.x
                    };
                    let next = (from.index != index).then_some(DropPosition { item: index, after });
                    if ws.drop != next {
                        ws.drop = next;
                        cx.notify();
                    }
                } else if ws.drop.is_some_and(|target| target.item == index) {
                    ws.drop = None;
                    cx.notify();
                }
            }),
        )
        .on_drop(cx.listener(move |editor, drag: &DragItem, _, cx| {
            if drag.workspace != workspace {
                return;
            }
            if let Some(ws) = editor
                .combine_workspace(workspace)
                .filter(|ws| ws.dragging == Some(drag.index))
            {
                let after = ws
                    .drop
                    .is_some_and(|target| target.item == index && target.after);
                if let Some(to) = ws.move_item(drag.index, index + usize::from(after))
                    && !cx.reduce_motion()
                {
                    ws.reorder = Some(CombineReorder {
                        from: drag.index,
                        to,
                        columns,
                        motion: ReorderMotion::new(cx),
                    });
                }
                cx.notify();
            }
            cx.stop_propagation();
        }))
    }
}

impl Editor {
    fn combine_overlay(
        &self,
        overlay: Overlay,
        width: f32,
        c: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use ui::surface::SurfaceExt as _;

        let close = |editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
            editor.dismiss_combine_overlay(w, cx);
        };
        let ws = self.combine.as_ref().unwrap();
        let max_width = width - 24.;
        let content = match overlay {
            Overlay::Sources => self.combine_sources_menu(ws, cx),
            Overlay::Options => self.combine_options_content(ws, max_width, c, cx),
            Overlay::OpenFiles => self.combine_open_files_content(ws, max_width, c, cx),
            Overlay::Preview(key) => self.combine_preview_content(ws, key, c, cx),
        };
        let source_menu = overlay == Overlay::Sources;
        let progress = if source_menu {
            1.
        } else {
            motion::overlay("combine-dialog", true, window, cx).progress
        };
        div()
            .id("combine-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .opacity(progress)
            .when(!source_menu, |s| s.child(ui::dialog_backdrop(c)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, _, w, cx| close(editor, w, cx)),
            )
            .child(
                div()
                    .id("combine-overlay-card")
                    .when(!source_menu, |card| {
                        card.relative().top(px((1. - progress) * 12.))
                    })
                    .max_h(relative(0.95))
                    .when(source_menu && !ui::compact_workspace(width), |card| {
                        card.absolute().left(px(144.)).top(px(48.))
                    })
                    .when(source_menu && ui::compact_workspace(width), |card| {
                        card.absolute().top(px(44.))
                    })
                    .when(matches!(overlay, Overlay::Preview(_)), |card| {
                        card.size_full().flex().items_center().justify_center()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .when(matches!(overlay, Overlay::Preview(_)), |card| {
                                card.size_full().flex().items_center().justify_center()
                            })
                            .when(!matches!(overlay, Overlay::Preview(_)), |card| {
                                card.max_h_full()
                                    .squircle_frame(px(12.), c.bg, c.line)
                                    .shadow_lg()
                                    .overflow_hidden()
                            })
                            .child(content),
                    )
                    .focus_trap("combine-options-focus", &ws.overlay_focus),
            )
    }

    fn combine_sources_menu(&self, ws: &Workspace, cx: &Context<Self>) -> AnyElement {
        col()
            .w(px(280.))
            .gap(px(4.))
            .p(px(12.))
            .child(
                combine_button(
                    "combine-menu-file",
                    "Add files…",
                    "file-plus",
                    cx,
                    |editor, w, cx| editor.choose_combine_paths(false, w, cx),
                )
                .justify_start(),
            )
            .child(
                combine_button(
                    "combine-menu-folder",
                    "Add folders…",
                    "folder-open",
                    cx,
                    |editor, w, cx| editor.choose_combine_paths(true, w, cx),
                )
                .justify_start(),
            )
            .child(
                combine_button(
                    "combine-menu-open",
                    "Add open files…",
                    "files",
                    cx,
                    |editor, w, cx| editor.show_combine_overlay(Overlay::OpenFiles, w, cx),
                )
                .justify_start()
                .enabled(self.session.docs().iter().any(|doc| !ws.has_open_doc(doc))),
            )
            .into_any_element()
    }

    fn combine_options_content(
        &self,
        ws: &Workspace,
        max_width: f32,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let close = |editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
            editor.dismiss_combine_overlay(w, cx);
        };
        col()
            .w(px(440_f32.min(max_width)))
            .child(overlay_heading("Combine options", cx))
            .child(
                col()
                    .id("combine-option-fields")
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(10.))
                    .p(px(20.))
                    .child(option_row(
                        "combine-reduce",
                        "Reduce file size",
                        "Compress the merged PDF after combining.",
                        ws.options.reduce_size,
                        c,
                        cx,
                        |editor| {
                            if let Some(ws) = editor.combine.as_mut() {
                                ws.options.reduce_size = !ws.options.reduce_size;
                            }
                        },
                    ))
                    .child(option_row(
                        "combine-skip",
                        "Skip unavailable files",
                        "Combine the remaining files if an input can’t be opened.",
                        ws.options.skip_unavailable,
                        c,
                        cx,
                        |editor| {
                            if let Some(ws) = editor.combine.as_mut() {
                                ws.options.skip_unavailable = !ws.options.skip_unavailable;
                            }
                        },
                    )),
            )
            .child(
                overlay_footer(c)
                    .child(combine_button("combine-options-done", "Done", "", cx, close).primary()),
            )
            .into_any_element()
    }

    fn combine_open_files_content(
        &self,
        ws: &Workspace,
        max_width: f32,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let close = |editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
            editor.dismiss_combine_overlay(w, cx);
        };
        col()
            .w(px(470_f32.min(max_width)))
            .child(overlay_heading("Add open files", cx))
            .child(
                col()
                    .id("combine-open-documents")
                    .min_h_0()
                    .max_h(px(270.))
                    .overflow_y_scroll()
                    .gap(px(3.))
                    .p(px(16.))
                    .children(
                        self.session
                            .docs()
                            .iter()
                            .filter(|doc| !ws.has_open_doc(doc))
                            .map(|doc| {
                                let id = doc.id;
                                let checked = ws.open_selection.contains(&id);
                                let name = doc.display_name();
                                ui::action_button(
                                    ("combine-open-doc", id.0),
                                    name.clone(),
                                    cx.listener(move |editor, _, _, cx| {
                                        if let Some(ws) = editor.combine.as_mut()
                                            && !ws.open_selection.remove(&id)
                                        {
                                            ws.open_selection.insert(id);
                                        }
                                        cx.notify();
                                    }),
                                )
                                .w_full()
                                .justify_start()
                                .h(px(37.))
                                .px(px(8.))
                                .gap(px(8.))
                                .selected(checked)
                                .child(icon(if checked { "square-check" } else { "square" }, 15.))
                                .child(div().min_w_0().truncate().child(name))
                            }),
                    ),
            )
            .child(
                overlay_footer(c)
                    .child(combine_button(
                        "combine-open-cancel",
                        "Cancel",
                        "",
                        cx,
                        close,
                    ))
                    .child(
                        combine_button(
                            "combine-open-confirm",
                            "Add files",
                            "",
                            cx,
                            |editor, w, cx| editor.add_open_sources(w, cx),
                        )
                        .primary()
                        .enabled(!ws.open_selection.is_empty()),
                    ),
            )
            .into_any_element()
    }

    fn combine_preview_content(
        &self,
        ws: &Workspace,
        key: PreviewKey,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let source = &ws.sources[&key.source];
        let SourceStatus::Ready(ready) = &source.status else {
            unreachable!("preview is available for ready files only")
        };
        let page = key.page;
        let page_count = ready.render.sizes.len();
        let presented = ws.presented_preview;
        let preview = match presented.and_then(|shown| ws.images.get(&shown)) {
            Some(Some(image)) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Some(None) => div()
                .text_color(c.muted)
                .child("Couldn’t display this page.")
                .into_any_element(),
            None => div()
                .text_color(c.muted)
                .child("Loading preview…")
                .into_any_element(),
        };
        col()
            .w(relative(0.84))
            .max_w(px(850.))
            .h(relative(0.90))
            .min_h_0()
            .bg(c.bg)
            .rounded(px(10.))
            .overflow_hidden()
            .child(overlay_heading(&source.name, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(16.))
                    .bg(c.canvas)
                    .child(preview),
            )
            .child(
                row()
                    .h(px(52.))
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        combine_icon(
                            "combine-preview-prev",
                            "Previous page",
                            "chevron-left",
                            cx,
                            move |editor, w, cx| {
                                editor.show_combine_overlay(
                                    Overlay::Preview(PreviewKey {
                                        page: page.saturating_sub(1),
                                        ..key
                                    }),
                                    w,
                                    cx,
                                );
                            },
                        )
                        .enabled(page > 0),
                    )
                    .child(format!(
                        "Page {} of {page_count}",
                        presented.map_or(page, |shown| shown.page) + 1
                    ))
                    .child(
                        combine_icon(
                            "combine-preview-next",
                            "Next page",
                            "chevron-right",
                            cx,
                            move |editor, w, cx| {
                                editor.show_combine_overlay(
                                    Overlay::Preview(PreviewKey {
                                        page: page + 1,
                                        ..key
                                    }),
                                    w,
                                    cx,
                                );
                            },
                        )
                        .enabled(page + 1 < page_count),
                    ),
            )
            .into_any_element()
    }
}

fn combine_empty(
    unadded_open_files: bool,
    locked: bool,
    dark: bool,
    compact: bool,
    cx: &Context<Editor>,
) -> Stateful<Div> {
    let c = Colors::new(dark);
    let formats = row()
        .gap(px(if compact { 5. } else { 8. }))
        .children(
            [
                FileLogo::Word("DOCX".into()),
                FileLogo::Excel("XLSX".into()),
                FileLogo::PowerPoint("PPTX".into()),
            ]
            .map(|logo| logo.view(compact, dark)),
        )
        .child(icon("arrow-right", if compact { 16. } else { 21. }).text_color(c.muted))
        .child(file_extension_icon(&"PDF".into(), 0xc43232, compact, dark));
    let actions = row()
        .w_full()
        .flex_wrap()
        .justify_center()
        .gap(px(8.))
        .child(
            combine_button(
                "combine-empty-add",
                "Add files",
                "plus",
                cx,
                |editor, w, cx| editor.choose_combine_paths(false, w, cx),
            )
            .primary()
            .enabled(!locked),
        )
        .child(
            combine_button(
                "combine-empty-open",
                "Add open files",
                "files",
                cx,
                |editor, w, cx| editor.show_combine_overlay(Overlay::OpenFiles, w, cx),
            )
            .outline()
            .enabled(!locked && unadded_open_files),
        );
    let card = col()
        // The card needs a hitbox for GPUI to apply the parent’s drag-over style.
        .group("combine-drop-card")
        .debug_selector(|| "combine-drop-card".to_string())
        .w_full()
        .max_w(px(556.))
        .flex_none()
        .items_center()
        .gap(px(if compact { 10. } else { 22. }))
        .px(px(if compact { 12. } else { 28. }))
        .py(px(if compact { 12. } else { 44. }))
        .rounded(px(16.))
        .border_1()
        .border_dashed()
        .border_color(c.ring)
        .bg(c.bg)
        .when(!locked, |card| {
            card.group_drag_over::<ExternalPaths>(DROP_AREA, |s| {
                s.border_color(rgb(0xea580c))
                    .bg(rgb(if dark { 0x301f16 } else { 0xfff7ed }))
            })
        })
        .child(formats)
        .child(
            col()
                .w_full()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(if compact { 17. } else { 21. }))
                        .line_height(px(if compact { 22. } else { 28. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Drop files here"),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_color(c.muted)
                        .line_height(px(18.))
                        .child("Combine PDFs, images, text, and Office files into one PDF."),
                ),
        )
        .child(actions);
    col()
        .id("combine-empty-scroll")
        .size_full()
        .overflow_y_scroll()
        .items_center()
        .p(px(if compact { 8. } else { INSET }))
        .child(ui::spacer())
        .child(card)
        .child(ui::spacer())
}

fn overlay_heading(title: &str, cx: &Context<Editor>) -> Div {
    row()
        .h(px(51.))
        .flex_none()
        .px(px(16.))
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.))
                .child(title.to_string()),
        )
        .child(combine_icon(
            "combine-overlay-close",
            "Close panel",
            "x",
            cx,
            |editor, w, cx| {
                editor.dismiss_combine_overlay(w, cx);
            },
        ))
}

fn overlay_footer(c: Colors) -> Div {
    row()
        .h(px(57.))
        .flex_none()
        .justify_end()
        .gap(px(8.))
        .px(px(16.))
        .bg(c.footer)
        .border_t_1()
        .border_color(c.line)
}

fn option_row(
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    checked: bool,
    colors: Colors,
    cx: &Context<Editor>,
    update: impl Fn(&mut Editor) + 'static,
) -> impl IntoElement {
    ui::action_button(
        id,
        label,
        cx.listener(move |editor, _, _, cx| {
            update(editor);
            cx.notify();
        }),
    )
    .w_full()
    .h(px(56.))
    .justify_start()
    .gap(px(10.))
    .px(px(8.))
    .selected(checked)
    .child(icon(if checked { "square-check" } else { "square" }, 16.))
    .child(
        col().items_start().child(label).child(
            div()
                .text_size(px(12.))
                .text_color(colors.muted)
                .child(detail),
        ),
    )
}

fn combine_button(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    cx: &Context<Editor>,
    callback: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ui::Button {
    ui::action_button(
        id,
        label,
        cx.listener(move |editor, _, w, cx| {
            cx.stop_propagation();
            callback(editor, w, cx);
            cx.notify();
        }),
    )
    .h(px(32.))
    .px(px(10.))
    .gap(px(6.))
    .font_weight(FontWeight::MEDIUM)
    .when(!glyph.is_empty(), |button| button.child(icon(glyph, 15.)))
    .child(label)
}

fn combine_icon(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    cx: &Context<Editor>,
    callback: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ui::Button {
    item_action(0, id, label, glyph, cx, callback).size(px(30.))
}

fn item_action(
    index: usize,
    id: &'static str,
    label: impl Into<SharedString>,
    glyph: &'static str,
    cx: &Context<Editor>,
    callback: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ui::Button {
    let label = label.into();
    let tip = label.clone();
    ui::action_button(
        (id, index),
        label,
        cx.listener(move |editor, _, w, cx| {
            cx.stop_propagation();
            callback(editor, w, cx);
            cx.notify();
        }),
    )
    .size(px(24.))
    .child(icon(glyph, 14.))
    .tip(tip)
}

#[cfg(all(test, debug_assertions))]
mod tests;
