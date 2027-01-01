use super::layout::{Flow, along_baseline, arrange_flow, compatible, continues, from_upright, to_upright, union, unrolled};
use super::{
    Affine, BezPath, BlendMode, ClipPath, Context, Device, Glyph, GlyphDrawMode, HashMap, Image, InterpreterCache, InterpreterSettings,
    InterpreterWarning, PageText, Paint, PathDrawMode, Pdf, Rect, Shape, SoftMask, TextFilter, TextGlyph, TransformExt, interpret_page,
};

/// Largest sine of the angle between a glyph's writing direction and a flow's for the glyph to be
/// laid out in that flow's frame. Turning an em box by θ moves its edges along the line by up to
/// h·sin θ, so below the layout's word-gap tolerance (`WORD_GAP` · h) the boxes still read as they
/// would unturned.
pub(super) const DIRECTION_TOLERANCE: f64 = WORD_GAP as f64;

/// A word gap is wider than the line's typical letter gap by this fraction of the line height.
pub(super) const WORD_GAP: f32 = 0.15;

/// A gap of this many heights between two glyphs of a line is wider than one run of text holds (`arrange` continues
/// a run across less than three heights), so it separates cells that share a baseline.
pub(super) const CELL_GAP: f32 = 3.0;

/// A glyph with its writing direction to the nearest quarter turn (right, down, left, up) and as
/// a unit vector.
pub(super) type Drawn = (usize, [f64; 2], TextGlyph);

#[derive(Default)]
pub(super) struct TextDevice {
    /// Every glyph in content order.
    pub(super) glyphs: Vec<Drawn>,
    /// How many marked content sequences are open.
    depth: usize,
    /// The outermost open `/ActualText` replacement, if any.
    actual: Option<ActualText>,
    /// The bounding boxes of the clip paths in force (view space), innermost last, each cut to the
    /// one before it: an outer bound on what can show.
    clips: Vec<Rect>,
    /// Every `/ActualText` replacement made on the page.
    pub(super) replaced: Vec<Replaced>,
    /// Visible page bounds in view space (`intersected_crop_box` after `initial_transform`).
    page: Rect,
    filter: TextFilter,
    excluded_depth: Option<usize>,
    partial_replacement: bool,
    /// What is left of [`MAX_ACTUAL_TEXT`] for this page.
    actual_budget: usize,
}

struct ActualText {
    depth: usize,
    text: String,
    glyphs: Vec<Drawn>,
    glyph_visibility: Visibility,
    /// Where text reads when it marks only paths or images, such as words drawn as outlines.
    painted: Option<Painted>,
    paint_visibility: Visibility,
}

#[derive(Clone, Copy, Default)]
enum Visibility {
    #[default]
    Complete,
    Cropped,
    Excluded,
}

impl Visibility {
    fn crop(&mut self) {
        if matches!(self, Self::Complete) {
            *self = Self::Cropped;
        }
    }
}

enum Replacement {
    Emit { glyph: Drawn, text: String, originals: Vec<Drawn> },
    KeepOriginals(Vec<Drawn>),
    Omit,
    MixedVisibility,
}

impl ActualText {
    fn new(depth: usize, text: String) -> Self {
        Self { depth, text, glyphs: Vec::new(), glyph_visibility: Visibility::Complete, painted: None, paint_visibility: Visibility::Complete }
    }

    fn finish(mut self, exclude_painted: bool) -> Replacement {
        match self.glyph_visibility {
            Visibility::Excluded if self.glyphs.is_empty() => return Replacement::Omit,
            Visibility::Excluded => return Replacement::MixedVisibility,
            Visibility::Cropped => return Replacement::KeepOriginals(self.glyphs),
            Visibility::Complete => {}
        }
        if self.glyphs.is_empty()
            && !exclude_painted
            && let Some(outline) = self.painted.and_then(Painted::outline)
        {
            match self.paint_visibility {
                Visibility::Excluded => return Replacement::MixedVisibility,
                Visibility::Cropped => return Replacement::Omit,
                Visibility::Complete => self.glyphs.push(outline),
            }
        }
        match replacement(&self.glyphs, &self.text) {
            Some(glyph) => Replacement::Emit { glyph, text: self.text, originals: self.glyphs },
            None => Replacement::KeepOriginals(self.glyphs),
        }
    }
}

