//! Application defaults for new documents and markup tools.
use crate::markup::SavedAppearance;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) use desktop_shell::paper::{Paper, PaperSize};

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
    pub(crate) fn clear_markup_styles(&mut self) {
        self.markup_styles.clear();
    }
}
