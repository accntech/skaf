use super::draw::{add_built, build_listed_by};
use super::lookup::{annot_dict, annot_ref, annots, change_annots, fill_sign_shape, page_ref, read_value};
use super::modify::{free_text_da, n, refuse_undrawable_thai, rich_text, set_part_keys, shape_text_box};
use super::types::{FLAG_NO_ROTATE, FLAG_NO_ZOOM, FLAG_PRINT, LineEnding, Meta, NOTE_SIZE, NewAnnotation, OverlayLook, Rgb, Shape, Style};
use super::{AnnotError, Dict, Document, ObjRef, Object, PdfString, appearance};

pub(crate) fn num_array(v: &[f64]) -> Object {
    Object::Array(v.iter().map(|x| Object::Real(*x)).collect())
}

fn point_array<const N: usize>(points: &[[f64; N]]) -> Object {
    Object::Array(points.iter().flatten().copied().map(Object::Real).collect())
}

pub(crate) fn rgb(c: Rgb) -> Object {
    num_array(&c.map(|x| x.clamp(0.0, 1.0)))
}

pub(crate) fn finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() < 1e7)
}

pub(crate) fn normalize(r: [f64; 4]) -> [f64; 4] {
    [r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3])]
}

pub(crate) fn bounds(points: impl Iterator<Item = [f64; 2]>) -> Option<[f64; 4]> {
    let mut points = points;
    let [x, y] = points.next()?;
    let mut extent = [x, y, x, y];
    for [x, y] in points {
        extent = [extent[0].min(x), extent[1].min(y), extent[2].max(x), extent[3].max(y)];
    }
    Some(extent)
}

pub(crate) fn grow(r: [f64; 4], by: f64) -> [f64; 4] {
    [r[0] - by, r[1] - by, r[2] + by, r[3] + by]
}

/// Tight bounding box of ink strokes, including Bezier control points for strokes with three or
/// more points (matching [`appearance::smooth_segments`]).
pub(crate) fn ink_bounds(strokes: &[Vec<[f64; 2]>]) -> Option<[f64; 4]> {
    let controls = strokes
        .iter()
        .filter(|s| s.len() > 2)
        .flat_map(|stroke| appearance::spline(stroke.len(), |i| stroke[i]).flat_map(|[first, second, _]| [first, second]));
    bounds(strokes.iter().flatten().copied().chain(controls))
}

pub(crate) fn ending_draws(ending: LineEnding) -> bool {
    ending != LineEnding::None
}

pub(crate) fn ending_pair(start: LineEnding, end: LineEnding) -> Object {
    Object::Array(vec![Object::name(start.name()), Object::name(end.name())])
}

