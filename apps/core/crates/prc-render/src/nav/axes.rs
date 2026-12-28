//! Signed coordinate directions for a model's up and front axes.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    PosX,
    PosY,
    PosZ,
    NegX,
    NegY,
    NegZ,
}

const TOKENS: [&str; 6] = ["+x", "+y", "+z", "-x", "-y", "-z"];

impl Axis {
    pub const ALL: [Self; 6] = [Self::PosX, Self::PosY, Self::PosZ, Self::NegX, Self::NegY, Self::NegZ];

    pub fn vector(self) -> [f64; 3] {
        let mut out = [0.0; 3];
        let i = self as usize;
        out[i % 3] = if i < 3 { 1.0 } else { -1.0 };
        out
    }

    pub fn token(self) -> &'static str {
        TOKENS[self as usize]
    }

    pub fn from_token(token: &str) -> Option<Self> {
        TOKENS.iter().position(|t| *t == token).map(|i| Self::ALL[i])
    }

    pub fn perpendicular(self, other: Self) -> bool {
        self as usize % 3 != other as usize % 3
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Upright([Axis; 2]);

impl Default for Upright {
    fn default() -> Self {
        Self([Axis::PosZ, Axis::PosY])
    }
}

impl Upright {
    pub fn up(self) -> Axis {
        self.0[0]
    }

    pub fn front(self) -> Axis {
        self.0[1]
    }

    pub fn with_up(self, up: Axis) -> Self {
        let conventional = if up.perpendicular(Axis::PosY) { Axis::PosY } else { Axis::NegZ };
        let mut result = Self([up, conventional]);
        result = result.with_front(self.front());
        result
    }

    pub fn with_front(mut self, front: Axis) -> Self {
        if self.up().perpendicular(front) {
            self.0[1] = front;
        }
        self
    }

    pub fn fronts(self) -> impl Iterator<Item = Axis> {
        Axis::ALL.into_iter().filter(move |axis| self.up().perpendicular(*axis))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_up_keeps_a_front_that_still_fits_and_replaces_one_that_does_not() {
        let start = Upright::default();
        assert_eq!(start.with_up(Axis::PosX).front(), Axis::PosY);
        assert_eq!(start.with_up(Axis::PosY).front(), Axis::NegZ);
        assert_eq!(start.with_front(Axis::NegZ), start);
        assert_eq!(start.fronts().count(), 4);
    }

    #[test]
    fn every_axis_is_a_signed_unit_vector_with_a_token_that_reads_back() {
        assert_eq!(Axis::NegY.vector(), [0.0, -1.0, 0.0]);
        assert_eq!(Axis::PosZ.vector(), [0.0, 0.0, 1.0]);
        for a in Axis::ALL {
            assert_eq!(Axis::from_token(a.token()), Some(a));
        }
        assert_eq!(Axis::from_token("z"), None);
    }
}
