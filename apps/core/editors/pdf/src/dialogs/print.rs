//! The dialog owns the working settings and the exact PDF shown in the preview.
use super::*;
mod preset;
mod printer;
mod submission;
mod validation;
use preset::{is_letter, paper_choices};
use serde::{Deserialize, Serialize};
use skaf_pdf_engine::print::{
    self as pdf, Binding, BookletSubset, Content, Layout, Orientation, PAPERS, PageOrder, SizeMode,
    Subset,
    spool::{Duplex, Printer},
};
use skaf_pdf_engine::render::PageInfo;

mod backend;
mod picker;
mod plan;
mod view;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PreviewLayout {
    Below,
    Beside,
    Inset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum PreviewZoom {
    #[default]
    Fit,
    Percent(u16),
}

impl PreviewZoom {
    const STEPS: &[u16] = &[75, 100, 125, 150, 200];

    fn factor(self) -> f32 {
        match self {
            Self::Fit => 1.0,
            Self::Percent(percent) => f32::from(percent) / 100.,
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::Fit => "Fit".into(),
            Self::Percent(percent) => format!("{percent}%").into(),
        }
    }

    fn is_zoomed(self) -> bool {
        matches!(self, Self::Percent(percent) if percent > 100)
    }

    fn toggle(self) -> Self {
        match self {
            Self::Fit => Self::Percent(150),
            Self::Percent(_) => Self::Fit,
        }
    }

    fn zoom_in(self) -> Self {
        match self {
            Self::Fit => Self::Percent(125),
            Self::Percent(percent) => Self::STEPS
                .iter()
                .copied()
                .find(|&step| step > percent)
                .map_or(Self::Percent(200), Self::Percent),
        }
    }

    fn zoom_out(self) -> Self {
        match self {
            Self::Fit => Self::Percent(75),
            Self::Percent(100 | 125) => Self::Fit,
            Self::Percent(percent) => Self::STEPS
                .iter()
                .rev()
                .copied()
                .find(|&step| step < percent)
                .map_or(Self::Percent(75), Self::Percent),
        }
    }

    fn zoom_by(self, scale: f32) -> Self {
        let current = match self {
            Self::Fit => 100.,
            Self::Percent(percent) => f32::from(percent),
        };
        let next = (current * scale).round().clamp(50., 300.) as u16;
        if (98..=102).contains(&next) {
            Self::Fit
        } else {
            Self::Percent(next)
        }
    }

    fn can_zoom_in(self) -> bool {
        !matches!(self, Self::Percent(percent) if percent >= 200)
    }