/// Validate and compute `/Rect` for a new comment.
pub(crate) fn rect_for(shape: &Shape, style: &Style) -> Result<[f64; 4], AnnotError> {
    let bad = |what: &str| AnnotError::Invalid(format!("invalid {what}"));
    let half = style.width.max(0.0) / 2.0;
    let r = match shape {
        Shape::Note { at, .. } | Shape::Attachment { at, .. } => {
            if !finite(at) {
                return Err(bad("position"));
            }
            [at[0], at[1] - NOTE_SIZE, at[0] + NOTE_SIZE, at[1]]
        }
        Shape::TextMarkup { quads, .. } | Shape::Redact { quads, .. } => {
            if quads.is_empty() || !quads.iter().all(|q| finite(q)) {
                return Err(bad("text area (no quadrilaterals)"));
            }
            bounds(quads.iter().flat_map(|q| q.as_chunks::<2>().0.iter().copied())).ok_or_else(|| bad("text area"))?
        }
        Shape::Rectangle { rect }
        | Shape::Oval { rect }
        | Shape::TextBox { rect, .. }
        | Shape::Typewriter { rect, .. }
        | Shape::Stamp { rect, .. }
        | Shape::TypedSignature { rect, .. }
        | Shape::Mark { rect, .. } => {
            return checked_box(*rect, false, "rectangle (too small)");
        }
        Shape::CustomStamp { rect, .. } => return checked_box(*rect, true, "rectangle (empty)"),
        Shape::Line { from, to, start, end } => {
            if !finite(from) || !finite(to) || (from[0] - to[0]).hypot(from[1] - to[1]) < 1.0 {
                return Err(bad("line (too short)"));
            }
            let pad = half + if ending_draws(*start) || ending_draws(*end) { appearance::arrow_size(style.width) } else { 0.0 };
            grow(bounds([*from, *to].into_iter()).unwrap_or_default(), pad + 1.0)
        }
        Shape::Ink { strokes } | Shape::FreehandHighlight { strokes } | Shape::Signature { strokes } => {
            if strokes.iter().all(Vec::is_empty) || !strokes.iter().flatten().all(|p| finite(p)) {
                return Err(bad("drawing (no points)"));
            }
            grow(ink_bounds(strokes).unwrap_or_default(), half + 1.0)
        }
        // A new cloud has intensity 1 (`/BE /I 1`).
        Shape::Polygon { vertices, cloud } => polygon_rect(vertices, style.width, cloud.then_some(1.0))?,
        Shape::PolyLine { vertices, start, end } => {
            let b = bounds(vertices.iter().copied())
                .filter(|b| vertices.len() >= 2 && vertices.iter().all(|p| finite(p)) && (b[2] - b[0]).max(b[3] - b[1]) >= 1.0);
            let extra = if ending_draws(*start) || ending_draws(*end) { appearance::arrow_size(style.width) } else { 0.0 };
            grow(b.ok_or_else(|| bad("connected lines (they need two points)"))?, half + 1.0 + extra)
        }
        Shape::Callout { rect, knee, point, .. } => {
            let base = checked_box(*rect, false, "callout")?;
            if !finite(knee) || !finite(point) {
                return Err(bad("callout"));
            }
            let [a, b] = [*knee, *point];
            let extents = grow([a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])], half + appearance::arrow_size(style.width) + 1.0);
            [base[0].min(extents[0]), base[1].min(extents[1]), base[2].max(extents[2]), base[3].max(extents[3])]
        }
        Shape::Caret { rect } => return checked_box(*rect, false, "caret"),
    };
    Ok(r)
}

fn checked_box(rect: [f64; 4], hairline: bool, description: &str) -> Result<[f64; 4], AnnotError> {
    let bounds = normalize(rect);
    let [left, bottom, right, top] = bounds;
    let valid = if hairline { right > left && top > bottom } else { right - left >= 1.0 && top - bottom >= 1.0 };
    (finite(&rect) && valid).then_some(bounds).ok_or_else(|| AnnotError::Invalid(format!("invalid {description}")))
}

/// Validate a polygon's corners and compute its `/Rect`: room for half the line, and with a
/// cloud of `cloud` intensity, for the farthest its bumps reach (`appearance::cloud_reach`).
pub(crate) fn polygon_rect(vertices: &[[f64; 2]], width: f64, cloud: Option<f64>) -> Result<[f64; 4], AnnotError> {
    let invalid = || AnnotError::Invalid("invalid polygon (it needs three points)".into());
    let [first, rest @ ..] = vertices else { return Err(invalid()) };
    if rest.len() < 2 || !finite(first) {
        return Err(invalid());
    }
    let [x, y] = *first;
    let mut rect = [x, y, x, y];
    let mut previous = *first;
    let mut perimeter = 0.0;
    for &point in rest {
        if !finite(&point) {
            return Err(invalid());
        }
        let [x, y] = point;
        rect = [rect[0].min(x), rect[1].min(y), rect[2].max(x), rect[3].max(y)];
        if cloud.is_some() {
            perimeter += (x - previous[0]).hypot(y - previous[1]);
            previous = point;
        }
    }
    if rect[2] - rect[0] < 1.0 || rect[3] - rect[1] < 1.0 {
        return Err(invalid());
    }
    let padding = cloud.map_or(0.0, |intensity| {
        let length = perimeter + (x - previous[0]).hypot(y - previous[1]);
        appearance::cloud_reach(length, appearance::cloud_bump(width, intensity))
    });
    Ok(grow(rect, width.max(0.0) / 2.0 + 1.0 + padding))
}

