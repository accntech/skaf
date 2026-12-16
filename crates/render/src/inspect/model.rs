use super::{HashMap, HashSet};

/// What kind of XFA form a document has (`/AcroForm /XFA`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Xfa {
    /// The pages and fields are ordinary PDF; the XFA packets describe the same form (and hold
    /// its data, which Acrobat shows in preference to the fields).
    Static,
    /// The form is laid out from the XFA packets at open (`/NeedsRendering`, or no fields and a
    /// configuration that doesn't forbid dynamic rendering): the PDF pages are only a placeholder.
    Dynamic,
}

/// A page's presentation transition and display time (ISO 32000-2 §12.4.4): how the page comes
/// into view in a full-screen presentation, and how long it stays before advancing. Only pages
/// carrying `/Trans` or `/Dur` are listed. Values outside the spec's ranges fall back to the
/// defaults rather than being refused.
#[derive(Clone, Debug, PartialEq)]
pub struct PageTransition {
    pub page: usize,
    /// `/Trans /S`; `None` when the page has only `/Dur`.
    pub style: Option<TransitionStyle>,
    /// `/D`: how long the transition takes, in seconds (default 1).
    pub duration: f32,
    /// `/Dm /H` (true) or `/V` (Split, Blinds).
    pub horizontal: bool,
    /// `/M /I` (true) or `/O` (Split, Box, Fly).
    pub inward: bool,
    /// `/Di`: 0, 90, 180, 270 or 315 degrees (Wipe, Glitter, Fly, Cover, Uncover, Push); `None`
    /// for `/None` (Fly only).
    pub direction: Option<u16>,
    /// `/SS`: the Fly scale (default 1).
    pub scale: f32,
    /// `/B`: Fly with an opaque backdrop.
    pub opaque: bool,
    /// `/Dur`: seconds the page shows before the presentation advances; `None` waits for the
    /// presenter.
    pub display: Option<f32>,
}

/// The transition styles of ISO 32000-2 table 164 (`/Trans /S`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionStyle {
    Split,
    Blinds,
    Box,
    Wipe,
    Dissolve,
    Glitter,
    /// `/R`: the next page replaces the old one with no effect (the default).
    Replace,
    Fly,
    Push,
    Cover,
    Uncover,
    Fade,
}

#[derive(Clone, Debug)]
pub struct PageInfo {
    /// Displayed size in points, after `/Rotate` and `/UserUnit`.
    pub width: f32,
    pub height: f32,
    /// Page label (`/PageLabels`), falling back to the 1-based page number.
    pub label: String,
    /// Effective crop box in user space [x0, y0, x1, y1] (the visible region).
    pub crop: [f32; 4],
    /// Clockwise page rotation in degrees (0, 90, 180, 270).
    pub rotation: u16,
}

/// A clickable link annotation.
#[derive(Clone, Debug)]
pub struct Link {
    pub page: usize,
    /// Zero-based position in the page's raw `/Annots` array.
    pub index: usize,
    pub rect: [f32; 4],
    /// Where the link is active when that isn't the whole of `rect`: its `/QuadPoints`, 8 numbers
    /// each in user space (ISO 32000-2 Table 176). Empty when the link is active over `rect`
    /// ([`crate::link_quads`]).
    pub quads: Vec<[f32; 8]>,
    pub target: LinkTarget,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// A destination in this document: the 0-based page and where on it the view goes.
    Page(usize, DestView),
    /// A URI action's address, resolved against the catalog's `/URI /Base` when it is a relative
    /// reference ([`crate::resolve_uri`]); not yet checked, as the opener must
    /// (`baya_pdf_engine::links::document_url`).
    Uri(String),
    /// Source of a JavaScript action, decoded with a bounded stream reader (never run while
    /// inspecting).
    JavaScript(String),
    /// A set-layer-visibility action (`SetOCGState`, ISO 32000-2 §12.6.4.13): each change in
    /// order, naming the layer by its optional content group. With `preserve_rb`, a layer turned
    /// on turns off the other layers of its radio-button groups.
    SetLayers {
        changes: Vec<(LayerOp, (u32, u16))>,
        preserve_rb: bool,
    },
    /// A local-file remote Go-To action. The caller resolves `file` relative to the source path.
    /// `launch` marks a Launch action that names a PDF file (see `launch_pdf`), opened the same
    /// way: as a document in Baya PDF, never by the operating system.
    RemoteGoTo {
        launch: bool,
        file: String,
        destination: RemoteDestination,
        new_window: Option<bool>,
    },
    /// An embedded Go-To action (ISO 32000-2 §12.6.4.4, Tables 204–205) to a PDF embedded in
    /// this document: the attachment its target dictionary names as a child (`/R /C`), by its
    /// `/N` key in the EmbeddedFiles name tree or by its file attachment annotation (`/P`, `/A`),
    /// and the destination `/D` in it. The caller opens it from this document's bytes.
    EmbeddedGoTo {
        source: AttachmentSource,
        destination: RemoteDestination,
        new_window: Option<bool>,
    },
    Other(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RemoteDestination {
    Default,
    Page { page: usize, view: DestView },
    Named(String),
}

/// What a set-layer-visibility action does to a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerOp {
    On,
    Off,
    Toggle,
}

/// Where an explicit destination (ISO 32000-2 §12.3.2.2, Table 149) places its page in the
/// window. Coordinates are PDF user space; `None` is a `null` (or unusable) operand, which keeps
/// that part of the view as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DestView {
    /// The top of the page at the current zoom: a destination with no position, or one whose
    /// type is missing or unknown.
    #[default]
    Top,
    /// `/XYZ left top zoom`: the point (left, top) at the window's upper-left corner, at `zoom`
    /// (1.0 = 100%; 0 or null keeps the current zoom).
    Xyz { left: Option<f32>, top: Option<f32>, zoom: Option<f32> },
    /// `/Fit`, and `/FitB` (fit the page's content box; read as the whole page).
    Fit,
    /// `/FitH top`, and `/FitBH`: fit the width, with `top` at the window's top edge.
    FitH { top: Option<f32> },
    /// `/FitV left`, and `/FitBV`: fit the height, with `left` at the window's left edge.
    FitV { left: Option<f32> },
    /// `/FitR left bottom right top`: fit the rectangle `[x0, y0, x1, y1]` (normalized).
    FitR { rect: [f32; 4] },
}

