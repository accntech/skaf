//! Prepare a form ▸ automatic field detection: find where a printed form expects answers —
//! underscores, rules, boxes, comb cells, checkboxes, grouped radio circles and signature blanks —
//! and name each new field from the label next to it (Acrobat's auto-naming).
//!
//! [`detect`] is a pure function over the page's words and drawn shapes; [`page_shapes`] reads
//! the shapes from a page's content, [`raster::shapes`] from a picture of the page (a scan).

use craft_pdf::cos::content::{Matrix, Pieces};
use craft_pdf::cos::{DecodeBudget, Document, Object};

mod controls;
pub mod raster;

/// A piece of text on the page, in user space.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// [x0, y0, x1, y1], y up.
    pub rect: [f64; 4],
}

/// Shapes drawn on the page, in user space: rectangle paths, round outlines and horizontal segments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shapes {
    pub boxes: Vec<[f64; 4]>,
    pub circles: Vec<[f64; 4]>,
    pub rules: Vec<[f64; 4]>,
}

/// What detection proposes.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text,
    CheckBox,
    Signature,
    /// Each option has its own rectangle and export value. Options in a group share a field name.
    Radio {
        export: String,
    },
    /// A row of touching cells, one character each: a text field with the comb flag and
    /// `cells` as its character limit.
    Comb {
        cells: usize,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub kind: Kind,
    pub rect: [f64; 4],
    /// From the nearby label, made a valid field name.
    pub name: String,
}

/// The most points a subpath may have and still be read as a rectangle: its four corners plus
/// points along its sides (#2942: a cell drawn with a midpoint on each vertical side).
const MAX_RECT_POINTS: usize = 16;

/// Maximum rectangle inputs examined for combs and boxes, and maximum combined drawn/existing
/// rectangle inputs examined for check-box labels. Count inputs before filtering or deduplication:
/// repeated or irrelevant rectangles must not defeat the bound on pairwise comparisons.
pub const MAX_DETECTION_BOXES: usize = 2000;

/// Graphics states saved (`q`) and kept at once while detecting; deeper saves are counted, not kept.
const MAX_SAVES: usize = 256;

/// The graphics states a page saves (`q`) as detection follows its matrix: at most [`MAX_SAVES`]
/// kept, deeper ones counted so each `Q` still closes its own. Of those not kept: the matrix when
/// the first was made, which closing the last restores; the shallowest a `cm` changed the matrix
/// in; and whether a `Q` has closed that one, so the matrix isn't known until the last closes.
#[derive(Default)]
struct Saves {
    kept: Vec<Matrix>,
    overflow: Option<UntrackedSaves>,
}

struct UntrackedSaves {
    depth: usize,
    base: Matrix,
    matrix: MatrixKnowledge,
}

enum MatrixKnowledge {
    NoRecordedMove,
    MovedAt(usize),
    Unknown,
}

impl Saves {
    fn save(&mut self, ctm: Matrix) {
        if let Some(overflow) = &mut self.overflow {
            overflow.depth = overflow.depth.saturating_add(1);
        } else if self.kept.len() < MAX_SAVES {
            self.kept.push(ctm);
        } else {
            self.overflow = Some(UntrackedSaves { depth: 1, base: ctm, matrix: MatrixKnowledge::NoRecordedMove });
        }
    }

    fn restore(&mut self, matrix: &mut Matrix) {
        match &mut self.overflow {
            None => {
                if let Some(previous) = self.kept.pop() {
                    *matrix = previous;
                }
            }
            Some(overflow) if overflow.depth == 1 => {
                *matrix = overflow.base;
                self.overflow = None;
            }
            Some(overflow) => {
                overflow.depth -= 1;
                // Restoring an unrecorded state is conservative until we can restore the base.
                let known = matches!(overflow.matrix, MatrixKnowledge::MovedAt(depth) if overflow.depth >= depth);
                if !known {
                    overflow.matrix = MatrixKnowledge::Unknown;
                }
            }
        }
    }

    /// A `cm` changed the matrix at the current depth.
    fn moved(&mut self) {
        if let Some(overflow) = &mut self.overflow {
            match &mut overflow.matrix {
                MatrixKnowledge::NoRecordedMove => overflow.matrix = MatrixKnowledge::MovedAt(overflow.depth),
                MatrixKnowledge::MovedAt(depth) => *depth = (*depth).min(overflow.depth),
                MatrixKnowledge::Unknown => {}
            }
        }
    }

    fn matrix_is_unknown(&self) -> bool {
        self.overflow.as_ref().is_some_and(|overflow| matches!(overflow.matrix, MatrixKnowledge::Unknown))
    }
}

#[derive(Clone, Copy, Default)]
enum Outline {
    #[default]
    Straight,
    Curved,
    Complex,
}

#[derive(Clone, Copy, Default)]
enum Closure {
    #[default]
    Open,
    Closed,
}

/// The rectangles and horizontal segments a page draws (stroked or filled), in user space.
#[derive(Default)]
struct DetectionPath {
    points: Vec<[f64; 2]>,
    rules: Vec<[f64; 4]>,
    outline: Outline,
    closure: Closure,
}

