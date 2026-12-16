use super::create::normalize;
use super::{Dict, ObjRef, appearance};

pub type Rgb = [f64; 3];

macro_rules! annotation_name {
    ($value:expr; $($variant:ident),+ $(,)?) => {
        match $value { $(Self::$variant => stringify!($variant)),+ }
    };
}

/// Text markup kinds (§12.5.6.10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Markup {
    Highlight,
    Underline,
    StrikeOut,
    Squiggly,
}

/// Text-annotation icon names (`/Name`). The first seven are the standard names ISO 32000-2
/// §12.5.6.4, Table 175 asks every viewer to draw; the rest are further names in common use, which
/// the same table allows ("Additional names may be supported as well").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NoteIcon {
    #[default]
    Comment,
    Note,
    Help,
    Insert,
    Key,
    NewParagraph,
    Paragraph,
    Check,
    Circle,
    Cross,
    CrossHairs,
    Star,
    RightArrow,
    UpArrow,
}

impl NoteIcon {
    pub fn name(self) -> &'static str {
        annotation_name!(self; Comment, Note, Help, Insert, Key, NewParagraph, Paragraph, Check, Circle, Cross, CrossHairs, Star, RightArrow, UpArrow)
    }

    /// Every icon, the standard names first.
    pub const ALL: [NoteIcon; 14] = [
        Self::Comment,
        Self::Note,
        Self::Help,
        Self::Insert,
        Self::Key,
        Self::NewParagraph,
        Self::Paragraph,
        Self::Check,
        Self::Circle,
        Self::Cross,
        Self::CrossHairs,
        Self::Star,
        Self::RightArrow,
        Self::UpArrow,
    ];

    pub fn from_name(n: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.name() == n)
    }
}

/// Fill & Sign marks (Acrobat's ✓, ✕, ●, ─).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMark {
    Check,
    Cross,
    Dot,
    Line,
}

impl FillMark {
    /// The `/Name` of the stamp Baya PDF draws for it.
    pub fn name(self) -> &'static str {
        match self {
            FillMark::Check => "PCCheck",
            FillMark::Cross => "PCCross",
            FillMark::Dot => "PCDot",
            FillMark::Line => "PCLine",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FillMark::Check => "Checkmark",
            FillMark::Cross => "Cross",
            FillMark::Dot => "Dot",
            FillMark::Line => "Line",
        }
    }

    /// The user-space box of the mark placed at `at` on a page turned by `rotation`: centred
    /// there and sized in displayed axes, so a line runs across the page as displayed (#2392).
    pub fn rect_at(self, at: [f64; 2], rotation: i64) -> [f64; 4] {
        let [x, y] = at;
        let (horizontal, vertical) = match self {
            Self::Line if rotation.rem_euclid(180) == 90 => (2., 18.),
            Self::Line => (18., 2.),
            _ => (6., 6.),
        };
        [x - horizontal, y - vertical, x + horizontal, y + vertical]
    }

    /// The mark whose `/Name` this is.
    pub fn from_name(n: &[u8]) -> Option<Self> {
        [FillMark::Check, FillMark::Cross, FillMark::Dot, FillMark::Line].into_iter().find(|m| m.name().as_bytes() == n)
    }

    /// The pen strokes the mark is drawn with in `rect` (user space): what its appearance strokes,
    /// and what a copy of it shows while it is being placed. The dot is a filled circle (radius
    /// 0.3 × the shorter side, centred) and has none.
    pub fn strokes(self, rect: [f64; 4]) -> Vec<Vec<[f64; 2]>> {
        const CHECK: [[f64; 2]; 3] = [[0.15, 0.5], [0.4, 0.2], [0.88, 0.85]];
        const CROSS: [[[f64; 2]; 2]; 2] = [[[0.18, 0.18], [0.82, 0.82]], [[0.18, 0.82], [0.82, 0.18]]];
        const LINE: [[f64; 2]; 2] = [[0.0, 0.5], [1.0, 0.5]];
        let [x, y, right, top] = rect;
        let place = |stroke: &[[f64; 2]]| ConfiguredStroke { origin: [x, y], extent: [right - x, top - y] }.points(stroke);
        match self {
            Self::Check => vec![place(&CHECK)],
            Self::Cross => CROSS.iter().map(|stroke| place(stroke)).collect(),
            Self::Dot => Vec::new(),
            Self::Line => vec![place(&LINE)],
        }
    }
}

