//! Read vector records used by embedded Office drawings.
#![forbid(unsafe_code)]

use std::sync::Arc;

mod graphics;
mod placement;
mod windows;

pub use placement::{MAX_BITMAP_SIDE, PlacedClip, PlacedItem, bez_path, crop_window};
pub use windows::{Kind, is_metafile, parse, size, sniff};

/// Retained drawing commands with their logical extent and decode outcome.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture<Records = Vec<Item>> {
    pub extent: [f32; 2],
    pub items: Records,
    pub outcome: DecodeOutcome,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeOutcome {
    pub stop_reason: Option<TruncationReason>,
    losses: [u32; 4],
}

/// Recoverable omissions reported by the decoder.
#[derive(Clone, Copy)]
pub enum DecodeLoss {
    Unsupported,
    Bitmap,
    Clip,
    RasterOperation,
}

impl DecodeOutcome {
    pub fn losses(self, kind: DecodeLoss) -> u32 {
        self.losses[kind as usize]
    }

    fn omitted(&mut self, kind: DecodeLoss, count: u32) {
        let counter = &mut self.losses[kind as usize];
        *counter = counter.saturating_add(count);
    }
}

impl<Records> Picture<Records> {
    pub fn truncated(&self) -> bool {
        self.outcome.stop_reason.is_some()
    }

    pub(crate) fn stop(&mut self, reason: TruncationReason) {
        self.outcome.stop_reason.get_or_insert(reason);
    }

