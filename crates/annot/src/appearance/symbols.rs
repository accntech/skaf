use std::fmt::Write;

use super::{Dict, Object, PartOpacity, PdfString, Rgb, Stream, color, ext_gstate, form, literal, n, rg, rg_stroke, text_width, win_ansi};

/// The label and colour of a standard rubber stamp name (ISO 32000-2 Table 184), for a stamp
/// another program wrote without an appearance. Names are matched byte for byte, as PDF names
/// are compared (§7.3.5). Eight are stamps of Baya PDF's palette; the other six take a label of
/// their own and the palette's colour for their meaning.
fn standard_stamp(name: &[u8]) -> Option<(&'static str, Rgb)> {
    use crate::StampKind::*;
    const OTHER: [(&[u8], &str, crate::StampKind); 6] = [
        (b"Experimental", "EXPERIMENTAL", Draft),
        (b"AsIs", "AS IS", Draft),
        (b"Expired", "EXPIRED", NotApproved),
        (b"Sold", "SOLD", Approved),
        (b"Departmental", "DEPARTMENTAL", Draft),
        (b"TopSecret", "TOP SECRET", Confidential),
    ];
    if let Some(stamp) = crate::StampKind::from_name(name).filter(|stamp| !stamp.name().starts_with("PC")) {
        return Some((stamp.label(), stamp.color()));
    }
    OTHER.iter().find(|(key, _, _)| *key == name).map(|(_, label, palette)| (*label, palette.color()))
}

/// The neutral grey of a stamp whose name has no drawing.
const PLACEHOLDER_GREY: Rgb = [0.45, 0.45, 0.45];

/// The display appearance of a rubber stamp another program wrote without one: the stamp its
/// `/Name` names (Draft when there is none, Table 184's default) in its `/C` colour or the
/// stamp's own, or for any other name a thin grey frame with both diagonals, so the stamp stays
/// visible and can be selected. The frame is grey whatever the `/C`: it stands in for a stamp
/// that cannot be drawn, so it takes none of that stamp's colour. The name is never drawn as text.
///
/// For display only ([`crate::with_missing_appearances`]): [`build`] declines these stamps, so
/// edits (restyling, flattening) never write this drawing into the file. `None` for any other
/// annotation, one of Baya PDF's own stamps, a dictionary with an `/AP` (a stamp's own artwork is
/// never replaced; the display copy passes the dictionary without an `/AP` that has no normal
/// appearance), or a `/Rect` that isn't finite or is under a point wide or high.
pub(crate) fn display_stamp(d: &Dict) -> Option<Stream> {
    let imported = d.name(b"Subtype") == Some(b"Stamp")
        && d.get(b"PCStamp") != Some(&Object::Bool(true))
        && [b"PCPicture".as_slice(), b"PCOutline", b"AP"].iter().all(|key| !d.contains(key));
    if !imported {
        return None;
    }
    let rect = super::usable_box(crate::create::normalize(super::numbers(d, b"Rect")?))?;
    let opacity = d.get(b"CA").and_then(Object::as_f64).unwrap_or(1.0).clamp(0.0, 1.0);
    let mut resources = Dict::new();
    if let Some(states) = ext_gstate(PartOpacity { line: opacity, fill: opacity, text: opacity }, false) {
        resources.set(b"ExtGState".to_vec(), Object::Dict(states));
    }
    let name = d.name(b"Name").or_else(|| d.name(b"IT").is_none_or(|it| it == b"Stamp").then_some(b"Draft".as_slice()));
    if let Some((label, palette)) = name.and_then(standard_stamp) {
        let color = color(d, b"C").flatten().unwrap_or(palette);
        return Some(stamp(label, false, rect, color, None, opacity, resources));
    }

    let [x0, y0, x1, y1] = rect;
    let (a, b, c, e) = (x0 + 0.5, y0 + 0.5, x1 - 0.5, y1 - 0.5);
    let mut path = if opacity < 1.0 { "/GS0 gs\n".to_owned() } else { String::new() };
    let _ = writeln!(path, "{}1 w\n{} {} {} {} re", rg_stroke(PLACEHOLDER_GREY), n(a), n(b), n(c - a), n(e - b));
    super::straight_path(&mut path, [(a, b), (c, e)]);
    super::straight_path(&mut path, [(a, e), (c, b)]);
    path.push_str("S\n");
    Some(form(rect, path.as_bytes(), resources))
}

