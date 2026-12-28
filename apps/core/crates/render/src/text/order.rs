use super::{TextGlyph, device::WORD_GAP, layout::is_rtl};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};
type Glyphs<'a> = &'a [&'a TextGlyph];
pub(super) const NONE: usize = usize::MAX;
pub(super) const SAME_LINE_GAP: f32 = 8.;
pub(super) const REDRAW_CANDIDATES: usize = 32;
const MAX_PAIR_CHECKS: usize = 16;
const PREFIX: usize = 3;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) start: usize,
    pub(super) end: usize,
}
impl Run {
    pub(super) fn len(self) -> usize {
        self.range().len()
    }
    fn range(self) -> Range<usize> {
        Range { start: self.start, end: self.end }
    }
}
pub(super) struct Seg {
    pub(super) first: Run,
    pub(super) bbox: [f32; 4],
    pub(super) h: f32,
    pub(super) ink: f32,
    pub(super) barcode: bool,
    // Store script status beside the run so measuring overlap takes a single pass.
    tail: Vec<(Run, bool)>,
}
pub(super) fn ink_of(g: &TextGlyph) -> f32 {
    match g.text.trim() {
        "" => f32::NEG_INFINITY,
        _ => g.rect[2],
    }
}
pub(super) fn is_script_on(&[x, y, u, v]: &[f32; 4], h: f32, &[a, b, c, d]: &[f32; 4], small: f32) -> bool {
    if !(small >= h * 0.45 && c - a < h * 3. && (small < h * 0.9 || (small <= h && u - x > c - a))) {
        return false;
    }
    let delta = (b + d) * 0.5 - (y + v) * 0.5;
    if delta.abs() < h * 0.12 {
        return false;
    }
    if delta.is_sign_negative() {
        -delta < h * 0.7 && v - d >= h * 0.15 && d > y + h * 0.25
    } else {
        delta < h * 0.5 && d > v && v > b + small * 0.5 && b >= y - small * 0.2
    }
}
impl Seg {
    pub(super) fn new(first: Run, bbox: [f32; 4], h: f32, ink: f32) -> Self {
        Self { first, bbox, h, ink, barcode: false, tail: Vec::new() }
    }
    pub(super) fn cy(&self) -> f32 {
        0.5 * (self.bbox[3] + self.bbox[1])
    }
    pub(super) fn padded_towards(&self, next: &Self, h: f32) -> bool {
        let end = self.bbox[2];
        (0.0..8. * h).contains(&(next.bbox[0] - end)) && end - self.ink >= 2. * h && self.ink.is_finite()
    }
    fn runs(&self) -> impl Iterator<Item = (Run, bool)> + '_ {
        std::iter::once((self.first, false)).chain(self.tail.iter().copied())
    }
    pub(super) fn covered(&self, g: Glyphs<'_>, left: f32, right: f32) -> f32 {
        self.runs()
            .filter(|x| !x.1)
            .flat_map(|(run, _)| run.range())
            .filter_map(|i| g.get(i))
            .map(|v| (ink_of(v).min(right) - v.rect[0].max(left)).max(0.))
            .sum()
    }
    pub(super) fn extend_box(&mut self, r: &[f32; 4], h: f32) {
        let prefer = |l: &[f32; 4], a: f32, s: &[f32; 4], b: f32| a > b * 1.15 || is_script_on(l, a, s, b);
        let old = self.bbox;
        let (top, bottom) = if prefer(r, h, &old, self.h) {
            (r[1], r[3])
        } else if prefer(&old, self.h, r, h) {
            (old[1], old[3])
        } else {
            (old[1].min(r[1]), old[3].max(r[3]))
        };
        self.bbox = [old[0].min(r[0]), top, old[2].max(r[2]), bottom];
        self.h = self.h.max(h)
    }
    fn absorb(&mut self, other: Self, script: bool) {
        self.ink = self.ink.max(other.ink);
        self.extend_box(&other.bbox, other.h);
        self.tail.reserve(1 + other.tail.len());
        self.tail.push((other.first, script));
        self.tail.extend(other.tail.into_iter().map(|(r, was)| (r, script || was)));
    }
    pub(super) fn merge(&mut self, v: Self) {
        self.absorb(v, false)
    }
    pub(super) fn attach(&mut self, v: Self) {
        self.absorb(v, true)
    }
}
pub(super) fn same_line(p: &Seg, s: &Seg) -> bool {
    let h = s.h.min(p.h);
    let step = s.bbox[0] - p.bbox[2];
    let base = |a: &Seg| a.bbox[3] - a.h * 0.2;
    step > -h * WORD_GAP && step < s.h.max(p.h) * SAME_LINE_GAP && (base(s) - base(p)).abs() < h * 0.2
}
pub(super) fn mark_barcode_rows(segs: &mut [Seg]) {
    let flags = barcode_rows(&segs.iter().map(|s| (s.first.len() * usize::from(s.tail.is_empty()), s.bbox)).collect::<Vec<_>>());
    for (i, flag) in flags.into_iter().enumerate() {
        segs[i].barcode = flag
    }
}
pub(super) fn barcode_rows(rows: &[(usize, [f32; 4])]) -> Vec<bool> {
    let quantize = |n: f32| (8. * n).round() as i64;
    let mut sorted: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, (n, r))| *n >= 8 && r.iter().all(|x| x.is_finite()))
        .map(|(i, &(count, [x, y, r, b]))| ((count, quantize(x), quantize(r), quantize(b - y)), i))
        .collect();
    sorted.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| rows[a.1].1[1].total_cmp(&rows[b.1].1[1])).then(a.1.cmp(&b.1)));
    let mut flags = vec![false; rows.len()];
    for block in sorted.chunk_by(|a, b| {
        let above = rows[a.1].1;
        a.0 == b.0 && (above[3] - rows[b.1].1[1]).abs() <= 0.05 * (above[3] - above[1])
    }) {
        if block.len() >= 4 {
            for &(_, row) in block {
                flags[row] = true
            }
        }
    }
    flags
}
pub(super) fn fingerprint(g: Glyphs<'_>, run: Run) -> u64 {
    let mut hasher = DefaultHasher::new();
    for glyph in g.get(run.range()).unwrap_or_default() {
        glyph.text.hash(&mut hasher)
    }
    hasher.finish()
}
fn matches_ink(a: &TextGlyph, b: &TextGlyph) -> bool {
    let tol = (b.rect[3] - b.rect[1]).max(0.1) * 0.2;
    a.text == b.text && (0..2).all(|i| (a.rect[i] - b.rect[i]).abs() < tol)
}
pub(super) fn redraws(g: Glyphs<'_>, a: Run, b: Run) -> bool {
    matches!((g.get(a.range()),g.get(b.range())),(Some(l),Some(r)) if l.len()==r.len()&&l.iter().zip(r).all(|(x,y)|matches_ink(x,y)))
}
pub(super) fn restarts_run(g: Glyphs<'_>, start: usize, next: usize, progress: f32) -> bool {
    let prefix = |start: usize| Run { start, end: start.saturating_add(PREFIX) };
    progress.is_finite() && g.get(start).is_some_and(|v| progress > (v.rect[3] - v.rect[1]).max(0.1)) && redraws(g, prefix(start), prefix(next))
}
pub(super) struct Unit {
    left: f32,
    tie: usize,
    span: Range<usize>,
}
#[derive(Default)]
pub(super) struct Scratch {
    pub(super) text: Vec<Run>,
    pub(super) anchor: Vec<usize>,
    pub(super) cluster_gap: Vec<Option<f32>>,
    pub(super) gaps: Vec<f32>,
    pub(super) placed: Vec<usize>,
    pub(super) breaks: Vec<usize>,
    pub(super) units: Vec<Unit>,
    pub(super) marks: Vec<usize>,
    pub(super) owner: Vec<(usize, usize)>,
    pub(super) parent: Vec<usize>,
    pub(super) flat: Vec<usize>,
    pub(super) merged: Vec<usize>,
    pub(super) ink_runs: Vec<(f32, f32, usize)>,
    pub(super) groups: Vec<(usize, usize)>,
}
fn base(a: &[usize], i: usize) -> usize {
    a.get(i).copied().unwrap_or(i)
}
fn compare(g: Glyphs<'_>, map: &[usize], a: usize, b: usize) -> std::cmp::Ordering {
    let i = base(map, a);
    let j = base(map, b);
    g[i].rect[0].total_cmp(&g[j].rect[0]).then((i, a).cmp(&(j, b)))
}
pub(super) fn measure_cluster_gaps(g: Glyphs<'_>, s: &mut Scratch) {
    let mut edge = f32::NEG_INFINITY;
    s.cluster_gap.clear();
    s.cluster_gap.extend(s.placed.iter().enumerate().map(|(pos, &i)| {
        let [x, y, right, bottom] = g.get(i)?.rect;
        if base(&s.anchor, i) == i {
            let prev = std::mem::replace(&mut edge, right);
            return (pos != 0).then_some(x - prev);
        }
        if let Some(n) = g.get(i + 1)
            && (n.rect[0] - right).abs() <= 0.05 * (bottom - y).max(0.1)
        {
            edge = edge.max(right)
        }
        None
    }));
}
pub(super) fn place_glyphs(g: Glyphs<'_>, height: &dyn Fn(usize) -> f32, seg: &Seg, s: &mut Scratch) {
    s.placed.clear();
    s.breaks.clear();
    s.marks.clear();
    s.text.clear();
    for (r, _) in seg.runs() {
        if r.range().any(|i| g[i].rect[2] - g[i].rect[0] > 0.05 * height(i)) { s.text.push(r) } else { s.marks.extend(r.range()) }
    }
    if let [one] = s.text.as_slice() {
        s.placed.extend(one.range());
        s.placed.sort_unstable_by(|&i, &j| compare(g, &s.anchor, i, j))
    } else if !s.text.is_empty() {
        collide(g, height, seg.h, s);
        drop_covered_blanks(g, s)
    }
    if !s.marks.is_empty() {
        s.marks.sort_unstable_by(|&i, &j| compare(g, &s.anchor, i, j));
        s.merged.clear();
        let mut ink = s.placed.iter().copied().peekable();
        let x = |i| g[base(&s.anchor, i)].rect[0];
        for &i in &s.marks {
            while let Some(j) = ink.next_if(|&j| x(j) <= x(i)) {
                s.merged.push(j)
            }
            s.merged.push(i)
        }
        s.merged.extend(ink);
        std::mem::swap(&mut s.placed, &mut s.merged)
    }
    keep_taken_back_blanks(g, &mut s.placed)
}

