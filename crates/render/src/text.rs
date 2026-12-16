//! Text extraction (bootstrap for `baya-pdf-text`, architecture §8).
//!
//! A hayro `Device` that ignores paint and records every glyph: its Unicode value (ToUnicode →
//! encoding → glyph name fallbacks, handled by hayro) and its box in *page view space*, i.e.
//! points with the origin at the top-left of the displayed page, rotation applied, y down. The UI
//! maps view space to the screen with a single scale.
//!
//! On top of the glyph list: line grouping (baseline clustering), word gaps, plain-text output,
//! case-insensitive search and reading-order selection.

use craft_pdf::interpret::font::Glyph;
use craft_pdf::interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, InterpreterWarning, Paint, PathDrawMode,
    SoftMask, interpret_page,
};
use craft_pdf::syntax::Pdf;
use kurbo::{Affine, BezPath, Rect, Shape};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Semantic exclusions for statistics. Untagged text is retained; no layout guess is made.
#[derive(Clone, Debug, Default)]
pub struct TextFilter {
    pub tables: bool,
    pub code: bool,
    /// Exclude Figure-marked text and invisible text layers, including OCR.
    pub images: bool,
    /// Exclude `/ActualText` that marks no glyph, whose words are drawn as outlines or pictures:
    /// a page's own text, for deciding whether it still needs reading from its pixels.
    pub painted: bool,
    /// Page-local MCIDs whose structure ancestors match the selected exclusions.
    pub mcids: HashSet<i32>,
}

/// One glyph on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct TextGlyph {
    /// The glyph's Unicode text: one character, or several for a ligature.
    pub text: String,
    /// Box in page view space (points, y down): [x0, y0, x1, y1]. The bounding box of `quad`.
    pub rect: [f32; 4],
    /// The glyph's em box in page view space, as it is drawn (rotated, skewed or mirrored): the
    /// start and end of its edge towards the next line, then the end and start of the opposite
    /// edge. `quad[0]` → `quad[1]` runs in the writing direction.
    pub quad: [[f32; 2]; 4],
    /// Unit vector of the writing direction in page view space (`[1, 0]`: left to right).
    pub direction: [f32; 2],
}

/// The text of one page, in content order, with line structure.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    pub glyphs: Vec<TextGlyph>,
    /// For each glyph: its line index (lines are in reading order, top to bottom).
    pub line_of: Vec<u32>,
    /// `true` when a word break precedes the glyph on the same line.
    pub space_before: Vec<bool>,
    /// The page's content was cut at the renderer's limits (#623), so this text is incomplete:
    /// whatever the cut part drew is missing, and a search over it can miss.
    pub truncated: bool,
}

mod search;
use std::ops::Range;
type Box4 = [f32; 4];
fn mid(rect: Box4, axis: usize) -> f32 {
    rect[axis].midpoint(rect[axis + 2])
}
fn height(r: Box4) -> f32 {
    r[3] - r[1]
}
fn covers(a: Box4, b: Box4) -> bool {
    (a[1]..=a[3]).contains(&mid(b, 1))
}
impl TextFilter {
    fn excludes(&self, tag: &[u8], mcid: Option<i32>) -> bool {
        if mcid.is_some_and(|n| self.mcids.contains(&n)) {
            return true;
        }
        match tag {
            b"Figure" => self.images,
            b"Code" => self.code,
            b"TR" | b"TH" | b"TD" | b"Table" | b"TBody" | b"THead" | b"TFoot" => self.tables,
            _ => false,
        }
    }
}
impl TextGlyph {
    pub fn above(&self, bottom: f32) -> bool {
        mid(self.rect, 1) < bottom || bottom == f32::INFINITY
    }
    fn ink(&self) -> bool {
        !self.text.trim().is_empty()
    }
}
fn quad_contains(quad: &[[f32; 2]; 4], x: f32, y: f32) -> bool {
    let mut sign = None;
    for (a, b) in quad.iter().zip(quad.iter().cycle().skip(1)) {
        let [u, v] = a.map(f64::from);
        let [r, s] = b.map(f64::from);
        let cross = (r - u) * (f64::from(y) - v) - (s - v) * (f64::from(x) - u);
        if !cross.is_finite() {
            return false;
        }
        if cross != 0. && sign.replace(cross > 0.).is_some_and(|prior| prior != (cross > 0.)) {
            return false;
        }
    }
    sign.is_some()
}
pub fn fold_case(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars()
        .flat_map(|c| {
            match c {
                'İ' | 'ı' => 'i',
                'ς' => 'σ',
                other => other,
            }
            .to_lowercase()
        })
        .collect()
}
pub fn find_in_text(text: &str, needle: &str, case_sensitive: bool, whole_words: bool, limit: usize) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return vec![];
    }
    search::find_in_text(text, needle, case_sensitive, whole_words, limit)
}
#[derive(Default)]
struct Closest(Option<(usize, f32, f32)>);
impl Closest {
    fn consider(&mut self, id: usize, dist: f32, center: f32) {
        if self.0.is_none_or(|(_, d, c)| dist.total_cmp(&d).then_with(|| center.total_cmp(&c)).is_lt()) {
            self.0 = Some((id, dist, center));
        }
    }
    fn index(self) -> Option<usize> {
        self.0.map(|v| v.0)
    }
}