impl DetectionPath {
    fn finish(&mut self, paths: &mut Vec<Self>) {
        let path = std::mem::take(self);
        if !path.rules.is_empty() || (!matches!(path.outline, Outline::Complex) && path.points.len() >= 4) {
            paths.push(path);
        }
    }

    fn rectangle(&self, implicitly_closed: bool) -> Option<[f64; 4]> {
        const EPS: f64 = 1e-6;
        let near = |a: f64, b: f64| (a - b).abs() < EPS;
        let between = |a: f64, m: f64, b: f64| m >= a.min(b) - EPS && m <= a.max(b) + EPS;
        let mut points = self.points.as_slice();
        if !matches!(self.outline, Outline::Straight) || points.len() < 4 || points.iter().flatten().any(|item| !item.is_finite()) {
            return None;
        }
        let first = points[0];
        let last = *points.last()?;
        if near(first[0], last[0]) && near(first[1], last[1]) {
            points = &points[..points.len() - 1];
        } else if matches!(self.closure, Closure::Open) && !implicitly_closed {
            return None;
        }
        let count = points.len();
        if count < 4 {
            return None;
        }

        let corners = if count == 4 {
            [0, 1, 2, 3]
        } else {
            // Replace repeated shifting of the vertex vector with a linked ring. After a
            // removal, only the two adjoining vertices can become removable.
            let mut ring: Vec<_> = (0..count).map(|i| [(i + count - 1) % count, (i + 1) % count]).collect();
            let removable = |i: usize, ring: &[[usize; 2]]| {
                let [previous, next] = ring[i];
                let (a, m, b) = (points[previous], points[i], points[next]);
                (0..2).any(|axis| near(a[axis], m[axis]) && near(b[axis], m[axis]) && between(a[1 - axis], m[1 - axis], b[1 - axis]))
            };
            let mut drop: std::collections::BTreeSet<_> = (0..count).filter(|&i| removable(i, &ring)).collect();
            let mut start = 0;
            for _ in 4..count {
                let i = drop.pop_first()?;
                let [previous, next] = ring[i];
                if i == start {
                    start = next;
                }
                ring[previous][1] = next;
                ring[next][0] = previous;
                for j in [previous, next] {
                    if removable(j, &ring) {
                        drop.insert(j);
                    } else {
                        drop.remove(&j);
                    }
                }
            }
            let second = ring[start][1];
            let third = ring[second][1];
            [start, second, third, ring[third][1]]
        };

        let mut bounds = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let mut axis = [false; 4];
        for (edge, horizontal) in axis.iter_mut().enumerate() {
            let [x, y] = points[corners[edge]];
            let [nx, ny] = points[corners[(edge + 1) % 4]];
            *horizontal = near(y, ny);
            if *horizontal == near(x, nx) {
                return None;
            }
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
        }
        ((0..4).all(|i| axis[i] != axis[(i + 1) % 4])).then_some(bounds)
    }
}

/// The shapes page `page`'s content draws, its streams decoded within one page's allowance
/// ([`DecodeBudget::page`]), however often `/Contents` lists the same stream.
pub fn page_shapes(doc: &Document, page: usize) -> Shapes {
    shapes_within(doc, page, &mut DecodeBudget::page())
}

/// One unpainted PDF path. Keep explicit rectangles apart from candidates detected from
/// its edges, since rectangles are reported first when the path is painted.
#[derive(Default)]
struct PathCollector {
    current: Option<[f64; 2]>,
    part: DetectionPath,
    parts: Vec<DetectionPath>,
    boxes: Vec<[f64; 4]>,
}

impl PathCollector {
    fn begin(&mut self, start: Option<[f64; 2]>) {
        self.part.finish(&mut self.parts);
        self.current = start;
        self.part.points.extend(start);
    }

    fn line(&mut self, end: [f64; 2]) {
        let Some(start) = self.current.replace(end) else {
            self.current = None;
            return;
        };
        if matches!(self.part.closure, Closure::Closed) || matches!(self.part.outline, Outline::Curved) {
            self.part.outline = Outline::Complex;
        }
        if matches!(self.part.outline, Outline::Straight) {
            if self.part.points.len() > MAX_RECT_POINTS {
                self.part.outline = Outline::Complex;
            } else {
                if self.part.points.is_empty() {
                    self.part.points.push(start);
                }
                self.part.points.push(end);
            }
        }
        if (start[1] - end[1]).abs() < 0.5 && (start[0] - end[0]).abs() > 1.0 {
            self.part.rules.push([start[0].min(end[0]), start[1], start[0].max(end[0]), start[1]]);
        }
    }

