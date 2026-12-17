//! Appearance streams (§12.5.5) for the comment types Baya PDF creates, execution plan M5.2.
//!
//! [`build`] draws a normal appearance (`/AP /N`) from the annotation dictionary and the
//! objects it points at, so the same code serves new comments and restyled ones. Drawings are in page space with
//! `/BBox = /Rect` (identity matrix), except note icons, which are drawn in a 20 × 20 box.
//! It returns `None` for anything it cannot draw faithfully (unknown line endings, a cloudy
//! callout), so callers never replace an appearance with a worse one. It resolves `/QuadPoints`
//! itself; for the other values, callers that hold the document follow references first
//! (`draw::with_direct_values`).
//!
//! The note icons are Baya PDF's own drawings (clean-room.md and licences.md). Text boxes use a standard text
//! font with WinAnsi encoding: Helvetica, or the face their `/DA` or `/DS` asks for
//! ([`crate::text_style`]), and draw Thai from the craft-fonts Thai face as Type 3 glyphs
//! (`baya_pdf_fonts::shaped_text`, the writer Add text uses); lines break at that face's
//! standard-14 widths and the Thai face's shaped advances (no other font program is bundled).

use std::fmt::Write;

use baya_pdf_fonts::shaped_text;
use baya_pdf_fonts::{first_undrawable, literal, win_ansi, wrap_with};
use craft_pdf::cos::{Dict, ObjRef, Object, PdfString, Stream};

/// The width of `text` at `size` as appearances draw it: Helvetica, with Thai shaped in the Thai
/// face that text boxes draw it with.
pub fn text_width(text: &str, size: f64) -> f64 {
    text_width_in(baya_pdf_fonts::Std14::Helvetica, text, size)
}

/// [`text_width`] in the standard `face` a text box draws its other text in.
pub fn text_width_in(face: baya_pdf_fonts::Std14, text: &str, size: f64) -> f64 {
    shaped_text::thai_width(text, size, |s, size| face.text_width(s, size))
}

/// `text` wrapped `width` wide as [`text_width`] measures it; a Thai mark stays on its letter.
pub fn wrap(text: &str, size: f64, width: f64) -> Vec<String> {
    wrap_with(text, size, width, text_width)
}

/// How far a text box's `lines` reach, in em: above the first baseline (0.9 of the 1.2 em line)
/// and below the last (0.3), or further where Thai stacked marks or descenders reach, so the box
/// is sized to their ink and doesn't clip them.
fn reach(lines: &[String]) -> [f64; 2] {
    let [mut above, mut below] = [0.9_f64, 0.3_f64];
    if let Some(last) = lines.last().and_then(|line| shaped_text::thai_reach(line)) {
        below = below.max(-last[0]);
        if lines.len() == 1 {
            return [above.max(last[1]), below];
        }
    }
    if let Some(first) = lines.first().and_then(|line| shaped_text::thai_reach(line)) {
        above = above.max(first[1]);
    }
    [above, below]
}

/// The height a text box's `lines` take at `size`, inside its padding: 1.2 em a line, and more
/// for Thai that reaches further ([`reach`]).
pub fn text_lines_height(lines: &[String], size: f64) -> f64 {
    let [up, down] = reach(lines);
    lines.len().max(1) as f64 * size * 1.2 + (up - 0.9 + down - 0.3) * size
}

use crate::modify::coordinate as n;
use crate::{Document, NOTE_SIZE, Rgb};

mod symbols;

pub(crate) use symbols::display_stamp;
use symbols::{CAPTION_SIZE, attach_icon, ellipse, line_caption, line_layout, note_icon, stamp};

/// Length of an arrowhead for a line of width `w`.
pub fn arrow_size(w: f64) -> f64 {
    6.0 + 3.0 * w.max(0.0)
}

/// Nominal radius of a cloudy border's bumps for a line of width `w` (intensity 1). ISO 32000-2
/// Table 169 leaves the size open; this is the size Baya PDF's polygon clouds already had, so
/// squares, circles and text boxes match them.
pub fn cloud_radius(w: f64) -> f64 {
    6.0 + 1.5 * w.max(0.0)
}

/// One of the ten `/LE` names (ISO 32000-2 Table 217). Unknown names are not drawn.
pub(crate) fn known_ending(kind: &[u8]) -> bool {
    std::str::from_utf8(kind).ok().and_then(crate::LineEnding::parse).is_some()
}

/// Draw a line ending (`/LE`) at `tip`, for a line arriving from `from`.
///
/// Returns false for an unknown style or a non-finite direction, so the caller keeps the
/// previous appearance instead of writing `NaN`. `None` and a zero-length direction draw nothing.
fn line_end(c: &mut String, kind: &[u8], tip: (f64, f64), from: (f64, f64), w: f64) -> bool {
    use crate::LineEnding::{Butt, Circle, ClosedArrow, Diamond, None as NoEnding, OpenArrow, RClosedArrow, ROpenArrow, Slash, Square};
    let Some(kind) = std::str::from_utf8(kind).ok().and_then(crate::LineEnding::parse) else { return false };
    if kind == NoEnding {
        return true;
    }
    let (dx, dy) = (from.0 - tip.0, from.1 - tip.1);
    let length = dx.hypot(dy);
    let size = arrow_size(w);
    if !length.is_finite() || !size.is_finite() {
        return false;
    }
    if length == 0.0 {
        return true;
    }

    let (u, v) = (dx / length, dy / length);
    let point = |along: f64, across: f64| (tip.0 + u * along - v * across, tip.1 + v * along + u * across);
    let half = size / 2.0;
    let mut path = |vertices: &[(f64, f64)], paint: &str| {
        for (i, &(x, y)) in vertices.iter().enumerate() {
            let _ = write!(c, "{} {} {} ", n(x), n(y), if i == 0 { 'm' } else { 'l' });
        }
        c.push_str(paint);
    };
    match kind {
        OpenArrow | ClosedArrow | ROpenArrow | RClosedArrow => {
            let direction = if matches!(kind, ROpenArrow | RClosedArrow) { -1.0 } else { 1.0 };
            let along = size * direction * 0.866_025_403_784_438_7;
            let paint = if matches!(kind, ClosedArrow | RClosedArrow) { "h B\n" } else { "S\n" };
            path(&[point(along, half * direction), tip, point(along, -half * direction)], paint);
        }
        Square => {
            let _ = writeln!(c, "{} {} {} {} re h B", n(tip.0 - half), n(tip.1 - half), n(size), n(size));
        }
        Circle => {
            c.push_str(&ellipse(tip.0 - half, tip.1 - half, tip.0 + half, tip.1 + half));
            c.push_str("B\n");
        }
        Diamond => path(&[point(half, 0.0), point(0.0, half), point(-half, 0.0), point(0.0, -half)], "h B\n"),
        Butt => path(&[point(0.0, -half), point(0.0, half)], "S\n"),
        Slash => {
            let offset = half * std::f64::consts::FRAC_1_SQRT_2;
            path(&[point(offset, -offset), point(-offset, offset)], "S\n");
        }
        NoEnding => {}
    }
    true
}

/// The cubic Bézier segments (first control point, second control point, end) of a smooth curve
/// through every point of `pts`, from the first: a Catmull-Rom spline, so the curve leaves each
/// point parallel to the chord between its neighbours (an end uses itself as the missing
/// neighbour). Ink is drawn so, as Acrobat draws it, rather than as straight segments. The curve
/// stays within its points and these control points.
pub fn smooth_segments(pts: &[(f64, f64)]) -> Vec<[(f64, f64); 3]> {
    spline(pts.len(), |i| {
        let (x, y) = pts[i];
        [x, y]
    })
    .map(|segment| segment.map(|[x, y]| (x, y)))
    .collect()
}

pub(crate) fn spline(length: usize, point: impl Fn(usize) -> [f64; 2]) -> impl Iterator<Item = [[f64; 2]; 3]> {
    (1..length).map(move |right| {
        let left = right - 1;
        let before = point(left.saturating_sub(1));
        let end = point(right);
        let start = point(left);
        let after = point((right + 1).min(length - 1));
        [
            std::array::from_fn(|axis| start[axis] + (end[axis] - before[axis]) / 6.0),
            std::array::from_fn(|axis| end[axis] - (after[axis] - start[axis]) / 6.0),
            end,
        ]
    })
}

fn cubic_extremes(start: [f64; 2], [c1, c2, end]: [[f64; 2]; 3]) -> impl Iterator<Item = [f64; 2]> {
    (0..2).flat_map(move |axis| {
        let [a, b, c, d] = [start[axis], c1[axis], c2[axis], end[axis]];
        let slope = [b - a, c - b, d - c];
        let (quadratic, linear, constant) = (slope[0] - 2.0 * slope[1] + slope[2], slope[1] - slope[0], slope[0]);
        let roots = if quadratic.abs() < 1e-12 {
            [(-constant / (2.0 * linear)), f64::NAN]
        } else {
            let discriminant = (linear * linear - quadratic * constant).sqrt();
            // The product of the roots is constant / quadratic. Using it avoids
            // cancellation for the root near zero.
            let numerator = -linear - discriminant.copysign(linear);
            [numerator / quadratic, constant / numerator]
        };
        roots.into_iter().filter(|&t| 0.0 < t && t < 1.0).map(move |t| {
            let u = 1.0 - t;
            std::array::from_fn(|i| {
                let first = u * start[i] + t * c1[i];
                let second = u * c1[i] + t * c2[i];
                let third = u * c2[i] + t * end[i];
                u * (u * first + t * second) + t * (u * second + t * third)
            })
        })
    })
}

/// Bumps one cloudy outline draws at most (plus one per edge); past it the bumps grow.
pub(crate) const MAX_CLOUD_BUMPS: usize = 20_000;

