//! The dialog owns the working settings and the exact PDF shown in the preview.
use super::*;
use baya_pdf_engine::print::{
    self as pdf, Binding, BookletSubset, Content, Layout, Orientation, PAPERS, PageOrder, Settings,
    SizeMode, Subset,
    spool::{Duplex, Printer},
};
use baya_pdf_engine::render::PageInfo;
use gpui_component::slider::{SliderEvent, SliderState, SliderValue};
use serde::{Deserialize, Serialize};

mod backend;
mod picker;
mod view;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PreviewLayout {
    Below,
    Beside,
    Inset,
}

// Remember reusable printer settings only. Never carry a range or copy count to another PDF.
pub(crate) type PrintDefaults = HashMap<String, Preset>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preset {
    paper: String,
    duplex: String,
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

// Only the same open document revision can reuse job-specific values.
#[derive(Clone)]
struct DocumentJob {
    source: (DocId, u64),
    copies: u32,
    pages: Pages,
    range: SharedString,
    sheets: SharedString,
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

impl Options {
    fn from_preset(preset: Option<&Preset>, letter_document: bool) -> Self {
        let mut options = Self {
            per_sheet: 2,
            rotate: true,
            dpi: 300,
            ..Default::default()
        };
        if let Some(p) = preset {
            options.orientation = match p.orientation.as_str() {
                "portrait" => Orientation::Portrait,
                "landscape" => Orientation::Landscape,
                _ => Orientation::Auto,
            };
            options.grayscale = p.grayscale;
            options.duplex = pdf::names::parse_duplex(&p.duplex)
                .flatten()
                .unwrap_or_default();
            options.content = pdf::names::parse_content(&p.content).unwrap_or_default();
            options.sizing = pdf::names::parse_size_mode(&p.sizing, p.scale).unwrap_or_default();
            options.mode = p.mode;
            if matches!(p.per_sheet, 2 | 4 | 6 | 9 | 16) {
                options.per_sheet = p.per_sheet;
            }
            options.order = match p.order.as_str() {
                "horizontal-reversed" => PageOrder::HorizontalReversed,
                "vertical" => PageOrder::Vertical,
                "vertical-reversed" => PageOrder::VerticalReversed,
                _ => PageOrder::Horizontal,
            };
            options.border = p.border;
            options.rotate = p.rotate;
            options.cuts = p.cuts;
            options.binding = pdf::names::parse_binding(&p.binding).unwrap_or_default();
            options.sides = match p.sides.as_str() {
                "front" => BookletSubset::FrontOnly,
                "back" => BookletSubset::BackOnly,
                _ => BookletSubset::BothSides,
            };
            options.as_image = p.as_image;
            if matches!(p.dpi, 150 | 300 | 600) {
                options.dpi = p.dpi;
            }
        }
        if letter_document && !preset.is_some_and(|p| p.letter_orientation) {
            options.orientation = Orientation::Auto;
        }
        if letter_document && !preset.is_some_and(|p| p.letter_sizing) {
            options.sizing = SizeMode::Actual;
        }
        options
    }

    fn preset(&self, layout: Layout, paper: &str) -> Preset {
        let sizing = match layout {
            Layout::Size(mode) => mode,
            _ => self.sizing,
        };
        Preset {
            paper: paper.into(),
            orientation: match self.orientation {
                Orientation::Auto => "auto",
                Orientation::Portrait => "portrait",
                Orientation::Landscape => "landscape",
            }
            .into(),
            grayscale: self.grayscale,
            duplex: pdf::names::duplex(Some(self.duplex)).into(),
            content: pdf::names::content(self.content).into(),
            sizing: pdf::names::size_mode(sizing).into(),
            scale: if let SizeMode::Custom(scale) = sizing {
                scale
            } else {
                100.
            },
            mode: self.mode,
            per_sheet: self.per_sheet,
            order: match self.order {
                PageOrder::HorizontalReversed => "horizontal-reversed",
                PageOrder::Vertical => "vertical",
                PageOrder::VerticalReversed => "vertical-reversed",
                _ => "horizontal",
            }
            .into(),
            border: self.border,
            rotate: self.rotate,
            binding: pdf::names::binding(self.binding).into(),
            sides: match self.sides {
                BookletSubset::FrontOnly => "front",
                BookletSubset::BackOnly => "back",
                BookletSubset::BothSides => "both",
            }
            .into(),
            tile: "100".into(),
            overlap_mm: "5".into(),
            cuts: self.cuts,
            as_image: self.as_image,
            dpi: self.dpi,
            reverse: false,
            more: false,
            driver: Vec::new(),
            letter_paper: None,
            letter_sizing: false,
            letter_orientation: false,
            job: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct PaperChoice {
    label: String,
    size: (f64, f64),
}

impl From<pdf::spool::Paper> for PaperChoice {
    fn from((label, size): pdf::spool::Paper) -> Self {
        let label = if label.trim().is_empty() {
            format!("{:.1} × {:.1} mm", size.0 * 25.4 / 72., size.1 * 25.4 / 72.)
        } else {
            label
        };
        Self { label, size }
    }
}

fn is_letter(size: (f64, f64)) -> bool {
    pdf::matching_paper(size).is_some_and(|index| pdf::cups_media(index) == Some("Letter"))
}

fn same_paper_size((aw, ah): (f64, f64), (bw, bh): (f64, f64)) -> bool {
    ((aw - bw).abs() <= 1. && (ah - bh).abs() <= 1.)
        || ((aw - bh).abs() <= 1. && (ah - bw).abs() <= 1.)
}

fn paper_choices(
    reported: Vec<pdf::spool::Paper>,
    default: Option<pdf::spool::Paper>,
    explicit: Option<&PaperChoice>,
    saved: Option<&str>,
    letter_document: bool,
) -> (Vec<PaperChoice>, usize) {
    let mut papers: Vec<PaperChoice> = reported.into_iter().map(PaperChoice::from).collect();
    let find_paper = |papers: &[PaperChoice], choice: &PaperChoice| {
        papers
            .iter()
            .position(|paper| {
                paper.label == choice.label && same_paper_size(paper.size, choice.size)
            })
            .or_else(|| {
                papers
                    .iter()
                    .position(|paper| same_paper_size(paper.size, choice.size))
            })
    };
    let no_reported_papers = papers.is_empty();
    if no_reported_papers {
        papers.extend(PAPERS.iter().map(|&(label, size)| PaperChoice {
            label: label.into(),
            size,
        }));
    }
    let add_if_missing = |papers: &mut Vec<PaperChoice>, choice: PaperChoice| {
        find_paper(papers, &choice).unwrap_or_else(|| {
            let index = papers.len();
            papers.push(choice);
            index
        })
    };
    let default = default.map(|paper| add_if_missing(&mut papers, PaperChoice::from(paper)));
    let explicit = explicit.and_then(|paper| {
        if no_reported_papers {
            Some(add_if_missing(&mut papers, paper.clone()))
        } else {
            find_paper(&papers, paper)
        }
    });
    let letter = letter_document
        .then(|| papers.iter().position(|paper| is_letter(paper.size)))
        .flatten();
    let saved = saved.and_then(|label| {
        papers
            .iter()
            .position(|paper| paper.label == label)
            .or_else(|| {
                let &(_, size) = PAPERS.iter().find(|&&(name, _)| name == label)?;
                papers
                    .iter()
                    .position(|paper| same_paper_size(paper.size, size))
            })
    });
    (
        papers,
        explicit.or(letter).or(saved).or(default).unwrap_or(0),
    )
}

struct Fields {
    range: Entity<InputState>,
    scale: Entity<InputState>,
    tile: Entity<InputState>,
    overlap: Entity<InputState>,
    sheets: Entity<InputState>,
    copies: Entity<InputState>,
}

pub(super) struct Setup {
    source: (DocId, u64),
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
    enlarged: bool,
    invalid: Option<Entity<InputState>>,
    reveal_error: std::rc::Rc<std::cell::Cell<bool>>,
    scroll: ScrollHandle,
    pub(super) show_preview: bool,
    slider: Entity<SliderState>,
    index: usize,
    prepared: Option<backend::Prepared>,
    image: Option<Arc<RenderImage>>,
    problem: Option<String>,
    pub(super) submitting: bool,
    submission_error: Option<String>,
    worker: Option<Task<()>>,
}

// Only offer device settings advertised by this print queue.
struct DriverChoice {
    label: &'static str,
    option: pdf::spool::PrinterOption,
    selected: Option<usize>,
}

impl DriverChoice {
    fn new(option: pdf::spool::PrinterOption) -> Option<Self> {
        let label = match option.key.to_ascii_lowercase().as_str() {
            "tonersave" | "tonersavemode" | "economode" | "inksaver" | "inksave" => {
                "Save ink / toner"
            }
            "inputslot" | "media-source" => "Paper tray",
            _ => return None,
        };
        (!option.choices.is_empty()).then_some(Self {
            label,
            option,
            selected: None,
        })
    }

    fn setting(&self) -> Option<(String, String)> {
        let (value, _) = self.option.choices.get(self.selected?)?;
        Some((self.option.key.clone(), value.clone()))
    }

    fn restore(&mut self, saved: &[(String, String)]) {
        self.selected = saved.iter().find_map(|(key, value)| {
            if key != &self.option.key {
                return None;
            }
            self.option
                .choices
                .iter()
                .position(|(code, _)| code == value)
        });
    }
}

#[derive(Debug)]
struct InvalidField(Entity<InputState>, String);

impl std::fmt::Display for InvalidField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for InvalidField {}

struct Plan {
    settings: Settings,
    booklet_range: Option<(usize, usize)>,
}

fn range_pages(
    doc: &Document,
    range: &str,
    subset: Subset,
    reverse: bool,
) -> Result<Vec<usize>, pdf::PrintError> {
    let labels = doc
        .info
        .pages
        .iter()
        .map(|page| page.label.clone())
        .collect::<Vec<_>>();
    pdf::select_pages(labels.len(), Some(range), &labels, subset, reverse)
}

impl Setup {
    fn range_seed(&self, previous: Pages, pages: &[PageInfo]) -> String {
        let custom_labels = pages.iter().enumerate().any(|(index, page)| {
            !page.label.is_empty() && page.label.parse::<usize>().ok() != Some(index + 1)
        });
        let position_prefix = custom_labels.then(|| {
            // The parser gives exact labels priority even over `(n)`. Pick an
            // equivalent position spelling with a prefix no label uses.
            let occupied: BTreeSet<_> = pages
                .iter()
                .filter_map(|page| page.label.strip_prefix('('))
                .map(|label| label.len() - label.trim_start_matches(' ').len())
                .collect();
            let spaces = (0..).find(|spaces| !occupied.contains(spaces)).unwrap();
            format!("({:spaces$}", "")
        });
        let number = |page: usize| match &position_prefix {
            Some(prefix) => format!("{prefix}{page})"),
            None => page.to_string(),
        };
        match previous {
            Pages::All => document::range_text(0..pages.len(), number),
            Pages::Current => number(self.current + 1),
            Pages::Selection => document::range_text(self.selection.iter().copied(), number),
            Pages::Range => String::new(),
        }
    }

    fn plan(&self, doc: &Document, cx: &App) -> Result<Plan> {
        ensure!(
            self.source == (doc.id, doc.edit_generation()),
            "Reopen Print to refresh the document."
        );
        let count = doc.info.pages.len();
        let listed = |pages| pdf::select_listed(count, pages, self.subset, self.reverse);
        let pages = match self.pages {
            Pages::Current => listed(&[self.current]),
            Pages::Selection => listed(&self.selection),
            Pages::All => pdf::select_pages(count, None, &[], self.subset, self.reverse),
            Pages::Range => {
                let range = self.fields.range.read(cx).value();
                if range.trim().is_empty() {
                    return Err(InvalidField(
                        self.fields.range.clone(),
                        "Enter a page range, such as 1, 3-5.".into(),
                    )
                    .into());
                }
                range_pages(doc, &range, self.subset, self.reverse)
            }
        }
        .map_err(|err| {
            if self.pages == Pages::Range {
                anyhow::Error::new(InvalidField(
                    self.fields.range.clone(),
                    format!("{err}. Check the range and page subset."),
                ))
            } else {
                anyhow::Error::new(err)
            }
        })?;
        let scale = |field: &Entity<InputState>| {
            field
                .read(cx)
                .value()
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| (1.0..=6400.).contains(n))
                .ok_or_else(|| {
                    InvalidField(field.clone(), "Enter a scale from 1 to 6,400%.".into())
                })
        };
        let o = &self.options;
        let mut booklet_range = None;
        let layout = match o.mode {
            Mode::Size => Layout::Size(match o.sizing {
                SizeMode::Custom(_) => SizeMode::Custom(scale(&self.fields.scale)?),
                mode => mode,
            }),
            Mode::Poster => Layout::Poster {
                scale: scale(&self.fields.tile)?,
                overlap: self
                    .fields
                    .overlap
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.)
                    .ok_or_else(|| {
                        InvalidField(
                            self.fields.overlap.clone(),
                            "Enter an overlap of 0 mm or more.".into(),
                        )
                    })?
                    * 72.
                    / 25.4,
                cut_marks: o.cuts,
            },
            Mode::Multiple => {
                let mut layout = Layout::multiple(o.per_sheet);
                if let Layout::Multiple {
                    order,
                    border,
                    auto_rotate,
                    ..
                } = &mut layout
                {
                    *order = o.order;
                    *border = o.border;
                    *auto_rotate = o.rotate;
                }
                layout
            }
            Mode::Booklet => {
                let sheets = self.fields.sheets.read(cx).value();
                let range = sheets.trim();
                if !range.is_empty() {
                    let (first, last) = range.split_once('-').unwrap_or((range, range));
                    let parse = |value: &str| {
                        value.trim().parse::<usize>().map_err(|_| {
                            InvalidField(
                                self.fields.sheets.clone(),
                                "Enter one sheet or a range, such as 1-3.".into(),
                            )
                        })
                    };
                    let (first, last) = (parse(first)?, parse(last)?);
                    let count = pages.len().div_ceil(4);
                    if first == 0 || first > last || last > count {
                        return Err(InvalidField(
                            self.fields.sheets.clone(),
                            format!("Choose sheets between 1 and {count}."),
                        )
                        .into());
                    }
                    booklet_range = Some((first, last));
                }
                Layout::Booklet {
                    binding: o.binding,
                    subset: o.sides,
                    creep: 0.,
                }
            }
        };
        let settings = Settings {
            pages,
            layout,
            paper: self.selected_paper().size,
            orientation: o.orientation,
            content: o.content,
            raster: (o.as_image || o.grayscale).then(|| pdf::Raster {
                dpi: o.dpi as f64,
                grayscale: o.grayscale,
                ..Default::default()
            }),
            ..Default::default()
        };
        Ok(Plan {
            settings,
            booklet_range,
        })
    }

    fn printer(&self) -> Option<&Printer> {
        self.printer.and_then(|i| self.printers.get(i))
    }

    fn selected_paper(&self) -> &PaperChoice {
        &self.papers[self.options.paper]
    }

    fn select_paper(&mut self, index: usize) {
        if let Some(paper) = self.papers.get(index) {
            self.options.paper = index;
            self.explicit_paper = Some(paper.clone());
            self.update_letter_sizing();
        }
    }

    fn select_sizing(&mut self, sizing: SizeMode) {
        self.options.sizing = sizing;
        self.explicit_sizing = true;
    }

    fn select_orientation(&mut self, orientation: Orientation) {
        self.options.orientation = orientation;
        self.explicit_orientation = true;
    }

    fn printer_preset(
        &self,
        layout: Layout,
        previous: Option<&Preset>,
        copies: u32,
        cx: &App,
    ) -> Preset {
        let mut preset = self.options.preset(layout, &self.selected_paper().label);
        preset.job = Some(DocumentJob {
            source: self.source,
            copies,
            pages: self.pages,
            range: self.fields.range.read(cx).value(),
            sheets: self.fields.sheets.read(cx).value(),
            subset: self.subset,
        });
        if matches!(layout, Layout::Poster { .. }) {
            // Keep the validated text instead of converting points back to millimeters.
            preset.tile = self.fields.tile.read(cx).value().trim().into();
            preset.overlap_mm = self.fields.overlap.read(cx).value().trim().into();
        }
        preset.reverse = self.reverse;
        preset.more = self.more;
        preset.driver = self
            .driver
            .iter()
            .filter_map(DriverChoice::setting)
            .collect();
        if self.letter_document {
            preset.letter_sizing = self.explicit_sizing;
            preset.letter_orientation = self.explicit_orientation;
            // A document's automatic choices should not become defaults for other page sizes.
            let fallback = Preset::default();
            let previous = previous.unwrap_or(&fallback);
            if self
                .explicit_paper
                .as_ref()
                .is_none_or(|paper| !same_paper_size(paper.size, self.selected_paper().size))
            {
                preset.paper.clone_from(&previous.paper);
            } else {
                preset.letter_paper = Some(self.selected_paper().clone());
            }
            if !self.explicit_sizing {
                preset.sizing.clone_from(&previous.sizing);
                preset.scale = previous.scale;
            }
            if !self.explicit_orientation {
                preset.orientation.clone_from(&previous.orientation);
            }
        }
        preset
    }

    fn update_letter_sizing(&mut self) {
        if self.letter_document && !self.explicit_sizing {
            self.options.sizing = if is_letter(self.selected_paper().size) {
                SizeMode::Actual
            } else {
                SizeMode::Fit
            };
        }
    }

    fn update_papers(
        &mut self,
        reported: Vec<pdf::spool::Paper>,
        default: Option<pdf::spool::Paper>,
        saved: Option<&str>,
    ) -> bool {
        let previous = (self.selected_paper().size, self.options.sizing);
        (self.papers, self.options.paper) = paper_choices(
            reported,
            default,
            self.explicit_paper.as_ref(),
            saved,
            self.letter_document,
        );
        self.update_letter_sizing();
        previous != (self.selected_paper().size, self.options.sizing)
    }

    fn destination_problem(&self) -> Option<&'static str> {
        if self.discovering.is_some() || self.printer.is_some() || self.can_save {
            None
        } else if self.printers.is_empty() {
            Some("No printer found. This PDF does not allow saving a print copy.")
        } else {
            Some("Choose a printer to continue.")
        }
    }

    fn step_copies(&mut self, delta: i32, w: &mut Window, cx: &mut Context<Editor>) {
        let n = self
            .copies(cx)
            .map_or(1, |n| (n as i32 + delta).clamp(1, 999));
        self.fields.copies.update(cx, |f, cx| {
            f.set_value(n.to_string(), w, cx);
            if f.has_selection_focus(w, cx) {
                f.select_all(w, cx);
            }
        });
        self.submission_error = None;
        cx.notify();
    }

    fn copies(&self, cx: &App) -> Result<u32> {
        if self.printer.is_none() {
            return Ok(1);
        }
        self.fields
            .copies
            .read(cx)
            .value()
            .parse::<u32>()
            .ok()
            .filter(|v| (1..=999).contains(v))
            .context("Enter 1 to 999 copies.")
    }

    fn duplex(&self) -> Duplex {
        if self.options.mode == Mode::Booklet {
            pdf::booklet_duplex(self.options.sides)
        } else if self.printer().is_some_and(|p| p.two_sided != Some(false)) {
            self.options.duplex
        } else {
            Duplex::Off
        }
    }

    fn validation(&self, cx: &App) -> Option<String> {
        if let Some(problem) = &self.problem {
            return Some(problem.clone());
        }
        if let Some(problem) = self.destination_problem() {
            return Some(problem.into());
        }
        if self.printer().is_some_and(|p| p.two_sided == Some(false))
            && self.duplex() != Duplex::Off
        {
            return Some("Print front and back separately on this single-sided printer.".into());
        }
        self.copies(cx).err().map(|e| e.to_string())
    }

    pub(super) fn action(&self, cx: &App) -> (&'static str, bool) {
        let label = if self.printer.is_some() || !self.can_save || self.discovering.is_some() {
            "Print"
        } else {
            "Save PDF"
        };
        (
            label,
            !self.submitting
                && !self.nested()
                && self.discovering.is_none()
                && self.driver_lookup.is_none()
                && self.image.is_some()
                && self.prepared.is_some()
                && self.validation(cx).is_none(),
        )
    }

    fn clear_image(&mut self, cx: &mut Context<Editor>) {
        if let Some(image) = self.image.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }

    fn restore_preset(&mut self, preset: &Preset, w: &mut Window, cx: &mut Context<Editor>) {
        let paper = self.options.paper;
        self.options = Options::from_preset(Some(preset), self.letter_document);
        self.options.paper = paper;
        if self.letter_document {
            self.explicit_paper.clone_from(&preset.letter_paper);
            self.explicit_sizing = preset.letter_sizing;
            self.explicit_orientation = preset.letter_orientation;
        }
        self.reverse = preset.reverse;
        self.more = preset.more;
        self.fields
            .scale
            .update(cx, |i, cx| i.set_value(preset.scale.to_string(), w, cx));
        self.fields
            .tile
            .update(cx, |i, cx| i.set_value(preset.tile.clone(), w, cx));
        self.fields
            .overlap
            .update(cx, |i, cx| i.set_value(preset.overlap_mm.clone(), w, cx));
        if let Some(job) = preset.job.as_ref().filter(|j| j.source == self.source) {
            self.pages = match job.pages {
                Pages::Selection if self.selection.is_empty() => Pages::All,
                pages => pages,
            };
            self.subset = job.subset;
            self.fields
                .copies
                .update(cx, |i, cx| i.set_value(job.copies.to_string(), w, cx));
            if self.pages == Pages::Range {
                self.fields
                    .range
                    .update(cx, |i, cx| i.set_value(job.range.clone(), w, cx));
            }
            if self.options.mode == Mode::Booklet {
                self.fields
                    .sheets
                    .update(cx, |i, cx| i.set_value(job.sheets.clone(), w, cx));
            }
        }
    }

    fn load_printer(
        &mut self,
        index: Option<usize>,
        presets: &PrintDefaults,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.printer = index;
        self.driver.clear();
        self.driver_lookup = None;
        let printer = self.printer().cloned();
        let preset = printer.as_ref().and_then(|p| presets.get(&p.name));
        if !self.changed
            && let Some(preset) = preset
        {
            self.restore_preset(preset, w, cx);
        }
        self.update_papers(Vec::new(), None, None);
        let Some(printer) = printer else { return };
        let saved_paper = preset.map(|p| p.paper.clone());
        let saved_driver = preset.map(|p| p.driver.clone()).unwrap_or_default();
        let name = printer.name.clone();
        let lookup = cx.background_spawn(async move {
            if cfg!(test) {
                return (Vec::new(), Vec::new(), None);
            }
            let mut seen = BTreeSet::new();
            let choices = pdf::spool::printer_options(&printer.name)
                .into_iter()
                .filter_map(DriverChoice::new)
                .filter(|choice| seen.insert(choice.label))
                .map(|mut choice| {
                    choice.restore(&saved_driver);
                    choice
                })
                .collect();
            let (papers, default) = pdf::spool::printer_paper_info(&printer.name);
            (choices, papers, default)
        });
        self.driver_lookup = Some(cx.spawn_in(w, async move |editor, cx| {
            let (choices, papers, default) = lookup.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    let Some(s) = e.print_setup() else {
                        return;
                    };
                    if s.printer().is_none_or(|p| p.name != name) {
                        return;
                    }
                    let changed = s.update_papers(papers, default, saved_paper.as_deref());
                    s.driver = choices;
                    s.driver_lookup = None;
                    if changed {
                        e.refresh_print(w, cx);
                    }
                    cx.notify();
                })
            });
        }));
    }
}

