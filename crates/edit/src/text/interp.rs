use super::fallback::is_type3_fallback;
use super::rewrite::vertical_advance;
use super::{Dict, Document, EditError, HashMap, Matrix, Metrics, Object, Op, Rc};

/// Text and graphics state captured for rewriting.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct TextState {
    pub(crate) font: Option<(String, f64)>,
    pub(crate) char_spacing: f64,
    pub(crate) word_spacing: f64,
    pub(crate) scale: f64,
    pub(super) leading: f64,
    pub(crate) rise: f64,
    pub(crate) fill: Vec<Op>,
    /// The text rendering mode (`Tr`); 3 is invisible text, as in an OCR layer over a scan.
    pub(crate) render_mode: i64,
    /// The stroke colour operators, the line width and the ExtGStates selected (see [`Ts`]):
    /// graphics state the text was painted with that [`TextState::ops`] doesn't restate.
    pub(super) stroke: Vec<Op>,
    pub(super) line_width: Option<f64>,
    ext_gstate: Vec<GsSelection>,
    /// The dash pattern and line cap in force (see [`Ts`]): compared, not restated.
    pub(super) dash: Dash,
    pub(super) line_cap: i64,
}

use craft_pdf::cos::content::num;

impl TextState {
    pub(crate) fn initial() -> Self {
        Self { scale: 1., ..Default::default() }
    }
    pub(super) fn of(t: &Ts) -> Self {
        let mut capture = Self {
            rise: t.rise,
            scale: t.scale,
            leading: t.leading,
            word_spacing: t.word_spacing,
            char_spacing: t.char_spacing,
            render_mode: t.render_mode,
            line_width: t.line_width,
            line_cap: t.line_cap,
            ..Self::default()
        };
        if let Some((id, _)) = &t.font {
            capture.font = Some((String::from_utf8_lossy(id).into_owned(), t.size))
        }
        capture.dash.clone_from(&t.dash);
        capture.fill.clone_from(&t.fill);
        capture.stroke.clone_from(&t.stroke);
        capture.ext_gstate.clone_from(&t.ext_gstate);
        capture
    }
    pub(crate) fn ops(&self) -> Vec<Op> {
        let mut out = Vec::with_capacity(self.fill.len() + 6);
        if let Some((name, pt)) = &self.font {
            out.push(Op::new("Tf", vec![Object::name(name), num(*pt)]))
        }
        for (key, x) in [("Tc", self.char_spacing), ("Tw", self.word_spacing), ("Tz", 100. * self.scale), ("TL", self.leading), ("Ts", self.rise)] {
            out.push(Op::new(key, vec![num(x)]))
        }
        out.extend_from_slice(&self.fill);
        out
    }
    pub(crate) fn paint_ops(&self, current: &TextState, ctm: [f64; 6]) -> Vec<Op> {
        let mut out = vec![];
        let mut replay = false;
        for (at, selection) in self.ext_gstate.iter().enumerate() {
            replay |= current.ext_gstate.get(at) != Some(selection);
            if replay {
                selection.push_ops(&mut out, ctm)
            }
        }
        if current.stroke != self.stroke {
            match self.stroke.as_slice() {
                [] => out.push(Op::new("G", vec![num(0.)])),
                paint => out.extend_from_slice(paint),
            }
        }
        let width = self.line_width.unwrap_or(1.);
        if replay || current.line_width.unwrap_or(1.) != width {
            out.push(Op::new("w", vec![num(width)]))
        }
        if matches!(self.render_mode, 0..=2) && current.render_mode != self.render_mode {
            out.push(Op::new("Tr", vec![Object::Int(self.render_mode)]))
        }
        out
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Paint {
    layers: Vec<Vec<u8>>,
    gs: Gs,
}

/// The transparency parameters of the graphics state: what the `gs` operators have set, resolved,
/// so a repeated `gs` or two names with the same settings leave it as it was.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gs {
    /// `ca`, the fill opacity.
    fill_alpha: f64,
    /// `CA`, the stroke opacity.
    stroke_alpha: f64,
    /// `BM`, the blend mode (`Compatible` is `Normal`).
    blend: Vec<u8>,
    /// `SMask`, when it is not `None`: the reference of an indirect soft mask, else the dictionary.
    soft_mask: Option<Object>,
}

impl Default for Gs {
    fn default() -> Self {
        Self { soft_mask: None, blend: "Normal".into(), stroke_alpha: 1., fill_alpha: 1. }
    }
}
impl Gs {
    fn apply(&mut self, doc: &Document, params: &Dict) {
        for (key, slot) in [(b"CA", &mut self.stroke_alpha), (b"ca", &mut self.fill_alpha)] {
            if let Some(opacity) = params.get(key).and_then(|o| doc.resolve(o).as_f64()).filter(|n| n.is_finite()) {
                *slot = opacity
            }
        }
        if let Some(mode) = params.get(b"BM") {
            let value = doc.resolve(mode);
            let options = value.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(&*value));
            for item in options {
                let obj = doc.resolve(item);
                if let Some(name) = obj.as_name() {
                    self.blend.clear();
                    self.blend.extend_from_slice(if name == b"Compatible" { b"Normal" } else { name });
                    break;
                }
            }
        }
        if let Some(mask) = params.get(b"SMask") {
            self.soft_mask =
                if doc.resolve(mask).as_name().is_none() && matches!(mask, Object::Dict(_) | Object::Ref(_)) { Some(mask.clone()) } else { None }
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Origin {
    pub(crate) tm: [f64; 6],
    /// The text line matrix there (where the next line's Td/T* starts from).
    pub(crate) tlm: [f64; 6],
    /// Text-space units → user space (the scale of the text rendering matrix's y axis).
    pub(crate) k: f64,
    /// The CTM there (current space → page space), for moving the paragraph in page space.
    pub(crate) ctm: [f64; 6],
    pub(crate) baseline: f64,
    pub(crate) x: f64,
    pub(crate) state: TextState,
    pub(crate) bt_op: usize,
    pub(crate) bt_state: TextState,
}

type Point = [f64; 2];
fn unit(x: f64, y: f64) -> (f64, f64) {
    match x.hypot(y) {
        n if n > 1e-9 && n.is_finite() => (x / n, y / n),
        _ => (1., 0.),
    }
}
pub(super) fn direction(m: &Matrix) -> (f64, f64) {
    unit(m.0[0], m.0[1])
}
pub(super) fn to_frame((u, v): (f64, f64), (x, y): (f64, f64)) -> (f64, f64) {
    (u * x + v * y, u * y - v * x)
}
pub(crate) fn union([l, b, r, t]: [f64; 4], [x, y, z, w]: [f64; 4]) -> [f64; 4] {
    [l.min(x), b.min(y), r.max(z), t.max(w)]
}
/// A convex part of the page, in page space: the corners of a convex polygon, in order. With fewer
/// than three corners it covers nothing.
pub(super) type Region = Vec<[f64; 2]>;

/// A clip, as the union of the convex regions it leaves visible: one for each rectangle of its
/// path. With no parts it leaves nothing visible.
pub(super) type Clip = Vec<Region>;

/// The most corners a clip region keeps. Each intersection with a four-cornered clip can add
/// corners, so past this a region becomes its bounding box: still all it held, and a stream that
/// sets clip after clip stays bounded.
const MAX_REGION_CORNERS: usize = 32;

/// The most parts a clip keeps. Clips intersect part by part, so past this its parts become one,
/// the box around them: still all they held, and the work stays bounded.
const MAX_CLIP_PARTS: usize = 16;

fn vertices([l, b, r, t]: [f64; 4]) -> [Point; 4] {
    [[l, b], [r, b], [r, t], [l, t]]
}
fn side([x, y]: Point, [a, b]: Point, [u, v]: Point) -> f64 {
    (a - x) * (v - y) - (b - y) * (u - x)
}
fn edges(p: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    p.iter().copied().zip(p.iter().copied().cycle().skip(1))
}
// Work relative to the first vertex to keep small regions stable far from the page origin.
fn measure(p: &[Point]) -> Option<f64> {
    let Some(&origin) = p.first() else { return Some(0.) };
    let mut length = 0.;
    let mut signed = 0.;
    for (a, b) in edges(p) {
        length += (b[0] - a[0]).hypot(b[1] - a[1]);
        signed += side(origin, a, b)
    }
    if !length.is_finite() || !signed.is_finite() {
        return None;
    }
    Some(if signed.abs() <= 1e-12 * length * length { 0. } else { signed })
}
pub(super) fn region(m: &Matrix, r: [f64; 4]) -> Option<Region> {
    let quad = vertices(r).map(|[x, y]| {
        let (a, b) = m.apply(x, y);
        [a, b]
    });
    Some(if measure(&quad)? == 0. { vec![] } else { quad.to_vec() })
}
fn bounds<'a>(points: impl Iterator<Item = &'a Point>) -> [f64; 4] {
    points.fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |rect, &[x, y]| union(rect, [x, y, x, y]))
}
pub(super) fn intersect(a: &Region, b: &Region) -> Region {
    let Some(turn) = measure(b).filter(|n| *n != 0.) else { return vec![] };
    let mut poly = a.clone();
    let mut next = Vec::with_capacity(a.len() + b.len());
    for (p, q) in edges(b) {
        if poly.len() < 3 {
            return vec![];
        }
        let Some(&closing_vertex) = poly.last() else { return vec![] };
        let mut last = closing_vertex;
        let distance = |v| side(p, q, v) * turn.signum();
        let mut start = distance(last);
        next.clear();
        for &point in &poly {
            let end = distance(point);
            if (end < 0. && start > 0.) || (end > 0. && start < 0.) {
                let ratio = start / (start - end);
                next.push([last[0] + (point[0] - last[0]) * ratio, last[1] + (point[1] - last[1]) * ratio])
            }
            if end >= 0. {
                next.push(point)
            }
            last = point;
            start = end;
        }
        std::mem::swap(&mut poly, &mut next)
    }
    if measure(&poly).unwrap_or_default() == 0. {
        poly.clear()
    }
    if poly.len() > MAX_REGION_CORNERS { vertices(bounds(poly.iter())).to_vec() } else { poly }
}
pub(super) fn clip_within(a: &Clip, b: &Clip) -> Clip {
    let mut pieces = vec![];
    let mut merged = None;
    for l in a {
        for r in b {
            let part = intersect(l, r);
            if part.is_empty() {
                continue;
            }
            if let Some(rect) = merged {
                merged = Some(union(rect, bounds(part.iter())))
            } else {
                pieces.push(part);
                if pieces.len() > MAX_CLIP_PARTS {
                    merged = Some(bounds(pieces.iter().flatten()));
                    pieces.clear()
                }
            }
        }
    }
    if let Some(rect) = merged {
        pieces.push(vertices(rect).to_vec())
    }
    pieces
}
pub(super) fn clip_shows(r: [f64; 4], clip: &Clip) -> bool {
    clip.iter().any(|polygon| shows(r, polygon))
}
// Axis-aligned rectangle versus convex clip. Check one support corner per edge
// instead of projecting every polygon vertex onto every normal.
pub(super) fn shows([l, b, r, t]: [f64; 4], poly: &Region) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let [x, y, z, w] = bounds(poly.iter());
    if r.max(l) <= x || t.max(b) <= y || r.min(l) >= z || t.min(b) >= w {
        return false;
    }
    let winding = poly.windows(3).find_map(|p| {
        let [a, b, c] = p else { return None };
        let d = side(*a, *b, *c);
        (d != 0.).then_some(d.signum())
    });
    let Some(sign) = winding else { return false };
    edges(poly).all(|(a, p)| {
        if a == p {
            return true;
        }
        let x = if sign * (a[1] - p[1]) >= 0. { l.max(r) } else { l.min(r) };
        let y = if sign * (p[0] - a[0]) >= 0. { b.max(t) } else { b.min(t) };
        sign * side(a, p, [x, y]) > 0.
    })
}
#[derive(Clone)]
pub(super) struct Ts {
    pub(super) ctm: Matrix,
    /// The clip in force, if any, as what it leaves visible: the intersection of every
    /// rectangular content-stream clip (`re` `W`/`W*` `n`, ISO 32000-2 §8.5.4) and every enclosing
    /// form's `/BBox` ([`super::lines`]), each in the shape its matrix gives it. `q`/`Q` save and
    /// restore it along with the rest of `Ts`.
    pub(super) clip: Option<Clip>,
    /// The operators that set the current fill colour (`g`, `rg`, `k`, or `cs` + `sc`/`scn`).
    pub(super) fill: Vec<Op>,
    pub(super) font: Option<(Vec<u8>, Rc<Metrics>)>,
    /// The Japanese or Hebrew fallback face the font subsets, when the font is one (see [`is_type3_fallback`]).
    pub(super) face: Option<String>,
    pub(super) size: f64,
    pub(super) char_spacing: f64,
    pub(super) word_spacing: f64,
    pub(super) scale: f64,
    pub(super) leading: f64,
    pub(super) rise: f64,
    pub(super) render_mode: i64,
    /// The transparency parameters the `gs` operators have set so far (see [`Paint`]).
    pub(super) gs: Gs,
    /// The font's vertical advance per unit of font size (`/DW2`'s w1, normally −1) when its
    /// CMap writes vertically (`WMode 1`, §9.7.4.3): each glyph then moves the pen down, not right.
    pub(super) vertical: Option<f64>,
    /// Why the font's writing mode couldn't be read (a broken or cyclic CMap). Its text is then
    /// listed as horizontal, but the lines in it are refused for editing.
    pub(super) unreadable: Option<Rc<str>>,
    /// The operators that set the current stroke colour (`G`, `RG`, `K`, or `CS` + `SC`/`SCN`).
    pub(super) stroke: Vec<Op>,
    /// The line width a `w` or an ExtGState's `/LW` set (`None`: the initial 1.0).
    pub(super) line_width: Option<f64>,
    /// The ExtGState resources selected with `gs`, oldest first (see [`select_gs`]).
    pub(super) ext_gstate: Vec<GsSelection>,
    /// The dash pattern a `d` or an ExtGState's `/D` set (initially solid: `[] 0`).
    pub(super) dash: Dash,
    /// The line cap a `J` or an ExtGState's `/LC` set (initially 0, butt).
    pub(super) line_cap: i64,
}

