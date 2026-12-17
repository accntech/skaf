//! Calibrated 2D measurements in PDF user space (ISO 32000-2 §12.9, measurement properties).
//! Viewports and annotations carry standard rectilinear /Measure dictionaries; the
//! annotations use the measurement intents of line, polygon and polyline annotations (§12.5.6).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod angle;
pub mod circle;
pub mod groups;
pub mod length;
pub mod number_format;
pub mod snap;
use baya_pdf_annot::{Meta, NewAnnotation, Shape, Style};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};
use number_format::{Formats, NumberFormat};
use serde::Serialize;

pub type Point = [f64; 2];
pub const MAX_POINTS: usize = 2048;
pub(crate) const MAX_COORD: f64 = 1e9;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum MeasureError {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Annotation(#[from] baya_pdf_annot::AnnotError),
    /// An angle smaller than [`angle::MIN_DEGREES`], which its label would show as 0.0°.
    #[error("an angle of {degrees:.3}° is under {min}° and would be labelled 0.0°")]
    AngleTooSmall { degrees: f64, min: f64 },
}
type Result<T> = std::result::Result<T, MeasureError>;
fn invalid(s: &str) -> MeasureError {
    MeasureError::Invalid(s.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Distance,
    Perimeter,
    Area,
    Angle,
    /// Radius of the circle fitted to three or more points on it.
    Radius,
    /// Diameter of the circle fitted to three or more points on it.
    Diameter,
}

const KINDS: [(Kind, &str, Option<&str>); 6] = [
    (Kind::Distance, "distance", Some("LineDimension")),
    (Kind::Perimeter, "perimeter", Some("PolyLineDimension")),
    (Kind::Area, "area", Some("PolygonDimension")),
    (Kind::Angle, "angle", None),
    (Kind::Radius, "radius", Some("LineDimension")),
    (Kind::Diameter, "diameter", Some("LineDimension")),
];

impl Kind {
    pub fn name(self) -> &'static str {
        KINDS[self as usize].1
    }
    pub fn from_name(s: &str) -> Option<Self> {
        KINDS.iter().find(|entry| entry.1 == s).map(|entry| entry.0)
    }
    fn intent(self) -> Option<&'static str> {
        KINDS[self as usize].2
    }
}

/// Conversion from PDF user units to real-world units. Y can use a different scale.
/// Distance and area conversion factors are relative to X (the rectilinear measure
/// dictionary, ISO 32000-2 §12.9).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scale {
    pub x: f64,
    pub y: f64,
    pub unit: String,
    pub distance_factor: f64,
    pub area_factor: f64,
    pub area_unit: String,
    /// Decimal places of a distance. With [`Scale::formats`], those of the last distance unit
    /// when it shows decimals (0 otherwise); the formats, not this, label the readings.
    pub precision: u8,
    pub ratio: String,
    /// The number format arrays of an imported scale whose units are compound (feet and inches)
    /// or whose values show as fractions or cut off to whole units (ISO 32000-2 §12.9.2):
    /// readings are labelled with them, and a measurement added with this scale writes them
    /// back. `unit`, `area_unit` and the factors are their first units'. `None` for single-unit
    /// decimal scales with a decimal point, which `unit`, `area_unit` and `precision` describe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formats: Option<Formats>,
}

fn within_scale(value: f64) -> bool {
    (1e-12..=1e12).contains(&value)
}
fn factor_error() -> MeasureError {
    invalid("scale factors must be finite and between 1e-12 and 1e12")
}

fn scale_template(x: f64, unit: &str, precision: u8, ratio: String) -> Scale {
    Scale { x, y: x, unit: unit.into(), distance_factor: 1.0, area_factor: 1.0, area_unit: format!("{unit}^2"), precision, ratio, formats: None }
}

impl Default for Scale {
    fn default() -> Self {
        scale_template(1.0 / 72.0, "in", 2, "1 in = 1 in".into())
    }
}

impl Scale {
    pub fn new(units_per_user_unit: f64, unit: &str, precision: u8) -> Result<Self> {
        scale_template(units_per_user_unit, unit, precision, format!("1 pt = {units_per_user_unit} {unit}")).checked()
    }

    pub fn calibrate(a: Point, b: Point, real_distance: f64, unit: &str, precision: u8) -> Result<Self> {
        Self::new(calibration(a, b, real_distance)?, unit, precision)
    }