/// A cloudy border's intensity (ISO 32000-2 §12.5.4, Table 169: `/BE /I`, "in the range 0 to 2.
/// Default value: 0"), or `None` for no cloud: no `/BE`, a style other than `/C`, or intensity 0,
/// which draws the border plain.
pub(crate) fn cloud_intensity(d: &Dict) -> Option<f64> {
    let border = d.get(b"BE")?.as_dict()?;
    match (border.name(b"S"), border.get(b"I").and_then(Object::as_f64)) {
        (Some(b"C"), Some(value)) if value.is_finite() && value > 0.0 => Some(value.min(2.0)),
        _ => None,
    }
}

/// The bump radius for a cloudy border of width `w` at `intensity` (0–2].
pub(crate) fn cloud_bump(w: f64, intensity: f64) -> f64 {
    cloud_radius(w) * intensity.clamp(0.5, 2.0)
}

/// How far past its outline a cloud with bumps of radius `bump` around an outline `perimeter`
/// long can reach. `cloud_path` rounds each edge to whole bumps, so one may span up to three
/// radii and bulge 1.5 radii; it also grows the radius to keep within its bump budget.
pub(crate) fn cloud_reach(perimeter: f64, bump: f64) -> f64 {
    1.5 * bump.max(perimeter / (2.0 * MAX_CLOUD_BUMPS as f64))
}

/// `/RD` when it is four finite, non-negative numbers (Tables 170 and 180).
fn rd_of(d: &Dict) -> Option<[f64; 4]> {
    numbers::<4>(d, b"RD").filter(|offsets| offsets.iter().all(|&offset| offset >= 0.0))
}

fn less_rd([x0, y0, x1, y1]: [f64; 4], [left, top, right, bottom]: [f64; 4]) -> [f64; 4] {
    [x0 + left, y0 + bottom, x1 - right, y1 - top]
}

fn usable_box(rect: [f64; 4]) -> Option<[f64; 4]> {
    (rect[2] - rect[0] >= 1.0 && rect[3] - rect[1] >= 1.0).then_some(rect)
}

fn rect_less_rd(d: &Dict, rect: [f64; 4]) -> Option<[f64; 4]> {
    usable_box(less_rd(rect, rd_of(d)?))
}

fn cloud_inner(d: &Dict, [x0, y0, x1, y1]: [f64; 4], bump: f64, w: f64) -> Option<[f64; 4]> {
    let perimeter = 2.0 * ((x1 - x0) + (y1 - y0));
    let margin = cloud_reach(perimeter, bump) + w / 2.0;
    let inset = rd_of(d).unwrap_or_default().map(|entry| entry.max(margin));
    usable_box(less_rd([x0, y0, x1, y1], inset))
}

/// Points around the ellipse inscribed in `r`, counter-clockwise, one per bump of radius `bump`
/// (each edge of the outline becomes one bump), for a cloudy circle.
fn ellipse_points(r: [f64; 4], bump: f64) -> Vec<(f64, f64)> {
    let [x0, y0, x1, y1] = r;
    let (cx, cy, rx, ry) = (x0.midpoint(x1), y0.midpoint(y1), (x1 - x0) / 2.0, (y1 - y0) / 2.0);
    let perimeter = std::f64::consts::PI * (3.0 * (rx + ry) - ((3.0 * rx + ry) * (rx + 3.0 * ry)).max(0.0).sqrt());
    let count = (perimeter / (2.0 * bump.max(0.5))).round().clamp(8.0, MAX_CLOUD_BUMPS as f64) as u32;
    let stride = std::f64::consts::TAU / f64::from(count);
    (0..count)
        .map(|i| {
            let (sine, cosine) = (f64::from(i) * stride).sin_cos();
            (cx + rx * cosine, cy + ry * sine)
        })
        .collect()
}

/// A closed cloudy outline through `pts` (§12.5.4 `/BE /S /C`): each edge becomes a row of
/// half-circle bumps of about `r`, bulging outwards.
pub fn cloud_path(pts: &[(f64, f64)], r: f64) -> String {
    let Some(&(x, y)) = pts.first() else { return String::from("h\n") };
    let edges = || pts.iter().copied().zip(pts.iter().copied().cycle().skip(1));
    let (area, perimeter) = edges().fold((0.0, 0.0), |(area, perimeter), ((a, b), (c, d))| {
        // Use coordinates relative to the first vertex to keep winding stable
        // for small clouds far from the origin.
        let cross = (a - x) * (d - y) - (b - y) * (c - x);
        (area + cross, perimeter + (c - a).hypot(d - b))
    });
    if !perimeter.is_finite() {
        return String::new();
    }
    let sign = if area < 0.0 { -1.0 } else { 1.0 };
    let diameter = (r * 2.0).max(perimeter / MAX_CLOUD_BUMPS as f64);
    let mut path = format!("{} {} m\n", n(x), n(y));
    for ((x0, y0), (x1, y1)) in edges() {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let length = dx.hypot(dy);
        if length < 1e-6 {
            continue;
        }
        let count = ((length / diameter).round() as usize).clamp(1, 10_000);
        let scale = 1.0 / count as f64;
        let (nx, ny) = (dy * scale * sign * (2.0 / 3.0), -dx * scale * sign * (2.0 / 3.0));
        let (mut x, mut y) = (x0, y0);
        for i in 1..=count {
            let t = i as f64 * scale;
            let (end_x, end_y) = (x0 + dx * t, y0 + dy * t);
            let _ = writeln!(path, "{} {} {} {} {} {} c", n(x + nx), n(y + ny), n(end_x + nx), n(end_y + ny), n(end_x), n(end_y));
            (x, y) = (end_x, end_y);
        }
    }
    path.push_str("h\n");
    path
}

pub(crate) fn numbers<const N: usize>(dict: &Dict, key: &[u8]) -> Option<[f64; N]> {
    let entries: &[Object; N] = dict.get(key)?.as_array()?.as_slice().try_into().ok()?;
    let mut values = [0.0; N];
    for (output, input) in values.iter_mut().zip(entries) {
        *output = input.as_f64().filter(|number| number.is_finite())?;
    }
    Some(values)
}

fn nums(d: &Dict, key: &[u8]) -> Option<Vec<f64>> {
    d.get(key)?.as_array()?.iter().map(|o| o.as_f64()).collect()
}

/// The usable `/QuadPoints` quads, by the rule redaction apply reads them with
/// ([`baya_pdf_geom::quad_points::usable_quads`]): a malformed or non-finite quad is not drawn (it
/// would write `NaN` into the stream) and the others still are. The array and its entries are
/// resolved first, as the other readers resolve them, so an indirect quad is drawn too. `None`
/// when none is usable.
fn quads(context: &AppearanceContext<'_>) -> Option<Vec<[f64; 8]>> {
    let doc = context.doc;
    let quads = crate::lookup::read_value(doc, context.dict.get(b"QuadPoints")?, |array| {
        let values = array.as_array()?;
        let values = values.iter().map(|value| crate::lookup::read_value(doc, value, Object::as_f64));
        Some(baya_pdf_geom::quad_points::usable_quads(values))
    })?;
    (!quads.is_empty()).then_some(quads)
}

/// `/C`-style colour arrays (ISO 32000-2 Table 166): none (transparent), gray, RGB or CMYK.
/// The entries should all be numbers; a four-entry array with a non-number in it, such as
/// `[1 0 0 null]`, is still read as CMYK with that entry 0, as PDFium, MuPDF and Poppler read it.
/// A reference is not such an entry: it stands for a value this builder can't see (§7.3.10), so
/// the colour is unreadable, as the other colour and number readers here treat one.
pub(crate) fn color(d: &Dict, key: &[u8]) -> Option<Option<Rgb>> {
    d.get(key).map_or(Some(None), read_color)
}

pub(crate) fn read_color(value: &Object) -> Option<Option<Rgb>> {
    match value.as_array()?.as_slice() {
        [] => Some(None),
        [gray] => Some(Some([gray.as_f64()?; 3])),
        [r, g, b] => Some(Some([r.as_f64()?, g.as_f64()?, b.as_f64()?])),
        cmyk @ [_, _, _, _] => {
            if cmyk.iter().any(|c| c.as_ref().is_some()) {
                return None;
            }
            let cover = |index: usize| 1.0 - cmyk[index].as_f64().unwrap_or(0.0);
            let light = cover(3);
            Some(Some([cover(0) * light, cover(1) * light, cover(2) * light]))
        }
        _ => None,
    }
}

fn interior_color(d: &Dict, fallback: Option<Rgb>) -> Option<Rgb> {
    color(d, b"IC").flatten().or(fallback)
}

/// The border width (ISO 32000-2 §12.5.4): `/BS /W` when there is a border style dictionary, which
/// makes `/Border` ignored (Table 166), else the third element of `/Border [hr vr w [dash]]`, read
/// whether or not the optional fourth element, a dash array, follows. 1 when neither says, and
/// when the number given is negative or not finite.
pub(crate) fn border_width(d: &Dict) -> f64 {
    let property = if let Some(style) = d.get(b"BS").and_then(Object::as_dict) {
        style.get(b"W")
    } else {
        d.get(b"Border").and_then(Object::as_array).and_then(|values| values.get(2))
    };
    match property.and_then(Object::as_f64) {
        Some(width) if width.is_finite() && width >= 0.0 => width,
        _ => 1.0,
    }
}

/// Elements a dash array may have before it is drawn solid instead: the lengths are written into
/// the appearance as they are, so a file can't make it arbitrarily large.
const MAX_DASH: usize = 64;

