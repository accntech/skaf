//! The dialog owns the working settings and the exact PDF shown in the preview.
use super::*;
mod preset;
mod printer;
mod submission;
mod validation;
pub(super) use desktop_shell::print::PreviewLayout;
use desktop_shell::print::{Mode, Options, PaperChoice, PreviewZoom, is_letter, paper_choices};
use skaf_pdf_engine::print::{
    self as pdf, Binding, BookletSubset, Content, Layout, Orientation, PageOrder, SizeMode, Subset,
    spool::{Duplex, Printer},
};
use skaf_pdf_engine::render::PageInfo;

mod backend;
mod picker;
mod plan;
mod view;

// Remember reusable printer settings only. Never carry a range or copy count to another PDF.
pub(crate) type PrintDefaults = HashMap<String, Preset>;

pub(crate) type Preset = desktop_shell::print::Preset<DocumentJob>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Pdf(DocId, u64),
    Docs(word::WordId, u64),
    Autofill(word::WordId, u64),
}

type RenderedDocs = ((bool, bool), Arc<Vec<u8>>, Vec<PageInfo>);

struct DocsState {
    snapshot: skaf_docs::print::PrintSource,
    has_markup: bool,
    markup: bool,
    rendered: Option<RenderedDocs>,
    pages: Vec<PageInfo>,
    autofill_records: Option<usize>,
}

// Only the same open document revision can reuse job-specific values.
#[derive(Clone)]
pub(crate) struct DocumentJob {
    source: Source,
    copies: u32,
    pages: Pages,
    range: String,
    sheets: String,
    subset: Subset,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Pages {
    #[default]
    All,
    Current,
    Range,
    Selection,
}

struct Fields {
    range: Entity<InputState>,
    scale: Entity<InputState>,
    tile: Entity<InputState>,
    overlap: Entity<InputState>,
    sheets: Entity<InputState>,
    copies: Entity<InputState>,
}

impl Fields {
    fn input(&self, field: plan::Field) -> &Entity<InputState> {
        match field {
            plan::Field::Range => &self.range,
            plan::Field::Scale => &self.scale,
            plan::Field::Tile => &self.tile,
            plan::Field::Overlap => &self.overlap,
            plan::Field::Sheets => &self.sheets,
        }
    }
}

enum JumpStyle {
    Instant,
    Animated,
}

#[derive(Default)]
enum PreviewMotion {
    #[default]
    User,
    Jump(motion::PageJump),
}

#[derive(Clone, Copy)]
enum ExpandedReveal {
    Idle,
    Requested { index: usize },
}

impl ExpandedReveal {
    fn targets(self, index: usize) -> bool {
        matches!(self, Self::Requested { index: target } if target == index)
    }
}

#[derive(Clone, Copy)]
enum ThumbScrollOwner {
    User,
    Following { expected: Pixels },
}

impl ThumbScrollOwner {
    fn follows(self, current: Pixels) -> bool {
        matches!(self, Self::Following { expected } if expected == current)
    }
}

#[derive(Clone, Copy, Default)]
enum PreviewPan {
    #[default]
    Idle,
    Dragging {
        start: Point<Pixels>,
        origin: Point<Pixels>,
    },
}

impl PreviewPan {
    fn active(self) -> bool {
        matches!(self, Self::Dragging { .. })
    }
}

enum PrinterCatalog {
    Discovering { _task: Task<()> },
    Ready(Vec<Printer>),
}

enum PrinterCapabilities {
    None,
    Loading { printer: String, _task: Task<()> },
    Ready(Vec<DriverChoice>),
}

enum PrintPresentation {
    Settings,
    Choosing(picker::Picker),
    ExpandedPreview,
}

enum PaperSelection {
    MatchDocument(PrinterPaper),
    Printer(PrinterPaper),
}

enum PrinterPaper {
    Default(usize),
    Selected {
        index: usize,
        preferred: PaperChoice,
    },
    Fallback {
        index: usize,
        preferred: PaperChoice,
    },
}

impl PrinterPaper {
    fn resolved(index: usize, paper: &PaperChoice, preferred: Option<PaperChoice>) -> Self {
        match preferred {
            Some(preferred)
                if desktop_shell::print::same_paper_size(paper.size, preferred.size) =>
            {
                Self::Selected { index, preferred }
            }
            Some(preferred) => Self::Fallback { index, preferred },
            None => Self::Default(index),
        }
    }

    fn index(&self) -> usize {
        match self {
            Self::Default(index) | Self::Selected { index, .. } | Self::Fallback { index, .. } => {
                *index
            }
        }
    }

    fn preferred(&self) -> Option<&PaperChoice> {
        match self {
            Self::Default(_) => None,
            Self::Selected { preferred, .. } | Self::Fallback { preferred, .. } => Some(preferred),
        }
    }
}

impl PaperSelection {
    fn printer_paper(&self) -> &PrinterPaper {
        match self {
            Self::MatchDocument(paper) | Self::Printer(paper) => paper,
        }
    }

    fn update_printer_paper(&mut self, paper: PrinterPaper) {
        match self {
            Self::MatchDocument(current) | Self::Printer(current) => *current = paper,
        }
    }
}

#[derive(Clone, Copy)]
enum SettingOrigin {
    Automatic,
    Explicit,
}

impl SettingOrigin {
    fn from_explicit(explicit: bool) -> Self {
        if explicit {
            Self::Explicit
        } else {
            Self::Automatic
        }
    }

