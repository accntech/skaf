//! Compute the usable segments of one row around floating drawings and tables.
use super::{Arc, EDGE_TOLERANCE, Exclusion, VecDeque, WrapText};

type Bounds = (f32, f32);
type Row = (f32, f32, f32);
type Segments = Result<VecDeque<Bounds>, f32>;

struct Obstacle {
    bounds: Bounds,
    clearance: f32,
    bottom: f32,
}

#[derive(Clone, Copy)]
struct Segment {
    bounds: Bounds,
    clearance: Bounds,
}

pub(super) fn mirror(exclusions: &[Exclusion], width: f32) -> Vec<Exclusion> {
    let mut mirrored = Vec::with_capacity(exclusions.len());
    for area in exclusions {
        let contour = area.contour.as_ref().map(|outline| Arc::new(outline.mirrored(area.right - area.left)));
        let side = match area.side {
            WrapText::Left => WrapText::Right,
            WrapText::Right => WrapText::Left,
            unchanged => unchanged,
        };
        mirrored.push(Exclusion { left: width - area.right, right: width - area.left, contour, side, ..area.clone() });
    }
    mirrored
}

pub(super) fn row_spans(areas: &[Exclusion], row: Row, (left, right): Bounds, override_indent: bool, current: bool) -> Segments {
    let left = if override_indent { old_indent(areas, row, left) } else { left };
    segments(areas, row, (left, right), Some(current))
}

pub(crate) fn block_spans(areas: &[Exclusion], height: f32, lane: Bounds) -> Segments {
    segments(areas, (0.0, height, height.next_down()), lane, None)
}

fn old_indent(areas: &[Exclusion], (top, height, table): Row, indent: f32) -> f32 {
    let mut last_edge = None;
    for area in areas {
        if area.top_bottom
            || area.side == WrapText::Left
            || area.right > indent
            || !area.intersects_row(top, height, table, f32::NEG_INFINITY, indent)
        {
            continue;
        }
        let edge = if let Some(contour) = &area.contour {
            contour.occupied(top - area.top, top + height - area.top).into_iter().map(|(_, right)| right + area.left).reduce(f32::max)
        } else {
            Some(area.right)
        };
        if let Some(edge) = edge {
            last_edge = Some(last_edge.map_or(edge, |old: f32| old.max(edge)));
        }
    }
    last_edge.map_or(indent, |edge| edge.max(0.0).min(indent))
}

