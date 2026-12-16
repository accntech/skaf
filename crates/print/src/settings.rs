use super::spool;
use crate::matching_paper;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Auto,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum SizeMode {
    #[default]
    Fit,
    Actual,
    Shrink,
    /// Percent.
    Custom(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PageOrder {
    #[default]
    Horizontal,
    HorizontalReversed,
    Vertical,
    VerticalReversed,
    /// Single-sided sheets: cut into cell piles, then stack them in row-major order.
    CutStack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BookletSubset {
    #[default]
    BothSides,
    FrontOnly,
    BackOnly,
}

pub fn booklet_duplex(subset: BookletSubset) -> spool::Duplex {
    if subset == BookletSubset::BothSides { spool::Duplex::ShortEdge } else { spool::Duplex::Off }
}

pub fn booklet_job_duplex(subset: BookletSubset, supported: Option<bool>) -> Option<spool::Duplex> {
    (subset != BookletSubset::BothSides || supported != Some(false)).then(|| booklet_duplex(subset))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Binding {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    Size(SizeMode),
    Multiple {
        cols: usize,
        rows: usize,
        /// Source pages on each sheet, at most `cols × rows`: three per sheet uses a 2 × 2 grid
        /// with one cell left blank.
        per_sheet: usize,
        order: PageOrder,
        border: bool,
        auto_rotate: bool,
        /// A custom grid (the Print dialog's Custom pages per sheet): `cols` across and `rows`
        /// down the sheet whatever its orientation, which is not picked for the grid, so Auto
        /// prints portrait. A predefined count (`false`, [`Layout::multiple`]) is a grid on a
        /// portrait sheet that turns to landscape when that suits it.
        custom: bool,
    },
    /// `creep` (points, per sheet) moves sheet k's pages toward the fold by `k × creep`, sheet 0
    /// being the outermost, so the margins match once the nested sheets are folded and trimmed.
    Booklet {
        subset: BookletSubset,
        binding: Binding,
        creep: f64,
    },
    /// Tile scale (percent), overlap (points), cut marks.
    Poster {
        scale: f64,
        overlap: f64,
        cut_marks: bool,
    },
    /// Shipping label: each page cut to its [`Settings::crops`] box, turned so its text reads
    /// upright on the sheet and fitted with [`LABEL_MARGIN`]; `flip` turns it a further 180°.
    Label {
        flip: bool,
    },
}

impl Default for Layout {
    fn default() -> Self {
        Self::Size(SizeMode::default())
    }
}

impl Layout {
    fn n_up(cols: usize, rows: usize, count: usize, custom: bool) -> Self {
        Self::Multiple { cols, rows, per_sheet: count, order: PageOrder::default(), border: false, auto_rotate: true, custom }
    }

    pub fn multiple(per_sheet: usize) -> Self {
        let count = per_sheet.max(1);
        let (cols, rows) =
            if let Some(&(_, cols, rows)) = [(2, 1, 2), (4, 2, 2), (6, 2, 3), (9, 3, 3), (16, 4, 4)].iter().find(|&&(pages, _, _)| pages == count) {
                (cols, rows)
            } else {
                let floor = count.isqrt();
                let cols = floor + usize::from(floor * floor < count);
                (cols, count.div_ceil(cols))
            };
        Self::n_up(cols, rows, count, false)
    }

    pub fn grid(cols: usize, rows: usize) -> Option<Self> {
        let within_bounds = |count| (1..=MAX_GRID).contains(&count);
        (within_bounds(cols) && within_bounds(rows)).then(|| Self::n_up(cols, rows, cols * rows, true))
    }
}

/// The most columns, or rows, a custom pages-per-sheet grid can have.
pub const MAX_GRID: usize = 99;

/// Acrobat's Comments & Forms choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Content {
    /// Page content and form fields.
    Document,
    /// Page content, form fields and every printable comment.
    #[default]
    DocumentAndMarkups,
    /// Page content, form fields and stamps.
    DocumentAndStamps,
    /// Form fields only.
    FormFieldsOnly,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Source pages (0-based) in print order; see [`select_pages`].
    pub pages: Vec<usize>,
    /// Paper (width, height) in points, portrait.
    pub paper: (f64, f64),
    pub orientation: Orientation,
    pub layout: Layout,
    pub content: Content,
    /// For [`Layout::Label`], per source page: the area to keep (display space) and whether its
    /// text runs bottom-to-top (so a quarter turn clockwise makes it upright). `None` or a
    /// missing entry keeps the whole page.
    pub crops: Vec<Option<Crop>>,
    /// Print as image (Acrobat's Advanced Print Setup): every page rendered to a picture at this
    /// resolution before it is placed on the paper. The engine does the rendering; `impose` is
    /// then given the image-only document.
    pub raster: Option<Raster>,
    /// Print a selected area (Acrobat's "print selected area"): only this rectangle of the one
    /// page in `pages`, in that page's display space (points, origin at the bottom-left of the
    /// page as shown, y up), sized like a page of its own by a [`Layout::Size`] choice.
    pub area: Option<[f64; 4]>,
}

/// How pages are rendered when printing as image.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    /// Dots per inch, 72–600 (Acrobat offers 150, 300 and 600).
    pub dpi: f64,
    /// Render the pictures in grey, so the print-ready PDF itself is grayscale.
    pub grayscale: bool,
    /// Render every pixel that isn't white as solid black: colour, grey and antialiased edges
    /// print as pure black on white.
    pub black_only: bool,
    /// App-managed colour: the pictures are converted into the printer's profile. `None` leaves
    /// colour to the printer.
    pub colour: Option<crate::colour::ManagedColour>,
}

impl Default for Raster {
    fn default() -> Self {
        Raster { dpi: 300.0, grayscale: false, black_only: false, colour: None }
    }
}

/// Whether a print asked to be `grayscale` needs the printer's driver to print in grayscale.
/// Not when the pages go as grey pictures (`raster` with [`Raster::grayscale`]): they are grey
/// already, so a driver that keeps no grayscale setting (Microsoft Print to PDF, many inkjets)
/// still prints them instead of the job being refused (#5806).
pub fn driver_needs_grayscale(grayscale: bool, raster: Option<&Raster>) -> bool {
    match raster {
        Some(options) if options.grayscale => false,
        _ => grayscale,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub rect: [f64; 4],
    pub text_up: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            pages: Vec::new(),
            paper: PAPERS[0].1,
            orientation: Orientation::Auto,
            layout: Layout::default(),
            content: Content::default(),
            raster: None,
            crops: Vec::new(),
            area: None,
        }
    }
}

/// Common paper sizes (points, portrait).
pub const PAPERS: [(&str, (f64, f64)); 23] = [
    ("US Letter", (612.0, 792.0)),
    ("US Legal", (612.0, 1008.0)),
    ("Tabloid", (792.0, 1224.0)),
    ("A3", (841.89, 1190.55)),
    ("A4", (595.28, 841.89)),
    ("A5", (419.53, 595.28)),
    ("A6", (297.64, 419.53)),
    ("ARCH A (9 x 12 in)", (648.0, 864.0)),
    ("ARCH B (12 x 18 in)", (864.0, 1296.0)),
    ("ARCH C (18 x 24 in)", (1296.0, 1728.0)),
    ("ARCH D (24 x 36 in)", (1728.0, 2592.0)),
    ("ARCH E1 (30 x 42 in)", (2160.0, 3024.0)),
    ("ARCH E (36 x 48 in)", (2592.0, 3456.0)),
    ("ANSI C (17 x 22 in)", (1224.0, 1584.0)),
    ("ANSI D (22 x 34 in)", (1584.0, 2448.0)),
    ("ANSI E (34 x 44 in)", (2448.0, 3168.0)),
    ("A2", (1190.55, 1683.78)),
    ("A1", (1683.78, 2383.94)),
    ("A0", (2383.94, 3370.39)),
    ("4 x 6 in label (101.6 x 152.4 mm)", (288.0, 432.0)),
    ("US #10 Envelope (4.125 x 9.5 in)", (297.0, 684.0)),
    ("Folio (8.5 x 13 in)", (612.0, 936.0)),
    ("F4 (210 x 330 mm)", (595.28, 935.43)),
];

/// `PAPERS` index of the 4 × 6 in shipping label.
pub const LABEL_PAPER: usize = 19;

const MEDIA: [&str; PAPERS.len()] = [
    "Letter",
    "Legal",
    "Tabloid",
    "A3",
    "A4",
    "A5",
    "iso_a6_105x148mm",
    "na_arch-a_9x12in",
    "na_arch-b_12x18in",
    "na_arch-c_18x24in",
    "na_arch-d_24x36in",
    "na_wide-format_30x42in",
    "na_arch-e_36x48in",
    "na_c_17x22in",
    "na_d_22x34in",
    "na_e_34x44in",
    "iso_a2_420x594mm",
    "iso_a1_594x841mm",
    "iso_a0_841x1189mm",
    "w288h432",
    "Env10",
    "na_foolscap_8.5x13in",
    "om_folio_210x330mm",
];

pub fn cups_media(index: usize) -> Option<&'static str> {
    MEDIA.get(index).copied()
}