#[derive(Clone, Debug)]
pub struct OutlineItem {
    pub title: String,
    pub page: Option<usize>,
    /// Where on `page` the bookmark goes ([`DestView::Top`] for a bookmark without a page).
    pub view: DestView,
    /// What the bookmark does instead when its action (`/A`, ISO 32000-2 §12.3.3 Table 151) goes
    /// nowhere in this document: a web address, another PDF, a layer change, or an action named
    /// but not run ([`LinkTarget::Other`]), read as a link's is. Never [`LinkTarget::Page`]: a
    /// go-to is `page` and `view`.
    pub action: Option<LinkTarget>,
    pub children: Vec<OutlineItem>,
    /// Whether the bookmark starts open: only a positive `/Count` says so (ISO 32000-2 §12.3.3,
    /// Table 151). A negative one is closed, and so is a missing one, which a bookmark with
    /// children should not have.
    pub open: bool,
    /// The title's colour (`/C`, DeviceRGB, ISO 32000-2 §12.3.3 Table 151), or `None` for the
    /// default black or a value that isn't three numbers.
    pub color: Option<[f32; 3]>,
    /// The title's style (`/F`, Table 152): bit 1 italic, bit 2 bold.
    pub italic: bool,
    pub bold: bool,
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub page: usize,
    pub subtype: String,
    pub author: Option<String>,
    pub contents: Option<String>,
    pub modified: Option<String>,
    /// The original PDF `/M` value, before user-facing date formatting.
    pub modified_pdf: Option<String>,
    /// `/NM` of this annotation, and of the one it replies to (`/IRT`).
    pub name: Option<String>,
    pub in_reply_to: Option<String>,
    /// The page and `/Annots` position of the comment `/IRT` points at, found by object
    /// reference. Threads follow this rather than `/NM`, which need not be unique: PyMuPDF
    /// names the first comment on every page `fitz-A0`. `None` when `/IRT` leads to no listed
    /// comment ([`link_replies`]).
    pub parent: Option<(usize, usize)>,
    /// `/RT /Group` (ISO 32000-2 §12.5.6.2, Table 172): with a `parent`, a subordinate of the
    /// group whose primary `/IRT` points at, not a reply ([`Self::is_group_member`]). Its own
    /// text, author, colour and dates are ignored; see [`group_primaries`].
    pub grouped: bool,
    /// Rect in PDF user space: [x0, y0, x1, y1].
    pub rect: [f32; 4],
    pub color: Option<[f32; 3]>,
    /// Position in the page's `/Annots` (how edits address the comment).
    pub index: usize,
    /// For a status reply (`/State`, Acrobat's "Set status"): the state it sets.
    pub state: Option<String>,
    /// Text markup quadrilaterals (`/QuadPoints`), 8 numbers each.
    pub quads: Vec<[f32; 8]>,
    /// The Locked flag (`/F` bit 8): the comment can't be moved, resized, restyled or deleted.
    pub locked: bool,
    /// `/IT`, the intent: `FreeTextCallout`, `PolygonCloud`, `FreeTextTypeWriter`…
    pub intent: Option<String>,
    /// A Fill & Sign mark: typed text, a check, cross, dot or line, or a typed, drawn or picture
    /// signature or initials (the rules of `baya_pdf_annot::is_fill_sign`).
    pub fill_sign: bool,
    /// The NoRotate flag (`/F` bit 5), set on sticky notes and attachments: on a turned page the
    /// appearance stays upright, turned about the upper-left corner of `rect`
    /// ([`Self::shown_rect`]).
    pub no_rotate: bool,
    /// The points that shape a line (its two ends, `/L`), connected lines, a polygon or a cloud
    /// (their corners, `/Vertices`), or a callout (its arrow point and knee: `/CL` without its
    /// end, which follows the text box), in user space; empty for other comments.
    pub points: Vec<[f32; 2]>,
    /// A callout's text box (`/Rect` inset by `/RD`), in user space; `None` for other comments.
    pub text_box: Option<[f32; 4]>,
    /// The comment's pop-up window (`/Popup`): where it sits and whether it is open.
    pub popup: Option<Popup>,
}