    // Sample at most eight cubic segments. A radio outline typically consists of four
    // quarter arcs. Mixed straight and curved paths (rounded boxes) are not circles.
    fn curve(&mut self, first: [f64; 2], second: [f64; 2], end: [f64; 2]) {
        let start = self.current.replace(end);
        let part = &mut self.part;
        let can_sample = matches!(part.closure, Closure::Open)
            && (matches!(part.outline, Outline::Curved) || matches!(part.outline, Outline::Straight) && part.points.len() == 1)
            && part.points.len() < 1 + 8 * 4;
        part.outline = if can_sample { Outline::Curved } else { Outline::Complex };
        let Some(start) = start.filter(|_| can_sample) else { return };
        for t in [0.25, 0.5, 0.75, 1.0] {
            let u = 1.0 - t;
            part.points.push([0, 1].map(|i| u * u * u * start[i] + 3.0 * u * u * t * first[i] + 3.0 * u * t * t * second[i] + t * t * t * end[i]));
        }
    }

    fn paint(&mut self, out: &mut Shapes, operator: &[u8]) {
        let close = matches!(operator, b"s" | b"b" | b"b*");
        let filled = !matches!(operator, b"S" | b"s");
        let stroked = !matches!(operator, b"f" | b"F" | b"f*");
        if close {
            self.part.closure = Closure::Closed;
        }
        self.part.finish(&mut self.parts);
        let mut edges = Vec::new();
        for part in self.parts.drain(..) {
            if stroked
                && matches!(part.outline, Outline::Curved)
                && let Some(rect) = controls::circle(&part.points)
            {
                out.circles.push(rect);
            } else if let Some(rectangle) = part.rectangle(filled) {
                self.boxes.push(rectangle);
            } else {
                edges.extend(part.rules);
            }
        }
        for [left, bottom, right, top] in self.boxes.drain(..) {
            if top - bottom < 1.5 && right - left > 1.0 {
                let middle = (top + bottom) / 2.0;
                out.rules.push([left, middle, right, middle]);
            } else {
                out.boxes.push([left, bottom, right, top]);
            }
        }
        out.rules.extend(edges);
        self.current = None;
    }

    fn clear(&mut self) {
        self.boxes.clear();
        self.parts.clear();
        self.part = DetectionPath::default();
        self.current = None;
    }
}

/// Decode each listed piece once per occurrence and consume the content operator stream.
pub(crate) fn shapes_within(doc: &Document, page: usize, budget: &mut DecodeBudget) -> Shapes {
    let mut result = Shapes::default();
    let Some(page) = model::pages(doc).into_iter().nth(page) else { return result };
    let Some(contents) = page.dict.get(b"Contents") else { return result };
    let resolved = doc.resolve(contents);
    let pieces: Vec<_> = match resolved.as_ref() {
        Object::Array(entries) => entries
            .iter()
            .filter_map(|entry| match doc.resolve(entry).as_ref() {
                Object::Stream(stream) => Some(budget.decode(stream).unwrap_or_default()),
                _ => None,
            })
            .collect(),
        Object::Stream(stream) => vec![budget.decode(stream).unwrap_or_default()],
        _ => return result,
    };
    let data = Pieces::join(&pieces);
    drop(pieces);

    let mut state = Saves::default();
    let mut matrix = Matrix::IDENTITY;
    let mut path = PathCollector::default();
    for operation in craft_pdf::cos::content::ops(data.data()) {
        let operator = operation.op.as_slice();
        let transform = move |[x, y]: [f64; 2]| {
            let (x, y) = matrix.apply(x, y);
            [x, y]
        };
        match operator {
            b"q" => state.save(matrix),
            b"Q" => state.restore(&mut matrix),
            b"cm" => {
                if let Some(operands) = operation.nums::<6>() {
                    matrix = Matrix(operands).then(&matrix);
                    state.moved();
                }
            }
            b"re" => {
                path.part.finish(&mut path.parts);
                if let Some([x, y, width, height]) = operation.nums::<4>() {
                    let (right, top) = (x + width, y + height);
                    path.boxes.push(matrix.bbox([x.min(right), y.min(top), x.max(right), y.max(top)]));
                    let start = transform([x, y]);
                    path.current = Some(start);
                    path.part.points.push(start);
                    path.part.outline = Outline::Complex;
                }
            }
            b"m" => path.begin(operation.nums::<2>().map(transform)),
            b"l" => {
                if let Some(end) = operation.nums::<2>().map(transform) {
                    path.line(end);
                }
            }
            b"c" | b"v" | b"y" => {
                let curve = match operator {
                    b"c" => operation.nums::<6>().map(|[a, b, c, d, x, y]| (transform([a, b]), transform([c, d]), transform([x, y]))),
                    b"v" => operation.nums::<4>().zip(path.current).map(|([c, d, x, y], start)| (start, transform([c, d]), transform([x, y]))),
                    _ => operation.nums::<4>().map(|[a, b, x, y]| (transform([a, b]), transform([x, y]), transform([x, y]))),
                };
                if let Some((first, second, end)) = curve {
                    path.curve(first, second, end);
                } else {
                    path.part.outline = Outline::Complex;
                }
            }
            b"h" => {
                path.part.closure = Closure::Closed;
                path.current = path.part.points.first().copied().or(path.current);
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                if state.matrix_is_unknown() {
                    path.clear();
                } else {
                    path.paint(&mut result, operator);
                }
            }
            b"n" => path.clear(),
            _ => {}
        }
    }
    result
}