struct ConfiguredStroke {
    origin: [f64; 2],
    extent: [f64; 2],
}

impl ConfiguredStroke {
    fn points(&self, normalized: &[[f64; 2]]) -> Vec<[f64; 2]> {
        normalized.iter().map(|point| std::array::from_fn(|axis| self.origin[axis] + point[axis] * self.extent[axis])).collect()
    }
}

/// The stamps of Acrobat's stamp palette (drawn in Baya PDF's own style).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StampKind {
    // Standard business.
    Approved,
    Completed,
    Confidential,
    Draft,
    Final,
    ForComment,
    ForPublicRelease,
    InformationOnly,
    NotApproved,
    NotForPublicRelease,
    PreliminaryResults,
    Void,
    // Sign here.
    Accepted,
    InitialHere,
    Rejected,
    SignHere,
    Witness,
    // Dynamic (with a "By … at …" line).
    DynApproved,
    DynConfidential,
    DynReceived,
    DynReviewed,
    DynRevised,
}

/// The palette's sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampGroup {
    Dynamic,
    SignHere,
    StandardBusiness,
}

const GREEN: Rgb = [0.13, 0.55, 0.13];
const RED: Rgb = [0.80, 0.10, 0.10];
const ORANGE: Rgb = [0.85, 0.35, 0.05];
const BLUE: Rgb = [0.10, 0.30, 0.70];

const STAMPS: [(&str, &str, StampGroup, Rgb); 22] = {
    use StampGroup::*;
    [
        ("Approved", "APPROVED", StandardBusiness, GREEN),
        ("PCCompleted", "COMPLETED", StandardBusiness, GREEN),
        ("Confidential", "CONFIDENTIAL", StandardBusiness, RED),
        ("Draft", "DRAFT", StandardBusiness, BLUE),
        ("Final", "FINAL", StandardBusiness, GREEN),
        ("ForComment", "FOR COMMENT", StandardBusiness, BLUE),
        ("ForPublicRelease", "FOR PUBLIC RELEASE", StandardBusiness, BLUE),
        ("PCInformationOnly", "INFORMATION ONLY", StandardBusiness, BLUE),
        ("NotApproved", "NOT APPROVED", StandardBusiness, RED),
        ("NotForPublicRelease", "NOT FOR PUBLIC RELEASE", StandardBusiness, RED),
        ("PCPreliminaryResults", "PRELIMINARY RESULTS", StandardBusiness, BLUE),
        ("PCVoid", "VOID", StandardBusiness, RED),
        ("PCAccepted", "ACCEPTED", SignHere, GREEN),
        ("PCInitialHere", "INITIAL HERE", SignHere, ORANGE),
        ("PCRejected", "REJECTED", SignHere, RED),
        ("PCSignHere", "SIGN HERE", SignHere, ORANGE),
        ("PCWitness", "WITNESS", SignHere, ORANGE),
        ("PCDynApproved", "APPROVED", Dynamic, GREEN),
        ("PCDynConfidential", "CONFIDENTIAL", Dynamic, RED),
        ("PCDynReceived", "RECEIVED", Dynamic, GREEN),
        ("PCDynReviewed", "REVIEWED", Dynamic, GREEN),
        ("PCDynRevised", "REVISED", Dynamic, BLUE),
    ]
};