fn segments(areas: &[Exclusion], (top, height, table_height): Row, (left, right): Bounds, current: Option<bool>) -> Segments {
    let inline = |area: &&Exclusion| area.intersects_row(top, height, table_height, left, right);
    if let Some(bottom) = areas.iter().filter(|area| area.top_bottom).filter(inline).map(|area| area.bottom).reduce(f32::max) {
        return Err(bottom);
    }

    let mut taken = Vec::new();
    for area in areas.iter().filter(inline) {
        let gap = match current {
            None => 0.0,
            Some(_) if area.table || area.joint => 20.0,
            Some(false) if area.tight => 9.0,
            Some(_) => 18.0,
        };
        let from = taken.len();
        let mut push = |bounds| taken.push(Obstacle { bounds, clearance: gap, bottom: area.bottom });
        if let Some(outline) = &area.contour {
            for (start, end) in outline.occupied(top - area.top, top + height - area.top) {
                push((start + area.left, end + area.left));
            }
        } else {
            push((area.left, area.right));
        }
        if area.side.is_both() || from == taken.len() {
            continue;
        }
        let (a, b) = taken
            .get(from..)
            .unwrap_or_default()
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), span| (a.min(span.bounds.0), b.max(span.bounds.1)));
        let prefer_left = match area.side {
            WrapText::Left => true,
            WrapText::Right => false,
            _ => a - left >= right - b,
        };
        taken.truncate(from);
        let bounds = if prefer_left { (a, right.max(b)) } else { (left.min(a), b) };
        taken.push(Obstacle { bounds, clearance: gap, bottom: area.bottom });
    }
    let mut taken = taken.into_iter().filter(|obstacle| obstacle.bounds.1 > left && obstacle.bounds.0 < right).peekable();
    if taken.peek().is_none() {
        return Ok(VecDeque::from([(left, right)]));
    }

    // Applying obstacles in document order keeps the existing near-edge tie rule.
    let mut remaining = vec![Segment { bounds: (left, right), clearance: (0.0, 0.0) }];
    let mut scratch = Vec::new();
    let mut below = f32::INFINITY;
    for obstacle in taken {
        let (a, b) = obstacle.bounds;
        let size = obstacle.clearance;
        below = below.min(obstacle.bottom);
        for &Segment { bounds: (lo, hi), clearance: (low, high) } in &remaining {
            if b <= lo || a >= hi {
                let low = if (b - lo).abs() < EDGE_TOLERANCE { low.max(size) } else { low };
                let high = if (a - hi).abs() < EDGE_TOLERANCE { high.max(size) } else { high };
                scratch.push(Segment { bounds: (lo, hi), clearance: (low, high) });
            } else {
                scratch.push(Segment { bounds: (lo, a.min(hi)), clearance: (low, size) });
                scratch.push(Segment { bounds: (b.max(lo), hi), clearance: (size, high) });
            }
        }
        std::mem::swap(&mut remaining, &mut scratch);
        scratch.clear();
    }

    let clear: VecDeque<Bounds> = remaining
        .into_iter()
        .filter_map(|segment| {
            let (a, b) = segment.bounds;
            (b - a >= segment.clearance.0.max(segment.clearance.1)).then_some((a, b))
        })
        .collect();
    if clear.is_empty() { Err(below) } else { Ok(clear) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(bounds: Bounds, table: bool, tight: bool, joint: bool) -> Exclusion {
        Exclusion {
            top: 0.0,
            bottom: 100.0,
            left: bounds.0,
            right: bounds.1,
            top_bottom: false,
            contour: None,
            side: WrapText::BothSides,
            table,
            tight,
            joint,
        }
    }

    #[test]
    fn wrap_flows_into_the_minimum_but_rejects_smaller_gaps() {
        let cases = [
            (true, false, false, false, 18.0),
            (false, false, false, false, 18.0),
            (true, true, false, false, 20.0),
            (false, true, false, false, 20.0),
            (true, false, true, false, 18.0),
            (false, false, true, false, 9.0),
            (true, false, false, true, 20.0),
        ];
        for (current, table, tight, joint, gap) in cases {
            let area = object((0.0, 50.0), table, tight, joint);
            assert!(row_spans(std::slice::from_ref(&area), (0.0, 12.0, 12.0), (0.0, 50.0 + gap), false, current).is_ok());
            assert_eq!(row_spans(&[area], (0.0, 12.0, 12.0), (0.0, 49.9 + gap), false, current), Err(100.0));
        }
    }

    #[test]
    fn each_edge_requires_clearance_for_its_own_obstacle() {
        let row = (0.0, 12.0, 12.0);
        for gap in [19.9, 20.0] {
            let obstacles = [object((0.0, 50.0), false, false, false), object((50.0 + gap, 300.0), true, false, false)];
            assert_eq!(row_spans(&obstacles, row, (0.0, 300.0), false, true).is_ok(), gap == 20.0);
        }
        let mut obstacles = [object((0.0, 70.0), true, false, false), object((80.0, 100.0), false, false, false)];
        for _ in 0..2 {
            assert_eq!(row_spans(&obstacles, row, (0.0, 119.0), false, true), Ok(VecDeque::from([(100.0, 119.0)])));
            obstacles.reverse();
        }
    }

    #[test]
    fn objects_sharing_a_boundary_use_the_larger_clearance() {
        let row = (0.0, 12.0, 12.0);
        for (bounds, wide, narrow, expected) in
            [((0.0, 70.0), (0.0, 90.0), (0.0, 89.0), (70.0, 90.0)), ((30.0, 100.0), (10.0, 100.0), (11.0, 100.0), (10.0, 30.0))]
        {
            let mut obstacles = [object(bounds, false, false, false), object(bounds, true, false, false)];
            for _ in 0..2 {
                assert_eq!(row_spans(&obstacles, row, narrow, false, true), Err(100.0));
                assert_eq!(row_spans(&obstacles, row, wide, false, true), Ok(VecDeque::from([expected])));
                obstacles.reverse();
            }
        }
    }
}
