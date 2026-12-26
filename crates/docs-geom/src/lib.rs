//! Page geometry and conversions between points and the units stored by OOXML.
//! Coordinates increase to the right and down. One point is 1/72 of an inch.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use serde::{Deserialize, Serialize};

#[cfg(feature = "image")]
pub mod picture;
mod pixels;
mod region;

pub use pixels::{MAX_DECODED_BYTES, MAX_RASTER_PIXELS, decode_fits, decode_peak_fits, fit_pixels, rgba_bytes, rgba_fits};
pub use region::Region;

/// Points in one inch.
pub const PT_PER_IN: f32 = 72.0;
/// Twentieths of a point in one point.
pub const TWIPS_PER_PT: f32 = 20.0;
/// English Metric Units in one point.
pub const EMU_PER_PT: f32 = 12_700.0;
/// Points in one centimetre.
pub const PT_PER_CM: f32 = PT_PER_IN / 2.54;

const HALF_POINTS_PER_PT: f32 = 2.0;

#[expect(clippy::cast_precision_loss, reason = "Public point values use f32 precision.")]
fn integer_to_points(count: i64, units: f32) -> f32 {
    (count as f32) / units
}

#[expect(clippy::cast_possible_truncation, reason = "Converts a rounded value with Rust's saturating float-to-integer cast.")]
fn points_to_integer(points: f32, units: f32) -> i64 {
    let scaled = points * units;
    if scaled.is_finite() { scaled.round() as i64 } else { 0 }
}

/// Convert twips to points.
pub fn twips(v: i64) -> f32 {
    integer_to_points(v, TWIPS_PER_PT)
}

/// Convert points to the nearest twip.
pub fn to_twips(pt: f32) -> i64 {
    points_to_integer(pt, TWIPS_PER_PT)
}

/// Convert English Metric Units to points.
pub fn emu(v: i64) -> f32 {
    integer_to_points(v, EMU_PER_PT)
}

/// Convert points to the nearest English Metric Unit.
pub fn to_emu(pt: f32) -> i64 {
    points_to_integer(pt, EMU_PER_PT)
}

/// Convert OOXML half-points to points.
pub fn half_points(v: i64) -> f32 {
    integer_to_points(v, HALF_POINTS_PER_PT)
}

/// Convert points to the nearest OOXML half-point.
pub fn to_half_points(pt: f32) -> i64 {
    points_to_integer(pt, HALF_POINTS_PER_PT)
}

/// Apply the caller's default to missing geometry, preserving negative zero.
pub const fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

pub const fn finite(v: f32) -> f32 {
    finite_or(v, 0.)
}

/// Hairlines have a minimum paint width. Connectors distinguish a
/// missing or nonpositive pen from an explicitly requested hairline.
pub const fn stroke_width(pt: f32) -> f32 {
    finite_or(pt, 0.75).clamp(0.25, 200.)
}

pub const fn connector_width(pt: f32) -> f32 {
    if pt > 0. { stroke_width(pt) } else { 0.75 }
}

#[test]
fn paint_and_connector_widths_keep_distinct_hairline_rules() {
    for pt in [0., -0., -10.] {
        assert_eq!(stroke_width(pt), 0.25);
        assert_eq!(connector_width(pt), 0.75);
    }
    for pt in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        assert_eq!(stroke_width(pt), 0.75);
        assert_eq!(connector_width(pt), 0.75);
    }
    assert_eq!(connector_width(f32::MAX), 200.);
    assert_eq!(stroke_width(0.01), 0.25);
    assert_eq!(finite(-0.).to_bits(), (-0_f32).to_bits());
}

