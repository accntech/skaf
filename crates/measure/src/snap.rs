//! Bounded extraction of painted paths and point snapping.

use crate::{Point, Result, check_points, distance, invalid};
use craft_pdf::cos::content::{Matrix, Op, ops};
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream};
use serde::Serialize;
use std::collections::HashSet;

const MAX_STREAMS: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_STACK: usize = 256;
const INTERSECTION_LIMIT: usize = 256;
const INDEX_BUDGET: u64 = 20_000_000;

/// How much of a page extraction reads and keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Straight segments (curves are split into several).
    pub segments: usize,
    /// Endpoints and midpoints together, across the whole page.
    pub targets: usize,
    /// Decoded content bytes, across every stream read.
    pub bytes: usize,
}
impl Limits {
    /// Enough for heavy CAD sheets (several million segments), and
    /// the renderer's own content limit. At about 40 bytes a segment, the cap holds ~320 MB, plus
    /// up to [`MAX_INDEX_ENTRIES`] in the index.
    pub const DEFAULT: Self = Self { segments: 8_000_000, targets: 24_000_000, bytes: 512 << 20 };
    /// What a window can read without missing frames that matter.
    pub const WITHIN_A_FRAME: Self = Self { segments: 20_000, targets: 40_000, bytes: 16 << 20 };
    /// Within what the index can number.
    fn indexable(self) -> Self {
        let most = u32::MAX as usize / 2;
        Self { segments: self.segments.min(most), targets: self.targets.min(most), ..self }
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
/// The page's drawn geometry in user space, compactly (`f32`: about 0.0003 units of precision at
/// A0 sizes), with a spatial index that limits searches to the pointer's neighborhood.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    /// Segments as `[ax, ay, bx, by]`.
    segs: Vec<[f32; 4]>,
    /// Snap targets: a straight edge's or curve's two ends, then its midpoint.
    tgts: Vec<[f32; 6]>,
    /// A limit stopped extraction early (segments, targets, bytes, streams, nesting).
    pub truncated: bool,
    /// Content streams that couldn't be decoded and were skipped.
    pub unreadable: usize,
    limits: Limits,
    index: PagesIndex,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SnapKind {
    Endpoint,
    Midpoint,
    Intersection,
    Path,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Snap {
    pub point: Point,
    pub kind: SnapKind,
    pub distance: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapOptions {
    pub endpoints: bool,
    pub midpoints: bool,
    pub intersections: bool,
    pub paths: bool,
}
impl Default for SnapOptions {
    fn default() -> Self {
        Self { endpoints: true, midpoints: true, intersections: true, paths: true }
    }
}

fn delta(a: Point, b: Point) -> Point {
    [b[0] - a[0], b[1] - a[1]]
}
fn area(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn center(a: Point, b: Point) -> Point {
    [a[0].midpoint(b[0]), a[1].midpoint(b[1])]
}
fn at(a: Point, v: Point, f: f64) -> Point {
    [v[0].mul_add(f, a[0]), v[1].mul_add(f, a[1])]
}

pub fn intersection(a: Point, b: Point, c: Point, d: Point) -> Option<Point> {
    let u = delta(a, b);
    let v = delta(c, d);
    let determinant = area(u, v);
    if determinant.abs() < 1e-12 || !determinant.is_finite() {
        return None;
    }
    let w = delta(a, c);
    let ap = area(w, v) / determinant;
    let cp = area(w, u) / determinant;
    ((0.0..=1.0).contains(&ap) && (0.0..=1.0).contains(&cp)).then(|| at(a, u, ap))
}

fn project(point: Point, [a, b]: [Point; 2]) -> Point {
    let [x, y] = delta(a, b);
    let denom = x * x + y * y;
    if denom < 1e-18 {
        return a;
    }
    let [u, v] = delta(a, point);
    at(a, [x, y], ((u * x + v * y) / denom).clamp(0.0, 1.0))
}

fn widen([a, b]: [f32; 2]) -> Point {
    [f64::from(a), f64::from(b)]
}
fn endpoints(s: [f32; 4]) -> [Point; 2] {
    [widen([s[0], s[1]]), widen([s[2], s[3]])]
}
fn target_points([x, y, u, v, m, n]: [f32; 6]) -> [Point; 3] {
    [widen([x, y]), widen([u, v]), widen([m, n])]
}

impl Geometry {
    fn with_limits(limits: Limits) -> Self {
        Self { limits, ..Self::default() }
    }
    pub fn segment_count(&self) -> usize {
        self.segs.len()
    }
    pub fn segments(&self) -> impl ExactSizeIterator<Item = [Point; 2]> + '_ {
        self.segs.iter().copied().map(endpoints)
    }
    pub fn endpoints(&self) -> impl Iterator<Item = Point> + '_ {
        self.tgts.iter().flat_map(|&t| {
            let [a, b, _] = target_points(t);
            [a, b]
        })
    }
    pub fn midpoints(&self) -> impl Iterator<Item = Point> + '_ {
        self.tgts.iter().map(|&t| target_points(t)[2])
    }
    pub fn intersection_limited(&self, point: Point, radius: f64) -> bool {
        if radius.is_nan() || radius < 0.0 || point.iter().any(|x| !x.is_finite()) {
            return false;
        }
        self.index
            .segments
            .query(point, radius, self.segs.len())
            .filter(|&id| distance(point, project(point, endpoints(self.segs[id as usize]))) <= radius)
            .take(INTERSECTION_LIMIT + 1)
            .count()
            > INTERSECTION_LIMIT
    }

    pub fn snap(&self, at: Point, tolerance: f64, options: SnapOptions) -> Result<Option<Snap>> {
        check_points(&[at])?;
        if !(0.0..=10000.0).contains(&tolerance) {
            return Err(invalid("snap tolerance must be between 0 and 10000 user units"));
        }
        let mut discrete = None;
        let mut path = None;
        let update = |slot: &mut Option<Snap>, point, kind| {
            let d = distance(at, point);
            if d <= tolerance && slot.is_none_or(|previous| d + 1e-9 < previous.distance) {
                *slot = Some(Snap { point, kind, distance: d });
            }
        };
        if options.endpoints || options.midpoints {
            let near = self.index.targets.query(at, tolerance, self.tgts.len());
            for kind in [SnapKind::Endpoint, SnapKind::Midpoint] {
                for id in near.clone() {
                    let [a, b, c] = target_points(self.tgts[id as usize]);
                    match kind {
                        SnapKind::Endpoint if options.endpoints => {
                            update(&mut discrete, a, kind);
                            update(&mut discrete, b, kind);
                        }
                        SnapKind::Midpoint if options.midpoints => update(&mut discrete, c, kind),
                        _ => {}
                    }
                }
            }
        }
        if options.paths || options.intersections {
            let mut local = Vec::new();
            for id in self.index.segments.query(at, tolerance, self.segs.len()) {
                let segment = endpoints(self.segs[id as usize]);
                let p = project(at, segment);
                if options.paths {
                    update(&mut path, p, SnapKind::Path);
                }
                if options.intersections && local.len() < INTERSECTION_LIMIT && distance(at, p) <= tolerance {
                    local.push(segment);
                }
            }
            for (i, &[a, b]) in local.iter().enumerate() {
                for &[c, d] in &local[i + 1..] {
                    if let Some(p) = intersection(a, b, c, d) {
                        update(&mut discrete, p, SnapKind::Intersection);
                    }
                }
            }
        }
        Ok(discrete.or(path))
    }

    fn targets(&self) -> usize {
        self.tgts.len().saturating_mul(3)
    }

    fn segment(&mut self, a: Point, b: Point) -> bool {
        if self.segs.len() == self.limits.segments {
            self.truncated = true;
            return false;
        }
        if check_points(&[a, b]).is_err() || distance(a, b) <= 1e-9 {
            return false;
        }
        self.segs.push([a[0], a[1], b[0], b[1]].map(|x| x as f32));
        true
    }

    fn target(&mut self, [a, b]: [Point; 2], [x, y]: Point) {
        if self.targets().saturating_add(3) <= self.limits.targets {
            self.tgts.push([a[0], a[1], b[0], b[1], x, y].map(|v| v as f32));
        } else {
            self.truncated = true;
        }
    }

    fn line(&mut self, a: Point, b: Point) {
        if self.segment(a, b) {
            self.target([a, b], center(a, b));
        }
    }

    fn cubic(&mut self, curve: [Point; 4]) {
        let before = self.segs.len();
        let [a, _, _, d] = curve;
        self.flatten(curve, 0);
        if self.segs.len() > before {
            let [left, _] = split(curve);
            self.target([a, d], left[3]);
        }
    }

    fn flatten(&mut self, [a, b, c, d]: [Point; 4], level: usize) {
        if self.segs.len() >= self.limits.segments {
            self.truncated = true;
            return;
        }
        let chord = [a, d];
        if level == 12 || (distance(b, project(b, chord)) <= 0.2 && distance(c, project(c, chord)) <= 0.2) {
            self.segment(a, d);
        } else {
            let [left, right] = split([a, b, c, d]);
            self.flatten(left, level + 1);
            self.flatten(right, level + 1);
        }
    }
}

fn split([a, b, c, d]: [Point; 4]) -> [[Point; 4]; 2] {
    let [p, q, r] = [center(a, b), center(b, c), center(c, d)];
    let [s, t] = [center(p, q), center(q, r)];
    let m = center(s, t);
    [[a, p, s, m], [m, t, r, d]]
}

pub fn ortho(last: Point, mut point: Point) -> Point {
    let [dx, dy] = delta(last, point);
    let axis = usize::from(dx.abs() >= dy.abs());
    point[axis] = last[axis];
    point
}

#[derive(Clone, Copy)]
struct Subpath {
    start: Point,
    last: Point,
}

struct Path {
    sketch: Geometry,
    head: Option<Subpath>,
    pending_closures: Vec<[Point; 2]>,
}

impl Path {
    fn new(limits: Limits) -> Self {
        Self { sketch: Geometry::with_limits(limits), head: None, pending_closures: Vec::new() }
    }

    fn move_to(&mut self, point: Point) {
        if let Some(Subpath { start, last }) = self.head
            && distance(start, last) > 1e-9
        {
            if self.pending_closures.len() < Limits::DEFAULT.segments {
                self.pending_closures.push([last, start]);
            } else {
                self.sketch.truncated = true;
            }
        }
        self.head = Some(Subpath { start: point, last: point });
    }

    fn line_to(&mut self, point: Point) {
        if let Some(head) = &mut self.head {
            self.sketch.line(head.last, point);
            head.last = point;
        }
    }

    fn close(&mut self) {
        if let Some(head) = self.head {
            self.line_to(head.start);
        }
    }

    fn reset(&mut self) {
        self.sketch.segs.clear();
        self.sketch.tgts.clear();
        self.sketch.truncated = false;
        self.pending_closures.clear();
        self.head = None;
    }

    fn paint(&mut self, fill: bool, close: bool, result: &mut Geometry) {
        if fill {
            if let Some(head) = self.head {
                self.move_to(head.start);
            }
            for [a, b] in self.pending_closures.drain(..) {
                if !room(result, &self.sketch) {
                    self.sketch.truncated = true;
                    break;
                }
                self.sketch.line(a, b);
            }
        } else if close {
            self.close();
        }
        let spare = result.limits.segments.saturating_sub(result.segs.len());
        let targets = result.limits.targets.saturating_sub(result.targets()) / 3;
        result.truncated |= self.sketch.truncated || spare < self.sketch.segs.len() || targets < self.sketch.tgts.len();
        result.segs.extend(self.sketch.segs.iter().take(spare).copied());
        result.tgts.extend(self.sketch.tgts.iter().take(targets).copied());
        self.reset();
    }

    fn operators(&mut self, operator: &Op, m: Matrix) {
        let point = |x, y| {
            let (x, y) = m.apply(x, y);
            [x, y]
        };
        match operator.op.as_slice() {
            b"m" => {
                if let Some([x, y]) = operator.nums() {
                    self.move_to(point(x, y));
                }
            }
            b"l" => {
                if let Some([x, y]) = operator.nums() {
                    self.line_to(point(x, y));
                }
            }
            b"re" => {
                if let Some([x, y, w, h]) = operator.nums() {
                    self.move_to(point(x, y));
                    for p in [point(x + w, y), point(x + w, y + h), point(x, y + h)] {
                        self.line_to(p);
                    }
                    self.close();
                }
            }
            b"h" => self.close(),
            name @ (b"c" | b"v" | b"y") => {
                let Some(head) = self.head.as_mut() else { return };
                let curve = match name {
                    b"c" => operator.nums().map(|[x1, y1, x2, y2, x3, y3]| [head.last, point(x1, y1), point(x2, y2), point(x3, y3)]),
                    b"v" => operator.nums().map(|[x2, y2, x3, y3]| [head.last, head.last, point(x2, y2), point(x3, y3)]),
                    _ => operator.nums().map(|[x1, y1, x3, y3]| {
                        let end = point(x3, y3);
                        [head.last, point(x1, y1), end, end]
                    }),
                };
                if let Some(curve) = curve
                    && check_points(&curve).is_ok()
                {
                    self.sketch.cubic(curve);
                    head.last = curve[3];
                }
            }
            _ => {}
        }
    }
}

fn room(result: &Geometry, sketch: &Geometry) -> bool {
    result.segs.len().saturating_add(sketch.segs.len()) < result.limits.segments
        && result.targets().saturating_add(sketch.targets()) < result.limits.targets
}

struct Extract<'a> {
    doc: &'a Document,
    result: Geometry,
    resources_in_use: HashSet<ObjRef>,
    decode: DecodeBudget,
    streams: usize,
}

impl Extract<'_> {
    fn read_stream(&mut self, stream: &Stream) -> Option<Vec<u8>> {
        let allowance = self.decode.remaining();
        if self.streams == MAX_STREAMS || allowance == 0 {
            self.result.truncated = true;
            return None;
        }
        self.streams += 1;
        match self.decode.decode_within(stream, allowance) {
            Ok(bytes) => Some(bytes),
            Err(_) => {
                self.result.unreadable = self.result.unreadable.saturating_add(1);
                None
            }
        }
    }