/// Size of a line's caption, as of a measurement's label.
pub(super) const CAPTION_SIZE: f64 = 10.0;

/// Characters of a line's caption drawn at most, as for a measurement's label.
const MAX_CAPTION_CHARS: usize = 256;

/// Leader lengths and caption offsets (Table 178) are held within this many points (200 inches,
/// the largest page side ISO 32000-2 Annex C allows), so an absurd value can't overflow.
const MAX_LINE_EXTENT: f64 = 14_400.0;

/// A Table 178 length or offset: finite and within [`MAX_LINE_EXTENT`], 0 when absent or not one.
fn line_length(v: Option<f64>) -> f64 {
    v.filter(|v| v.is_finite()).map_or(0.0, |v| v.clamp(-MAX_LINE_EXTENT, MAX_LINE_EXTENT))
}

/// The caption a Line with `/Cap true` shows (ISO 32000-2 Table 178): its `/Contents`, else the
/// plain text of its `/RC`, on one line and cut to [`MAX_CAPTION_CHARS`]. `None` without a
/// caption, and for Baya PDF's own measurements, whose label (`/PCMeasureValue`) is the caption.
pub(super) fn line_caption(d: &Dict) -> Option<String> {
    if !matches!(d.get(b"Cap"), Some(Object::Bool(true))) || d.contains(b"PCMeasureValue") {
        return None;
    }
    let text = |key: &[u8]| d.get(key).and_then(Object::as_string).map(PdfString::to_text);
    let raw = text(b"Contents").filter(|t| !t.trim().is_empty()).or_else(|| text(b"RC").map(|rc| rich_plain(&rc)))?;
    let caption: String = raw
        .split_whitespace()
        .enumerate()
        .flat_map(|(index, word)| (index != 0).then_some(' ').into_iter().chain(word.chars().filter(|c| !c.is_control())))
        .take(MAX_CAPTION_CHARS)
        .collect();
    (!caption.is_empty()).then_some(caption)
}

/// The text of rich text (§12.7.4.3, XHTML): its markup dropped, the five XML entities and
/// numeric character references read, block ends read as spaces.
fn rich_plain(rc: &str) -> String {
    fn entity(name: &str) -> Option<char> {
        match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let numeric = name.strip_prefix('#')?;
                let point = match numeric.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => numeric.parse().ok()?,
                };
                char::from_u32(point)
            }
        }
    }

    let end = rc.char_indices().nth(MAX_CAPTION_CHARS * 64).map_or(rc.len(), |(end, _)| end);
    let source = &rc[..end];
    let mut plain = String::new();
    let mut rest = source;
    while let Some(boundary) = rest.find(['<', '&']) {
        plain.push_str(&rest[..boundary]);
        let tail = &rest[boundary + 1..];
        if rest.as_bytes()[boundary] == b'<' {
            let Some((tag, remaining)) = tail.split_once('>') else { return plain };
            let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or_default();
            if ["p", "br", "div", "li"].iter().any(|block| name.eq_ignore_ascii_case(block)) {
                plain.push(' ');
            }
            rest = remaining;
        } else {
            // Entity names are short. Inspect only the prefix that could match so
            // many adjacent ampersands don't rescan the remaining text.
            let decoded = tail.as_bytes().iter().take(11).position(|&b| b == b';').and_then(|end| Some((entity(tail.get(..end)?)?, end)));
            if let Some((character, end)) = decoded {
                plain.push(character);
                rest = &tail[end + 1..];
            } else {
                plain.push('&');
                rest = tail;
            }
        }
    }
    plain.push_str(rest);
    plain
}

/// Where a Line annotation's parts go (ISO 32000-2 §12.5.6.7, Table 178).
#[derive(Debug, Default)]
pub(super) struct LineLayout {
    /// The line itself, start to end: `/L`, or `/L` moved out by its leader lines.
    pub(super) line: [(f64, f64); 2],
    /// Strokes along the line: the whole line, or the two pieces either side of an inline caption.
    pub(super) strokes: Vec<[(f64, f64); 2]>,
    /// The leader lines, from `/L` (past the `/LLO` gap) to the line and on by `/LLE`.
    pub(super) leaders: Vec<[(f64, f64); 2]>,
    /// A short stroke from the line to a caption `/CO` moved off it.
    pub(super) tick: Option<[(f64, f64); 2]>,
    /// The caption and its text matrix.
    pub(super) caption: Option<(String, [f64; 6])>,
}