// A ruler entry binds its display suffix to its accepted input spellings.
// Pixel input is supported independently of the five persisted ruler modes.
macro_rules! ruler {
    ($($(#[$attr:meta])* $kind:ident : $scale:expr, $label:literal, $($alias:literal)|+;)+) => {
        /// Units accepted by the page settings and ruler controls.
        #[derive(Default, Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Unit { $($(#[$attr])* $kind),+ }

        impl Unit {
            const fn representation(self) -> (f32, &'static str) {
                match self { $(Self::$kind => ($scale, $label)),+ }
            }

            fn from_suffix(name: &[u8]) -> Option<Self> {
                match name {
                    $($($alias)|+ => Some(Self::$kind),)+
                    _ => None,
                }
            }
        }
    };
}

ruler! {
    #[default] Inches: PT_PER_IN, "\"", b"\"" | b"in" | b"inch" | b"inches";
    Centimeters: PT_PER_CM, " cm", b"cm";
    Millimeters: PT_PER_CM / 10., " mm", b"mm";
    Points: 1., " pt", b"pt" | b"point" | b"points";
    Picas: 12., " pi", b"pi" | b"pc" | b"pica" | b"picas" | b"li" | b"line" | b"lines";
}

impl Unit {
    /// The label appended to a displayed number.
    pub fn suffix(self) -> &'static str {
        self.representation().1
    }

    /// The number of points in one unit.
    pub fn pt_per_unit(self) -> f32 {
        self.representation().0
    }

    /// Format a measurement with a decimal point and unit label.
    pub fn format(self, pt: f32) -> String {
        self.format_with(pt, '.')
    }

    /// Format a measurement using the selected decimal separator.
    pub fn format_with(self, pt: f32, decimal: char) -> String {
        let mut text = String::with_capacity(16);
        self.append_measure(&mut text, pt, decimal);
        text
    }

    pub(crate) fn append_measure(self, output: &mut String, pt: f32, decimal: char) {
        self.append_number(output, pt, decimal);
        output.push_str(self.suffix());
    }

    pub fn number(self, pt: f32, decimal: char) -> String {
        let mut text = String::with_capacity(16);
        self.append_number(&mut text, pt, decimal);
        text
    }

    fn append_number(self, output: &mut String, pt: f32, decimal: char) {
        use std::fmt::Write;
        let start = output.len();
        let _ = write!(output, "{:.2}", finite(pt) / self.pt_per_unit());
        // The precision above always supplies the decimal and two digits.
        let point = output.len() - 3;
        if output.ends_with("00") {
            output.truncate(point);
            if output.get(start..) == Some("-0") {
                output.truncate(start);
                output.push('0');
            }
            return;
        }
        if output.ends_with('0') {
            output.pop();
        }
        if decimal != '.' {
            output.replace_range(point..point + 1, decimal.encode_utf8(&mut [0; 4]));
        }
    }
}

fn numeric_char(c: char) -> Option<u8> {
    let value = match c {
        '0'..='9' | '.' | '+' | '-' => return u8::try_from(u32::from(c)).ok(),
        '٠'..='٩' => u32::from(c) - u32::from('٠'),
        '۰'..='۹' => u32::from(c) - u32::from('۰'),
        '０'..='９' => u32::from(c) - u32::from('０'),
        ',' | '٫' | '．' | '，' => return Some(b'.'),
        '−' => return Some(b'-'),
        _ => return None,
    };
    u8::try_from(value).ok().map(|digit| digit + b'0')
}

fn measurement_scale(suffix: &str, fallback: Unit) -> Option<f32> {
    let mut normalized = [0u8; 6];
    let normalized = normalized.get_mut(..suffix.len())?;
    normalized.copy_from_slice(suffix.as_bytes());
    normalized.make_ascii_lowercase();
    match &*normalized {
        b"" => Some(fallback.pt_per_unit()),
        b"px" => Some(PT_PER_IN / 96.),
        name => Unit::from_suffix(name).map(Unit::pt_per_unit),
    }
}

fn numeric_value(source: &str) -> Option<f32> {
    if source.bytes().all(|c| matches!(c, b'0'..=b'9' | b'.' | b'+' | b'-')) {
        return source.parse().ok();
    }
    // Most localized inputs fit on the stack. Use the full precision parser
    // even for long numbers or values close to the rounding threshold.
    let mut local = [0u8; 64];
    if let Some(slot) = local.get_mut(..source.len()) {
        let mut len = 0;
        for (target, ch) in slot.iter_mut().zip(source.chars()) {
            *target = numeric_char(ch)?;
            len += 1;
        }
        return std::str::from_utf8(&slot[..len]).ok()?.parse().ok();
    }
    let bytes = source.chars().map(numeric_char).collect::<Option<Vec<_>>>()?;
    std::str::from_utf8(&bytes).ok()?.parse().ok()
}

/// Parse a point measurement. A missing label uses `default`. Commas and periods
/// are decimal separators. Arabic-Indic, Extended Arabic-Indic, and full-width
/// decimal entries are accepted. Grouped digits and scientific notation are unsupported.
pub fn parse_measure(s: &str, default: Unit) -> Option<f32> {
    let input = s.trim();
    let first_suffix = input.find(|c| numeric_char(c).is_none()).unwrap_or(input.len());
    let (coefficient, suffix) = input.split_at(first_suffix);
    let scale = measurement_scale(suffix.trim(), default)?;
    let result = numeric_value(coefficient)? * scale;
    result.is_finite().then_some(result)
}

/// Page input and printer output use different coordinate spaces. Mixing
/// them can apply sheet margins twice during imposition.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageSpace;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SheetSpace;

/// A position with its unit space erased on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Point<Coordinate = f32, Space = PageSpace> {
    /// Horizontal page coordinate.
    pub x: Coordinate,
    /// Vertical page coordinate.
    pub y: Coordinate,
    #[serde(skip)]
    space: std::marker::PhantomData<Space>,
}