    pub(crate) fn record_loss(&mut self, loss: DecodeLoss) {
        self.outcome.omitted(loss, 1);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TruncationReason {
    PrematureEof,
    OpcodeLimitExceeded,
}

// Windows GDI PS_ENDCAP_*, PS_JOIN_* and TA_* share a packed word
// with unrelated flags. Keep the mask, valid values and fallback together.
// Enum order is the public Rust order, independent of encoded bit values.
macro_rules! gdi_field {
    ($kind:ident, $mask:literal, $zero:ident, $($case:ident = $pattern:literal),+) => {
        #[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
        pub enum $kind { #[default] $zero, $($case),+ }

        impl $kind {
            const fn decode(word: u32) -> Self {
                match word & $mask {
                    $($pattern => Self::$case,)+
                    _ => Self::$zero,
                }
            }
        }
    };
}
gdi_field!(Cap, 0x0f00, Round, Square = 0x0100, Flat = 0x0200);
gdi_field!(Join, 0xf000, Round, Bevel = 0x1000, Miter = 0x2000);
gdi_field!(HAlign, 0x06, Left, Center = 6, Right = 2);
gdi_field!(VAlign, 0x18, Top, Baseline = 24, Bottom = 8);

/// Join geometry and its associated miter allowance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub kind: Join,
    pub miter_limit: f32,
}

impl Corner {
    pub const fn new(kind: Join, miter_limit: f32) -> Self {
        Self { kind, miter_limit }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineStyle<Dash = Vec<f32>> {
    pub cap: Cap,
    pub corner: Corner,
    pub dash: Dash,
}

impl Default for LineStyle {
    fn default() -> Self {
        Self { cap: Cap::default(), corner: Corner::new(Join::default(), 10.), dash: Vec::new() }
    }
}

impl LineStyle {
    pub(crate) fn scaled(&self, factor: f64, limit: f32) -> Option<Self> {
        let mut dash = Vec::new();
        dash.try_reserve_exact(self.dash.len()).ok()?;
        for length in &self.dash {
            let scaled = (f64::from(*length) * factor) as f32;
            if !scaled.is_finite() {
                return None;
            }
            dash.push(scaled);
        }
        Some(Self { cap: self.cap, corner: Corner::new(self.corner.kind, limit), dash })
    }

    pub(crate) fn rescale_dashes(&mut self, factor: f32) {
        for distance in &mut self.dash {
            *distance *= factor;
        }
    }
}

pub(crate) type Color = [u8; 4];
pub(crate) type Region = Option<Vec<[f32; 4]>>;
pub(crate) type Clips = Vec<Arc<ClipPath>>;

/// The rule used to decide which portions of a contour are inside the clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Winding {
    Nonzero,
    Parity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip<G> {
    shape: G,
    winding: Winding,
}

impl<G> Clip<G> {
    pub fn new(shape: G, even_odd: bool) -> Self {
        let winding = if even_odd { Winding::Parity } else { Winding::Nonzero };
        Self { shape, winding }
    }

    pub fn geometry(&self) -> &G {
        &self.shape
    }

    pub fn even_odd(&self) -> bool {
        self.winding == Winding::Parity
    }
}

pub type ClipPath = Clip<Vec<Seg>>;

impl ClipPath {
    fn placed_with(&self, transform: impl FnOnce(&[Seg]) -> Option<kurbo::BezPath>) -> Option<PlacedClip> {
        Some(Clip { shape: transform(&self.shape)?, winding: self.winding })
    }

    pub(crate) fn mapped(&self, transform: impl Fn(f32, f32) -> (f32, f32)) -> Self {
        Self { shape: self.shape.iter().map(|segment| segment.mapped(&transform)).collect(), winding: self.winding }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Path { segs: Vec<Seg>, fill: Option<Color>, stroke: Option<(Color, f32)>, line: LineStyle, even_odd: bool, region: Region, clips: Clips },
    Bitmap { rect: [f32; 4], transform: [f64; 6], width: u32, height: u32, rgba: Vec<u8>, region: Region, clips: Clips },
    Pattern { segs: Vec<Seg>, even_odd: bool, tile: Arc<Tile>, region: Region, clips: Clips },
    Text(Box<Text>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile<Pixels = Vec<u8>> {
    pub dimensions: [u32; 2],
    pub rgba: Pixels,
    repeat: PatternGrid,
}

/// Magnitude and phase of the source pattern's repetition.
#[derive(Clone, Debug, PartialEq)]
struct PatternGrid {
    period: [f32; 2],
    phase: [f32; 2],
}

impl<P: AsRef<[u8]>> Tile<P> {
    pub fn pattern(width: u32, height: u32, rgba: P, cell: [f32; 2], origin: [f32; 2]) -> Option<Self> {
        let pixels = u64::from(width) * u64::from(height);
        if pixels == 0 || pixels.checked_mul(4)? != rgba.as_ref().len() as u64 {
            return None;
        }
        Some(Self { dimensions: [width, height], rgba, repeat: PatternGrid { period: cell, phase: origin } })
    }

    pub(crate) fn transform(&self) -> kurbo::Affine {
        let [x, y] = self.repeat.phase.map(f64::from);
        let [w, h] = self.repeat.period.map(f64::from);
        kurbo::Affine::new([w, 0., 0., h, x, y])
    }

    pub(crate) fn coordinate_map(mut self, mapped: impl Fn(f32, f32) -> (f32, f32), scale: [f32; 2]) -> Self {
        let [x, y] = self.repeat.phase;
        let (x, y) = mapped(x, y);
        self.repeat.phase = [x, y];
        for (period, factor) in self.repeat.period.iter_mut().zip(scale) {
            *period *= factor;
        }
        self
    }
}

/// A subpath instruction, with coordinates grouped into points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg<P = f32> {
    Begin([P; 2]),
    Extend([P; 2]),
    Bezier([[P; 2]; 3]),
    Seal,
}

impl<P> Seg<P> {
    fn mapped<T>(self, mut transform: impl FnMut(P, P) -> (T, T)) -> Seg<T> {
        let mut point = |[x, y]: [P; 2]| {
            let (x, y) = transform(x, y);
            [x, y]
        };
        match self {
            Self::Begin(p) => Seg::Begin(point(p)),
            Self::Extend(p) => Seg::Extend(point(p)),
            Self::Bezier(points) => Seg::Bezier(points.map(point)),
            Self::Seal => Seg::Seal,
        }
    }
}

impl Seg {
    fn curve(self) -> kurbo::PathEl {
        let point = |[x, y]: [f32; 2]| kurbo::Point::new(f64::from(x), f64::from(y));
        match self {
            Self::Begin(p) => kurbo::PathEl::MoveTo(point(p)),
            Self::Extend(p) => kurbo::PathEl::LineTo(point(p)),
            Self::Bezier(points) => {
                let [a, b, end] = points.map(point);
                kurbo::PathEl::CurveTo(a, b, end)
            }
            Self::Seal => kurbo::PathEl::ClosePath,
        }
    }
}

impl Seg<f64> {
    /// Convert a quadratic command to cubic relative to the current point.
    pub(crate) fn from_curve(command: kurbo::PathEl, current: &mut kurbo::Point) -> Self {
        use kurbo::PathEl;
        let (next, segment) = match command {
            PathEl::MoveTo(p) => (p, Self::Begin([p.x, p.y])),
            PathEl::LineTo(p) => (p, Self::Extend([p.x, p.y])),
            PathEl::CurveTo(a, b, p) => (p, Self::Bezier([[a.x, a.y], [b.x, b.y], [p.x, p.y]])),
            PathEl::QuadTo(a, p) => {
                let start = current.lerp(a, 2. / 3.);
                let end = p.lerp(a, 2. / 3.);
                (p, Self::Bezier([[start.x, start.y], [end.x, end.y], [p.x, p.y]]))
            }
            PathEl::ClosePath => return Self::Seal,
        };
        *current = next;
        segment
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Font<Name = String> {
    pub family: Name,
    /// Signed LOGFONT height and optional requested advance width.
    pub metrics: [f32; 2],
    pub weight: u16,
    pub decoration: Decorations,
    pub charset: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decorations(u8);

impl Decorations {
    fn new(italic: bool, underline: bool, strike: bool) -> Self {
        Self(u8::from(italic) | u8::from(underline) << 1 | u8::from(strike) << 2)
    }
    pub const fn italic(self) -> bool {
        self.0 & 1 != 0
    }
    pub const fn underline(self) -> bool {
        self.0 & 2 != 0
    }
    pub const fn strikethrough(self) -> bool {
        self.0 & 4 != 0
    }
}

impl<Name> Font<Name> {
    pub(crate) fn logfont(family: Name, metrics: [f32; 2], weight: u16, flags: [u8; 4]) -> Self {
        let [italic, underline, strike, charset] = flags;
        Self { family, metrics, weight, decoration: Decorations::new(italic != 0, underline != 0, strike != 0), charset }
    }
}

impl<Name: AsRef<str>> Font<Name> {
    pub fn family_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        match self.family.as_ref().trim() {
            "" => fallback,
            found => found,
        }
    }

    pub fn is_bold(&self) -> bool {
        self.weight >= 600
    }
}

pub const SYMBOL_CHARSET: u8 = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub transform: [f64; 6],
    pub text: String,
    pub dx: Vec<f32>,
    pub font: Font,
    pub color: Color,
    pub background: Option<Color>,
    pub h_align: HAlign,
    pub v_align: VAlign,
    pub clip: Option<[f32; 4]>,
    pub region: Region,
    pub clips: Clips,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotMetafile,
    BadHeader,
    NoRecords,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotMetafile => "Drawing does not have a Windows metafile signature",
            Self::BadHeader => "Metafile header is invalid",
            Self::NoRecords => "Metafile does not contain any readable drawing records",
        })
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod gdi_flags {
    use super::*;
    #[test]
    fn decoders_ignore_adjacent_fields_and_reserved_values() {
        for flags in [0, 1, 0xff00_0021] {
            let align = flags | 24 | 2;
            assert_eq!((HAlign::decode(align), VAlign::decode(align)), (HAlign::Right, VAlign::Baseline));
            let pen = flags | 8192 | 256;
            assert_eq!((Cap::decode(pen), Join::decode(pen)), (Cap::Square, Join::Miter));
        }
        assert_eq!(Cap::decode(0xf00), Cap::Round);
        assert_eq!(Join::decode(0xf000), Join::Round);
        assert_eq!(HAlign::decode(4), HAlign::Left);
        assert_eq!(VAlign::decode(16), VAlign::Top);
    }
}