impl StampKind {
    pub const ALL: [StampKind; 22] = [
        StampKind::DynApproved,
        StampKind::DynConfidential,
        StampKind::DynReceived,
        StampKind::DynReviewed,
        StampKind::DynRevised,
        StampKind::Accepted,
        StampKind::InitialHere,
        StampKind::Rejected,
        StampKind::SignHere,
        StampKind::Witness,
        StampKind::Approved,
        StampKind::Completed,
        StampKind::Confidential,
        StampKind::Draft,
        StampKind::Final,
        StampKind::ForComment,
        StampKind::ForPublicRelease,
        StampKind::InformationOnly,
        StampKind::NotApproved,
        StampKind::NotForPublicRelease,
        StampKind::PreliminaryResults,
        StampKind::Void,
    ];

    pub fn group(self) -> StampGroup {
        STAMPS[self as usize].2
    }

    /// The text on the stamp.
    pub fn label(self) -> &'static str {
        STAMPS[self as usize].1
    }

    /// The standard `/Name` from ISO 32000-2 Table 184 when available.
    pub fn name(self) -> &'static str {
        STAMPS[self as usize].0
    }

    pub fn from_name(n: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|stamp| stamp.name().as_bytes() == n)
    }

    pub fn color(self) -> Rgb {
        STAMPS[self as usize].3
    }

    /// The stamp's size (points) for its label, as placed with a click.
    pub fn size(self) -> (f64, f64) {
        let (extra, height) = match self.group() {
            StampGroup::Dynamic => (24.0, 42.0),
            StampGroup::SignHere => (38.0, 30.0),
            StampGroup::StandardBusiness => (24.0, 30.0),
        };
        ((appearance::text_width(self.label(), 16.0) * 1.12 + extra).max(80.0), height)
    }
}

/// A line ending (`/LE`): the ten styles in ISO 32000-2 Table 217.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    None,
    Square,
    Circle,
    Diamond,
    OpenArrow,
    ClosedArrow,
    Butt,
    ROpenArrow,
    RClosedArrow,
    Slash,
}

impl LineEnding {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Square,
        Self::Circle,
        Self::Diamond,
        Self::OpenArrow,
        Self::ClosedArrow,
        Self::Butt,
        Self::ROpenArrow,
        Self::RClosedArrow,
        Self::Slash,
    ];

    pub fn name(self) -> &'static str {
        annotation_name!(self; None, Square, Circle, Diamond, OpenArrow, ClosedArrow, Butt, ROpenArrow, RClosedArrow, Slash)
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ending| ending.name() == name)
    }
}

