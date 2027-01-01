//! Default page sizes for desktop documents.
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paper {
    #[default]
    Letter,
    LongBond,
    Legal,
    A5,
    A4,
    A3,
}

impl Paper {
    pub const ALL: [Self; 6] = [Self::Letter, Self::LongBond, Self::Legal, Self::A5, Self::A4, Self::A3];

    pub fn label(self) -> &'static str {
        match self {
            Self::Letter => "Letter",
            Self::LongBond => "Long Bond",
            Self::Legal => "Legal",
            Self::A5 => "A5",
            Self::A4 => "A4",
            Self::A3 => "A3",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PaperSize {
    Inches(f64, f64),
    Millimeters(f64, f64),
}

use PaperSize::{Inches, Millimeters};

impl Paper {
    pub fn size(self) -> PaperSize {
        match self {
            Paper::Letter => Inches(8.5, 11.),
            Paper::LongBond => Inches(8.5, 13.),
            Paper::Legal => Inches(8.5, 14.),
            Paper::A5 => Millimeters(148., 210.),
            Paper::A4 => Millimeters(210., 297.),
            Paper::A3 => Millimeters(297., 420.),
        }
    }

    pub fn points(self) -> (f64, f64) {
        match self.size() {
            Inches(w, h) => (w * 72., h * 72.),
            Millimeters(w, h) => (w * 72. / 25.4, h * 72. / 25.4),
        }
    }
}