    fn can_zoom_out(self) -> bool {
        !matches!(self, Self::Percent(percent) if percent <= 75)
    }
}

#[derive(Default)]
struct PreviewWheel {
    last: Option<Instant>,
    distance: f32,
    turned: bool,
}

impl PreviewWheel {
    fn turn(&mut self, event: &ScrollEvent) -> i32 {
        let delta = event.delta.pixel_delta(px(48.));
        let travel = if delta.y.abs() >= delta.x.abs() {
            f32::from(delta.y)
        } else {
            f32::from(delta.x)
        };
        if travel == 0. {
            return 0;
        }
        if self
            .last
            .is_none_or(|last| last.elapsed() > Duration::from_millis(170))
            || event.touch_phase == TouchPhase::Started
            || self.distance.signum() != travel.signum()
        {
            self.distance = 0.;
            self.turned = false;
        }
        self.last = Some(Instant::now());
        self.distance += travel;
        if !self.turned && self.distance.abs() >= 38. {
            self.turned = true;
            return if self.distance < 0. { 1 } else { -1 };
        }
        0
    }
}

// Remember reusable printer settings only. Never carry a range or copy count to another PDF.
pub(crate) type PrintDefaults = HashMap<String, Preset>;

fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preset {
    paper: String,
    duplex: String,
    #[serde(default = "default_true")]
    collate: bool,
    grayscale: bool,
    content: String,
    sizing: String,
    scale: f64,
    orientation: String,
    mode: Mode,
    per_sheet: usize,
    order: String,
    border: bool,
    rotate: bool,
    binding: String,
    sides: String,
    tile: String,
    overlap_mm: String,
    cuts: bool,
    as_image: bool,
    dpi: usize,
    reverse: bool,
    more: bool,
    driver: Vec<(String, String)>,
    letter_paper: Option<PaperChoice>,
    letter_sizing: bool,
    letter_orientation: bool,
    #[serde(skip)]
    job: Option<DocumentJob>,
}

impl Default for Preset {
    fn default() -> Self {
        Options::from_preset(None, false).preset(Layout::default(), "")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Pdf(DocId, u64),
    Docs(word::WordId, u64),
    Autofill(word::WordId, u64),
}

struct DocsState {
    snapshot: skaf_docs::print::PrintSource,
    has_markup: bool,
    markup: bool,
    rendered: Option<((bool, bool), Arc<Vec<u8>>, Vec<PageInfo>)>,
    pages: Vec<PageInfo>,
    autofill_records: Option<usize>,
}

// Only the same open document revision can reuse job-specific values.
#[derive(Clone)]
struct DocumentJob {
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

#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Poster,
    Multiple,
    Booklet,
    #[default]
    #[serde(other)]
    Size,
}

#[derive(Default)]
struct Options {
    paper: usize,
    orientation: Orientation,
    grayscale: bool,
    duplex: Duplex,
    collate: bool,
    content: Content,
    sizing: SizeMode,
    mode: Mode,
    order: PageOrder,
    per_sheet: usize,
    border: bool,
    rotate: bool,
    cuts: bool,
    binding: Binding,
    sides: BookletSubset,
    as_image: bool,
    dpi: usize,
}

#[derive(Clone, Serialize, Deserialize)]
struct PaperChoice {
    label: String,
    size: (f64, f64),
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

pub(super) struct Setup {
    source: Source,
    docs: Option<DocsState>,
    match_document: bool,
    printers: Vec<Printer>,
    printer: Option<usize>,
    discovering: Option<Task<()>>,
    driver_lookup: Option<Task<()>>,
    driver: Vec<DriverChoice>,
    papers: Vec<PaperChoice>,
    explicit_paper: Option<PaperChoice>,
    letter_document: bool,
    explicit_sizing: bool,
    explicit_orientation: bool,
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
    picker: Option<picker::Picker>,
    triggers: std::cell::RefCell<HashMap<&'static str, picker::Trigger>>,
    expanded: bool,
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
    expanded_jump: std::cell::RefCell<Option<motion::PageJump>>,
    inline_jump: std::cell::RefCell<Option<motion::PageJump>>,
    following_thumb: Cell<Option<Pixels>>,
    pending_scroll: Cell<Option<usize>>,
    preview_pan: Option<(Point<Pixels>, Point<Pixels>)>,
    preview_wheel: PreviewWheel,
    displayed_image: Option<Arc<RenderImage>>,
    displayed_sides: usize,
    displayed_spec: Option<String>,
    side_images: HashMap<usize, Arc<RenderImage>>,
    sheet_worker: Option<Task<()>>,
    sheet_request: std::rc::Rc<()>,
    thumbs: HashMap<usize, Arc<RenderImage>>,
    thumb_worker: Option<Task<()>>,
    thumb_request: std::rc::Rc<()>,
    invalid: Option<Entity<InputState>>,
    reveal_error: std::rc::Rc<std::cell::Cell<bool>>,
    scroll: ScrollHandle,
    pub(super) show_preview: bool,
    index: usize,
    prepared: Option<backend::Prepared>,
    image: Option<Arc<RenderImage>>,
    problem: Option<String>,
    pub(super) submitting: bool,
    submission_error: Option<String>,
    worker: Option<Task<()>>,
    preview_request: std::rc::Rc<()>,
    #[cfg(test)]
    preview_gate: Option<tests::PreviewGate>,
    #[cfg(test)]
    submission_gate: Option<tests::SubmissionGate>,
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

    fn next_preview_request(&mut self) -> std::rc::Rc<()> {
        self.preview_request = std::rc::Rc::new(());
        self.preview_request.clone()
    }

    fn printer(&self) -> Option<&Printer> {
        self.printer.and_then(|i| self.printers.get(i))
    }

    fn selected_paper(&self) -> &PaperChoice {
        &self.papers[self.options.paper]
    }