/// An `/ActualText` replacement: the glyph standing for it in `TextDevice::glyphs` (none for an
/// empty replacement), its text, and the text and box of each replaced glyph that has Unicode of
/// its own.
pub(super) struct Replaced {
    pub(super) at: Option<usize>,
    pub(super) text: String,
    pub(super) originals: Vec<(String, [f32; 4])>,
}

/// Grid cell size, in points, for finding the glyphs drawn at a place.
const CELL: f32 = 8.0;

/// Most grid cells searched around one place: a glyph so tall its tolerance spans more is skipped.
const MAX_CELLS: i64 = 4096;

/// Most work (grid cells visited plus glyphs compared) the redraw dedupe in `TextDevice::finish`
/// may do on one page. A hostile page stacking ~10^5 glyphs and ~10^5 replacements at one spot
/// would otherwise make ~10^10 comparisons; past the budget the remaining replacements keep
/// their unmarked redraws (the text reads twice, as it would without `/ActualText`).
const MAX_REDRAW_WORK: usize = 1 << 22;

/// Most `/ActualText` bytes one page decodes and keeps. A span keeps its replacement twice (in the
/// glyph standing for it and in `replaced`), and a named property can be reused by any number of
/// spans, so each one is charged both copies up front. Past it a span is read as if it had no
/// replacement: its glyphs keep their own Unicode.
pub(super) const MAX_ACTUAL_TEXT: usize = 32 << 20;

/// Most replacement text bytes the redraw dedupe in `TextDevice::finish` copies on one page.
pub(super) const MAX_REDRAW_TEXT: usize = 1 << 22;