    /// Translate the page side of a drawing ratio to PDF user units.
    pub fn ratio(a: Point, b: Point, page: f64, page_unit: PageUnit, real: f64, unit: &str, precision: u8) -> Result<Self> {
        if page <= 0.0 || real <= 0.0 || !page.is_finite() || !real.is_finite() {
            return Err(invalid("both sides of a scale ratio must be finite and positive"));
        }
        let measured = calibration(a, b, real / (page * page_unit.points()))?;
        scale_template(measured, unit, precision, format!("{} {} = {} {unit}", ratio_number(page), page_unit.label(), ratio_number(real))).checked()
    }

    fn checked(self) -> Result<Self> {
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<()> {
        if ![self.x, self.y, self.distance_factor, self.area_factor].into_iter().all(within_scale) {
            return Err(factor_error());
        }
        if self.precision > 6 {
            return Err(invalid("precision must be between 0 and 6 decimal places"));
        }
        let label_ok = |v: &str| !v.trim().is_empty() && !v.chars().any(char::is_control) && v.chars().nth(24).is_none();
        if !label_ok(&self.unit) || !label_ok(&self.area_unit) {
            return Err(invalid("unit labels must be 1 to 24 printable characters"));
        }
        if self.ratio.len() > 256 || self.ratio.chars().any(char::is_control) {
            return Err(invalid("invalid scale ratio"));
        }
        if let Some(formats) = &self.formats {
            formats.validate().map_err(invalid)?;
            if formats.y.is_some() && !within_scale(self.y / formats.cyx) {
                return Err(factor_error());
            }
        }
        Ok(())
    }

    pub fn dictionary(&self) -> Result<Dict> {
        self.validate()?;
        let imported = self.formats.as_ref();
        let xs = imported.map(|f| f.x.as_slice());
        let y_style = imported.and_then(|f| f.y.as_deref());
        let mut dict = named("Measure");
        put(&mut dict, b"Subtype", Object::name("RL"));
        put(&mut dict, b"R", PdfString::text(&self.ratio));
        let encode = |unit: &str, factor, style| encode_format(unit, factor, self.precision, style);
        for (key, unit, factor, style) in [
            (b"X".as_slice(), self.unit.as_str(), self.x, xs),
            (b"D", self.unit.as_str(), self.distance_factor, imported.map(|f| f.distance.as_slice())),
            (b"A", self.area_unit.as_str(), self.area_factor, imported.map(|f| f.area.as_slice())),
        ] {
            put(&mut dict, key, encode(unit, factor, style));
        }
        if y_style.is_some() || self.x != self.y {
            let y_unit = y_style.and_then(|a| a.first()).map_or(self.unit.as_str(), |f| f.unit.as_str());
            let cyx = if y_style.is_some() { imported.map_or(1.0, |f| f.cyx) } else { 1.0 };
            put(&mut dict, b"Y", encode(y_unit, self.y / cyx, y_style.or(xs)));
            put(&mut dict, b"CYX", Object::Real(cyx));
        }
        Ok(dict)
    }

    pub fn read(doc: &Document, object: &Object) -> Result<Self> {
        let object = doc.resolve(object);
        let d = object.as_dict().ok_or_else(|| invalid("invalid measure dictionary"))?;
        if d.get(b"Subtype").is_some_and(|o| {
            let v = doc.resolve(o);
            !matches!(*v, Object::Null) && v.as_name() != Some(b"RL")
        }) {
            return Err(invalid("only rectilinear measurement scales are supported"));
        }
        let formats =
            |key: &[u8]| number_format::read(doc, d.get(key).ok_or_else(|| invalid("measurement scale lacks a number format"))?).map_err(invalid);
        let x_style = formats(b"X")?;
        let d_style = formats(b"D")?;
        let a_style = formats(b"A")?;
        let y_style = d.contains(b"Y").then(|| formats(b"Y")).transpose()?;
        let (Some(xf), Some(df), Some(af)) = (x_style.first(), d_style.first(), a_style.first()) else {
            return Err(invalid("empty number format"));
        };
        if xf.unit != df.unit {
            return Err(invalid("different coordinate and distance units are not supported yet"));
        }
        let (cyx, y) = if let Some(yf) = y_style.as_deref().and_then(|v| v.first()) {
            let conversion =
                d.get(b"CYX").and_then(|v| doc.resolve(v).as_f64()).ok_or_else(|| invalid("Y scale requires CYX for lengths and areas"))?;
            (conversion, yf.factor * conversion)
        } else {
            (1.0, xf.factor)
        };
        let simplified = [&x_style, &d_style, &a_style]
            .into_iter()
            .chain(y_style.as_ref())
            .all(|s| matches!(s.as_slice(), [one] if one.decimal == "." && number_format::plain_precision(s).is_some()));
        let precision = d_style.last().and_then(|last| number_format::plain_precision(std::slice::from_ref(last))).unwrap_or(0);
        let mut scale = Self {
            x: xf.factor,
            y,
            unit: xf.unit.clone(),
            distance_factor: df.factor,
            area_factor: af.factor,
            area_unit: af.unit.clone(),
            precision,
            ratio: text(doc, d, b"R"),
            formats: None,
        };
        if !simplified {
            scale.formats = Some(Formats { x: x_style, y: y_style, cyx, distance: d_style, area: a_style });
        }
        scale.checked()
    }
}

fn put(d: &mut Dict, key: &[u8], v: impl Into<Object>) {
    d.set(key.to_vec(), v.into());
}
fn named(name: &str) -> Dict {
    let mut dict = Dict::new();
    put(&mut dict, b"Type", Object::name(name));
    dict
}

fn encode_format(unit: &str, factor: f64, precision: u8, style: Option<&[NumberFormat]>) -> Object {
    if let Some((first, remainder)) = style.and_then(<[NumberFormat]>::split_first) {
        let mut first = first.clone();
        first.unit = unit.into();
        first.factor = factor;
        return Object::Array(std::iter::once(first.dictionary()).chain(remainder.iter().map(NumberFormat::dictionary)).collect());
    }
    let mut d = named("NumberFormat");
    for (key, value) in [
        (b"U".as_slice(), PdfString::text(unit).into()),
        (b"C", Object::Real(factor)),
        (b"F", Object::name(if precision == 0 { "R" } else { "D" })),
        (b"FD", Object::Bool(true)),
        (b"SS", PdfString::text("").into()),
    ] {
        put(&mut d, key, value);
    }
    if precision != 0 {
        put(&mut d, b"D", Object::Int(10_i64.pow(u32::from(precision))));
    }
    Object::Array(vec![Object::Dict(d)])
}

fn calibration(a: Point, b: Point, known: f64) -> Result<f64> {
    check_points(&[a, b])?;
    if !known.is_finite() || known <= 0.0 {
        return Err(invalid("calibration distance must be finite and positive"));
    }
    let span = distance(a, b);
    if span < 1e-6 {
        return Err(invalid("calibration needs two distinct points"));
    }
    Ok(known / span)
}

/// The unit of the page side of a scale ratio. The PDF keeps scales per user-space unit
/// (ISO 32000-2 §12.9), so a ratio given in one of these is converted to points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageUnit {
    Pt,
    In,
    Mm,
    Cm,
}