    pub(super) fn paper_label(&self) -> String {
        if !self.match_document {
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
            .map(|i| PAPERS[i].0.to_string())
            .unwrap_or_else(|| {
                format!("{:.1} × {:.1} mm", base.0 * 25.4 / 72., base.1 * 25.4 / 72.)
            })
    }

    fn effective_paper(&self, pages: &[PageInfo]) -> (f64, f64) {
        if self.match_document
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
        if let Some(old) = self.image.replace(image.clone()) {
            Self::drop_if_unused(old, cx);
        }
        if let Some(old) = self.displayed_image.replace(image.clone()) {
            Self::drop_if_unused(old, cx);
        }
        if let Some(job) = &self.prepared {
            self.displayed_sides = job.sheets().len();
            self.displayed_spec = self.sheet_spec(false);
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

    fn clear_image(&mut self, cx: &mut Context<Editor>) {
        if let Some(image) = self.image.take() {
            // Keep the last painted image visible until the new raster arrives so the stage never flickers.
            if let Some(old) = self.displayed_image.replace(image) {
                Self::drop_if_unused(old, cx);
            }
        }
    }

    fn clear_displayed(&mut self, cx: &mut Context<Editor>) {
        self.displayed_sides = 0;
        self.displayed_spec = None;
        if let Some(old) = self.displayed_image.take() {
            Self::drop_if_unused(old, cx);
        }
    }

    fn clear_side_images(&mut self, cx: &mut Context<Editor>) {
        self.sheet_worker = None;
        self.sheet_request = std::rc::Rc::new(());
        let old: Vec<_> = self.side_images.drain().map(|(_, image)| image).collect();
        for image in old {
            Self::drop_if_unused(image, cx);
        }
    }

    fn clear_thumbs(&mut self, cx: &mut Context<Editor>) {
        self.thumb_worker = None;
        self.thumb_request = std::rc::Rc::new(());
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
                    .then_some(self.image.as_ref())
                    .flatten()
            })
            .or_else(|| self.thumbs.get(&index))
    }

    fn fallback_image(&self) -> Option<&Arc<RenderImage>> {
        self.image
            .as_ref()
            .or_else(|| self.side_images.get(&self.index))
            .or_else(|| self.thumbs.get(&self.index))
            .or(self.displayed_image.as_ref())
    }

    fn continuous_window(&self, total: usize) -> std::ops::Range<usize> {
        let start = self.index.saturating_sub(2);
        let end = (self.index + 4).min(total);
        start..end
    }

    fn follow_thumbnail(&self) {
        self.following_thumb
            .set(Some(self.thumbs_scroll.offset().y));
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

    fn start_continuous_jump(&self, animate: bool, cx: &App) {
        if !self.continuous {
            return;
        }
        let (scroll, jump) = if self.expanded {
            (&self.preview_scroll, &self.expanded_jump)
        } else {
            (&self.inline_scroll, &self.inline_jump)
        };
        *jump.borrow_mut() = Some(if animate {
            motion::PageJump::animated(scroll.offset(), cx)
        } else {
            motion::PageJump::Instant
        });
    }

    fn cancel_continuous_jump(&self, expanded: bool) {
        let jump = if expanded {
            &self.expanded_jump
        } else {
            &self.inline_jump
        };
        *jump.borrow_mut() = None;
    }

    fn is_jumping(&self, expanded: bool) -> bool {
        let jump = if expanded {
            &self.expanded_jump
        } else {
            &self.inline_jump
        };
        jump.borrow().is_some()
    }

    fn apply_continuous_jump(&self, expanded: bool, max_scroll: f32, window: &Window, cx: &App) {
        let (scroll, offsets, last_y, jump_cell) = if expanded {
            (
                &self.preview_scroll,
                &self.expanded_sheet_offsets,
                &self.expanded_scroll_y,
                &self.expanded_jump,
            )
        } else {
            (
                &self.inline_scroll,
                &self.inline_sheet_offsets,
                &self.inline_scroll_y,
                &self.inline_jump,
            )
        };
        let mut jump_guard = jump_cell.borrow_mut();
        let Some(jump) = jump_guard.as_ref() else {
            return;
        };
        let Some(&(top, _)) = offsets.borrow().get(self.index) else {
            *jump_guard = None;
            return;
        };
        let target_y = px(-top.clamp(0., max_scroll.max(0.)));
        let target = point(scroll.offset().x, target_y);
        let next = jump.offset(target, window, cx);
        scroll.set_offset(next);
        last_y.set(next.y);
        if (f32::from(next.y) - f32::from(target_y)).abs() <= 0.5 {
            *jump_guard = None;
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

fn docs_layout_pages(layout: &skaf_docs::layout::DocLayout) -> Vec<PageInfo> {
    layout
        .pages
        .iter()
        .enumerate()
        .map(|(i, page)| PageInfo {
            width: page.w,
            height: page.h,
            label: (i + 1).to_string(),
            crop: [0., 0., page.w, page.h],
            rotation: 0,
        })
        .collect()
}

impl Editor {
    fn print_setup(&mut self) -> Option<&mut Setup> {
        self.dialog.as_mut()?.print.as_deref_mut()
    }

    fn focus_print_range(&self, previous: Pages, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.print.as_deref())
        else {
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
                    .filter(|_| self.grid || self.selection.len() > 1)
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
            } else if let Some(id) = self.words.active {
                if autofill.is_none() {
                    let _ = self.commit_word_equation(w, cx);
                }
                let tab = self
                    .words
                    .tabs
                    .get_mut(&id)
                    .context("Open a document to print.")?;
                let layout = tab.session.layout();
                let letter_document = !layout.pages.is_empty()
                    && layout
                        .pages
                        .iter()
                        .all(|page| is_letter((f64::from(page.w), f64::from(page.h))));
                let rev = tab.session.rev();
                let autofill_records = autofill.as_ref().map(|(_, records)| *records);
                let (source, snapshot, pages, remembered_range, current, selection) =
                    if let Some((document, _)) = autofill {
                        (
                            Source::Autofill(id, rev),
                            skaf_docs::print::PrintSource::from_document(&tab.session, document),
                            Vec::new(),
                            String::new(),
                            0,
                            Vec::new(),
                        )
                    } else {
                        let pages = docs_layout_pages(&layout);
                        let selection = skaf_docs::print::selected_pages(&tab.session, &layout);
                        let current = tab.view.page.min(pages.len().saturating_sub(1));
                        let remembered_range = tab
                            .print_range
                            .as_ref()
                            .filter(|range| {
                                plan::range_pages(&pages, range, Subset::All, false).is_ok()
                            })
                            .cloned()
                            .unwrap_or_default();
                        (
                            Source::Docs(id, rev),
                            skaf_docs::print::PrintSource::capture(&tab.session),
                            pages,
                            remembered_range,
                            current,
                            selection,
                        )
                    };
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
                        s.submission_error = None;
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
                    let Some(setup) = e.dialog.as_mut().and_then(|d| d.print.as_deref_mut()) else {
                        return;
                    };
                    let preferred = printers
                        .iter()
                        .position(|p| Some(&p.name) == e.prefs.last_printer.as_ref())
                        .or_else(|| printers.iter().position(|p| p.default));
                    setup.printers = printers;
                    setup.discovering = None;
                    if preferred.is_some() {
                        setup.load_printer(preferred, &e.prefs.printing, w, cx);
                        e.refresh_print(w, cx);
                    }
                    cx.notify();
                })
            });
        });
        let (papers, paper) = paper_choices(Vec::new(), None, None, None, letter_document);
        let mut options = Options {
            paper,
            ..Options::from_preset(None, letter_document)
        };
        if is_docs {
            options.sizing = SizeMode::Actual;
            options.orientation = Orientation::Auto;
            options.mode = Mode::Size;
        }
        let setup = Setup {
            source,
            docs,
            match_document: is_docs,
            printers: vec![],
            printer: None,
            discovering: Some(discovering),
            driver_lookup: None,
            driver: Vec::new(),
            papers,
            explicit_paper: None,
            letter_document,
            explicit_sizing: false,
            explicit_orientation: false,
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
            picker: None,
            triggers: Default::default(),
            expanded: false,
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
            expanded_jump: Default::default(),
            inline_jump: Default::default(),
            following_thumb: Cell::new(None),
            pending_scroll: Cell::new(None),
            preview_pan: None,
            preview_wheel: PreviewWheel::default(),
            displayed_image: None,
            displayed_sides: 0,
            displayed_spec: None,
            side_images: HashMap::new(),
            sheet_worker: None,
            sheet_request: std::rc::Rc::new(()),
            thumbs: HashMap::new(),
            thumb_worker: None,
            thumb_request: std::rc::Rc::new(()),
            invalid: None,
            reveal_error: Default::default(),
            scroll: ScrollHandle::new(),
            show_preview: false,
            index: 0,
            prepared: None,
            image: None,
            problem: None,
            submitting: false,
            submission_error: None,
            worker: None,
            preview_request: std::rc::Rc::new(()),
            #[cfg(test)]
            preview_gate: None,
            #[cfg(test)]
            submission_gate: None,
        };
        self.dialog.as_mut().context("Print dialog closed.")?.print = Some(Box::new(setup));
        self.refresh_print(w, cx);
        Ok(())
    }