#[cfg(test)]
thread_local! {
    /// Replacement text bytes given to redraws on this thread.
    pub(super) static REDRAW_TEXT_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const MAX_GLYPH_EXTENT: f64 = 10_000.;
fn direction(x: f64, y: f64) -> [f64; 2] {
    let l = x.hypot(y);
    if l > 0. && l.is_finite() { [x / l, y / l] } else { [1., 0.] }
}
fn quarter_turn(x: f64, y: f64) -> usize {
    match (x.abs() >= y.abs(), x >= 0., y > 0.) {
        (true, true, _) => 0,
        (true, false, _) => 2,
        (false, _, true) => 1,
        _ => 3,
    }
}
fn projected([x, y]: [f64; 2], [u, v]: [f64; 2]) -> [f64; 2] {
    [x * u + y * v, y * u - x * v]
}
fn shape(text: String, axis: [f64; 2], quad: [[f32; 2]; 4]) -> Option<Drawn> {
    let mut r = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for [x, y] in quad {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        union(&mut r, &[x, y, x, y])
    }
    let [u, v] = axis;
    Some((quarter_turn(u, v), axis, TextGlyph { text, quad, rect: r, direction: axis.map(|d| d as f32) }))
}
struct Painted {
    axis: [f64; 2],
    lo: [f64; 2],
    hi: [f64; 2],
}
impl Painted {
    fn frame(axis: [f64; 2]) -> Self {
        Self { axis, lo: [f64::INFINITY; 2], hi: [f64::NEG_INFINITY; 2] }
    }
    fn include(&mut self, point: [f64; 2]) {
        for (i, n) in projected(point, self.axis).into_iter().enumerate() {
            self.lo[i] = self.lo[i].min(n);
            self.hi[i] = self.hi[i].max(n)
        }
    }
    fn draw(self, text: String, flip: bool) -> Option<Drawn> {
        let [a, b] = self.lo;
        let [c, d] = self.hi;
        let [u, v] = self.axis;
        let (near, far) = if flip { (b, d) } else { (d, b) };
        let quad = [[a, near], [c, near], [c, far], [a, far]].map(|p| projected(p, [u, -v]).map(|x| x as f32));
        shape(text, self.axis, quad)
    }
    fn outline(self) -> Option<Drawn> {
        if (0..2).any(|i| self.hi[i] - self.lo[i] > MAX_GLYPH_EXTENT) {
            return None;
        }
        self.draw(String::new(), false)
    }
}
fn replacement(run: &[Drawn], text: &str) -> Option<Drawn> {
    let (_, axis, first) = run.first()?;
    let mut frame = Painted::frame(*axis);
    for (_, u, g) in run {
        if !compatible(*axis, *u) {
            return None;
        }
        for p in g.quad {
            frame.include(p.map(f64::from))
        }
    }
    let y = |i: usize| projected(first.quad[i].map(f64::from), *axis)[1];
    let rise = y(0) - y(3);
    if frame.hi[1] - frame.lo[1] > 2. * rise.abs() {
        return None;
    }
    frame.draw(text.to_owned(), rise < 0.)
}
fn intersect(a: Rect, b: Rect) -> Rect {
    Rect { x0: a.x0.max(b.x0), y0: a.y0.max(b.y0), x1: a.x1.min(b.x1), y1: a.y1.min(b.y1) }
}
fn control_box(path: &BezPath, m: Affine) -> Option<Rect> {
    use kurbo::PathEl::*;
    let mut bounds: Option<Rect> = None;
    for el in path.elements() {
        let mut add = |p: kurbo::Point| {
            let q = m * p;
            if q.is_finite() {
                bounds = Some(bounds.map_or(Rect::from_points(q, q), |r| r.union_pt(q)))
            }
        };
        match *el {
            MoveTo(p) | LineTo(p) => add(p),
            QuadTo(p, q) => {
                add(p);
                add(q)
            }
            CurveTo(p, q, r) => {
                add(p);
                add(q);
                add(r)
            }
            ClosePath => continue,
        }
    }
    bounds
}
fn readable(t: &str) -> bool {
    t.chars().any(|c| !c.is_control())
}
fn tolerance(r: &[f32; 4]) -> f32 {
    (r[3] - r[1]).max(0.1) / 5.
}
fn grid_point(p: f32) -> i64 {
    (p / CELL).floor() as i64
}
impl TextDevice {
    pub(super) fn new() -> Self {
        let inf = f64::INFINITY;
        Self { page: Rect::new(-inf, -inf, inf, inf), actual_budget: MAX_ACTUAL_TEXT, ..Self::default() }
    }

    #[cfg(test)]
    pub(super) fn collecting_actual_text(&self) -> bool {
        self.actual.is_some()
    }

    fn paint(&mut self, b: Rect, m: Affine, hidden: bool) {
        let Some(actual) = self.actual.as_mut() else { return };
        let visible = intersect(self.page, b);
        if visible.width() < 0. || visible.height() < 0. {
            actual.paint_visibility.crop();
            return;
        }
        let image = self.clips.last().map_or(visible, |&clip| intersect(visible, clip));
        if image.width() < 0. || image.height() < 0. {
            return;
        }
        if hidden {
            actual.paint_visibility = Visibility::Excluded;
            return;
        }
        let area = actual.painted.get_or_insert_with(|| {
            let [x, y, ..] = m.as_coeffs();
            Painted::frame(direction(x, y))
        });
        for x in [image.x0, image.x1] {
            for y in [image.y0, image.y1] {
                area.include([x, y])
            }
        }
    }
    fn end_actual_text(&mut self) {
        let Some(actual) = self.actual.take() else { return };
        match actual.finish(self.filter.painted) {
            Replacement::Emit { glyph, text, originals } => {
                let at = readable(&text).then(|| {
                    self.glyphs.push(glyph);
                    self.glyphs.len() - 1
                });
                let originals = originals.into_iter().filter_map(|(_, _, v)| readable(&v.text).then_some((v.text, v.rect))).collect();
                self.replaced.push(Replaced { originals, at, text });
            }
            Replacement::KeepOriginals(glyphs) => self.glyphs.extend(glyphs.into_iter().filter(|v| readable(&v.2.text))),
            Replacement::Omit => {}
            Replacement::MixedVisibility => self.partial_replacement = true,
        }
    }
    pub(super) fn finish(&mut self) {
        self.end_actual_text();
        if self.replaced.is_empty() {
            return;
        }
        let mut used = vec![false; self.glyphs.len()];
        for span in &self.replaced {
            if let Some(i) = span.at {
                used[i] = true
            }
        }
        let mut index = HashMap::<_, Vec<usize>>::new();
        for (i, (_, _, g)) in self.glyphs.iter().enumerate() {
            if !used[i] {
                index.entry((grid_point(g.rect[0]), grid_point(g.rect[1]))).or_default().push(i)
            }
        }
        let mut hits = Vec::new();
        let mut allowance = MAX_REDRAW_WORK;
        'span: for (key, r) in self.replaced.iter().enumerate() {
            let Some((_, first)) = r.originals.first() else { continue };
            let radius = tolerance(first);
            let cells = |v: f32| grid_point(v - radius)..=grid_point(v + radius);
            let (xs, ys) = (cells(first[0]), cells(first[1]));
            let count = |range: &std::ops::RangeInclusive<i64>| range.end().saturating_sub(*range.start()).saturating_add(1);
            if count(&xs).saturating_mul(count(&ys)) > MAX_CELLS {
                continue;
            }
            let cost = r.originals.len().saturating_mul(2).saturating_add(1);
            for x in xs {
                for y in ys.clone() {
                    if allowance == 0 {
                        break 'span;
                    }
                    allowance -= 1;
                    let Some(indices) = index.get(&(x, y)) else { continue };
                    for &start in indices {
                        if cost > allowance {
                            break 'span;
                        }
                        allowance -= cost;
                        let end = start.saturating_add(r.originals.len());
                        if end > used.len() || used[start..end].contains(&true) {
                            continue;
                        }
                        if self.glyphs[start..end]
                            .iter()
                            .zip(&r.originals)
                            .all(|((_, _, g), (s, rect))| g.text == *s && (0..2).all(|axis| (rect[axis] - g.rect[axis]).abs() < tolerance(rect)))
                        {
                            used[start..end].fill(true);
                            hits.push((start, end, key))
                        }
                    }
                }
            }
        }
        if hits.is_empty() {
            return;
        }
        hits.sort_unstable();
        let mut output = Vec::with_capacity(self.glyphs.len());
        let mut input = std::mem::take(&mut self.glyphs).into_iter();
        let mut remaining = MAX_REDRAW_TEXT;
        let mut pos = 0;
        for (start, end, key) in hits {
            output.extend(input.by_ref().take(start - pos));
            pos = end;
            let n = end - start;
            let s = &self.replaced[key].text;
            if s.len() <= remaining {
                remaining -= s.len();
                #[cfg(test)]
                REDRAW_TEXT_BYTES.with(|v| v.set(v.get() + s.len()));
                let merged = replacement(&input.as_slice()[..n], s);
                if merged.is_some() || !readable(s) {
                    if readable(s) {
                        output.extend(merged)
                    }
                    input.nth(n - 1);
                    continue;
                }
            }
            output.extend(input.by_ref().take(n));
        }
        output.extend(input);
        self.glyphs = output
    }
}
pub(super) fn ligature_letters(text: String) -> String {
    const LATIN: [&str; 7] = ["ff", "fi", "fl", "ffi", "ffl", "st", "st"];
    if !text.chars().any(|c| ('\u{fb00}'..='\u{fb06}').contains(&c)) {
        return text;
    }
    let mut value = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{fb00}'..='\u{fb06}' => value.push_str(LATIN[c as usize - 0xfb00]),
            _ => value.push(c),
        }
    }
    value
}
static TRACE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("SKAF_TEXT_DEBUG").is_some());