/// How far [`group_primaries`] follows `/IRT` from a group subordinate to its primary.
pub const MAX_GROUP_DEPTH: usize = 64;

/// A comment's pop-up window (ISO 32000-2 §12.5.6.14).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Popup {
    /// `/Rect` of the `/Popup` annotation, in user space.
    pub rect: [f32; 4],
    /// `/Open`: shown open.
    pub open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    CheckBox,
    Radio,
    PushButton,
    Combo,
    List,
    Signature,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub kind: FieldKind,
    pub value: Option<String>,
    pub page: Option<usize>,
    pub tooltip: Option<String>,
    pub has_actions: bool,
    /// Rect of the first widget, in user space.
    pub rect: Option<[f32; 4]>,
}

#[derive(Clone, Debug)]
pub struct Layer {
    /// Object number and generation of the optional content group.
    pub id: (u32, u16),
    pub name: String,
    pub visible: bool,
    /// Shown as the file opens: the default configuration (`/OCProperties /D`).
    pub initial: bool,
}

/// One row of the Layers panel ([`DocInfo::layer_order`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerRow {
    /// Nesting level, 0 at the top: a nested array's entries are one deeper than the layer or
    /// label before them.
    pub depth: usize,
    pub item: LayerItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerItem {
    /// A layer, by its index in [`DocInfo::layers`].
    Layer(usize),
    /// A text label heading a nested array: not a layer, so it can't be selected or toggled.
    Label(String),
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub description: Option<String>,
    /// Whether the file specification contained `/Desc`, including an empty value.
    pub has_description: bool,
    /// The file's size in bytes: counted when its stream is stored unfiltered, else the
    /// `/Params /Size` it declares (ISO 32000-2 §7.11.4), else the stored length.
    pub size: Option<usize>,
    /// The `/Params /Size` the file declares when it is not the size counted (`size`). Only an
    /// unfiltered stream is counted without decoding it, so a filtered one is never flagged.
    pub declared_size: Option<usize>,
    pub source: AttachmentSource,
}

/// Where an attachment lives (so its bytes can be fetched on demand).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachmentSource {
    /// Document-level: `/Names /EmbeddedFiles` entry with this key.
    Document { key: String },
    /// A FileAttachment annotation: page index and position in the page's `/Annots`.
    Annotation { page: usize, index: usize },
}

/// A PDF portfolio: a catalog with a `/Collection` (ISO 32000-2 §7.11.6, Table 153). Its pages
/// are a cover sheet for viewers that show no file list; its documents are its attachments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Portfolio {
    /// The document to present first (`/D`): the index in `DocInfo::attachments` of the
    /// `/EmbeddedFiles` entry it names. `None` without `/D` (the portfolio's own pages come
    /// first) or when it names no listed attachment.
    pub initial: Option<usize>,
    /// How the file list first shows (`/View`).
    pub view: PortfolioView,
}

/// A portfolio's initial view (`/Collection /View`, Table 153).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortfolioView {
    /// `D`, the default: the files with their details.
    #[default]
    Details,
    /// `T`: the files as tiles.
    Tile,
    /// `H`: the file list starts hidden, shown when the reader asks for it.
    Hidden,
    /// `C`: a custom navigator (`/Navigator`).
    Custom,
}

/// A font used by the document (Document Properties ▸ Fonts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontInfo {
    /// BaseFont without the subset tag.
    pub name: String,
    /// Type1, TrueType, Type0, Type3, MMType1, CIDFontType0/2 …
    pub kind: String,
    pub embedded: bool,
    pub subset: bool,
    pub encoding: Option<String>,
    /// The face standing in for a program the document does not embed. `None` when the font is
    /// embedded (nothing stands in) or when no face was available at all -- `substitution` then
    /// says which of the two it is.
    pub substitute: Option<String>,
    /// Why a face was substituted, as a sentence for whoever has to act on it. `None` only when
    /// the document's own glyphs are being shown.
    pub substitution: Option<String>,
}