/// A dash array (§8.4.3.6) as drawn: every element finite and non-negative, not all zero (that
/// pattern is invalid) and at most [`MAX_DASH`] long. `None` for anything else, which is drawn solid.
fn dash_array(o: &Object) -> Option<Vec<f64>> {
    let entries = o.as_array()?;
    if !(1..=MAX_DASH).contains(&entries.len()) {
        return None;
    }
    let mut lengths = Vec::with_capacity(entries.len());
    let mut paints = false;
    for entry in entries {
        let length = entry.as_f64()?;
        if !length.is_finite() || length < 0.0 {
            return None;
        }
        paints |= length > 0.0;
        lengths.push(length);
    }
    paints.then_some(lengths)
}

/// Dash pattern operator for a dashed border, if any: `/BS /S /D` with its `/D` (default `[3]`,
/// Table 168), or, without `/BS`, the dash array that may follow the width in `/Border` (Table 166).
fn dash(d: &Dict) -> String {
    let arr = match d.get(b"BS").and_then(Object::as_dict) {
        Some(bs) if bs.name(b"S") != Some(b"D") => return String::new(),
        Some(bs) => match bs.get(b"D") {
            None => Some(vec![3.0]),
            Some(o) => dash_array(o),
        },
        None => d.get(b"Border").and_then(Object::as_array).and_then(|b| b.get(3)).and_then(dash_array),
    };
    let Some(arr) = arr else { return String::new() };
    let mut pattern = String::from("[");
    for (i, length) in arr.into_iter().enumerate() {
        if i > 0 {
            pattern.push(' ');
        }
        let _ = write!(pattern, "{}", n(length));
    }
    pattern.push_str("] 0 d\n");
    pattern
}

fn rg(c: Rgb) -> String {
    format!("{} {} {} rg\n", n(c[0]), n(c[1]), n(c[2]))
}

fn rg_stroke(c: Rgb) -> String {
    format!("{} {} {} RG\n", n(c[0]), n(c[1]), n(c[2]))
}

/// A FreeText's border colour where it has its own: the stroking colour in `/DA` (`RG`, or `G`
/// for grey). `None`: the border takes the text colour.
pub fn da_border(d: &Dict) -> Option<Rgb> {
    read_da(d).stroke
}

#[derive(Default)]
struct DefaultAppearance {
    stroke: Option<Rgb>,
    fill: Option<Rgb>,
    size: Option<f64>,
}

fn read_da(d: &Dict) -> DefaultAppearance {
    let mut appearance = DefaultAppearance::default();
    let Some(string) = d.get(b"DA").and_then(Object::as_string) else { return appearance };
    let text = String::from_utf8_lossy(&string.bytes);
    let mut arguments = [None; 3];
    for token in text.split_whitespace() {
        match token {
            "rg" | "RG" => {
                if let [Some(r), Some(g), Some(b)] = arguments {
                    let color = [r, g, b].map(|f: f64| f.clamp(0.0, 1.0));
                    if token == "RG" {
                        appearance.stroke = Some(color);
                    } else {
                        appearance.fill = Some(color);
                    }
                }
            }
            "g" | "G" => {
                if let Some(gray) = arguments[2] {
                    let color = [gray.clamp(0.0, 1.0); 3];
                    if token == "G" {
                        appearance.stroke = Some(color);
                    } else {
                        appearance.fill = Some(color);
                    }
                }
            }
            "Tf" => {
                if let Some(size) = arguments[2].filter(|n| *n > 0.0) {
                    appearance.size = Some(size.min(400.0));
                }
            }
            _ => {}
        }
        arguments.rotate_left(1);
        arguments[2] = token.parse::<f64>().ok().filter(|number| number.is_finite());
    }
    appearance
}

/// The fill color and text size specified by `/DA`, defaulting to black and 12 points.
pub fn parse_da(d: &Dict) -> (Rgb, f64) {
    let appearance = read_da(d);
    (appearance.fill.unwrap_or([0.0; 3]), appearance.size.unwrap_or(12.0))
}

/// How opaque a comment's parts are drawn, 0–1: its line or border (`/CA`); its fill or
/// background (`/ca`, which PDF 2.0 gives the non-stroking operations; without it, as the line);
/// and a text box's text (`/PCTextOpacity`, Baya PDF's own; without it, as the fill, since text
/// is filled too). A comment with only `/CA` is drawn at that opacity throughout, as before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartOpacity {
    pub line: f64,
    pub fill: f64,
    pub text: f64,
}

/// The parts' opacities of the comment `d` (see [`PartOpacity`]).
pub fn part_opacity(d: &Dict) -> PartOpacity {
    let [line, fill, text] = [b"CA".as_slice(), b"ca", b"PCTextOpacity"].map(|key| {
        let v = d.get(key)?.as_f64()?;
        v.is_finite().then(|| v.clamp(0.0, 1.0))
    });
    let line = line.unwrap_or(1.0);
    let fill = fill.unwrap_or(line);
    PartOpacity { line, fill, text: text.unwrap_or(fill) }
}

/// `/GS0`: the line's opacity for strokes and the fill's for everything filled; `/GS1`, where the
/// text's differs from the fill's: the text's for its glyphs.
fn ext_gstate(parts: PartOpacity, multiply: bool) -> Option<Dict> {
    if parts.line >= 1.0 && parts.fill >= 1.0 && parts.text >= 1.0 && !multiply {
        return None;
    }
    let states = [(b"GS0".as_slice(), parts.fill), (b"GS1", parts.text)];
    Some(
        states
            .into_iter()
            .enumerate()
            .filter_map(|(i, (name, fill))| {
                if i == 1 && fill == parts.fill {
                    return None;
                }
                let mut fields =
                    [(b"Type".to_vec(), Object::name("ExtGState")), (b"CA".to_vec(), Object::Real(parts.line)), (b"ca".to_vec(), Object::Real(fill))]
                        .into_iter()
                        .collect::<Dict>();
                if multiply {
                    fields.set(b"BM".to_vec(), Object::name("Multiply"));
                }
                Some((name.to_vec(), Object::Dict(fields)))
            })
            .collect(),
    )
}

pub(crate) fn form(bbox: [f64; 4], content: &[u8], resources: Dict) -> Stream {
    let dictionary = [
        (b"Type".as_slice(), Object::name("XObject")),
        (b"Subtype", Object::name("Form")),
        (b"FormType", Object::Int(1)),
        (b"BBox", crate::create::num_array(&bbox)),
        (b"Resources", Object::Dict(resources)),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_vec(), value))
    .collect();
    Stream::flate(dictionary, content)
}

/// The `cm` that draws a picture into `at`: an image (its unit square) or a form XObject whose
/// `/Matrix` maps it to `size` points (`None`, or a side that is not positive, draws nothing).
pub(crate) fn picture_place(at: [f64; 4], image: bool, size: Option<(f64, f64)>) -> Option<String> {
    let [left, bottom, right, top] = at;
    let (source_w, source_h) = if image { (1.0, 1.0) } else { size? };
    if !(source_w > 0.0 && source_h > 0.0) {
        return None;
    }
    let (sx, sy) = ((right - left) / source_w, (top - bottom) / source_h);
    [left, bottom, sx, sy].into_iter().all(f64::is_finite).then(|| format!("{} 0 0 {} {} {} cm", n(sx), n(sy), n(left), n(bottom)))
}

/// The page `/Rotate` an image signature's picture is turned back by (`/PCPictureRotate`, written
/// when the signature is added to a turned page): 0, 90, 180 or 270.
pub(crate) fn picture_turn(d: &Dict) -> i64 {
    stored_rotation(d, b"PCPictureRotate")
}

/// The page `/Rotate` a rubber stamp's label is turned back by (`/PCStampRotate`).
fn stamp_turn(d: &Dict) -> i64 {
    stored_rotation(d, b"PCStampRotate")
}

/// The page `/Rotate` a text box's or Fill & Sign text's lines are turned back by
/// (`/PCTextRotate`, written when it is added to a turned page).
pub(crate) fn text_turn(d: &Dict) -> i64 {
    stored_rotation(d, b"PCTextRotate")
}

fn stored_rotation(dict: &Dict, key: &[u8]) -> i64 {
    dict.int(key).map_or(0, |angle| angle.rem_euclid(360) / 90 * 90)
}

/// A FreeText's `/RD`: how far its text box lies inside `/Rect` from the left, bottom, right and
/// top. A distance a hair below 0 (rounding) reads as 0; `None` when one is negative or they can't
/// be read.
pub(crate) fn inset(d: &Dict) -> Option<[f64; 4]> {
    let distances: [f64; 4] = numbers(d, b"RD")?;
    distances.into_iter().all(|offset| offset > -0.001).then(|| distances.map(|offset| offset.max(0.0)))
}

/// The first text [`build`] would draw in the standard fonts (Helvetica, WinAnsiEncoding) that
/// they can't, which would come out as `?`: what it is (for the message) and the character. The
/// text of a text box, callout or Fill & Sign text (whose Thai the Thai face draws, where this
/// build has one), a line's caption, a measurement's label, a
/// dynamic stamp's "By …" line, and a redaction mark's overlay text (drawn when it is applied). `None` when all of
/// it can be drawn.
pub fn undrawable_text(d: &Dict) -> Option<(&'static str, char)> {
    let read = |key: &[u8]| d.get(key).and_then(Object::as_string).map(PdfString::to_text);
    let subtype = d.name(b"Subtype")?;
    if subtype == b"FreeText" {
        return shaped_text::first_undrawable(&read(b"Contents")?).map(|character| ("the comment's text", character));
    }
    let (label, value) = match subtype {
        b"Line" if !d.contains(b"PCMeasureValue") => ("the line's caption", line_caption(d)),
        b"Line" | b"PolyLine" | b"Polygon" => ("the measurement label", read(b"PCMeasureValue")),
        b"Stamp" if d.get(b"PCStamp") == Some(&Object::Bool(true)) || d.contains(b"PCPicture") => ("the stamp's \"By\" line", read(b"PCByLine")),
        b"Redact" => ("the redaction's overlay text", read(b"OverlayText")),
        _ => return None,
    };
    first_undrawable(&value?).map(|character| (label, character))
}