fn mid(r: [f64; 4]) -> f64 {
    (r[1] + r[3]) / 2.0
}

/// Characters retained when deriving a field name from the surrounding label.
fn label_character(letter: char) -> bool {
    letter.is_alphanumeric() || matches!(letter, '-' | '/')
}

/// Stop at the field-name limit without first concatenating the source strings.
fn label_text<'a>(pieces: impl IntoIterator<Item = &'a str>) -> String {
    let mut label = String::new();
    let mut available = 40usize;
    let mut gap = false;
    for word in pieces {
        for c in word.chars() {
            if !label_character(c) {
                gap = !label.is_empty();
                continue;
            }
            let cost = 1 + usize::from(gap);
            if cost > available {
                return label;
            }
            if gap {
                label.push(' ');
            }
            label.push(c);
            available -= cost;
            if available == 0 {
                return label;
            }
            gap = false;
        }
        gap = !label.is_empty();
    }
    label
}

/// The page's words are sorted once by left edge. Scan back to the gap
/// before the nearest label, then read the retained span in display order.
fn label_for(words: &[&Word], rect: [f64; 4]) -> String {
    let [left, bottom, right, top] = rect;
    let band = (top - bottom).max(10.0) * 0.7;
    let baseline = mid(rect);
    let beside = |word: &&Word| {
        let distance = left - word.rect[2];
        (mid(word.rect) - baseline).abs() < band && word.rect[2] <= left + 1.0 && distance < 250.0
    };
    let mut start = words.len();
    let mut last = None;
    for (at, &word) in words.iter().enumerate().rev() {
        if !beside(&word) {
            continue;
        }
        if last.is_some_and(|next: f64| next - word.rect[2] > 24.0) || word.text.bytes().all(|byte| byte == b'_') {
            break;
        }
        last = Some(word.rect[0]);
        start = at;
    }
    let label = label_text(words[start..].iter().copied().filter(beside).map(|word| word.text.as_str()));
    if !label.is_empty() {
        return label;
    }

    let above = words.iter().copied().filter(|word| {
        let [x, y, end, _] = word.rect;
        y >= top - 1.0 && y - top < 24.0 && x < right && end > left - 4.0
    });
    let Some(lowest) = above.clone().map(|word| mid(word.rect)).min_by(f64::total_cmp) else {
        return String::new();
    };
    label_text(above.filter(|word| (mid(word.rect) - lowest).abs() < 3.0).map(|word| word.text.as_str()))
}

/// Sort items into reading order: top to bottom (rows within 8 pt of the row's first), left to right.
fn sort_reading_order<T>(items: Vec<T>, rect_of: impl Fn(&T) -> [f64; 4]) -> Vec<T> {
    let mut placed: Vec<_> = items
        .into_iter()
        .map(|item| {
            let rect = rect_of(&item);
            (mid(rect), rect[0], item)
        })
        .collect();
    placed.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut start = 0;
    let mut row_anchor = f64::INFINITY;
    for index in 0..placed.len() {
        let y = placed[index].0;
        if row_anchor - y > 8.0 {
            placed[start..index].sort_by(|a, b| a.1.total_cmp(&b.1));
            start = index;
            row_anchor = y;
        }
    }
    placed[start..].sort_by(|a, b| a.1.total_cmp(&b.1));
    placed.into_iter().map(|(_, _, item)| item).collect()
}

/// The label for a check box at `rect`: the nearer unclaimed phrase on the same line (to its
/// right or to its left), without crossing or stealing a phrase that sits closer to an adjacent
/// check box on the line.
fn checkbox_label(words: &[&Word], rect: [f64; 4], boxes: &[[f64; 4]], used: &mut std::collections::HashSet<usize>) -> String {
    let center = mid(rect);
    let height = (rect[3] - rect[1]).max(10.0);
    let (mut prior, mut following) = (f64::NEG_INFINITY, f64::INFINITY);
    for &neighbor in boxes {
        if neighbor == rect {
            continue;
        }
        #[cfg(test)]
        work_bound_tests::record_comparison();
        if (mid(neighbor) - center).abs() < height.max(neighbor[3] - neighbor[1]) * 0.7 {
            if neighbor[2] <= rect[0] + 1.0 {
                prior = prior.max(neighbor[2]);
            }
            if neighbor[0] >= rect[2] - 1.0 {
                following = following.min(neighbor[0]);
            }
        }
    }

    let mut left = Vec::new();
    let mut right = Vec::new();
    for (index, &word) in words.iter().enumerate() {
        let [x0, _, x1, _] = word.rect;
        if used.contains(&index) || (mid(word.rect) - center).abs().partial_cmp(&(height * 0.7)) != Some(std::cmp::Ordering::Less) {
            continue;
        }
        if x1 <= rect[0] + 1.0 && rect[0] - x1 < 200.0 && x0 >= prior - 1.0 {
            left.push((index, word));
        }
        if x0 >= rect[2] - 1.0 && x0 - rect[2] < 200.0 && x1 <= following + 1.0 {
            right.push((index, word));
        }
    }
    let before = checkbox_phrase(left, rect[0], prior, true);
    let after = checkbox_phrase(right, rect[2], following, false);
    let take = match (before, after) {
        (Some(left), Some(right)) if !left.colon && (left.gap < right.gap || right.far_gap <= 24.0 && left.gap <= right.gap) => left,
        (_, Some(right)) => right,
        (Some(left), None) => left,
        (None, None) => return String::new(),
    };
    used.extend(take.indices);
    take.label
}