    fn is_explicit(self) -> bool {
        matches!(self, Self::Explicit)
    }
}

pub(crate) struct Setup {
    source: Source,
    docs: Option<DocsState>,
    printer_catalog: PrinterCatalog,
    printer: Option<usize>,
    capabilities: PrinterCapabilities,
    papers: Vec<PaperChoice>,
    paper_selection: PaperSelection,
    letter_document: bool,
    sizing_origin: SettingOrigin,
    orientation_origin: SettingOrigin,
    changed: bool,
    can_save: bool,
    options: Options,
    fields: Fields,
    current: usize,
    selection: Vec<usize>,
    pages: Pages,
    subset: Subset,
    reverse: bool,
    more: bool,
    presentation: PrintPresentation,
    triggers: std::cell::RefCell<HashMap<&'static str, picker::Trigger>>,
    continuous: bool,
    preview_zoom: PreviewZoom,
    show_thumbs: bool,
    preview_scroll: ScrollHandle,
    inline_scroll: ScrollHandle,
    thumbs_scroll: ScrollHandle,
    preview_viewport: std::rc::Rc<Cell<Bounds<Pixels>>>,
    inline_viewport: std::rc::Rc<Cell<Bounds<Pixels>>>,
    expanded_sheet_offsets: std::rc::Rc<std::cell::RefCell<Vec<(f32, f32)>>>,
    inline_sheet_offsets: std::rc::Rc<std::cell::RefCell<Vec<(f32, f32)>>>,
    thumb_offsets: std::rc::Rc<std::cell::RefCell<Vec<(f32, f32)>>>,
    expanded_scroll_y: std::rc::Rc<Cell<Pixels>>,
    inline_scroll_y: std::rc::Rc<Cell<Pixels>>,
    expanded_motion: std::cell::RefCell<PreviewMotion>,
    inline_motion: std::cell::RefCell<PreviewMotion>,
    thumb_scroll_owner: Cell<ThumbScrollOwner>,
    expanded_reveal: Cell<ExpandedReveal>,
    preview_pan: PreviewPan,
    preview_wheel: ::ui::PageWheel,
    preview_raster: PreviewRaster,
    side_images: HashMap<usize, Arc<RenderImage>>,
    sheet_batch: RasterBatch,
    thumbs: HashMap<usize, Arc<RenderImage>>,
    thumb_batch: RasterBatch,
    reveal_error: std::rc::Rc<std::cell::Cell<bool>>,
    scroll: ScrollHandle,
    pub(super) show_preview: bool,
    index: usize,
    prepared: Option<backend::Prepared>,
    preview_issue: Option<PreviewIssue>,
    submission: Submission,
    preview_work: PreviewWork,
    #[cfg(test)]
    preview_gate: Option<tests::PreviewGate>,
    #[cfg(test)]
    submission_gate: Option<tests::SubmissionGate>,
}

struct DisplayedSheet {
    image: Arc<RenderImage>,
    sides: usize,
    spec: Option<String>,
}

#[derive(Default)]
enum PreviewRaster {
    #[default]
    Empty,
    Current(DisplayedSheet),
    Retained(DisplayedSheet),
}

impl PreviewRaster {
    fn displayed(&self) -> Option<&DisplayedSheet> {
        match self {
            Self::Current(sheet) | Self::Retained(sheet) => Some(sheet),
            Self::Empty => None,
        }
    }
}

struct PreviewIssue {
    message: String,
    field: Option<Entity<InputState>>,
}

enum PreviewWork {
    Idle,
    Preparing { request: Rc<()>, _task: Task<()> },
    RenderingSide { request: Rc<()>, _task: Task<()> },
}

impl PreviewWork {
    fn matches(&self, expected: &Rc<()>) -> bool {
        match self {
            Self::Preparing { request, .. } | Self::RenderingSide { request, .. } => {
                Rc::ptr_eq(request, expected)
            }
            Self::Idle => false,
        }
    }

    #[cfg(test)]
    fn take_task(&mut self) -> Option<Task<()>> {
        match std::mem::replace(self, Self::Idle) {
            Self::Preparing { _task, .. } | Self::RenderingSide { _task, .. } => Some(_task),
            Self::Idle => None,
        }
    }
}

enum RasterBatch {
    Idle,
    Rendering { request: Rc<()>, _task: Task<()> },
}

impl RasterBatch {
    fn matches(&self, expected: &Rc<()>) -> bool {
        matches!(self, Self::Rendering { request, .. } if Rc::ptr_eq(request, expected))
    }

    fn finish(&mut self, request: &Rc<()>) {
        if self.matches(request) {
            *self = Self::Idle;
        }
    }
}

enum Submission {
    Ready,
    Sending { notice: Option<String> },
    Failed(String),
}

impl Setup {
    pub(super) fn submitting(&self) -> bool {
        matches!(self.submission, Submission::Sending { .. })
    }

    fn submission_error(&self) -> Option<&str> {
        match &self.submission {
            Submission::Ready => None,
            Submission::Sending { notice } => notice.as_deref(),
            Submission::Failed(error) => Some(error),
        }
    }

    fn set_submission_error(&mut self, error: Option<String>) {
        match &mut self.submission {
            Submission::Sending { notice } => *notice = error,
            Submission::Ready | Submission::Failed(_) => {
                self.submission = error.map_or(Submission::Ready, Submission::Failed);
            }
        }
    }
}

// Only offer device settings advertised by this print queue.
struct DriverChoice {
    label: &'static str,
    option: pdf::spool::PrinterOption,
    selected: Option<usize>,
}

impl Setup {
    pub(super) fn is_docs(&self) -> bool {
        self.docs.is_some()
    }

    pub(super) fn collate(&self) -> bool {
        if self.is_docs() {
            self.options.collate
        } else {
            true
        }
    }

    fn problem(&self) -> Option<&str> {
        self.preview_issue.as_ref().map(|issue| issue.message.as_str())
    }

    fn invalid_field(&self) -> Option<&Entity<InputState>> {
        self.preview_issue.as_ref()?.field.as_ref()
    }

