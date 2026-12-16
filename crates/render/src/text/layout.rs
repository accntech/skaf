use super::device::{DIRECTION_TOLERANCE, Drawn, WORD_GAP};
use super::order::{
    NONE, REDRAW_CANDIDATES, Run, SAME_LINE_GAP, Scratch, Seg, fingerprint, ink_of, is_script_on, mark_barcode_rows, measure_cluster_gaps,
    place_glyphs, redraws, restarts_run, reverse_rtl, same_line,
};
use super::{HashMap, PageText, TextGlyph};

/// Glyphs in reading order, as indices into the page's glyphs, with their lines and word gaps.
pub(super) struct Flow {
    /// The top of the flow's topmost glyph in view space.
    pub(super) top: f32,
    /// The quarter turn whose frame the flow was laid out in.
    pub(super) quarter: Option<u8>,
    pub(super) ids: Vec<usize>,
    pub(super) line_of: Vec<u32>,
    pub(super) space_before: Vec<bool>,
}

type Box4 = [f32; 4];
type Glyphs<'g> = &'g [&'g TextGlyph];
fn height(r: Box4) -> f32 {
    (r[3] - r[1]).max(0.1)
}
fn center(r: Box4) -> f32 {
    (r[1] + r[3]) * 0.5
}
fn width(r: Box4) -> f32 {
    r[2] - r[0]
}
fn gap(a: Box4, b: Box4) -> f32 {
    (a[0] - b[2]).max(b[0] - a[2])
}
pub(super) fn arrange_flow(drawn: &[Drawn], ids: Vec<usize>, rects: Vec<Box4>, quarter: Option<u8>) -> Flow {
    let mut top = f32::INFINITY;
    let mut framed = Vec::with_capacity(ids.len());
    for (&i, rect) in ids.iter().zip(rects) {
        if let Some((_, _, g)) = drawn.get(i) {
            top = top.min(g.rect[1]);
            let mut item = g.clone();
            item.rect = rect;
            framed.push(item);
        }
    }
    let (mut order, line_of, space_before) = arrange(&framed);
    for index in &mut order {
        *index = ids[*index]
    }
    Flow { ids: order, quarter, top, line_of, space_before }
}
pub(super) fn along_baseline(q: &[[f32; 2]; 4], [dx, dy]: [f64; 2]) -> [f64; 4] {
    let mut left = 0.;
    let mut right = 0.;
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for (i, &[u, v]) in q.iter().enumerate() {
        let (x, y) = (f64::from(u), f64::from(v));
        let across = y * dx - x * dy;
        if i == 0 || i == 3 {
            left += (x * dx + y * dy) * 0.5
        } else {
            right += (x * dx + y * dy) * 0.5
        }
        low = low.min(across);
        high = high.max(across);
    }
    [left.min(right), low, left.max(right), high]
}
pub(super) fn unrolled<'a>(items: impl Iterator<Item = &'a Drawn>) -> Vec<Box4> {
    let mut out = Vec::with_capacity(items.size_hint().0);
    let (mut x, mut y) = (0., 0.);
    let mut last: Option<([f64; 2], [f64; 4])> = None;
    for (_, u, g) in items {
        let rect = along_baseline(&g.quad, *u);
        if let Some((axis, [left, top, _, bottom])) = last {
            let [a, b, _, d] = along_baseline(&g.quad, axis);
            x = x + a - left;
            y += (b + d - top - bottom) * 0.5
        }
        let half = (rect[3] - rect[1]) * 0.5;
        out.push([x, y - half, x + rect[2] - rect[0], y + half].map(|n: f64| n as f32));
        last = Some((*u, rect));
    }
    out
}
pub(super) fn to_upright([a, b, c, d]: Box4, quarter: u8, w: f32, h: f32) -> Box4 {
    match quarter {
        3 => [h - d, a, h - b, c],
        2 => [w - c, h - d, w - a, h - b],
        1 => [b, w - c, d, w - a],
        _ => [a, b, c, d],
    }
}
pub(super) fn from_upright(r: Box4, quarter: u8, w: f32, h: f32) -> Box4 {
    match quarter {
        1 | 3 => to_upright(r, 4 - quarter, h, w),
        _ => to_upright(r, quarter, w, h),
    }
}
fn angles([x, y]: [f64; 2], [u, v]: [f64; 2]) -> (f64, f64) {
    (x * u + y * v, (x * v - y * u).abs())
}
pub(super) fn compatible(a: [f64; 2], b: [f64; 2]) -> bool {
    let (dot, cross) = angles(a, b);
    cross <= DIRECTION_TOLERANCE && dot > 0.
}
pub(super) fn continues(p: &Drawn, g: &Drawn) -> bool {
    let (dot, cross) = angles(p.1, g.1);
    if dot <= cross {
        return false;
    }
    let [x, t, r, b] = along_baseline(&p.2.quad, p.1);
    let [a, u, _, v] = along_baseline(&g.2.quad, p.1);
    let own = along_baseline(&g.2.quad, g.1);
    let em = (b - t).min(own[3] - own[1]).max(0.1);
    a - r < em * 3. && a > x - em * 2. && (u + v - (t + b)).abs() < em
}
pub(super) fn is_rtl(c: char) -> bool {
    matches!(c,'\u{590}'..='\u{8ff}'|'\u{fb1d}'..='\u{fdff}'|'\u{fe70}'..='\u{feff}'|'\u{10800}'..='\u{10fff}'|'\u{1e800}'..='\u{1efff}')
}
fn complex(c: char) -> bool {
    matches!(u32::from(c),0x300..=0x36f|0x900..=0xeff|0x1000..=0x109f|0x1780..=0x17ff)
}
fn korean(c: char) -> bool {
    matches!(u32::from(c),0x1100..=0x11ff|0x3130..=0x318f|0xa960..=0xa97f|0xac00..=0xd7af|0xffa0..=0xffdc)
}
fn cjk(c: char) -> bool {
    matches!(u32::from(c),0x1100..=0x11ff|0x2e80..=0x9fff|0xac00..=0xd7af|0xf900..=0xfaff|0xff00..=0xffef|0x20000..=0x3134f)
}
fn mark(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|v| !is_rtl(v) && unicode_bidi::bidi_class(v) == unicode_bidi::BidiClass::NSM)
}
pub(super) fn union(a: &mut Box4, b: &Box4) {
    for k in 0..2 {
        a[k] = a[k].min(b[k]);
        a[k + 2] = a[k + 2].max(b[k + 2])
    }
}
pub fn layout(items: Vec<TextGlyph>) -> PageText {
    let (map, line_of, space_before) = arrange(&items);
    let mut pool = items.into_iter().map(Some).collect::<Vec<_>>();
    let glyphs = map.into_iter().filter_map(|idx| pool[idx].take()).collect();
    PageText { line_of, glyphs, space_before, truncated: false }
}