struct CheckboxPhrase {
    label: String,
    gap: f64,
    far_gap: f64,
    colon: bool,
    indices: Vec<usize>,
}

fn checkbox_phrase(mut words: Vec<(usize, &Word)>, edge: f64, neighboring_edge: f64, before: bool) -> Option<CheckboxPhrase> {
    // Filtering preserves the left-to-right order established by detect().
    if before {
        words.reverse();
    }
    let (near, far, direction) = if before { (2, 0, -1.0) } else { (0, 2, 1.0) };
    let mut position = edge;
    let mut accepted = Vec::new();
    let mut first = None;
    let mut last = None;
    for (index, word) in words {
        let gap = (word.rect[near] - position) * direction;
        let colon = word.text.trim_end().ends_with(':');
        let beyond = ((neighboring_edge - word.rect[far]) * direction).max(0.0);
        if gap > 24.0 || word.text.chars().all(|c| c == '_') || first.is_some() && (if before { colon } else { beyond < gap }) {
            break;
        }
        if word.text.chars().any(label_character) {
            first.get_or_insert(word);
            last = Some(word);
        }
        accepted.push((index, word));
        position = word.rect[far];
    }
    let nearest = first?;
    let furthest = last?;
    let gap = ((nearest.rect[near] - edge) * direction).max(0.0);
    let far_gap = ((neighboring_edge - furthest.rect[far]) * direction).max(0.0);
    if gap > far_gap {
        return None;
    }
    let colon = before && (nearest.text.trim_end().ends_with(':') || accepted.first().is_some_and(|(_, word)| word.text.trim_end().ends_with(':')));
    if before {
        accepted.reverse();
    }
    let label = label_text(accepted.iter().map(|(_, word)| word.text.as_str()));
    (!label.is_empty()).then(|| CheckboxPhrase { label, gap, far_gap, colon, indices: accepted.into_iter().map(|(index, _)| index).collect() })
}

/// Rows of two or more touching cells of one size, as (the row's rect, cell count). Two is
/// enough: dates split into day and month groups of two cells. Cells are square or taller
/// than wide; an empty table of wider cells is not a comb.
fn combs(boxes: &[[f64; 4]]) -> Vec<([f64; 4], usize)> {
    let mut known = std::collections::HashSet::new();
    let cells: Vec<_> = boxes
        .iter()
        .copied()
        .filter(|rect| {
            let [x0, y0, x1, y1] = *rect;
            let (width, height) = (x1 - x0, y1 - y0);
            (5.0..=30.0).contains(&width) && (8.0..=40.0).contains(&height) && width <= 1.2 * height && known.insert(rect.map(f64::to_bits))
        })
        .collect();
    let mut by_left: Vec<_> = (0..cells.len()).collect();
    by_left.sort_unstable_by(|&a, &b| cells[a][0].total_cmp(&cells[b][0]));
    let mut predecessors = vec![false; cells.len()];
    let mut successors = vec![None::<usize>; cells.len()];
    for (index, &[x0, y0, x1, y1]) in cells.iter().enumerate() {
        let lower = by_left.partition_point(|&candidate| cells[candidate][0] < x1 - 1.0);
        let upper = by_left.partition_point(|&candidate| cells[candidate][0] <= x1 + 1.0);
        for &candidate in &by_left[lower..upper] {
            #[cfg(test)]
            work_bound_tests::record_comparison();
            let [left, bottom, right, top] = cells[candidate];
            if (left - x1).abs() <= 1.0 && (bottom - y0).abs() <= 0.5 && (top - y1).abs() <= 0.5 && ((right - left) - (x1 - x0)).abs() <= 0.5 {
                predecessors[candidate] = true;
                successors[index] = Some(successors[index].map_or(candidate, |current| current.min(candidate)));
            }
        }
    }

    // A successor starts strictly farther right. Work from right to left so a shared tail is
    // counted once, retaining the first matching successor in the input order.
    let mut tails = vec![(0, 0); cells.len()];
    for &index in by_left.iter().rev() {
        tails[index] = successors[index].map_or((index, 1), |next| {
            let (last, length) = tails[next];
            (last, length + 1)
        });
    }
    cells
        .iter()
        .enumerate()
        .filter_map(|(index, &[x0, y0, _, y1])| {
            let (last, count) = tails[index];
            (!predecessors[index] && count >= 2).then_some(([x0, y0, cells[last][2], y1], count))
        })
        .collect()
}

/// A balanced bounding-volume tree indexes *all* existing widgets, independently of the
/// proposal/label budget. Far-away widgets can be excluded together instead of rescanning
/// the entire page for each proposal. Construction is O(n log n), with logarithmic depth.
struct WidgetIndex {
    bounds: [f64; 4],
    contents: WidgetContents,
}