    fn fail_preview(&mut self, error: anyhow::Error) {
        let field = error
            .downcast_ref::<plan::PlanError>()
            .and_then(plan::PlanError::field)
            .map(|field| self.fields.input(field).clone());
        self.preview_issue = Some(PreviewIssue { message: error.to_string(), field });
    }

    fn printer(&self) -> Option<&Printer> {
        self.printer.and_then(|i| self.printers().get(i))
    }

    fn printers(&self) -> &[Printer] {
        match &self.printer_catalog {
            PrinterCatalog::Discovering { .. } => &[],
            PrinterCatalog::Ready(printers) => printers,
        }
    }

    #[cfg(test)]
    fn printers_mut(&mut self) -> &mut Vec<Printer> {
        if matches!(self.printer_catalog, PrinterCatalog::Discovering { .. }) {
            self.printer_catalog = PrinterCatalog::Ready(Vec::new());
        }
        match &mut self.printer_catalog {
            PrinterCatalog::Ready(printers) => printers,
            PrinterCatalog::Discovering { .. } => unreachable!("catalog made ready above"),
        }
    }

    fn discovering_printers(&self) -> bool {
        matches!(self.printer_catalog, PrinterCatalog::Discovering { .. })
    }

    fn loading_driver(&self) -> bool {
        matches!(self.capabilities, PrinterCapabilities::Loading { .. })
    }

    fn driver_choices(&self) -> &[DriverChoice] {
        match &self.capabilities {
            PrinterCapabilities::Ready(choices) => choices,
            _ => &[],
        }
    }

    fn driver_choice_mut(&mut self, index: usize) -> Option<&mut DriverChoice> {
        match &mut self.capabilities {
            PrinterCapabilities::Ready(choices) => choices.get_mut(index),
            _ => None,
        }
    }


    fn match_document(&self) -> bool {
        matches!(self.paper_selection, PaperSelection::MatchDocument(_))
    }

    fn paper_index(&self) -> usize {
        self.paper_selection.printer_paper().index()
    }

    fn selected_paper(&self) -> &PaperChoice {
        &self.papers[self.paper_index()]
    }

    pub(super) fn paper_label(&self) -> String {
        if !self.match_document() {
            return self.selected_paper().label.clone();
        }
        let sizes: Vec<(f64, f64)> = if let Some(job) = &self.prepared {
            job.sheets().iter().map(|s| s.size).collect()
        } else if let Some(docs) = &self.docs {
            docs.pages
                .iter()
                .map(|p| (f64::from(p.width), f64::from(p.height)))
                .collect()
        } else {
            Vec::new()
        };
        let Some(&first) = sizes.first() else {
            return "Match document".into();
        };
        let portrait = |(w, h): (f64, f64)| (w.min(h), w.max(h));
        let base = portrait(first);
        let uniform = sizes.iter().all(|&s| {
            let s = portrait(s);
            (s.0 - base.0).abs() <= 1.0 && (s.1 - base.1).abs() <= 1.0
        });
        if !uniform {
            return "Mixed paper sizes".into();
        }
        pdf::matching_paper(base)
            .map(|i| pdf::PAPERS[i].0.to_string())
            .unwrap_or_else(|| {
                format!("{:.1} × {:.1} mm", base.0 * 25.4 / 72., base.1 * 25.4 / 72.)
            })
    }

    fn effective_paper(&self, pages: &[PageInfo]) -> (f64, f64) {
        if self.match_document()
            && let Some(first) = pages.first()
        {
            let (w, h) = (f64::from(first.width), f64::from(first.height));
            if w.is_finite() && h.is_finite() && w >= 72. && h >= 72. {
                return (w.min(h), w.max(h));
            }
        }
        self.selected_paper().size
    }