/// A dash pattern (ISO 32000-2 §8.4.3.6): the dash array and the phase.
type Dash = (Vec<f64>, f64);

/// The most dash array entries a pattern keeps; a longer one is ignored, as is a malformed one.
const MAX_DASH: usize = 32;

fn number(doc: &Document, obj: &Object) -> Option<f64> {
    doc.resolve(obj).as_f64().filter(|x| x.is_finite())
}
fn dash(doc: &Document, args: &[Object]) -> Option<Dash> {
    let [pattern, phase, ..] = args else { return None };
    let phase = number(doc, phase)?;
    let raw = doc.resolve(pattern);
    let values = raw.as_array()?;
    if values.len() > MAX_DASH {
        return None;
    }
    let mut lengths = Vec::with_capacity(values.len());
    for v in values {
        lengths.push(number(doc, v)?)
    }
    Some((lengths, phase))
}
/// The most `gs` selections a state remembers. Repeating a selection moves it to the end, so
/// this bounds the distinct ExtGStates in force, not the operators a hostile stream repeats.
const MAX_GS: usize = 32;
/// One `gs` selection: the ExtGState's resource name, and the CTM it ran at when the dictionary
/// has a soft mask, which that CTM places (ISO 32000-2 §11.6.5.2).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GsSelection {
    name: Vec<u8>,
    anchor: Option<[f64; 6]>,
}