impl Point {
    /// Construct a point with the supplied coordinates.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y, space: std::marker::PhantomData }
    }
}

impl<T, S> Point<T, S> {
    /// Convert both axes without mixing coordinate systems.
    pub fn map<U>(self, mut convert: impl FnMut(T) -> U) -> Point<U, S> {
        Point { x: convert(self.x), y: convert(self.y), space: self.space }
    }
}

/// An axis-aligned page rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    /// Left edge.
    #[serde(deserialize_with = "read_position")]
    pub x: f32,
    /// Top edge.
    #[serde(deserialize_with = "read_position")]
    pub y: f32,
    /// Width in points.
    #[serde(deserialize_with = "read_extent")]
    pub w: f32,
    /// Height in points.
    #[serde(deserialize_with = "read_extent")]
    pub h: f32,
}

fn read_position<'de, D: serde::Deserializer<'de>>(input: D) -> Result<f32, D::Error> {
    f32::deserialize(input).map(finite)
}

fn extent(value: f32) -> f32 {
    finite(value).max(0.0)
}

fn read_extent<'de, D: serde::Deserializer<'de>>(input: D) -> Result<f32, D::Error> {
    f32::deserialize(input).map(extent)
}

/// One axis of a rectangle, expressed as edge positions.
#[derive(Clone, Copy)]
struct Span(f32, f32);

impl Span {
    fn covers(self, value: f32) -> bool {
        value >= self.0 && value <= self.1
    }

    fn crosses(self, other: Self) -> bool {
        self.0 < other.1 && other.0 < self.1
    }

    fn envelope(self, other: Self) -> Self {
        Self(self.0.min(other.0), self.1.max(other.1))
    }

    fn trim(self, near: f32, far: f32) -> Self {
        let first = self.0 + finite(near);
        let last = self.1 - finite(far);
        if last < first {
            let middle = first.midpoint(last);
            Self(middle, middle)
        } else {
            Self(first, last)
        }
    }
}

impl Rect {
    /// Construct a rectangle, sanitizing nonfinite coordinates and sizes and
    /// clamping negative sizes to zero. Deserialization applies the same rule.
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        let [x, y] = [x, y].map(finite);
        let [w, h] = [w, h].map(extent);
        Self { x, y, w, h }
    }

    /// Horizontal coordinate of the far edge.
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// Vertical coordinate of the far edge.
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn axes(&self) -> [Span; 2] {
        [Span(self.x, self.right()), Span(self.y, self.bottom())]
    }

    fn from_axes([Span(left, right), Span(top, bottom)]: [Span; 2]) -> Self {
        Self::new(left, top, right - left, bottom - top)
    }

    /// Check membership in this rectangle, including its edges.
    pub fn contains(&self, p: Point) -> bool {
        let [horizontal, vertical] = self.axes();
        horizontal.covers(p.x) && vertical.covers(p.y)
    }

    /// Check for overlap using strict comparisons between opposing edges.
    pub fn intersects(&self, o: &Rect) -> bool {
        let [x, y] = self.axes();
        let [u, v] = o.axes();
        x.crosses(u) && y.crosses(v)
    }

    /// Return the common bounding rectangle. Zero-sized rectangles still
    /// contribute their positions.
    pub fn union(&self, o: &Rect) -> Rect {
        let [x, y] = self.axes();
        let [u, v] = o.axes();
        Self::from_axes([x.envelope(u), y.envelope(v)])
    }

    /// Move the four edges inward. Crossing edges collapse at their midpoint.
    pub fn inset(&self, l: f32, t: f32, r: f32, b: f32) -> Rect {
        let [x, y] = self.axes();
        Self::from_axes([x.trim(l, r), y.trim(t, b)])
    }

    /// Move every edge outward by the same distance.
    pub fn expand(&self, d: f32) -> Rect {
        let delta = -finite(d);
        Self::from_axes(self.axes().map(|axis| axis.trim(delta, delta)))
    }
}

/// Wrap an angle into a single clockwise turn.
pub fn normalize_degrees(deg: f32) -> f32 {
    let wrapped = finite(deg).rem_euclid(360.0);
    if wrapped < 360.0 { wrapped } else { 0.0 }
}

/// A DrawingML (ECMA-376 §20.1.7.6) transform. Reflections precede the clockwise
/// rotation about the drawing's center.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Spin<Rotation = f32> {
    /// Clockwise angle in degrees.
    pub deg: Rotation,
    reflections: u8,
}

