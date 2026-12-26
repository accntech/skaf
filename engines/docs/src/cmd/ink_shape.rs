//! Fit editable primitives to a stylus trace in page coordinates.
//! All tolerances are in points or relative to the measured stroke.
use skaf_docs_model::freeform::MAX_POINTS;
use std::borrow::Cow;

type Pt = [f32; 2];
pub const MAX_CORNERS: usize = 8;

#[derive(PartialEq, Clone, Debug)]
pub enum InkShape {
    Line { a: Pt, b: Pt },
    Arrow { a: Pt, b: Pt, head_at_end: bool, head_at_start: bool },
    Rectangle { x: f32, y: f32, w: f32, h: f32 },
    Ellipse { x: f32, y: f32, w: f32, h: f32 },
    Polygon(Vec<Pt>),
}

impl InkShape {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Rectangle { w, h, .. } => {
                if w == h {
                    "square"
                } else {
                    "rectangle"
                }
            }
            Self::Ellipse { w, h, .. } => {
                if w == h {
                    "circle"
                } else {
                    "ellipse"
                }
            }
            Self::Polygon(vertices) => {
                if vertices.len() == 3 {
                    "triangle"
                } else {
                    "polygon"
                }
            }
            Self::Arrow { .. } => "arrow",
            Self::Line { .. } => "line",
        }
    }
    pub fn bounds(&self) -> [f32; 4] {
        match self {
            Self::Polygon(vertices) => extent(vertices),
            Self::Line { a, b } | Self::Arrow { a, b, .. } => extent(&[*a, *b]),
            &Self::Ellipse { x, y, w, h } | &Self::Rectangle { x, y, w, h } => [x, y, w, h],
        }
    }
    fn arrow(a: Pt, b: Pt) -> Self {
        Self::Arrow { a, b, head_at_start: false, head_at_end: true }
    }
}

fn extent(path: &[Pt]) -> [f32; 4] {
    let Some(&[mut left, mut top]) = path.first() else { return [0.; 4] };
    let (mut right, mut bottom) = (left, top);
    for &[x, y] in &path[1..] {
        left = left.min(x);
        right = right.max(x);
        top = top.min(y);
        bottom = bottom.max(y);
    }
    [left, top, right - left, bottom - top]
}
fn regular([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    if (h - w).abs() > w.max(h) * 0.12 {
        return [x, y, w, h];
    }
    let side = (w + h) * 0.5;
    [x + (w - side) * 0.5, y + (h - side) * 0.5, side, side]
}

fn delta([x, y]: Pt, [u, v]: Pt) -> Pt {
    [x - u, y - v]
}
fn norm([x, y]: Pt) -> f32 {
    x.hypot(y)
}
fn gap(p: Pt, q: Pt) -> f32 {
    norm(delta(p, q))
}
fn dot([x, y]: Pt, [u, v]: Pt) -> f32 {
    x * u + y * v
}
fn angle(u: Pt, v: Pt) -> f32 {
    let scale = norm(u) * norm(v);
    if scale == 0. {
        return 0.;
    }
    (dot(u, v) / scale).clamp(-1., 1.).acos().to_degrees()
}

/// Precompute the projection denominator once per edge.
fn residual(a: Pt, b: Pt) -> impl Fn(Pt) -> f32 {
    let dir = delta(b, a);
    let square = dot(dir, dir);
    move |q| {
        if square == 0. {
            return gap(a, q);
        }
        let k = (dot(delta(q, a), dir) / square).clamp(0., 1.);
        gap(q, [a[0] + dir[0] * k, a[1] + dir[1] * k])
    }
}

fn follows(path: &[Pt], a: Pt, b: Pt, fraction: f32) -> bool {
    let limit = (gap(a, b) * fraction).max(1.5);
    let deviation = residual(a, b);
    path.iter().all(|&p| deviation(p) <= limit)
}

fn fits_edges(vertices: &[Pt], path: &[Pt], limit: f32) -> bool {
    let edges = vertices.iter().zip(vertices.iter().cycle().skip(1));
    path.iter().all(|&q| edges.clone().any(|(&a, &b)| residual(a, b)(q) <= limit))
}

fn samples(input: &[Pt]) -> Cow<'_, [Pt]> {
    let data = &input[..input.len().min(MAX_POINTS)];
    let valid = |p: Pt| p[0].abs() < 1e6 && p[1].abs() < 1e6;
    let mut result = None;
    let mut last = None;
    for (i, &q) in data.iter().enumerate() {
        if Some(q) == last || !valid(q) {
            result.get_or_insert_with(|| {
                let mut clean = Vec::with_capacity(data.len());
                clean.extend_from_slice(&data[..i]);
                clean
            });
        } else {
            if let Some(ref mut out) = result {
                out.push(q);
            }
            last = Some(q);
        }
    }
    result.map_or(Cow::Borrowed(data), Cow::Owned)
}

