use super::{Border, BorderStyle, Borders};
use crate::file_choices::file_choices;
use serde::{Deserialize, Serialize};

file_choices! {
    /// Arabic elongation choices carried by the WordprocessingML justification field.
    #[derive(Default, Hash)]
    Kashida, jc, parse_jc {
        #[default]
        None => "both" | "justify",
        Short => "lowKashida",
        Medium => "mediumKashida",
        Long => "highKashida",
    }
}

impl Kashida {
    pub fn from_jc(value: &str) -> Option<Self> {
        Self::parse_jc(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkHistory {
    Omitted,
    Off,
}

file_choices! {
    /// Which side of a floating drawing a manual line break clears.
    #[derive(Hash)]
    BreakClear, ooxml, parse_clear {
        None => "none",
        Left => "left",
        Right => "right",
        All => "all",
    }
}

impl BreakClear {
    pub fn from_ooxml(raw: &str) -> Option<Self> {
        Self::parse_clear(raw.trim())
    }
}

impl Border {
    pub const THINNEST: f32 = 1.0 / 8.0;
    pub fn is_drawn(&self) -> bool {
        (0.0..=f32::MAX).contains(&self.metrics.width) && !matches!(self.style, BorderStyle::None)
    }
    pub fn as_drawn(&self) -> Self {
        let mut line = *self;
        if line.metrics.width == 0. && line.is_drawn() {
            line.metrics.width = Self::THINNEST;
        }
        line
    }
}
impl Borders {
    pub fn as_drawn(&self) -> Self {
        let mut edges = *self;
        for line in edges.outer.iter_mut().chain(&mut edges.seams).flatten() {
            *line = line.as_drawn();
        }
        edges
    }
}
