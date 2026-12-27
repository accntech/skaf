//! DrawingML line ends, shape properties, and connector routing.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use units::{Spin, finite};

use crate::file_choices::file_choices;
use crate::graphic::PathSeg;
use crate::para::{InlineObject, ShapeKind};
use crate::props::Align;
use crate::wordart::TextWarp;

file_choices! {
    /// Stroke end shapes from DrawingML ST_LineCap.
    #[derive(Default)]
    LineCap, ooxml, decode_cap {
        #[default]
        Flat => "flat",
        Square => "sq",
        Round => "rnd",
    }
}

file_choices! {
    /// DrawingML ST_CompoundLine determines the arrangement of stroke bands.
    #[derive(Default)]
    LineCompound, ooxml, from_ooxml_token {
        #[default]
        Single => "sng",
        Double => "dbl",
        ThickThin => "thickThin",
        ThinThick => "thinThick",
        Triple => "tri",
    }
}

impl LineCompound {
    pub fn is_single(&self) -> bool {
        *self == Self::Single
    }

    pub fn from_ooxml(value: &str) -> Option<Self> {
        Self::from_ooxml_token(value)
    }

    /// Each band is (offset from centre, width) as fractions of the total stroke width.
    pub fn bands(self) -> &'static [(f32, f32)] {
        match self {
            Self::Single => &[(0., 1.)],
            Self::Double => &[(-1. / 3., 1. / 3.), (1. / 3., 1. / 3.)],
            Self::ThickThin => &[(-0.25, 0.5), (0.375, 0.25)],
            Self::ThinThick => &[(-0.375, 0.25), (0.25, 0.5)],
            Self::Triple => &[(-5. / 12., 1. / 6.), (0., 1. / 3.), (5. / 12., 1. / 6.)],
        }
    }
}

file_choices! {
    /// DrawingML ST_LineEndWidth and ST_LineEndLength use the same three sizes.
    #[derive(Default)]
    ArrowSize, ooxml, decode_size {
        Small => "sm",
        #[default]
        Medium => "med",
        Large => "lg",
    }
}

file_choices! {
    /// Visible DrawingML ST_LineEndType decorations.
    #[derive(Default)]
    ArrowKind, ooxml, decode_arrow {
        #[default]
        Triangle => "triangle",
        Stealth => "stealth",
        Diamond => "diamond",
        Oval => "oval",
        Arrow => "arrow",
    }
}

/// A connector decoration measured along and across the stroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedArrow", into = "SavedArrow")]
pub struct ArrowStyle {
    tip: ArrowKind,
    dimensions: [ArrowSize; 2],
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default, rename = "ArrowStyle")]
struct SavedArrow {
    kind: ArrowKind,
    width: ArrowSize,
    length: ArrowSize,
}

impl From<SavedArrow> for ArrowStyle {
    fn from(saved: SavedArrow) -> Self {
        Self::new(saved.kind, saved.width, saved.length)
    }
}