#[cfg(test)]
thread_local! {
    pub static RECOGNISED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn recognise(input: &[Pt]) -> Option<InkShape> {
    classify(&samples(input))
}

fn classify(points: &[Pt]) -> Option<InkShape> {
    #[cfg(test)]
    RECOGNISED.with(|n| n.set(n.get().saturating_add(1)));
    let (&a, &b) = (points.first()?, points.last()?);
    let bounds @ [x, y, w, h] = extent(points);
    let span = w.max(h);
    if span < 6. {
        return None;
    }
    let travel: f32 = points.windows(2).map(|pair| gap(pair[0], pair[1])).sum();
    let chord = gap(a, b);
    if chord >= 6. && chord > 0.85 * travel && follows(points, a, b, 0.06) {
        return Some(InkShape::Line { a, b });
    }
    // Open heads take priority over a closed triangle in either direction.
    let forward = shaft(points, false);
    if let Some((true, result)) = forward {
        return Some(result);
    }
    let reverse = shaft(points, true);
    if let Some((true, result)) = reverse {
        return Some(result);
    }
    if let Some((_, arrow)) = forward.or(reverse) {
        return Some(arrow);
    }
    if chord > span * 0.2 || travel < 2. * span {
        return None;
    }

    let error = if w.min(h) > span * 0.2 {
        let [rx, ry] = [w * 0.5, h * 0.5];
        let center = [x + rx, y + ry];
        let total: f32 = points
            .iter()
            .map(|&p| {
                let [dx, dy] = delta(p, center);
                ((dx / rx).hypot(dy / ry) - 1.).powi(2)
            })
            .sum();
        (total / points.len() as f32).sqrt()
    } else {
        f32::INFINITY
    };
    let oval = || {
        let [x, y, w, h] = regular(bounds);
        InkShape::Ellipse { x, y, w, h }
    };
    if error < 0.06 {
        return Some(oval());
    }
    let diameter = w.hypot(h);
    if let Some(vertices) = simplify(points, diameter)
        && (3..=MAX_CORNERS).contains(&vertices.len())
        && fits_edges(&vertices, points, 0.08 * diameter)
    {
        if vertices.len() == 4 && axial(&vertices) {
            let [x, y, w, h] = regular(extent(&vertices));
            return Some(InkShape::Rectangle { x, y, w, h });
        }
        return Some(InkShape::Polygon(vertices));
    }
    (error < 0.1).then(oval)
}

fn axial(ring: &[Pt]) -> bool {
    let mut horizontal = None;
    for (index, (&from, &to)) in ring.iter().zip(ring.iter().cycle().skip(1)).enumerate() {
        let [u, v] = delta(to, from);
        let slope = v.abs().atan2(u.abs()).to_degrees();
        if slope > 15. && slope < 75. {
            return false;
        }
        let across = slope <= 15.;
        if (*horizontal.get_or_insert(across) == across) != index.is_multiple_of(2) {
            return false;
        }
    }
    true
}

// Split a virtual closed polyline in traversal order. Endpoints are emitted
// once. Unusually jagged strokes that exhaust the work allowance stay ink.
fn simplify(points: &[Pt], scale: f32) -> Option<Vec<Pt>> {
    let n = points.len();
    let mut tasks = vec![(0, n)];
    let mut vertices = Vec::with_capacity(MAX_CORNERS);
    let mut budget = n * 96;
    while let Some((lo, hi)) = tasks.pop() {
        let deviation = residual(points[lo], points[hi % n]);
        budget = budget.checked_sub(hi - lo - 1)?;
        let mut limit = 0.05 * scale;
        let mut split = None;
        for (offset, &p) in points[lo + 1..hi].iter().enumerate() {
            let distance = deviation(p);
            if distance > limit {
                limit = distance;
                split = Some(lo + 1 + offset);
            }
        }
        if let Some(mid) = split {
            tasks.push((mid, hi));
            tasks.push((lo, mid));
        } else {
            vertices.push(points[lo]);
        }
    }
    // Discard shallow bends before resolving pairs of close vertices.
    while vertices.len() > 3 {
        let k = vertices.len();
        budget = budget.checked_sub(k)?;
        let turn = |i: usize| {
            let p = vertices[i];
            angle(delta(p, vertices[(i + k - 1) % k]), delta(vertices[(i + 1) % k], p))
        };
        let mut closest = None;
        let mut remove = None;
        let mut least = 30.;
        for i in 0..k {
            let t = turn(i);
            if t < least {
                least = t;
                remove = Some(i);
            }
            let next = (i + 1) % k;
            if closest.is_none() && gap(vertices[i], vertices[next]) < 0.1 * scale {
                closest = Some(if t < turn(next) { i } else { next });
            }
        }
        let Some(idx) = remove.or(closest) else { break };
        vertices.remove(idx);
    }
    Some(vertices)
}

// The vectors at the apex must straddle the axis and point towards the tail.
fn compatible(from: Pt, to: Pt, [tip, p, q]: [Pt; 3]) -> bool {
    let axis = delta(from, to);
    let length = norm(axis);
    let [u, v] = [delta(p, tip), delta(q, tip)];
    let [a, b] = [norm(u), norm(v)];
    let side = |[x, y]: Pt| axis[0] * y - axis[1] * x;
    if length <= 0. || side(u) * side(v) >= 0. || a.min(b) < length * 0.05 || a.max(b) > length * 0.5 || a.max(b) > a.min(b) * 2.5 {
        return false;
    }
    let [i, j] = [angle(u, axis), angle(v, axis)];
    i.min(j) >= 15. && i.max(j) <= 75. && (i - j).abs() <= 35.
}

/// Inspect the stroke from either endpoint without allocating a reversed copy.
/// Keep the first local maximum near the far end, allowing half a point of jitter.
fn shaft(points: &[Pt], reverse: bool) -> Option<(bool, InkShape)> {
    let n = points.len();
    let at = |i| points[if reverse { n - 1 - i } else { i }];
    let start = at(0);
    let radius = |i| gap(at(i), start);
    let range = (0..n).map(radius).fold(0., f32::max);
    let mut peak = (0..n).find(|&i| radius(i) >= range - (range * 0.03).max(2.))?;
    let mut best = radius(peak);
    for i in peak + 1..n {
        let d = radius(i);
        if d < best - 0.5 {
            break;
        }
        if d >= best {
            peak = i;
            best = d;
        }
    }
    let end = at(peak);
    let body = if reverse { &points[n - 1 - peak..] } else { &points[..=peak] };
    if best < 6. || n - peak < 3 || !follows(body, start, end, 0.06) {
        return None;
    }
    let head = if reverse { &points[..n - peak] } else { &points[peak..] };
    let distance = |i| gap(at(i), end);
    let mut far = peak;
    let mut reach = 0.;
    for i in peak..n {
        let d = distance(i);
        if d > reach {
            far = i;
            reach = d;
        }
    }
    if reach < best * 0.05 {
        return None;
    }
    let mut lobes = [peak; 2];
    let mut count = 0;
    let mut valley = f32::INFINITY;
    let mut inside = true;
    for i in peak + 1..n {
        let d = distance(i);
        if d <= reach * 0.25 {
            inside = true;
            if count == 1 {
                valley = valley.min(d);
            }
        } else {
            if inside {
                count += 1;
                inside = false;
            }
            if count > 2 {
                break;
            }
            let slot = &mut lobes[count - 1];
            if d > distance(*slot) {
                *slot = i;
            }
        }
    }
    let [l, r] = lobes;
    if count == 2 && valley <= distance(l).min(distance(r)) * 0.35 && compatible(start, end, [end, at(l), at(r)]) {
        return Some((true, InkShape::arrow(start, end)));
    }

    if distance(n - 1) > reach * 0.35 {
        return None;
    }
    let away = residual(end, at(far));
    let mut other = peak;
    let mut high = 0.;
    for i in peak..n {
        let d = away(at(i));
        if d > high {
            other = i;
            high = d;
        }
    }
    let corners = [end, at(far), at(other)];
    (distance(n - 1) <= distance(other) * 0.35 && compatible(start, end, corners) && fits_edges(&corners, head, (reach * 0.15).max(1.5)))
        .then(|| (false, InkShape::arrow(start, end)))
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct ArrowParts {
    pub line: Option<(Pt, Pt)>,
    pub heads: Vec<[Pt; 3]>,
}

pub fn arrow_parts(stroke: &[Pt]) -> ArrowParts {
    let path = samples(stroke);
    let shape = classify(&path);
    let mut parts = ArrowParts::default();
    match shape {
        Some(InkShape::Line { a, b }) => parts.line = Some((a, b)),
        Some(InkShape::Polygon(v)) if v.len() == 3 => {
            parts.heads = (0..3).map(|i| [v[i], v[(i + 1) % 3], v[(i + 2) % 3]]).collect();
            return parts;
        }
        _ => {}
    }
    if path.len() < 3 {
        return parts;
    }
    let first = path[0];
    let last = path[path.len() - 1];
    let score = residual(first, last);
    let mut high = 0.;
    let mut corner = 0;
    for (i, &q) in path.iter().enumerate() {
        let d = score(q);
        if d > high {
            corner = i;
            high = d;
        }
    }
    let tip = path[corner];
    if gap(first, tip).min(gap(tip, last)) >= 1. && follows(&path[..=corner], first, tip, 0.12) && follows(&path[corner..], tip, last, 0.12) {
        parts.heads.push([tip, first, last]);
    }
    parts
}

pub fn pair_parts(line: &ArrowParts, head: &ArrowParts) -> Option<InkShape> {
    let (a, b) = line.line?;
    let reach = (gap(a, b) * 0.12).max(3.);
    head.heads
        .iter()
        .flat_map(|&triangle| {
            [(a, b), (b, a)].into_iter().filter_map(move |(from, to)| {
                let d = gap(triangle[0], to);
                (d <= reach && compatible(from, to, triangle)).then_some((d, from, to))
            })
        })
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, from, to)| InkShape::arrow(from, to))
}

pub fn pair_arrow(line: &[Pt], head: &[Pt]) -> Option<InkShape> {
    let shaft = arrow_parts(line);
    // The head cannot yield an arrow without a recognized shaft.
    shaft.line?;
    let barb = arrow_parts(head);
    pair_parts(&shaft, &barb)
}

#[cfg(test)]
mod tests;
