//! Resolve ownership of horizontally shared text without rearranging page lines.
use super::LineHit;

pub(super) fn clip(lines: &mut [LineHit<'_>]) {
    let mut starts = lines.iter().filter_map(|line| {
        if !line.continuation() || line.left.is_nan() || line.top.is_nan() || line.bottom.is_nan() {
            return None;
        }
        Some((line.left, line.top..line.bottom))
    });
    let mut small = [const { (0.0, 0.0..0.0) }; 8];
    let mut count = 0;
    for slot in &mut small {
        let Some(start) = starts.next() else { break };
        *slot = start;
        count += 1;
    }
    if count == 0 {
        return;
    }
    let Some(extra) = starts.next() else {
        for line in lines {
            for (x, span) in &small[..count] {
                line.clip_at(span.start, span.end, *x);
            }
        }
        return;
    };
    let events: Vec<_> = small.into_iter().chain([extra]).chain(starts).collect();
    let mut sweep = Sweep::new(events);
    let mut order: Vec<_> = (0..lines.len()).collect();
    order.sort_unstable_by(|&a, &b| lines[a].bottom.total_cmp(&lines[b].bottom));
    for index in order {
        let line = &mut lines[index];
        if let Some(x) = sweep.boundary(line.left, line.top, line.bottom)
            && x < line.right
        {
            line.right = x;
        }
    }
}

// Visit queries in order of increasing bottom. A start is eligible once its
// top is above the query bottom. For each x, only the largest eligible bottom
// matters. Range maxima let us skip entire columns ending above the query.
// Storage is local to one page. Both insertion and search cost O(log joins).
struct Sweep {
    events: std::vec::IntoIter<(f32, std::ops::Range<f32>)>,
    xs: Vec<f32>,
    ends: Vec<f32>,
    base: usize,
}

impl Sweep {
    fn new(mut starts: Vec<(f32, std::ops::Range<f32>)>) -> Self {
        // Group once by x. Only the first event reaching a new height in a
        // column can affect the range maximum, so discard covered spans.
        starts.sort_unstable_by(|(x, a), (y, b)| {
            x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.start.total_cmp(&b.start)).then_with(|| b.end.total_cmp(&a.end))
        });
        let mut xs = Vec::new();
        let mut high = f32::NEG_INFINITY;
        starts.retain(|(x, span)| {
            if xs.last() != Some(x) {
                xs.push(*x);
                high = f32::NEG_INFINITY;
            }
            let grows = span.end > high;
            high = high.max(span.end);
            grows
        });
        starts.sort_unstable_by(|(_, a), (_, b)| a.start.total_cmp(&b.start));
        let base = xs.len().next_power_of_two();
        Self { events: starts.into_iter(), xs, ends: vec![f32::NEG_INFINITY; 2 * base], base }
    }

    fn boundary(&mut self, left: f32, top: f32, bottom: f32) -> Option<f32> {
        if left.is_nan() || top.is_nan() || bottom.is_nan() {
            return None;
        }
        while self.events.as_slice().first().is_some_and(|(_, span)| span.start < bottom) {
            let (column, span) = self.events.next()?;
            let mut node = self.base + self.xs.partition_point(|&x| x < column);
            while node != 0 && self.ends[node] < span.end {
                crate::work::steps(1);
                self.ends[node] = span.end;
                node /= 2;
            }
        }
        let first = self.xs.partition_point(|&x| x <= left);
        if first == self.xs.len() {
            return None;
        }
        // Walk the disjoint subtrees covering [first, end), left to right.
        let mut node = self.base + first;
        loop {
            node >>= node.trailing_zeros();
            crate::work::steps(1);
            if self.ends[node] > top {
                while node < self.base {
                    crate::work::steps(1);
                    node *= 2;
                    node += usize::from(self.ends[node] <= top);
                }
                return self.xs.get(node - self.base).copied();
            }
            node += 1;
            if node.is_power_of_two() {
                return None;
            }
        }
    }
}

#[cfg(test)]
#[path = "hit_joins/tests.rs"]
mod tests;