impl PageText {
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }
    fn gap(&self, index: usize) -> bool {
        self.space_before.get(index) == Some(&true)
    }
    pub fn text_of(&self, range: Range<usize>) -> String {
        self.text_above(range, f32::INFINITY)
    }
    pub fn text_above(&self, range: Range<usize>, bottom: f32) -> String {
        let mut out = String::new();
        let mut last = None;
        for i in range.start..range.end.min(self.glyphs.len()) {
            let g = &self.glyphs[i];
            if !g.above(bottom) {
                continue;
            }
            let row = self.line_of.get(i).copied().unwrap_or_default();
            match last.replace(row) {
                Some(prev) if prev != row => out.push('\n'),
                Some(_) if self.gap(i) => out.push(' '),
                _ => (),
            }
            out.push_str(&g.text);
        }
        out
    }
    pub fn plain_text(&self) -> String {
        self.text_above(0..self.glyphs.len(), f32::INFINITY)
    }
    pub fn find(&self, needle: &str) -> Vec<Range<usize>> {
        self.find_opts_limited(needle, false, false, usize::MAX)
    }
    pub fn find_opts(&self, needle: &str, case_sensitive: bool, whole_words: bool) -> Vec<Range<usize>> {
        search::find(self, needle, case_sensitive, whole_words, usize::MAX)
    }
    pub fn find_opts_limited(&self, needle: &str, case_sensitive: bool, whole_words: bool, limit: usize) -> Vec<Range<usize>> {
        if self.is_empty() {
            return vec![];
        }
        search::find(self, needle, case_sensitive, whole_words, limit)
    }
    pub fn find_with(&self, matcher: impl Fn(&[char]) -> Vec<Range<usize>>) -> Vec<Range<usize>> {
        let mut chars = Vec::with_capacity(self.glyphs.len());
        let mut positions = Vec::with_capacity(self.glyphs.len());
        for (i, glyph) in self.glyphs.iter().enumerate() {
            if i > 0 && (self.gap(i) || self.line_of.get(i - 1) != self.line_of.get(i)) && chars.last().is_some_and(|&c| c != ' ') {
                chars.push(' ');
                positions.push(usize::MAX);
            }
            chars.extend(glyph.text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }));
            positions.resize(chars.len(), i);
        }
        matcher(&chars)
            .into_iter()
            .filter_map(|span| {
                let mut indices = positions.get(span)?.iter().copied().filter(|&n| n != usize::MAX);
                let first = indices.next()?;
                let last = indices.next_back().unwrap_or(first);
                Some(first..last + 1)
            })
            .collect()
    }
    pub fn glyph_at(&self, x: f32, y: f32) -> Option<usize> {
        self.glyphs.iter().position(|g| (g.rect[0]..=g.rect[2]).contains(&x) && (g.rect[1]..=g.rect[3]).contains(&y))
    }
    pub fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        self.nearest_above(x, y, f32::INFINITY)
    }
    pub fn nearest_above(&self, x: f32, y: f32, bottom: f32) -> Option<usize> {
        let (mut hit, mut row, mut nearby) = (Closest::default(), Closest::default(), Closest::default());
        for (i, g) in self.glyphs.iter().enumerate().filter(|(_, g)| g.above(bottom)) {
            let distance = || {
                let d = |axis: usize, target: f32| g.quad.iter().map(|p| p[axis]).sum::<f32>() * 0.25 - target;
                d(0, x).powi(2) + d(1, y).powi(2)
            };
            if quad_contains(&g.quad, x, y) {
                hit.consider(i, 0., distance());
                continue;
            }
            if hit.0.is_some() {
                continue;
            }
            let [x0, y0, x1, y1] = g.rect;
            let dx = (x0 - x).max(x - x1).max(0.);
            let dy = (y0 - y).max(y - y1).max(0.);
            let d = distance();
            if dy == 0. {
                row.consider(i, dx, d);
            }
            nearby.consider(i, dx + 3. * dy, d);
        }
        if let Some(i) = hit.index() {
            return Some(i);
        }
        let n = nearby.index()?;
        let Some(r) = row.index().filter(|r| *r != n) else { return Some(n) };
        let near = self.glyphs[n].rect;
        let same = self.glyphs[r].rect;
        let lx = self.line_span(r);
        if lx.is_some_and(|(a, b)| !(a..=b).contains(&x)) && self.line_of.get(r).is_some_and(|line| self.barcode_lines().contains(line)) {
            return Some(n);
        }
        if (near[1] - y).max(y - near[3]) <= height(near) * 0.5 {
            let edge = match (lx, x > same[2]) {
                (Some((v, _)), true) | (Some((_, v)), false) => v,
                (None, true) => same[2],
                _ => same[0],
            };
            let reach = GUTTER_ROWS * height(same);
            if self.gutter_strip(edge, x, y - reach, y + reach, height(same)).is_some() {
                return Some(n);
            }
        }
        Some(r)
    }
    pub fn word_at(&self, i: usize) -> Option<(usize, usize)> {
        self.glyphs.get(i)?;
        let joined = |j: usize| self.space_before.get(j) == Some(&false) && self.line_of.get(j - 1) == self.line_of.get(j);
        let left = (1..=i).rev().take_while(|&j| joined(j) && self.glyphs[j - 1].ink()).count();
        let right = (i + 1..self.glyphs.len()).take_while(|&j| joined(j) && self.glyphs[j].ink()).count();
        Some((i - left, i + right))
    }
    pub fn line_at(&self, i: usize) -> Option<(usize, usize)> {
        let rows = self.line_of.get(..self.glyphs.len().min(self.line_of.len()))?;
        let n = rows.get(i)?;
        let a = rows[..i].iter().rposition(|v| v != n).map_or(0, |j| j + 1);
        let b = rows[i..].iter().take_while(|&v| v == n).count();
        Some((a, i + b - 1))
    }
    pub fn line_rects(&self, range: Range<usize>) -> Vec<Box4> {
        self.line_rects_above(range, f32::INFINITY)
    }
    pub fn line_rects_above(&self, range: Range<usize>, bottom: f32) -> Vec<Box4> {
        self.regions((range.start..range.end.min(self.glyphs.len())).filter(|&i| self.glyphs[i].above(bottom)))
    }
    pub fn glyph_rects(&self, glyphs: &[usize]) -> Vec<Box4> {
        self.regions(glyphs.iter().copied())
    }
    fn regions(&self, order: impl Iterator<Item = usize>) -> Vec<Box4> {
        let mut out = vec![];
        let mut next = None;
        for i in order {
            let Some((g, &row)) = self.glyphs.get(i).zip(self.line_of.get(i)) else { break };
            if next == Some((i, row))
                && let Some(last) = out.last_mut()
            {
                union(last, &g.rect);
            } else {
                out.push(g.rect);
            }
            next = Some((i + 1, row));
        }
        out
    }
    pub fn row_ends(&self, unit: (usize, usize), to: (usize, usize)) -> (usize, usize) {
        let rect = |idx: usize| self.glyphs.get(idx).map(|g| g.rect);
        let ends = |(a, b)| if rect(a).zip(rect(b)).is_some_and(|(x, y)| y[0] < x[0]) { (b, a) } else { (a, b) };
        let ((a, b), (c, d)) = (ends(unit), ends(to));
        let forward = if let Some((s, t)) = rect(a).zip(rect(c)) {
            let diff = mid(t, 1) - mid(s, 1);
            if diff.abs() * 2. > height(s).min(height(t)) { diff > 0. } else { s[0] < t[0] }
        } else {
            to.0 > unit.0
        };
        if forward { (a, d) } else { (b, c) }
    }

    fn band(&self, y0: f32, y1: f32) -> BTreeMap<u32, Box4> {
        let mut rows = BTreeMap::new();
        for (g, &row) in self.glyphs.iter().zip(&self.line_of) {
            if (y0..=y1).contains(&mid(g.rect, 1)) && g.ink() {
                rows.entry(row).and_modify(|r| union(r, &g.rect)).or_insert(g.rect);
            }
        }
        rows
    }
    pub fn visual_between(&self, anchor: usize, head: usize, head_x: Option<f32>) -> Option<Vec<usize>> {
        if self.line_of.get(anchor)? == self.line_of.get(head)? {
            return None;
        }
        let a = self.glyphs.get(anchor)?;
        let h = self.glyphs.get(head)?;
        if [a, h].iter().any(|g| g.direction[1].abs() > WORD_GAP) {
            return None;
        }
        let [u, v] = if mid(a.rect, 1) <= mid(h.rect, 1) { [a.rect, h.rect] } else { [h.rect, a.rect] };
        let (start, end) = (anchor.min(head), anchor.max(head));
        let y0 = u[1].min(v[1]);
        let y1 = u[3].max(v[3]);
        let single = covers(u, v) && covers(v, u);
        let extra = self.glyphs[start..=end].iter().any(|g| !(y0..=y1).contains(&mid(g.rect, 1)));
        if single && !extra {
            return None;
        }
        let width = height(a.rect);
        let ((left, right), (left2, right2)) = self.line_span(anchor).zip(self.line_span(head))?;
        let to = head_x.unwrap_or(mid(h.rect, 0));
        let from = if to >= mid(a.rect, 0) { left } else { right };
        let pad = if single { GUTTER_ROWS * width } else { 0. };
        let gutter = self.gutter_strip(from, to, y0 - pad, y1 + pad, width);
        if !extra && gutter.is_none() {
            return None;
        }
        let lines = self.band(y0 - pad, y1 + pad);
        if let Some((x0, x1)) = gutter {
            let left_cells = lines.values().filter(|r| (from.min(to)..=x0).contains(&r[2]));
            let right_cells = lines.values().filter(|r| (x1..=to.max(from).max(x1 + x1 - x0)).contains(&r[0]));
            if column(left_cells, x1 - x0) && column(right_cells, x1 - x0) {
                return None;
            }
        }
        let indices = if single {
            self.glyphs_in([u[0].min(v[0]), y0, u[2].max(v[2]), y1])
        } else {
            if [a, h].iter().any(|g| g.direction[0] <= 0. || g.text.chars().any(is_rtl)) {
                return None;
            }
            let pointer = head_x.filter(|v| v.is_finite());
            let min = left.min(left2).min(pointer.unwrap_or(f32::INFINITY));
            let max = if gutter.is_some() { f32::INFINITY } else { right.max(right2).max(pointer.unwrap_or(f32::NEG_INFINITY)) };
            let mut band: Vec<_> = self
                .glyphs
                .iter()
                .zip(&self.line_of)
                .enumerate()
                .filter_map(|(idx, (g, n))| {
                    let r = lines.get(n)?;
                    ((y0..=y1).contains(&mid(g.rect, 1)) && r[0].max(min) < r[2].min(max)).then_some(idx)
                })
                .collect();
            if gutter.is_some() && !self.table_rows(&band) {
                return None;
            }
            band.retain(|&i| {
                let r = self.glyphs[i].rect;
                (mid(r, 1) > u[3] || mid(r, 0) >= u[0]) && (mid(r, 1) < v[1] || mid(r, 0) <= v[2])
            });
            band
        };
        if indices.is_empty() || indices.iter().copied().eq(start..=end) && !self.parallel_rows(&indices) {
            return None;
        }
        Some(indices)
    }
    fn parallel_rows(&self, ids: &[usize]) -> bool {
        let mut boxes: Vec<Box4> = Vec::new();
        let mut current = None;
        for &i in ids {
            let Some((g, &line)) = self.glyphs.get(i).zip(self.line_of.get(i)) else { continue };
            if current == Some(line)
                && let Some(r) = boxes.last_mut()
            {
                union(r, &g.rect);
            } else if boxes.len() == SIDE_BY_SIDE_LINES {
                break;
            } else {
                boxes.push(g.rect);
                current = Some(line);
            }
        }
        boxes.sort_unstable_by(|a, b| mid(*a, 1).total_cmp(&mid(*b, 1)));
        boxes.iter().enumerate().any(|(i, &a)| boxes[i + 1..].iter().take_while(|&&b| mid(b, 1) <= a[3]).any(|&b| covers(b, a)))
    }
    fn table_rows(&self, ids: &[usize]) -> bool {
        let mut boxes: Vec<_> = ids.iter().filter_map(|&i| self.glyphs.get(i)).filter(|g| g.ink()).map(|g| g.rect).collect();
        boxes.sort_by(|a, b| mid(*a, 1).total_cmp(&mid(*b, 1)));
        let mut remaining = &mut boxes[..];
        let mut multi = 0;
        let mut count = 0;
        while let Some(&r) = remaining.first() {
            let h = height(r).max(0.1);
            let len = remaining.partition_point(|b| mid(*b, 1) <= mid(r, 1) + h * 0.6).max(1);
            let (row, rest) = remaining.split_at_mut(len);
            row.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
            let mut reach = row[0][2];
            for cell in &row[1..] {
                if cell[0] - reach > ROW_CELL_GAP * h {
                    multi += 1;
                    break;
                }
                reach = reach.max(cell[2]);
            }
            count += 1;
            remaining = rest;
        }
        multi as f32 >= count as f32 * ROW_CELLS
    }
    #[cfg(test)]
    fn gutter_between(&self, x0: f32, x1: f32, top: f32, bottom: f32, width: f32) -> bool {
        self.gutter_strip(x0, x1, top, bottom, width).is_some()
    }
    fn gutter_strip(&self, x0: f32, x1: f32, top: f32, bottom: f32, width: f32) -> Option<(f32, f32)> {
        let (lo, hi) = (x0.min(x1), x0.max(x1));
        if !(width > 0. && hi - lo >= width) {
            return None;
        }
        let mut rects: Vec<_> = self.glyphs.iter().map(|g| g.rect).filter(|r| (top..=bottom).contains(&mid(*r, 1))).collect();
        rects.sort_unstable_by(|a, b| mid(*a, 1).total_cmp(&mid(*b, 1)));
        let parted = |start: f32, end: f32| {
            let mut last = [None, None];
            let mut multi = [false, false];
            for &r in &rects {
                for (i, yes) in [r[2] <= start && (start <= lo || r[2] >= lo), r[0] >= end && (end >= hi || r[0] <= hi)].into_iter().enumerate() {
                    if !yes || multi[i] {
                        continue;
                    }
                    let y = mid(r, 1);
                    if let Some(prev) = last[i].replace(y) {
                        multi[i] = y - prev > width * 0.5;
                    }
                }
                if multi == [true, true] {
                    return true;
                }
            }
            false
        };
        let mut strips: Vec<_> = rects.iter().filter(|r| r[2] > lo && r[0] < hi).map(|r| (r[0], r[2])).collect();
        strips.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut right = lo;
        for (a, b) in strips.into_iter().chain([(hi, hi)]) {
            if a - right >= width && parted(right, a) {
                return Some((right, a));
            }
            right = right.max(b);
            if right >= hi {
                break;
            }
        }
        None
    }
    fn barcode_lines(&self) -> HashSet<u32> {
        let mut ids = Vec::new();
        let mut spans: Vec<(usize, Box4)> = Vec::new();
        for (&row, g) in self.line_of.iter().zip(&self.glyphs) {
            if ids.last() == Some(&row)
                && let Some((len, r)) = spans.last_mut()
            {
                *len += 1;
                union(r, &g.rect);
            } else {
                ids.push(row);
                spans.push((1, g.rect));
            }
        }
        barcode_rows(&spans).into_iter().zip(ids).filter_map(|(yes, id)| yes.then_some(id)).collect()
    }
    fn line_span(&self, i: usize) -> Option<(f32, f32)> {
        let (a, b) = self.line_at(i)?;
        let mut all = self.glyphs[a].rect;
        let mut ink = None;
        for glyph in &self.glyphs[a..=b] {
            union(&mut all, &glyph.rect);
            if glyph.ink() {
                union(ink.get_or_insert(glyph.rect), &glyph.rect);
            }
        }
        let r = ink.unwrap_or(all);
        Some((r[0], r[2]))
    }
    pub fn glyphs_in(&self, rect: Box4) -> Vec<usize> {
        let bounds = [0, 1].map(|i| rect[i].min(rect[i + 2])..=rect[i].max(rect[i + 2]));
        self.glyphs
            .iter()
            .enumerate()
            .filter_map(|(i, g)| bounds.iter().enumerate().all(|(k, range)| range.contains(&mid(g.rect, k))).then_some(i))
            .collect()
    }

    pub fn column_text(&self, glyphs: &[usize]) -> String {
        struct Cell {
            row: u32,
            area: Box4,
            last: usize,
            value: String,
        }
        let mut cells: Vec<Cell> = vec![];
        let mut turned = false;
        for &i in glyphs {
            let Some((g, &row)) = self.glyphs.get(i).zip(self.line_of.get(i)) else { continue };
            turned |= g.direction[1].abs() > WORD_GAP;
            if let Some(c) = cells.last_mut()
                && row == c.row
            {
                let prev = self.glyphs[c.last].rect;
                if g.rect[0] - prev[2] < CELL_GAP * height(prev).max(height(g.rect)) {
                    if self.gap(i) || i != c.last + 1 {
                        c.value.push(' ');
                    }
                    c.value.push_str(&g.text);
                    c.last = i;
                    union(&mut c.area, &g.rect);
                    continue;
                }
            }
            cells.push(Cell { row, area: g.rect, last: i, value: g.text.clone() });
        }
        if !turned {
            cells.sort_by(|a, b| mid(a.area, 1).total_cmp(&mid(b.area, 1)));
        }
        let mut result = String::new();
        let mut first = true;
        let mut remain = cells.as_mut_slice();
        while let Some(origin) = remain.first() {
            let n = if turned { 1 } else { 1 + remain[1..].iter().take_while(|cell| covers(origin.area, cell.area)).count() };
            let (row, tail) = remain.split_at_mut(n);
            let rtl = row.iter().all(|c| c.value.chars().any(is_rtl));
            row.sort_by(|a, b| {
                let cmp = a.area[0].total_cmp(&b.area[0]);
                if rtl { cmp.reverse() } else { cmp }
            });
            if !first {
                result.push('\n');
            }
            first = false;
            for (k, cell) in row.iter().enumerate() {
                if k > 0 {
                    result.push('\t');
                }
                result.push_str(&cell.value);
            }
            remain = tail;
        }
        result
    }
}