/// `/Font` resources naming `/Helv`: standard Helvetica with WinAnsiEncoding.
pub(crate) fn helvetica_resource() -> Object {
    Object::Dict(font_resources(baya_pdf_fonts::Std14::Helvetica))
}

/// `/Font` resources naming one standard face with WinAnsiEncoding, under the resource name
/// [`crate::text_style::resource_name`] gives it (`/Helv` for Helvetica).
fn font_resources(face: baya_pdf_fonts::Std14) -> Dict {
    let font = [
        (b"Type".as_slice(), Object::name("Font")),
        (b"Subtype", Object::name("Type1")),
        (b"BaseFont", Object::name(face.base_font())),
        (b"Encoding", Object::name("WinAnsiEncoding")),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_vec(), value))
    .collect();
    [(crate::text_style::resource_name(face).as_bytes().to_vec(), Object::Dict(font))].into_iter().collect()
}

/// Where a caret and its paragraph symbol go within `rect`: the box the caret is drawn in, and for
/// `/Sy /P` the symbol's baseline origin and font size (ISO 32000-2 Table 183).
///
/// The caret lies within `/Rect` less `/RD` (left, top, right, bottom), when `/RD` is four finite,
/// non-negative numbers that leave a box; otherwise within `/Rect`. The ¶ sits to the right of the
/// caret, its height a little over half the caret's, in the room `/RD` leaves on the right; when
/// that is too narrow, the caret gives up to half its width and the symbol shrinks to what is left,
/// so both stay inside `/Rect` (the form's `/BBox`).
fn caret_layout(d: &Dict, rect: [f64; 4]) -> ([f64; 4], Option<(f64, f64, f64)>) {
    let mut caret = rect_less_rd(d, rect).unwrap_or(rect);
    if d.name(b"Sy") != Some(b"P") {
        return (caret, None);
    }
    let full = (caret[3] - caret[1]) * 0.6;
    let width_at_one = 0.1 + text_width("¶", 1.0);
    let deficit = full * width_at_one - (rect[2] - caret[2]);
    if deficit > 0.0 {
        caret[2] -= deficit.min((caret[2] - caret[0]) / 2.0);
    }
    let size = full.min((rect[2] - caret[2]) / width_at_one);
    let symbol = (size > 0.0 && size.is_finite()).then(|| (caret[2] + size * 0.1, caret[1] + size * 0.18, size));
    (caret, symbol)
}

#[derive(Clone, Copy)]
struct AppearanceContext<'a> {
    doc: &'a Document,
    dict: &'a Dict,
    subtype: &'a [u8],
    rect: [f64; 4],
    /// A cloudy border's intensity ([`cloud_intensity`]), or `None` for a plain one.
    cloud: Option<f64>,
    /// The line's opacity (`parts.line`).
    opacity: f64,
    parts: PartOpacity,
    stroke: Option<Rgb>,
    width: f64,
}

#[derive(Default)]
struct AppearanceDrawing {
    resources: Dict,
    content: String,
    tail: Vec<u8>,
}

impl AppearanceDrawing {
    /// Initialize an appearance drawing buffer and configure its graphics state for opacity and blend mode.
    fn new(context: &AppearanceContext<'_>) -> Self {
        let multiply = match context.subtype {
            b"Highlight" => true,
            b"Ink" => context.dict.name(b"IT") == Some(b"FreehandHighlight"),
            _ => false,
        };
        match ext_gstate(context.parts, multiply) {
            Some(states) => Self {
                resources: [(b"ExtGState".to_vec(), Object::Dict(states))].into_iter().collect(),
                content: "/GS0 gs\n".into(),
                tail: Vec::new(),
            },
            None => Self::default(),
        }
    }
}

/// Draw the normal appearance of an annotation, or `None` if this subtype/variant isn't supported.
/// Text the standard fonts can't draw comes out as `?`: [`undrawable_text`] says which, and
/// [`crate::set_appearance`] marks the annotation with it (`baya_pdf_fonts::UNDRAWN_MARK`).
pub fn build(doc: &Document, d: &Dict) -> Option<Stream> {
    build_on_page(doc, d, None)
}

/// [`build`] for an annotation on a page whose visible region is `page` (`Page::crop` in
/// baya-pdf-model): a text markup, line, polyline, polygon or ink annotation whose points reach
/// past its `/Rect` is drawn through them as far as the page shows ([`point_reach`]), and its
/// appearance's `/BBox` says how far ([`widened_rect`]). Without a page it is drawn within `/Rect`.
pub(crate) fn build_on_page(doc: &Document, d: &Dict, page: Option<[f64; 4]>) -> Option<Stream> {
    let context = appearance_context(doc, d, page)?;
    let mut drawing = AppearanceDrawing::new(&context);
    let render = match context.subtype {
        b"Text" | b"FileAttachment" => return Some(draw_icon(&context, drawing)),
        b"Stamp" => return draw_stamp(&context, drawing),
        b"FreeText" => return draw_free_text(&context, drawing, crate::text_style::dr_face(doc, d)),
        b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" => draw_markup,
        b"Redact" => draw_redaction,
        b"Square" | b"Circle" => draw_box,
        b"Line" => draw_line,
        b"Polygon" | b"PolyLine" => draw_polygon,
        b"Caret" => draw_caret,
        b"Ink" => draw_ink,
        _ => return None,
    };
    render(&context, &mut drawing)?;
    Some(finish_appearance(&context, drawing))
}

fn appearance_context<'a>(doc: &'a Document, d: &'a Dict, page: Option<[f64; 4]>) -> Option<AppearanceContext<'a>> {
    // Imported measurement appearances may include leaders, captions and formatting that
    // this builder cannot reproduce. Preserve them rather than silently losing detail.
    if d.contains(b"Measure") && !d.contains(b"PCMeasureValue") {
        return None;
    }
    let subtype = d.name(b"Subtype")?;
    // A number too long for a double reads as infinite, and two near its limit are an infinite
    // width apart: nothing is drawn rather than "inf" written into the appearance (review on #4195).
    let rect = normalised_rect(d).filter(|r| r.iter().all(|x| x.is_finite()) && (r[2] - r[0]).is_finite() && (r[3] - r[1]).is_finite())?;
    let rect = page.and_then(|page| point_reach(doc, d, rect, page)).unwrap_or(rect);
    // Cloudy borders (§12.5.4, Table 169) apply to squares, circles, polygons and text boxes.
    let cloud = cloud_intensity(d);
    if cloud.is_some() && !matches!(subtype, b"Square" | b"Circle" | b"Polygon" | b"FreeText") {
        return None;
    }
    let parts = part_opacity(d);
    Some(AppearanceContext { doc, dict: d, subtype, rect, cloud, opacity: parts.line, parts, stroke: color(d, b"C")?, width: border_width(d) })
}

/// `/Rect` as lower-left and upper-right corners (a rectangle may be written with either pair of
/// opposite corners, ISO 32000-2 §7.9.5); `None` unless it is four numbers.
fn normalised_rect(d: &Dict) -> Option<[f64; 4]> {
    Some(crate::create::normalize(numbers(d, b"Rect")?))
}