/// Lay out a Line annotation from `/L` = `[a b]`, line width `w`, and its leader and caption
/// entries.
///
/// Leader lines: a positive `/LL` puts the line on the left of travel from `a` to `b` (above `/L`
/// for a line drawn left to right), so the leader lines, followed from the line to `/L`, turn
/// clockwise from the direction of travel; a negative one puts it on the right. The line sits
/// `|LL| + LLO` from `/L`. `/LLE` and `/LLO` are non-negative: a negative one counts as 0.
///
/// Caption (`/Cap true`): centred on the line's midpoint and turned with it so it reads left to
/// right (bottom to top for a vertical line). `/CP /Inline` (the default) centres it on the line,
/// which is broken around it; `/Top` sets it on top of the unbroken line. `/CO [h v]` moves it `h`
/// along the line and `v` across it (positive: up in reading direction); a caption moved off an
/// inline line gets a tick from the line to it.
///
/// A zero-length or overflowing `/L` has no direction: it gets neither leader lines nor caption.
/// Every point is finite; if anything derived from the entries is not, they are left out.
pub(super) fn line_layout(d: &Dict, [a, b]: [(f64, f64); 2], w: f64) -> LineLayout {
    let base = || LineLayout { line: [a, b], strokes: vec![[a, b]], ..LineLayout::default() };
    let Some(axes) = LineAxes::through(a, b) else { return base() };
    let property = |key: &[u8]| line_length(d.get(key).and_then(Object::as_f64));
    let leader = property(b"LL");
    let gap = property(b"LLO").max(0.0);
    let extension = property(b"LLE").max(0.0);
    let offset = if leader == 0.0 { 0.0 } else { leader + leader.signum() * gap };
    let line = [axes.point(0.0, offset), axes.point(axes.length, offset)];
    let mut layout = LineLayout { line, ..LineLayout::default() };
    if leader != 0.0 {
        let foot = leader.signum() * gap;
        let end = offset + leader.signum() * extension;
        layout.leaders = [0.0, axes.length].map(|along| [axes.point(along, foot), axes.point(along, end)]).to_vec();
    }
    let mut inline_gap = None;
    if let Some(caption) = line_caption(d) {
        let direction = if axes.x < 0.0 || (axes.x == 0.0 && axes.y < 0.0) { -1.0 } else { 1.0 };
        let (tx, ty) = (axes.x * direction, axes.y * direction);
        let [h, v] = super::numbers(d, b"CO").unwrap_or([0.0; 2]).map(|number| line_length(Some(number)));
        let top = d.name(b"CP") == Some(b"Top");
        let label_width = text_width(&caption, CAPTION_SIZE);
        let centre = axes.length / 2.0 + h * direction;
        let across = v + if top { w.max(0.0) / 2.0 + 2.0 } else { -CAPTION_SIZE * 0.35 };
        let origin = axes.point(centre - direction * label_width / 2.0, offset + direction * across);
        layout.caption = Some((caption, [tx, ty, -ty, tx, origin.0, origin.1]));
        if !top && v.abs() < CAPTION_SIZE / 2.0 {
            let extra = label_width / 2.0 + 2.0;
            inline_gap = Some((centre - extra, centre + extra));
        } else if !top {
            let end = offset + direction * (v - v.signum() * CAPTION_SIZE * 0.4);
            layout.tick = Some([axes.point(centre, offset), axes.point(centre, end)]);
        }
    }
    layout.strokes = match inline_gap {
        None => vec![line],
        Some((start, end)) => [(0.0, start.min(axes.length)), (end.max(0.0), axes.length)]
            .into_iter()
            .filter(|(a, b)| a < b)
            .map(|(a, b)| [axes.point(a, offset), axes.point(b, offset)])
            .collect(),
    };
    let points = layout.line.iter().chain(layout.strokes.iter().flatten()).chain(layout.leaders.iter().flatten()).chain(layout.tick.iter().flatten());
    if points.into_iter().all(|(x, y)| x.is_finite() && y.is_finite())
        && layout.caption.as_ref().is_none_or(|(_, matrix)| matrix.iter().all(|v| v.is_finite()))
    {
        layout
    } else {
        base()
    }
}