    fn drop_if_unused(image: Arc<RenderImage>, cx: &mut Context<Editor>) {
        if Arc::strong_count(&image) == 1 {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }

    fn set_current_image(
        &mut self,
        index: usize,
        image: Arc<RenderImage>,
        cx: &mut Context<Editor>,
    ) {
        let Some(job) = &self.prepared else { return };
        let current = DisplayedSheet {
            image: image.clone(),
            sides: job.sheets().len(),
            spec: self.sheet_spec(false),
        };
        let previous = std::mem::replace(&mut self.preview_raster, PreviewRaster::Current(current));
        if let PreviewRaster::Current(old) | PreviewRaster::Retained(old) = previous {
            Self::drop_if_unused(old.image, cx);
        }
        if let Some(old) = self.side_images.insert(index, image) {
            Self::drop_if_unused(old, cx);
        }
        self.prune_side_images(cx);
    }

    fn prune_side_images(&mut self, cx: &mut Context<Editor>) {
        const MAX_CACHED_SIDES: usize = 12;
        while self.side_images.len() > MAX_CACHED_SIDES {
            let Some(&farthest) = self
                .side_images
                .keys()
                .max_by_key(|&&i| i.abs_diff(self.index))
            else {
                break;
            };
            if let Some(old) = self.side_images.remove(&farthest) {
                Self::drop_if_unused(old, cx);
            }
        }
    }

    fn current_image(&self) -> Option<&Arc<RenderImage>> {
        match &self.preview_raster {
            PreviewRaster::Current(sheet) => Some(&sheet.image),
            _ => None,
        }
    }

    fn retain_displayed(&mut self) {
        if matches!(self.preview_raster, PreviewRaster::Current(_))
            && let PreviewRaster::Current(sheet) = std::mem::take(&mut self.preview_raster)
        {
            self.preview_raster = PreviewRaster::Retained(sheet);
        }
    }

    fn clear_retained(&mut self, cx: &mut Context<Editor>) {
        if matches!(self.preview_raster, PreviewRaster::Retained(_))
            && let PreviewRaster::Retained(sheet) = std::mem::take(&mut self.preview_raster)
        {
            Self::drop_if_unused(sheet.image, cx);
        }
    }

    fn clear_side_images(&mut self, cx: &mut Context<Editor>) {
        self.sheet_batch = RasterBatch::Idle;
        let old: Vec<_> = self.side_images.drain().map(|(_, image)| image).collect();
        for image in old {
            Self::drop_if_unused(image, cx);
        }
    }

    fn clear_thumbs(&mut self, cx: &mut Context<Editor>) {
        self.thumb_batch = RasterBatch::Idle;
        let old: Vec<_> = self.thumbs.drain().map(|(_, image)| image).collect();
        for image in old {
            Self::drop_if_unused(image, cx);
        }
    }

    fn displayed_for(&self, index: usize) -> Option<&Arc<RenderImage>> {
        self.side_images
            .get(&index)
            .or_else(|| {
                (index == self.index)
                    .then_some(self.current_image())
                    .flatten()
            })
            .or_else(|| self.thumbs.get(&index))
    }

    fn fallback_image(&self) -> Option<&Arc<RenderImage>> {
        self.current_image()
            .or_else(|| self.side_images.get(&self.index))
            .or_else(|| self.thumbs.get(&self.index))
            .or_else(|| self.preview_raster.displayed().map(|sheet| &sheet.image))
    }

    fn continuous_window(&self, total: usize) -> std::ops::Range<usize> {
        let start = self.index.saturating_sub(2);
        let end = (self.index + 4).min(total);
        start..end
    }

    fn follow_thumbnail(&self) {
        self.thumb_scroll_owner.set(ThumbScrollOwner::Following {
            expected: self.thumbs_scroll.offset().y,
        });
    }

    fn request_expanded_reveal(&self, index: usize) {
        self.expanded_reveal
            .set(ExpandedReveal::Requested { index });
    }

    fn cancel_preview_pan(&mut self) -> bool {
        std::mem::take(&mut self.preview_pan).active()
    }

    fn thumbnail_offset(&self, index: usize) -> Pixels {
        let offsets = self.thumb_offsets.borrow();
        let Some(&(item_top, item_h)) = offsets.get(index) else {
            return self.thumbs_scroll.offset().y;
        };
        let height = f32::from(self.thumbs_scroll.bounds().size.height).max(item_h + 34.);
        let max_scroll = f32::from(self.thumbs_scroll.max_offset().y).max(0.);
        let current = -f32::from(self.thumbs_scroll.offset().y);
        let min_top = (item_top + item_h + 20. - height).max(0.);
        let max_top = (item_top - 14.).max(0.);
        let clamped = if min_top <= max_top {
            current.clamp(min_top, max_top)
        } else {
            max_top
        };
        px(-clamped.min(max_scroll))
    }

    fn start_continuous_jump(&self, style: JumpStyle, cx: &App) {
        if !self.continuous {
            return;
        }
        let (scroll, motion) = if self.preview_expanded() {
            (&self.preview_scroll, &self.expanded_motion)
        } else {
            (&self.inline_scroll, &self.inline_motion)
        };
        *motion.borrow_mut() = PreviewMotion::Jump(match style {
            JumpStyle::Instant => motion::PageJump::Instant,
            JumpStyle::Animated => motion::PageJump::animated(scroll.offset(), cx),
        });
    }

    fn continuous_motion(&self, expanded: bool) -> &std::cell::RefCell<PreviewMotion> {
        if expanded {
            &self.expanded_motion
        } else {
            &self.inline_motion
        }
    }

    fn user_controls_continuous_scroll(&self, expanded: bool) {
        *self.continuous_motion(expanded).borrow_mut() = PreviewMotion::User;
    }

    fn is_jumping(&self, expanded: bool) -> bool {
        matches!(
            *self.continuous_motion(expanded).borrow(),
            PreviewMotion::Jump(_)
        )
    }

    fn apply_continuous_jump(&self, expanded: bool, max_scroll: f32, window: &Window, cx: &App) {
        let (scroll, offsets, last_y) = if expanded {
            (
                &self.preview_scroll,
                &self.expanded_sheet_offsets,
                &self.expanded_scroll_y,
            )
        } else {
            (
                &self.inline_scroll,
                &self.inline_sheet_offsets,
                &self.inline_scroll_y,
            )
        };
        let mut motion = self.continuous_motion(expanded).borrow_mut();
        let PreviewMotion::Jump(jump) = &*motion else {
            return;
        };
        let Some(&(top, _)) = offsets.borrow().get(self.index) else {
            *motion = PreviewMotion::User;
            return;
        };
        let target_y = px(-top.clamp(0., max_scroll.max(0.)));
        let target = point(scroll.offset().x, target_y);
        let next = jump.offset(target, window, cx);
        scroll.set_offset(next);
        last_y.set(next.y);
        if (f32::from(next.y) - f32::from(target_y)).abs() <= 0.5 {
            *motion = PreviewMotion::User;
        }
    }

    fn visible_continuous_index(&self, expanded: bool) -> Option<usize> {
        let (scroll, offsets, viewport) = if expanded {
            (
                &self.preview_scroll,
                &self.expanded_sheet_offsets,
                self.preview_viewport.get().size.height,
            )
        } else {
            (
                &self.inline_scroll,
                &self.inline_sheet_offsets,
                self.inline_viewport.get().size.height,
            )
        };
        let offsets = offsets.borrow();
        if offsets.is_empty() {
            return None;
        }
        let scroll_y = (-f32::from(scroll.offset().y)).max(0.);
        let max_scroll = f32::from(scroll.max_offset().y).max(0.);
        if max_scroll > 0. && scroll_y >= max_scroll - 2. {
            return Some(offsets.len() - 1);
        }
        let probe = scroll_y + f32::from(viewport).max(80.) * 0.35;
        offsets
            .iter()
            .enumerate()
            .find(|(_, (top, height))| probe <= *top + *height)
            .map(|(i, _)| i)
            .or_else(|| Some(offsets.len() - 1))
    }

    fn thumb_window(&self, total: usize) -> std::ops::Range<usize> {
        const MAX_RENDERED_THUMBS: usize = 24;
        if total <= MAX_RENDERED_THUMBS {
            return 0..total;
        }
        let start = self
            .index
            .saturating_sub(MAX_RENDERED_THUMBS / 2)
            .min(total - MAX_RENDERED_THUMBS);
        start..(start + MAX_RENDERED_THUMBS)
    }
}

impl Editor {
    fn print_setup(&mut self) -> Option<&mut Setup> {
        self.dialog.as_mut()?.body.print_mut()
    }