pub(crate) fn base_dict(subtype: &str, rect: [f64; 4], page: ObjRef, contents: &str, author: &str, meta: &Meta) -> Dict {
    let mut d: Dict = [
        (b"Type".as_slice(), Object::name("Annot")),
        (b"Subtype", Object::name(subtype)),
        (b"Rect", num_array(&rect)),
        (b"P", Object::Ref(page)),
        (b"F", Object::Int(FLAG_PRINT)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_vec(), value))
    .collect();
    for (key, text) in [(b"Contents".as_slice(), contents), (b"T", author), (b"NM", meta.id.as_str())] {
        if !text.is_empty() {
            d.set(key.to_vec(), PdfString::text(text));
        }
    }
    if let Some(date) = &meta.date {
        let date = PdfString::literal(date.as_bytes());
        d.set(b"M".to_vec(), date.clone());
        d.set(b"CreationDate".to_vec(), date);
    }
    d
}

/// Where a callout's leader line meets its text box: the middle of the side facing `knee`.
pub fn callout_attach(rect: [f64; 4], knee: [f64; 2]) -> [f64; 2] {
    callout_side(rect, knee).anchor(normalize(rect), 0.0)
}

/// A side of a callout's text box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// Whether a knee line on this side is horizontal (it meets the left or right side). Acrobat
    /// lets a knee line be resized along its own direction only (Acrobat DC Help, 11/28/2019,
    /// p. 357).
    pub fn horizontal(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }
    fn anchor(self, [x0, y0, x1, y1]: [f64; 4], offset: f64) -> [f64; 2] {
        let (cx, cy) = (x0.midpoint(x1), y0.midpoint(y1));
        match self {
            Self::Left => [x0 - offset, cy],
            Self::Right => [x1 + offset, cy],
            Self::Top => [cx, y1 + offset],
            Self::Bottom => [cx, y0 - offset],
        }
    }
}

/// The side of the text box `rect` that faces `knee`: the one [`callout_attach`] attaches to.
///
/// Every position has one side (review on #4094):
/// - left or right of the box (`x < x0`, `x > x1`): that side, whatever `y` is, so a knee off a
///   corner diagonally, or on the line of the top or bottom edge past the box, is beside it;
/// - otherwise above or below it (`y > y1`, `y < y0`): that side, so a knee on the line of the
///   left or right edge past the box is above or below it;
/// - on the box's outline, or within `CALLOUT_SLACK` (0.01 pt) inside it, since the page hands
///   positions back as `f32` values: the side whose edge it lies on, the left or right edge
///   first, so a corner takes the left or right side as a knee beside the box does. The line
///   stays out of the box (it was sent across the box to the bottom side);
/// - inside the box, or with a coordinate that isn't a number: the bottom side.
pub fn callout_side(rect: [f64; 4], knee: [f64; 2]) -> Side {
    let [x0, y0, x1, y1] = normalize(rect);
    let [x, y] = knee;
    // Before any comparison: one with NaN is false, so the other coordinate alone would decide.
    if x.is_nan() || y.is_nan() {
        return Side::Bottom;
    }
    let distances = [(x - x0, Side::Left), (x1 - x, Side::Right), (y1 - y, Side::Top), (y - y0, Side::Bottom)];
    distances
        .iter()
        .find(|(distance, _)| *distance < 0.0)
        .or_else(|| distances.iter().find(|(distance, _)| *distance < CALLOUT_SLACK))
        .map_or(Side::Bottom, |&(_, side)| side)
}

/// A callout's knee line when Acrobat lays it out: 12 pt, out from the middle of the side. Seen in
/// Acrobat Pro DC, a 2021 Continuous release: a new callout's knee line, and one laid out again
/// after its knee was dragged into the box or the side it meets was moved, are all 12 pt, and the
/// knee can't come nearer the box than that.
pub const CALLOUT_KNEE_LINE: f64 = 12.0;

