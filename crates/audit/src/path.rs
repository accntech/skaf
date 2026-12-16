//! Analyze only paths for which a rectangle is a useful representation.
//! Compound fills use horizontal bands. Each band has a sorted list of edge
//! crossings with signed multiplicities, so holes need no pairwise subtraction.

use crate::{AuditError, Box2, charge};
use craft_pdf::cos::content::{Matrix, Op};

const MAX_RECTS: usize = 65536;
type Point = [f64; 2];
type Contour = (Box2, i8);

pub(super) fn ordered([x, y, u, v]: Box2) -> Box2 {
    [x.min(u), y.min(v), x.max(u), y.max(v)]
}

fn rectangle(corners: &[Point]) -> Option<Contour> {
    let [a, b, c, d] = match corners {
        [a, b, c, d] => [*a, *b, *c, *d],
        [a, b, c, d, end] if a == end => [*a, *b, *c, *d],
        _ => return None,
    };
    if a[0] == c[0] || a[1] == c[1] {
        return None;
    }
    let adjacent = [[a[0], c[1]], [c[0], a[1]]];
    if [b, d] != adjacent && [d, b] != adjacent {
        return None;
    }
    let side = (b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0]);
    Some((ordered([a[0], a[1], c[0], c[1]]), if side > 0. { 1 } else { -1 }))
}

#[derive(Default)]
pub(super) struct Outline {
    contours: Vec<Contour>,
    // Keep a bounded prefix. More than five vertices rules out a rectangle.
    vertices: Vec<Point>,
    unknown: bool,
    skewed: bool,
    over: bool,
    pub clip: bool,
}

impl Outline {
    fn retain(&mut self, c: Contour) {
        if self.contours.len() >= MAX_RECTS {
            self.over = true;
        } else if c.0[0] < c.0[2] && c.0[1] < c.0[3] {
            self.contours.push(c);
        }
    }

    pub fn close(&mut self) {
        if !self.vertices.is_empty() {
            if let Some(c) = rectangle(&self.vertices) {
                self.retain(c);
            } else {
                self.unknown = true;
            }
            self.vertices.clear();
        }
    }

    pub fn add(&mut self, op: &Op, m: &Matrix) {
        match op.op.as_slice() {
            b"h" => self.close(),
            b"re" => {
                self.close();
                let Some([x, y, w, h]) = op.nums::<4>() else {
                    self.unknown = true;
                    return;
                };
                let [a, b, c, d, ..] = m.0;
                self.skewed |= !(b == 0. && c == 0. || a == 0. && d == 0.);
                let positive = (a * d - b * c).is_sign_positive() == (w.is_sign_positive() == h.is_sign_positive());
                let rect = m.bbox(ordered([x, y, x + w, y + h]));
                self.retain((rect, if positive { 1 } else { -1 }));
            }
            b"m" | b"l" => {
                if op.is("m") {
                    self.close();
                } else if self.vertices.is_empty() {
                    self.unknown = true;
                    return;
                }
                if let Some([x, y]) = op.nums::<2>()
                    && self.vertices.len() < 6
                {
                    let (x, y) = m.apply(x, y);
                    self.vertices.push([x, y]);
                }
            }
            b"W" | b"W*" => self.clip = true,
            _ => {
                self.unknown = true;
                self.vertices.clear();
            }
        }
    }

    pub fn marker(&self, m: &Matrix, width: f64, cap: bool) -> Option<Box2> {
        if self.unknown || !self.contours.is_empty() || width <= 0. {
            return None;
        }
        let &[[x, y], [u, v]] = self.vertices.as_slice() else {
            return None;
        };
        if (x == u) == (y == v) {
            return None;
        }
        let [a, b, c, d, ..] = m.0;
        let pad = |normal: bool, scale: f64| if normal || cap { scale * (width / 2.) } else { 0. };
        let dx = pad(x == u, a.hypot(c));
        let dy = pad(y == v, b.hypot(d));
        Some([x.min(u) - dx, y.min(v) - dy, x.max(u) + dx, y.max(v) + dy])
    }