/// Geometry of a new comment, in PDF user space of its page.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// A sticky note whose icon's top-left corner is at `at`.
    Note {
        at: [f64; 2],
        icon: NoteIcon,
    },
    /// Text markup over quadrilaterals: `[x1 y1 x2 y2 x3 y3 x4 y4]` = top-left, top-right,
    /// bottom-left, bottom-right (the order Acrobat writes, §12.5.6.10).
    TextMarkup {
        kind: Markup,
        quads: Vec<[f64; 8]>,
    },
    Rectangle {
        rect: [f64; 4],
    },
    Oval {
        rect: [f64; 4],
    },
    /// A line. An open arrow at `to` is `start: None`, `end: OpenArrow` (the Arrow tool).
    Line {
        from: [f64; 2],
        to: [f64; 2],
        start: LineEnding,
        end: LineEnding,
    },
    /// Translucent freehand highlighting, stored as ink with a distinct intent.
    FreehandHighlight {
        strokes: Vec<Vec<[f64; 2]>>,
    },
    /// Freehand strokes (Draw tool).
    Ink {
        strokes: Vec<Vec<[f64; 2]>>,
    },
    /// A text box (FreeText) showing the comment's contents.
    TextBox {
        rect: [f64; 4],
        font_size: f64,
    },
    /// Fill & Sign text typed onto the page (FreeText, typewriter intent, no border).
    Typewriter {
        rect: [f64; 4],
        font_size: f64,
    },
    /// A Fill & Sign mark in `rect`.
    Mark {
        rect: [f64; 4],
        mark: FillMark,
    },
    /// A drawn signature (ink strokes).
    Signature {
        strokes: Vec<Vec<[f64; 2]>>,
    },
    /// A rubber stamp from the stamp palette; `by` is the dynamic stamps' second line.
    Stamp {
        rect: [f64; 4],
        stamp: StampKind,
        by: Option<String>,
    },
    /// A typed signature or initials: filled outlines (each contour as points normalised to
    /// `rect`, 0–1, y up), drawn with the non-zero winding rule.
    TypedSignature {
        rect: [f64; 4],
        contours: Vec<Vec<[f64; 2]>>,
    },
    /// A custom stamp: a picture already in the document (an image XObject, or a form XObject
    /// whose `/Matrix` maps it to `size` points) filling `rect`, named `name`. With `line`, a
    /// line of text under the picture (#1741): a dynamic stamp's name, date and time, filled in
    /// when it was placed; the picture then fills the rectangle above it
    /// ([`CUSTOM_LINE_BAND`](crate::CUSTOM_LINE_BAND)).
    CustomStamp {
        rect: [f64; 4],
        name: String,
        picture: ObjRef,
        image: bool,
        size: (f64, f64),
        line: Option<String>,
    },
    /// A redaction mark (§12.5.6.23) over quadrilaterals (text) or one rectangle as a quad
    /// (areas, pages). `overlay` is the text shown on the box once applied, drawn with `look`.
    Redact {
        quads: Vec<[f64; 8]>,
        overlay: String,
        look: OverlayLook,
    },
    /// A closed polygon (Polygon tool); with `cloud`, Acrobat's Cloud tool: the same polygon
    /// with a cloudy border (`/BE /S /C`, `/IT /PolygonCloud`).
    Polygon {
        vertices: Vec<[f64; 2]>,
        cloud: bool,
    },
    /// Connected lines (Polygonal Line tool). `start` is the first vertex, `end` the last.
    PolyLine {
        vertices: Vec<[f64; 2]>,
        start: LineEnding,
        end: LineEnding,
    },
    /// A text callout: a text box at `rect` with a leader line from `point` (arrowhead) via
    /// `knee` to the box (FreeText, `/IT /FreeTextCallout`, `/CL`).
    Callout {
        rect: [f64; 4],
        knee: [f64; 2],
        point: [f64; 2],
        font_size: f64,
        ending: LineEnding,
    },
    /// Insert text: a caret in `rect` (its point at the top centre).
    Caret {
        rect: [f64; 4],
    },
    /// Attach a file as a comment: an icon whose top-left corner is at `at`, holding `data`
    /// (embedded) under the name `file`.
    Attachment {
        at: [f64; 2],
        icon: AttachIcon,
        file: String,
        data: Vec<u8>,
    },
}

/// The standard file attachment icons (§12.5.6.15).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttachIcon {
    #[default]
    PushPin,
    Paperclip,
    Graph,
    Tag,
}

impl AttachIcon {
    pub const ALL: [AttachIcon; 4] = [AttachIcon::PushPin, AttachIcon::Paperclip, AttachIcon::Graph, AttachIcon::Tag];
    pub fn name(self) -> &'static str {
        annotation_name!(self; PushPin, Paperclip, Graph, Tag)
    }
    pub fn from_name(n: &str) -> Option<AttachIcon> {
        Self::ALL.into_iter().find(|i| i.name().eq_ignore_ascii_case(n))
    }
}

/// A rectangle `[x0 y0 x1 y1]` as a quad in Acrobat's order (top-left, top-right, bottom-left,
/// bottom-right).
pub fn rect_quad(r: [f64; 4]) -> [f64; 8] {
    let [x0, y0, x1, y1] = normalize(r);
    [x0, y1, x1, y1, x0, y0, x1, y0]
}

