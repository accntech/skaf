//! Serialized desktop settings and the rules for applying independently edited fields.
mod storage;
pub(crate) mod theme;

use crate::saving::{Destination, IMAGE_DPI, ImageKind};
use ::ui::color::parse_hex;
use ::ui::theme::DEFAULT_FONT_FAMILY;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) use desktop_shell::startup::Startup;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub startup: Startup,
    pub panel_widths: desktop_shell::sidebar::Widths,
    pub open_tabs: Vec<PathBuf>,
    pub pinned_tabs: Vec<PathBuf>,
    pub remember_recent: bool,
    pub recent_limit: usize,
    pub reading: crate::reading::Settings,
    pub editing: crate::editing::Settings,
    pub saving: crate::saving::Settings,
    pub reduce_motion: bool,
    pub increase_contrast: bool,
    pub crosshair: Option<bool>,
    pub canvas_color: Option<u32>,
    pub recovery_minutes: u8,
    pub recent: Vec<PathBuf>,
    pub dark: bool,
    // Older profiles only stored the explicit dark-mode flag.
    #[serde(default)]
    pub follow_system: bool,
    #[serde(default)]
    pub themes: theme::Themes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) editor_themes: Option<theme::EditorThemes>,
    pub font_family: String,
    #[serde(default)]
    pub toolbar_alignment: ::ui::chrome::ToolbarAlignment,
    #[serde(default)]
    pub comment_author: String,
    #[serde(default)]
    pub(super) combine: crate::combine::Options,
    #[serde(default)]
    pub(super) alignment: crate::alignment::Settings,
    #[serde(default)]
    pub(super) printing: crate::dialogs::PrintDefaults,
    pub(super) last_printer: Option<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            startup: Startup::Home,
            panel_widths: Default::default(),
            open_tabs: vec![],
            pinned_tabs: vec![],
            remember_recent: true,
            recent_limit: 12,
            reading: Default::default(),
            editing: Default::default(),
            saving: Default::default(),
            reduce_motion: false,
            increase_contrast: false,
            crosshair: None,
            canvas_color: None,
            recovery_minutes: 0,
            recent: vec![],
            dark: false,
            follow_system: true,
            themes: Default::default(),
            editor_themes: Some(Default::default()),
            font_family: DEFAULT_FONT_FAMILY.into(),
            toolbar_alignment: Default::default(),
            comment_author: String::new(),
            combine: Default::default(),
            alignment: Default::default(),
            printing: Default::default(),
            last_printer: None,
        }
    }
}

impl Preferences {
    pub fn clear_history(&mut self) {
        self.recent.clear();
        self.pinned_tabs.clear();
        self.open_tabs.clear();
        self.reading.clear_history();
    }

    pub fn prune_history(&mut self) {
        self.recent_limit = self.recent_limit.clamp(1, 100);
        if !self.remember_recent {
            self.clear_history();
            if self.startup == Startup::Restore {
                self.startup = Startup::Home;
            }
            return;
        }
        self.recent.truncate(self.recent_limit);
        self.open_tabs.retain(|p| self.recent.contains(p));
        self.pinned_tabs.retain(|p| self.recent.contains(p));
        self.reading.prune_history(&self.recent);
    }

    pub fn annotation_author(&self) -> &str {
        let name = self.comment_author.trim();
        if name.is_empty() { "User" } else { name }
    }

    pub fn validate_author(name: &str) -> Result<&str> {
        let name = name.trim();
        ensure!(
            name.chars().count() <= 100 && !name.chars().any(char::is_control),
            "Use a name of up to 100 characters on one line."
        );
        Ok(name)
    }

    pub(crate) fn apply_fields(&mut self, fields: Fields<'_>) {
        if self.remember_recent
            && let Ok(limit) = Field::RecentLimit.parse(fields.limit)
        {
            self.recent_limit = limit as usize;
        }
        if let Ok(dpi) = Field::Dpi.parse(fields.dpi) {
            self.saving.dpi = dpi;
        }
        if self.saving.image_format == ImageKind::Jpeg
            && let Ok(quality) = Field::Quality.parse(fields.quality)
        {
            self.saving.jpeg_quality = quality as u8;
        }
        if let Ok(name) = Self::validate_author(fields.author) {
            self.comment_author = name.into();
        }
        if let Ok(color) = canvas_color(fields.canvas) {
            self.canvas_color = color;
        }
        if self.startup != Startup::Restore {
            self.open_tabs.clear();
        }
        if self.saving.destination != Destination::LastUsed {
            self.saving.last_folder = None;
        }
        self.prune_history();
    }
}

pub(crate) struct Fields<'a> {
    pub limit: &'a str,
    pub dpi: &'a str,
    pub quality: &'a str,
    pub author: &'a str,
    pub canvas: &'a str,
}

pub(crate) enum Field {
    RecentLimit,
    Dpi,
    Quality,
}

impl Field {
    pub(crate) fn parse(self, text: &str) -> Result<u32, &'static str> {
        let (range, error) = match self {
            Self::RecentLimit => (1..=100, "Enter a limit from 1 to 100."),
            Self::Dpi => (IMAGE_DPI, "Enter 18 to 1,200 DPI."),
            Self::Quality => (1..=100, "Enter a quality from 1 to 100%."),
        };
        text.parse().ok().filter(|n| range.contains(n)).ok_or(error)
    }
}

pub(crate) fn canvas_color(text: &str) -> Result<Option<u32>, &'static str> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    parse_hex(text)
        .map(Some)
        .ok_or("Use a hex color such as #EEEEEE or leave blank.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_fields_apply_independently_and_inactive_fields_are_ignored() {
        let mut prefs = Preferences {
            canvas_color: Some(0x123456),
            ..Default::default()
        };
        prefs.apply_fields(Fields {
            limit: "100",
            dpi: "17",
            quality: "1",
            author: "  Ada  ",
            canvas: "bad input",
        });
        assert_eq!(
            (
                prefs.recent_limit,
                prefs.saving.dpi,
                prefs.saving.jpeg_quality
            ),
            (100, 144, 90)
        );
        assert_eq!(prefs.comment_author, "Ada");
        assert_eq!(prefs.canvas_color, Some(0x123456));
        prefs.saving.image_format = ImageKind::Jpeg;
        prefs.apply_fields(Fields {
            limit: "0",
            dpi: "1200",
            quality: "1",
            author: "two\nlines",
            canvas: " #abc ",
        });
        assert_eq!(
            (
                prefs.recent_limit,
                prefs.saving.dpi,
                prefs.saving.jpeg_quality
            ),
            (100, 1200, 1)
        );
        assert_eq!(prefs.comment_author, "Ada");
        assert_eq!(prefs.canvas_color, Some(0xaabbcc));
        assert_eq!(canvas_color(" "), Ok(None));
        assert!(Field::Quality.parse("101").is_err());
        assert!(Field::Dpi.parse("1201").is_err());
    }

    #[test]
    fn old_sample_startup_setting_opens_home() {
        let preferences: Preferences = serde_json::from_str(r#"{"startup":"Sample"}"#).unwrap();
        assert_eq!(preferences.startup, Startup::Home);
    }

    #[test]
    fn disabling_history_clears_restorable_paths() {
        let mut prefs = Preferences {
            startup: Startup::Restore,
            remember_recent: false,
            recent: vec!["a.pdf".into()],
            open_tabs: vec!["a.pdf".into()],
            ..Default::default()
        };
        prefs.prune_history();
        assert_eq!(prefs.startup, Startup::Home);
        assert!(prefs.recent.is_empty() && prefs.open_tabs.is_empty());
    }
}