/// Where a knee goes on `side` of the text box `rect`: [`CALLOUT_KNEE_LINE`] out from the middle
/// of that side, so the knee line is level (left, right) or upright (top, bottom).
pub fn callout_knee_on(rect: [f64; 4], side: Side) -> [f64; 2] {
    side.anchor(normalize(rect), CALLOUT_KNEE_LINE)
}

/// A new callout's knee: on the side of its text box `rect` that faces the arrow `point`
/// ([`callout_knee_on`]).
pub fn callout_knee(rect: [f64; 4], point: [f64; 2]) -> [f64; 2] {
    callout_knee_on(rect, callout_side(rect, point))
}

/// How far apart, in points, two positions of a callout's box or line may be and still count as the
/// same. The page hands a box back as `f32` values, which moves a coordinate such as 323.05 by a few
/// hundred-thousandths of a point (review on #4094).
pub(crate) const CALLOUT_SLACK: f64 = 0.01;

/// Whether `end` lies on `side` of the text box `rect`: the leader line can stay where it meets it.
pub(crate) fn on_side(rect: [f64; 4], side: Side, end: [f64; 2]) -> bool {
    let [x0, y0, x1, y1] = normalize(rect);
    let (distance, across, lo, hi) = match side {
        Side::Left => (end[0] - x0, end[1], y0, y1),
        Side::Right => (end[0] - x1, end[1], y0, y1),
        Side::Top => (end[1] - y1, end[0], x0, x1),
        Side::Bottom => (end[1] - y0, end[0], x0, x1),
    };
    distance.abs() < CALLOUT_SLACK && lo - CALLOUT_SLACK < across && across < hi + CALLOUT_SLACK
}

/// Add a comment; returns its index in the page's `/Annots`.
pub fn add_annotation(doc: &mut Document, new: &NewAnnotation, meta: &Meta) -> Result<usize, AnnotError> {
    let page = page_ref(doc, new.page)?;
    let mut entries = annots(doc, page);
    let index = entries.len();
    append_to(doc, page, &mut entries, new, meta)?;
    change_annots(doc, page, entries)?;
    Ok(index)
}