impl<A> Spin<A> {
    pub const fn flip_h(&self) -> bool {
        self.reflections & 1 != 0
    }
    pub const fn flip_v(&self) -> bool {
        self.reflections & 2 != 0
    }

    /// Convert the angular representation while retaining the reflection order.
    pub fn map_angle<B>(self, convert: impl FnOnce(A) -> B) -> Spin<B> {
        Spin { deg: convert(self.deg), reflections: self.reflections }
    }
}

impl Spin {
    /// Construct a transform with a normalized angle.
    pub fn new(deg: f32, flip_h: bool, flip_v: bool) -> Spin {
        Self { deg: normalize_degrees(deg), reflections: u8::from(flip_h) | (u8::from(flip_v) << 1) }
    }

    /// Check for zero rotation and no reflections.
    pub fn is_identity(&self) -> bool {
        self.reflections == 0 && normalize_degrees(self.deg) == 0.0
    }

    /// Prepare an orthogonal basis once for a batch of points.
    pub fn prepared(&self) -> PreparedSpin {
        let rotation = self.map_angle(|degrees| normalize_degrees(degrees).to_radians().sin_cos());
        let (sine, cosine) = rotation.deg;
        let horizontal = if rotation.flip_h() { -1. } else { 1. };
        let vertical = if rotation.flip_v() { -1. } else { 1. };
        PreparedSpin([Point::new(horizontal * cosine, horizontal * sine), Point::new(-vertical * sine, vertical * cosine)])
    }

    /// Affine coefficients in column-major order followed by the translation.
    pub fn matrix(&self, cx: f32, cy: f32) -> [f32; 6] {
        let cx = finite(cx);
        let cy = finite(cy);
        let [u, v] = self.prepared().0;
        [u.x, u.y, v.x, v.y, cx - (u.x * cx + v.x * cy), cy - (u.y * cx + v.y * cy)]
    }

    /// Apply the transform about the supplied center.
    pub fn apply(&self, cx: f32, cy: f32, x: f32, y: f32) -> (f32, f32) {
        let p = self.prepared().forward(Point::new(cx, cy), Point::new(x, y));
        (p.x, p.y)
    }

    /// Invert the transform about the supplied center.
    pub fn unapply(&self, cx: f32, cy: f32, x: f32, y: f32) -> (f32, f32) {
        let p = self.prepared().inverse(Point::new(cx, cy), Point::new(x, y));
        (p.x, p.y)
    }

    /// Axis-aligned bounds after transforming a rectangle about its center.
    pub fn bounds(&self, r: Rect) -> Rect {
        let (w, h) = self.extent(r.w, r.h);
        let centered = |at: f32, old: f32, new: f32| {
            let offset = (old - new) * 0.5;
            // Opposite large signed values can overflow in the subtraction.
            if offset.is_finite() { at + offset } else { at + (old * 0.5 - new * 0.5) }
        };
        Rect::new(centered(r.x, r.w, w), centered(r.y, r.h, h), w, h)
    }

    /// Size of the axis-aligned bounds after transforming a rectangle.
    pub fn extent(&self, w: f32, h: f32) -> (f32, f32) {
        let [u, v] = self.prepared().0;
        let w = finite(w).abs();
        let h = finite(h).abs();
        (u.x.abs() * w + v.x.abs() * h, u.y.abs() * w + v.y.abs() * h)
    }

    /// Apply this transform first and then the enclosing transform.
    pub fn within(self, outer: Spin) -> Spin {
        let reverse = outer.flip_h() ^ outer.flip_v();
        let angle = if reverse { -self.deg } else { self.deg };
        Self { deg: normalize_degrees(outer.deg + angle), reflections: outer.reflections ^ self.reflections }
    }
}

/// A transform with precomputed reflection and rotation coefficients.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreparedSpin([Point; 2]);

impl PreparedSpin {
    pub fn forward(&self, origin: Point, position: Point) -> Point {
        let [a, b] = self.0;
        let x = position.x - origin.x;
        let y = position.y - origin.y;
        Point::new(origin.x + a.x * x + b.x * y, origin.y + a.y * x + b.y * y)
    }
    pub fn inverse(&self, origin: Point, position: Point) -> Point {
        let [a, b] = self.0;
        let x = position.x - origin.x;
        let y = position.y - origin.y;
        Point::new(origin.x + a.x * x + a.y * y, origin.y + b.x * x + b.y * y)
    }
}

const fn inch_paper(name: &'static str, width: f32, height: f32) -> (&'static str, f32, f32) {
    (name, width * PT_PER_IN, height * PT_PER_IN)
}

const fn metric_paper(name: &'static str, width: u32, height: u32, places: u32) -> (&'static str, f32, f32) {
    (name, metric_edge(width, places), metric_edge(height, places))
}