impl<'a> Device<'a> for TextDevice {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn pop_transparency_group(&mut self) {}
    fn push_clip_path(&mut self, clip: &ClipPath) {
        let rect = clip.path.bounding_box();
        self.clips.push(self.clips.last().map_or(rect, |&old| intersect(old, rect)))
    }
    fn pop_clip_path(&mut self) {
        let _ = self.clips.pop();
    }
    fn draw_path(&mut self, path: &BezPath, m: Affine, _: &Paint<'a>, _: &PathDrawMode) {
        if self.actual.is_none() {
            return;
        }
        if let Some(bounds) = control_box(path, m) {
            self.paint(bounds, m, self.excluded_depth.is_some())
        }
    }
    fn draw_image(&mut self, image: Image<'a, '_>, m: Affine) {
        if self.actual.is_some() {
            let area = Rect::new(0., 0., image.width().into(), image.height().into());
            let bounds = m.transform_rect_bbox(area);
            if bounds.is_finite() {
                self.paint(bounds, m, self.filter.images || self.excluded_depth.is_some())
            }
        }
    }
    fn begin_marked_content(&mut self, tag: &[u8], mcid: Option<i32>) {
        self.depth = self.depth.saturating_add(1);
        if self.filter.excludes(tag, mcid) {
            self.excluded_depth.get_or_insert(self.depth);
        }
    }
    fn actual_text(&mut self, raw: &[u8]) {
        if self.excluded_depth.is_some() || self.actual.is_some() || raw.len() > self.actual_budget {
            return;
        }
        let s = craft_pdf::cos::PdfString::literal(raw).to_text();
        let original = raw.len().max(1);
        if let Some(n) = self.actual_budget.checked_sub(original.max(s.len().saturating_mul(2))) {
            self.actual_budget = n;
            self.actual = Some(ActualText::new(self.depth, s))
        } else {
            self.actual_budget = self.actual_budget.saturating_sub(original)
        }
    }
    fn end_marked_content(&mut self) {
        let depth = self.depth;
        self.depth = depth.saturating_sub(1);
        if self.actual.as_ref().is_some_and(|actual| actual.depth == depth) {
            self.end_actual_text()
        }
        self.excluded_depth = self.excluded_depth.filter(|&n| n != depth);
    }
    fn begin_annotations(&mut self) {
        self.end_actual_text()
    }
    fn draw_glyph(&mut self, g: &Glyph<'a>, ctm: Affine, font: Affine, _: &Paint<'a>, mode: &GlyphDrawMode) {
        use craft_pdf::interpret::hayro_cmap::BfString;
        let replacing = self.actual.is_some();
        if self.excluded_depth.is_some() || self.filter.images && matches!(mode, GlyphDrawMode::Invisible) {
            if let Some(actual) = &mut self.actual {
                actual.glyph_visibility = Visibility::Excluded;
            }
            return;
        }
        let m = ctm * font;
        let text = match g.as_unicode() {
            Some(BfString::Char(c)) => String::from(c),
            Some(BfString::String(v)) => v,
            None if replacing => String::new(),
            None => {
                if *TRACE {
                    eprintln!("Skaf unmapped glyph {:?}", m.as_coeffs())
                }
                return;
            }
        };
        if !replacing && !readable(&text) {
            return;
        }
        if *TRACE {
            eprintln!("Skaf glyph transform {:?}", m.as_coeffs())
        }
        let width = |v: Option<f32>| v.filter(|&n| n > 0. && n.is_finite()).map(f64::from);
        let (step, vertical) = match g {
            Glyph::Type3(g) => (width(g.advance_width()).unwrap_or(600.), false),
            Glyph::Outline(v) => (
                width(v.vertical_glyph_width().or_else(|| v.advance_width())).unwrap_or_else(|| 500_f64.max(v.outline().bounding_box().width())),
                v.is_vertical(),
            ),
        };
        let [a, b, c, d, ..] = m.as_coeffs();
        let mut corners = [(0., -200.), (step, -200.), (step, 800.), (0., 800.)];
        let axis = if vertical {
            corners.rotate_right(1);
            direction(-c, -d)
        } else {
            direction(a, b)
        };
        let points = corners.map(|pt| m * kurbo::Point::from(pt));
        if !points.iter().all(|p| p.is_finite()) {
            return;
        }
        let [p, q, r, s] = points;
        let rect = Rect::from_points(p, r).union_pt(q).union_pt(s);
        let cropped = intersect(self.page, rect);
        if cropped.width() <= 0. || cropped.height() <= 0. {
            if let Some(actual) = &mut self.actual {
                actual.glyph_visibility.crop();
            }
            return;
        }
        if rect.width().max(rect.height()) > MAX_GLYPH_EXTENT {
            return;
        }
        let Some(value) = shape(ligature_letters(text), axis, points.map(|p| [p.x as f32, p.y as f32])) else { return };
        if let Some(actual) = self.actual.as_mut() { actual.glyphs.push(value) } else { self.glyphs.push(value) }
    }
}
pub(crate) fn extract_page(pdf: &Pdf, page: usize, settings: &InterpreterSettings) -> Option<PageText> {
    let filter = TextFilter::default();
    extract_page_filtered(pdf, page, settings, filter).ok()
}
pub(crate) fn extract_page_filtered(pdf: &Pdf, page: usize, settings: &InterpreterSettings, filter: TextFilter) -> Result<PageText, String> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let pages = pdf.pages();
    let p = pages.get(page).ok_or("the page could not be read")?;
    let (w, h) = p.render_dimensions();
    let bounds = Rect::new(0., 0., w.into(), h.into());
    let mut opts = settings.clone();
    let sink = opts.warning_sink;
    let truncated = Arc::new(AtomicBool::default());
    let flag = Arc::clone(&truncated);
    opts.warning_sink = Arc::new(move |evt| {
        if matches!(evt, InterpreterWarning::ContentTruncated) {
            flag.store(true, Ordering::Relaxed)
        }
        sink(evt)
    });
    let cache = InterpreterCache::new();
    let m = p.initial_transform(true).to_kurbo();
    let crop = p.intersected_crop_box();
    let mut dev = TextDevice { filter, page: m.transform_rect_bbox(Rect::new(crop.x0, crop.y0, crop.x1, crop.y1)), ..TextDevice::new() };
    let mut ctx = Context::new(m, bounds, &cache, p.xref(), opts);
    interpret_page(p, &mut ctx, &mut dev);
    dev.finish();
    if dev.partial_replacement {
        return Err("a replacement text span mixes included and excluded content; disable the exclusions to count this page".into());
    }
    let mut page = compose(dev.glyphs, w, h);
    page.truncated = truncated.load(Ordering::Relaxed);
    Ok(page)
}

