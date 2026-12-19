//! Application defaults for new documents and markup tools.
use crate::markup::SavedAppearance;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Paper {
    #[default]
    Letter,
    LongBond,
    Legal,
    A5,
    A4,
    A3,
}

impl Paper {
    pub(crate) const ALL: [Self; 6] = [
        Self::Letter,
        Self::LongBond,
        Self::Legal,
        Self::A5,
        Self::A4,
        Self::A3,
    ];

    pub(crate) fn label(self) -> &'static str {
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub paper: Paper,
    pub landscape: bool,
    pub remember_markup_styles: bool,
    pub(crate) markup_styles: BTreeMap<String, SavedAppearance>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            paper: Paper::default(),
            landscape: false,
            remember_markup_styles: true,
            markup_styles: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub(crate) fn clear_markup_styles(&mut self) {
        self.markup_styles.clear();
    }
}