struct LineAxes {
    origin: (f64, f64),
    x: f64,
    y: f64,
    length: f64,
}

impl LineAxes {
    fn through(origin: (f64, f64), end: (f64, f64)) -> Option<Self> {
        let (x, y) = (end.0 - origin.0, end.1 - origin.1);
        let length = x.hypot(y);
        (length.is_finite() && length > 0.0).then(|| Self { origin, x: x / length, y: y / length, length })
    }

    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        (self.origin.0 + self.x * x - self.y * y, self.origin.1 + self.y * x + self.x * y)
    }
}

/// A rubber stamp: a rounded frame (a pointed tag for sign-here stamps) with the label in bold
/// capitals, and the dynamic stamps' "By … at …" line.
pub(super) fn stamp(label: &str, sign_here: bool, rect: [f64; 4], col: Rgb, by: Option<&str>, opacity: f64, mut res: Dict) -> Stream {
    let [x0, y0, x1, y1] = rect;
    let height = y1 - y0;
    let line = (height * 0.07).clamp(1.0, 3.0);
    let inset = line / 2.0 + 0.5;
    let border = [x0 + inset, y0 + inset, x1 - inset, y1 - inset];
    let [left, bottom, right, top] = border;
    let tip = x0 + height * 0.45;
    let mut c = String::new();
    if opacity < 1.0 {
        c.push_str("/GS0 gs\n");
    }
    let tint = if sign_here { col } else { col.map(|v| 0.88 + v * 0.12) };
    let _ = writeln!(c, "{}{}{} w", rg(tint), rg_stroke(col), n(line));
    if sign_here {
        c.push_str("1 j\n");
        super::straight_path(&mut c, [(left, y0.midpoint(y1)), (tip, top), (right, top), (right, bottom), (tip, bottom)]);
    } else {
        rounded_frame(&mut c, border, (height * 0.2).min(8.0));
    }
    c.push_str("h B\nBT\n");
    c.push_str(&rg(if sign_here { [1.0; 3] } else { col }));

    let (left, right) = (if sign_here { tip } else { x0 + line * 2.0 }, x1 - line * 2.0);
    let room = (right - left - 4.0).max(0.0);
    let centre = left.midpoint(right);
    let fitted = |text: &str, nominal: f64, stretch: f64| {
        let width = text_width(text, nominal) * stretch;
        let scale = if width > room { room / width } else { 1.0 };
        (nominal * scale, centre - width * scale / 2.0)
    };
    let (size, x) = fitted(label, height * if by.is_some() { 0.5 } else { 0.52 }, 1.12);
    let y = if by.is_some() { y0 + height * 0.48 } else { y0 + (height - size * 0.72) / 2.0 };
    let mut out = c.into_bytes();
    let mut show = |font, size, x, y, text| {
        out.extend(format!("/{font} {} Tf\n1 0 0 1 {} {} Tm ", n(size), n(x), n(y)).bytes());
        out.extend(literal(&win_ansi(text)));
        out.extend_from_slice(b" Tj\n");
    };
    show("HelvB", size, x, y, label);
    if let Some(by) = by {
        let (size, x) = fitted(by, height * 0.22, 1.0);
        show("Helv", size, x, y0 + height * 0.18, by);
    }
    out.extend_from_slice(b"ET\n");
    let mut fonts = super::font_resources(baya_pdf_fonts::Std14::Helvetica);
    if let Some(bold) = super::font_resources(baya_pdf_fonts::Std14::HelveticaBold).remove(b"HeBo") {
        fonts.set(b"HelvB".to_vec(), bold);
    }
    res.set(b"Font".to_vec(), Object::Dict(fonts));
    form(rect, &out, res)
}

fn rounded_frame(path: &mut String, [left, bottom, right, top]: [f64; 4], radius: f64) {
    let grow = |size: f64| size.max(0.0) / 2.0;
    let r = radius.min(grow(right - left)).min(grow(top - bottom));
    let control = r * 0.552_284_75;
    let corners = [
        ((right - r, bottom), (right, bottom + r), (control, 0.0), (0.0, control)),
        ((right, top - r), (right - r, top), (0.0, control), (-control, 0.0)),
        ((left + r, top), (left, top - r), (-control, 0.0), (0.0, -control)),
        ((left, bottom + r), (left + r, bottom), (0.0, -control), (control, 0.0)),
    ];
    let _ = writeln!(path, "{} {} m", n(left + r), n(bottom));
    for ((x, y), (u, v), (dx, dy), (du, dv)) in corners {
        let _ = writeln!(path, "{} {} l {} {} {} {} {} {} c", n(x), n(y), n(x + dx), n(y + dy), n(u - du), n(v - dv), n(u), n(v));
    }
}