#[expect(clippy::cast_precision_loss, reason = "Standard paper measurements and their decimal scales are exactly representable before division.")]
const fn metric_edge(millimeters: u32, places: u32) -> f32 {
    // Use the exact 25.4 mm per inch conversion, with integer rounding before
    // converting the selected precision to the catalog's f32 points.
    let scale = 10u32.pow(places);
    let scaled = (millimeters * 720 * scale + 127) / 254;
    scaled as f32 / scale as f32
}

/// Common paper sizes available without a printer. ISO A-series
/// dimensions use hundredths of a point, JIS B-series and DL use tenths, and
/// North American sizes convert directly from inches.
pub const PAPER_SIZES: &[(&str, f32, f32)] = &[
    inch_paper("Letter", 8.5, 11.0),
    inch_paper("Legal", 8.5, 14.0),
    inch_paper("Executive", 7.25, 10.5),
    metric_paper("A3", 297, 420, 2),
    metric_paper("A4", 210, 297, 2),
    metric_paper("A5", 148, 210, 2),
    metric_paper("B4 (JIS)", 257, 364, 1),
    metric_paper("B5 (JIS)", 182, 257, 1),
    inch_paper("Tabloid", 11.0, 17.0),
    inch_paper("Statement", 5.5, 8.5),
    inch_paper("Envelope #10", 4.125, 9.5),
    metric_paper("Envelope DL", 110, 220, 1),
    inch_paper("Long Bond", 8.5, 13.0),
];

/// Identify standard paper by its dimensions, in either orientation.
pub fn paper_name(w: f32, h: f32) -> Option<&'static str> {
    let edges = if w > h { [h, w] } else { [w, h] };
    for &(name, width, height) in PAPER_SIZES {
        if [width, height].into_iter().zip(edges).all(|(standard, actual)| (actual - standard).abs() < 0.5) {
            return Some(name);
        }
    }
    None
}

/// Look up standard portrait paper, ignoring case and surrounding whitespace.
pub fn paper_by_name(name: &str) -> Option<(&'static str, f32, f32)> {
    let label = name.trim();
    let length = label.len();
    PAPER_SIZES.iter().copied().filter(|paper| paper.0.len() == length).find(|paper| paper.0.eq_ignore_ascii_case(label))
}

/// Page placement when printing with Scale to Paper Size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaperFit<Scalar = f32> {
    pub sheet: [Scalar; 2],
    pub k: Scalar,
    pub origin: Point<Scalar, SheetSpace>,
}

impl<T> PaperFit<T> {
    fn centered(sheet: [T; 2], k: T, x: T, y: T) -> Self {
        Self { sheet, k, origin: Point { x, y, space: std::marker::PhantomData } }
    }
}

impl<T> PaperFit<T>
where
    T: Copy + std::ops::Mul<Output = T> + std::ops::Add<Output = T>,
{
    /// Convert a logical position to a point on the physical sheet.
    pub fn place(&self, point: Point<T>) -> Point<T, SheetSpace> {
        Point { x: point.x * self.k + self.origin.x, y: point.y * self.k + self.origin.y, space: self.origin.space }
    }
}

/// Orient the sheet and choose the largest centered uniform placement.
/// Calculate dimensions in double precision so a large ratio cannot
/// overflow or lose significant digits before the limiting edge is chosen.
pub fn fit_to_paper(page_w: f32, page_h: f32, paper_w: f32, paper_h: f32) -> PaperFit {
    let original = PaperFit::centered([finite(page_w), finite(page_h)], 1., 0., 0.);
    let page = Point::new(page_w, page_h).map(f64::from);
    let paper = Point::new(paper_w, paper_h).map(f64::from);
    let Some(result) = fit_to_paper_precise(page, paper) else { return original };
    let k = result.k as f32;
    if !k.is_finite() || k <= 0.0 {
        return original;
    }
    PaperFit { sheet: result.sheet.map(|value| value as f32), k, origin: result.origin.map(|value| value as f32) }
}

/// A high-precision placement for physical page coordinates.
pub fn fit_to_paper_precise(page: Point<f64>, mut paper: Point<f64>) -> Option<PaperFit<f64>> {
    if ![page.x, page.y, paper.x, paper.y].iter().all(|edge| edge.is_finite() && *edge >= 1.) {
        return None;
    }
    if (page.x > page.y) != (paper.x > paper.y) {
        std::mem::swap(&mut paper.x, &mut paper.y);
    }
    let k = (paper.x / page.x).min(paper.y / page.y);
    let inset = |space: f64, original: f64| (space - original * k).max(0.) * 0.5;
    Some(PaperFit::centered([paper.x, paper.y], k, inset(paper.x, page.x), inset(paper.y, page.y)))
}