/// Find the union of ink contributed by *other* runs inside each blank.
/// A bounded sweep leaves uncertain spaces intact on heavily overdrawn pages.
fn drop_covered_blanks(g: Glyphs<'_>, s: &mut Scratch) {
    let blank = |i: usize| g[i].text.trim().is_empty();
    if !s.placed.iter().copied().any(blank) {
        return;
    }
    let ink = &mut s.ink_runs;
    ink.clear();
    ink.extend(s.owner.iter().filter(|&&(i, _)| !blank(i)).map(|&(i, r)| (g[i].rect[0], g[i].rect[2], r)));
    ink.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let widest = ink.iter().map(|&(x, r, _)| r - x).fold(0., f32::max);
    let mut fuel = s.owner.len().saturating_mul(64);
    let mut removed = std::collections::HashMap::new();
    for &(i, r) in &s.owner {
        if !blank(i) {
            continue;
        }
        let [x, _, right, _] = g[i].rect;
        if right <= x {
            continue;
        }
        let mut edge = x;
        let mut wanted = (right - x) * 0.5;
        for &(a, b, run) in &ink[ink.partition_point(|v| v.0 < x - widest)..] {
            if a >= right || fuel == 0 {
                break;
            }
            fuel -= 1;
            if run == r || b <= edge {
                continue;
            }
            let end = b.min(right);
            wanted -= (end - edge.max(a)).max(0.);
            if wanted < 0. {
                removed.insert(i, r);
                break;
            }
            edge = end;
        }
        if fuel == 0 {
            break;
        }
    }
    if removed.is_empty() {
        return;
    }
    s.placed.retain(|i| !removed.contains_key(i));
    s.breaks.retain_mut(|i| {
        let Some(&r) = removed.get(i) else { return true };
        let next = s.text[r].range().filter(|n| !removed.contains_key(n)).min_by(|&a, &b| g[a].rect[0].total_cmp(&g[b].rect[0]));
        if let Some(n) = next {
            *i = n;
            true
        } else {
            false
        }
    });
    s.breaks.sort_unstable();
    s.breaks.dedup()
}
fn root(parents: &mut [usize], node: usize) -> usize {
    let mut v = node;
    while parents[v] != v {
        v = parents[v]
    }
    let mut cur = node;
    while cur != v {
        cur = std::mem::replace(&mut parents[cur], v)
    }
    v
}
/// Join overlapping non-script runs. A dense page is treated as a single component.
pub(super) fn collide(g: Glyphs<'_>, height: &dyn Fn(usize) -> f32, h: f32, s: &mut Scratch) -> bool {
    let x = |i| g[base(&s.anchor, i)].rect[0];
    let owners = &mut s.owner;
    owners.clear();
    owners.extend(s.text.iter().enumerate().flat_map(|(r, run)| run.range().map(move |i| (i, r))));
    owners.sort_unstable_by(|a, b| compare(g, &s.anchor, a.0, b.0));
    let parents = &mut s.parent;
    parents.clear();
    parents.extend(0..s.text.len());
    let mut left = MAX_PAIR_CHECKS.saturating_mul(owners.len());
    let mut joined = false;
    let mut dense = false;
    'outer: for (p, &(i, a)) in owners.iter().enumerate() {
        if base(&s.anchor, i) != i {
            continue;
        }
        let v = &g[i].rect;
        let hi = height(i);
        for &(j, b) in &owners[p + 1..] {
            let w = &g[j].rect;
            if base(&s.anchor, j) == j && w[0] >= v[2] {
                break;
            }
            if left == 0 {
                parents.fill(0);
                dense = true;
                break 'outer;
            }
            left -= 1;
            if a == b || base(&s.anchor, j) != j {
                continue;
            }
            let hj = height(j);
            if v[2].min(w[2]) - w[0] <= 0.25 * hi.min(hj) || is_script_on(v, hi, w, hj) || is_script_on(w, hj, v, hi) {
                continue;
            }
            let pa = root(parents, a);
            let pb = root(parents, b);
            if pa != pb {
                parents[pa] = pb;
                joined = true
            }
        }
    }
    s.units.clear();
    if !joined && !dense {
        s.placed.extend(owners.iter().map(|v| v.0));
        return false;
    }
    s.groups.clear();
    s.groups.extend((0..parents.len()).map(|r| (root(parents, r), r)));
    s.groups.sort_unstable();
    s.flat.clear();
    for block in s.groups.chunk_by(|a, b| a.0 == b.0) {
        if let [(_, r)] = block {
            for i in s.text[*r].range() {
                let pos = s.flat.len();
                s.flat.push(i);
                s.units.push(Unit { left: x(i), tie: i, span: pos..pos + 1 })
            }
            continue;
        }
        let begin = s.flat.len();
        let mut tie = NONE;
        let mut rows = Vec::with_capacity(block.len());
        for &(_, r) in block {
            let run = s.text[r];
            let offset = s.flat.len();
            tie = tie.min(run.start);
            s.flat.extend(run.range());
            let row = &mut s.flat[offset..];
            row.sort_unstable_by(|&a, &b| compare(g, &s.anchor, a, b));
            if let Some(&head) = row.first() {
                rows.push(Unit { left: x(head), tie: run.start, span: offset..offset + row.len() })
            }
        }
        rows.sort_unstable_by(unit_order);
        let mut reach = f32::NEG_INFINITY;
        s.merged.clear();
        for row in rows {
            let indices = &s.flat[row.span];
            if row.left < reach - h * 0.5 {
                s.breaks.push(indices[0])
            }
            for &i in indices {
                reach = reach.max(g[i].rect[2]);
                s.merged.push(i)
            }
        }
        s.flat[begin..].copy_from_slice(&s.merged);
        if let Some(&i) = s.merged.first() {
            s.units.push(Unit { tie, left: x(i), span: begin..s.flat.len() })
        }
    }
    s.units.sort_unstable_by(unit_order);
    for u in &s.units {
        s.placed.extend_from_slice(&s.flat[u.span.clone()])
    }
    s.breaks.sort_unstable();
    dense
}
fn unit_order(a: &Unit, b: &Unit) -> std::cmp::Ordering {
    a.left.total_cmp(&b.left).then(a.tie.cmp(&b.tie))
}