impl GsSelection {
    fn push_ops(&self, out: &mut Vec<Op>, current: [f64; 6]) {
        let set = Op::new("gs", vec![Object::Name(self.name.clone())]);
        let concat = |m: Matrix| Op::new("cm", m.0.into_iter().map(num).collect());
        if let Some(origin) = self.anchor
            && origin != current
            && let (Some(inv), Some(undo)) = (Matrix(current).invert(), Matrix(origin).invert())
        {
            out.push(concat(Matrix(origin).then(&inv)));
            out.push(set);
            out.push(concat(Matrix(current).then(&undo)))
        } else {
            out.push(set)
        }
    }
}
/// The text-showing operators of one stream with their text, font, box and baseline.
pub(super) struct Shown {
    pub(super) op: usize,
    pub(super) extra_ops: Vec<usize>,
    /// Encoded glyphs, not bytes or Unicode characters (a ligature can represent several).
    pub(super) glyph_count: usize,
    /// A glyph has an outline, or its font could not establish that it is empty.
    pub(super) may_draw_outline: bool,
    /// Advance in text space, including spacing and TJ adjustments.
    pub(super) advance: f64,
    pub(super) tracking: f64,
    /// The text matrix where it starts (text space), and the state there and at its `BT`.
    pub(super) tm: Matrix,
    pub(super) tlm: Matrix,
    pub(super) state: Ts,
    pub(super) bt_op: usize,
    pub(super) bt_state: Ts,
    pub(super) text: String,
    pub(super) rect: [f64; 4],
    /// Its box along and across its baseline (see [`TextLine::frame`]).
    pub(super) frame: [f64; 4],
    /// The boxes of its words (see [`TextLine::ink`]).
    pub(super) ink: Vec<[f64; 4]>,
    pub(super) baseline: f64,
    pub(super) start_x: f64,
    end_x: f64,
    end_y: f64,
    pub(super) bt: usize,
    pub(super) font: Vec<u8>,
    pub(super) base_font: String,
    pub(super) face: Option<String>,
    pub(super) size: f64,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) slanted: bool,
    pub(super) visual_order: bool,
    pub(super) decodable: bool,
    pub(super) scope: Option<usize>,
    pub(super) paint: Paint,
    pub(super) containers: Vec<usize>,
    pub(super) logical_order: bool,
    pub(super) actual_text: bool,
    /// Set when a `/PCSoft` or `/PCHard` marker was seen since the previous text line.
    pub(super) soft_break: bool,
    pub(super) hard_break: bool,
    /// The `/N` a `/PCSoft` marker carried: how many separator characters the wrap consumed (0
    /// for a Chinese/Japanese word split). Meaningless unless `soft_break` is set; 1 for a
    /// `/PCSoft` with no `/N` (a file saved before this was tracked, or by another writer),
    /// matching the single space a rejoin always used before #2529.
    pub(super) soft_gap: usize,
    pub(super) edited: Option<usize>,
}