enum WidgetContents {
    Leaf(Box<[[f64; 4]]>),
    Branch(Box<WidgetIndex>, Box<WidgetIndex>),
}

fn rectangles_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    #[cfg(test)]
    work_bound_tests::record_comparison();
    (0..2).all(|axis| a[axis] < b[axis + 2] - 1.0 && b[axis] < a[axis + 2] - 1.0)
}

fn cover_boxes(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

impl WidgetIndex {
    fn new(rects: &[[f64; 4]]) -> Option<Self> {
        // A NaN makes the exact overlap predicate false. Infinities and inverted boxes are
        // retained: pruning uses normalized bounds, but leaves preserve original geometry.
        let mut rects: Vec<_> = rects.iter().copied().filter(|r| !r.iter().any(|x| x.is_nan())).collect();
        Self::build(&mut rects, 0)
    }

    fn build(rects: &mut [[f64; 4]], depth: usize) -> Option<Self> {
        if rects.is_empty() {
            return None;
        }
        if rects.len() <= 8 {
            let bounds = rects.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |bounds, &[a, b, c, d]| {
                cover_boxes(bounds, [a.min(c), b.min(d), a.max(c), b.max(d)])
            });
            return Some(Self { bounds, contents: WidgetContents::Leaf(rects.to_vec().into_boxed_slice()) });
        }

        let axis = depth % 2;
        let split = rects.len() / 2;
        rects.select_nth_unstable_by(split, |left, right| left[axis].total_cmp(&right[axis]));
        let (left, right) = rects.split_at_mut(split);
        let left = Self::build(left, depth + 1)?;
        let right = Self::build(right, depth + 1)?;
        let bounds = cover_boxes(left.bounds, right.bounds);
        Some(Self { bounds, contents: WidgetContents::Branch(Box::new(left), Box::new(right)) })
    }

    fn overlaps(&self, rect: [f64; 4], remaining: &mut usize) -> bool {
        // Median splits bound tree height by the bits in the number of rectangles.
        let mut pending = [self; usize::BITS as usize];
        let mut nodes = 1;
        while nodes != 0 {
            nodes -= 1;
            let node = pending[nodes];
            let Some(left) = remaining.checked_sub(1) else { return true };
            *remaining = left;
            #[cfg(test)]
            work_bound_tests::record_index_visit();
            if !rectangles_overlap(node.bounds, rect) {
                continue;
            }
            match &node.contents {
                WidgetContents::Leaf(items) => {
                    for &item in items {
                        let Some(left) = remaining.checked_sub(1) else { return true };
                        *remaining = left;
                        if rectangles_overlap(item, rect) {
                            return true;
                        }
                    }
                }
                WidgetContents::Branch(left, right) => {
                    let Some(slots) = pending.get_mut(nodes..nodes + 2) else { return true };
                    slots[0] = right;
                    slots[1] = left;
                    nodes += 2;
                }
            }
        }
        false
    }
}

/// Propose fields for a page. `existing` are the page's widget rectangles (no candidate
/// overlaps them). Names are unique against `taken`, with one name per radio group.
///
/// Box detection considers only the first [`MAX_DETECTION_BOXES`] drawn rectangles in input
/// order, and check-box labelling considers at most that many drawn/existing rectangles combined.
/// Limits apply before pairwise comb/overlap/label work, not just to accepted candidates. This
/// heuristic can return a partial set on unusually complex pages, like raster shape detection;
/// the retained candidates are still returned in reading order. Every existing widget remains
/// an overlap exclusion, even when it falls outside the label-detection budget.
pub fn detect(words: &[Word], shapes: &Shapes, existing: &[[f64; 4]], taken: &[String]) -> Vec<Candidate> {
    let boxes = &shapes.boxes[..shapes.boxes.len().min(MAX_DETECTION_BOXES)];
    let (blanks, mut labels): (Vec<_>, Vec<_>) = words.iter().partition(|word| word.text.len() >= 3 && word.text.bytes().all(|c| c == b'_'));
    labels.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
    let mut plan = DetectionPlan { existing: WidgetIndex::new(existing), remaining: 64 * MAX_DETECTION_BOXES, accepted: Vec::new() };
    for word in blanks {
        let [left, bottom, right, top] = word.rect;
        let growth = ((top - bottom).max(10.0) * 1.4).clamp(12.0, 22.0);
        plan.propose(Kind::Text, [left, bottom, right, bottom + growth], |rect| label_for(&labels, rect));
    }

    let ink = |rect| labels.iter().any(|word| rectangles_overlap(word.rect, rect));
    for (rect, count) in combs(boxes) {
        if !ink(rect) {
            plan.propose(Kind::Comb { cells: count }, rect, |rect| label_for(&labels, rect));
        }
    }

    let mut squares = Vec::new();
    for &rect in boxes.iter().chain(existing).take(MAX_DETECTION_BOXES) {
        let [left, bottom, right, top] = rect;
        let (width, height) = (right - left, top - bottom);
        let size = 5.0..=20.0;
        if size.contains(&width)
            && size.contains(&height)
            && (width / height - 1.0).abs() < 0.25
            && !plan.touches_candidate(rect)
            && !squares.iter().any(|&square| rectangles_overlap(square, rect))
        {
            squares.push(rect);
        }
    }
    let squares = sort_reading_order(squares, |rect| *rect);
    let mut claimed = std::collections::HashSet::new();
    for &rect in &squares {
        // Existing widgets reserve their labels even where the candidate itself will be rejected.
        let label = checkbox_label(&labels, rect, &squares, &mut claimed);
        plan.propose(Kind::CheckBox, rect, |_| label);
    }

    for &[left, bottom, right, top] in boxes {
        let frame = [left, bottom, right, top];
        if (12.0..=60.0).contains(&(top - bottom)) && right - left >= 40.0 && !ink(frame) {
            let inner = [left + 1.0, bottom + 1.0, right - 1.0, top - 1.0];
            plan.propose(Kind::Text, inner, |_| label_for(&labels, frame));
        }
    }
    for &[left, baseline, right, _] in &shapes.rules {
        if right - left < 40.0 {
            continue;
        }
        let rect = [left, baseline + 1.0, right, baseline + 17.0];
        if !ink(rect) {
            plan.propose(Kind::Text, rect, |rect| label_for(&labels, rect));
        }
    }

    for candidate in &mut plan.accepted {
        if candidate.kind == Kind::Text {
            controls::recognize_signature(candidate, &labels);
        }
    }
    plan.accepted = sort_reading_order(plan.accepted, |candidate| candidate.rect);
    let mut names = DetectionNames { occupied: taken.iter().cloned().collect(), next: Default::default() };
    for candidate in &mut plan.accepted {
        names.assign(candidate);
    }
    controls::add_radios(&mut plan, &labels, &shapes.circles, &mut names);
    plan.accepted
}