fn follows(a: Box4, b: Box4) -> bool {
    let dx = b[0] - a[2];
    let small = height(a).min(height(b));
    let limit = if dx.abs() < small { height(a).max(height(b)) } else { small };
    dx < 3. * small && (center(a) - center(b)).abs() < limit * 0.5
}
/// Sparse grid shared by the individual-glyph and run redraw passes.
#[derive(Default)]
struct Cells<K> {
    latest: HashMap<(K, i32, i32), usize>,
    older: Vec<usize>,
}
impl<K: std::hash::Hash + Eq + Copy> Cells<K> {
    fn duplicate(&mut self, key: K, rect: Box4, cell: f32, reach: i32, index: usize, mut same: impl FnMut(usize) -> bool) -> bool {
        let x = (rect[0] / cell).floor() as i32;
        let y = (rect[1] / cell).floor() as i32;
        let mut left = if reach < 0 { 0 } else { REDRAW_CANDIDATES };
        let reach = reach.max(0);
        'search: for a in x.saturating_sub(reach)..=x.saturating_add(reach) {
            for b in y.saturating_sub(reach)..=y.saturating_add(reach) {
                let mut entry = self.latest.get(&(key, a, b)).copied().unwrap_or(NONE);
                while entry != NONE {
                    if left == 0 {
                        break 'search;
                    }
                    left -= 1;
                    if same(entry) {
                        return true;
                    }
                    entry = self.older[entry]
                }
            }
        }
        self.older.resize(index + 1, NONE);
        self.older[index] = self.latest.insert((key, x, y), index).unwrap_or(NONE);
        false
    }
}
fn visible(input: &[TextGlyph]) -> Vec<usize> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut sizes: Vec<_> = input.iter().map(|g| height(g.rect)).collect();
    let cell = *sizes.select_nth_unstable_by(input.len() / 2, f32::total_cmp).1 * 0.2;
    drop(sizes);
    let mut grid = Cells::default();
    let mut indices: Vec<usize> = Vec::with_capacity(input.len());
    let adjacent = |i: usize, j: usize| {
        let (a, b) = (input[i].rect, input[j].rect);
        follows(a, b) && b[0] > a[0] - 2. * height(a).min(height(b))
    };
    for (i, item) in input.iter().enumerate() {
        let r = item.rect;
        let dy = height(r) * 0.2;
        let dx = if width(r) > 0. { dy.min(width(r) * 0.5) } else { dy };
        let same = |j: usize| {
            let p = &input[j];
            p.text == item.text && (p.rect[0] - r[0]).abs() < dx && (p.rect[1] - r[1]).abs() < dy
        };
        let prev = indices.last().copied();
        if prev.is_some_and(same) || indices.iter().rev().skip(1).take_while(|&&k| k >= i.saturating_sub(4)).any(|&k| same(k)) {
            continue;
        }
        let radius = if prev.is_some_and(|p| adjacent(p, i)) { -1 } else { ((dy / cell).ceil() as i32).clamp(1, 8) };
        if !grid.duplicate(item.text.as_str(), r, cell, radius, indices.len(), |p| {
            same(indices[p]) && !adjacent(indices[p], indices.get(p + 1).copied().unwrap_or(i))
        }) {
            indices.push(i)
        }
    }
    indices
}
fn segments(g: Glyphs<'_>) -> (Vec<Seg>, Vec<usize>) {
    let mut lines: Vec<Seg> = Vec::new();
    let mut anchor: Vec<_> = (0..g.len()).collect();
    let mut advance = 0f32;
    for (i, v) in g.iter().enumerate() {
        let r = v.rect;
        let h = height(r);
        if let Some(s) = lines.last_mut() {
            let p = anchor[i - 1];
            let prev = g[p].rect;
            let small = h.min(s.h);
            let dx = r[0] - prev[2];
            let riding = mark(&v.text)
                && [i - 1, p].iter().any(|&k| {
                    let base = g[k];
                    let reach = h * 0.3;
                    (base.rect[0] - reach..=base.rect[2] + reach).contains(&r[0]) && !base.text.trim().is_empty() && !base.text.chars().any(is_rtl)
                });
            let near = (center(r) - s.cy()).abs() < small * 0.3 && (s.h / h - 1.).abs() < 0.35 && dx < 3. * small;
            let script = dx < s.h * 1.2 && (is_script_on(&s.bbox, s.h, &r, h) || is_script_on(&r, h, &s.bbox, s.h));
            let continued =
                (riding && (center(r) - center(prev)).abs() < height(prev)) || (r[0] > prev[0] - 2. * small && (follows(prev, r) || near || script));
            if continued && !restarts_run(g, s.first.start, i, advance) {
                if riding {
                    anchor[i] = p
                }
                s.first.end = i + 1;
                s.extend_box(&r, h);
                s.ink = s.ink.max(ink_of(v));
                let origin = g[s.first.start].rect[0];
                advance = advance.max((r[0] - origin).abs()).max((r[2] - origin).abs());
                continue;
            }
        }
        advance = 0.;
        lines.push(Seg::new(Run { start: i, end: i + 1 }, r, h, ink_of(v)))
    }
    let mut grid = Cells::default();
    let mut runs = Vec::<Seg>::with_capacity(lines.len());
    for line in lines {
        let run = line.first;
        if run.len() > 1 && grid.duplicate(fingerprint(g, run), g[run.start].rect, 0.2 * line.h, 1, runs.len(), |i| redraws(g, runs[i].first, run)) {
            continue;
        }
        runs.push(line)
    }
    mark_barcode_rows(&mut runs);
    (runs, anchor)
}