/// Where the previous run of a line ended: its text object, baseline direction, offset across
/// the baseline, end along it and size.
#[derive(Clone, Copy)]
pub(super) struct Pen {
    pub(super) bt: usize,
    dir: (f64, f64),
    across: f64,
    end: f64,
    pub(super) size: f64,
    vertical: bool,
}

impl Shown {
    fn coordinates(&self) -> ((f64, f64), f64, f64) {
        let m = self.tm.then(&self.state.ctm);
        let axis = self.state.vertical.map_or_else(|| direction(&m), |speed| unit(m.0[2] * speed.signum(), m.0[3] * speed.signum()));
        let (along, height) = to_frame(axis, (self.start_x, self.baseline));
        (axis, along, height)
    }
}
impl Pen {
    pub(super) fn after(s: &Shown) -> Self {
        let (dir, _, across) = s.coordinates();
        let end = to_frame(dir, (s.end_x, s.end_y)).0;
        Self { vertical: s.state.vertical.is_some(), bt: s.bt, size: 1f64.max(s.size), end, across, dir }
    }
    pub(super) fn continues(&self, s: &Shown, reach: f64) -> (bool, f64) {
        let ((dx, dy), at, row) = s.coordinates();
        let advance = at - self.end;
        let orientation = (self.dir.0 - dx).abs().max((self.dir.1 - dy).abs());
        let aligned = self.vertical == s.state.vertical.is_some() && orientation < 0.001 && (row - self.across).abs() < 0.3 * self.size;
        (aligned && advance > -self.size && advance < reach * self.size, advance)
    }
}
fn tracking(gaps: &mut [f64], cap: f64) -> f64 {
    let idx = gaps.len() / 3;
    if idx == 0 {
        return 0.;
    }
    let (_, &mut width, _) = gaps.select_nth_unstable_by(idx, f64::total_cmp);
    if width.is_finite() && width > 0. && width <= cap { width } else { 0. }
}
fn positioned_tracking(shown: &mut [Shown]) {
    let mut gaps = Vec::new();
    for run in shown.chunk_by_mut(|l, r| {
        l.glyph_count == 1
            && r.glyph_count == 1
            && l.scope == r.scope
            && l.font == r.font
            && l.state.scale == r.state.scale
            && l.state.char_spacing == r.state.char_spacing
            && (l.size - r.size).abs() <= 0.01
            && Pen::after(l).continues(r, 1.5).0
    }) {
        if run.len() < 4 {
            continue;
        }
        gaps.clear();
        for (l, r) in run.iter().zip(run.iter().skip(1)) {
            if !l.text.trim().is_empty() && !r.text.trim().is_empty() {
                gaps.push(Pen::after(l).continues(r, 0.).1)
            }
        }
        if let Some((first, rest)) = run.split_first_mut() {
            let amount = tracking(&mut gaps, first.size * first.state.scale.abs() / 2.);
            for show in rest {
                show.tracking = amount
            }
        }
    }
}
/// The graphics state carried from one of a page's content streams to the next: the streams
/// are one stream in pieces (§7.8.2), so a `cm` (AutoCAD scales the whole page in the first
/// stream), an unbalanced `q`, the font and the colour still apply in the streams after it.
pub(super) struct Carry {
    pub(super) ts: Ts,
    /// Each saved state with the text and text line matrices: inside a text object `q`/`Q`
    /// save and restore them too (ISO 32000-2 §9.4.1, as corrected by the PDF Association's
    /// errata, issue 368), as the renderer does.
    pub(super) stack: Vec<(Ts, Matrix, Matrix)>,
    pub(super) marked: Vec<Option<usize>>,
    /// For each open marked-content sequence, its optional content group when it is `/OC`.
    pub(super) layers: Vec<Option<Vec<u8>>>,
    /// Bytes of glyph text the rest of the page may still produce (see [`MAX_PAGE_TEXT`]).
    pub(super) text_left: usize,
    pub(super) containers: Rc<super::containers::Containers>,
    /// The operator indices of the `Do`s, from the page down, that draw these operators.
    pub(super) at: Vec<usize>,
    /// Whether the last run ended in a space read from a gap, with the next operator a `Tj` or
    /// `TJ` that may start with the space glyph that gap widened.
    pub(super) gap_space: bool,
}

/// The most glyph text one page's extraction produces, in bytes. A ToUnicode destination is
/// copied for every glyph showing its code, so a small page can otherwise expand into gigabytes;
/// real pages hold far less (a whole novel is about 1 MB).
const MAX_PAGE_TEXT: usize = 16 << 20;

impl Carry {
    pub(super) fn new() -> Self {
        Self {
            ts: Ts {
                ctm: Matrix::IDENTITY,
                scale: 1.,
                gs: Gs::default(),
                leading: 0.,
                size: 0.,
                rise: 0.,
                word_spacing: 0.,
                char_spacing: 0.,
                clip: None,
                vertical: None,
                font: None,
                face: None,
                unreadable: None,
                fill: vec![],
                stroke: vec![],
                line_width: None,
                dash: Default::default(),
                line_cap: 0,
                render_mode: 0,
                ext_gstate: vec![],
            },
            gap_space: false,
            text_left: MAX_PAGE_TEXT,
            containers: Default::default(),
            at: vec![],
            marked: vec![],
            layers: vec![],
            stack: vec![],
        }
    }
    fn charge(&mut self, n: usize) -> Result<(), EditError> {
        self.text_left = self.text_left.checked_sub(n).ok_or_else(|| EditError::Invalid("the page's text is too large to read".into()))?;
        Ok(())
    }
}
/// A font resource's metrics, fallback face and vertical advance (see [`Ts`]), read once per page.
/// The advance is an error message when the font's writing mode can't be read.
type CachedFont = (Rc<Metrics>, Option<String>, Result<Option<f64>, String>);