/// The subtypes drawn through points of their own rather than within `/Rect`: text markup over
/// its `/QuadPoints` (ISO 32000-2 §12.5.6.10), lines along `/L` (§12.5.6.7), polygons and
/// polylines through `/Vertices` (§12.5.6.9) and ink through `/InkList` (§12.5.6.13).
pub(crate) fn is_drawn_from_points(d: &Dict) -> bool {
    matches!(d.name(b"Subtype"), Some(b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" | b"Line" | b"PolyLine" | b"Polygon" | b"Ink"))
}

/// At most this many quadrilaterals widen a text markup's box ([`point_reach`]). Each takes in a
/// word or a group of contiguous words (ISO 32000-2 Table 182), usually a line, so even written
/// word by word a markup over a whole dense page stays well below it; a larger one is drawn
/// within its `/Rect`, as before the box was widened.
pub(crate) const MAX_MARKUP_QUADS: usize = 10_000;

/// At most this many points widen a line's, polyline's, polygon's or ink annotation's box
/// ([`point_reach`]): as many as [`MAX_MARKUP_QUADS`] quadrilaterals have. A larger one is drawn
/// within its `/Rect`.
pub(crate) const MAX_REACH_POINTS: usize = 4 * MAX_MARKUP_QUADS;

/// The points `d` is drawn through, as `x y` pairs, and how far its strokes reach past them:
/// half the border width, and for a line ending (`/LE`) or a cloudy border (§12.5.4) the size
/// they are drawn at. `None` for other subtypes, more points than the caps allow, and points that
/// aren't all finite numbers.
fn drawn_bounds(doc: &Document, d: &Dict) -> Option<([f64; 4], f64)> {
    let mut extent = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut include = |[x, y]: [f64; 2]| {
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        extent = [extent[0].min(x), extent[1].min(y), extent[2].max(x), extent[3].max(y)];
        Some(())
    };
    let w = border_width(d);
    let has_ending = || d.get(b"LE").and_then(Object::as_array).is_some_and(|e| e.iter().any(|e| e.as_name().is_some_and(|e| e != b"None")));
    let margin = match d.name(b"Subtype")? {
        subtype @ (b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly") => {
            // The quads `draw_markup` draws (`quads`: resolved, malformed ones skipped), counted
            // before the numbers are read.
            let array = doc.resolve(d.get(b"QuadPoints")?);
            let entries = array.as_array()?;
            if entries.len() / 8 > MAX_MARKUP_QUADS {
                return None;
            }
            let quads = baya_pdf_geom::quad_points::usable_quads(entries.iter().map(|x| doc.resolve(x).as_f64()));
            if quads.is_empty() {
                return None;
            }
            // How far each quad's stroke reaches past it: half the line's width, and a squiggle's
            // peaks above a quad lower than they are (`draw_markup`).
            let margin = quads.iter().map(|q| markup_overreach(subtype, (q[0] - q[4]).hypot(q[1] - q[5]))).fold(0.0, f64::max);
            for quad in quads {
                for &point in quad.as_chunks::<2>().0 {
                    include(point)?;
                }
            }
            margin
        }
        b"Ink" => {
            let strokes = d.get(b"InkList")?.as_array()?;
            let count = strokes.iter().try_fold(0usize, |sum, s| sum.checked_add(s.as_array()?.len()))?;
            if count / 2 > MAX_REACH_POINTS {
                return None;
            }
            for s in strokes {
                let points = ink_points(s)?;
                for &point in &points {
                    include(point)?;
                }
                for (i, segment) in spline(points.len(), |i| points[i]).enumerate().filter(|_| points.len() > 2) {
                    for point in cubic_extremes(points[i], segment) {
                        include(point)?;
                    }
                }
            }
            w / 2.0
        }
        subtype @ (b"PolyLine" | b"Polygon") => {
            let vertices = d.get(b"Vertices")?.as_array()?;
            if vertices.len() < 4 || vertices.len() % 2 != 0 || vertices.len() / 2 > MAX_REACH_POINTS {
                return None;
            }
            let mut first = None;
            let mut previous: Option<[f64; 2]> = None;
            let mut perimeter = 0.0;
            for pair in vertices.as_chunks::<2>().0 {
                let point = [pair[0].as_f64()?, pair[1].as_f64()?];
                include(point)?;
                if let Some(old) = previous.replace(point) {
                    perimeter += (old[0] - point[0]).hypot(old[1] - point[1]);
                }
                first.get_or_insert(point);
            }
            let reach = match (subtype, cloud_intensity(d)) {
                (b"Polygon", Some(intensity)) => {
                    let (start, end) = (first?, previous?);
                    perimeter += (start[0] - end[0]).hypot(start[1] - end[1]);
                    cloud_reach(if perimeter.is_finite() { perimeter } else { 0.0 }, cloud_bump(w, intensity))
                }
                (b"PolyLine", _) if has_ending() => arrow_size(w),
                _ => 0.0,
            };
            w / 2.0 + reach
        }
        b"Line" => {
            let [x0, y0, x1, y1] = <[f64; 4]>::try_from(nums(d, b"L")?).ok()?;
            if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
                return None;
            }
            // Leader lines move the line off `/L` (§12.5.6.7, Table 178).
            let layout = line_layout(d, [(x0, y0), (x1, y1)], w);
            include([x0, y0])?;
            include([x1, y1])?;
            for (x, y) in layout.line.iter().chain(layout.leaders.iter().flatten()).chain(layout.tick.iter().flatten()) {
                include([*x, *y])?;
            }
            // The caption's box: its width along the text matrix, from the descender to the
            // cap height and a little over (Helvetica, as `draw_line` sets it).
            if let Some((text, m)) = &layout.caption {
                let width = text_width(text, CAPTION_SIZE);
                for (x, y) in [(0.0, -0.25), (width, -0.25), (0.0, 1.0), (width, 1.0)].map(|(x, y)| (x, y * CAPTION_SIZE)) {
                    include([m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]])?;
                }
            }
            w / 2.0 + if has_ending() { arrow_size(w) } else { 0.0 }
        }
        _ => return None,
    };
    (extent[0].is_finite() && margin.is_finite()).then_some((extent, margin))
}

/// An annotation's `/Rect` (normalised, `rect`) grown to take in the points it is drawn through
/// ([`drawn_bounds`]) where they reach past it, as far as the page's visible region `page` goes;
/// `None` when they don't, aren't usable or number more than the caps allow, and for subtypes
/// drawn within `/Rect` ([`is_drawn_from_points`]). The points are what the annotation draws (ISO
/// 32000-2 Table 182 `/QuadPoints`, Table 178 `/L`, Table 181 `/Vertices`, Table 185 `/InkList`),
/// and the appearance is mapped onto `/Rect` (§12.5.5), so a `/Rect` that leaves them out would
/// cut off what is drawn: a highlight or ink stroke whose `/Rect` lies beside it drew nothing.
/// Once a point is outside, the box takes in the strokes' width and line endings too. Nothing
/// outside the crop box is shown or printed (§14.11.2), so the box grows no further than it; it
/// never shrinks `rect`, and a `/Rect` that holds every point is kept as it is.
fn point_reach(doc: &Document, d: &Dict, rect: [f64; 4], page: [f64; 4]) -> Option<[f64; 4]> {
    if !rect.iter().all(|v| v.is_finite()) {
        return None;
    }
    let (reach, margin) = drawn_bounds(doc, d)?;
    let clip = |b: [f64; 4]| [b[0].max(page[0]), b[1].max(page[1]), b[2].min(page[2]), b[3].min(page[3])];
    let shown = clip(reach);
    // Strokes wholly off the page widen nothing. Points `/Rect` already holds don't either, and
    // points off the page whose strokes reach onto it only as far as `/Rect` holds.
    let stroked = clip([reach[0] - margin, reach[1] - margin, reach[2] + margin, reach[3] + margin]);
    if stroked[0] > stroked[2] || stroked[1] > stroked[3] {
        return None;
    }
    let inside = |b: [f64; 4]| rect[0] <= b[0] && rect[1] <= b[1] && b[2] <= rect[2] && b[3] <= rect[3];
    let on_page = shown[0] <= shown[2] && shown[1] <= shown[3];
    if inside(if on_page { shown } else { stroked }) {
        return None;
    }
    let reach = stroked;
    let out = [rect[0].min(reach[0]), rect[1].min(reach[1]), rect[2].max(reach[2]), rect[3].max(reach[3])];
    // A `/Rect` of its own can still be too wide for a width or height (`-1e308` to `1e308`).
    let usable = (out[2] - out[0]).is_finite() && (out[3] - out[1]).is_finite();
    (usable && out != rect).then_some(out)
}

/// The `/Rect` an annotation takes with its built appearance `stream`: the appearance's `/BBox`
/// where [`point_reach`] widened it past `/Rect`, as the appearance is mapped onto `/Rect`
/// (§12.5.5); `None` (keep `/Rect`) otherwise and for subtypes drawn within `/Rect`.
pub(crate) fn widened_rect(d: &Dict, stream: &Stream) -> Option<[f64; 4]> {
    let source = is_drawn_from_points(d).then(|| normalised_rect(d)).flatten()?;
    let painted = numbers(&stream.dict, b"BBox")?;
    (painted != source).then_some(painted)
}

fn finish_appearance(context: &AppearanceContext<'_>, mut drawing: AppearanceDrawing) -> Stream {
    // Baya PDF measurement captions are kept separate from the comment's free-form text.
    // A restyle regenerates the path and its value together.
    let mut output = drawing.content.into_bytes();
    output.append(&mut drawing.tail);
    let value = matches!(context.subtype, b"Line" | b"PolyLine" | b"Polygon")
        .then(|| context.dict.get(b"PCMeasureValue").and_then(Object::as_string))
        .flatten()
        .filter(|value| value.bytes.len() <= 1_026)
        .map(PdfString::to_text)
        .filter(|value| value.chars().take(257).count() <= 256);
    if let Some(value) = value {
        let size = 10.0;
        let [left, _, right, top] = context.rect;
        let x = left.midpoint(right) - text_width(&value, size) / 2.0;
        let color = context.stroke.unwrap_or([0.0, 0.47, 0.84]);
        output.extend(format!("{}BT /Helv {} Tf {} {} Td ", rg(color), n(size), n(x), n(top - 12.0)).bytes());
        output.extend(literal(&win_ansi(&value)));
        output.extend_from_slice(b" Tj ET\n");
        drawing.resources.set(b"Font".to_vec(), helvetica_resource());
    }
    form(context.rect, &output, drawing.resources)
}

/// The line width of an underline or strike-out over a quad `h` high.
fn markup_line_width(h: f64) -> f64 {
    (h * 0.07).clamp(0.5, 3.0)
}

/// A squiggle's line width and amplitude over a quad `h` high: its peaks stand twice the
/// amplitude above the quad's bottom edge.
fn squiggle(h: f64) -> (f64, f64) {
    ((h * 0.05).clamp(0.5, 2.0), (h * 0.06).max(0.75))
}

/// How far a text markup of `subtype` drawn over a quad `h` high reaches past the quad: half its
/// line's width, and for a squiggle, how far its peaks stand above a quad lower than they are.
fn markup_overreach(subtype: &[u8], h: f64) -> f64 {
    let (pen, overflow) = match subtype {
        b"Squiggly" => {
            let (width, wave) = squiggle(h);
            (width, (2. * wave - h).max(0.))
        }
        b"Underline" | b"StrikeOut" => (markup_line_width(h), 0.),
        _ => return 0.,
    };
    overflow + 0.5 * pen
}

/// Zigzag vertices one squiggly underline's appearance draws in all: past it the zigzag is coarser
/// (about 5 MB of content stream at most).
const MAX_SQUIGGLY_VERTICES: usize = 200_000;