#[derive(Clone, Copy)]
enum Tool {
    Note,
    Highlight,
    Underline,
    Strikeout,
    Squiggly,
    Rectangle,
    Oval,
    Line,
    Arrow,
    Ink,
    Freehand,
    Signature,
    TextBox,
    Typewriter,
    Callout,
    Mark,
    Stamp,
    CustomStamp,
    TypedSignature,
    Redact,
    Polygon,
    Cloud,
    Polyline,
    Caret,
    Attachment,
}

struct ToolDefaults {
    subtype: &'static str,
    subject: &'static str,
    color: Rgb,
    width: f64,
}

const ANNOTATION_TOOLS: [ToolDefaults; 25] = {
    const RED: Rgb = [0.89, 0.13, 0.13];
    const BLUE: Rgb = [0.0, 0.47, 0.84];
    const BLACK: Rgb = [0.0; 3];
    const YELLOW: Rgb = [1.0, 0.94, 0.0];
    const fn tool(subtype: &'static str, subject: &'static str, color: Rgb, width: f64) -> ToolDefaults {
        ToolDefaults { subtype, subject, color, width }
    }
    [
        tool("Text", "Sticky Note", [1.0, 0.82, 0.0], DEFAULT_NOTE_STROKE_WIDTH),
        tool("Highlight", "Highlight", YELLOW, 1.0),
        tool("Underline", "Underline", BLUE, 1.0),
        tool("StrikeOut", "Strikethrough", RED, 1.0),
        tool("Squiggly", "Squiggly", [0.18, 0.62, 0.36], 1.0),
        tool("Square", "Rectangle", RED, 2.0),
        tool("Circle", "Oval", RED, 2.0),
        tool("Line", "Line", RED, 2.0),
        tool("Line", "Arrow", RED, 2.0),
        tool("Ink", "Pencil", [0.0, 0.4, 0.87], 2.0),
        tool("Ink", "Freehand Highlight", YELLOW, 14.0),
        tool("Ink", "Signature", BLACK, 1.5),
        tool("FreeText", "Text Box", BLACK, 0.0),
        tool("FreeText", "Typewriter", BLACK, 0.0),
        tool("FreeText", "Callout", BLACK, 1.0),
        tool("Stamp", "", BLACK, 1.5),
        tool("Stamp", "Stamp", BLACK, 2.0),
        tool("Stamp", "Stamp", BLACK, 0.0),
        tool("Stamp", "Signature", BLACK, 0.0),
        tool("Redact", "Redact", RED, 1.0),
        tool("Polygon", "Polygon", RED, 2.0),
        tool("Polygon", "Cloud", RED, 2.0),
        tool("PolyLine", "Polygonal Line", RED, 2.0),
        tool("Caret", "Inserted Text", BLUE, 1.0),
        tool("FileAttachment", "File Attachment", BLUE, 1.0),
    ]
};

impl Shape {
    fn tool(&self) -> Tool {
        match self {
            Self::Note { .. } => Tool::Note,
            Self::TextMarkup { kind, .. } => match kind {
                Markup::Highlight => Tool::Highlight,
                Markup::Underline => Tool::Underline,
                Markup::StrikeOut => Tool::Strikeout,
                Markup::Squiggly => Tool::Squiggly,
            },
            Self::Rectangle { .. } => Tool::Rectangle,
            Self::Oval { .. } => Tool::Oval,
            Self::Line { start: LineEnding::None, end: LineEnding::OpenArrow, .. } => Tool::Arrow,
            Self::Line { .. } => Tool::Line,
            Self::Ink { .. } => Tool::Ink,
            Self::FreehandHighlight { .. } => Tool::Freehand,
            Self::Signature { .. } => Tool::Signature,
            Self::TextBox { .. } => Tool::TextBox,
            Self::Typewriter { .. } => Tool::Typewriter,
            Self::Callout { .. } => Tool::Callout,
            Self::Mark { .. } => Tool::Mark,
            Self::Stamp { .. } => Tool::Stamp,
            Self::CustomStamp { .. } => Tool::CustomStamp,
            Self::TypedSignature { .. } => Tool::TypedSignature,
            Self::Redact { .. } => Tool::Redact,
            Self::Polygon { cloud: true, .. } => Tool::Cloud,
            Self::Polygon { .. } => Tool::Polygon,
            Self::PolyLine { .. } => Tool::Polyline,
            Self::Caret { .. } => Tool::Caret,
            Self::Attachment { .. } => Tool::Attachment,
        }
    }