impl Editor {
    fn print_setup(&mut self) -> Option<&mut Setup> {
        self.dialog.as_mut()?.print.as_deref_mut()
    }

    fn focus_print_range(&self, previous: Pages, w: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        let Some(setup) = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.print.as_deref())
        else {
            return;
        };
        setup.fields.range.update(cx, |field, cx| {
            if field.value().trim().is_empty() {
                field.set_value(setup.range_seed(previous, &doc.info.pages), w, cx);
            }
            setup.reveal_error.set(field.value().trim().is_empty());
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    pub(super) fn start_print(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let doc = self.doc().context("Open a PDF to print.")?;
        let source = (doc.id, doc.edit_generation());
        ensure!(doc.allows_printing(), "This PDF does not allow printing.");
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
            .filter(|range| range_pages(doc, range, Subset::All, false).is_ok())
            .cloned()
            .unwrap_or_default();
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
        let slider = cx.new(|_| SliderState::new().max(1.));
        cx.subscribe_in(&slider, w, |editor, _, event, w, cx| {
            if let SliderEvent::Change(SliderValue::Single(value)) = event {
                editor.preview_side(*value as usize, w, cx);
            }
        })
        .detach();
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
        let options = Options {
            paper,
            ..Options::from_preset(None, letter_document)
        };
        let setup = Setup {
            source,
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
            current: self.page(),
            selection: self
                .selection
                .iter()
                .copied()
                .filter(|_| self.grid || self.selection.len() > 1)
                .collect(),
            pages: Pages::All,
            subset: Subset::All,
            reverse: false,
            more: false,
            picker: None,
            triggers: Default::default(),
            expanded: false,
            enlarged: false,
            invalid: None,
            reveal_error: Default::default(),
            scroll: ScrollHandle::new(),
            show_preview: false,
            slider,
            index: 0,
            prepared: None,
            image: None,
            problem: None,
            submitting: false,
            submission_error: None,
            worker: None,
        };
        self.dialog.as_mut().context("Print dialog closed.")?.print = Some(Box::new(setup));
        self.refresh_print(w, cx);
        Ok(())
    }

    fn remember_print_range(&mut self, cx: &App) {
        let Some(doc) = self.doc() else { return };
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
            return;
        };
        if setup.pages != Pages::Range || setup.source != (doc.id, doc.edit_generation()) {
            return;
        }
        let range = setup.fields.range.read(cx).value();
        let id = doc.id;
        let previous = self
            .tabs
            .get(&id)
            .and_then(|view| view.print_range.as_ref());
        if !range.trim().is_empty()
            && previous != Some(&range)
            && range_pages(doc, &range, Subset::All, false).is_ok()
        {
            self.tabs.entry(id).or_default().print_range = Some(range);
        }
    }

    fn refresh_print(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember_print_range(cx);
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
            return;
        };
        let plan = self
            .doc()
            .context("The source PDF was closed.")
            .and_then(|doc| {
                let plan = setup.plan(doc, cx)?;
                Ok((plan, backend::capture(&self.session, doc.id)?))
            });
        let Some(setup) = self.print_setup() else {
            return;
        };
        setup.worker = None;
        setup.clear_image(cx);
        setup.prepared = None;
        setup.problem = None;
        setup.invalid = None;
        setup.submission_error = None;
        cx.notify();
        let (plan, snapshot) = match plan {
            Ok(plan) => plan,
            Err(error) => {
                setup.invalid = error.downcast_ref::<InvalidField>().map(|e| e.0.clone());
                setup.problem = Some(error.to_string());
                return;
            }
        };
        let index = setup.index;
        // Keeping the task in the dialog cancels obsolete updates and the debounce timer.
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        setup.worker = Some(cx.spawn_in(w, async move |editor, cx| {
            timer.await;
            let result = cx
                .background_spawn(async move {
                    let job = backend::prepare(snapshot, &plan.settings, plan.booklet_range)?;
                    let index = index.min(job.sheets().len().saturating_sub(1));
                    let image = job.preview(index)?;
                    Ok::<_, anyhow::Error>((job, index, image))
                })
                .await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(setup) = editor.print_setup() else {
                        return;
                    };
                    match result {
                        Ok((job, index, image)) => {
                            setup.index = index;
                            setup.slider.update(cx, |slider, cx| {
                                slider.set_max(
                                    job.sheets().len().saturating_sub(1).max(1) as f32,
                                    w,
                                    cx,
                                );
                                slider.set_value(index as f32, w, cx);
                            });
                            setup.image = Some(image);
                            setup.prepared = Some(job);
                        }
                        Err(err) => setup.problem = Some(err.to_string()),
                    }
                    cx.notify();
                })
            });
        }));
    }

    fn preview_side(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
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
        setup
            .slider
            .update(cx, |slider, cx| slider.set_value(index as f32, w, cx));
        setup.clear_image(cx);
        setup.problem = None;
        let timer = cx.background_executor().timer(Duration::from_millis(45));
        setup.worker = Some(cx.spawn(async move |editor, cx| {
            timer.await;
            let result = cx.background_spawn(async move { job.preview(index) }).await;
            let _ = editor.update(cx, |editor, cx| {
                let Some(setup) = editor.print_setup() else {
                    return;
                };
                match result {
                    Ok(image) => setup.image = Some(image),
                    Err(err) => setup.problem = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn submit_print(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if let Err(err) = self.try_submit_print(w, cx)
            && let Some(setup) = self.print_setup()
        {
            setup.submission_error = Some(format!("{err:#}"));
            cx.notify();
        }
        Ok(())
    }

    fn try_submit_print(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let dialog = self.dialog.as_ref().context("Print dialog closed.")?;
        let setup = dialog.print.as_deref().context("Print dialog closed.")?;
        if !setup.action(cx).1 {
            return Ok(());
        }
        let scope = dialog.scope.clone();
        let job = setup.prepared.clone().context("Wait for the preview.")?;
        let doc = self.doc().context("The source PDF was closed.")?;
        let plan = setup.plan(doc, cx)?;
        if let Some(printer) = setup.printer().cloned() {
            let copies = setup.copies(cx)?;
            let duplex = setup.duplex();
            let defaults = setup.printer_preset(
                plan.settings.layout,
                self.prefs.printing.get(&printer.name),
                copies,
                cx,
            );
            let driver_options = defaults.driver.clone();
            // A later spooler result must never overwrite a newer Print click.
            self.prefs.last_printer = Some(printer.name.clone());
            self.prefs.printing.insert(printer.name.clone(), defaults);
            let save_error = self.prefs.persist().err();
            self.mark_print_submitting(cx);
            let work = cx.background_spawn(async move {
                job.print(&printer, copies, Some(duplex), driver_options)
                    .map(|_| printer.name)
                    .context("Couldn’t send the print job. Check the printer and try again.")
            });
            cx.spawn_in(w, async move |editor, cx| {
                let result = work.await;
                let _ = cx.update(|w, cx| {
                    editor.update(cx, |editor, cx| match result {
                        Ok(name) => {
                            let message = match save_error {
                                Some(err) => {
                                    format!("Sent to {name}. Couldn’t save settings. {err}")
                                }
                                None => format!("Sent to {name}"),
                            };
                            editor.message(message, cx);
                            editor.finish_print_submission(&scope, Ok(true), w, cx);
                        }
                        Err(err) => editor.finish_print_submission(&scope, Err(err), w, cx),
                    })
                });
            })
            .detach();
        } else {
            let stem = doc
                .name
                .rsplit_once('.')
                .map_or(doc.name.as_str(), |(stem, _)| stem);
            let data = job.pdf()?;
            let name = format!("{stem} - Print.pdf");
            let dir = dirs::document_dir().unwrap_or_default();
            let rx = cx.prompt_for_new_path(&dir, Some(&name));
            self.mark_print_submitting(cx);
            cx.spawn_in(w, async move |editor, cx| {
                let answer = rx.await;
                let _ = cx.update(|w, cx| {
                    editor.update(cx, |editor, cx| {
                        if !editor.print_submission_is_current(&scope) {
                            return;
                        }
                        let result = answer
                            .context("Couldn’t open the save dialog. Try again.")
                            .flatten()
                            .and_then(|path| {
                                if let Some(path) = path {
                                    editor
                                        .finish_export(path, &data, cx)
                                        .context("Couldn’t save the print PDF. Choose a writable location and try again.")?;
                                    Ok(true)
                                } else {
                                    Ok(false)
                                }
                            });
                        editor.finish_print_submission(&scope, result, w, cx);
                    })
                });
            })
            .detach();
        }
        Ok(())
    }

    fn mark_print_submitting(&mut self, cx: &mut Context<Self>) {
        if let Some(setup) = self.print_setup() {
            setup.submitting = true;
            setup.submission_error = None;
        }
        cx.notify();
    }

    fn print_submission_is_current(&self, scope: &FocusHandle) -> bool {
        self.dialog.as_ref().is_some_and(|dialog| {
            dialog.scope == *scope && dialog.print.as_ref().is_some_and(|setup| setup.submitting)
        })
    }

    fn finish_print_submission(
        &mut self,
        scope: &FocusHandle,
        result: Result<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.print_submission_is_current(scope) {
            return;
        }
        if let Some(setup) = self.print_setup() {
            setup.submitting = false;
            setup.submission_error = result.as_ref().err().map(|err| format!("{err:#}"));
        }
        if matches!(result, Ok(true)) {
            self.close_dialog(w, cx);
            self.open_next(w, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod tests;