impl PageUnit {
    pub const ALL: [Self; 4] = [Self::Pt, Self::In, Self::Mm, Self::Cm];
    pub fn label(self) -> &'static str {
        ["pt", "in", "mm", "cm"][self as usize]
    }
    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|u| u.label() == s.trim())
    }
    pub fn points(self) -> f64 {
        [1.0, 72.0, 72.0 / 25.4, 72.0 / 2.54][self as usize]
    }
}

fn ratio_number(v: f64) -> String {
    let expanded = format!("{v:.6}");
    let digits = expanded.trim_end_matches('0').trim_end_matches('.');
    if digits.len() <= 24 && digits != "0" { digits.to_owned() } else { format!("{v:e}") }
}

pub(crate) fn check_points(points: &[Point]) -> Result<()> {
    let valid = points.len() <= MAX_POINTS && points.iter().flatten().all(|x| (-MAX_COORD..=MAX_COORD).contains(x));
    if valid { Ok(()) } else { Err(invalid("measurement geometry must be finite, within 1e9 user units, and have at most 2048 vertices")) }
}

pub fn distance([ax, ay]: Point, [bx, by]: Point) -> f64 {
    (ax - bx).hypot(ay - by)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reading {
    pub kind: Kind,
    pub value: f64,
    pub unit: String,
    pub label: String,
    pub delta_x: f64,
    pub delta_y: f64,
    pub angle: f64,
    pub length: f64,
    pub area: f64,
    /// The fitted circle of a radius or diameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub circle: Option<circle::Circle>,
}
/// Live reading allows incomplete paths; adding a saved annotation validates its vertex count.
pub fn reading(kind: Kind, points: &[Point], scale: &Scale) -> Result<Reading> {
    check_points(points)?;
    scale.validate()?;
    match kind {
        Kind::Angle => angle::reading(points, scale),
        Kind::Radius | Kind::Diameter => circle::reading(kind, points, scale),
        _ => planar_reading(kind, points, scale),
    }
}

fn planar_reading(kind: Kind, points: &[Point], scale: &Scale) -> Result<Reading> {
    let closed = kind == Kind::Area;
    let points = if closed { open_polygon(points) } else { points };
    let mut span = [0.0, 0.0];
    let mut length = 0.0;
    let mut area = 0.0;
    if let Some((&origin, tail)) = points.split_first() {
        let mut previous = origin;
        let scaled = |[x, y]: Point| [(x - origin[0]) * scale.x, (y - origin[1]) * scale.y];
        let mut last = [0.0, 0.0];
        for &p in tail {
            let [dx, dy] = [(p[0] - previous[0]) * scale.x, (p[1] - previous[1]) * scale.y];
            length += dx.hypot(dy);
            let next = scaled(p);
            area += last[0] * next[1] - last[1] * next[0];
            last = next;
            previous = p;
        }
        span = last;
        if closed && points.len() >= 3 {
            length += span[0].hypot(span[1]);
        }
    }
    let length = length * scale.distance_factor;
    let area = area.abs() * 0.5 * scale.area_factor;
    let (value, unit) = if closed { (area, &scale.area_unit) } else { (length, &scale.unit) };
    if !value.is_finite() {
        return Err(invalid("measurement overflows its scale"));
    }
    let [delta_x, delta_y] = span;
    Ok(Reading {
        kind,
        value,
        unit: unit.clone(),
        label: format_value(scale, value, closed),
        delta_x,
        delta_y,
        angle: delta_y.atan2(delta_x).to_degrees(),
        length,
        area,
        circle: None,
    })
}

fn format_value(scale: &Scale, value: f64, area: bool) -> String {
    if let Some(style) = &scale.formats {
        return number_format::format(value, if area { &style.area } else { &style.distance });
    }
    let name = if area { &scale.area_unit } else { &scale.unit };
    format!("{value:.digits$} {name}", digits = usize::from(scale.precision))
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewMeasurement {
    pub page: usize,
    pub kind: Kind,
    pub points: Vec<Point>,
    pub scale: Scale,
    pub style: Style,
    pub label: String,
    pub author: String,
}

pub fn open_polygon(points: &[Point]) -> &[Point] {
    if let [first, inner @ .., last] = points
        && inner.len() >= 2
        && distance(*first, *last) < 1e-6
    {
        return &points[..points.len() - 1];
    }
    points
}

fn validate_geometry(kind: Kind, points: &[Point]) -> Result<()> {
    check_points(points)?;
    match kind {
        Kind::Angle => return angle::validate(points),
        Kind::Radius | Kind::Diameter => return circle::fit_or_err(points).map(|_| ()),
        _ => {}
    }
    let points = if kind == Kind::Area { open_polygon(points) } else { points };
    match kind {
        Kind::Distance if points.len() != 2 => return Err(invalid("distance needs exactly two points")),
        Kind::Perimeter if points.len() < 2 => return Err(invalid("perimeter needs at least two points")),
        Kind::Area if points.len() < 3 => return Err(invalid("area needs at least three points")),
        _ => {}
    }
    let mut edges = points.iter().copied().zip(points.iter().copied().cycle().skip(1));
    let count = points.len() - usize::from(kind != Kind::Area);
    if edges.by_ref().take(count).any(|(a, b)| distance(a, b) < 1e-6) {
        return Err(invalid("adjacent measurement vertices must be distinct"));
    }
    if kind == Kind::Area {
        let mut spans: Vec<_> = (0..points.len())
            .map(|i| {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                (i, a[0].min(b[0]), a[0].max(b[0]))
            })
            .collect();
        spans.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        for (index, &(edge, _, right)) in spans.iter().enumerate() {
            let end = (edge + 1) % points.len();
            for &(other, x, _) in &spans[index + 1..] {
                if x > right {
                    break;
                }
                let next = (other + 1) % points.len();
                if other != end && next != edge && snap::intersection(points[edge], points[end], points[other], points[next]).is_some() {
                    return Err(invalid("area boundary must not intersect itself"));
                }
            }
        }
    }
    Ok(())
}

fn text(doc: &Document, dict: &Dict, key: &[u8]) -> String {
    let Some(object) = dict.get(key) else { return String::new() };
    doc.resolve(object).as_string().map_or_else(String::new, PdfString::to_text)
}

fn nums(values: impl IntoIterator<Item = f64>) -> Object {
    Object::Array(values.into_iter().map(Object::Real).collect())
}

fn page(doc: &Document, index: usize) -> Result<baya_pdf_model::Page> {
    #[cfg(test)]
    PAGE_LOOKUPS.with(|n| n.set(n.get() + 1));
    baya_pdf_model::pages(doc).into_iter().nth(index).ok_or_else(|| invalid("measurement page does not exist"))
}

#[cfg(test)]
fn annot(doc: &Document, page_index: usize, index: usize) -> Result<(ObjRef, Dict)> {
    let p = page(doc, page_index)?;
    let reference = annotation_ref(doc, &p, index)?;
    let object = doc.get(reference);
    object.as_dict().cloned().map(|d| (reference, d)).ok_or_else(|| invalid("invalid annotation dictionary"))
}

fn annotation_ref(doc: &Document, p: &baya_pdf_model::Page, index: usize) -> Result<ObjRef> {
    let object = p.dict.get(b"Annots").ok_or_else(|| invalid("page has no annotations"))?;
    let list = doc.resolve(object);
    let value = list.as_array().and_then(|a| a.get(index)).ok_or_else(|| invalid("measurement annotation does not exist"))?;
    value.as_ref().ok_or_else(|| invalid("inline measurement annotations cannot be edited yet"))
}

pub fn add(doc: &mut Document, new: &NewMeasurement, meta: &Meta) -> Result<usize> {
    use baya_pdf_annot::LineEnding;
    let kind = new.kind;
    if !circle::is_circular(kind) {
        validate_geometry(kind, &new.points)?;
    }
    let read = reading(kind, &new.points, &new.scale)?;
    if kind == Kind::Angle && read.value < angle::MIN_DEGREES {
        return Err(MeasureError::AngleTooSmall { degrees: read.value, min: angle::MIN_DEGREES });
    }
    if read.value <= 0.0 {
        return Err(invalid("measurement must have a positive length or area"));
    }
    if new.label.len().max(new.author.len()) > 512 {
        return Err(invalid("measurement label and author must be at most 512 bytes"));
    }
    let scale = (kind != Kind::Angle).then(|| new.scale.dictionary()).transpose()?;
    let shape = match kind {
        Kind::Distance | Kind::Radius | Kind::Diameter => {
            let ends = if let Some(c) = &read.circle {
                circle::leader(kind, c)
            } else {
                let [a, b] = new.points.as_slice() else { return Err(invalid("distance needs exactly two points")) };
                (*a, *b)
            };
            Shape::Line { from: ends.0, to: ends.1, start: LineEnding::None, end: LineEnding::OpenArrow }
        }
        Kind::Area => Shape::Polygon { vertices: new.points.clone(), cloud: false },
        Kind::Perimeter | Kind::Angle => Shape::PolyLine {
            vertices: if kind == Kind::Angle { angle::path(&new.points)? } else { new.points.clone() },
            start: LineEnding::None,
            end: LineEnding::None,
        },
    };
    let annotation = NewAnnotation { page: new.page, shape, style: new.style.clone(), contents: read.label.clone(), author: new.author.clone() };
    let index = baya_pdf_annot::add_annotation(doc, &annotation, meta)?;
    let p = page(doc, new.page)?;
    let reference = annotation_ref(doc, &p, index)?;
    doc.update_dict(reference, |d| {
        if let Some(intent) = kind.intent() {
            put(d, b"IT", Object::name(intent));
        } else {
            put(d, angle::KIND_KEY, Object::name(angle::KIND_VALUE));
        }
        if let Some(scale) = scale {
            put(d, b"Measure", Object::Dict(scale));
        }
        for (key, value) in [(b"Subj".as_slice(), kind.name()), (b"PCMeasureLabel", new.label.as_str()), (b"PCMeasureValue", read.label.as_str())] {
            put(d, key, PdfString::text(value));
        }
        if matches!(kind, Kind::Distance | Kind::Radius | Kind::Diameter) {
            let left = if kind == Kind::Radius { "None" } else { "OpenArrow" };
            put(d, b"LE", Object::Array(vec![Object::name(left), Object::name("OpenArrow")]));
            put(d, b"Cap", Object::Bool(true));
            put(d, b"CP", Object::name("Top"));
        }
        if read.circle.is_some() {
            put(d, b"PCMeasurePoints", circle::points_object(&new.points));
        }
        if let Some([l, b, r, t]) = d.get(b"Rect").and_then(|a| four_numbers(a, Object::as_f64)) {
            let middle = l.midpoint(r);
            let half_label = (read.label.len() as f64 * 3.0).max(20.0);
            put(d, b"Rect", nums([l.min(middle - half_label), b, r.max(middle + half_label), t + 16.0]));
        }
    })
    .map_err(|e| invalid(&e.to_string()))?;
    baya_pdf_annot::set_appearance(doc, reference)?;
    Ok(index)
}

fn four_numbers(object: &Object, read: impl Fn(&Object) -> Option<f64>) -> Option<[f64; 4]> {
    let [a, b, c, d] = object.as_array()?.as_slice() else { return None };
    Some([read(a)?, read(b)?, read(c)?, read(d)?])
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Measurement {
    pub page: usize,
    pub index: usize,
    pub id: String,
    pub author: String,
    pub label: String,
    pub points: Vec<Point>,
    pub scale: Scale,
    pub reading: Reading,
}
/// A measurement annotation that couldn't be read (unsupported scale format, invalid
/// geometry). Its PDF data is left untouched.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unsupported {
    pub page: usize,
    pub index: usize,
    pub reason: String,
}
/// Saved measurements plus the ones that were skipped.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Listing {
    pub measurements: Vec<Measurement>,
    pub unsupported: Vec<Unsupported>,
    /// The annotation or retained-size limit stopped enumeration early.
    pub truncated: bool,
}

const MAX_ANNOTATIONS: usize = 100_000;
const MAX_LISTED_WORK: usize = 50_000_000;
const MAX_LISTED_BYTES: usize = 32 << 20;
const MAX_VIEWPORTS: usize = 1024;

type Scales = std::collections::HashMap<ObjRef, std::result::Result<Scale, String>>;

fn retained(m: &Measurement) -> usize {
    let scale = &m.scale;
    let strings = [&m.id, &m.author, &m.label, &scale.unit, &scale.area_unit, &scale.ratio];
    strings
        .into_iter()
        .fold(m.points.len() * size_of::<Point>(), |size, text| size.saturating_add(text.len()))
        .saturating_add(scale.formats.as_ref().map_or(0, Formats::held_bytes))
}

fn scale_of(doc: &Document, d: &Dict, cache: &mut Scales) -> Result<Scale> {
    let source = d.get(b"Measure").ok_or_else(|| invalid("measurement has no scale"))?;
    let Some(id) = source.as_ref() else { return Scale::read(doc, source) };
    let resolved = cache.entry(id).or_insert_with(|| Scale::read(doc, source).map_err(|e| e.to_string()));
    resolved.as_ref().map(Clone::clone).map_err(|reason| invalid(reason))
}

fn vertex_key(kind: Kind) -> &'static [u8] {
    [b"L".as_slice(), b"Vertices", b"Vertices", b"Vertices", b"PCMeasurePoints", b"PCMeasurePoints"][kind as usize]
}