#[test]
fn prepared_points_and_sheet_centres_round_trip() {
    let anchor = Point::new(15., 27.);
    let prepared = Spin::new(47., true, false).prepared();
    for point in [Point::new(0., 0.), Point::new(120., 65.), anchor] {
        let back = prepared.inverse(anchor, prepared.forward(anchor, point));
        assert!((point.x - back.x).abs() < 0.0001 && (point.y - back.y).abs() < 0.0001);
    }
    let projected = fit_to_paper(240., 360., 400., 400.).place(Point::new(120., 180.));
    assert!((projected.x - 200.).abs() < 0.0001 && (projected.y - 200.).abs() < 0.0001);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() <= 0.001, "{actual} is not close to {expected}");
    }

    #[test]
    fn ooxml_units_round_half_away_from_zero() {
        let check_units = |into: fn(i64) -> f32, from: fn(f32) -> i64, per_inch| {
            assert_eq!(into(per_inch).to_bits(), 72f32.to_bits());
            assert_eq!(from(144.0), per_inch * 2);
            assert_eq!(from(into(-3) / 2.0), -2);
            for unsupported in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert_eq!(from(unsupported), 0);
            }
        };
        check_units(twips, to_twips, 1440);
        check_units(emu, to_emu, 914_400);
        check_units(half_points, to_half_points, 144);
        assert_eq!(to_twips(f32::MAX), 0);
        assert_eq!(to_emu(1e20), i64::MAX);
        assert_eq!(half_points(21), 10.5);
    }

    #[test]
    fn local_and_ascii_input_have_the_same_point_values() {
        for (input, bare_unit, points) in [
            ("2.5\"", Unit::Centimeters, 180.0),
            ("  0.5 INCHES ", Unit::Points, 36.0),
            ("4", Unit::Inches, 288.0),
            ("20 pt", Unit::Inches, 20.0),
            ("1,5 lines", Unit::Millimeters, 18.0),
            ("12 px", Unit::Points, 9.0),
            ("5.08 cm", Unit::Inches, 144.0),
            ("5,08 CM", Unit::Points, 144.0),
            ("٥٫٠٨cm", Unit::Points, 144.0),
            ("۵.۰۸cm", Unit::Points, 144.0),
            ("５．０８cm", Unit::Points, 144.0),
            ("５，０８cm", Unit::Points, 144.0),
            ("٢٥．４ mm", Unit::Points, 72.0),
            (" +4.5 PI ", Unit::Inches, 54.0),
            ("−2 in", Unit::Points, -144.0),
            ("1,000 points", Unit::Inches, 1.0),
            ("4,5", Unit::Picas, 54.0),
            ("۷", Unit::Points, 7.0),
        ] {
            approx(parse_measure(input, bare_unit).unwrap(), points);
        }

        let synonyms = [
            (12.0, ["pi", "pc", "pica", "picas", "li", "line", "lines"].as_slice()),
            (72.0, ["\"", "in", "inch", "inches"].as_slice()),
            (1.0, ["pt", "point", "points"].as_slice()),
        ];
        for (points, suffixes) in synonyms {
            for unit in suffixes {
                assert_eq!(parse_measure(&format!("1{unit}"), Unit::Points), Some(points));
            }
        }
    }

    #[test]
    fn malformed_measurements_and_scaling_overflow_are_rejected() {
        for invalid in ["", "garbage", "6 league", "1.2,3", "1e2 in", "-3.4e38", "inf", "NaN", ". in", "--2 mm", "in"] {
            assert_eq!(parse_measure(invalid, Unit::Inches), None, "{invalid}");
        }
        let finite_large = format!("1{}", "0".repeat(38));
        for suffix in ["\"", "IN", "", "cm", "pc", "lines"] {
            assert_eq!(parse_measure(&format!("−{finite_large}{suffix}"), Unit::Inches), None);
        }
        assert!(parse_measure(&format!("2{} mm", "0".repeat(38)), Unit::Inches).is_none());
        assert!(parse_measure(&format!("{finite_large} pt"), Unit::Inches).unwrap().is_finite());
        assert!(parse_measure(&format!("{} in", "7".repeat(28)), Unit::Points).unwrap().is_finite());
        assert_eq!(parse_measure(&format!("{}٣ pt", "０".repeat(70)), Unit::Points), Some(3.0));
    }

    #[test]
    fn localized_output_elides_zeroes_and_keeps_the_unit_label() {
        for (unit, points, decimal, result) in [
            (Unit::Inches, 144.0, ',', "2\""),
            (Unit::Inches, 126.0, '.', "1.75\""),
            (Unit::Inches, 126.0, '٫', "1٫75\""),
            (Unit::Points, 604.0, ',', "604 pt"),
            (Unit::Centimeters, 144.0, '.', "5.08 cm"),
            (Unit::Centimeters, 144.0, ',', "5,08 cm"),
            (Unit::Inches, 36.0, ',', "0,5\""),
            (Unit::Points, -0.002, '.', "0 pt"),
            (Unit::Inches, f32::NAN, ',', "0\""),
        ] {
            assert_eq!(unit.format_with(points, decimal), result);
        }
        assert_eq!(Unit::Picas.format(72.0), "6 pi");
        assert_eq!(Unit::Inches.number(108.0, '·'), "1·5");
        assert_eq!((Unit::Millimeters.suffix(), Unit::Millimeters.pt_per_unit()), (" mm", PT_PER_CM / 10.0));
    }

    #[test]
    fn rectangles_cover_their_edges_and_compose_geometrically() {
        let upper_left = Rect::new(-9.0, -7.0, 12.0, 9.0);
        let overlapping = Rect::new(2.0, 1.0, 4.0, 7.0);
        let adjacent = Rect::new(3.0, -4.0, 6.0, 3.0);
        assert!(upper_left.intersects(&overlapping));
        assert!(!upper_left.intersects(&adjacent));
        let shared = Point::new(3.0, -2.0);
        assert!(upper_left.contains(shared) && adjacent.contains(shared));
        assert!(!upper_left.contains(Point::new(3.1, -2.0)));
        let covers_both = upper_left.union(&overlapping);
        assert_eq!(covers_both, Rect::new(-9.0, -7.0, 15.0, 15.0));
        assert_eq!(covers_both, overlapping.union(&upper_left));
        assert_eq!(Rect::new(5.0, 5.0, 1.0, 1.0).union(&Rect::default()), Rect::new(0.0, 0.0, 6.0, 6.0));
        assert_eq!(upper_left.inset(1.0, 2.0, 3.0, 4.0), Rect::new(-8.0, -5.0, 8.0, 3.0));
    }

    #[test]
    fn crossed_edges_collapse_independently() {
        let original = Rect::new(20.0, 50.0, 22.0, 8.0);
        assert_eq!(original.inset(0.0, 11.0, 0.0, 3.0), Rect::new(20.0, 58.0, 22.0, 0.0));
        assert_eq!(original.expand(-25.0), Rect::new(31.0, 54.0, 0.0, 0.0));
        assert_eq!(original.inset(20.0, 10.0, 20.0, 10.0), Rect::new(31.0, 54.0, 0.0, 0.0));
        assert_eq!(original.expand(2.0), Rect::new(18.0, 48.0, 26.0, 12.0));
        assert_eq!(original.inset(f32::NAN, 0.0, 0.0, f32::INFINITY), original);
    }

    #[test]
    fn constructor_and_deserializer_use_the_same_rectangle_sanitization() {
        use serde::de::value::{Error, MapDeserializer};
        let fields = [("w", -17.0), ("x", f32::NEG_INFINITY), ("h", f32::NAN), ("y", -6.0)];
        let decoded = Rect::deserialize(MapDeserializer::<_, Error>::new(fields.into_iter())).unwrap();
        let direct = Rect::new(f32::NEG_INFINITY, -6.0, -17.0, f32::NAN);
        assert_eq!(direct, decoded);
        assert_eq!((decoded.x, decoded.y, decoded.w, decoded.h), (0.0, -6.0, 0.0, 0.0));
        let valid = [("x", 9.0), ("y", -3.0), ("w", 13.0), ("h", 67.0)];
        assert_eq!(Rect::deserialize(MapDeserializer::<_, Error>::new(valid.into_iter())).unwrap(), Rect::new(9.0, -3.0, 13.0, 67.0));
    }

    #[test]
    fn drawing_transform_matrix_matches_apply_and_inverts_about_the_center() {
        let center = (12.0, -11.0);
        let input = (5.0, 41.0);
        for angle in [0.0, 41.0, 90.0, 217.0, -8.0] {
            for (horizontal, vertical) in [(false, false), (true, false), (false, true), (true, true)] {
                let spin = Spin::new(angle, horizontal, vertical);
                let forward = spin.apply(center.0, center.1, input.0, input.1);
                let [a, b, c, d, e, f] = spin.matrix(center.0, center.1);
                approx(forward.0, a * input.0 + c * input.1 + e);
                approx(forward.1, b * input.0 + d * input.1 + f);
                let inverse = spin.unapply(center.0, center.1, forward.0, forward.1);
                approx(inverse.0, input.0);
                approx(inverse.1, input.1);
                assert_eq!(spin.apply(center.0, center.1, center.0, center.1), center);
                let parent = Spin::new(267.0, !horizontal, !vertical);
                let inside = spin.apply(0.0, 0.0, input.0, input.1);
                let both = parent.apply(0.0, 0.0, inside.0, inside.1);
                let composed = spin.within(parent).apply(0.0, 0.0, input.0, input.1);
                approx(composed.0, both.0);
                approx(composed.1, both.1);
            }
        }
    }

    #[test]
    fn clockwise_turns_wrap_and_report_new_axis_aligned_bounds() {
        for (source, wrapped) in [(-1080.0, 0.0), (-45.0, 315.0), (728.0, 8.0), (f32::NAN, 0.0), (f32::INFINITY, 0.0), (-1e-9, 0.0)] {
            assert_eq!(normalize_degrees(source), wrapped);
        }
        assert!(Spin::default().is_identity() && Spin::new(-360.0, false, false).is_identity());
        assert!(!Spin::new(0.0, false, true).is_identity());
        let turn = Spin::new(90.0, false, false);
        let result = turn.apply(10.0, 4.0, 13.0, 4.0);
        approx(result.0, 10.0);
        approx(result.1, 7.0);
        let bounds = turn.bounds(Rect::new(4.0, 2.0, 12.0, 6.0));
        for (actual, expected) in [(bounds.x, 7.0), (bounds.y, -1.0), (bounds.w, 6.0), (bounds.h, 12.0)] {
            approx(actual, expected);
        }
    }

    #[test]
    fn paper_catalog_preserves_orientation_and_case_independent_lookup() {
        for &(name, w, h) in PAPER_SIZES {
            assert_eq!(paper_name(h, w), Some(name));
            assert_eq!(paper_name(w, h), Some(name));
            assert_eq!(paper_by_name(&format!(" {} ", name.to_ascii_lowercase())), Some((name, w, h)));
        }
        for (label, dims) in [
            ("A3", (841.89f32, 1190.55f32)),
            ("A4", (595.28, 841.89)),
            ("A5", (419.53, 595.28)),
            ("B4 (JIS)", (728.5, 1031.8)),
            ("B5 (JIS)", (515.9, 728.5)),
            ("Envelope DL", (311.8, 623.6)),
            ("Envelope #10", (297.0, 684.0)),
            ("Long Bond", (612.0, 936.0)),
            ("Legal", (612.0, 1008.0)),
        ] {
            let (_, w, h) = paper_by_name(label).unwrap();
            assert_eq!((w.to_bits(), h.to_bits()), (dims.0.to_bits(), dims.1.to_bits()), "{label}");
        }
        assert_eq!(paper_name(612.49, 792.0), Some("Letter"));
        assert_eq!(paper_name(612.5, 792.0), None);
        assert_eq!(paper_name(f32::NAN, 792.0), None);
        assert_eq!(paper_name(200.0, 200.0), None);
        assert_eq!(paper_by_name("unknown"), None);
    }

    #[test]
    fn paper_fit_scales_centers_and_orients_each_axis() {
        for (page, paper, target) in [
            ([300.0, 500.0], [400.0, 800.0], [400.0, 800.0]),
            ([300.0, 500.0], [400.0, 600.0], [400.0, 600.0]),
            ([500.0, 300.0], [200.0, 400.0], [400.0, 200.0]),
            ([300.0, 500.0], [800.0, 400.0], [400.0, 800.0]),
            ([800.0, 400.0], [800.0, 400.0], [800.0, 400.0]),
        ] {
            let fit = fit_to_paper(page[0], page[1], paper[0], paper[1]);
            assert_eq!(fit.sheet, target);
            approx(page[0] * fit.k + 2.0 * fit.origin.x, target[0]);
            approx(page[1] * fit.k + 2.0 * fit.origin.y, target[1]);
            assert!(fit.origin.x.abs() < 0.001 || fit.origin.y.abs() < 0.001);
        }
        for (page, paper) in [
            ([f32::NAN, 300.0], [240.0, 450.0]),
            ([300.0, 0.0], [240.0, 450.0]),
            ([300.0, 500.0], [f32::INFINITY, 450.0]),
            ([300.0, 500.0], [240.0, -5.0]),
        ] {
            let output = fit_to_paper(page[0], page[1], paper[0], paper[1]);
            assert_eq!((output.k, output.origin.x, output.origin.y), (1.0, 0.0, 0.0));
            assert_eq!((output.sheet[0], output.sheet[1]), (finite(page[0]), finite(page[1])));
        }
        assert!(fit_to_paper(1.0, 1.0, f32::MAX, f32::MAX).k.is_finite());
    }
}