pub(crate) fn append_to(doc: &mut Document, page: ObjRef, entries: &mut Vec<Object>, new: &NewAnnotation, meta: &Meta) -> Result<ObjRef, AnnotError> {
    let style = &new.style;
    validate_style(style)?;
    let rect = rect_for(&new.shape, style)?;
    let mut d = base_dict(new.shape.subtype(), rect, page, &new.contents, &new.author, meta);
    d.set(b"Subj".to_vec(), PdfString::text(new.shape.subject()));
    if style.fill_opacity.into_iter().chain(style.text_opacity).any(|o| !o.is_finite()) {
        return Err(AnnotError::Invalid("invalid opacity".into()));
    }
    let line = style.opacity.clamp(0.0, 1.0);
    let fill = style.fill_opacity.map_or(line, |o| o.clamp(0.0, 1.0));
    let text = style.text_opacity.map_or(fill, |o| o.clamp(0.0, 1.0));
    set_part_keys(&mut d, appearance::PartOpacity { line, fill, text });
    let border = |d: &mut Dict| {
        let mut bs = Dict::new();
        bs.set(b"W".to_vec(), Object::Real(style.width.max(0.0)));
        bs.set(b"S".to_vec(), Object::name("S"));
        d.set(b"BS".to_vec(), Object::Dict(bs));
    };
    let mut popup = None;
    let mut attachment = None;
    match &new.shape {
        Shape::Note { icon, .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Name".to_vec(), Object::name(icon.name()));
            d.set(b"F".to_vec(), Object::Int(FLAG_PRINT | FLAG_NO_ZOOM | FLAG_NO_ROTATE));
            d.set(b"Open".to_vec(), Object::Bool(false));
            popup = Some([rect[2] + 10.0, rect[3] - 120.0, rect[2] + 210.0, rect[3]]);
        }
        Shape::TextMarkup { quads, .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"QuadPoints".to_vec(), point_array(quads));
        }
        Shape::Redact { quads, overlay, look } => set_redaction_properties(&mut d, style, quads, overlay, look),
        Shape::Rectangle { .. } | Shape::Oval { .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            if let Some(f) = style.fill {
                d.set(b"IC".to_vec(), rgb(f));
            }
            border(&mut d);
        }
        Shape::Line { from, to, start, end } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"L".to_vec(), num_array(&[from[0], from[1], to[0], to[1]]));
            if ending_draws(*start) || ending_draws(*end) {
                d.set(b"LE".to_vec(), ending_pair(*start, *end));
            }
            border(&mut d);
        }
        Shape::Mark { mark, .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Name".to_vec(), Object::name(mark.name()));
            border(&mut d);
            // Drawn upright for the page as displayed, as a stamp is (#2392).
            let turn = baya_pdf_model::page_at(doc, new.page).map_or(0, |p| p.rotation(doc));
            if matches!(turn, 90 | 180 | 270) {
                d.set(b"PCStampRotate".to_vec(), Object::Int(turn));
            }
        }
        Shape::Stamp { stamp, by, .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Name".to_vec(), Object::name(stamp.name()));
            // Marks the stamp as drawn by Baya PDF: other stamps with standard names keep
            // their own artwork.
            d.set(b"PCStamp".to_vec(), Object::Bool(true));
            if let Some(b) = by {
                d.set(b"PCByLine".to_vec(), PdfString::text(b));
            }
            // The label is drawn for the page as displayed. A later page rotation is a new edit.
            let turn = baya_pdf_model::page_at(doc, new.page).map_or(0, |p| p.rotation(doc));
            if matches!(turn, 90 | 180 | 270) {
                d.set(b"PCStampRotate".to_vec(), Object::Int(turn));
            }
        }
        Shape::TypedSignature { contours, .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Name".to_vec(), Object::name("PCTypedSignature"));
            let list = contours.iter().filter(|c| c.len() > 2).map(|c| point_array(c)).collect();
            d.set(b"PCOutline".to_vec(), Object::Array(list));
        }
        Shape::CustomStamp { name, picture, image, size, line, .. } => {
            let clean: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
            d.set(b"Name".to_vec(), Object::name(&format!("PCCustom{clean}")));
            d.set(b"PCPicture".to_vec(), Object::Ref(*picture));
            d.set(b"PCPictureImage".to_vec(), Object::Bool(*image));
            d.set(b"PCPictureSize".to_vec(), num_array(&[size.0, size.1]));
            let lined = line.as_deref().map(str::trim).filter(|l| !l.is_empty());
            if let Some(l) = lined {
                d.set(b"PCByLine".to_vec(), PdfString::text(l));
            }
            // An image signature's rectangle is in user space; on a turned page its appearance is
            // turned back (see `appearance::build`), so it reads upright as displayed. A stamp
            // with a line is laid out in the displayed box, so it needs the turn too.
            if lined.is_some() || (*image && matches!(clean.as_str(), "Signature" | "Initials")) {
                let turn = baya_pdf_model::page_at(doc, new.page).map_or(0, |p| p.rotation(doc));
                if turn != 0 {
                    d.set(b"PCPictureRotate".to_vec(), Object::Int(turn));
                }
            }
        }
        Shape::Ink { strokes } | Shape::FreehandHighlight { strokes } | Shape::Signature { strokes } => {
            d.set(b"C".to_vec(), rgb(style.color));
            let list = strokes.iter().filter(|s| !s.is_empty()).map(|s| point_array(s)).collect();
            d.set(b"InkList".to_vec(), Object::Array(list));
            if matches!(&new.shape, Shape::FreehandHighlight { .. }) {
                d.set(b"IT".to_vec(), Object::name("FreehandHighlight"));
            }
            border(&mut d);
        }
        Shape::Polygon { vertices, cloud } => {
            d.set(b"C".to_vec(), rgb(style.color));
            if let Some(f) = style.fill {
                d.set(b"IC".to_vec(), rgb(f));
            }
            d.set(b"Vertices".to_vec(), point_array(vertices));
            if *cloud {
                d.set(b"IT".to_vec(), Object::name("PolygonCloud"));
                let mut be = Dict::new();
                be.set(b"S".to_vec(), Object::name("C"));
                be.set(b"I".to_vec(), Object::Int(1));
                d.set(b"BE".to_vec(), Object::Dict(be));
            }
            border(&mut d);
        }
        Shape::PolyLine { vertices, start, end } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Vertices".to_vec(), point_array(vertices));
            if ending_draws(*start) || ending_draws(*end) {
                d.set(b"LE".to_vec(), ending_pair(*start, *end));
            }
            border(&mut d);
        }
        Shape::Caret { .. } => {
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Sy".to_vec(), Object::name("None"));
        }
        Shape::Attachment { icon, file, data, .. } => {
            if file.trim().is_empty() {
                return Err(AnnotError::Invalid("the attached file needs a name".into()));
            }
            d.set(b"C".to_vec(), rgb(style.color));
            d.set(b"Name".to_vec(), Object::name(icon.name()));
            d.set(b"F".to_vec(), Object::Int(FLAG_PRINT | FLAG_NO_ZOOM | FLAG_NO_ROTATE));
            attachment = Some((file.trim(), data.as_slice()));
            if new.contents.is_empty() {
                d.set(b"Contents".to_vec(), PdfString::text(file.trim()));
            }
        }
        Shape::Callout { rect: tb, knee, point, ending, .. } => {
            let tb = normalize(*tb);
            let attach = callout_attach(tb, *knee);
            d.set(b"IT".to_vec(), Object::name("FreeTextCallout"));
            d.set(b"CL".to_vec(), num_array(&[point[0], point[1], knee[0], knee[1], attach[0], attach[1]]));
            d.set(b"LE".to_vec(), Object::name(ending.name()));
            // The text box inside /Rect (§12.5.6.6 /RD).
            d.set(b"RD".to_vec(), num_array(&[tb[0] - rect[0], tb[1] - rect[1], rect[2] - tb[2], rect[3] - tb[3]]));
        }
        _ => {}
    }
    match &new.shape {
        Shape::TextBox { font_size, .. } | Shape::Typewriter { font_size, .. } | Shape::Callout { font_size, .. } => {
            if matches!(new.shape, Shape::Typewriter { .. }) {
                d.set(b"IT".to_vec(), Object::name("FreeTextTypeWriter"));
            }
            let size = if font_size.is_finite() && *font_size > 0.0 { font_size.clamp(1.0, 400.0) } else { 12.0 };
            d.set(b"DA".to_vec(), free_text_da(style.color, style.border_color, size));
            d.set(b"Q".to_vec(), Object::Int(0));
            if let Some(f) = style.fill {
                d.set(b"C".to_vec(), rgb(f));
            }
            border(&mut d);
            rich_text(&mut d);
            if !matches!(new.shape, Shape::Callout { .. }) {
                // The text is laid out for the page as displayed, like a stamp's label.
                let turn = baya_pdf_model::page_at(doc, new.page).map_or(0, |p| p.rotation(doc));
                if matches!(turn, 90 | 180 | 270) {
                    d.set(b"PCTextRotate".to_vec(), Object::Int(turn));
                }
                let rect = fit_thai_ink(rect, turn, &new.contents, size, 2.0 + appearance::border_width(&d));
                // An oval or a circle goes around the text box, its text wrapped as displayed:
                // after `/PCTextRotate`, which swaps the box's sides on a quarter-turned page.
                shape_text_box(&mut d, rect, style.border_shape, style.width);
            }
        }
        _ => {}
    }
    if fill_sign_shape(&new.shape) {
        // Survives a later subject edit, so flatten-on-save still finds the mark.
        d.set(b"PCFillSign".to_vec(), Object::Bool(true));
    }
    // A redaction's overlay text becomes page content when it is applied, where `?` would be there
    // for good: refused before anything is added. A comment's own text is stored as typed and
    // drawn with `?` for what the standard fonts can't draw (marked, see `draw_appearance`).
    if d.name(b"Subtype") == Some(b"Redact")
        && let Some((what, c)) = appearance::undrawable_text(&d)
    {
        return Err(AnnotError::Undrawable(baya_pdf_fonts::undrawable_message(what, c)));
    }
    refuse_undrawable_thai(d.name(b"Subtype") == Some(b"FreeText"), &new.contents)?;
    let built = build_listed_by(doc, &d, page).ok_or_else(|| AnnotError::Unsupported(new.shape.subtype().into()))?;
    if let Some((name, data)) = attachment {
        d.set(b"FS".to_vec(), Object::Ref(attached_file(doc, name, data, meta)));
    }
    let r = add_built(doc, d, built);
    entries.push(Object::Ref(r));
    add_popup(doc, r, popup, entries)?;
    Ok(r)
}

