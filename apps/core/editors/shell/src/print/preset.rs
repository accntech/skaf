//! Reusable printer options and serialized presets. A caller may attach
//! transient job values without writing them to persistent settings.

use print::{self as pdf, Binding, BookletSubset, Content, Layout, Orientation, PAPERS, PageOrder, SizeMode, spool::Duplex};
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, bound(serialize = "", deserialize = ""))]
pub struct Preset<Job = ()> {
    pub paper: String,
    pub duplex: String,
    #[serde(default = "default_true")]
    pub collate: bool,
    pub grayscale: bool,
    pub content: String,
    pub sizing: String,
    pub scale: f64,
    pub orientation: String,
    pub mode: Mode,
    pub per_sheet: usize,
    pub order: String,
    pub border: bool,
    pub rotate: bool,
    pub binding: String,
    pub sides: String,
    pub tile: String,
    pub overlap_mm: String,
    pub cuts: bool,
    pub as_image: bool,
    pub dpi: usize,
    pub reverse: bool,
    pub more: bool,
    pub driver: Vec<(String, String)>,
    pub letter_paper: Option<PaperChoice>,
    pub letter_sizing: bool,
    pub letter_orientation: bool,
    #[serde(skip)]
    pub job: Option<Job>,
}

impl<Job> Default for Preset<Job> {
    fn default() -> Self {
        Options::from_preset::<Job>(None, false).preset(Layout::default(), "")
    }
}

#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Poster,
    Multiple,
    Booklet,
    #[default]
    #[serde(other)]
    Size,
}

#[derive(Default)]
pub struct Options {
    pub paper: usize,
    pub orientation: Orientation,
    pub grayscale: bool,
    pub duplex: Duplex,
    pub collate: bool,
    pub content: Content,
    pub sizing: SizeMode,
    pub mode: Mode,
    pub order: PageOrder,
    pub per_sheet: usize,
    pub border: bool,
    pub rotate: bool,
    pub cuts: bool,
    pub binding: Binding,
    pub sides: BookletSubset,
    pub as_image: bool,
    pub dpi: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PaperChoice {
    pub label: String,
    pub size: (f64, f64),
}

impl Options {
    pub fn from_preset<Job>(preset: Option<&Preset<Job>>, letter_document: bool) -> Self {
        let mut options = Self { per_sheet: 2, rotate: true, dpi: 300, collate: true, ..Default::default() };
        if let Some(p) = preset {
            options.orientation = match p.orientation.as_str() {
                "portrait" => Orientation::Portrait,
                "landscape" => Orientation::Landscape,
                _ => Orientation::Auto,
            };
            options.grayscale = p.grayscale;
            options.collate = p.collate;
            options.duplex = pdf::names::parse_duplex(&p.duplex).flatten().unwrap_or_default();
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

    pub fn preset<Job>(&self, layout: Layout, paper: &str) -> Preset<Job> {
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
            collate: self.collate,
            duplex: pdf::names::duplex(Some(self.duplex)).into(),
            content: pdf::names::content(self.content).into(),
            sizing: pdf::names::size_mode(sizing).into(),
            scale: if let SizeMode::Custom(scale) = sizing { scale } else { 100. },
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

impl From<pdf::spool::Paper> for PaperChoice {
    fn from((label, size): pdf::spool::Paper) -> Self {
        let label = if label.trim().is_empty() { format!("{:.1} × {:.1} mm", size.0 * 25.4 / 72., size.1 * 25.4 / 72.) } else { label };
        Self { label, size }
    }
}

pub fn is_letter(size: (f64, f64)) -> bool {
    pdf::matching_paper(size).is_some_and(|index| pdf::cups_media(index) == Some("Letter"))
}

pub fn same_paper_size((aw, ah): (f64, f64), (bw, bh): (f64, f64)) -> bool {
    ((aw - bw).abs() <= 1. && (ah - bh).abs() <= 1.) || ((aw - bh).abs() <= 1. && (ah - bw).abs() <= 1.)
}

pub fn paper_choices(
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
            .position(|paper| paper.label == choice.label && same_paper_size(paper.size, choice.size))
            .or_else(|| papers.iter().position(|paper| same_paper_size(paper.size, choice.size)))
    };
    let default_choice = default.map(PaperChoice::from);
    let no_reported_papers = papers.is_empty();
    if no_reported_papers {
        papers.extend(PAPERS.iter().map(|&(label, size)| PaperChoice { label: label.into(), size }));
    } else {
        papers.sort_by_key(|paper| paper_order_key(paper, default_choice.as_ref()));
    }
    let add_if_missing = |papers: &mut Vec<PaperChoice>, choice: PaperChoice| {
        find_paper(papers, &choice).unwrap_or_else(|| {
            let index = papers.len();
            papers.push(choice);
            index
        })
    };
    let default = default_choice.map(|paper| add_if_missing(&mut papers, paper));
    let explicit =
        explicit.and_then(|paper| if no_reported_papers { Some(add_if_missing(&mut papers, paper.clone())) } else { find_paper(&papers, paper) });
    let letter = letter_document.then(|| papers.iter().position(|paper| is_letter(paper.size))).flatten();
    let saved = saved.and_then(|label| {
        papers
            .iter()
            .position(|paper| paper.label == label)
            .or_else(|| papers.iter().position(|paper| pdf::spool::format_ppd_label(label, paper.size) == paper.label))
            .or_else(|| {
                let &(_, size) = PAPERS.iter().find(|&&(name, _)| name == label)?;
                papers.iter().position(|paper| same_paper_size(paper.size, size))
            })
    });
    (papers, explicit.or(letter).or(saved).or(default).unwrap_or(0))
}

fn paper_order_key(paper: &PaperChoice, default: Option<&PaperChoice>) -> (u8, usize, u32, u32, bool) {
    if default.is_some_and(|choice| paper.label == choice.label && same_paper_size(paper.size, choice.size)) {
        return (0, 0, 0, 0, false);
    }
    const COMMON: &[&str] = &[
        "US Letter",
        "Letter",
        "A4",
        "US Legal",
        "Legal",
        "Folio",
        "Long Bond",
        "F4",
        "A3",
        "A5",
        "A6",
        "Tabloid",
        "Ledger",
        "Executive",
        "Statement",
        "B4",
        "ISO B4",
        "JIS B4",
        "B5",
        "ISO B5",
        "JIS B5",
        "B6",
        "ISO B6",
        "JIS B6",
        "Postcard",
        "Double Postcard",
    ];
    let label = paper.label.trim();
    let (base, is_variant) = match label.strip_suffix(" (Borderless)") {
        Some(base) => (base, true),
        None => (label, false),
    };
    let head = base.split(" (").next().unwrap_or(base);
    if let Some(rank) = COMMON.iter().position(|&name| name.eq_ignore_ascii_case(head)) {
        return (1, rank, 0, 0, is_variant);
    }
    if base.starts_with("Envelope") || base.contains("Envelope") {
        return (4, 0, 0, 0, false);
    }
    let dims = ((paper.size.0.min(paper.size.1) * 10.).round().max(0.) as u32, (paper.size.0.max(paper.size.1) * 10.).round().max(0.) as u32);
    if base.ends_with(" in") && base.contains('×') {
        return (3, 0, dims.0, dims.1, is_variant);
    }
    if base.ends_with(" mm") && base.contains('×') {
        return (5, 0, dims.0, dims.1, is_variant);
    }
    (2, 0, 0, 0, false)
}