fn vertices(doc: &Document, d: &Dict, kind: Kind) -> Result<Vec<Point>> {
    let value = doc.resolve(d.get(vertex_key(kind)).ok_or_else(|| invalid("measurement has no vertices"))?);
    let array = value.as_array().ok_or_else(|| invalid("invalid measurement vertices"))?;
    if !array.len().is_multiple_of(2) || array.len() / 2 > MAX_POINTS {
        return Err(invalid("invalid measurement vertex count"));
    }
    let read = |object| doc.resolve(object).as_f64().ok_or_else(|| invalid("invalid vertex"));
    let mut out = Vec::with_capacity(if kind == Kind::Angle { 3 } else { array.len() / 2 });
    for (i, pair) in array.as_chunks::<2>().0.iter().enumerate() {
        let point = [read(&pair[0])?, read(&pair[1])?];
        if kind != Kind::Angle || i < 3 {
            out.push(point);
        }
    }
    validate_geometry(kind, &out)?;
    Ok(out)
}

pub(crate) fn claimed_kind(doc: &Document, d: &Dict) -> Option<Kind> {
    let intent = d.get(b"IT").map(|v| doc.resolve(v));
    match intent.as_deref().and_then(Object::as_name) {
        Some(b"PolygonDimension") => Some(Kind::Area),
        Some(b"PolyLineDimension") => Some(Kind::Perimeter),
        Some(b"LineDimension") => {
            let subject = text(doc, d, b"Subj");
            Some(Kind::from_name(&subject).filter(|kind| circle::is_circular(*kind)).unwrap_or(Kind::Distance))
        }
        _ => {
            let discriminator = doc.resolve(d.get(angle::KIND_KEY)?);
            (discriminator.as_name()? == angle::KIND_VALUE.as_bytes()).then_some(Kind::Angle)
        }
    }
}