/// A file specification holding `data` as an embedded file stream named `name` (§7.11.4).
fn attached_file(doc: &mut Document, name: &str, data: &[u8], meta: &Meta) -> ObjRef {
    let mut params = Dict::new();
    params.set(b"Size".to_vec(), Object::Int(data.len() as i64));
    if let Some(date) = &meta.date {
        params.set(b"ModDate".to_vec(), PdfString::literal(date.as_bytes()));
    }
    let stream = [
        (b"Type".as_slice(), Some(Object::name("EmbeddedFile"))),
        (b"Subtype", baya_pdf_model::mime_for_name(name).map(Object::name)),
        (b"Params", Some(Object::Dict(params))),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((key.to_vec(), value?)))
    .collect();
    let reference = doc.add(Object::Stream(craft_pdf::cos::Stream::flate(stream, data)));
    let entries: Dict = [b"F".as_slice(), b"UF"].into_iter().map(|key| (key.to_vec(), Object::Ref(reference))).collect();
    let filename = Object::String(PdfString::text(name));
    let file = [(b"Type".as_slice(), Object::name("Filespec")), (b"F", filename.clone()), (b"UF", filename), (b"EF", Object::Dict(entries))]
        .into_iter()
        .map(|(key, value)| (key.to_vec(), value))
        .collect();
    doc.add(Object::Dict(file))
}

