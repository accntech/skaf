//! Serialized theme values and contrast policy. Only the UI converts these to GPUI colors.
use super::Preferences;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    System,
    Light,
    Dark,
}

impl Preferences {
    pub(crate) fn theme_mode(&self) -> ThemeMode {
        if self.follow_system {
            ThemeMode::System
        } else if self.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    pub(crate) fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.follow_system = mode == ThemeMode::System;
        if !self.follow_system {
            self.dark = mode == ThemeMode::Dark;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ThemeValues {
    pub accent: u32,
    pub background: u32,
    pub foreground: u32,
    pub contrast: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Themes {
    pub light: ThemeValues,
    pub dark: ThemeValues,
}

impl Default for Themes {
    fn default() -> Self {
        Self {
            light: ThemeValues::base(false),
            dark: ThemeValues::base(true),
        }
    }
}

pub(crate) fn luminance([r, g, b]: [f32; 3]) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

pub(crate) fn ratio(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl ThemeValues {
    pub fn base(dark: bool) -> Self {
        Self {
            accent: if dark { 0xe5e5e5 } else { 0x000000 },
            background: if dark { 0x171717 } else { 0xffffff },
            foreground: if dark { 0xfafafa } else { 0x0a0a0a },
            contrast: 50,
        }
    }

    pub fn validate(self, dark: bool) -> Result<Self> {
        let channels = |rgb| crate::color::color_channels(rgb).map(|c| c as f32);
        let (bg, fg) = (channels(self.background), channels(self.foreground));
        ensure!(
            self.contrast <= 100
                && [self.background, self.foreground, self.accent]
                    .iter()
                    .all(|&v| v <= 0xffffff),
            "Invalid theme value."
        );
        ensure!(
            ratio(bg, fg) >= 4.5,
            "Choose more contrast between background and foreground (at least 4.5:1)."
        );
        ensure!(
            dark == (luminance(bg) < luminance(fg)),
            "Swap the foreground and background colors for this mode."
        );
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_palettes_and_contrast_are_validated_without_a_window() {
        let profile: super::super::Preferences = serde_json::from_str(r#"{"dark":true}"#).unwrap();
        let Themes { light, dark } = profile.themes;
        assert_eq!(
            light,
            ThemeValues {
                accent: 0,
                background: 0xffffff,
                foreground: 0x0a0a0a,
                contrast: 50
            }
        );
        assert_eq!(
            dark,
            ThemeValues {
                accent: 0xe5e5e5,
                background: 0x171717,
                foreground: 0xfafafa,
                contrast: 50
            }
        );
        assert!(light.validate(false).is_ok());
        assert!(dark.validate(true).is_ok());
        assert!(dark.validate(false).is_err());
        assert!(
            ThemeValues {
                foreground: 0x767676,
                contrast: 100,
                ..light
            }
            .validate(false)
            .is_ok()
        );
        assert!(
            ThemeValues {
                foreground: 0x777777,
                ..light
            }
            .validate(false)
            .is_err()
        );
        assert!(
            ThemeValues {
                accent: 0x1000000,
                ..light
            }
            .validate(false)
            .is_err()
        );
        assert!(
            ThemeValues {
                contrast: 101,
                ..light
            }
            .validate(false)
            .is_err()
        );
    }
}
