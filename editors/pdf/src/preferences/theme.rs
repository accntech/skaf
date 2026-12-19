use super::Preferences;
#[cfg(test)]
use skaf_ui::theme::ThemeValues;
pub(crate) use skaf_ui::theme::{ThemeMode, Themes};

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