/// Text box `tb` (user space; its text upright on a page turned by `turn`), grown down as displayed
/// until the ink of `text`'s Thai (stacked marks above its first line, descenders below its last)
/// fits inside the padding `pad`, as the appearance lays it out at `size`. Other text, and a box
/// tall enough already, keep the box they were given.
fn fit_thai_ink(tb: [f64; 4], turn: i64, text: &str, size: f64, pad: f64) -> [f64; 4] {
    if !text.chars().any(baya_pdf_fonts::shaped_text::is_thai) {
        return tb;
    }
    let mut rect = normalize(tb);
    let quarter = matches!(turn, 90 | 270);
    let x = usize::from(quarter);
    let y = 1 - x;
    let available = rect[x + 2] - rect[x] - pad * 2.0;
    let lines = appearance::wrap(text, size, available.max(1.0));
    let needed = appearance::text_lines_height(&lines, size) + pad * 2.0 + 2.0;
    let extra = needed - (rect[y + 2] - rect[y]);
    if extra.is_finite() && extra > 0.0 {
        if matches!(turn, 90 | 180) {
            rect[y + 2] += extra;
        } else {
            rect[y] -= extra;
        }
        rect
    } else {
        tb
    }
}

fn validate_style(style: &Style) -> Result<(), AnnotError> {
    let mut colors = std::iter::once(style.color).chain(style.border_color).chain(style.fill);
    let mut scalars = [style.opacity, style.width].into_iter().chain(style.fill_opacity).chain(style.text_opacity);
    if colors.all(|color| finite(&color)) && scalars.all(f64::is_finite) { Ok(()) } else { Err(AnnotError::Invalid("invalid style".into())) }
}