/// An ellipse inscribed in a rectangle, as four Bézier arcs.
pub(super) fn ellipse(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    ellipse_path([x0.midpoint(x1), y0.midpoint(y1)], [(x1 - x0) / 2.0, (y1 - y0) / 2.0], 0.552_284_75)
}

fn ellipse_path([cx, cy]: [f64; 2], [rx, ry]: [f64; 2], cubic: f64) -> String {
    let axes = [[rx, 0.0], [0.0, ry], [-rx, 0.0], [0.0, -ry]];
    let mut path = format!("{} {} m\n", n(cx + rx), n(cy));
    for i in 0..4 {
        let ([x, y], [u, v]) = (axes[i], axes[(i + 1) % 4]);
        let _ = writeln!(
            path,
            "{} {} {} {} {} {} c",
            n(cx + x + cubic * u),
            n(cy + y + cubic * v),
            n(cx + u + cubic * x),
            n(cy + v + cubic * y),
            n(cx + u),
            n(cy + v)
        );
    }
    path.push_str("h\n");
    path
}

/// Baya PDF's note icons, drawn in a 20 × 20 box: a speech bubble for `/Comment`, a page
/// with a folded corner for everything else, both filled with the note colour.
/// File attachment icons in a 20 × 20 box: Baya PDF's own drawings.
pub(super) fn attach_icon(name: &str, col: Rgb) -> String {
    const ICONS: [(&str, &str); 3] = [
        ("Paperclip", "8 4 m 8 15 l 8 18 13 18 13 15 c 13 6 l 13 3 10 3 10 6 c 10 14 l S\n"),
        ("Graph", "3 3 m 3 17 l 3 3 m 17 3 l S\n5 3 3 6 re 9 3 3 10 re 13 3 3 13 re f\n"),
        (
            "Tag",
            "3 10 m 8 15 l 17 15 l 17 5 l 8 5 l h S\n7.3 10 m 7.3 10.7 6.7 11.3 6 11.3 c 5.3 11.3 4.7 10.7 4.7 10 c 4.7 9.3 5.3 8.7 6 8.7 c 6.7 8.7 7.3 9.3 7.3 10 c f\n",
        ),
    ];
    const PIN: &str = "10 2 m 10 9 l S\n6 9 m 14 9 l 14 11 l 12 12 l 12 16 l 13.5 17 l 13.5 18.5 l 6.5 18.5 l 6.5 17 l 8 16 l 8 12 l 6 11 l h f\n";
    let path = ICONS.iter().find(|(key, _)| *key == name).map_or(PIN, |(_, path)| *path);
    format!("{}{}1.2 w 1 j 1 J\n{path}", rg(col), rg_stroke(col))
}

/// A closed circle path (four Bézier quarters) centred on (`x`, `y`).
fn circle_path(x: f64, y: f64, r: f64) -> String {
    ellipse_path([x, y], [r, r], 0.5523)
}