fn draw_markup(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let color = context.stroke?;
    let quads = quads(context)?;
    let wave = !matches!(context.subtype, b"Highlight" | b"Underline" | b"StrikeOut");
    if context.subtype == b"Squiggly" && quads.len() > MAX_SQUIGGLY_VERTICES / 3 {
        return None;
    }
    let mut spare = MAX_SQUIGGLY_VERTICES.saturating_sub(3usize.saturating_mul(quads.len()));
    let fill = (!wave && context.subtype == b"Highlight").then(|| rg(color));
    let stroke = fill.is_none().then(|| rg_stroke(color));
    let content = &mut drawing.content;
    for quad in quads.iter() {
        let [a, b, c, d, e, f, g, h] = *quad;
        let top_left = (a, b);
        let top_right = (c, d);
        let bottom_left = (e, f);
        let bottom_right = (g, h);
        let rise = (a - e, b - f);
        let height = rise.0.hypot(rise.1);
        if let Some(fill) = &fill {
            content.push_str(fill);
            let _ = writeln!(content, "{} {} m {} {} l {} {} l {} {} l h f", n(a), n(b), n(c), n(d), n(g), n(h), n(e), n(f));
            continue;
        }
        let pen = stroke.as_deref().unwrap_or_default();
        if wave {
            let (width, amplitude) = squiggle(height);
            let base = (g - e, h - f);
            let ideal = ((base.0.hypot(base.1) / (height / 4.0).max(1.5)).ceil() as usize).clamp(2, 10_000);
            let extra = (ideal - 2).min(spare);
            spare -= extra;
            let steps = extra + 2;
            let normal = if height > 0.0 { (rise.0 / height, rise.1 / height) } else { (0.0, 1.0) };
            let _ = writeln!(content, "{pen}{} w 1 j", n(width));
            for i in 0..=steps {
                let position = i as f64 / steps as f64;
                let raise = if i % 2 == 0 { amplitude * 2.0 } else { 0.0 };
                let point = (e + base.0 * position + normal.0 * raise, f + base.1 * position + normal.1 * raise);
                let op = if i == 0 { "m" } else { "l" };
                let _ = writeln!(content, "{} {} {op}", n(point.0), n(point.1));
            }
            content.push_str("S\n");
        } else {
            let slice = if context.subtype == b"Underline" { 0.08 } else { 0.42 };
            let at = |low: (f64, f64), high: (f64, f64)| (low.0 + (high.0 - low.0) * slice, low.1 + (high.1 - low.1) * slice);
            let left = at(bottom_left, top_left);
            let right = at(bottom_right, top_right);
            let _ = writeln!(content, "{pen}{} w\n{} {} m {} {} l S", n(markup_line_width(height)), n(left.0), n(left.1), n(right.0), n(right.1));
        }
    }
    Some(())
}

fn draw_redaction(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let outline = numbers::<3>(context.dict, b"OC").map(|color| color.map(|component| component.clamp(0.0, 1.0)));
    let mut shapes = Vec::new();
    let color = if context.dict.contains(b"QuadPoints") {
        shapes = quads(context)?;
        outline.or(context.stroke).unwrap_or([0.89, 0.13, 0.13])
    } else {
        let [x0, y0, x1, y1] = context.rect;
        shapes.push(crate::rect_quad([x0 + 0.5, y0 + 0.5, x1 - 0.5, y1 - 0.5]));
        outline?
    };
    let c = &mut drawing.content;
    let _ = writeln!(c, "{}1 w", rg_stroke(color));
    for [a, b, e, f, g, h, i, j] in shapes {
        let _ = writeln!(c, "{} {} m {} {} l {} {} l {} {} l h S", n(a), n(b), n(e), n(f), n(i), n(j), n(g), n(h));
    }
    Some(())
}

fn draw_box(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let fill = interior_color(context.dict, None);
    if fill.is_none() && context.stroke.is_none() {
        return Some(());
    }
    let square = context.subtype == b"Square";
    let line = context.width;
    let content = &mut drawing.content;
    if let Some(fill) = fill {
        content.push_str(&rg(fill));
    }
    if let Some(stroke) = context.stroke {
        let _ = writeln!(content, "{}{} w", rg_stroke(stroke), n(line));
        content.push_str(&dash(context.dict));
    }
    if let Some(cloud) = context.cloud {
        let radius = cloud_bump(line, cloud);
        let frame = cloud_inner(context.dict, context.rect, radius, line)?;
        let corners = |[left, bottom, right, top]: [f64; 4]| vec![(left, bottom), (right, bottom), (right, top), (left, top)];
        let boundary = if square { corners(frame) } else { ellipse_points(frame, radius) };
        content.push_str("1 j\n");
        content.push_str(&cloud_path(&boundary, radius));
    } else {
        let [left, bottom, right, top] = rect_less_rd(context.dict, context.rect).unwrap_or(context.rect);
        let pad = line * 0.5;
        let (x0, y0, x1, y1) = (left + pad, bottom + pad, right - pad, top - pad);
        if square {
            let _ = writeln!(content, "{} {} {} {} re", n(x0), n(y0), n(x1 - x0), n(y1 - y0));
        } else {
            content.push_str(&ellipse(x0, y0, x1, y1));
        }
    }
    content.push_str(paint(fill.is_some(), line > 0.0 && context.stroke.is_some()));
    Some(())
}

fn endings(dict: &Dict) -> Option<[&[u8]; 2]> {
    match dict.get(b"LE") {
        None => Some([b"None", b"None"]),
        Some(value) => {
            let [start, end] = value.as_array()?.as_slice() else { return None };
            let names = [start.as_name()?, end.as_name()?];
            names.iter().all(|name| known_ending(name)).then_some(names)
        }
    }
}

fn paint(fill: bool, stroke: bool) -> &'static str {
    match (fill, stroke) {
        (true, true) => "B\n",
        (true, false) => "f\n",
        (false, true) => "S\n",
        (false, false) => "n\n",
    }
}

fn straight_path(c: &mut String, points: impl IntoIterator<Item = (f64, f64)>) {
    for (i, (x, y)) in points.into_iter().enumerate() {
        let _ = writeln!(c, "{} {} {}", n(x), n(y), if i == 0 { 'm' } else { 'l' });
    }
}

fn draw_line(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let d = context.dict;
    let stroke = context.stroke;
    let w = context.width;
    let c = &mut drawing.content;
    let res = &mut drawing.resources;
    let tail = &mut drawing.tail;
    let [x0, y0, x1, y1] = numbers(d, b"L")?;
    let col = stroke?;
    let ends = endings(d)?;
    let fill = interior_color(d, Some(col)).unwrap_or(col);
    let layout = line_layout(d, [(x0, y0), (x1, y1)], w);
    let [p, q] = layout.line;
    c.push_str(&format!("{}{}{} w 1 J 1 j\n{}", rg_stroke(col), rg(fill), n(w), dash(d)));
    for [s, e] in layout.leaders.iter().chain(&layout.strokes).chain(&layout.tick) {
        c.push_str(&format!("{} {} m {} {} l S\n", n(s.0), n(s.1), n(e.0), n(e.1)));
    }
    c.push_str("[] 0 d\n");
    for (end, (tip, from)) in ends.iter().zip([(p, q), (q, p)]) {
        if !line_end(c, end, tip, from, w) {
            return None;
        }
    }
    if let Some((text, m)) = layout.caption {
        // The caption is black, in the standard font the measurement label uses.
        tail.extend(
            format!("q 0 g BT /Helv {} Tf {} {} {} {} {} {} Tm ", n(CAPTION_SIZE), n(m[0]), n(m[1]), n(m[2]), n(m[3]), n(m[4]), n(m[5])).bytes(),
        );
        // WinAnsi bytes go into the stream as-is, not through UTF-8.
        tail.extend(literal(&win_ansi(&text)));
        tail.extend_from_slice(b" Tj ET Q\n");
        res.set(b"Font".to_vec(), helvetica_resource());
    }
    Some(())
}

fn draw_polygon(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let d = context.dict;
    let subtype = context.subtype;
    let stroke = context.stroke;
    let w = context.width;
    let c = &mut drawing.content;
    let entries = d.get(b"Vertices")?.as_array()?;
    let (pairs, remainder) = entries.as_chunks::<2>();
    if pairs.len() < 2 || !remainder.is_empty() {
        return None;
    }
    let points: Vec<_> = pairs
        .iter()
        .map(|pair| {
            let (x, y) = (pair[0].as_f64()?, pair[1].as_f64()?);
            (x.is_finite() && y.is_finite()).then_some((x, y))
        })
        .collect::<Option<_>>()?;
    let col = stroke;
    let closed = subtype == b"Polygon";
    let fill = closed.then(|| interior_color(d, None)).flatten();
    let ends = if !closed && d.contains(b"LE") { Some(endings(d)?) } else { None };
    if let Some(f) = fill {
        c.push_str(&rg(f));
    }
    if let Some(s) = col {
        c.push_str(&format!("{}{} w 1 J 1 j\n{}", rg_stroke(s), n(w), dash(d)));
    }
    if let Some(intensity) = context.cloud {
        c.push_str(&cloud_path(&points, cloud_bump(w, intensity)));
    } else {
        straight_path(c, points.iter().copied());
        if closed {
            c.push_str("h\n");
        }
    }
    c.push_str(paint(fill.is_some(), col.is_some() && w > 0.0));
    if let Some([start, end]) = ends {
        let col = col?;
        let [tip0, from0, ..] = points.as_slice() else { return None };
        let [.., from1, tip1] = points.as_slice() else { return None };
        let fill = interior_color(d, Some(col)).unwrap_or(col);
        c.push_str(&format!("[] 0 d\n{}", rg(fill)));
        if !line_end(c, start, *tip0, *from0, w) || !line_end(c, end, *tip1, *from1, w) {
            return None;
        }
    }
    Some(())
}