fn nsm(c: char) -> bool {
    unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::NSM
}
fn marks(s: &str) -> bool {
    !s.is_empty() && s.chars().all(nsm)
}
fn rtl_majority(g: Glyphs<'_>, idx: &[usize]) -> bool {
    idx.iter()
        .filter_map(|&i| g.get(i))
        .flat_map(|v| v.text.chars())
        .filter(|c| c.is_alphabetic() && !nsm(*c))
        .fold(0_i64, |n, c| n + if is_rtl(c) { 1 } else { -1 })
        > 0
}
fn strong(text: &str) -> Option<bool> {
    let mut direction = None;
    for c in text.chars().filter(|&c| !nsm(c)) {
        if c.is_alphabetic() && !is_rtl(c) {
            return Some(false);
        }
        if c.is_alphanumeric() {
            direction = Some(true)
        }
    }
    direction
}
fn keep_taken_back_blanks(g: Glyphs<'_>, idx: &mut [usize]) {
    if !idx.iter().any(|&i| g[i].text.chars().any(is_rtl)) {
        return;
    }
    let default = rtl_majority(g, idx);
    let side = |mut iter: std::slice::Iter<'_, usize>, prev: bool| {
        for _ in 0..8 {
            let item = if prev { iter.next_back() } else { iter.next() };
            let Some(&i) = item else { return default };
            if let Some(dir) = strong(&g[i].text) {
                return dir;
            }
        }
        false
    };
    for p in 1..idx.len() {
        let space = idx[p];
        let s = g[space];
        if s.text.is_empty() || !s.text.trim().is_empty() {
            continue;
        }
        let Some(ink) = (space + 1..g.len()).take(9).find(|&i| !marks(&g[i].text)) else { continue };
        let next = g[ink];
        let [x, _, end, _] = s.rect;
        if end <= x
            || next.rect[0] > x
            || next.rect[2] - x < (end - x) * 0.5
            || next.text.trim().is_empty()
            || next.text.chars().any(|c| c.is_alphanumeric() && !is_rtl(c))
        {
            continue;
        }
        let related = |i: &&usize| **i > space && **i <= ink;
        let start = p - idx[..p].iter().rev().take_while(related).count();
        if start == p || start > 0 && g[idx[start - 1]].rect[2] > x {
            continue;
        }
        let end = p + 1 + idx[p + 1..].iter().take_while(related).count();
        if idx[start..end].contains(&ink) && strong(&next.text).unwrap_or_else(|| side(idx[..start].iter(), true) && side(idx[end..].iter(), false)) {
            idx[start..end].sort_unstable()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Left,
    Right,
    Number,
    Neutral,
}
use Direction::*;
fn classify(text: &str) -> Direction {
    let mut class = Neutral;
    for c in text.chars() {
        if c.is_numeric() {
            class = Number
        } else if is_rtl(c) {
            return Right;
        } else if class == Neutral && c.is_alphabetic() && !nsm(c) {
            class = Left
        }
    }
    class
}
#[derive(Clone, Copy)]
struct Token {
    glyph: Option<usize>,
    class: Direction,
}
pub(super) fn reverse_rtl(g: Glyphs<'_>, anchor: &[usize], idx: &mut [usize], spaces: &mut [bool]) {
    let para = if rtl_majority(g, idx) { Right } else { Left };
    let mut tokens: Vec<Token> = Vec::with_capacity(idx.len() + spaces.iter().filter(|&&v| v).count());
    for (p, &i) in idx.iter().enumerate() {
        if p != 0 && spaces.get(p) == Some(&true) {
            tokens.push(Token { glyph: None, class: Neutral })
        }
        let mut class = classify(&g[i].text);
        let root = base(anchor, i);
        if root != i
            && marks(&g[i].text)
            && let Some(Token { glyph: Some(prev), class: prior }) = tokens.last()
            && base(anchor, *prev) == root
        {
            class = *prior
        }
        tokens.push(Token { glyph: Some(i), class })
    }
    let text = |t: Token| t.glyph.map_or("", |i| g[i].text.as_str());
    for i in 1..tokens.len().saturating_sub(1) {
        if tokens[i - 1].class == Number && tokens[i + 1].class == Number && matches!(text(tokens[i]), "." | "," | ":" | "/" | "+" | "-" | "٫" | "٬")
        {
            tokens[i].class = Number
        }
    }
    let suffix = |t: Token| {
        t.glyph.is_some() && !text(t).is_empty() && text(t).chars().all(|c| matches!(c,'%'|'‰'|'#'|'$'|'¢'..='¥'|'°'|'٪'|'\u{20A0}'..='\u{20CF}'))
    };
    let absorb = |prior: bool, t: &mut Token| {
        if prior && t.class == Neutral && suffix(*t) {
            t.class = Number
        }
        t.class == Number
    };
    tokens.iter_mut().fold(false, absorb);
    tokens.iter_mut().rev().fold(false, absorb);
    let mut last = para;
    for t in &mut tokens {
        match t.class {
            Left | Right => last = t.class,
            Number if last == Left => t.class = Left,
            _ => {}
        }
    }
    let mut start = 0;
    let mut before = para;
    for i in 0..=tokens.len() {
        let next = match tokens.get(i).map(|x| x.class) {
            Some(Neutral) => continue,
            Some(Left) => Left,
            Some(_) => Right,
            None => para,
        };
        let dir = if next == before { before } else { para };
        for v in &mut tokens[start..i] {
            v.class = dir
        }
        start = i + 1;
        before = next
    }
    // Odd levels reverse the line. Reverse the even-level islands first to preserve their order.
    for island in tokens.split_mut(|v| v.class == Right || v.class == Left && para == Left) {
        island.reverse()
    }
    for island in tokens.split_mut(|v| v.class == Left && para == Left) {
        island.reverse()
    }
    let mut pending = false;
    let mut pos = 0;
    for token in tokens {
        if let Some(i) = token.glyph {
            idx[pos] = i;
            if let Some(space) = spaces.get_mut(pos) {
                *space = pos != 0 && pending
            }
            pos += 1;
            pending = false
        } else {
            pending = true
        }
    }
}