pub(crate) fn saved_kind(doc: &Document, d: &Dict, fits: &mut circle::Fits, work: &mut usize, limit: usize) -> Option<Kind> {
    let kind = claimed_kind(doc, d)?;
    match kind {
        Kind::Radius | Kind::Diameter => {
            let saved = circle::saved_kind(doc, d, fits, work, limit);
            if *work > limit { None } else { Some(saved.unwrap_or(Kind::Distance)) }
        }
        _ => Some(kind),
    }
}

pub(crate) fn geometry_work(doc: &Document, d: &Dict, kind: Kind) -> usize {
    let n = d.get(vertex_key(kind)).map(|o| doc.resolve(o)).and_then(|v| v.as_array().map(|a| a.len() / 2)).unwrap_or(1).clamp(1, MAX_POINTS);
    if kind == Kind::Area {
        n * n
    } else if kind == Kind::Angle && !d.contains(b"Measure") {
        n + MAX_VIEWPORTS
    } else if circle::is_circular(kind) {
        2 * circle::fit_work(n)
    } else {
        n
    }
}

#[derive(Default)]
struct Inventory {
    result: Listing,
    read: usize,
    memory: usize,
    work: usize,
    visited: std::collections::HashSet<ObjRef>,
    scales: Scales,
    circles: circle::Fits,
}