impl From<ArrowStyle> for SavedArrow {
    fn from(value: ArrowStyle) -> Self {
        let [length, width] = value.dimensions;
        Self { kind: value.tip, width, length }
    }
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShapeExtra {
    #[serde(skip_serializing_if = "unset_id")]
    pub id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warp: Option<TextWarp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<ConnEnd>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<ConnEnd>,
    #[serde(skip_serializing_if = "disabled")]
    pub arrow_start: bool,
    #[serde(skip_serializing_if = "disabled")]
    pub arrow_end: bool,
    #[serde(skip_serializing_if = "ArrowStyle::is_default")]
    pub start_style: ArrowStyle,
    #[serde(skip_serializing_if = "ArrowStyle::is_default")]
    pub end_style: ArrowStyle,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corner: Option<u32>,
    #[serde(skip_serializing_if = "crate::line_dash::LineDash::is_solid")]
    pub dash: crate::line_dash::LineDash,
    #[serde(skip_serializing_if = "LineCompound::is_single")]
    pub compound: LineCompound,
    #[serde(skip_serializing_if = "LineCap::is_flat")]
    pub cap: LineCap,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline_fill: Option<crate::fill::Fill>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub odf_geometry: Option<std::sync::Arc<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hr: Option<HorizontalRule>,
    #[serde(skip_serializing_if = "disabled")]
    pub hr_no_shade: bool,
    /// Formatting for a drawing whose text area is still empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_text: Option<Box<crate::TextBody>>,
    #[serde(skip_serializing_if = "disabled")]
    pub lock_arrowheads: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miter_limit: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HorizontalRule {
    pub pct: f32,
    pub align: Align,
    pub standard: bool,
}

/// An attachment resolves a shape ID before interpreting its port ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnEnd {
    pub shape_id: u32,
    port: AttachmentSite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AttachmentSite(u32);

impl ConnEnd {
    pub const fn new(shape_id: u32, site: u32) -> Self {
        Self { shape_id, port: AttachmentSite(site) }
    }

    pub const fn site(self) -> u32 {
        self.port.0
    }
}

crate::native_record::native_adapter! {
    ConnEnd, SavedAttachment, "ConnEnd",
    wire { "id" => shape: u32, "site" => port: u32 },
    from record => Self::new(record.shape, record.port),
    project end { "id" => end.shape_id, "site" => end.site() }
}

/// Maximum saved corner or frame adjustment in units of 1/100000 of the short side.
pub const MAX_CORNER: u32 = 50_000;
pub const DEFAULT_CORNER: f32 = 16_667.0 / 100_000.0;
pub const DEFAULT_FRAME: f32 = 0.125;
pub const MAX_SITE: u32 = 64;

const MAX_FALLBACK_SPAN: f32 = 4_000.0;

impl LineCap {
    pub fn from_ooxml(value: &str) -> Self {
        Self::decode_cap(value).unwrap_or_default()
    }

    pub fn is_flat(&self) -> bool {
        matches!(self, Self::Flat)
    }
}

impl ArrowSize {
    pub fn from_ooxml(value: &str) -> Self {
        Self::decode_size(value).unwrap_or_default()
    }

    // VML has separate words for width and length. Both axes use the
    // same drawing scale. Keep the aliases and stroke units together.
    const MEASURES: [(Self, &str, &str, f32); 3] =
        [(Self::Small, "narrow", "short", 2.), (Self::Medium, "medium", "medium", 3.), (Self::Large, "wide", "long", 5.)];

    pub fn factor(self) -> f32 {
        let (size, _, _, factor) = Self::MEASURES[self as usize];
        debug_assert_eq!(size, self);
        factor
    }

    pub fn from_vml(value: &str) -> Self {
        Self::MEASURES.iter().find_map(|&(size, width, length, _)| (value == width || value == length).then_some(size)).unwrap_or_default()
    }
}

impl ArrowKind {
    pub fn from_ooxml(value: &str) -> Self {
        Self::decode_arrow(value).unwrap_or_default()
    }

    /// Preserve the difference between an unsupported marker and the
    /// default shape when importing a VML document losslessly.
    pub fn try_vml(value: &str) -> Option<Self> {
        let name = match value {
            "block" => "triangle",
            "classic" => "stealth",
            "open" => "arrow",
            "diamond" | "oval" => value,
            _ => return None,
        };
        Self::decode_arrow(name)
    }

    pub fn from_vml(value: &str) -> Self {
        Self::try_vml(value).unwrap_or_default()
    }
}

impl ArrowStyle {
    pub const fn new(kind: ArrowKind, width: ArrowSize, length: ArrowSize) -> Self {
        Self { tip: kind, dimensions: [length, width] }
    }

    pub const fn kind(self) -> ArrowKind {
        self.tip
    }

    pub const fn width(self) -> ArrowSize {
        self.dimensions[1]
    }

    pub const fn length(self) -> ArrowSize {
        self.dimensions[0]
    }

    pub fn attributes(self) -> [(&'static str, &'static str); 3] {
        let [length, width] = self.dimensions;
        [("type", self.tip.ooxml()), ("w", width.ooxml()), ("len", length.ooxml())]
    }

    /// Decode the three attributes as a unit. Unknown tokens must leave
    /// importers free to retain the source drawing without editing it.
    pub fn from_drawingml(shape: &str, width: Option<&str>, length: Option<&str>) -> Option<Self> {
        let dimension = |value: Option<&str>| ArrowSize::decode_size(value.unwrap_or("med"));
        Some(Self::new(ArrowKind::decode_arrow(shape)?, dimension(width)?, dimension(length)?))
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn dims(self, line_width: f32) -> (f32, f32) {
        let scale = arrow_unit(line_width);
        let [length, width] = self.dimensions.map(|size| size.factor() * scale);
        (length, width)
    }
}

/// Scale arrowheads using a visible minimum even for thin strokes.
pub fn arrow_unit(line_width: f32) -> f32 {
    if line_width.is_finite() { line_width.clamp(2.0, 200.0) } else { 2.0 }
}

fn unset_id(id: &u32) -> bool {
    *id == 0
}

fn disabled(enabled: &bool) -> bool {
    !enabled
}

impl ShapeExtra {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

impl HorizontalRule {
    pub fn width(&self, line: f32, own: f32) -> f32 {
        let available = line.max(0.0);
        let percentage = self.pct;
        if percentage > 0.0 && percentage.is_finite() {
            return (percentage.min(100.0) / 100.0) * available;
        }
        own.clamp(0.0, available)
    }

    pub fn left(&self, x: f32, line: f32, w: f32) -> f32 {
        if self.align == Align::Right {
            return x + line - w;
        }
        if self.align == Align::Center {
            return x + 0.5 * (line - w);
        }
        x
    }
}

fn short_side_fraction(corner: Option<u32>, w: f32, h: f32, default: f32) -> f32 {
    let ratio = corner.map(|value| value.min(MAX_CORNER) as f32 / 100_000.0).unwrap_or(default);
    ratio * finite(w).min(finite(h)).max(0.0)
}

pub fn frame_width(corner: Option<u32>, w: f32, h: f32) -> f32 {
    short_side_fraction(corner, w, h, DEFAULT_FRAME)
}

pub fn corner_radius(corner: Option<u32>, w: f32, h: f32) -> f32 {
    short_side_fraction(corner, w, h, DEFAULT_CORNER)
}

impl ShapeKind {
    pub fn is_connector(self) -> bool {
        use ShapeKind::{CurvedConnector, ElbowConnector, StraightConnector};
        matches!(self, CurvedConnector | ElbowConnector | StraightConnector)
    }

    pub fn is_open(self) -> bool {
        matches!(self, Self::Line) || self.is_connector()
    }
}

/// Whether an object is an open stroke that can carry start or end arrowheads.
pub fn supports_arrows(object: &InlineObject) -> bool {
    let InlineObject::Shape { kind, freeform, .. } = object else {
        return false;
    };
    if *kind == ShapeKind::Freeform {
        return freeform.as_ref().is_some_and(|f| {
            !f.is_ink()
                && (f.paths.iter().any(|path| !path.closed)
                    || f.curves.as_deref().is_some_and(|segs| !segs.is_empty() && !segs.iter().any(|seg| matches!(seg, PathSeg::Close))))
        });
    }
    kind.is_open()
}

type Point = (f32, f32);

struct Sites {
    points: [Point; 8],
    len: usize,
}

impl Sites {
    fn from_points<const N: usize>(points: [Point; N]) -> Self {
        let mut storage = [(0.0, 0.0); 8];
        storage[..N].copy_from_slice(&points);
        Self { points: storage, len: N }
    }

    fn as_slice(&self) -> &[Point] {
        &self.points[..self.len]
    }

    fn of(kind: ShapeKind, width: f32, height: f32) -> Self {
        let w = finite(width);
        let h = finite(height);
        let x = w * 0.5;
        let y = h * 0.5;
        let north = (x, 0.0);
        let west = (0.0, y);
        let south = (x, h);
        let east = (w, y);
        match kind {
            ShapeKind::Triangle => Self::from_points([north, (x * 0.5, y), (0.0, h), south, (w, h), (x + x * 0.5, y)]),
            ShapeKind::RightTriangle => Self::from_points([(0.0, 0.0), west, (0.0, h), south, (w, h), (x, y)]),
            ShapeKind::Ellipse => {
                let angle = std::f32::consts::FRAC_1_SQRT_2;
                let dx = x * angle;
                let dy = y * angle;
                Self::from_points([north, (x - dx, y - dy), west, (x - dx, y + dy), south, (x + dx, y + dy), east, (x + dx, y - dy)])
            }
            line if line.is_open() => Self::from_points([(0.0, 0.0), (w, h)]),
            _ => Self::from_points([north, west, south, east]),
        }
    }
}

/// Local connection points ordered by their preset site index.
pub fn sites(kind: ShapeKind, w: f32, h: f32) -> Vec<Point> {
    Sites::of(kind, w, h).as_slice().to_vec()
}

fn page_transform([x, y, w, h]: [f32; 4], spin: Spin) -> impl Fn(Point) -> Option<Point> {
    let (cx, cy) = (x + 0.5 * w, y + 0.5 * h);
    let [xx, xy, yx, yy, ..] = spin.matrix(0.0, 0.0);
    move |(dx, dy)| {
        // The same centered arithmetic as Spin::apply avoids a rounding
        // difference when a small shape has a large page coordinate.
        let (dx, dy) = ((x + dx) - cx, (y + dy) - cy);
        let point = (cx + xx * dx + yx * dy, cy + xy * dx + yy * dy);
        (point.0.is_finite() && point.1.is_finite()).then_some(point)
    }
}

/// A single connection point in page coordinates.
pub fn site_point(kind: ShapeKind, rect: [f32; 4], spin: Spin, site: u32) -> Option<Point> {
    let local = Sites::of(kind, rect[2], rect[3]);
    let point = *local.as_slice().get(site as usize)?;
    page_transform(rect, spin)(point)
}

pub fn nearest_site(kind: ShapeKind, rect: [f32; 4], spin: Spin, at: Point) -> Option<(u32, Point, f32)> {
    let local = Sites::of(kind, rect[2], rect[3]);
    let on_page = page_transform(rect, spin);
    local
        .as_slice()
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(index, candidate)| {
            let point = on_page(candidate)?;
            let dx = point.0 - at.0;
            let dy = point.1 - at.1;
            Some((index as u32, point, (dx * dx + dy * dy).sqrt()))
        })
        .min_by(|(_, _, a), (_, _, b)| a.total_cmp(b))
}

/// Connector frame in design coordinates. Each axis owns its direction
/// alongside its origin and extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    axes: [Axis; 2],
}

impl Frame {
    pub const fn rect(self) -> [f32; 4] {
        let [horizontal, vertical] = self.axes;
        [horizontal.origin, vertical.origin, horizontal.extent, vertical.extent]
    }

    pub const fn reflections(self) -> [bool; 2] {
        [self.axes[0].reversed, self.axes[1].reversed]
    }

    pub fn endpoints(self) -> (Point, Point) {
        let [[x1, x2], [y1, y2]] = self.axes.map(Axis::endpoints);
        ((x1, y1), (x2, y2))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Axis {
    origin: f32,
    extent: f32,
    reversed: bool,
}

impl Axis {
    fn new(start: f32, finish: f32) -> Self {
        let start = finite(start);
        let finish = finite(finish);
        Self { origin: start.min(finish), extent: (finish - start).abs(), reversed: finish < start }
    }

    fn endpoints(self) -> [f32; 2] {
        let finish = self.origin + self.extent;
        if self.reversed { [finish, self.origin] } else { [self.origin, finish] }
    }
}

/// Build the frame implied by the two routing points.
pub fn route(start: Point, end: Point) -> Frame {
    Frame { axes: [Axis::new(start.0, end.0), Axis::new(start.1, end.1)] }
}

pub fn ends(x: f32, y: f32, w: f32, h: f32, flip_h: bool, flip_v: bool) -> (Point, Point) {
    Frame { axes: [Axis { origin: x, extent: w, reversed: flip_h }, Axis { origin: y, extent: h, reversed: flip_v }] }.endpoints()
}

pub fn connector_segs(kind: ShapeKind, w: f32, h: f32) -> Option<Vec<PathSeg>> {
    use PathSeg::{Cubic, Line, Move};
    let right = finite(w);
    let bottom = finite(h);
    let mid = right * 0.5;
    let start = Move(0.0, 0.0);
    let segments = match kind {
        ShapeKind::StraightConnector => vec![start, Line(right, bottom)],
        ShapeKind::ElbowConnector => vec![start, Line(mid, 0.0), Line(mid, bottom), Line(right, bottom)],
        ShapeKind::CurvedConnector => vec![start, Cubic(mid, 0.0, mid, bottom, right, bottom)],
        _ => return None,
    };
    Some(segments)
}

pub fn end_direction(kind: ShapeKind, w: f32, h: f32, at_end: bool) -> Point {
    let reverse = |(x, y): Point| if at_end { (x, y) } else { (-x, -y) };
    if matches!(kind, ShapeKind::ElbowConnector | ShapeKind::CurvedConnector) {
        // Curves and elbows have horizontal terminal segments unless the
        // connector collapses into a vertical line.
        return reverse(if w.abs() > 0.01 || h.abs() < 0.01 { (1.0, 0.0) } else { (0.0, 1.0) });
    }
    let length = (w * w + h * h).sqrt();
    if length.is_finite() && length > 1e-6 { reverse((w / length, h / length)) } else { reverse((1.0, 0.0)) }
}

fn group_ratio(display: f32, design: f32) -> f32 {
    if finite(design) > 0.0 { finite(display) / design } else { 1.0 }
}

fn displayed_ends(rect: [f32; 4], spin: Spin, scale: Point) -> (Point, Point) {
    let (sx, sy) = scale;
    let [x, y, w, h] = rect;
    let x = finite(x) * sx;
    let y = finite(y) * sy;
    let w = (finite(w) * sx).clamp(0.0, crate::para::MAX_SHARE_LEN);
    let h = (finite(h) * sy).clamp(0.0, crate::para::MAX_SHARE_LEN);
    let scale_back = |px, py| {
        let (px, py) = spin.apply(x + 0.5 * w, y + 0.5 * h, px, py);
        (px / sx, py / sy)
    };
    (scale_back(x, y), scale_back(x + w, y + h))
}

/// Resolve attached connectors in the group's design coordinates. Preserve the visible position
/// of any unattached or unresolved end by converting it through the group's display scale.
pub fn reroute_group(group: &mut InlineObject) -> bool {
    let InlineObject::Group { children, w, h, ch_w, ch_h, .. } = group else {
        return false;
    };
    let mut target = HashMap::new();
    for child in &*children {
        if let InlineObject::Shape { kind, w, h, float, extra, .. } = &child.obj
            && extra.id != 0
        {
            target.entry(extra.id).or_insert_with(|| (*kind, [child.x, child.y, *w, *h], float.spin()));
        }
    }
    if target.is_empty() {
        return false;
    }

    let get_point = |end: ConnEnd| {
        let &(kind, rect, spin) = target.get(&end.shape_id)?;
        site_point(kind, rect, spin, end.site())
    };
    let scale = (group_ratio(*w, *ch_w), group_ratio(*h, *ch_h));
    let scalable = [scale.0, scale.1].into_iter().all(|factor| factor.is_finite() && factor > 0.0);
    let mut changed = false;
    for child in children {
        let InlineObject::Shape { kind, w, h, extra, float, .. } = &mut child.obj else {
            continue;
        };
        if !kind.is_connector() || (extra.start.is_none() && extra.end.is_none()) {
            continue;
        }
        let rect = [child.x, child.y, *w, *h];
        let start = extra.start.and_then(get_point);
        let end = extra.end.and_then(get_point);
        let uses_fallback = start.is_none() || end.is_none();
        let (start, end) = match (start, end) {
            (Some(start), Some(end)) => (start, end),
            (start, end) if scalable => {
                let fallback = displayed_ends(rect, float.spin(), scale);
                (start.unwrap_or(fallback.0), end.unwrap_or(fallback.1))
            }
            _ => continue,
        };
        if ![start.0, start.1, end.0, end.1].into_iter().all(f32::is_finite) {
            continue;
        }
        let frame = route(start, end);
        let next_rect = frame.rect();
        let [_, _, next_width, next_height] = next_rect;
        let [flip_h, flip_v] = frame.reflections();
        if !next_rect.into_iter().all(f32::is_finite) {
            continue;
        }
        if uses_fallback && (next_width * scale.0 > MAX_FALLBACK_SPAN || next_height * scale.1 > MAX_FALLBACK_SPAN) {
            continue;
        }
        let same_transform = float.rot == 0.0 && float.flip_h == flip_h && float.flip_v == flip_v;
        if same_transform && next_rect.into_iter().zip(rect).all(|(a, b)| (a - b).abs() < 0.01) {
            continue;
        }
        [child.x, child.y, *w, *h] = next_rect;
        (float.rot, float.flip_h, float.flip_v) = (0.0, flip_h, flip_v);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_reconstructs_each_corner_order() {
        for (a, b) in [((4.0, 8.0), (9.0, 2.0)), ((12.0, 8.0), (9.0, 11.0)), ((3.0, 4.0), (0.0, 0.0))] {
            let frame = route(a, b);
            let [x, y, w, h] = frame.rect();
            let [flip_h, flip_v] = frame.reflections();
            assert_eq!(ends(x, y, w, h, flip_h, flip_v), (a, b));
        }
    }

    #[test]
    fn ellipse_sites_use_preset_order() {
        let points = sites(ShapeKind::Ellipse, 20.0, 10.0);
        assert_eq!(points.len(), 8);
        assert_eq!([points[0], points[2], points[4], points[6]], [(10.0, 0.0), (0.0, 5.0), (10.0, 10.0), (20.0, 5.0)]);
        assert!(site_point(ShapeKind::Ellipse, [0.0, 0.0, 20.0, 10.0], Spin::default(), u32::MAX).is_none());
    }

    #[test]
    fn reuse_of_the_rotation_preserves_site_positions() {
        for rect @ [x, y, w, h] in [[0., 8., 20., 10.], [16_000_000., 7_000_000., 2., 6.], [f32::MAX, 0., f32::MAX, 2.]] {
            for spin in [Spin::default(), Spin::new(41., false, true), Spin::new(90., true, true), Spin::new(325., true, false)] {
                for (i, (dx, dy)) in sites(ShapeKind::Ellipse, w, h).into_iter().enumerate() {
                    let expected = spin.apply(x + w * 0.5, y + h * 0.5, x + dx, y + dy);
                    let expected = (expected.0.is_finite() && expected.1.is_finite()).then_some(expected);
                    assert_eq!(site_point(ShapeKind::Ellipse, rect, spin, i as u32), expected);
                }
            }
        }
    }

    #[test]
    fn implicit_and_explicit_line_caps_preserve_the_wire_format() {
        let empty: ShapeExtra = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.cap, LineCap::Flat);
        assert_eq!(serde_json::to_string(&empty).unwrap(), "{}");
        let square = ShapeExtra { cap: LineCap::Square, ..empty };
        assert_eq!(serde_json::to_string(&square).unwrap(), r#"{"cap":"square"}"#);
    }
}

#[cfg(test)]
mod marker_contract {
    use super::*;

    #[test]
    fn old_and_modern_drawings_share_marker_geometry_but_not_tokens() {
        let arrow = ArrowStyle::from_drawingml("stealth", Some("lg"), Some("sm")).unwrap();
        assert_eq!(arrow.kind(), ArrowKind::try_vml("classic").unwrap());
        assert_eq!(arrow.dimensions[1], ArrowSize::from_vml("wide"));
        assert_eq!(arrow.dimensions[0], ArrowSize::from_vml("short"));
        assert_eq!(arrow.dims(4.), (8., 20.));
        assert_eq!(ArrowSize::default().factor(), 3.);
        assert_eq!(ArrowKind::try_vml("stealth"), None);
        assert_eq!(ArrowStyle::from_drawingml("classic", None, None), None);
        assert_eq!(ArrowStyle::from_drawingml("oval", Some("wide"), None), None);
        assert_eq!(ArrowStyle::from_drawingml("triangle", None, None), Some(ArrowStyle::default()));
    }
}