impl TransitionStyle {
    const LABELS: [(&'static str, Self); 12] = [
        ("R", Self::Replace),
        ("Fly", Self::Fly),
        ("Box", Self::Box),
        ("Blinds", Self::Blinds),
        ("Push", Self::Push),
        ("Glitter", Self::Glitter),
        ("Fade", Self::Fade),
        ("Cover", Self::Cover),
        ("Uncover", Self::Uncover),
        ("Wipe", Self::Wipe),
        ("Dissolve", Self::Dissolve),
        ("Split", Self::Split),
    ];
    pub fn name(self) -> &'static str {
        Self::LABELS.iter().find_map(|(k, v)| (*v == self).then_some(*k)).unwrap_or("R")
    }
    pub fn from_name(name: &str) -> Self {
        Self::LABELS.iter().find_map(|(k, v)| (*k == name).then_some(*v)).unwrap_or(Self::Replace)
    }
}
impl PortfolioView {
    pub fn name(self) -> &'static str {
        ["details", "tile", "hidden", "custom"][self as usize]
    }
}
fn turn(mut p: [f64; 2], angle: u16) -> [f64; 2] {
    if angle < 360 && angle.is_multiple_of(90) {
        for _ in 0..angle / 90 {
            p = [1. - p[1], p[0]];
        }
    }
    p
}
fn ordered([x, y]: [f32; 2], [r, t]: [f32; 2]) -> [f32; 4] {
    [x.min(r), y.min(t), x.max(r), y.max(t)]
}
impl PageInfo {
    pub fn view_to_user(&self, x: f32, y: f32) -> [f32; 2] {
        self.view_to_user_f64(x.into(), y.into()).map(|v| v as f32)
    }
    pub fn user_to_view(&self, x: f32, y: f32) -> [f32; 2] {
        self.user_to_view_f64(x.into(), y.into()).map(|v| v as f32)
    }
    pub fn view_to_user_f64(&self, x: f64, y: f64) -> [f64; 2] {
        let origin = [x / f64::from(self.width).max(0.001), y / f64::from(self.height).max(0.001)];
        let [u, v] = turn(origin, 360u16.saturating_sub(self.rotation));
        let [l, b, r, t] = self.crop.map(f64::from);
        [l + (r - l) * u, t - (t - b) * v]
    }
    pub fn user_to_view_f64(&self, x: f64, y: f64) -> [f64; 2] {
        let [l, b, r, t] = self.crop.map(f64::from);
        let [u, v] = turn([(x - l) / (r - l).max(0.001), (t - y) / (t - b).max(0.001)], self.rotation);
        [f64::from(self.width) * u, f64::from(self.height) * v]
    }
    pub fn xyz_for_view(&self, x: Option<f32>, y: Option<f32>) -> [Option<f32>; 2] {
        let mut valid = [x, y].map(|v| v.filter(|n| n.is_finite()));
        let p = self.view_to_user(valid[0].unwrap_or_default(), valid[1].unwrap_or_default());
        if !self.rotation.is_multiple_of(180) {
            valid.swap(0, 1);
        }
        std::array::from_fn(|i| valid[i].map(|_| p[i]))
    }
    pub fn dest_fraction(&self, x: Option<f32>, y: Option<f32>, view_rotation: u16) -> [Option<f32>; 2] {
        let [l, b, r, t] = self.crop;
        let frac = |v: f32| v.is_finite().then_some(v.clamp(0., 1.));
        let mut coords = [x.and_then(|n| frac((n - l) / (r - l).max(0.001))), y.and_then(|n| frac((t - n) / (t - b).max(0.001)))];
        let angle = (u32::from(self.rotation) + u32::from(view_rotation)) % 360;
        if angle.is_multiple_of(90) {
            for _ in 0..angle / 90 {
                coords = [coords[1].map(|n| 1. - n), coords[0]];
            }
        }
        coords
    }
    pub fn view_rect_to_user(&self, [x, y, r, b]: [f32; 4]) -> [f32; 4] {
        ordered(self.view_to_user(x, y), self.view_to_user(r, b))
    }
    pub fn view_rect_to_quad(&self, [x, y, r, b]: [f32; 4]) -> [f64; 8] {
        let [[a, b], [c, d], [e, f], [g, h]] = [[x, y], [r, y], [x, b], [r, b]].map(|[u, v]| self.view_to_user(u, v));
        [a, b, c, d, e, f, g, h].map(f64::from)
    }
}
impl Link {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let pad = if self.quads.is_empty() { 0. } else { crate::link_area::RECT_SLACK };
        [x, y].iter().enumerate().all(|(i, n)| (self.rect[i] - pad..=self.rect[i + 2] + pad).contains(n))
            && (self.quads.is_empty() || self.quads.iter().any(|quad| crate::quad_contains(quad, x, y)))
    }
}
impl DestView {
    pub fn from_operands(kind: Option<&[u8]>, operands: &[Option<f32>]) -> Self {
        let [a, b, c, d] = std::array::from_fn(|i| operands.get(i).copied().flatten().filter(|v| v.is_finite()));
        match (kind.unwrap_or_default(), [a, b, c, d]) {
            (b"FitR", [Some(x), Some(y), Some(r), Some(t)]) => Self::FitR { rect: ordered([x, y], [r, t]) },
            (b"FitH" | b"FitBH", _) => Self::FitH { top: a },
            (b"FitV" | b"FitBV", _) => Self::FitV { left: a },
            (b"XYZ", _) => Self::Xyz { left: a, top: b, zoom: c.filter(|v| *v > 0.) },
            (b"Fit" | b"FitB", _) => Self::Fit,
            _ => Self::Top,
        }
    }
}
type Key = (usize, usize);
impl Annotation {
    fn key(&self) -> Key {
        (self.page, self.index)
    }
    pub fn is_mark(&self) -> bool {
        self.state.as_deref().is_some_and(|s| ["Marked", "Unmarked"].contains(&s))
    }
    pub fn is_reply(&self) -> bool {
        self.parent.is_some()
    }
    pub fn is_comment(&self) -> bool {
        self.parent.is_none() && self.state.is_none()
    }
    pub fn is_group_member(&self) -> bool {
        self.parent.is_some() && self.grouped
    }
    pub fn replies_to(&self, other: &Self) -> bool {
        Some(other.key()) == self.parent
    }
    fn adjust(&self, rect: [f64; 4], rotation: u16, inverse: bool) -> [f64; 4] {
        if !self.no_rotate {
            return rect;
        }
        let [a, b, c, d] = rect;
        let (l, t) = (a.min(c), b.max(d));
        let (w, h) = ((a - c).abs(), (b - d).abs());
        let (dx, dy) = if matches!(rotation, 90 | 270) { (h, w) } else { (w, h) };
        let west = matches!(rotation, 180 | 270);
        let north = matches!(rotation, 90 | 180);
        let x = if !west {
            l
        } else if inverse {
            l + w
        } else {
            l - dx
        };
        let y = if !north {
            t
        } else if inverse {
            t - h
        } else {
            t + dy
        };
        [x, y - dy, x + dx, y]
    }
    pub fn shown_rect(&self, rotation: u16) -> [f32; 4] {
        self.adjust(self.rect.map(f64::from), rotation, false).map(|n| n as f32)
    }
    pub fn shown(&self, rect: [f64; 4], rotation: u16) -> [f64; 4] {
        self.adjust(rect, rotation, false)
    }
    pub fn rect_for_shown(&self, shown: [f64; 4], rotation: u16) -> [f64; 4] {
        self.adjust(shown, rotation, true)
    }
}
pub fn group_primaries(all: &[Annotation]) -> Vec<Option<usize>> {
    let mut result = vec![None; all.len()];
    if !all.iter().any(Annotation::is_group_member) {
        return result;
    }
    let mut ids = HashMap::with_capacity(all.len());
    for (i, a) in all.iter().enumerate() {
        ids.entry(a.key()).or_insert(i);
    }
    for (i, a) in all.iter().enumerate().filter(|(_, a)| a.is_group_member()) {
        let mut cursor = a;
        for _ in 1..MAX_GROUP_DEPTH {
            let Some(&index) = cursor.parent.and_then(|k| ids.get(&k)) else { break };
            cursor = &all[index];
            if !cursor.is_group_member() {
                result[i] = Some(index);
                break;
            }
        }
    }
    result
}
pub fn fill_group_text(all: &mut [Annotation]) {
    if !all.iter().any(|a| a.subtype == "Caret" && a.is_group_member()) {
        return;
    }
    for (i, root) in group_primaries(all).into_iter().enumerate() {
        let Some(k) = root else { continue };
        if all[k].subtype == "StrikeOut"
            && all[k].contents.as_deref().unwrap_or_default().is_empty()
            && all[i].subtype == "Caret"
            && let Some(value) = all[i].contents.as_deref().filter(|t| !t.is_empty())
        {
            all[k].contents = Some(value.to_owned());
        }
    }
}

