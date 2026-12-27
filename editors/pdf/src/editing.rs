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

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PaperSize {
    Inches(f64, f64),
    Millimeters(f64, f64),
}

use PaperSize::{Inches, Millimeters};

impl Paper {
    pub(crate) fn size(self) -> PaperSize {
        match self {
            Paper::Letter => Inches(8.5, 11.),
            Paper::LongBond => Inches(8.5, 13.),
            Paper::Legal => Inches(8.5, 14.),
            Paper::A5 => Millimeters(148., 210.),
            Paper::A4 => Millimeters(210., 297.),
            Paper::A3 => Millimeters(297., 420.),
        }
    }

    pub(crate) fn points(self) -> (f64, f64) {
        match self.size() {
            Inches(w, h) => (w * 72., h * 72.),
            Millimeters(w, h) => (w * 72. / 25.4, h * 72. / 25.4),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub paper: Paper,
    pub landscape: bool,
    pub autocorrect: bool,
    pub remember_markup_styles: bool,
    pub(crate) markup_styles: BTreeMap<String, SavedAppearance>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            paper: Paper::default(),
            landscape: false,
            autocorrect: true,
            remember_markup_styles: true,
            markup_styles: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub(crate) fn apply_autocorrect(&self, session: &mut skaf_docs::Session) {
        let options = &mut session.prefs.autocorrect;
        options.replace_text = self.autocorrect;
        options.bullets = self.autocorrect;
        options.numbering = self.autocorrect;
    }

    pub(crate) fn clear_markup_styles(&mut self) {
        self.markup_styles.clear();
    }
}