    fn definition(&self) -> &'static ToolDefaults {
        &ANNOTATION_TOOLS[self.tool() as usize]
    }

    /// Return the PDF `/Subtype` name for this annotation shape.
    pub fn subtype(&self) -> &'static str {
        self.definition().subtype
    }

    pub(crate) fn subject(&self) -> &'static str {
        match self {
            Self::Mark { mark, .. } => mark.label(),
            Self::Stamp { stamp, .. } => match stamp.group() {
                StampGroup::Dynamic => "Dynamic stamp",
                StampGroup::SignHere => "Sign Here",
                StampGroup::StandardBusiness => self.definition().subject,
            },
            _ => self.definition().subject,
        }
    }
}

/// The standard fonts of redaction overlay text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayFont {
    #[default]
    Helvetica,
    Times,
    Courier,
}

impl OverlayFont {
    pub const ALL: [OverlayFont; 3] = [OverlayFont::Helvetica, OverlayFont::Times, OverlayFont::Courier];

    pub fn name(self) -> &'static str {
        match self {
            OverlayFont::Helvetica => "Helvetica",
            OverlayFont::Times => "Times Roman",
            OverlayFont::Courier => "Courier",
        }
    }

    /// The `/DA` font resource name (Acrobat's form font names).
    pub fn resource(self) -> &'static str {
        match self {
            OverlayFont::Helvetica => "Helv",
            OverlayFont::Times => "TiRo",
            OverlayFont::Courier => "Cour",
        }
    }

    pub fn from_resource(n: &str) -> OverlayFont {
        match n {
            "TiRo" | "Times-Roman" | "TimesRoman" => OverlayFont::Times,
            "Cour" | "Courier" => OverlayFont::Courier,
            _ => OverlayFont::Helvetica,
        }
    }
}

/// How redaction overlay text is drawn (Redaction Properties ▸ Appearance).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayLook {
    pub font: OverlayFont,
    /// Points; 0 = auto-size to fit the area.
    pub size: f64,
    pub color: Rgb,
    /// 0 left, 1 centre, 2 right.
    pub align: u8,
    /// Repeat the text to fill the area.
    pub repeat: bool,
}

impl Default for OverlayLook {
    fn default() -> Self {
        Self { font: OverlayFont::Helvetica, size: 0.0, color: [1.0, 0.0, 0.0], align: 1, repeat: false }
    }
}

/// How a comment looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// Stroke colour (text colour for text boxes, icon colour for notes).
    pub color: Rgb,
    /// 0–1 (`/CA`).
    pub opacity: f64,
    /// Border / stroke width in points (0 = none).
    pub width: f64,
    /// Interior fill for rectangles and ovals (`/IC`), background for text boxes.
    pub fill: Option<Rgb>,
    /// A text box's, typewriter text's or callout's border colour where it differs from the
    /// text's (`None`: the text colour), the stroking colour in its `/DA`.
    pub border_color: Option<Rgb>,
    /// A text box's or typewriter text's border shape (a callout's is always a rectangle).
    pub border_shape: BorderShape,
    /// The fill's own opacity, 0–1 (`/ca`), where it differs from `opacity` (which is then the
    /// line's or border's); `None`: as `opacity`.
    pub fill_opacity: Option<f64>,
    /// A text box's text's own opacity, 0–1 (`/PCTextOpacity`); `None`: as the fill's.
    pub text_opacity: Option<f64>,
}