fn set_redaction_properties(dict: &mut Dict, style: &Style, quads: &[[f64; 8]], overlay: &str, look: &OverlayLook) {
    dict.set(b"C".to_vec(), rgb(style.color));
    dict.set(b"IC".to_vec(), rgb(style.fill.unwrap_or([0.0, 0.0, 0.0])));
    dict.set(b"QuadPoints".to_vec(), point_array(quads));
    if !overlay.is_empty() {
        dict.set(b"OverlayText".to_vec(), PdfString::text(overlay));
        let [r, g, b] = look.color.map(|x| x.clamp(0.0, 1.0));
        let size = if look.size > 0.0 { look.size.min(400.0) } else { 0.0 };
        dict.set(b"DA".to_vec(), PdfString::literal(format!("{} {} {} rg /{} {} Tf", n(r), n(g), n(b), look.font.resource(), n(size)).into_bytes()));
        dict.set(b"Q".to_vec(), Object::Int(look.align.min(2) as i64));
        if look.repeat {
            dict.set(b"Repeat".to_vec(), Object::Bool(true));
        }
    }
}

fn add_popup(doc: &mut Document, parent: ObjRef, rect: Option<[f64; 4]>, annots: &mut Vec<Object>) -> Result<(), AnnotError> {
    if let Some(rect) = rect {
        let popup = doc.add(Object::Dict(popup_dict(parent, rect, false)));
        doc.update_dict(parent, |dict| dict.set(b"Popup".to_vec(), Object::Ref(popup)))?;
        annots.push(Object::Ref(popup));
    }
    Ok(())
}

pub(crate) fn popup_dict(parent: ObjRef, rect: [f64; 4], open: bool) -> Dict {
    [
        (b"Type".as_slice(), Object::name("Annot")),
        (b"Subtype", Object::name("Popup")),
        (b"Rect", num_array(&rect)),
        (b"Parent", Object::Ref(parent)),
        (b"Open", Object::Bool(open)),
        (b"F", Object::Int(FLAG_PRINT | FLAG_NO_ZOOM | FLAG_NO_ROTATE)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_vec(), value))
    .collect()
}

/// The share of a custom stamp's height its text line takes (the rest is the picture).
pub const CUSTOM_LINE_BAND: f64 = 0.22;

/// A custom stamp line's text height as a share of its band.
pub const CUSTOM_LINE_TEXT: f64 = 0.62;

/// The natural size of a custom stamp whose picture is `picture` points (#1741): with `line`,
/// the band under the picture is added, and the stamp is as wide as the line at its usual size
/// when that is wider than the picture.
pub fn custom_stamp_size(picture: (f64, f64), line: Option<&str>) -> (f64, f64) {
    line.map_or(picture, |caption| {
        let height = picture.1 / (1. - CUSTOM_LINE_BAND);
        let em = height * CUSTOM_LINE_BAND * CUSTOM_LINE_TEXT;
        let needed = 8. + appearance::text_width(caption, em);
        (needed.max(picture.0), height)
    })
}

/// Counterrotate a newly placed picture stamp's appearance into displayed-page axes.
/// The picture may be an image or a PDF page. The normal appearance's transformed bounding
/// box is fitted to `/Rect` by PDF viewers.
pub fn orient_image_stamp(doc: &mut Document, page: usize, index: usize, rotation: i64) -> Result<(), AnnotError> {
    let (c, s) = match rotation {
        90 => (0.0, 1.0),
        180 => (-1.0, 0.0),
        270 => (0.0, -1.0),
        _ => return Ok(()),
    };
    let matrix = [c, s, if s == 0.0 { s } else { -s }, c, 0.0, 0.0];
    let (_, r) = annot_ref(doc, page, index)?;
    let d = annot_dict(doc, r);
    if d.name(b"Subtype") != Some(b"Stamp") || d.get(b"PCPicture").is_none() {
        return Err(AnnotError::Invalid("only a picture stamp can be oriented".into()));
    }
    let normal = d
        .get(b"AP")
        .and_then(|ap| read_value(doc, ap, |ap| ap.as_dict()?.reference(b"N")))
        .ok_or_else(|| AnnotError::Invalid("the stamp has no normal appearance".into()))?;
    let stored = doc.get(normal);
    let Object::Stream(stream) = stored.as_ref() else {
        return Err(AnnotError::Invalid("the stamp's normal appearance is not a stream".into()));
    };
    let mut stream = stream.clone();
    stream.dict.set(b"Matrix".to_vec(), num_array(&matrix));
    doc.set(normal, Object::Stream(stream));
    Ok(())
}