struct DetectionPlan {
    existing: Option<WidgetIndex>,
    remaining: usize,
    accepted: Vec<Candidate>,
}

impl DetectionPlan {
    fn touches_candidate(&self, rect: [f64; 4]) -> bool {
        self.accepted.iter().any(|candidate| rectangles_overlap(candidate.rect, rect))
    }

    fn propose(&mut self, kind: Kind, rect: [f64; 4], label: impl FnOnce([f64; 4]) -> String) {
        if self.existing.as_ref().is_some_and(|index| index.overlaps(rect, &mut self.remaining)) || self.touches_candidate(rect) {
            return;
        }
        self.accepted.push(Candidate { kind, rect, name: label(rect) });
    }
}

struct DetectionNames {
    occupied: std::collections::HashSet<String>,
    next: std::collections::HashMap<(String, usize), usize>,
}

impl DetectionNames {
    fn assign(&mut self, candidate: &mut Candidate) {
        if !candidate.name.is_empty() && self.occupied.insert(candidate.name.clone()) {
            return;
        }
        let bare = std::mem::take(&mut candidate.name);
        let (base, start) = if bare.is_empty() {
            (
                match candidate.kind {
                    Kind::CheckBox => "Check Box",
                    Kind::Radio { .. } => "Group",
                    _ => "Text",
                }
                .to_owned(),
                1,
            )
        } else {
            (bare, 2)
        };
        let separator = if start == 1 { "" } else { " " };
        let suffix = self.next.entry((base.clone(), start)).or_insert(start);
        let mut number = (*suffix).max(start);
        loop {
            let name = format!("{base}{separator}{number}");
            number += 1;
            if self.occupied.insert(name.clone()) {
                candidate.name = name;
                *suffix = number;
                break;
            }
        }
    }
}

#[cfg(test)]
mod work_bound_tests {
    use super::*;
    use std::cell::Cell;