/// A note's icon in a 20 × 20 box: filled in `col`, outlined in dark grey. Each name of
/// [`crate::NoteIcon`] has its own shape, so the icon a note names is the one it shows (ISO
/// 32000-2 §12.5.6.4, Table 175); a name Baya PDF doesn't know draws as `Note`.
pub(super) fn note_icon(name: &str, col: Rgb) -> String {
    let mut s = format!("{}0.25 0.25 0.25 RG 0.8 w 1 j 1 J\n", rg(col));
    match name {
        "Comment" => {
            s.push_str("3 18.5 m 17 18.5 l 18.5 18.5 18.5 17 18.5 17 c 18.5 8 l 18.5 6.5 17 6.5 17 6.5 c 9.5 6.5 l 5 2 l 5.5 6.5 l 3 6.5 l 1.5 6.5 1.5 8 1.5 8 c 1.5 17 l 1.5 18.5 3 18.5 3 18.5 c h B\n");
            s.push_str("4.5 15 m 15.5 15 l 4.5 12.5 m 15.5 12.5 l 4.5 10 m 11.5 10 l S\n");
        }
        // A key lying flat: a round bow with a hole, a shaft and two bits.
        "Key" => {
            s.push_str(&circle_path(5.5, 10.0, 4.5));
            s.push_str(&circle_path(5.0, 10.0, 1.5));
            s.push_str(
                "9.5 11.2 m 18.5 11.2 l 18.5 8.8 l 17 8.8 l 17 6 l 15 6 l 15 8.8 l 13.5 8.8 l 13.5 6.8 l 11.5 6.8 l 11.5 8.8 l 9.5 8.8 l h B*\n",
            );
        }
        // A disc with a question mark.
        "Help" => {
            s.push_str(&circle_path(10.0, 10.0, 8.5));
            s.push_str("B\n1.6 w 7 12.8 m 7 15.6 13 15.6 13 12.8 c 13 10.6 10 10.8 10 8.2 c S\n10 5 m 10 5.1 l S\n");
        }
        // An insertion caret.
        "Insert" => s.push_str("1.5 3 m 10 18 l 18.5 3 l 14.5 3 l 10 11 l 5.5 3 l h B\n"),
        // A caret over a bar: a new paragraph goes here.
        "NewParagraph" => s.push_str("3.5 9 m 10 18.5 l 16.5 9 l h B\n3 2 14 4 re B\n"),
        // A pilcrow: a filled bowl and two stems.
        "Paragraph" => {
            s.push_str("11 18.5 m 7 18.5 4 16.3 4 13.2 c 4 10.1 7 8 11 8 c h B\n");
            s.push_str("11 18.5 m 16 18.5 l 16 1.5 l 14 1.5 l 14 16.5 l 13 16.5 l 13 1.5 l 11 1.5 l h B\n");
        }
        // A tick.
        "Check" => s.push_str("1.5 10.5 m 4.5 13.5 l 8 9.5 l 16 18.5 l 18.5 15.5 l 8 3.5 l h B\n"),
        // A ring.
        "Circle" => {
            s.push_str(&circle_path(10.0, 10.0, 8.5));
            s.push_str(&circle_path(10.0, 10.0, 5.0));
            s.push_str("B*\n");
        }
        // A thick X.
        "Cross" => s.push_str("4 1.5 m 10 7.5 l 16 1.5 l 18.5 4 l 12.5 10 l 18.5 16 l 16 18.5 l 10 12.5 l 4 18.5 l 1.5 16 l 7.5 10 l 1.5 4 l h B\n"),
        // A ring with sighting lines through it.
        "CrossHairs" => {
            s.push_str(&circle_path(10.0, 10.0, 7.0));
            s.push_str(&circle_path(10.0, 10.0, 4.5));
            s.push_str("B*\n1.2 w 10 0.5 m 10 19.5 l 0.5 10 m 19.5 10 l S\n");
        }
        // A five-pointed star.
        "Star" => {
            for point in 0..10 {
                let radius = if point % 2 == 0 { 9.5 } else { 3.9 };
                let angle = std::f64::consts::FRAC_PI_2 + f64::from(point) * std::f64::consts::PI / 5.0;
                let (sin, cos) = angle.sin_cos();
                let operator = if point == 0 { 'm' } else { 'l' };
                let _ = write!(s, "{} {} {operator} ", n(10.0 + radius * cos), n(9.5 + radius * sin));
            }
            s.push_str("h B\n");
        }
        // Block arrows.
        "RightArrow" => s.push_str("1.5 7 m 11 7 l 11 2.5 l 18.5 10 l 11 17.5 l 11 13 l 1.5 13 l h B\n"),
        "UpArrow" => s.push_str("7 1.5 m 7 11 l 2.5 11 l 10 18.5 l 17.5 11 l 13 11 l 13 1.5 l h B\n"),
        _ => {
            s.push_str("3 19 m 13 19 l 17 15 l 17 1 l 3 1 l h B\n13 19 m 13 15 l 17 15 l S\n");
            s.push_str("5.5 12 m 14.5 12 l 5.5 9 m 14.5 9 l 5.5 6 m 11.5 6 l S\n");
        }
    }
    s
}