/// The style properties changed by one annotation edit. `None` leaves a property unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleChange {
    pub color: Option<Rgb>,
    pub opacity: Option<f64>,
    pub width: Option<f64>,
    pub endings: Option<Vec<LineEnding>>,
}

impl StyleChange {
    pub fn new(color: Option<Rgb>, opacity: Option<f64>, width: Option<f64>, endings: Option<Vec<LineEnding>>) -> Self {
        Self { color, opacity, width, endings }
    }
}

/// Inputs for replacing selected text with a grouped strikeout and caret annotation.
pub struct TextReplacement<'a> {
    pub page: usize,
    pub quads: &'a [[f64; 8]],
    pub replacement: &'a str,
    pub author: &'a str,
    pub strike: &'a Style,
    pub caret: &'a Style,
    pub strike_meta: &'a Meta,
    pub caret_meta: &'a Meta,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: [1.0, 0.82, 0.0],
            opacity: 1.0,
            width: 1.0,
            fill: None,
            fill_opacity: None,
            text_opacity: None,
            border_color: None,
            border_shape: BorderShape::Rectangle,
        }
    }
}

/// The shape of a text box's or typewriter text's border (Baya PDF's `/PCBorderShape`, absent for
/// a rectangle). An oval or a circle goes around the text box, which keeps its place: `/Rect`
/// grows to hold it, centred on the text box, and `/RD` says where the text box is inside
/// (§12.5.6.6), as for a callout. Other apps that redraw the comment draw a rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BorderShape {
    #[default]
    Rectangle,
    Oval,
    Circle,
}

fn center_and_half_size(rect: [f64; 4]) -> ([f64; 4], [f64; 2], [f64; 2]) {
    let rect = normalize(rect);
    let [x, y, right, top] = rect;
    (rect, [x.midpoint(right), y.midpoint(top)], [(right - x) / 2.0, (top - y) / 2.0])
}

impl BorderShape {
    pub const ALL: [BorderShape; 3] = [BorderShape::Rectangle, BorderShape::Oval, BorderShape::Circle];

    pub fn name(self) -> &'static str {
        annotation_name!(self; Rectangle, Oval, Circle)
    }

    /// `rectangle`, `oval` or `circle`, in any case.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.name().eq_ignore_ascii_case(s))
    }

    /// The border shape of FreeText `d`: always a rectangle for a callout.
    pub fn of(d: &Dict) -> Self {
        match (d.get(b"CL"), d.name(b"PCBorderShape")) {
            (None, Some(b"Oval")) => Self::Oval,
            (None, Some(b"Circle")) => Self::Circle,
            _ => Self::Rectangle,
        }
    }

    /// The rectangle this shape, with a border `width` wide, takes around text box `tb`, centred on
    /// it: an oval through the text box's corners (`√2` its size), a point clear of the border; a
    /// circle around the text's lines (`text`: the widest line's width and the lines' height, when
    /// known), a point clear of the border and touching the text box's longer sides at least
    /// (its corners, padding only, may lie outside), else through the box's corners; the text box
    /// itself for a rectangle.
    pub fn around(self, tb: [f64; 4], width: f64, text: Option<[f64; 2]>) -> [f64; 4] {
        let (tb, [cx, cy], [hx, hy]) = center_and_half_size(tb);
        let gap = width.max(0.0) + 1.0;
        let (ax, ay) = match self {
            BorderShape::Rectangle => return tb,
            BorderShape::Oval => (hx * std::f64::consts::SQRT_2 + gap, hy * std::f64::consts::SQRT_2 + gap),
            BorderShape::Circle => {
                let r = match text {
                    Some([w, h]) => ((w / 2.0).hypot(h / 2.0) + gap).max(hx).max(hy),
                    None => hx.hypot(hy) + gap,
                };
                (r, r)
            }
        };
        [cx - ax, cy - ay, cx + ax, cy + ay]
    }

    /// The text box inside `outer` for this shape when none is recorded: the inverse of
    /// [`Self::around`] for an oval, a box through a circle's corners for a circle, keeping the
    /// proportions of `was` (the one it had).
    pub(crate) fn inside(self, outer: [f64; 4], width: f64, was: [f64; 4]) -> [f64; 4] {
        let (o, [cx, cy], [hx, hy]) = center_and_half_size(outer);
        let gap = width.max(0.0) + 1.0;
        let (ix, iy) = match self {
            BorderShape::Rectangle => return o,
            BorderShape::Oval => ((hx - gap) / std::f64::consts::SQRT_2, (hy - gap) / std::f64::consts::SQRT_2),
            BorderShape::Circle => {
                let (_, _, [wx, wy]) = center_and_half_size(was);
                let k = (hx.min(hy) - gap) / wx.hypot(wy).max(1e-6);
                (wx * k, wy * k)
            }
        };
        let (ix, iy) = (ix.max(0.5), iy.max(0.5));
        [cx - ix, cy - iy, cx + ix, cy + iy]
    }
}