    // Per-thread so the other detection tests can run concurrently. Count work rather than
    // wall time: appending more hostile rectangles must not add pairwise comparisons.
    thread_local! {
        static COMPARISONS: Cell<usize> = const { Cell::new(0) };
        static INDEX_VISITS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_comparison() {
        COMPARISONS.set(COMPARISONS.get() + 1);
    }

    pub(super) fn record_index_visit() {
        INDEX_VISITS.set(INDEX_VISITS.get() + 1);
    }

    #[test]
    fn rectangle_budget_bounds_comparisons_before_filtering() {
        for duplicates in [false, true] {
            for existing_only in [false, true] {
                let boxes = (0..MAX_DETECTION_BOXES)
                    .map(|i| {
                        let x = if duplicates { 0.0 } else { i as f64 * 30.0 };
                        [x, 0.0, x + 10.0, 10.0]
                    })
                    .collect();
                let mut shapes = Shapes { boxes, ..Default::default() };
                let run = |shapes: &Shapes| {
                    if existing_only { detect(&[], &Shapes::default(), &shapes.boxes, &[]) } else { detect(&[], shapes, &[], &[]) }
                };
                COMPARISONS.set(0);
                let expected = run(&shapes);
                let bounded = COMPARISONS.get();
                assert!(bounded > 0 && bounded <= 5 * MAX_DETECTION_BOXES * MAX_DETECTION_BOXES);
                shapes.boxes.extend_from_within(..);
                COMPARISONS.set(0);
                assert_eq!(run(&shapes), expected);
                if existing_only {
                    // Existing widgets are never discarded: doubling them may add tree levels,
                    // but must not restore the full pairwise scan.
                    assert!(COMPARISONS.get() <= bounded + 16 * MAX_DETECTION_BOXES);
                } else {
                    assert_eq!(COMPARISONS.get(), bounded, "discarded inputs add no pairwise work");
                }
            }
        }
    }

    #[test]
    fn many_existing_widgets_do_not_multiply_proposal_work() {
        let mut existing: Vec<_> = (0..100_000)
            .map(|i| {
                let x = i as f64 * 30.0;
                [x, 100.0, x + 10.0, 110.0]
            })
            .collect();
        let shapes = Shapes {
            boxes: (0..MAX_DETECTION_BOXES)
                .map(|i| {
                    let x = i as f64 * 30.0;
                    [x, 0.0, x + 10.0, 10.0]
                })
                .collect(),
            ..Default::default()
        };
        // An exclusion beyond both budgets must still suppress the last drawn candidate.
        let exclusion = [59_970.0, 0.0, 59_980.0, 10.0];
        existing.push(exclusion);
        COMPARISONS.set(0);
        let expected = detect(&[], &shapes, &[exclusion], &[]);
        let baseline_work = COMPARISONS.get();
        COMPARISONS.set(0);
        INDEX_VISITS.set(0);
        let candidates = detect(&[], &shapes, &existing, &[]);
        assert_eq!(candidates.len(), MAX_DETECTION_BOXES - 1);
        assert_eq!(candidates, expected);
        assert!(!candidates.iter().any(|c| c.rect == [59_970.0, 0.0, 59_980.0, 10.0]));
        assert!(COMPARISONS.get() <= baseline_work + 64 * MAX_DETECTION_BOXES, "existing-widget comparisons must not be candidates times widgets");
        assert!(INDEX_VISITS.get() < 100 * MAX_DETECTION_BOXES);
    }

    #[test]
    fn widget_index_matches_linear_overlap_semantics() {
        let mut rects =
            vec![[0.0, 0.0, 10.0, 10.0], [30.0, 20.0, 20.0, 10.0], [f64::NEG_INFINITY, 50.0, f64::INFINITY, 60.0], [f64::NAN, 0.0, 10.0, 10.0]];
        rects.extend((0..500).map(|i| {
            let x = (i % 25) as f64 * 3.0;
            let y = (i / 25) as f64 * 4.0;
            [x, y, x + 2.0, y + 2.0]
        }));
        let index = WidgetIndex::new(&rects).expect("nonempty index");
        for x in -5..40 {
            for y in -5..70 {
                let query = [x as f64, y as f64, x as f64 + 12.0, y as f64 + 12.0];
                let mut remaining = usize::MAX;
                assert_eq!(index.overlaps(query, &mut remaining), rects.iter().any(|r| rectangles_overlap(*r, query)));
            }
        }
    }

    #[test]
    fn adversarial_widget_geometry_exhausts_budget_without_accepting_unchecked_fields() {
        let existing = vec![[1e9, 1e9, -1e9, -1e9]; 100_000];
        let shapes = Shapes {
            boxes: (0..MAX_DETECTION_BOXES)
                .map(|i| {
                    let x = i as f64 * 30.0;
                    [x, 0.0, x + 10.0, 10.0]
                })
                .collect(),
            ..Default::default()
        };
        COMPARISONS.set(0);
        INDEX_VISITS.set(0);
        let candidates = detect(&[], &shapes, &existing, &[]);
        assert!(candidates.is_empty(), "an exhausted search cannot verify any proposal");
        assert!(INDEX_VISITS.get() <= 64 * MAX_DETECTION_BOXES);
        assert!(COMPARISONS.get() < 5 * MAX_DETECTION_BOXES * MAX_DETECTION_BOXES);
    }

    #[test]
    fn repeated_boxes_do_not_change_or_multiply_a_comb() {
        let row = [[10.0, 10.0, 20.0, 22.0], [20.0, 10.0, 30.0, 22.0], [30.0, 10.0, 40.0, 22.0]];
        let mut many = row.to_vec();
        many.extend(std::iter::repeat_n(row[1], 5000));
        assert_eq!(combs(&row), vec![([10.0, 10.0, 40.0, 22.0], 3)]);
        assert_eq!(combs(&many), combs(&row));
    }
}

#[cfg(test)]
mod label_limits {
    use super::*;
    #[test]
    fn label_limit_counts_unicode_scalars_and_stops_consuming_input() {
        let prefix = "é".repeat(38);
        let mut seen = 0;
        let words = [prefix.as_str(), "x", "skip"].into_iter().inspect(|_| seen += 1);
        assert_eq!(label_text(words), format!("{prefix} x"));
        assert_eq!(seen, 2);
        assert_eq!(label_text(["...", "Phone:", "  ", "home"]), "Phone home");
    }
}