    fn remember_print_range(&mut self, cx: &App) {
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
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
                    .tabs
                    .get(&id)
                    .and_then(|view| view.print_range.as_ref());
                if previous.map(String::as_str) != Some(range.as_ref())
                    && plan::range_pages(&doc.info.pages, &range, Subset::All, false).is_ok()
                {
                    self.tabs.view_mut(id).print_range = Some(range.to_string());
                }
            }
            Source::Docs(id, rev) => {
                let Some(docs) = setup.docs.as_ref() else {
                    return;
                };
                if self.words.active != Some(id)
                    || self
                        .words
                        .tabs
                        .get(&id)
                        .is_none_or(|tab| tab.session.rev() != rev)
                {
                    return;
                }
                if plan::range_pages(&docs.pages, &range, Subset::All, false).is_ok()
                    && let Some(tab) = self.words.tabs.get_mut(&id)
                    && tab.print_range.as_deref() != Some(range.as_ref())
                {
                    tab.print_range = Some(range.to_string());
                }
            }
            Source::Autofill(..) => {}
        }
    }

    fn refresh_print(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember_print_range(cx);
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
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
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
            return;
        };
        let plan = self
            .doc()
            .context("The source PDF was closed.")
            .and_then(|doc| {
                let plan = setup.plan_pdf(doc, cx)?;
                Ok((plan, backend::capture(&self.session, doc.id)?))
            });
        let Some(setup) = self.print_setup() else {
            return;
        };
        setup.worker = None;
        let request = setup.next_preview_request();
        setup.clear_image(cx);
        setup.clear_side_images(cx);
        setup.clear_thumbs(cx);
        setup.preview_pan = None;
        setup.prepared = None;
        setup.problem = None;
        setup.invalid = None;
        setup.submission_error = None;
        cx.notify();
        let (plan, snapshot) = match plan {
            Ok(plan) => plan,
            Err(error) => {
                setup.clear_displayed(cx);
                setup.invalid = error
                    .downcast_ref::<plan::PlanError>()
                    .and_then(plan::PlanError::field)
                    .map(|field| setup.fields.input(field).clone());
                setup.problem = Some(error.to_string());
                return;
            }
        };
        let index = setup.index;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        // Keeping the task in the dialog cancels obsolete updates and the debounce timer.
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        setup.worker = Some(cx.spawn_in(w, async move |editor, cx| {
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
                        .filter(|setup| std::rc::Rc::ptr_eq(&setup.preview_request, &request))
                    else {
                        return;
                    };
                    match result {
                        Ok((job, index, image)) => {
                            setup.index = index;
                            setup.prepared = Some(job);
                            setup.set_current_image(index, image, cx);
                            let should_thumbs = setup.expanded && setup.show_thumbs;
                            let should_continuous = setup.continuous;
                            if should_thumbs {
                                editor.ensure_print_thumbs(cx);
                            }
                            if should_continuous {
                                editor.ensure_continuous_sheets(cx);
                            }
                        }
                        Err(err) => {
                            setup.clear_displayed(cx);
                            setup.problem = Some(err.to_string());
                        }
                    }
                    cx.notify();
                })
            });
        }));
    }

    fn refresh_docs_print(
        &mut self,
        id: word::WordId,
        rev: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_error = if self.words.active != Some(id) {
            Some("The source document was closed.")
        } else if self
            .words
            .tabs
            .get(&id)
            .is_none_or(|tab| tab.session.rev() != rev)
        {
            Some("Reopen Print to refresh the document.")
        } else {
            None
        };
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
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
        let match_document = setup.match_document;
        let input = setup.docs_plan_input(cx);
        let cached_plan = if let Some(msg) = active_error {
            Err(anyhow::anyhow!(msg))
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
        setup.worker = None;
        let request = setup.next_preview_request();
        setup.clear_image(cx);
        setup.clear_side_images(cx);
        setup.clear_thumbs(cx);
        setup.preview_pan = None;
        setup.prepared = None;
        setup.problem = None;
        setup.invalid = None;
        setup.submission_error = None;
        cx.notify();
        let (cached_job, source_to_render) = match cached_plan {
            Ok(pair) => pair,
            Err(error) => {
                setup.clear_displayed(cx);
                setup.invalid = error
                    .downcast_ref::<plan::PlanError>()
                    .and_then(plan::PlanError::field)
                    .map(|field| setup.fields.input(field).clone());
                setup.problem = Some(error.to_string());
                return;
            }
        };
        let index = setup.index;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        setup.worker = Some(cx.spawn_in(w, async move |editor, cx| {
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
                        .filter(|setup| std::rc::Rc::ptr_eq(&setup.preview_request, &request))
                    else {
                        return;
                    };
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
                                    let should_thumbs = setup.expanded && setup.show_thumbs;
                                    let should_continuous = setup.continuous;
                                    if should_thumbs {
                                        editor.ensure_print_thumbs(cx);
                                    }
                                    if should_continuous {
                                        editor.ensure_continuous_sheets(cx);
                                    }
                                }
                                Err(err) => {
                                    setup.clear_displayed(cx);
                                    setup.invalid = err
                                        .downcast_ref::<plan::PlanError>()
                                        .and_then(plan::PlanError::field)
                                        .map(|field| setup.fields.input(field).clone());
                                    setup.problem = Some(err.to_string());
                                }
                            }
                        }
                        Err(err) => {
                            setup.clear_displayed(cx);
                            setup.problem = Some(err.to_string());
                        }
                    }
                    cx.notify();
                })
            });
        }));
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
        setup.preview_pan = None;
        setup.problem = None;
        setup.start_continuous_jump(true, cx);
        if setup.expanded && setup.show_thumbs {
            setup.follow_thumbnail();
        }
        let should_thumbs = setup.expanded && setup.show_thumbs;
        let should_continuous = setup.continuous;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        #[cfg(not(test))]
        let gate: Option<()> = None;
        let cached = gate
            .is_none()
            .then(|| setup.side_images.get(&index).cloned())
            .flatten();
        setup.clear_image(cx);
        let request = setup.next_preview_request();
        let timer = cx.background_executor().timer(Duration::from_millis(45));
        setup.worker = Some(cx.spawn(async move |editor, cx| {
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
                    .filter(|setup| std::rc::Rc::ptr_eq(&setup.preview_request, &request))
                else {
                    return;
                };
                match result {
                    Ok(image) => {
                        setup.set_current_image(index, image, cx);
                        if setup.continuous {
                            editor.ensure_continuous_sheets(cx);
                        }
                    }
                    Err(err) => {
                        setup.clear_displayed(cx);
                        setup.problem = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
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
        let should_thumbs = setup.expanded && setup.show_thumbs;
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
        setup.sheet_request = std::rc::Rc::new(());
        let request = setup.sheet_request.clone();
        setup.sheet_worker = Some(cx.spawn(async move |editor, cx| {
            for index in missing {
                let job = job.clone();
                let rendered = cx.background_spawn(async move { job.preview(index) }).await;
                let keep_going = editor
                    .update(cx, |editor, cx| {
                        let Some(setup) = editor
                            .print_setup()
                            .filter(|s| std::rc::Rc::ptr_eq(&s.sheet_request, &request))
                        else {
                            return false;
                        };
                        if let Ok(image) = rendered {
                            if index == setup.index && setup.image.is_none() {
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
                    break;
                }
            }
        }));
    }

    fn ensure_print_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.print_setup() else {
            return;
        };
        if !setup.expanded || !setup.show_thumbs {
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
        setup.thumb_request = std::rc::Rc::new(());
        let request = setup.thumb_request.clone();
        setup.thumb_worker = Some(cx.spawn(async move |editor, cx| {
            for index in missing {
                let job = job.clone();
                let rendered = cx
                    .background_spawn(async move { job.thumbnail(index) })
                    .await;
                let keep_going = editor
                    .update(cx, |editor, cx| {
                        let Some(setup) = editor
                            .print_setup()
                            .filter(|s| std::rc::Rc::ptr_eq(&s.thumb_request, &request))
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
                    break;
                }
            }
        }));
    }
}

#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod tests;