impl Style {
    /// The default look of each commenting tool.
    pub fn default_for(shape: &Shape) -> Self {
        let definition = shape.definition();
        let mut style = Self { color: definition.color, width: definition.width, ..Self::default() };
        match shape {
            Shape::Stamp { stamp, .. } => style.color = stamp.color(),
            Shape::FreehandHighlight { .. } => style.opacity = 0.35,
            Shape::Redact { .. } => style.fill = Some([0.0; 3]),
            _ => {}
        }
        style
    }
}

/// A comment to add.
#[derive(Clone, Debug, PartialEq)]
pub struct NewAnnotation {
    /// 0-based page index.
    pub page: usize,
    pub shape: Shape,
    pub style: Style,
    /// The comment text (`/Contents`); the text shown by a text box.
    pub contents: String,
    /// `/T` (shown as the comment's author).
    pub author: String,
}

/// Values stamped onto what an edit creates or changes, supplied by the caller so edits stay
/// deterministic: a PDF date (`D:…`) and a unique id for `/NM`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Meta {
    pub date: Option<String>,
    pub id: String,
}

/// Review states a reply can set (§12.5.6.3, Table 172; Acrobat's "Set status").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewState {
    None,
    Accepted,
    Rejected,
    Cancelled,
    Completed,
}

impl ReviewState {
    pub fn name(self) -> &'static str {
        annotation_name!(self; None, Accepted, Rejected, Cancelled, Completed)
    }

    pub fn from_name(n: &str) -> Option<Self> {
        [Self::None, Self::Accepted, Self::Rejected, Self::Cancelled, Self::Completed].into_iter().find(|s| s.name().eq_ignore_ascii_case(n))
    }
}

// ── building ────────────────────────────────────────────────────────────────────────────────

/// Annotation flags (§12.5.3).
pub(crate) const FLAG_PRINT: i64 = 4;

pub(crate) const FLAG_NO_ZOOM: i64 = 8;

pub(crate) const FLAG_NO_ROTATE: i64 = 16;

pub(crate) const FLAG_HIDDEN: i64 = 2;

pub(crate) const FLAG_NO_VIEW: i64 = 32;

pub(crate) const FLAG_LOCKED: i64 = 128;

/// Size of a note icon (points, unscaled by zoom).
pub const NOTE_SIZE: f64 = 20.0;

/// The default 2-unit stroke of a 24-unit note icon, at its nominal size in points.
pub const DEFAULT_NOTE_STROKE_WIDTH: f64 = NOTE_SIZE / 12.0;