fn draw_caret(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let (caret, symbol) = caret_layout(context.dict, context.rect);
    let [left, bottom, right, top] = caret;
    let centre = left.midpoint(right);
    let height = top - bottom;
    let inset = (right - left) * 0.1;
    let waist = bottom + height * 0.2;
    let high = top - height * 0.25;
    let color = context.stroke.unwrap_or([0.0, 0.47, 0.84]);
    let c = &mut drawing.content;
    let _ = write!(c, "{}{} {} m ", rg(color), n(left), n(bottom));
    for [(a, b), (d, e), (x, y)] in
        [[(centre - inset, waist), (centre, high), (centre, top)], [(centre, high), (centre + inset, waist), (right, bottom)]]
    {
        let _ = write!(c, "{} {} {} {} {} {} c ", n(a), n(b), n(d), n(e), n(x), n(y));
    }
    c.push_str("h f\n");
    if let Some((x, y, size)) = symbol {
        // `/Sy /P`: a new paragraph symbol beside the caret (Table 183), in its colour.
        // 0xB6 is the symbol in WinAnsiEncoding.
        drawing.tail.extend(format!("BT /Helv {} Tf {} {} Td (", n(size), n(x), n(y)).bytes());
        drawing.tail.push(0xB6);
        drawing.tail.extend_from_slice(b") Tj ET\n");
        drawing.resources.set(b"Font".to_vec(), helvetica_resource());
    }
    Some(())
}

pub(crate) fn ink_points(stroke: &Object) -> Option<Vec<[f64; 2]>> {
    let (pairs, remainder) = stroke.as_array()?.as_chunks::<2>();
    if let Some(last) = remainder.first() {
        last.as_f64()?;
    }
    pairs
        .iter()
        .map(|pair| {
            let point = [pair[0].as_f64()?, pair[1].as_f64()?];
            point.iter().all(|x| x.is_finite()).then_some(point)
        })
        .collect()
}

fn draw_ink(context: &AppearanceContext<'_>, drawing: &mut AppearanceDrawing) -> Option<()> {
    let d = context.dict;
    let stroke = context.stroke;
    let w = context.width;
    let c = &mut drawing.content;
    let col = stroke?;
    let list = d.get(b"InkList")?.as_array()?;
    // `/BS` gives an ink stroke its width and dash pattern (Table 182).
    c.push_str(&format!("{}{} w 1 J 1 j\n{}", rg_stroke(col), n(w), dash(d)));
    for stroke in list {
        let points = ink_points(stroke)?;
        let Some(&[x, y]) = points.first() else { continue };
        let _ = writeln!(c, "{} {} m", n(x), n(y));
        match points.as_slice() {
            [_] => {
                let _ = writeln!(c, "{} {} l", n(x + 0.01), n(y));
            }
            [_, [x, y]] => {
                let _ = writeln!(c, "{} {} l", n(*x), n(*y));
            }
            _ => {
                for [[a, b], [d, e], [x, y]] in spline(points.len(), |i| points[i]) {
                    let _ = writeln!(c, "{} {} {} {} {} {} c", n(a), n(b), n(d), n(e), n(x), n(y));
                }
            }
        }
        c.push_str("S\n");
    }
    Some(())
}

fn draw_stamp(context: &AppearanceContext<'_>, drawing: AppearanceDrawing) -> Option<Stream> {
    let AppearanceDrawing { resources, mut content, .. } = drawing;
    let source = context.dict;
    let ink = context.stroke.unwrap_or_default();
    if let Some(outline) = source.get(b"PCOutline").and_then(Object::as_array) {
        content.push_str(&rg(ink));
        signature_contours(&mut content, context.rect, outline);
        return Some(form(context.rect, content.as_bytes(), resources));
    }
    if let Some(picture) = source.reference(b"PCPicture") {
        return picture_stamp(context, picture, content, resources);
    }
    let name = source.name(b"Name")?;
    let (bounds, rotation) = drawing_frame(context.rect, stamp_turn(source))?;
    let mut result = if let Some(mark) = crate::FillMark::from_name(name) {
        paint_mark(&mut content, mark, ink, bounds);
        form(bounds, content.as_bytes(), resources)
    } else {
        // Leave artwork made by other editors untouched.
        if !matches!(source.get(b"PCStamp"), Some(Object::Bool(true))) {
            return None;
        }
        let kind = crate::StampKind::from_name(name)?;
        let caption = source.get(b"PCByLine").and_then(Object::as_string).map(PdfString::to_text);
        let prompt = kind.group() == crate::StampGroup::SignHere;
        let color = context.stroke.unwrap_or_else(|| kind.color());
        stamp(kind.label(), prompt, bounds, color, caption.as_deref(), context.opacity, resources)
    };
    if let Some(transform) = rotation {
        result.dict.set(b"Matrix".to_vec(), crate::create::num_array(&transform));
    }
    Some(result)
}

fn signature_contours(output: &mut String, [left, bottom, right, top]: [f64; 4], contours: &[Object]) {
    let (width, height) = (right - left, top - bottom);
    for points in contours.iter().filter_map(Object::as_array) {
        let mut values = points.iter().filter_map(Object::as_f64);
        let mut count = 0;
        while let (Some(x), Some(y)) = (values.next(), values.next()) {
            let op = if count == 0 { 'm' } else { 'l' };
            let _ = writeln!(output, "{} {} {op}", n(left + width * x), n(bottom + height * y));
            count += 1;
        }
        if count >= 3 {
            output.push_str("h\n");
        }
    }
    output.push_str("f\n");
}

fn paint_mark(output: &mut String, mark: crate::FillMark, color: Rgb, bounds: [f64; 4]) {
    use crate::FillMark;
    let [left, bottom, right, top] = bounds;
    let height = top - bottom;
    let side = height.min(right - left);
    if mark == FillMark::Dot {
        let x = left + (right - left) * 0.5;
        let y = bottom + height * 0.5;
        let radius = side * 0.3;
        output.push_str(&rg(color));
        output.push_str(&ellipse(x - radius, y - radius, x + radius, y + radius));
        output.push_str("f\n");
        return;
    }
    let width = if mark == FillMark::Line { height.clamp(0.5, 2.0) } else { side * 0.12 };
    let join = if mark == FillMark::Check { " 1 j" } else { "" };
    let _ = writeln!(output, "{}{} w 1 J{join}", rg_stroke(color), n(width));
    for stroke in mark.strokes(bounds) {
        let mut op = 'm';
        for [x, y] in stroke {
            let _ = write!(output, "{} {} {op} ", n(x), n(y));
            op = 'l';
        }
    }
    output.push_str("S\n");
}

fn picture_stamp(context: &AppearanceContext<'_>, picture: ObjRef, mut content: String, mut resources: Dict) -> Option<Stream> {
    let dictionary = context.dict;
    let image = matches!(dictionary.get(b"PCPictureImage"), Some(Object::Bool(true)));
    let source = nums(dictionary, b"PCPictureSize").and_then(|size| match size.as_slice() {
        [width, height] if *width > 0.0 && *height > 0.0 => Some((*width, *height)),
        _ => None,
    });
    let caption = dictionary.get(b"PCByLine").and_then(Object::as_string).map(PdfString::to_text).filter(|line| !line.trim().is_empty());
    let rotation = picture_turn(dictionary);
    let mut bounds = context.rect;
    if caption.is_some() && matches!(rotation, 90 | 270) {
        bounds = [0.0, 0.0, bounds[3] - bounds[1], bounds[2] - bounds[0]];
    }
    let [left, bottom, right, top] = bounds;
    let caption_height = if caption.is_some() { (top - bottom) * crate::CUSTOM_LINE_BAND } else { 0.0 };
    let picture_bottom = bottom + caption_height;
    let placement = if let Some((source_width, source_height)) = source.filter(|_| caption.is_some()) {
        let available_width = right - left;
        let available_height = top - bottom - caption_height;
        let scale = (available_width / source_width).min(available_height / source_height).max(0.0);
        let fitted = (source_width * scale, source_height * scale);
        let offset = (left + (available_width - fitted.0) / 2.0, picture_bottom + (available_height - fitted.1) / 2.0);
        let (sx, sy) = if image { fitted } else { (scale, scale) };
        format!("{} 0 0 {} {} {} cm", n(sx), n(sy), n(offset.0), n(offset.1))
    } else {
        picture_place([left, picture_bottom, right, top], image, source)?
    };
    let _ = writeln!(content, "q {placement} /Pic Do Q");
    let mut bytes = content.into_bytes();
    if let Some(caption) = &caption {
        let width = right - left;
        let normal_size = caption_height * crate::CUSTOM_LINE_TEXT;
        let measured = text_width(caption, normal_size);
        let (size, measured) = if measured > width - 4.0 && measured > 0.0 {
            let size = normal_size * ((width - 4.0) / measured).max(0.0);
            (size, text_width(caption, size))
        } else {
            (normal_size, measured)
        };
        let x = left + (width - measured) / 2.0;
        let y = bottom + (caption_height - size * 0.72) / 2.0;
        bytes.extend(format!("BT\n0.2 0.2 0.2 rg\n/Helv {} Tf\n1 0 0 1 {} {} Tm ", n(size), n(x), n(y)).bytes());
        bytes.extend(literal(&win_ansi(caption)));
        bytes.extend_from_slice(b" Tj\nET\n");
        resources.set(b"Font".to_vec(), Object::Dict(font_resources(baya_pdf_fonts::Std14::Helvetica)));
    }
    let pictures = Dict::from_iter([(b"Pic".to_vec(), Object::Ref(picture))]);
    resources.set(b"XObject".to_vec(), Object::Dict(pictures));
    let mut appearance = form(bounds, &bytes, resources);
    if rotation != 0 && (image || caption.is_some()) {
        let [a, b, c, d, _, _] = baya_pdf_model::view_matrix_for(rotation, [0.0; 4]);
        appearance.dict.set(b"Matrix".to_vec(), crate::create::num_array(&[a, b, c, d, 0.0, 0.0]));
    }
    Some(appearance)
}