impl Inventory {
    fn page(&mut self, doc: &Document, number: usize, page: &baya_pdf_model::Page) {
        let Some(annotations) = page.dict.get(b"Annots").map(|x| doc.resolve(x)) else { return };
        let Some(array) = annotations.as_array() else { return };
        for (index, object) in array.iter().enumerate() {
            if self.read == MAX_ANNOTATIONS {
                self.result.truncated = true;
                return;
            }
            self.read += 1;
            if object.as_ref().is_some_and(|r| !self.visited.insert(r)) {
                continue;
            }
            let object = doc.resolve(object);
            let Some(d) = object.as_dict() else { continue };
            self.entry(doc, page, number, index, d);
            if self.result.truncated {
                return;
            }
        }
    }

    fn entry(&mut self, doc: &Document, page: &baya_pdf_model::Page, number: usize, index: usize, dict: &Dict) {
        let Some(kind) = saved_kind(doc, dict, &mut self.circles, &mut self.work, MAX_LISTED_WORK) else {
            self.result.truncated |= self.work > MAX_LISTED_WORK;
            return;
        };
        let result = (|| {
            let format = if kind == Kind::Angle && !dict.contains(b"Measure") { None } else { Some(scale_of(doc, dict, &mut self.scales)?) };
            self.work = self.work.saturating_add(geometry_work(doc, dict, kind));
            if self.work > MAX_LISTED_WORK {
                return Ok(None);
            }
            let points = vertices(doc, dict, kind)?;
            let scale = format.unwrap_or_else(|| points.first().and_then(|p| scale_on(doc, page, *p, 1.0 / 72.0, "in").ok()).unwrap_or_default());
            let reading = reading(kind, &points, &scale)?;
            Ok::<_, MeasureError>(Some(Measurement {
                page: number,
                index,
                id: text(doc, dict, b"NM"),
                author: text(doc, dict, b"T"),
                label: text(doc, dict, b"PCMeasureLabel"),
                points,
                scale,
                reading,
            }))
        })();
        match result {
            Ok(Some(item)) => {
                self.memory = self.memory.saturating_add(retained(&item));
                if self.memory <= MAX_LISTED_BYTES {
                    self.result.measurements.push(item);
                } else {
                    self.result.truncated = true;
                }
            }
            Ok(None) => self.result.truncated = true,
            Err(error) => self.result.unsupported.push(Unsupported { page: number, index, reason: error.to_string() }),
        }
    }
}

