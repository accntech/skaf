//! Geometry in PDF points and photographed-page coordinates.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod perspective;
pub mod quad_points;

/// Axis-aligned bounds in bottom-left-origin PDF user space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl PageRect {
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        let [left, right] = axis_bounds(x0, x1);
        let [bottom, top] = axis_bounds(y0, y1);
        Self { x0: left, y0: bottom, x1: right, y1: top }
    }

    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }
}

fn axis_bounds(a: f32, b: f32) -> [f32; 2] {
    if a.is_nan() {
        return [b, b];
    }
    if b.is_nan() {
        return [a, a];
    }
    if a == b {
        return [a.min(b), a.max(b)];
    }
    if a < b { [a, b] } else { [b, a] }
}

/// Clockwise quarter turns for the PDF page rotation property.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Rotation {
    pub fn from_degrees(deg: i64) -> Self {
        if deg % 90 != 0 {
            return Self::R0;
        }
        [Self::R0, Self::R90, Self::R180, Self::R270][(deg / 90).rem_euclid(4) as usize]
    }

    pub fn swaps_axes(self) -> bool {
        [false, true, false, true][self as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_normalises() {
        let r = PageRect::new(10.0, 20.0, 0.0, 5.0);
        assert_eq!((r.x0, r.y0, r.width(), r.height()), (0.0, 5.0, 10.0, 15.0));
    }

    #[test]
    fn rotation_normalises_negative_and_large_values() {
        assert_eq!(Rotation::from_degrees(-90), Rotation::R270);
        assert_eq!(Rotation::from_degrees(450), Rotation::R90);
        assert!(Rotation::R90.swaps_axes());
    }
}