    fn focus_print_range(&self, previous: Pages, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.dialog.as_ref().and_then(|dialog| dialog.body.print()) else {
            return;
        };
        let pages = match setup.source {
            Source::Pdf(..) => self.doc().map(|doc| doc.info.pages.as_slice()),
            Source::Docs(..) | Source::Autofill(..) => {
                setup.docs.as_ref().map(|d| d.pages.as_slice())
            }
        };
        let Some(pages) = pages else { return };
        setup.fields.range.update(cx, |field, cx| {
            if field.value().trim().is_empty() {
                field.set_value(setup.range_seed(previous, pages), w, cx);
            }
            setup.reveal_error.set(field.value().trim().is_empty());
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    pub(super) fn start_print(
        &mut self,
        autofill: Option<(WordDocument, usize)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let (source, docs, can_save, letter_document, remembered_range, current, selection) =
            if let Some(doc) = self.doc() {
                ensure!(doc.allows_printing(), "This PDF does not allow printing.");
                let source = Source::Pdf(doc.id, doc.edit_generation());
                let can_save = backend::can_save(doc);
                let pages = &doc.info.pages;
                let letter_document = !pages.is_empty()
                    && pages
                        .iter()
                        .all(|page| is_letter((f64::from(page.width), f64::from(page.height))));
                let remembered_range = self
                    .workspace
                    .primary
                    .tabs
                    .get(&doc.id)
                    .and_then(|view| view.print_range.as_ref())
                    .filter(|range| plan::range_pages(pages, range, Subset::All, false).is_ok())
                    .cloned()
                    .unwrap_or_default();
                let selection = self
                    .selection
                    .iter()
                    .copied()
                    .filter(|_| self.grid() || self.selection.len() > 1)
                    .collect();
                (
                    source,
                    None,
                    can_save,
                    letter_document,
                    remembered_range,
                    self.page(),
                    selection,
                )
            } else if let Some(id) = self.active_word() {
                if autofill.is_none() {
                    let _ = self.commit_word_equation(w, cx);
                }
                let word::printing::PrintRequest {
                    revision,
                    snapshot,
                    pages,
                    current,
                    selection,
                    range,
                    letter: letter_document,
                    autofill_records,
                } = self
                    .print_request(id, autofill, |i, width, height| PageInfo {
                        width,
                        height,
                        label: (i + 1).to_string(),
                        crop: [0., 0., width, height],
                        rotation: 0,
                    })
                    .context("Open a document to print.")?;
                let source = if autofill_records.is_some() {
                    Source::Autofill(id, revision)
                } else {
                    Source::Docs(id, revision)
                };
                let remembered_range = range
                    .filter(|range| plan::range_pages(&pages, range, Subset::All, false).is_ok())
                    .unwrap_or_default();
                let has_markup = snapshot.has_markup();
                let markup = has_markup && snapshot.print_markup();
                (
                    source,
                    Some(DocsState {
                        snapshot,
                        has_markup,
                        markup,
                        rendered: None,
                        pages,
                        autofill_records,
                    }),
                    true,
                    letter_document,
                    remembered_range,
                    current,
                    selection,
                )
            } else {
                anyhow::bail!("Open a document to print.");
            };
        let is_docs = docs.is_some();
        let mut field = |initial: &str, hint: &'static str, copies: bool| {
            let input = cx.new(|cx| {
                let state = InputState::new(w, cx)
                    .default_value(initial.to_owned())
                    .placeholder(hint);
                if copies {
                    state.validate(|text, _| digits_only(text))
                } else {
                    state
                }
            });
            cx.subscribe_in(&input, w, move |editor, _, ev, w, cx| {
                if matches!(ev, InputEvent::Change) {
                    if let Some(s) = editor.print_setup() {
                        s.set_submission_error(None);
                    }
                    if !copies {
                        if let Some(s) = editor.print_setup() {
                            s.changed = true;
                        }
                        editor.refresh_print(w, cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            input
        };
        let fields = Fields {
            range: field(&remembered_range, "1, 3-5, 8", false),
            scale: field("100", "100", false),
            tile: field("100", "100", false),
            overlap: field("5", "0", false),
            sheets: field("", "All sheets", false),
            copies: field("1", "1", true),
        };
        let search = cx.background_spawn(async { backend::discover() });
        let discovering = cx.spawn_in(w, async move |editor, cx| {
            let printers = search.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    let Some(setup) = e.dialog.as_mut().and_then(|d| d.body.print_mut()) else {
                        return;
                    };
                    let preferred = printers
                        .iter()
                        .position(|p| Some(&p.name) == e.prefs.last_printer.as_ref())
                        .or_else(|| printers.iter().position(|p| p.default));
                    setup.printer_catalog = PrinterCatalog::Ready(printers);
                    if preferred.is_some() {
                        setup.load_printer(preferred, &e.prefs.printing, w, cx);
                        e.refresh_print(w, cx);
                    }
                    cx.notify();
                })
            });
        });
        let (papers, paper) = paper_choices(Vec::new(), None, None, None, letter_document);
        let mut options = Options::from_preset::<DocumentJob>(None, letter_document);
        let default_paper = PrinterPaper::Default(paper);
        if is_docs {
            options.sizing = SizeMode::Actual;
            options.orientation = Orientation::Auto;
            options.mode = Mode::Size;
        }
        let setup = Setup {
            source,
            docs,
            printer_catalog: PrinterCatalog::Discovering { _task: discovering },
            printer: None,
            capabilities: PrinterCapabilities::None,
            papers,
            paper_selection: if is_docs {
                PaperSelection::MatchDocument(default_paper)
            } else {
                PaperSelection::Printer(default_paper)
            },
            letter_document,
            sizing_origin: SettingOrigin::Automatic,
            orientation_origin: SettingOrigin::Automatic,
            changed: false,
            can_save,
            options,
            fields,
            current,
            selection,
            pages: Pages::All,
            subset: Subset::All,
            reverse: false,
            more: false,
            presentation: PrintPresentation::Settings,
            triggers: Default::default(),
            continuous: true,
            preview_zoom: PreviewZoom::Fit,
            show_thumbs: true,
            preview_scroll: Default::default(),
            inline_scroll: Default::default(),
            thumbs_scroll: ScrollHandle::new(),
            preview_viewport: Default::default(),
            inline_viewport: Default::default(),
            expanded_sheet_offsets: Default::default(),
            inline_sheet_offsets: Default::default(),
            thumb_offsets: Default::default(),
            expanded_scroll_y: Default::default(),
            inline_scroll_y: Default::default(),
            expanded_motion: Default::default(),
            inline_motion: Default::default(),
            thumb_scroll_owner: Cell::new(ThumbScrollOwner::User),
            expanded_reveal: Cell::new(ExpandedReveal::Idle),
            preview_pan: PreviewPan::Idle,
            preview_wheel: ::ui::PageWheel::default(),
            preview_raster: PreviewRaster::Empty,
            side_images: HashMap::new(),
            sheet_batch: RasterBatch::Idle,
            thumbs: HashMap::new(),
            thumb_batch: RasterBatch::Idle,
            reveal_error: Default::default(),
            scroll: ScrollHandle::new(),
            show_preview: false,
            index: 0,
            prepared: None,
            preview_issue: None,
            submission: Submission::Ready,
            preview_work: PreviewWork::Idle,
            #[cfg(test)]
            preview_gate: None,
            #[cfg(test)]
            submission_gate: None,
        };
        self.dialog.as_mut().context("Print dialog closed.")?.body =
            DialogBody::Print(Box::new(setup));
        self.refresh_print(w, cx);
        Ok(())
    }

    fn remember_print_range(&mut self, cx: &App) {
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.body.print()) else {
            return;
        };
        if setup.pages != Pages::Range {
            return;
        }
        let range = setup.fields.range.read(cx).value();
        if range.trim().is_empty() {
            return;
        }
        match setup.source {
            Source::Pdf(id, generation) => {
                let Some(doc) = self.doc() else { return };
                if (doc.id, doc.edit_generation()) != (id, generation) {
                    return;
                }
                let previous = self
                    .workspace
                    .primary
                    .tabs
                    .get(&id)
                    .and_then(|view| view.print_range.as_ref());
                if previous.map(String::as_str) != Some(range.as_ref())
                    && plan::range_pages(&doc.info.pages, &range, Subset::All, false).is_ok()
                {
                    self.workspace.primary.tabs.view_mut(id).print_range = Some(range.to_string());
                }
            }
            Source::Docs(id, rev) => {
                let Some(docs) = setup.docs.as_ref() else {
                    return;
                };
                if plan::range_pages(&docs.pages, &range, Subset::All, false).is_ok() {
                    WordPrintingExt::remember_print_range(self, id, rev, &range);
                }
            }
            Source::Autofill(..) => {}
        }
    }

    fn refresh_print(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember_print_range(cx);
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.body.print()) else {
            return;
        };
        match setup.source {
            Source::Pdf(..) => self.refresh_pdf_print(w, cx),
            Source::Docs(id, rev) | Source::Autofill(id, rev) => {
                self.refresh_docs_print(id, rev, w, cx);
            }
        }
    }

    fn refresh_pdf_print(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.body.print()) else {
            return;
        };
        let plan = self
            .doc()
            .context("The source PDF was closed.")
            .and_then(|doc| {
                let plan = setup.plan_pdf(doc, cx)?;
                Ok((
                    plan,
                    backend::capture(&self.workspace.primary.session, doc.id)?,
                ))
            });
        let Some(setup) = self.print_setup() else {
            return;
        };
        setup.preview_work = PreviewWork::Idle;
        setup.retain_displayed();
        setup.clear_side_images(cx);
        setup.clear_thumbs(cx);
        setup.cancel_preview_pan();
        setup.prepared = None;
        setup.preview_issue = None;
        setup.set_submission_error(None);
        cx.notify();
        let (plan, snapshot) = match plan {
            Ok(plan) => plan,
            Err(error) => {
                setup.clear_retained(cx);
                setup.fail_preview(error);
                return;
            }
        };
        let index = setup.index;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        // Keeping the task in the dialog cancels obsolete updates and the debounce timer.
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        let request = Rc::new(());
        let expected = request.clone();
        let task = cx.spawn_in(w, async move |editor, cx| {
            timer.await;
            let result = cx
                .background_spawn(async move {
                    let job =
                        backend::prepare(snapshot, &plan.settings, plan.booklet_range, false)?;
                    let index = index.min(job.sheets().len().saturating_sub(1));
                    let image = job.preview(index)?;
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.hold(&image).await?;
                    }
                    Ok::<_, anyhow::Error>((job, index, image))
                })
                .await;
            let _ = cx.update(|_, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(setup) = editor
                        .print_setup()
                        .filter(|setup| setup.preview_work.matches(&expected))
                    else {
                        return;
                    };
                    setup.preview_work = PreviewWork::Idle;
                    match result {
                        Ok((job, index, image)) => {
                            setup.index = index;
                            setup.prepared = Some(job);
                            setup.set_current_image(index, image, cx);
                            let should_thumbs = setup.preview_expanded() && setup.show_thumbs;
                            let should_continuous = setup.continuous;
                            if should_thumbs {
                                editor.ensure_print_thumbs(cx);
                            }
                            if should_continuous {
                                editor.ensure_continuous_sheets(cx);
                            }
                        }
                        Err(err) => {
                            setup.clear_retained(cx);
                            setup.fail_preview(err);
                        }
                    }
                    cx.notify();
                })
            });
        });
        setup.preview_work = PreviewWork::Preparing { request, _task: task };
    }

    fn refresh_docs_print(
        &mut self,
        id: word::WordId,
        rev: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_error = self.print_tab(id, rev).err();
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.body.print()) else {
            return;
        };
        let Some(docs) = setup.docs.as_ref() else {
            return;
        };
        let key = (docs.markup, setup.printer.is_none());
        let cached = docs
            .rendered
            .as_ref()
            .filter(|(cached_key, ..)| *cached_key == key)
            .map(|(_, bytes, pages)| (bytes.clone(), pages.clone()));
        let snapshot = docs.snapshot.clone();
        let match_document = setup.match_document();
        let input = setup.docs_plan_input(cx);
        let cached_plan = if let Some(error) = active_error {
            Err(error)
        } else if let Some((bytes, pages)) = cached {
            input
                .resolve(&pages)
                .map(|plan| (Some((bytes, plan)), None))
                .map_err(anyhow::Error::from)
        } else {
            Ok((None, Some(snapshot)))
        };
        let Some(setup) = self.print_setup() else {
            return;
        };
        setup.preview_work = PreviewWork::Idle;
        setup.retain_displayed();
        setup.clear_side_images(cx);
        setup.clear_thumbs(cx);
        setup.cancel_preview_pan();
        setup.prepared = None;
        setup.preview_issue = None;
        setup.set_submission_error(None);
        cx.notify();
        let (cached_job, source_to_render) = match cached_plan {
            Ok(pair) => pair,
            Err(error) => {
                setup.clear_retained(cx);
                setup.fail_preview(error);
                return;
            }
        };
        let index = setup.index;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        let request = Rc::new(());
        let expected = request.clone();
        let task = cx.spawn_in(w, async move |editor, cx| {
            timer.await;
            let result = cx
                .background_spawn(async move {
                    let (bytes, plan, rendered) = if let Some((bytes, plan)) = cached_job {
                        (bytes, plan, None)
                    } else {
                        let source = source_to_render.context("Document unavailable.")?;
                        let bytes = Arc::new(source.render_pdf(key.0, key.1)?);
                        let pages = backend::page_infos(bytes.clone())?;
                        let plan = match input.resolve(&pages) {
                            Ok(plan) => plan,
                            Err(err) => {
                                return Ok::<_, anyhow::Error>((
                                    Err(anyhow::Error::from(err)),
                                    Some((key, bytes, pages)),
                                ));
                            }
                        };
                        (bytes.clone(), plan, Some((key, bytes, pages)))
                    };
                    let job = backend::prepare(
                        backend::from_pdf_bytes(bytes),
                        &plan.settings,
                        plan.booklet_range,
                        match_document,
                    )?;
                    let index = index.min(job.sheets().len().saturating_sub(1));
                    let image = job.preview(index)?;
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.hold(&image).await?;
                    }
                    Ok((Ok((job, index, image)), rendered))
                })
                .await;
            let _ = cx.update(|_, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(setup) = editor
                        .print_setup()
                        .filter(|setup| setup.preview_work.matches(&expected))
                    else {
                        return;
                    };
                    setup.preview_work = PreviewWork::Idle;
                    match result {
                        Ok((outcome, rendered)) => {
                            if let Some((rendered_key, bytes, pages)) = rendered
                                && let Some(docs) = &mut setup.docs
                            {
                                docs.pages = pages.clone();
                                docs.rendered = Some((rendered_key, bytes, pages));
                            }
                            match outcome {
                                Ok((job, index, image)) => {
                                    setup.index = index;
                                    setup.prepared = Some(job);
                                    setup.set_current_image(index, image, cx);
                                    let should_thumbs = setup.preview_expanded() && setup.show_thumbs;
                                    let should_continuous = setup.continuous;
                                    if should_thumbs {
                                        editor.ensure_print_thumbs(cx);
                                    }
                                    if should_continuous {
                                        editor.ensure_continuous_sheets(cx);
                                    }
                                }
                                Err(err) => {
                                    setup.clear_retained(cx);
                                    setup.fail_preview(err);
                                }
                            }
                        }
                        Err(err) => {
                            setup.clear_retained(cx);
                            setup.fail_preview(err);
                        }
                    }
                    cx.notify();
                })
            });
        });
        setup.preview_work = PreviewWork::Preparing { request, _task: task };
    }

    fn preview_side(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(setup) = self.print_setup() else {
            return;
        };
        let Some(job) = setup.prepared.clone() else {
            return;
        };
        if index >= job.sheets().len() || index == setup.index {
            return;
        }
        setup.index = index;
        setup.cancel_preview_pan();
        setup.preview_issue = None;
        setup.start_continuous_jump(JumpStyle::Animated, cx);
        if setup.preview_expanded() && setup.show_thumbs {
            setup.follow_thumbnail();
        }
        let should_thumbs = setup.preview_expanded() && setup.show_thumbs;
        let should_continuous = setup.continuous;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        #[cfg(not(test))]
        let gate: Option<()> = None;
        let cached = gate
            .is_none()
            .then(|| setup.side_images.get(&index).cloned())
            .flatten();
        setup.retain_displayed();
        let request = Rc::new(());
        let expected = request.clone();
        let timer = cx.background_executor().timer(Duration::from_millis(45));
        let task = cx.spawn(async move |editor, cx| {
            timer.await;
            let result = if let Some(image) = cached {
                Ok(image)
            } else {
                cx.background_spawn(async move {
                    let image = job.preview(index)?;
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.hold(&image).await?;
                    }
                    Ok::<_, anyhow::Error>(image)
                })
                .await
            };
            let _ = editor.update(cx, |editor, cx| {
                let Some(setup) = editor
                    .print_setup()
                    .filter(|setup| setup.preview_work.matches(&expected))
                else {
                    return;
                };
                setup.preview_work = PreviewWork::Idle;
                match result {
                    Ok(image) => {
                        setup.set_current_image(index, image, cx);
                        if setup.continuous {
                            editor.ensure_continuous_sheets(cx);
                        }
                    }
                    Err(err) => {
                        setup.clear_retained(cx);
                        setup.fail_preview(err);
                    }
                }
                cx.notify();
            });
        });
        setup.preview_work = PreviewWork::RenderingSide { request, _task: task };
        if should_thumbs {
            self.ensure_print_thumbs(cx);
        }
        if should_continuous {
            self.ensure_continuous_sheets(cx);
        }
        cx.notify();
    }

    fn sync_continuous_index(&mut self, expanded: bool, cx: &mut Context<Self>) {
        let Some(setup) = self.print_setup() else {
            return;
        };
        if !setup.continuous || setup.is_jumping(expanded) {
            return;
        }
        let Some(visible) = setup.visible_continuous_index(expanded) else {
            return;
        };
        if visible == setup.index {
            return;
        }
        setup.index = visible;
        if expanded && setup.show_thumbs {
            setup.follow_thumbnail();
        }
        if let Some(cached) = setup.side_images.get(&visible).cloned() {
            setup.set_current_image(visible, cached, cx);
        }
        let should_thumbs = setup.preview_expanded() && setup.show_thumbs;
        if should_thumbs {
            self.ensure_print_thumbs(cx);
        }
        self.ensure_continuous_sheets(cx);
        cx.notify();
    }

    fn ensure_continuous_sheets(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.print_setup() else {
            return;
        };
        if !setup.continuous {
            return;
        }
        #[cfg(test)]
        if setup.preview_gate.is_some() {
            return;
        }
        let Some(job) = setup.prepared.clone() else {
            return;
        };
        let total = job.sheets().len();
        if total <= 1 {
            return;
        }
        let missing: Vec<usize> = setup
            .continuous_window(total)
            .filter(|i| !setup.side_images.contains_key(i))
            .collect();
        if missing.is_empty() {
            return;
        }
        let request = Rc::new(());
        let expected = request.clone();
        let task = cx.spawn(async move |editor, cx| {
            for index in missing {
                let job = job.clone();
                let rendered = cx.background_spawn(async move { job.preview(index) }).await;
                let keep_going = editor
                    .update(cx, |editor, cx| {
                        let Some(setup) = editor
                            .print_setup()
                            .filter(|s| s.sheet_batch.matches(&expected))
                        else {
                            return false;
                        };
                        if let Ok(image) = rendered {
                            if index == setup.index && setup.current_image().is_none() {
                                setup.set_current_image(index, image, cx);
                            } else {
                                if let Some(old) = setup.side_images.insert(index, image) {
                                    Setup::drop_if_unused(old, cx);
                                }
                                setup.prune_side_images(cx);
                            }
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            let _ = editor.update(cx, |editor, _| {
                if let Some(setup) = editor.print_setup() {
                    setup.sheet_batch.finish(&expected);
                }
            });
        });
        setup.sheet_batch = RasterBatch::Rendering { request, _task: task };
    }

    fn ensure_print_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.print_setup() else {
            return;
        };
        if !setup.preview_expanded() || !setup.show_thumbs {
            return;
        }
        let Some(job) = setup.prepared.clone() else {
            return;
        };
        let total = job.sheets().len();
        if total <= 1 {
            return;
        }
        let missing: Vec<usize> = setup
            .thumb_window(total)
            .filter(|i| !setup.thumbs.contains_key(i))
            .collect();
        if missing.is_empty() {
            return;
        }
        let request = Rc::new(());
        let expected = request.clone();
        let task = cx.spawn(async move |editor, cx| {
            for index in missing {
                let job = job.clone();
                let rendered = cx
                    .background_spawn(async move { job.thumbnail(index) })
                    .await;
                let keep_going = editor
                    .update(cx, |editor, cx| {
                        let Some(setup) = editor
                            .print_setup()
                            .filter(|s| s.thumb_batch.matches(&expected))
                        else {
                            return false;
                        };
                        if let Ok(image) = rendered {
                            setup.thumbs.insert(index, image);
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            let _ = editor.update(cx, |editor, _| {
                if let Some(setup) = editor.print_setup() {
                    setup.thumb_batch.finish(&expected);
                }
            });
        });
        setup.thumb_batch = RasterBatch::Rendering { request, _task: task };
    }
}

#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod tests;