    pub fn boundary(&self) -> Option<Box2> {
        if self.clip
            && !self.unknown
            && let [(r, _)] = self.contours.as_slice()
        {
            Some(*r)
        } else {
            None
        }
    }

    pub fn finish(self, odd: bool, cost: &mut usize) -> Result<Vec<Box2>, AuditError> {
        if self.over {
            return Err(AuditError::TooManyComparisons);
        }
        if self.skewed {
            return Ok(join_touching(self.contours.into_iter().map(|(r, _)| r).collect()));
        }
        painted(self.contours, odd, cost)
    }
}

fn merge(blocks: &mut Vec<Box2>, along: usize) {
    let across = 1 - along;
    blocks.sort_unstable_by(|a, b| {
        a[across].total_cmp(&b[across]).then_with(|| a[across + 2].total_cmp(&b[across + 2])).then_with(|| a[along].total_cmp(&b[along]))
    });
    blocks.dedup_by(|next, last| {
        if last[across] == next[across] && last[across + 2] == next[across + 2] && next[along] - last[along + 2] <= 1e-6 {
            last[along + 2] = last[along + 2].max(next[along + 2]);
            true
        } else {
            false
        }
    });
}

pub(crate) fn join_touching(mut blocks: Vec<Box2>) -> Vec<Box2> {
    if blocks.len() < 2 {
        return blocks;
    }
    // Recognize a tiled rectangle even if no row covers its full width.
    if blocks.len() <= 64 {
        let mut outer = blocks[0];
        let mut sum = 0.;
        let mut disjoint = true;
        for (i, b) in blocks.iter().enumerate() {
            for axis in 0..2 {
                outer[axis] = outer[axis].min(b[axis]);
                outer[axis + 2] = outer[axis + 2].max(b[axis + 2]);
            }
            sum += crate::area(b);
            disjoint &= blocks[..i].iter().all(|r| crate::overlap(r, b) == 0.);
        }
        if disjoint && sum.is_finite() && sum == crate::area(&outer) {
            return vec![outer];
        }
    }
    loop {
        let count = blocks.len();
        merge(&mut blocks, 0);
        merge(&mut blocks, 1);
        let saved = count - blocks.len();
        if saved == 0 || (count > 64 && saved * 8 < count) {
            return blocks;
        }
    }
}

pub(crate) fn painted(input: Vec<Contour>, odd: bool, cost: &mut usize) -> Result<Vec<Box2>, AuditError> {
    if input.len() < 2 {
        return Ok(input.into_iter().map(|c| c.0).collect());
    }
    let mut rows = Vec::with_capacity(2 * input.len());
    for ([_, bottom, _, top], _) in &input {
        rows.extend([*bottom, *top]);
    }
    rows.sort_unstable_by(f64::total_cmp);
    rows.dedup();
    let mut strips = Vec::new();
    let mut crossings = Vec::new();
    for band in rows.windows(2) {
        charge(cost, input.len(), 100_000_000, AuditError::TooMuchPathWork)?;
        crossings.clear();
        for &([l, b, r, t], dir) in &input {
            if b <= band[0] && band[1] <= t {
                crossings.push((l, i32::from(dir)));
                crossings.push((r, -i32::from(dir)));
            }
        }
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut depth = 0;
        let mut left = None;
        let mut it = crossings.iter().peekable();
        while let Some(&(x, step)) = it.next() {
            depth += step;
            while let Some(&(_, increment)) = it.next_if(|p| p.0 == x) {
                depth += increment;
            }
            let inside = if odd { depth % 2 != 0 } else { depth != 0 };
            if inside {
                left.get_or_insert(x);
            } else if let Some(start) = left.take() {
                if strips.len() >= 1 << 20 {
                    return Err(AuditError::TooManyComparisons);
                }
                strips.push([start, band[0], x, band[1]]);
            }
        }
    }
    Ok(join_touching(strips))
}
