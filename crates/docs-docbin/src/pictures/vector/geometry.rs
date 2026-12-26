//! Bounded OfficeArt custom path coordinates and segment commands.
use skaf_docs_model::{
    freeform::{Freeform, MAX_CURVE_SEGMENTS},
    graphic::PathSeg,
};

use crate::stream::short;

pub(super) struct Geometry<'a> {
    bounds: [i32; 4],
    mode: u32,
    points: Option<&'a [u8]>,
    commands: Option<&'a [u8]>,
}

impl Default for Geometry<'_> {
    fn default() -> Self {
        Self { bounds: [0, 0, 21_600, 21_600], mode: 0, points: None, commands: None }
    }
}

impl<'a> Geometry<'a> {
    pub(super) fn property(&mut self, id: u16, value: u32, bytes: Option<&'a [u8]>) -> Option<bool> {
        match id {
            320..=323 if bytes.is_none() && (-1_000_000..=1_000_000).contains(&(value as i32)) => self.bounds[usize::from(id - 320)] = value as i32,
            324 if bytes.is_none() && value <= 4 => self.mode = value,
            325 => self.points = Some(bytes?),
            326 => self.commands = Some(bytes?),
            _ => return Some(false),
        }
        Some(true)
    }

    pub(super) fn read(&self) -> Option<Freeform> {
        let (point_data, stride) = array(self.points?)?;
        if !matches!(stride, 4 | 8) {
            return None;
        }
        let [left, top, right, bottom] = self.bounds;
        let w = right.checked_sub(left)?;
        let h = bottom.checked_sub(top)?;
        let mut input = point_data.chunks_exact(stride);
        let mut point = || -> Option<(f32, f32)> {
            let bytes = input.next()?;
            let (x, y) = if stride == 4 {
                let small = bytes.as_chunks::<2>().0;
                (i32::from(i16::from_le_bytes(small[0])), i32::from(i16::from_le_bytes(small[1])))
            } else {
                let full = bytes.as_chunks::<4>().0;
                (i32::from_le_bytes(full[0]), i32::from_le_bytes(full[1]))
            };
            Some((x.checked_sub(left)? as f32, y.checked_sub(top)? as f32))
        };

        let mut segments = Vec::new();
        if self.mode == 4 {
            let (commands, width) = array(self.commands?)?;
            if width != 2 || commands.len() / width > MAX_CURVE_SEGMENTS {
                return None;
            }
            for command in commands.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes) {
                let count = usize::from(command & 0x1fff);
                match command >> 13 {
                    0 | 1 if count > 0 => {
                        let curve = command >> 13 == 1;
                        if segments.len().checked_add(count)? > MAX_CURVE_SEGMENTS {
                            return None;
                        }
                        for _ in 0..count {
                            let (x, y) = point()?;
                            if curve {
                                let (u, v) = point()?;
                                let (a, b) = point()?;
                                segments.push(PathSeg::Cubic(x, y, u, v, a, b));
                            } else {
                                segments.push(PathSeg::Line(x, y));
                            }
                        }
                    }
                    2 if count == 0 => {
                        let (x, y) = point()?;
                        segments.push(PathSeg::Move(x, y));
                    }
                    3 if count == 1 => segments.push(PathSeg::Close),
                    4 if count == 0 => (),
                    // These standard join descriptors modify the neighboring
                    // vertices' editing handles. The stored Béziers already
                    // describe the curve that should be painted.
                    5 if matches!(command, 0xac00 | 0xaf00) => (),
                    _ => return None,
                }
                if segments.len() > MAX_CURVE_SEGMENTS {
                    return None;
                }
            }
        } else {
            let (x, y) = point()?;
            segments.push(PathSeg::Move(x, y));
            let remaining = point_data.len() / stride - 1;
            let commands = if self.mode >= 2 {
                if !remaining.is_multiple_of(3) {
                    return None;
                }
                remaining / 3
            } else {
                remaining
            };
            for _ in 0..commands {
                let (x, y) = point()?;
                if self.mode >= 2 {
                    let (u, v) = point()?;
                    let (a, b) = point()?;
                    segments.push(PathSeg::Cubic(x, y, u, v, a, b));
                } else {
                    segments.push(PathSeg::Line(x, y));
                }
            }
            if self.mode & 1 == 1 {
                segments.push(PathSeg::Close);
            }
        }
        if input.next().is_some() {
            return None;
        }
        Freeform::curve(w as f32, h as f32, segments)
    }
}

fn element_size(tag: u16) -> usize {
    if tag == 0xfff0 { 4 } else { usize::from(tag) }
}

pub(super) fn array_len(bytes: &[u8]) -> Option<usize> {
    let count = usize::from(short(bytes, 0).ok()?);
    let allocated = usize::from(short(bytes, 2).ok()?);
    let element = element_size(short(bytes, 4).ok()?);
    if count == 0 || count > allocated || !matches!(element, 2 | 4 | 8) {
        return None;
    }
    count.checked_mul(element)?.checked_add(6)
}

fn array(bytes: &[u8]) -> Option<(&[u8], usize)> {
    if array_len(bytes)? != bytes.len() {
        return None;
    }
    Some((bytes.get(6..)?, element_size(short(bytes, 4).ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bezier_subpaths_keep_their_control_points_and_closing_edge() {
        let points: Vec<u8> = [4u16, 4, 0xfff0, 0, 0, 0, 10, 10, 10, 10, 0].into_iter().flat_map(u16::to_le_bytes).collect();
        let commands: Vec<u8> = [5u16, 5, 2, 0x4000, 0xaf00, 0x2001, 0x6001, 0x8000].into_iter().flat_map(u16::to_le_bytes).collect();
        let path = Geometry { points: Some(&points), commands: Some(&commands), mode: 4, ..Default::default() }.read().unwrap();
        assert_eq!(
            path.curves.as_deref().unwrap().as_slice(),
            [PathSeg::Move(0., 0.), PathSeg::Cubic(0., 10., 10., 10., 10., 0.), PathSeg::Close]
        );
        let truncated = Geometry { points: Some(&points[..points.len() - 1]), commands: Some(&commands), mode: 4, ..Default::default() };
        assert!(truncated.read().is_none());
    }
}