type Quarters = [Vec<usize>; 4];
fn upright(g: &[Drawn], groups: Quarters, w: f32, h: f32) -> Vec<Flow> {
    let mut out = Vec::new();
    for (angle, ids) in groups.into_iter().enumerate() {
        if ids.is_empty() {
            continue;
        }
        let axis = angle as u8;
        let boxes = ids.iter().map(|&i| to_upright(g[i].2.rect, axis, w, h)).collect();
        out.push(arrange_flow(g, ids, boxes, Some(axis)));
    }
    out.sort_by(|l, r| l.top.total_cmp(&r.top));
    out
}
fn flows(g: &[Drawn], w: f32, h: f32) -> (Vec<Flow>, Vec<Flow>) {
    let mut axes = Quarters::default();
    let mut odd = Vec::new();
    let mut slants = Vec::<([f64; 2], Vec<usize>)>::new();
    let angled = |v: [f64; 2]| v[0].abs().min(v[1].abs()) > DIRECTION_TOLERANCE;
    let mut start = 0;
    for run in g.chunk_by(continues) {
        let end = start + run.len();
        let range = start..end;
        start = end;
        if run.iter().any(|item| angled(item.1)) && run.iter().any(|item| !compatible(run[0].1, item.1)) {
            odd.push(arrange_flow(g, range.collect(), unrolled(run.iter()), None));
            continue;
        }
        for i in range {
            let (q, v, _) = g[i];
            if !angled(v) {
                axes[q].push(i)
            } else if let Some((_, list)) = slants.iter_mut().find(|(u, _)| compatible(*u, v)) {
                list.push(i)
            } else {
                slants.push((v, vec![i]))
            }
        }
    }
    for (v, ids) in slants {
        let rects = ids.iter().map(|&i| along_baseline(&g[i].2.quad, v).map(|x| x as f32)).collect();
        odd.push(arrange_flow(g, ids, rects, None));
    }
    (upright(g, axes, w, h), odd)
}
fn rank(n: usize, flows: Vec<Flow>) -> Vec<usize> {
    let mut order = vec![usize::MAX; n];
    for (pos, id) in flows.into_iter().flat_map(|f| f.ids).enumerate() {
        order[id] = pos
    }
    order
}
fn earliest(order: &[usize], ids: &[usize]) -> usize {
    if order.is_empty() {
        return usize::MAX;
    }
    ids.iter().map(|&i| order[i]).min().unwrap_or(usize::MAX)
}
fn rows(f: &Flow) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    f.line_of.chunk_by(|l, r| l == r).scan(0, |pos, chunk| {
        let start = *pos;
        *pos += chunk.len();
        Some(start..*pos)
    })
}
fn bounds(g: &[Drawn], items: &[usize]) -> [f32; 4] {
    let mut bb = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for &i in items {
        union(&mut bb, &g[i].2.rect)
    }
    bb
}
fn inside(g: &[Drawn], area: [f32; 4], ids: &[usize]) -> bool {
    let rect = bounds(g, ids);
    (0..2).all(|k| (area[k]..=area[k + 2]).contains(&((rect[k] + rect[k + 2]) * 0.5)))
}
struct Line<'a> {
    ids: &'a [usize],
    spaces: &'a [bool],
    axis: Option<u8>,
}
fn lines(f: &Flow) -> impl Iterator<Item = Line<'_>> + '_ {
    rows(f).map(|range| Line { ids: &f.ids[range.clone()], spaces: &f.space_before[range], axis: f.quarter })
}
fn compose(drawn: Vec<Drawn>, w: f32, h: f32) -> PageText {
    let (base, other) = flows(&drawn, w, h);
    let main = base.iter().find(|f| f.quarter == Some(0)).filter(|f| base.iter().all(|p| p.quarter == Some(0) || p.ids.len() < f.ids.len()));
    let main_area = main.map(|f| bounds(&drawn, &f.ids));
    let mut insets = Vec::new();
    let mut groups = Vec::new();
    for f in &base {
        let mut group = Vec::new();
        for l in lines(f) {
            if matches!(f.quarter, Some(1 | 3)) && main_area.is_some_and(|r| inside(&drawn, r, l.ids)) { insets.push(l) } else { group.push(l) }
        }
        groups.push((f.quarter, group));
    }
    let place = if let Some(f) = main
        && !insets.is_empty()
    {
        let ids: Vec<_> = f.ids.iter().copied().chain(insets.iter().flat_map(|l| l.ids.iter().copied())).collect();
        let rects = ids.iter().map(|&i| drawn[i].2.rect).collect();
        rank(drawn.len(), vec![arrange_flow(&drawn, ids, rects, Some(0))])
    } else {
        Vec::new()
    };
    insets.sort_by_cached_key(|l| earliest(&place, l.ids));
    let mut inner = insets.into_iter().peekable();
    let ranks = if other.is_empty() {
        vec![]
    } else {
        let mut bins = Quarters::default();
        for (i, g) in drawn.iter().enumerate() {
            bins[g.0].push(i)
        }
        rank(drawn.len(), upright(&drawn, bins, w, h))
    };
    let mut tilted: Vec<_> = other.iter().map(|f| (earliest(&ranks, &f.ids), f)).collect();
    tilted.sort_by_key(|t| t.0);
    let mut pending = tilted.into_iter().peekable();
    let mut slots: Vec<_> = drawn.into_iter().map(|g| Some(g.2)).collect();
    let mut page = PageText::default();
    let mut emit = |line: Line<'_>| {
        let number = page.line_of.last().map_or(0, |v| v.saturating_add(1));
        for (&i, &space) in line.ids.iter().zip(line.spaces) {
            if let Some(mut value) = slots[i].take() {
                if let Some(axis) = line.axis {
                    value.rect = from_upright(to_upright(value.rect, axis, w, h), axis, w, h)
                }
                page.line_of.push(number);
                page.glyphs.push(value);
                page.space_before.push(space)
            }
        }
    };
    for (axis, group) in groups {
        for line in group {
            let before = earliest(&ranks, line.ids);
            while let Some((_, f)) = pending.next_if(|(n, _)| *n < before) {
                lines(f).for_each(&mut emit)
            }
            if axis == Some(0) && !place.is_empty() {
                let at = earliest(&place, line.ids);
                while let Some(l) = inner.next_if(|l| earliest(&place, l.ids) < at) {
                    emit(l)
                }
            }
            emit(line)
        }
        if axis == Some(0) {
            inner.by_ref().for_each(&mut emit)
        }
    }
    for (_, f) in pending {
        lines(f).for_each(&mut emit)
    }
    page
}