pub fn list(doc: &Document) -> Listing {
    let mut inventory = Inventory::default();
    for (n, p) in baya_pdf_model::pages(doc).into_iter().enumerate() {
        inventory.page(doc, n, &p);
        if inventory.result.truncated {
            break;
        }
    }
    inventory.result
}

#[cfg(test)]
thread_local! {
    /// Numbers read from viewport `/BBox` arrays.
    pub(crate) static VIEWPORT_NUMBERS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Page trees walked to find one page.
    pub(crate) static PAGE_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn scale_at(doc: &Document, index: usize, point: Point) -> Result<Scale> {
    scale_at_or(doc, index, point, 1.0 / 72.0, "in")
}

pub fn scale_at_or(doc: &Document, index: usize, point: Point, per_point: f64, unit: &str) -> Result<Scale> {
    check_points(&[point])?;
    scale_on(doc, &page(doc, index)?, point, per_point, unit)
}

fn scale_on(doc: &Document, p: &baya_pdf_model::Page, at: Point, per_point: f64, unit: &str) -> Result<Scale> {
    let Some(viewports) = p.dict.get(b"VP").map(|o| doc.resolve(o)) else { return Scale::new(p.user_unit(doc) * per_point, unit, 2) };
    let all = viewports.as_array().ok_or_else(|| invalid("invalid page viewports"))?;
    for item in all.iter().rev().take(MAX_VIEWPORTS) {
        let resolved = doc.resolve(item);
        let Some(viewport) = resolved.as_dict() else { continue };
        let Some(bbox) = viewport.get(b"BBox").map(|o| doc.resolve(o)) else { continue };
        if let Some([x, y, u, v]) = four_numbers(&bbox, |o| {
            #[cfg(test)]
            VIEWPORT_NUMBERS_READ.with(|n| n.set(n.get() + 1));
            doc.resolve(o).as_f64().filter(|x| x.is_finite())
        }) && (x.min(u)..=x.max(u)).contains(&at[0])
            && (y.min(v)..=y.max(v)).contains(&at[1])
        {
            let definition = viewport.get(b"Measure").ok_or_else(|| invalid("viewport has no measurement scale"))?;
            return Scale::read(doc, definition);
        }
    }
    Scale::new(p.user_unit(doc) * per_point, unit, 2)
}

pub fn set_scale(doc: &mut Document, index: usize, bbox: [f64; 4], name: &str, scale: &Scale) -> Result<()> {
    let [l, b, r, t] = bbox;
    check_points(&[[l, b], [r, t]])?;
    if l >= r || b >= t || name.len() > 256 {
        return Err(invalid("viewport needs a positive rectangle and a name of at most 256 bytes"));
    }
    let p = page(doc, index)?;
    let mut viewport = named("Viewport");
    put(&mut viewport, b"BBox", nums(bbox));
    put(&mut viewport, b"Name", PdfString::text(name));
    put(&mut viewport, b"Measure", Object::Dict(scale.dictionary()?));
    let previous = p.dict.get(b"VP");
    let value = if let Some(raw) = previous {
        let list = doc.resolve(raw);
        let list = list.as_array().ok_or_else(|| invalid("invalid page viewports"))?;
        if list.len() >= MAX_VIEWPORTS {
            return Err(invalid("page has too many measurement viewports"));
        }
        Object::Array(list.iter().cloned().chain(std::iter::once(Object::Dict(viewport))).collect())
    } else {
        Object::Array(vec![Object::Dict(viewport)])
    };
    if let Some(reference) = previous.and_then(Object::as_ref) {
        doc.set(reference, value);
    } else {
        doc.update_dict(p.obj, |d| put(d, b"VP", value)).map_err(|e| invalid(&e.to_string()))?;
    }
    Ok(())
}

pub fn csv(measurements: &[Measurement]) -> String {
    use std::fmt::Write as _;
    let mut data = String::from("Page,Index,Type,Value,Unit,Label,Author,Scale\r\n");
    for measurement in measurements {
        let _ = write!(
            data,
            "{},{},{},{}",
            measurement.page.saturating_add(1),
            measurement.index.saturating_add(1),
            measurement.reading.kind.name(),
            measurement.reading.value
        );
        for value in [&measurement.reading.unit, &measurement.label, &measurement.author, &measurement.scale.ratio] {
            data.push_str(",\"");
            if value.trim_start().starts_with(['=', '+', '-', '@']) || value.starts_with(['\t', '\r']) {
                data.push('\'');
            }
            for c in value.chars() {
                if c == '"' {
                    data.push('"');
                }
                data.push(c);
            }
            data.push('"');
        }
        data.push_str("\r\n");
    }
    data
}

#[cfg(test)]
mod tests;

pub fn view_to_user(doc: &Document, index: usize, at: Point) -> Result<Point> {
    let (mat, h) = page_transform(doc, index, at)?;
    let (x, y) = mat.apply(at[0], h - at[1]);
    let point = [x, y];
    check_points(&[point])?;
    Ok(point)
}

pub fn user_to_view(doc: &Document, index: usize, at: Point) -> Result<Point> {
    let (mat, h) = page_transform(doc, index, at)?;
    let inverse = mat.invert().ok_or_else(|| invalid("invalid page transform"))?;
    let (x, y) = inverse.apply(at[0], at[1]);
    Ok([x, h - y])
}

fn page_transform(doc: &Document, index: usize, at: Point) -> Result<(craft_pdf::cos::content::Matrix, f64)> {
    check_points(&[at])?;
    let p = page(doc, index)?;
    Ok((craft_pdf::cos::content::Matrix(p.view_matrix(doc)), p.display_size(doc).1))
}