fn column<'a>(cells: impl Iterator<Item = &'a Box4>, gap: f32) -> bool {
    let mut rows: Vec<_> = cells.copied().take(SIDE_BY_SIDE_LINES + 1).collect();
    if !(2..=SIDE_BY_SIDE_LINES).contains(&rows.len()) {
        return false;
    }
    rows.sort_unstable_by(|a, b| mid(*a, 1).total_cmp(&mid(*b, 1)));
    if rows.windows(2).any(|p| covers(p[0], p[1]) || covers(p[1], p[0])) {
        return false;
    }
    let mut domain = rows[0];
    let mut h = 0f32;
    for &r in &rows {
        union(&mut domain, &r);
        h = h.max(height(r));
    }
    let w = domain[2] - domain[0];
    let rag = w * RUNNING_TEXT_RAG;
    w >= gap * 0.5
        && w >= RUNNING_TEXT_EMS * h
        && [0, 2].into_iter().all(|axis| rows.iter().filter(|r| (r[axis] - domain[axis]).abs() <= rag).count() * 2 >= rows.len())
}
/// Line heights above and below a point (or a one-row drag) looked over for a gutter.
const GUTTER_ROWS: f32 = 4.0;
/// The share of a row selection's visual rows that must have cells side by side for the rows to be
/// a table's: a column of running text beside a sidebar has such cells on only some of its rows.
const ROW_CELLS: f32 = 0.75;
/// A gap of this many line heights between two glyphs of a row parts two cells (a word gap is
/// about a third of a line height).
const ROW_CELL_GAP: f32 = 2.0;
/// Running text is at least this many line heights wide; terms, labels and narrow cells are not.
const RUNNING_TEXT_EMS: f32 = 8.0;
/// The share of a column's width its running text's lines may fall short of its edges by.
const RUNNING_TEXT_RAG: f32 = 0.2;
/// Lines a selection compares pairwise to tell a table from running text.
const SIDE_BY_SIDE_LINES: usize = 256;

use craft_pdf::interpret::TransformExt;

mod device;
mod layout;
mod order;

use device::{CELL_GAP, WORD_GAP};
#[cfg(test)]
use device::{MAX_REDRAW_TEXT, REDRAW_TEXT_BYTES, Replaced, TextDevice, ligature_letters};
pub(crate) use device::{extract_page, extract_page_filtered};
pub use layout::layout;
#[cfg(test)]
use layout::{from_upright, to_upright};
use layout::{is_rtl, union};
use order::barcode_rows;
#[cfg(test)]
use order::{Run, Scratch, Seg, collide, restarts_run};

#[cfg(test)]
mod tests;