pub fn media_option(index: usize) -> Option<(String, String)> {
    let name = cups_media(index)?;
    Some(("media".into(), name.into()))
}

pub fn custom_media((width, height): (f64, f64)) -> String {
    fn format(points: f64) -> String {
        let mut decimal = format!("{points:.2}");
        if decimal.contains('.') {
            let length = decimal.trim_end_matches('0').trim_end_matches('.').len();
            decimal.truncate(length);
        }
        decimal
    }
    format!("Custom.{}x{}", format(width), format(height))
}

fn media_keyword(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 64
        || !name.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b':' | b'=' | b'"' | b'\'' | b'\\' | b'{'))
    {
        return false;
    }
    let dimension = |component: &str| {
        component
            .trim()
            .trim_start_matches(["Custom.", "custom."].into_iter().find(|prefix| component.starts_with(prefix)).unwrap_or(""))
            .trim_end_matches("points")
            .trim_end_matches("pt")
            .trim()
            .parse::<f64>()
            .is_ok()
    };
    !name.split_once(['x', 'X', '*']).is_some_and(|(left, right)| dimension(left) && dimension(right))
}

pub fn paper_media(name: Option<&str>, size: (f64, f64)) -> String {
    matching_paper(size).and_then(cups_media).or_else(|| name.filter(|name| media_keyword(name))).map_or_else(|| custom_media(size), str::to_owned)
}

pub fn paper_media_option(name: Option<&str>, dimensions: (f64, f64)) -> (String, String) {
    ("media".into(), paper_media(name, dimensions))
}