/// Collapse a forest of single-parent links. A component with no terminal
/// vertex is a cycle, including chains that lead into the cycle.
fn roots(edges: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut seen = vec![false; edges.len()];
    let mut end = vec![None; edges.len()];
    let mut trail = Vec::new();
    for i in 0..edges.len() {
        let mut cursor = i;
        let root = loop {
            if seen[cursor] {
                break end[cursor];
            }
            seen[cursor] = true;
            trail.push(cursor);
            if let Some(next) = edges[cursor] {
                cursor = next;
            } else {
                break Some(cursor);
            }
        };
        for j in trail.drain(..) {
            end[j] = root;
        }
    }
    end
}
fn index(all: &[Annotation]) -> HashMap<Key, usize> {
    all.iter().enumerate().filter_map(|(i, a)| (a.subtype != "Popup").then_some((a.key(), i))).collect()
}
pub fn link_replies(annotations: &mut [Annotation]) {
    let targets = index(annotations);
    let edges: Vec<_> = annotations.iter().enumerate().map(|(id, a)| a.parent.and_then(|k| targets.get(&k).copied()).filter(|j| *j != id)).collect();
    for (i, (annotation, top)) in annotations.iter_mut().zip(roots(&edges)).enumerate() {
        if top.is_none() || edges[i].is_none() {
            annotation.parent = None;
        } else if annotation.grouped && annotation.parent.is_some_and(|k| k.0 != annotation.page) {
            annotation.in_reply_to = None;
            annotation.parent = None;
        }
    }
}
pub fn thread_tops(annotations: &[Annotation]) -> HashMap<Key, Key> {
    let ids: HashMap<_, _> = annotations.iter().map(Annotation::key).zip(0..).collect();
    let edges: Vec<_> = annotations.iter().map(|a| a.parent.and_then(|id| ids.get(&id).copied())).collect();
    let mut result = HashMap::new();
    for (a, top) in annotations.iter().zip(roots(&edges)) {
        if let Some(parent) = a.parent {
            let target = top.map(|j| annotations[j].parent.unwrap_or_else(|| annotations[j].key())).unwrap_or(parent);
            result.insert(a.key(), target);
        }
    }
    result
}
pub struct ReviewStates<'a> {
    by_target: HashMap<Key, Vec<&'a Annotation>>,
}
impl<'a> ReviewStates<'a> {
    pub fn new(all: &'a [Annotation]) -> Self {
        let mut by_target: HashMap<Key, Vec<&'a Annotation>> = HashMap::new();
        if all.iter().any(|a| a.state.is_some()) {
            let lookup = index(all);
            let group = group_primaries(all);
            let edges: Vec<_> = all.iter().map(|a| a.state.as_ref().and(a.parent).and_then(|k| lookup.get(&k).copied())).collect();
            for (a, root) in all.iter().zip(roots(&edges)) {
                if let Some(k) = root
                    && a.state.is_some()
                    && all[k].state.is_none()
                {
                    let owner = group[k].unwrap_or(k);
                    by_target.entry(all[owner].key()).or_default().push(a);
                }
            }
        }
        Self { by_target }
    }
    pub fn history(&self, target: &Annotation) -> &[&'a Annotation] {
        self.by_target.get(&target.key()).map_or(&[], Vec::as_slice)
    }
    fn current(&self, target: &Annotation, marks: bool) -> Vec<(&'a str, &'a str)> {
        let records = || self.history(target).iter().copied().filter(|r| r.is_mark() == marks);
        let mut order = vec![];
        let mut known = HashSet::new();
        let mut answered = HashSet::new();
        for record in records() {
            if known.insert(record.reviewer()) {
                order.push(record.reviewer());
            }
            if let Some(p) = record.parent {
                answered.insert((record.reviewer(), p));
            }
        }
        let mut latest = HashMap::new();
        for record in records() {
            let name = record.reviewer();
            if !answered.contains(&(name, record.key()))
                && let Some(state) = record.state.as_deref()
            {
                latest.insert(name, state);
            }
        }
        order.into_iter().filter_map(|k| Some((k, *latest.get(k)?))).collect()
    }
    pub fn statuses(&self, target: &Annotation) -> Vec<(&'a str, &'a str)> {
        self.current(target, false)
    }
    pub fn latest_status(&self, target: &Annotation) -> Option<&'a str> {
        self.history(target).iter().rfind(|r| !r.is_mark())?.state.as_deref()
    }
    pub fn marked_by(&self, target: &Annotation, author: &str) -> bool {
        self.current(target, true).contains(&(author.trim(), "Marked"))
    }
    pub fn marked(&self, target: &Annotation) -> Vec<&'a str> {
        self.current(target, true).into_iter().filter_map(|(k, v)| (v == "Marked").then_some(k)).collect()
    }
}
impl Annotation {
    fn reviewer(&self) -> &str {
        self.author.as_deref().map_or("", str::trim)
    }
}
pub(super) fn state_or_default(state: Option<String>, model: Option<&str>) -> Option<String> {
    match (state, model) {
        (None, Some("Review")) => Some("None".to_owned()),
        (None, Some("Marked")) => Some("Unmarked".to_owned()),
        (other, _) => other,
    }
}
#[cfg(test)]
mod review_state_tests {
    use super::{Annotation, ReviewStates, link_replies, thread_tops};