    fn contents(&mut self, object: &Object, resources: &Dict) {
        let resolved = self.doc.resolve(object);
        let mut data = Vec::new();
        let stop = match resolved.as_ref() {
            Object::Stream(s) => {
                if let Some(bytes) = self.read_stream(s) {
                    self.scan(&bytes, resources, Matrix::IDENTITY, 0);
                }
                return;
            }
            Object::Array(streams) => {
                for stream in streams {
                    if let Object::Stream(s) = self.doc.resolve(stream).as_ref()
                        && let Some(bytes) = self.read_stream(s)
                    {
                        data.extend_from_slice(&bytes);
                        data.push(b' ');
                    }
                    if self.result.truncated {
                        break;
                    }
                }
                std::mem::take(&mut self.result.truncated)
            }
            _ => return,
        };
        self.scan(&data, resources, Matrix::IDENTITY, 0);
        self.result.truncated |= stop;
    }

    fn scan(&mut self, data: &[u8], resources: &Dict, initial: Matrix, depth: usize) {
        let mut current = initial;
        let mut stack = Vec::new();
        let mut path = Path::new(self.result.limits);
        let mut xobjects = None;
        for operator in ops(data) {
            if !room(&self.result, &path.sketch) || path.sketch.truncated || self.result.truncated {
                self.result.truncated = true;
                break;
            }
            match operator.op.as_slice() {
                b"q" if stack.len() < MAX_STACK => stack.push(current),
                b"q" => {
                    self.result.truncated = true;
                    break;
                }
                b"Q" => current = stack.pop().unwrap_or(initial),
                b"cm" => {
                    if let Some(local) = Matrix::from_operands(&operator.operands) {
                        current = local.then(&current);
                    }
                }
                b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                    let close = operator.op.as_slice() == b"s";
                    let fill = !matches!(operator.op.as_slice(), b"S" | b"s");
                    path.paint(fill, close, &mut self.result);
                }
                b"n" => path.reset(),
                b"Do" => {
                    let Some(name) = operator.name(0) else { continue };
                    let table = xobjects.get_or_insert_with(|| {
                        #[cfg(test)]
                        XOBJECT_DICT_READS.with(|c| c.set(c.get() + 1));
                        resources.get(b"XObject").map(|o| self.doc.resolve(o))
                    });
                    if let Some(form) = table.as_deref().and_then(Object::as_dict).and_then(|d| d.get(name)) {
                        self.form(form, resources, current, depth + 1);
                    }
                }
                _ => path.operators(&operator, current),
            }
        }
    }

    fn form(&mut self, object: &Object, fallback: &Dict, parent: Matrix, depth: usize) {
        if depth >= MAX_DEPTH {
            self.result.truncated = true;
            return;
        }
        let id = object.as_ref();
        if id.is_some_and(|r| self.resources_in_use.contains(&r)) {
            return;
        }
        let object = self.doc.resolve(object);
        let Object::Stream(stream) = object.as_ref() else { return };
        if stream.dict.name(b"Subtype") != Some(b"Form") {
            return;
        }
        let Some(data) = self.read_stream(stream) else {
            return;
        };
        let local = stream
            .dict
            .get(b"Matrix")
            .map(|m| self.doc.resolve(m))
            .and_then(|m| m.as_array().and_then(|op| Matrix::from_operands(op)))
            .unwrap_or_default();
        let resources = stream.dict.get(b"Resources").map(|r| self.doc.resolve(r));
        let resources = resources.as_deref().and_then(Object::as_dict).unwrap_or(fallback);
        if let Some(id) = id {
            self.resources_in_use.insert(id);
        }
        self.scan(&data, resources, local.then(&parent), depth);
        if let Some(id) = id {
            self.resources_in_use.remove(&id);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static XOBJECT_DICT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn geometry(doc: &Document, page_index: usize) -> Result<Geometry> {
    geometry_with_limits(doc, page_index, Limits::DEFAULT)
}

pub fn geometry_with_limits(doc: &Document, page_index: usize, limits: Limits) -> Result<Geometry> {
    let page = crate::page(doc, page_index)?;
    let limits = limits.indexable();
    let mut walk = Extract {
        doc,
        result: Geometry::with_limits(limits),
        resources_in_use: HashSet::new(),
        decode: DecodeBudget::new(limits.bytes, usize::MAX),
        streams: 0,
    };
    if let Some(contents) = page.dict.get(b"Contents") {
        let resources = page.dict.get(b"Resources").map(|r| doc.resolve(r));
        let empty = Dict::new();
        walk.contents(contents, resources.as_deref().and_then(Object::as_dict).unwrap_or(&empty));
    }
    let mut result = walk.result;
    result.index = PagesIndex::build(&result, INDEX_BUDGET);
    Ok(result)
}

const LEAF_ITEMS: usize = 16;

#[derive(Clone, Debug, Default)]
struct PagesIndex {
    segments: BoundsTree,
    targets: BoundsTree,
}

impl PagesIndex {
    fn build(geometry: &Geometry, budget: u64) -> Self {
        let segments = BoundsTree::build(geometry.segs.len(), budget, |i| {
            let [a, b, c, d] = geometry.segs[i];
            [a.min(c), b.min(d), a.max(c), b.max(d)]
        });
        let targets = BoundsTree::build(geometry.tgts.len(), budget.saturating_sub(segments.storage() as u64), |i| {
            let [a, b, c, d, x, y] = geometry.tgts[i];
            [a.min(c).min(x), b.min(d).min(y), a.max(c).max(x), b.max(d).max(y)]
        });
        Self { segments, targets }
    }
}

#[derive(Clone, Debug, Default)]
struct BoundsTree {
    ids: Vec<u32>,
    nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    rect: [f32; 4],
    contents: Children,
}

#[derive(Clone, Copy, Debug)]
enum Children {
    Range(u32, u32),
    Branch(u32, u32),
}

impl BoundsTree {
    fn storage(&self) -> usize {
        self.ids.len().saturating_add(self.nodes.len())
    }

    fn build(n: usize, budget: u64, rect: impl Fn(usize) -> [f32; 4]) -> Self {
        if n == 0 || (n + n.div_ceil(LEAF_ITEMS) * 4) as u64 > budget {
            return Self::default();
        }
        let mut tree = Self { ids: (0..n as u32).collect(), nodes: Vec::new() };
        Self::split_node(&mut tree.nodes, &mut tree.ids, 0, &rect);
        tree
    }

    fn split_node(nodes: &mut Vec<Node>, ids: &mut [u32], offset: usize, rect: &impl Fn(usize) -> [f32; 4]) -> u32 {
        let mut box_ = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        for &id in ids.iter() {
            let r = rect(id as usize);
            box_ = [box_[0].min(r[0]), box_[1].min(r[1]), box_[2].max(r[2]), box_[3].max(r[3])];
        }
        let index = nodes.len();
        nodes.push(Node { rect: box_, contents: Children::Range(offset as u32, (offset + ids.len()) as u32) });
        if ids.len() > LEAF_ITEMS {
            let axis = usize::from(box_[3] - box_[1] > box_[2] - box_[0]);
            let midpoint = |id: u32| {
                let r = rect(id as usize);
                r[axis] + r[axis + 2]
            };
            let middle = ids.len() / 2;
            ids.select_nth_unstable_by(middle, |a, b| midpoint(*a).total_cmp(&midpoint(*b)));
            let (start, end) = ids.split_at_mut(middle);
            let left = Self::split_node(nodes, start, offset, rect);
            let right = Self::split_node(nodes, end, offset + middle, rect);
            nodes[index].contents = Children::Branch(left, right);
        }
        index as u32
    }

    fn query(&self, [x, y]: Point, limit: f64, n: usize) -> Candidates {
        if self.nodes.is_empty() {
            return Candidates::All(0..n as u32);
        }
        let query = [x - limit, y - limit, x + limit, y + limit];
        let mut stack = Vec::with_capacity(32);
        let mut ids = Vec::new();
        stack.push(0);
        while let Some(index) = stack.pop() {
            let node = self.nodes[index as usize];
            let r = node.rect.map(f64::from);
            if r[0] > query[2] || r[1] > query[3] || r[2] < query[0] || r[3] < query[1] {
                continue;
            }
            match node.contents {
                Children::Range(begin, end) => ids.extend_from_slice(&self.ids[begin as usize..end as usize]),
                Children::Branch(left, right) => {
                    stack.push(left);
                    stack.push(right);
                }
            }
        }
        ids.sort_unstable();
        Candidates::Indexed(ids.into_iter())
    }
}

#[derive(Clone)]
enum Candidates {
    All(std::ops::Range<u32>),
    Indexed(std::vec::IntoIter<u32>),
}

impl Iterator for Candidates {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        match self {
            Self::All(q) => q.next(),
            Self::Indexed(q) => q.next(),
        }
    }
}

#[cfg(test)]
mod spatial_tests {
    use super::*;

    fn geometry(segs: Vec<[f32; 4]>, tgts: Vec<[f32; 6]>, max_entries: u64) -> Geometry {
        let mut g = Geometry { segs, tgts, ..Geometry::default() };
        g.index = PagesIndex::build(&g, max_entries);
        g
    }

    /// Past the allowance the index holds fewer entries and finds the same.
    #[test]
    fn a_bounded_index_finds_what_a_full_one_does() {
        let mut segs = Vec::new();
        for i in 0..4000u16 {
            let (x, y) = (f32::from(i % 64) * 15.0, f32::from(i / 64) * 15.0);
            segs.push([x, y, x + 37.0, y + 41.0]);
        }
        let tgts = Vec::new();
        let full = geometry(segs.clone(), tgts.clone(), u64::MAX);
        let budget = segs.len() as u64;
        let bounded = geometry(segs, tgts, budget);
        assert!(full.index.segments.storage() as u64 > budget, "the sheet needs more than the allowance");
        assert!(bounded.index.segments.storage() as u64 <= budget, "{} entries", bounded.index.segments.storage());
        let options = SnapOptions { endpoints: false, midpoints: false, intersections: true, paths: true };
        for i in 0..400u16 {
            let at = [f64::from(i) * 2.37, f64::from(i) * 1.13];
            assert_eq!(bounded.snap(at, 6.0, options).unwrap(), full.snap(at, 6.0, options).unwrap(), "at {at:?}");
        }
    }

    #[test]
    fn limits_stay_within_what_the_index_can_number() {
        let limits = Limits { segments: usize::MAX, targets: usize::MAX, bytes: 1 }.indexable();
        assert!(limits.segments <= u32::MAX as usize && limits.targets <= u32::MAX as usize);
        assert_eq!(Limits::DEFAULT.indexable(), Limits::DEFAULT);
    }

    /// A tolerance below zero finds nothing; it must not reverse the cells searched.
    #[test]
    fn a_negative_tolerance_finds_nothing() {
        let segs = (0..4000u16)
            .map(|i| [f32::from(i % 64) * 15.0, f32::from(i / 64) * 15.0, f32::from(i % 64) * 15.0 + 5.0, f32::from(i / 64) * 15.0])
            .collect();
        let g = geometry(segs, Vec::new(), u64::MAX);
        assert!(g.index.segments.nodes.len() > 1);
        assert!(!g.intersection_limited([400.0, 400.0], -200.0));
    }

    /// Near 1e8 one `f32` step is 8 units, which must not hide an end just within tolerance.
    #[test]
    fn rounding_doesnt_hide_a_target_at_the_edge_of_the_grid() {
        let g = geometry(Vec::new(), vec![[100_000_008.0, 0.0, 100_000_016.0, 0.0, 100_000_012.0, 0.0]], u64::MAX);
        let options = SnapOptions { endpoints: true, midpoints: false, intersections: false, paths: false };
        let hit = g.snap([100_000_003.999_999_9, 0.0], 4.000_000_11, options).unwrap();
        assert_eq!(hit.map(|h| h.point), Some([100_000_008.0, 0.0]));
    }

    /// A target is three points, and all three must fit.
    #[test]
    fn a_target_is_kept_only_if_all_its_points_fit() {
        let mut g = Geometry::with_limits(Limits { segments: 10, targets: 2, bytes: 1 });
        g.target([[0.0, 0.0], [1.0, 0.0]], [0.5, 0.0]);
        assert_eq!(g.targets(), 0);
        assert!(g.truncated);
    }

    #[test]
    fn a_long_diagonal_is_indexed_once_and_keeps_its_middle_match() {
        let mut edges: Vec<_> = (0..250)
            .map(|i| {
                let x = i as f32 * 8.0;
                [x, 1100.0, x + 4.0, 1100.0]
            })
            .collect();
        edges.push([0.0, 0.0, 2000.0, 2000.0]);
        let g = geometry(edges, Vec::new(), u64::MAX);
        assert_eq!(g.index.segments.ids.len(), g.segment_count());
        let opts = SnapOptions { endpoints: false, midpoints: false, intersections: false, paths: true };
        let result = g.snap([1001.0, 999.0], 2.0, opts).unwrap().unwrap();
        assert_eq!(result.point, [1000.0, 1000.0]);
        assert_eq!(result.kind, SnapKind::Path);
    }
}
