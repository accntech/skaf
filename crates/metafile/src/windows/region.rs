//! Rectangle sets for GDI+ clipping. Rectangles remain disjoint, including
//! after union and XOR. Charge all combinations, even those yielding no area.
use super::Record;
use kurbo::{Affine, Rect};
const MAX_RECTS: usize = 512;
pub(super) const MAX_WORK: usize = 4_000_000;

fn push(out: &mut Vec<Rect>, r: Rect) -> Option<()> {
    if r.width() > 0. && r.height() > 0. {
        if out.len() >= MAX_RECTS || !r.is_finite() {
            return None;
        }
        out.push(r);
    }
    Some(())
}
fn difference(left: &[Rect], right: &[Rect], work: &mut usize) -> Option<Vec<Rect>> {
    let mut pieces = left.to_vec();
    let mut output = Vec::new();
    for &cut in right {
        if pieces.is_empty() {
            break;
        }
        *work = work.checked_sub(pieces.len())?;
        for r in pieces.drain(..) {
            let i = r.intersect(cut);
            if i.area() <= 0. {
                push(&mut output, r)?;
                continue;
            }
            for part in [
                Rect::new(r.x0, r.y0, r.x1, i.y0),
                Rect::new(r.x0, i.y1, r.x1, r.y1),
                Rect::new(r.x0, i.y0, i.x0, i.y1),
                Rect::new(i.x1, i.y0, r.x1, i.y1),
            ] {
                push(&mut output, part)?;
            }
        }
        std::mem::swap(&mut pieces, &mut output);
    }
    Some(pieces)
}
pub(super) fn combine(mode: u32, left: &[Rect], right: &[Rect], work: &mut usize) -> Option<Vec<Rect>> {
    *work = work.checked_sub(left.len() + right.len() + 1)?;
    match mode {
        0 => Some(right.to_vec()),
        1 => {
            *work = work.checked_sub(left.len().checked_mul(right.len())?)?;
            let mut result = Vec::new();
            for &a in left {
                for &b in right {
                    push(&mut result, a.intersect(b))?;
                }
            }
            Some(result)
        }
        2 | 3 => {
            let mut result = difference(left, right, work)?;
            if mode == 2 {
                for &r in right {
                    push(&mut result, r)?;
                }
            } else {
                for r in difference(right, left, work)? {
                    push(&mut result, r)?;
                }
            }
            Some(result)
        }
        4 => difference(left, right, work),
        5 => difference(right, left, work),
        _ => None,
    }
}
pub(super) fn decode(data: Record<'_>, frame: Option<Rect>, work: &mut usize) -> Option<Vec<Rect>> {
    let mut offset = 8;
    let mut stack = Vec::new();
    // Prefix-ordered binary tree. Evaluate backwards after validating every
    // record boundary, without recursing in proportion to attacker input.
    let count = (data.unsigned(4)? as usize).checked_add(1)?;
    if count > 1024 || count > data.0.len() / 4 {
        return None;
    }
    let mut nodes = Vec::with_capacity(count);
    for _ in 0..count {
        let kind = data.unsigned(offset)?;
        offset += 4;
        let value = match kind {
            1..=5 | 0x10000002 => None,
            0x10000003 => Some(frame?),
            0x10000000 => {
                let rect = super::plus::rect(data, offset, false)?;
                offset += 16;
                Some(rect)
            }
            _ => return None,
        };
        nodes.push((kind, value));
    }
    for (kind, value) in nodes.into_iter().rev() {
        if kind <= 5 {
            let a: Vec<Rect> = stack.pop()?;
            let b: Vec<Rect> = stack.pop()?;
            stack.push(combine(kind, &a, &b, work)?);
        } else {
            let mut areas = Vec::new();
            if let Some(r) = value {
                push(&mut areas, r)?;
            }
            stack.push(areas);
        }
    }
    if stack.len() != 1 {
        return None;
    }
    stack.pop()
}
pub(super) fn mapped(areas: &[Rect], m: Affine) -> Option<Vec<Rect>> {
    areas.iter().map(|&r| m.transform_rect_bbox(r)).map(|r| r.is_finite().then_some(r)).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intersections_do_not_fill_gaps() {
        let a = Rect::new(0., 0., 4., 4.);
        let b = Rect::new(2., 1., 5., 3.);
        for (mode, area) in [6., 4., 18., 14., 12., 2.].into_iter().enumerate() {
            let mut work = MAX_WORK;
            let out = combine(mode as u32, &[a], &[b], &mut work).unwrap();
            assert_eq!(out.iter().map(Rect::area).sum::<f64>(), area);
            for (i, &r) in out.iter().enumerate() {
                assert!(out[i + 1..].iter().all(|&other| r.intersect(other).area() == 0.));
            }
        }
        let mut work = 1;
        assert!(combine(1, &[a], &[b], &mut work).is_none());
    }
    #[test]
    fn region_tree_is_bounded() {
        let mut data = Vec::new();
        for word in [0u32, 2, 4, 0x10000000, 0, 0, 8f32.to_bits(), 4f32.to_bits(), 0x10000000, 2f32.to_bits(), 0, 4f32.to_bits(), 4f32.to_bits()] {
            data.extend(word.to_le_bytes());
        }
        let mut work = MAX_WORK;
        let parts = decode(Record(&data), None, &mut work).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts.iter().map(Rect::area).sum::<f64>(), 16.);
        for i in 0..data.len() {
            assert!(decode(Record(&data[..i]), None, &mut work).is_none());
        }
    }
}