    /// One annotation of a synthetic page: `key` is its `/NM`, and `irt` the key of the
    /// annotation its `/IRT` references, resolved by position as the readers resolve references.
    type Spec<'s> = (&'s str, Option<&'s str>, &'s str, Option<&'s str>);

    /// The annotations of `specs` on page 0, in order, with their reply links settled as the
    /// readers settle them. An `irt` that names no key references nothing listed.
    fn listed(specs: &[Spec<'_>]) -> Vec<Annotation> {
        let mut all: Vec<Annotation> = specs
            .iter()
            .enumerate()
            .map(|(index, &(nm, irt, author, state))| Annotation {
                page: 0,
                subtype: "Text".into(),
                author: Some(author.into()),
                contents: None,
                modified: None,
                modified_pdf: None,
                name: Some(nm.into()),
                in_reply_to: irt.map(Into::into),
                parent: irt.map(|k| (0, specs.iter().position(|s| s.0 == k).unwrap_or(usize::MAX))),
                grouped: false,
                rect: [0.0; 4],
                color: None,
                index,
                state: state.map(Into::into),
                quads: Vec::new(),
                locked: false,
                intent: None,
                fill_sign: false,
                no_rotate: false,
                points: Vec::new(),
                text_box: None,
                popup: None,
            })
            .collect();
        link_replies(&mut all);
        all
    }

    fn by_name<'a>(all: &'a [Annotation], nm: &str) -> &'a Annotation {
        all.iter().find(|a| a.name.as_deref() == Some(nm)).expect("listed")
    }

    /// The states these replies set (ISO 32000-2 §12.5.6.3, with synthetic files): one status per
    /// reviewer, their latest, whether or not their changes chain; "None" stays listed; a
    /// checkmark only for the reviewer who set it.
    #[test]
    fn review_states_are_each_reviewers_latest_through_chains() {
        let all = listed(&[
            ("c", None, "Alice", None),
            ("b1", Some("c"), "Bob", Some("Accepted")),
            ("k1", Some("c"), "Carol", Some("Completed")),
            ("b2", Some("b1"), "Bob", Some("Rejected")), // chained, per §12.5.6.3
            ("r", Some("c"), "Dan", None),               // a reply, not a state
            ("rs", Some("r"), "Dan", Some("Cancelled")), // a state on the reply, not on c
            ("m1", Some("c"), "Bob", Some("Marked")),
            ("m2", Some("m1"), "Bob", Some("Unmarked")),
            ("m3", Some("c"), "Carol", Some("Marked")),
            ("n", None, "Alice", None),
            ("n1", Some("n"), "Bob", Some("Completed")),
            ("n2", Some("n"), "Bob", Some("None")), // unchained, as Baya PDF wrote it before
            // A loop of state replies belongs to nothing.
            ("x", Some("y"), "Eve", Some("Accepted")),
            ("y", Some("x"), "Eve", Some("Accepted")),
        ]);
        let states = ReviewStates::new(&all);
        let (c, r, n, x) = (by_name(&all, "c"), by_name(&all, "r"), by_name(&all, "n"), by_name(&all, "x"));
        assert_eq!(states.statuses(c), [("Bob", "Rejected"), ("Carol", "Completed")]);
        assert_eq!(states.latest_status(c), Some("Rejected"));
        assert_eq!(states.history(c).len(), 6, "every change, the checkmarks included");
        assert_eq!(states.statuses(r), [("Dan", "Cancelled")]);
        assert!(!states.marked_by(c, "Bob"), "Bob took his off");
        assert!(states.marked_by(c, "Carol"));
        assert!(!states.marked_by(c, "Alice"), "nobody else's checkmark shows");
        assert_eq!(states.marked(c), ["Carol"]);
        assert_eq!(states.statuses(n), [("Bob", "None")], "a status set back to None stays listed");
        assert!(states.statuses(x).is_empty() && states.history(x).is_empty());
    }

    /// §12.5.6.3: a state reply's `/IRT` "shall refer to the original annotation", and a reply is
    /// an annotation of its own. A status set on a reply, and the changes that chain from it, are
    /// that reply's and never its thread's comment's, at any depth of the thread.
    #[test]
    fn a_status_on_a_reply_and_its_chain_stay_the_replys() {
        let all = listed(&[
            ("c", None, "Alice", None),
            ("r", Some("c"), "Bob", None),
            ("rr", Some("r"), "Carol", None),
            ("s1", Some("rr"), "Dan", Some("Accepted")),
            ("s2", Some("s1"), "Dan", Some("Rejected")),
            ("e1", Some("s2"), "Eve", Some("Completed")), // Eve answering Dan's state reply
            ("m1", Some("r"), "Dan", Some("Marked")),
        ]);
        let states = ReviewStates::new(&all);
        let (c, r, rr) = (by_name(&all, "c"), by_name(&all, "r"), by_name(&all, "rr"));
        assert!(states.history(c).is_empty() && states.statuses(c).is_empty(), "not folded to the comment");
        assert!(states.statuses(r).is_empty() && states.marked_by(r, "Dan"));
        assert_eq!(states.statuses(rr), [("Dan", "Rejected"), ("Eve", "Completed")]);
        assert!(states.history(by_name(&all, "s1")).is_empty(), "a state reply has no states of its own");
    }

    /// §12.5.6.2: a group is one comment, its primary's, so a status set on a subordinate is the
    /// group's; one set on an ordinary reply stays the reply's.
    #[test]
    fn a_status_on_a_group_subordinate_is_the_groups() {
        let mut all = listed(&[
            ("p", None, "Alice", None),
            ("sub", Some("p"), "Bob", None),
            ("s", Some("sub"), "Dan", Some("Accepted")),
            ("r", Some("p"), "Carol", None),
            ("rs", Some("r"), "Eve", Some("Rejected")),
        ]);
        all[1].grouped = true;
        let states = ReviewStates::new(&all);
        assert_eq!(states.statuses(by_name(&all, "p")), [("Dan", "Accepted")]);
        assert!(states.history(by_name(&all, "sub")).is_empty());
        assert_eq!(states.statuses(by_name(&all, "r")), [("Eve", "Rejected")]);
    }

    /// States follow object references, not `/NM`: two comments with the same `/NM` (some writers
    /// name the first comment on every page alike) each keep their own statuses.
    #[test]
    fn states_follow_references_not_repeated_names() {
        let mut all = listed(&[
            ("a", None, "Alice", None),
            ("b", None, "Alice", None),
            ("sa", Some("a"), "Bob", Some("Accepted")),
            ("sb", Some("b"), "Bob", Some("Rejected")),
            ("sb2", Some("sb"), "Bob", Some("Completed")),
        ]);
        for a in all.iter_mut().take(2) {
            a.name = Some("dup".into());
        }
        for s in all.iter_mut().skip(2) {
            if s.in_reply_to.as_deref().is_some_and(|k| k == "a" || k == "b") {
                s.in_reply_to = Some("dup".into());
            }
        }
        let states = ReviewStates::new(&all);
        assert_eq!(states.statuses(&all[0]), [("Bob", "Accepted")]);
        assert_eq!(states.statuses(&all[1]), [("Bob", "Completed")]);
    }

    /// A state reply whose `/IRT` references nothing listed, or nothing at all, sets no
    /// annotation's state, and a loop that never reaches an annotation without a state belongs to
    /// nothing even in a list whose links were not settled.
    #[test]
    fn a_state_reply_without_a_listed_target_belongs_to_nothing() {
        let all = listed(&[
            ("c", None, "Alice", None),
            ("gone", Some("deleted"), "Bob", Some("Accepted")),
            ("bare", None, "Bob", Some("Rejected")),
            ("next", Some("gone"), "Bob", Some("Completed")),
        ]);
        let states = ReviewStates::new(&all);
        assert!(all.iter().all(|a| states.history(a).is_empty()));
        // Unsettled: the loop's links are still in place.
        let mut raw = listed(&[("c", None, "Alice", None)]);
        let mut x = raw[0].clone();
        (x.index, x.name, x.state, x.parent) = (1, Some("x".into()), Some("Accepted".into()), Some((0, 2)));
        let mut y = x.clone();
        (y.index, y.name, y.parent) = (2, Some("y".into()), Some((0, 1)));
        raw.extend([x, y]);
        let states = ReviewStates::new(&raw);
        assert!(raw.iter().all(|a| states.history(a).is_empty()));
    }

    /// A long reply chain, as a reviewer's long status history makes (§12.5.6.3: each change
    /// replies to the previous), settles, and its replies file under the comment; a loop, an `/IRT`
    /// to itself and one to nothing listed leave an annotation a comment of its own.
    #[test]
    fn reply_links_settle_at_any_depth_but_not_in_a_loop() {
        let keys: Vec<String> = (0..200).map(|i| format!("r{i}")).collect();
        let mut specs: Vec<Spec<'_>> = vec![("c", None, "Alice", None)];
        for (i, k) in keys.iter().enumerate() {
            specs.push((k, Some(if i == 0 { "c" } else { keys[i - 1].as_str() }), "Bob", None));
        }
        specs.extend([
            ("x", Some("y"), "Eve", None),
            ("y", Some("x"), "Eve", None),
            ("z", Some("x"), "Eve", None),
            ("me", Some("me"), "Eve", None),
            ("lost", Some("unlisted"), "Eve", None),
        ]);
        // In file order and newest first: the first reply read then walks the whole chain at once.
        for newest_first in [false, true] {
            if newest_first {
                specs.reverse();
            }
            let all = listed(&specs);
            let replies: Vec<&Annotation> = all.iter().filter(|a| a.name.as_deref().is_some_and(|n| n.starts_with('r'))).collect();
            assert!(replies.len() == 200 && replies.iter().all(|a| a.is_reply()), "{newest_first}");
            let nowhere = all.iter().filter(|a| matches!(a.name.as_deref(), Some("x" | "y" | "z" | "me" | "lost")));
            assert!(nowhere.clone().count() == 5 && nowhere.clone().all(|a| !a.is_reply()), "a loop, a chain into one, itself or nothing listed");
            let c = by_name(&all, "c");
            let tops = thread_tops(&all);
            assert_eq!(tops.len(), 200, "{newest_first}");
            assert!(tops.values().all(|&t| t == (c.page, c.index)), "{newest_first}");
        }
    }

    /// Review on #4126: a history has no length limit, and a reviewer's name is compared without
    /// surrounding spaces.
    #[test]
    fn a_long_chain_still_reaches_its_comment_and_names_are_trimmed() {
        let keys: Vec<String> = (0..200).map(|i| format!("s{i}")).collect();
        let mut specs: Vec<Spec<'_>> = vec![("c", None, "Alice", None)];
        for (i, k) in keys.iter().enumerate() {
            let parent = if i == 0 { "c" } else { keys[i - 1].as_str() };
            specs.push((k, Some(parent), "Bob", Some(if i == 199 { "Completed" } else { "Accepted" })));
        }
        specs.push(("m", Some("c"), " Carol ", Some("Marked")));
        let all = listed(&specs);
        let states = ReviewStates::new(&all);
        assert_eq!(states.history(&all[0]).len(), 201);
        assert_eq!(states.statuses(&all[0]), [("Bob", "Completed")]);
        assert!(states.marked_by(&all[0], "Carol") && states.marked_by(&all[0], "Carol "));
        assert_eq!(states.marked(&all[0]), ["Carol"]);
        // Listed newest first, the first reply read walks the whole chain at once.
        specs.reverse();
        let all = listed(&specs);
        let states = ReviewStates::new(&all);
        let c = by_name(&all, "c");
        assert_eq!(states.statuses(c), [("Bob", "Completed")]);
        assert_eq!(states.history(c).len(), 201);
    }

    /// The inspector reads a `/StateModel`-only reply as the model's default state, so it counts
    /// as Bob's status (None) on the note.
    #[test]
    fn the_inspector_reads_a_state_model_alone_as_its_default() {
        let objs: Vec<&[u8]> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R 5 0 R] >>",
            b"<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /NM (note) /T (Ann) >>",
            b"<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /NM (bare) /T (Bob) /IRT 4 0 R /F 30 /StateModel (Review) >>",
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        let info = crate::inspect(std::sync::Arc::new(out), None).expect("inspects");
        let note = by_name(&info.annotations, "note");
        assert_eq!(ReviewStates::new(&info.annotations).statuses(note), [("Bob", "None")]);
    }

    /// ISO 32000-2 Table 175: a missing `/State` is "Unmarked if StateModel is Marked; None if
    /// StateModel is Review".
    #[test]
    fn a_state_model_alone_gives_its_default_state() {
        use super::state_or_default;
        assert_eq!(state_or_default(None, Some("Review")).as_deref(), Some("None"));
        assert_eq!(state_or_default(None, Some("Marked")).as_deref(), Some("Unmarked"));
        assert_eq!(state_or_default(None, Some("Other")), None);
        assert_eq!(state_or_default(None, None), None);
        assert_eq!(state_or_default(Some("Accepted".into()), Some("Review")).as_deref(), Some("Accepted"));
    }
}