/// The oval or circle (`shape`) around a text box whose whole box is `full`: its background
/// and border go into `c`; returns the text box inside it.
#[allow(clippy::too_many_arguments)]
fn shaped_border(
    d: &Dict,
    shape: crate::BorderShape,
    full: [f64; 4],
    turn: i64,
    bw: f64,
    bg: Option<Rgb>,
    line_color: Rgb,
    c: &mut String,
) -> Option<[f64; 4]> {
    // Laid out as displayed: a quarter turn swaps the sides' differences.
    let rect = match inset(d) {
        Some([horizontal, vertical, _, _]) => {
            let [x, y] = if matches!(turn, 90 | 270) { [vertical, horizontal] } else { [horizontal, vertical] };
            [full[0] + x, full[1] + y, full[2] - x, full[3] - y]
        }
        None => shape.inside(full, bw, full),
    };
    let rect = usable_box(rect)?;
    let [mut x0, mut y0, mut x1, mut y1] = crate::create::grow(full, -bw / 2.0);
    if shape == crate::BorderShape::Circle {
        let radius = (x1 - x0).min(y1 - y0) / 2.0;
        let (x, y) = (x0.midpoint(x1), y0.midpoint(y1));
        [x0, y0, x1, y1] = [x - radius, y - radius, x + radius, y + radius];
    }
    let outline = ellipse(x0, y0, x1, y1);
    if let Some(fill) = bg {
        c.push_str(&rg(fill));
        c.push_str(&outline);
        c.push_str("f\n");
    }
    if bw > 0.0 {
        let _ = writeln!(c, "{}{} w", rg_stroke(line_color), n(bw));
        c.push_str(&dash(d));
        c.push_str(&outline);
        c.push_str("S\n[] 0 d\n");
    }
    Some(rect)
}

fn drawing_frame(rect: [f64; 4], turn: i64) -> Option<([f64; 4], Option<[f64; 6]>)> {
    if turn == 0 {
        return Some((rect, None));
    }
    let mut size = [rect[2] - rect[0], rect[3] - rect[1]];
    if matches!(turn, 90 | 270) {
        size.swap(0, 1);
    }
    (size[0] >= 1.0 && size[1] >= 1.0).then(|| ([0.0, 0.0, size[0], size[1]], Some(baya_pdf_model::view_matrix_for(turn, rect))))
}

fn draw_free_text(context: &AppearanceContext<'_>, mut drawing: AppearanceDrawing, dr_face: Option<baya_pdf_fonts::Std14>) -> Option<Stream> {
    let d = context.dict;
    let parts = context.parts;
    let rect = context.rect;
    let stroke = context.stroke;
    let mut c = std::mem::take(&mut drawing.content);
    let mut res = std::mem::take(&mut drawing.resources);
    let _tail = std::mem::take(&mut drawing.tail);
    let crate::text_style::TextStyle { face, size, color: text_color } = crate::text_style::text_style(d, dr_face);
    // The box's border and a callout's leader line: their own colour, else the text's.
    let line_color = da_border(d).unwrap_or(text_color);
    let bg = stroke;
    // Without `/BS` or `/Border`, the `/Border` default [0 0 1]: a 1-pt border (Table 166).
    let bw = border_width(d);
    // A callout: the leader line (arrowhead at its first point), and the text box inside
    // `/Rect` by `/RD`.
    // Text added to a turned page is drawn upright in its displayed box, which the form
    // `/Matrix` then maps into `/Rect` (as for stamps). Callouts keep user-space axes.
    let callout = d.contains(b"CL");
    let turn = if callout { 0 } else { text_turn(d) };
    let (full, matrix) = drawing_frame(rect, turn)?;
    let mut rect = full;
    if callout {
        let values = d.get(b"CL")?.as_array()?;
        let (lead, tip, from) = match values.len() {
            4 => {
                let [x, y, a, b] = numbers(d, b"CL")?;
                ([(x, y), (a, b), (a, b)], (x, y), (a, b))
            }
            6 => {
                let [x, y, a, b, u, v] = numbers(d, b"CL")?;
                ([(x, y), (a, b), (u, v)], (x, y), (a, b))
            }
            _ => return None,
        };
        let rd = match d.get(b"RD") {
            None | Some(Object::Null) => [0.0; 4],
            Some(_) => numbers::<4>(d, b"RD").filter(|values| values.iter().all(|x| *x >= 0.0))?,
        };
        rect = [full[0] + rd[0], full[1] + rd[1], full[2] - rd[2], full[3] - rd[3]];
        if rect[2] - rect[0] < 1.0 || rect[3] - rect[1] < 1.0 {
            return None;
        }
        let end = d.get(b"LE").map_or(Some(b"None".as_slice()), Object::as_name)?;
        let lw = bw.max(0.5);
        let _ = writeln!(c, "{}{}{} w 1 J 1 j", rg_stroke(line_color), rg(bg.unwrap_or([1.0; 3])), n(lw));
        straight_path(&mut c, lead.into_iter().take(values.len() / 2));
        c.push_str("S\n");
        if !line_end(&mut c, end, tip, from, lw) {
            return None;
        }
    }
    let shape = crate::BorderShape::of(d);
    match (context.cloud, callout, shape) {
        (Some(_), true, _) => return None,
        (Some(intensity), false, _) => {
            let width = if bw > 0.0 { bw } else { 1.0 };
            let radius = cloud_bump(width, intensity);
            let [left, bottom, right, top] = cloud_inner(d, rect, radius, width)?;
            rect = [left, bottom, right, top];
            let border = cloud_path(&[(left, bottom), (right, bottom), (right, top), (left, top)], radius);
            let color = bg.unwrap_or([1.0; 3]);
            let _ = writeln!(c, "{}{}{} w 1 j", rg_stroke(line_color), rg(color), n(width));
            c.push_str(&dash(d));
            c.push_str(&border);
            c.push_str(if bg.is_some() { "B" } else { "S" });
            c.push_str("\n[] 0 d\n");
        }
        (None, _, crate::BorderShape::Rectangle) => rectangle_text_border(&mut c, d, rect, bg, line_color, bw),
        (None, _, shape) => {
            rect = shaped_border(d, shape, full, turn, bw, bg, line_color, &mut c)?;
        }
    }
    let contents = d.get(b"Contents").and_then(Object::as_string).map(PdfString::to_text).unwrap_or_default();
    let padding = 2.0 + bw;
    let [left, bottom, right, top] = rect;
    let width = (right - left - padding * 2.0).max(1.0);
    let rounded = shape != crate::BorderShape::Rectangle;
    let align = if rounded { 1 } else { d.int(b"Q").unwrap_or_default() };
    let lines = baya_pdf_fonts::wrap_with(&contents, size, width, |text, size| text_width_in(face, text, size));
    let mut fonts = font_resources(face);
    let (rows, shaper) = shaped_text::appearance_lines(&lines, &mut fonts);
    let face_name = crate::text_style::resource_name(face);
    if parts.text != parts.fill {
        c.push_str("/GS1 gs\n");
    }
    let _ = writeln!(c, "{} {} {} {} re W n\nBT\n/{face_name} {} Tf", n(left), n(bottom), n(right - left), n(top - bottom), n(size));
    c.push_str(&rg(text_color));
    let mut output = c.into_bytes();
    let mut baseline = top - padding - size * reach(&lines)[0];
    if rounded {
        baseline -= ((top - bottom - 2.0 * padding - text_lines_height(&lines, size)) / 2.0).max(0.0);
    }
    let mut active_font = None;
    for row in &rows {
        if baseline < bottom - size {
            break;
        }
        let measured = shaped_text::pieces_width(row, size, 0.0, |text, size| face.text_width(text, size));
        let horizontal = match align {
            1 => left + padding + (width - measured) / 2.0,
            2 => right - padding - measured,
            _ => left + padding,
        };
        shaper.show_line(&mut output, row, horizontal, baseline, size, face_name, win_ansi, |text| face.text_width(text, size), &mut active_font);
        baseline -= size * 1.2;
    }
    output.extend_from_slice(b"ET\n");
    res.set(b"Font".to_vec(), Object::Dict(fonts));
    let mut stream = form(full, &output, res);
    if let Some(transform) = matrix {
        stream.dict.set(b"Matrix".to_vec(), crate::create::num_array(&transform));
    }
    Some(stream)
}

fn rectangle_text_border(content: &mut String, dict: &Dict, [left, bottom, right, top]: [f64; 4], background: Option<Rgb>, stroke: Rgb, width: f64) {
    let (w, h) = (right - left, top - bottom);
    if let Some(color) = background {
        let _ = writeln!(content, "{}{} {} {} {} re f", rg(color), n(left), n(bottom), n(w), n(h));
    }
    if width > 0.0 {
        let inset = width * 0.5;
        let _ = writeln!(content, "{}{} w", rg_stroke(stroke), n(width));
        content.push_str(&dash(dict));
        let _ = writeln!(content, "{} {} {} {} re S\n[] 0 d", n(left + inset), n(bottom + inset), n(w - width), n(h - width));
    }
}

fn draw_icon(context: &AppearanceContext<'_>, mut drawing: AppearanceDrawing) -> Stream {
    let attachment = context.subtype == b"FileAttachment";
    let name = context.dict.name(b"Name").map(String::from_utf8_lossy);
    let (fallback_name, default_color) = if attachment { ("PushPin", [0.0, 0.47, 0.84]) } else { ("Note", [1.0, 0.82, 0.0]) };
    let icon = name.as_deref().unwrap_or(fallback_name);
    let color = context.stroke.unwrap_or(default_color);
    let path = if attachment { attach_icon(icon, color) } else { note_icon(icon, color) };
    drawing.content.push_str(&path);
    form([0.0, 0.0, NOTE_SIZE, NOTE_SIZE], drawing.content.as_bytes(), drawing.resources)
}