#[cfg(test)]
thread_local! {
    /// Font metrics built by [`interpret`] on this thread, for the test that keeps font aliases
    /// sharing one set.
    pub(crate) static METRICS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A `Do` met while interpreting: its operator index, XObject name and the state there.
type Invocation = (usize, Vec<u8>, Ts);

#[derive(Default)]
struct MarkedContent {
    regions: Vec<Option<usize>>,
    layers: Vec<Option<Vec<u8>>>,
    // The `/PCEdLine` sequences around the text (a replacement mixing fonts), innermost last.
    edited: Vec<Option<usize>>,
    actual_text: Vec<Option<(usize, usize, String)>>,
}

fn actual(doc: &Document, op: &Op, properties: &Dict) -> Option<String> {
    let mut holder = None;
    let value = op.operands.get(1)?;
    let obj = match value {
        Object::Name(name) => properties.get(name)?,
        _ => value,
    };
    let dict = super::dict_in_place(doc, obj, &mut holder)?;
    let Object::String(text) = dict.get(b"ActualText")? else { return None };
    (text.bytes.len() <= 4_000_000).then(|| text.to_text())
}
impl MarkedContent {
    fn open(&mut self, tag: Option<&[u8]>, op: &Op, index: usize, at: usize, body: Option<String>) {
        let group = match tag {
            Some(b"P" | b"H" | b"H1" | b"H2" | b"H3" | b"H4" | b"H5" | b"H6" | b"LI" | b"TD" | b"TH") => Some(index),
            _ => self.regions.last().copied().flatten(),
        };
        let edit = match tag {
            Some(b"PCEdLine") => Some(index),
            _ => self.edited.last().copied().flatten(),
        };
        let layer = match tag {
            Some(b"OC") if op.is("BDC") => Some(op.name(1).map_or_else(|| format!("@{index}").into_bytes(), Vec::from)),
            _ => None,
        };
        self.regions.push(group);
        self.edited.push(edit);
        self.layers.push(layer);
        self.actual_text.push(body.map(|logical| (at, index, logical)))
    }
    fn close(&mut self, at: usize, items: &mut Vec<Shown>) {
        self.edited.pop();
        self.regions.pop();
        self.layers.pop();
        let Some(Some((from, start, text))) = self.actual_text.pop() else { return };
        if from >= items.len() {
            return;
        }
        let (before, after) = items.split_at_mut(from + 1);
        let Some(head) = before.last_mut() else { return };
        for piece in after {
            head.rect = union(head.rect, piece.rect);
            head.frame = union(head.frame, piece.frame);
            head.extra_ops.push(piece.op);
            head.extra_ops.append(&mut piece.extra_ops);
            head.glyph_count += piece.glyph_count;
            head.ink.append(&mut piece.ink);
        }
        if head.glyph_count == 0 {
            items.truncate(from);
            return;
        }
        head.text = text;
        head.actual_text = true;
        head.logical_order = head.text.chars().any(crate::bidi::is_rtl);
        head.extra_ops.extend([start, at]);
        head.start_x = head.rect[0];
        head.end_x = head.rect[2];
        head.end_y = head.baseline;
        let transform = head.tm.then(&head.state.ctm);
        head.advance = (head.rect[2] - head.rect[0]) / transform.0[0].abs().max(1.0e-6);
        items.truncate(from + 1);
    }
}

fn whitespace(text: Option<&str>) -> bool {
    text.is_some_and(|s| !s.is_empty() && s.chars().all(char::is_whitespace))
}
fn array_tracking(parts: &[Object], m: &Metrics, t: &Ts) -> f64 {
    if t.vertical.is_some() || !parts.iter().any(|p| p.as_f64().is_some()) {
        return 0.;
    }
    let mut distances = vec![];
    let mut from = None;
    for piece in parts {
        if let Object::String(encoded) = piece {
            for (code, n) in m.codes(&encoded.bytes) {
                if m.is_space(code, n) || whitespace(m.text_of(code).as_deref()) {
                    from = None;
                    continue;
                }
                if let Some(gap) = from.replace(0.) {
                    distances.push(gap)
                }
            }
        } else if let (Some(n), Some(distance)) = (piece.as_f64(), from.as_mut()) {
            *distance -= n / 1000. * t.size * t.scale
        }
    }
    tracking(&mut distances, t.size * t.scale.abs() * 0.5)
}
#[derive(Default)]
struct Decoded {
    cursor: f64,
    half: f64,
    words: Vec<(f64, f64)>,
    joined: bool,
    space: bool,
    text: String,
    count: usize,
    missing: bool,
    outline: bool,
}
impl Decoded {
    fn shift(&mut self, units: f64, t: &Ts, kern: f64, carry: &mut Carry) -> Result<(), EditError> {
        let step = -units / 1000. * t.size;
        let (delta, separate, split) = if t.vertical.is_some() {
            (step, -step > 0.2 * t.size, step.abs() > 0.2 * t.size.abs())
        } else {
            let dx = step * t.scale;
            let threshold = (t.size * t.scale).abs() / 5.;
            (dx, dx - kern > threshold, dx - kern > threshold || dx < -threshold)
        };
        if separate && !self.text.ends_with(' ') {
            carry.charge(1)?;
            self.text.push(' ');
            self.space = true
        }
        self.joined &= !split;
        self.cursor += delta;
        Ok(())
    }
    fn read(&mut self, bytes: &[u8], t: &Ts, m: &Metrics, carry: &mut Carry) -> Result<(), EditError> {
        let clipping = matches!(t.render_mode, 4..=7) && t.size != 0. && t.scale != 0.;
        for (code, n) in m.codes(bytes) {
            self.count += 1;
            if clipping && !self.outline {
                self.outline = m.past_allowance || m.codespaces_dropped || m.has_outline(code) != Some(false)
            }
            let glyph = m.text_of(code);
            let word_space = m.is_space(code, n);
            let blank = word_space || whitespace(glyph.as_deref());
            if let Some(raw) = glyph.as_deref() {
                let text = if self.space { raw.strip_prefix(' ').unwrap_or(raw) } else { raw };
                carry.charge(text.len())?;
                self.text.push_str(text);
            } else {
                self.missing = true
            }
            self.space = false;
            let extra = if word_space { t.word_spacing } else { 0. };
            let width = m.width(code) * t.size;
            let (extent, step) = match t.vertical {
                None => (width * t.scale, (width + t.char_spacing + extra) * t.scale),
                Some(down) => {
                    self.half = self.half.max((width * t.scale).abs() * 0.5);
                    (down * t.size, down * t.size + (t.char_spacing + extra))
                }
            };
            if !blank {
                let edge = self.cursor + extent;
                let (lo, hi) = (self.cursor.min(edge), self.cursor.max(edge));
                if self.joined
                    && let Some((start, end)) = self.words.last_mut()
                {
                    *start = start.min(lo);
                    *end = end.max(hi)
                } else {
                    self.words.push((lo, hi))
                }
            }
            self.cursor += step;
            self.joined = !blank;
        }
        Ok(())
    }
}
fn move_by(m: Matrix, x: f64, y: f64) -> Matrix {
    Matrix([1., 0., 0., 1., x, y]).then(&m)
}
enum Break {
    Soft(usize),
    Hard,
}
struct Cursor {
    current: Ts,
    pen: Matrix,
    line: Matrix,
    begin: (usize, Ts),
    serial: usize,
    break_at: Option<Break>,
    marked: MarkedContent,
}
impl Cursor {
    fn set_line(&mut self, line: Matrix) {
        self.pen = line;
        self.line = line
    }
    fn show(&mut self, op: &Op, i: usize, carry: &mut Carry) -> Result<Option<Shown>, EditError> {
        if op.is("\"") {
            if let Some(w) = op.num(0) {
                self.current.word_spacing = w
            }
            if let Some(c) = op.num(1) {
                self.current.char_spacing = c
            }
        }
        if op.is("\"") || op.is("'") {
            self.set_line(move_by(self.line, 0., -self.current.leading))
        }
        let t = &self.current;
        let Some((name, m)) = &t.font else { return Ok(None) };
        let Some(value) = op.operands.last() else { return Ok(None) };
        let parts = if op.is("TJ") { value.as_array().map(Vec::as_slice).unwrap_or_default() } else { std::slice::from_ref(value) };
        let kern = array_tracking(parts, m, t);
        let mut run = Decoded { space: std::mem::take(&mut carry.gap_space), ..Default::default() };
        for token in parts {
            if let Object::String(s) = token {
                run.read(&s.bytes, t, m, carry)?
            } else if let Some(amount) = token.as_f64() {
                run.shift(amount, t, kern, carry)?
            }
        }
        let tm = self.pen;
        let vertical = t.vertical.is_some();
        let distance = run.cursor;
        self.pen = if vertical { move_by(tm, 0., distance) } else { move_by(tm, distance, 0.) };
        if run.count == 0
            && !self.marked.actual_text.iter().any(Option::is_some)
            && !parts.iter().any(|item| matches!(item,Object::String(v)if !v.bytes.is_empty()))
        {
            return Ok(None);
        }
        carry.gap_space = run.space;
        let axes = tm.then(&t.ctm);
        let (start_x, baseline) = axes.apply(0., t.rise);
        let (end_x, end_y) = self.pen.then(&t.ctm).apply(0., t.rise);
        let quad = |a, b| {
            let local = if vertical {
                [-run.half, t.rise + a, run.half, t.rise + b]
            } else {
                [a, t.rise + m.descent * t.size, b, t.rise + m.ascent * t.size]
            };
            vertices(local).map(|[x, y]| axes.apply(x, y).into())
        };
        let corners: [Point; 4] = quad(0., distance);
        let dir = direction(&axes);
        let frame = bounds(corners.map(|p| Point::from(to_frame(dir, p.into()))).iter());
        let ink = run.words.into_iter().map(|(a, b)| bounds(quad(a, b).iter())).collect();
        let scaled = axes.0[2].hypot(axes.0[3]) * t.size;
        let line_break = self.break_at.take();
        Ok(Some(Shown {
            op: i,
            bt: self.serial,
            bt_op: self.begin.0,
            bt_state: self.begin.1.clone(),
            state: t.clone(),
            tm,
            tlm: self.line,
            rect: bounds(corners.iter()),
            frame,
            ink,
            start_x,
            end_x,
            baseline,
            end_y,
            advance: if vertical { distance * t.scale } else { distance },
            tracking: 0.,
            size: if scaled > 0. { scaled } else { t.size },
            glyph_count: run.count,
            text: run.text,
            decodable: !run.missing,
            may_draw_outline: run.outline,
            font: name.clone(),
            face: t.face.clone(),
            base_font: m.base_font.clone(),
            bold: m.bold,
            italic: m.italic,
            slanted: m.slanted,
            visual_order: m.visual_order,
            scope: self.marked.regions.last().copied().flatten(),
            edited: self.marked.edited.last().copied().flatten(),
            hard_break: matches!(line_break, Some(Break::Hard)),
            soft_break: matches!(line_break, Some(Break::Soft(_))),
            soft_gap: if let Some(Break::Soft(n)) = line_break { n } else { 1 },
            paint: Paint { gs: t.gs.clone(), layers: self.marked.layers.iter().filter_map(Clone::clone).collect() },
            extra_ops: vec![],
            containers: vec![],
            logical_order: false,
            actual_text: false,
        }))
    }
}

#[derive(Default)]
struct Path {
    parts: Vec<[f64; 4]>,
    bad: bool,
    armed: bool,
}
impl Path {
    fn feed(&mut self, op: &Op, state: &mut Ts) {
        match op.op.as_slice() {
            b"re" => {
                let Some([x, y, w, h]) = op.nums::<4>() else {
                    self.bad = true;
                    return;
                };
                let mut box_ = union([x, y, x, y], [x + w, y + h, x + w, y + h]);
                if self.parts.len() == MAX_CLIP_PARTS {
                    box_ = self.parts.drain(..).fold(box_, union)
                }
                self.parts.push(box_);
                return;
            }
            b"W" | b"W*" => {
                self.armed = !self.parts.is_empty();
                return;
            }
            b"n" if self.armed && !self.bad => {
                if let Some(mut parts) = self.parts.iter().map(|rect| region(&state.ctm, *rect)).collect::<Option<Clip>>() {
                    parts.retain(|polygon| !polygon.is_empty());
                    state.clip = Some(if let Some(prev) = state.clip.as_ref() { clip_within(prev, &parts) } else { parts })
                }
            }
            _ => {}
        }
        self.parts.clear();
        self.bad = false;
        self.armed = false
    }
}
fn load_font(doc: &Document, source: Option<&Object>) -> CachedFont {
    #[cfg(test)]
    METRICS_BUILT.with(|v| v.set(v.get() + 1));
    let mut held = None;
    let Some(dict) = source.and_then(|o| super::dict_in_place(doc, o, &mut held)) else { return (Rc::new(Metrics::fallback()), None, Ok(None)) };
    let metrics = Rc::new(Metrics::from_dict(doc, dict));
    let label = is_type3_fallback(dict).then(|| metrics.base_font.clone());
    (metrics, label, vertical_advance(doc, dict).map_err(|e| e.to_string()))
}
struct Resources<'a> {
    doc: &'a Document,
    fonts: &'a Dict,
    states: &'a Dict,
    names: &'a mut HashMap<Vec<u8>, CachedFont>,
    aliases: HashMap<craft_pdf::cos::ObjRef, CachedFont>,
}
impl Resources<'_> {
    fn select(&mut self, name: &[u8], state: &mut Ts) {
        let font = if let Some(entry) = self.names.get(name) {
            entry
        } else {
            let source = self.fonts.get(name);
            let build = || load_font(self.doc, source);
            let value = match source.and_then(Object::as_ref) {
                Some(id) => self.aliases.entry(id).or_insert_with(build).clone(),
                None => build(),
            };
            self.names.entry(name.to_vec()).or_insert(value)
        };
        state.font = Some((name.to_vec(), Rc::clone(&font.0)));
        state.face.clone_from(&font.1);
        state.unreadable = font.2.as_ref().err().map(|e| Rc::from(e.as_str()));
        state.vertical = font.2.as_ref().ok().copied().flatten()
    }
    fn external(&self, name: &[u8], state: &mut Ts) {
        let mut held = None;
        let dict = self.states.get(name).and_then(|o| super::dict_in_place(self.doc, o, &mut held));
        let anchor = dict.and_then(|d| d.get(b"SMask")).filter(|value| self.doc.resolve(value).as_dict().is_some()).map(|_| state.ctm.0);
        let list = &mut state.ext_gstate;
        if let Some(at) = list.iter().position(|s| s.name == name) {
            list.remove(at);
        } else if list.len() == MAX_GS {
            list.remove(0);
        }
        list.push(GsSelection { name: name.to_vec(), anchor });
        let Some(dict) = dict else { return };
        state.gs.apply(self.doc, dict);
        if let Some(n) = dict.get(b"LW").and_then(|v| number(self.doc, v)) {
            state.line_width = Some(n)
        }
        if let Some(v) = dict.get(b"D")
            && let Some(args) = self.doc.resolve(v).as_array()
            && let Some(pattern) = dash(self.doc, args)
        {
            state.dash = pattern
        }
        state.cap(self.doc, dict.get(b"LC"));
    }
}
impl Ts {
    fn cap(&mut self, doc: &Document, source: Option<&Object>) {
        if let Some(n @ 0..=2) = source.and_then(|item| doc.resolve(item).as_int()) {
            self.line_cap = n
        }
    }
    fn adjust(&mut self, op: &Op, res: &mut Resources<'_>) {
        match op.op.as_slice() {
            b"Tf" => {
                if let Some(pt) = op.num(1) {
                    self.size = pt
                }
                if let Some(font) = op.name(0) {
                    res.select(font, self)
                }
            }
            b"Tc" => self.char_spacing = op.num(0).unwrap_or_default(),
            b"Tw" => self.word_spacing = op.num(0).unwrap_or_default(),
            b"Ts" => self.rise = op.num(0).unwrap_or_default(),
            b"TL" => self.leading = op.num(0).unwrap_or_default(),
            b"Tz" => self.scale = op.num(0).map_or(1., |v| v / 100.),
            b"Tr" => self.render_mode = op.operands.first().and_then(Object::as_int).unwrap_or(-1),
            b"cm" => {
                if let Some(matrix) = op.nums() {
                    self.ctm = Matrix(matrix).then(&self.ctm)
                }
            }
            b"gs" => {
                if let Some(name) = op.name(0) {
                    res.external(name, self)
                }
            }
            b"J" => self.cap(res.doc, op.operands.first()),
            b"w" => {
                if let Some(value) = op.num(0).filter(|v| v.is_finite()) {
                    self.line_width = Some(value)
                }
            }
            b"d" => {
                if let Some(pattern) = dash(res.doc, &op.operands) {
                    self.dash = pattern
                }
            }
            b"g" | b"k" | b"rg" | b"cs" | b"sc" | b"scn" | b"G" | b"K" | b"RG" | b"CS" | b"SC" | b"SCN" => {
                let (target, space) =
                    if op.op.first().is_some_and(u8::is_ascii_uppercase) { (&mut self.stroke, "CS") } else { (&mut self.fill, "cs") };
                if matches!(op.op.as_slice(), b"sc" | b"scn" | b"SC" | b"SCN") && target.first().is_some_and(|item| item.is(space)) {
                    target.truncate(1)
                } else {
                    target.clear()
                }
                target.push(op.clone())
            }
            _ => {}
        }
    }
}
pub(super) fn interpret(
    doc: &Document,
    ops: &[Op],
    resources: &Dict,
    cache: &mut HashMap<Vec<u8>, CachedFont>,
    carry: &mut Carry,
    mut invoked: Option<&mut Vec<Invocation>>,
    // `Some(properties)`: read `/ActualText`, looking named property lists up in `properties`.
    logical_text: Option<&Dict>,
) -> Result<Vec<Shown>, EditError> {
    let (mut font, mut states) = (None, None);
    let empty = Dict::new();
    let mut res = Resources {
        doc,
        names: cache,
        aliases: HashMap::new(),
        fonts: super::resource_dict(doc, resources, b"Font", &mut font).unwrap_or(&empty),
        states: super::resource_dict(doc, resources, b"ExtGState", &mut states).unwrap_or(&empty),
    };
    let mut cursor = Cursor {
        current: carry.ts.clone(),
        begin: (0, carry.ts.clone()),
        serial: 0,
        pen: Matrix::IDENTITY,
        line: Matrix::IDENTITY,
        break_at: None,
        marked: MarkedContent { regions: std::mem::take(&mut carry.marked), layers: std::mem::take(&mut carry.layers), ..Default::default() },
    };
    let mut path = Path::default();
    let mut shown = vec![];
    for (at, op) in ops.iter().enumerate() {
        let key = op.op.as_slice();
        carry.gap_space &= matches!(key, b"TJ" | b"Tj");
        path.feed(op, &mut cursor.current);
        match key {
            b"q" => {
                if carry.stack.len() >= 4096 {
                    return Err(EditError::Invalid("too many nested graphics states while reading page text".into()));
                }
                carry.stack.push((cursor.current.clone(), cursor.pen, cursor.line))
            }
            b"Q" => {
                if let Some((saved, p, l)) = carry.stack.pop() {
                    cursor.current = saved;
                    cursor.pen = p;
                    cursor.line = l
                }
            }
            b"BT" => {
                cursor.serial += 1;
                cursor.begin = (at, cursor.current.clone());
                cursor.set_line(Matrix::IDENTITY)
            }
            b"Tm" => {
                if let Some(matrix) = op.nums() {
                    cursor.set_line(Matrix(matrix))
                }
            }
            b"T*" => cursor.set_line(move_by(cursor.line, 0., -cursor.current.leading)),
            b"TD" | b"Td" => {
                if let Some([x, y]) = op.nums() {
                    if op.is("TD") {
                        cursor.current.leading = -y
                    }
                    cursor.set_line(move_by(cursor.line, x, y))
                }
            }
            b"BMC" | b"BDC" => {
                if cursor.marked.regions.len() >= 16_384 {
                    return Err(EditError::Invalid("too many nested marked-content sequences".into()));
                }
                let tag = op.name(0);
                match tag {
                    Some(b"PCSoft") => {
                        let count = op
                            .operands
                            .get(1)
                            .and_then(Object::as_dict)
                            .and_then(|d| d.get(b"N"))
                            .and_then(Object::as_int)
                            .and_then(|n| usize::try_from(n).ok())
                            .unwrap_or(1);
                        carry.charge(count)?;
                        cursor.break_at = Some(Break::Soft(count))
                    }
                    Some(b"PCHard") => cursor.break_at = Some(Break::Hard),
                    _ => {}
                }
                let value = logical_text.and_then(|props| actual(doc, op, props));
                if let Some(text) = &value {
                    carry.charge(text.len())?
                }
                cursor.marked.open(tag, op, at, shown.len(), value)
            }
            b"EMC" => cursor.marked.close(at, &mut shown),
            b"Do" => {
                if let Some(list) = invoked.as_deref_mut()
                    && let Some(name) = op.name(0)
                {
                    list.push((at, name.to_vec(), cursor.current.clone()))
                }
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                if let Some(run) = cursor.show(op, at, carry)? {
                    shown.push(run)
                }
            }
            _ => cursor.current.adjust(op, &mut res),
        }
    }
    carry.ts = cursor.current;
    carry.layers = cursor.marked.layers;
    carry.marked = cursor.marked.regions;
    shown.retain(|run| run.actual_text || run.glyph_count != 0);
    positioned_tracking(&mut shown);
    let mut index = carry.at.clone();
    let panels = &carry.containers;
    for run in &mut shown {
        index.push(run.op);
        run.containers = panels.membership(run.rect, &index);
        index.pop();
        run.containers.retain(|id| !panels.hugs(*id, run.rect) || panels.spans(*id, run.rect))
    }
    let mut hits = HashMap::new();
    for line in shown.chunk_by_mut(|a, b| {
        let [x, y, r, t] = a.rect;
        let [left, bottom, _, top] = b.rect;
        let height = (t - y).max(top - bottom);
        left >= x && left - r < height && ((t + y) - (bottom + top)).abs() < height
    }) {
        if line.len() < 2 {
            continue;
        }
        hits.clear();
        for id in line.iter().flat_map(|show| &show.containers) {
            *hits.entry(*id).or_insert(0usize) += 1
        }
        let n = line.len();
        for show in line {
            show.containers.retain(|id| hits.get(id) == Some(&n) || !panels.hugs(*id, show.rect))
        }
    }
    Ok(shown)
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    fn read(carry: &mut Carry, ops: &[Op]) -> Result<(), EditError> {
        let resources = Dict::new();
        interpret(&Document::new_empty(), ops, &resources, &mut HashMap::new(), carry, None, Some(&resources)).map(drop)
    }

    #[test]
    fn nested_graphics_and_marked_content_have_independent_limits() {
        for (op, limit) in [(Op::new("q", vec![]), 4096), (Op::new("BMC", vec![Object::name("Span")]), 16_384)] {
            let mut state = Carry::new();
            assert!(read(&mut state, &vec![op.clone(); limit]).is_ok());
            assert!(matches!(read(&mut state,&[op]),Err(EditError::Invalid(message)) if message.contains("too many nested")));
        }
    }

    #[test]
    fn logical_text_and_soft_breaks_share_the_page_budget_across_streams() {
        let mut state = Carry::new();
        state.text_left = 4;
        let mut properties = Dict::new();
        properties.set(b"ActualText".to_vec(), craft_pdf::cos::PdfString::text("abc"));
        assert!(read(&mut state, &[Op::new("BDC", vec![Object::name("Span"), Object::Dict(properties)]), Op::new("EMC", vec![])]).is_ok());
        assert_eq!(state.text_left, 1);
        let mut gap = Dict::new();
        gap.set(b"N".to_vec(), Object::Int(2));
        let excessive = Op::new("BDC", vec![Object::name("PCSoft"), Object::Dict(gap)]);
        assert!(matches!(read(&mut state,&[excessive]),Err(EditError::Invalid(message)) if message.contains("too large")));
    }
}