/// Only inspect a horizontal band near each baseline. Keep original drawing
/// order as the tiebreaker for columns with identical Y coordinates.
fn combine(g: Glyphs<'_>, lines: Vec<Seg>) -> Vec<Seg> {
    let mut slots: Vec<_> = lines.into_iter().map(Some).collect();
    let mut work = slots.len().saturating_mul(128).saturating_add(8192);
    for _ in 0..16 {
        let mut index: Vec<_> = slots.iter().enumerate().filter_map(|(i, s)| Some((s.as_ref()?.cy(), i))).collect();
        index.sort_unstable_by(|l, r| l.0.total_cmp(&r.0).then(l.1.cmp(&r.1)));
        let mut changed = false;
        for i in 0..slots.len() {
            let Some(s) = slots[i].as_ref() else { continue };
            let y = s.cy();
            let em = s.h;
            let reach = em * 0.32;
            let first = index.partition_point(|v| v.0 < y - reach);
            for &(cy, j) in &index[first..] {
                if cy > y + reach || work == 0 {
                    break;
                }
                work -= 1;
                if i == j {
                    continue;
                }
                let (Some(a), Some(b)) = (&slots[i], &slots[j]) else { continue };
                let h = a.h.min(b.h);
                if a.barcode == b.barcode
                    && (a.cy() - b.cy()).abs() < h * 0.3
                    && (a.h / b.h - 1.).abs() < 0.35
                    && (gap(a.bbox, b.bbox) < 1.2 * h || a.padded_towards(b, h))
                    && let Some(other) = slots[j].take()
                    && let Some(host) = slots[i].as_mut()
                {
                    host.merge(other);
                    changed = true;
                }
            }
        }
        if work == 0 {
            break;
        }
        if changed {
            continue;
        }
        for i in 0..slots.len() {
            let Some(s) = slots[i].as_ref() else { continue };
            let y = s.cy();
            let reach = s.h * 1.6;
            let start = index.partition_point(|v| v.0 < y - reach);
            let mut nearest: Option<(f32, usize)> = None;
            for &(cy, j) in &index[start..] {
                if cy > y + reach || work == 0 {
                    break;
                }
                work -= 1;
                let Some(host) = slots[j].as_ref() else { continue };
                if host.barcode != s.barcode || width(host.bbox) <= width(s.bbox) || gap(host.bbox, s.bbox) >= host.h * 1.2 {
                    continue;
                }
                let score = ((host.cy() - y).abs(), j);
                if nearest.is_some_and(|n| n <= score) || !is_script_on(&host.bbox, host.h, &s.bbox, s.h) {
                    continue;
                }
                if host.covered(g, s.bbox[0], s.bbox[2]) <= width(s.bbox) * 0.5 {
                    nearest = Some(score)
                }
            }
            if let Some((_, j)) = nearest
                && let Some(child) = slots[i].take()
                && let Some(host) = slots[j].as_mut()
            {
                host.attach(child);
                changed = true
            }
        }
        if !changed || work == 0 {
            break;
        }
    }
    slots.into_iter().flatten().collect()
}
struct Paragraph {
    lines: Vec<usize>,
    rect: Box4,
    last: usize,
}
fn aligned(a: Box4, b: Box4) -> bool {
    a[2].min(b[2]) - a[0].max(b[0]) > 0.3 * width(a).min(width(b)).max(1.)
}
fn beside(left: Box4, right: Box4) -> bool {
    left[2] <= right[0] + 1. && left[3].min(right[3]) - left[1].max(right[1]) > 0.5 * (left[3] - left[1]).min(right[3] - right[1])
}
fn paragraphs(lines: &[Seg]) -> Vec<Paragraph> {
    let mut order: Vec<_> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| lines[a].bbox[1].total_cmp(&lines[b].bbox[1]));
    let mut blocks: Vec<Paragraph> = Vec::new();
    for i in order {
        let s = &lines[i];
        let begin = blocks.len().saturating_sub(256);
        if let Some(block) = blocks[begin..].iter_mut().find(|p| {
            let last = &lines[p.last];
            let gap = s.bbox[1] - last.bbox[3];
            gap > -0.5 * last.h
                && gap < 1.1 * last.h.max(s.h)
                && last.barcode == s.barcode
                && (last.h / s.h - 1.).abs() < 0.6
                && aligned(s.bbox, p.rect)
        }) {
            block.lines.push(i);
            block.last = i;
            union(&mut block.rect, &s.bbox)
        } else {
            blocks.push(Paragraph { lines: vec![i], rect: s.bbox, last: i })
        }
    }
    blocks
}
fn reading_order(lines: &[Seg], blocks: &[Paragraph]) -> Vec<usize> {
    let mut remaining = std::collections::BTreeSet::new();
    let mut codes = vec![];
    let mut result = Vec::with_capacity(blocks.len());
    for (i, p) in blocks.iter().enumerate() {
        if lines[p.last].barcode {
            codes.push(i)
        } else {
            remaining.insert(i);
        }
    }
    let first = |i: usize| lines[blocks[i].lines[0]].bbox;
    let next_in_column = |p: usize, open: &std::collections::BTreeSet<usize>| {
        let prev = blocks[p].rect;
        let tol = height(lines[blocks[p].last].bbox) * 0.5;
        let from = blocks.partition_point(|v| v.rect[1] < prev[3] - tol);
        let &next =
            open.range(from..).take(128).take_while(|&&i| blocks[i].rect[1] - prev[3] < 5. * tol).find(|&&i| aligned(prev, blocks[i].rect))?;
        let r = blocks[next].rect;
        let head = first(next);
        let obstructed = open.range(..blocks.partition_point(|v| v.rect[1] <= r[3])).rev().take(256).any(|&i| {
            if i == next {
                return false;
            }
            let other = blocks[i].rect;
            let row = first(i);
            beside(other, r)
                || (other[1] < r[1] && r[2].min(other[2]) > r[0].max(other[0]))
                || (row[3].min(head[3]) - row[1].max(head[1])) > 0.3 * (row[3] - row[1]).max(head[3] - head[1])
        });
        (!obstructed).then_some(next)
    };
    while let Some(&top) = remaining.first() {
        let pick = result.last().and_then(|&p| next_in_column(p, &remaining)).unwrap_or_else(|| {
            let r = blocks[top].rect;
            remaining
                .iter()
                .copied()
                .take(256)
                .take_while(|&i| blocks[i].rect[1] <= r[3])
                .filter(|&i| beside(blocks[i].rect, r))
                .min_by(|&a, &b| blocks[a].rect[0].total_cmp(&blocks[b].rect[0]))
                .unwrap_or(top)
        });
        remaining.remove(&pick);
        result.push(pick)
    }
    result.extend(codes);
    result
}
fn pair_threshold(a: Box4, b: Box4, typical: f32, h: f32) -> f32 {
    let raised = |r: Box4, s: Box4| {
        let (h, k) = (height(r), height(s));
        is_script_on(&r, h, &s, k) || (k < h * 0.45 && (r[3] - s[3]).abs() >= h * 0.15 && s[3] > r[1] && s[1] < r[3])
    };
    let em = if raised(a, b) || raised(b, a) { h } else { h.min(height(a)).min(height(b)) };
    typical + em * WORD_GAP
}
fn gaps(g: Glyphs<'_>, s: &mut Scratch, h: f32, spaces: &mut Vec<bool>) {
    measure_cluster_gaps(g, s);
    s.gaps.clear();
    for i in 1..s.placed.len() {
        let Some(value) = s.cluster_gap[i] else { continue };
        let left = &g[s.placed[i - 1]].text;
        if *left == g[s.placed[i]].text && !left.chars().any(|c| c.is_alphanumeric() || c.is_whitespace()) {
            let same = |&&j: &&usize| g[j].text == *left;
            if s.placed[..i - 1].iter().rev().take(3).take_while(same).count() + s.placed[i + 1..].iter().take(3).take_while(same).count() >= 3 {
                continue;
            }
        }
        s.gaps.push(value)
    }
    let rank = s.gaps.len() / 3;
    let typical = if s.gaps.is_empty() { 0. } else { (*s.gaps.select_nth_unstable_by(rank, f32::total_cmp).1).max(0.) };
    spaces.clear();
    spaces.resize(s.placed.len(), false);
    for (i, slot) in spaces.iter_mut().enumerate().skip(1) {
        let Some(delta) = s.cluster_gap[i] else { continue };
        let index = s.placed[i];
        let a = g[s.anchor[s.placed[i - 1]]];
        let b = g[s.anchor[index]];
        if delta <= pair_threshold(a.rect, b.rect, typical, h) && s.breaks.binary_search(&index).is_err() {
            continue;
        }
        let (l, r) = (a.text.as_str(), b.text.as_str());
        if l.is_empty() || r.is_empty() || l.ends_with(char::is_whitespace) || r.starts_with(char::is_whitespace) {
            continue;
        }
        if l.chars().any(cjk) && r.chars().any(cjk) {
            let even = [i - 1, i + 1].iter().any(|&k| matches!(s.cluster_gap.get(k),Some(Some(n)) if (n-delta).abs()<=h*0.02));
            if delta < h * 0.5 || (even && !l.chars().chain(r.chars()).any(korean)) {
                continue;
            }
        }
        let loose = |t: &str| mark(t) && t.chars().any(complex);
        *slot = delta >= h * 0.6 || (!loose(l) && !loose(r))
    }
}
fn arrange(input: &[TextGlyph]) -> (Vec<usize>, Vec<u32>, Vec<bool>) {
    let ids = visible(input);
    let g: Vec<_> = ids.iter().map(|&i| &input[i]).collect();
    let (segments, anchor) = segments(&g);
    let lines = combine(&g, segments);
    let blocks = paragraphs(&lines);
    let mut sc = Scratch { anchor, ..Default::default() };
    let mut order = Vec::with_capacity(g.len());
    let mut numbers = Vec::with_capacity(g.len());
    let mut flags = Vec::with_capacity(g.len());
    let mut prior: Option<(&Seg, bool)> = None;
    let mut number = 0u32;
    let mut spaces = vec![];
    for b in reading_order(&lines, &blocks) {
        let block = &blocks[b];
        for (pos, &i) in block.lines.iter().enumerate() {
            let line = &lines[i];
            place_glyphs(&g, &|i| height(g[i].rect), line, &mut sc);
            gaps(&g, &mut sc, line.h, &mut spaces);
            let rtl = sc.placed.iter().any(|&i| g[i].text.chars().any(is_rtl));
            if rtl {
                reverse_rtl(&g, &sc.anchor, &mut sc.placed, &mut spaces)
            }
            let join = prior.filter(|(last, label)| {
                pos == 0 && !rtl && last.barcode == line.barcode && (*label || block.lines.len() == 1) && same_line(last, line)
            });
            if let Some((last, _)) = join {
                if let Some(v) = spaces.first_mut() {
                    *v = line.bbox[0] - last.bbox[2] > WORD_GAP * last.h.min(line.h)
                }
            } else {
                number = number.saturating_add(1)
            }
            order.extend(sc.placed.iter().map(|&i| ids[i]));
            numbers.resize(order.len(), number.saturating_sub(1));
            flags.extend_from_slice(&spaces);
            prior = (!rtl).then_some((line, block.lines.len() == 1 && width(line.bbox) < SAME_LINE_GAP * line.h))
        }
    }
    (order, numbers, flags)
}
