use super::Preferences;
use crate::FileFormat;
use ::ui::theme::ThemeValues;
pub(crate) use ::ui::theme::{ThemeMode, Themes};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ThemeProfile {
    pub mode: ThemeMode,
    pub palettes: Themes,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct EditorPalette {
    palettes: Themes,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct EditorThemes {
    pdf: EditorPalette,
    docs: EditorPalette,
    sheets: EditorPalette,
    slides: EditorPalette,
}

pub(crate) fn default_palettes(format: Option<FileFormat>) -> Themes {
    let palette = |accent, background, foreground| ThemeValues {
        accent,
        background,
        foreground,
        contrast: 30,
        ..ThemeValues::base(false)
    };
    let (light, dark) = match format {
        None => return Themes::default(),
        Some(FileFormat::Pdf) => (
            palette(0xad4e6e, 0xfaf9fa, 0x282528),
            palette(0xf4b7cc, 0x262526, 0xf3ecf0),
        ),
        Some(FileFormat::Docs) => (
            palette(0x555ca8, 0xf9f9fb, 0x24252b),
            palette(0xbdc7fa, 0x262629, 0xeff0f6),
        ),
        Some(FileFormat::Sheets) => (
            palette(0x3d705d, 0xf9faf9, 0x242926),
            palette(0xabe0c1, 0x262827, 0xedf3ef),
        ),
        Some(FileFormat::Slides) => (
            palette(0x8d5738, 0xfbfaf9, 0x2a2522),
            palette(0xf6c7a6, 0x292827, 0xf5f0ec),
        ),
    };
    Themes { light, dark }
}

impl Default for EditorThemes {
    fn default() -> Self {
        let for_editor = |format| EditorPalette {
            palettes: default_palettes(Some(format)),
        };
        Self {
            pdf: for_editor(FileFormat::Pdf),
            docs: for_editor(FileFormat::Docs),
            sheets: for_editor(FileFormat::Sheets),
            slides: for_editor(FileFormat::Slides),
        }
    }
}

impl EditorThemes {
    fn from_shared(palettes: Themes) -> Self {
        let profile = EditorPalette { palettes };
        Self {
            pdf: profile,
            docs: profile,
            sheets: profile,
            slides: profile,
        }
    }

    fn get(&self, format: FileFormat) -> Themes {
        let profile = match format {
            FileFormat::Pdf => self.pdf,
            FileFormat::Docs => self.docs,
            FileFormat::Sheets => self.sheets,
            FileFormat::Slides => self.slides,
        };
        profile.palettes
    }

    fn set(&mut self, format: FileFormat, palettes: Themes) {
        let profile = EditorPalette { palettes };
        match format {
            FileFormat::Pdf => self.pdf = profile,
            FileFormat::Docs => self.docs = profile,
            FileFormat::Sheets => self.sheets = profile,
            FileFormat::Slides => self.slides = profile,
        }
    }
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

    pub(crate) fn palettes(&self, format: Option<FileFormat>) -> Themes {
        match (format, &self.editor_themes) {
            (Some(format), Some(editors)) => editors.get(format),
            _ => self.themes,
        }
    }

    pub(crate) fn theme(&self, format: Option<FileFormat>) -> ThemeProfile {
        ThemeProfile {
            mode: self.theme_mode(),
            palettes: self.palettes(format),
        }
    }

    pub(crate) fn set_palettes(&mut self, format: Option<FileFormat>, palettes: Themes) {
        if self.palettes(format) == palettes {
            return;
        }
        // Seed all editors from the legacy palettes before changing Home or an editor.
        let editors = self
            .editor_themes
            .get_or_insert_with(|| EditorThemes::from_shared(self.themes));
        if let Some(format) = format {
            editors.set(format, palettes);
        } else {
            self.themes = palettes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_editor_palettes_are_distinct_and_survive_profile_round_trip() {
        let mut prefs = Preferences::default();
        let mut home = prefs.palettes(None);
        assert_eq!(home, Themes::default());
        home.light.accent = 0x2455a4;
        prefs.set_palettes(None, home);

        let reloaded: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(reloaded.palettes(None), home);
        for (format, light, dark) in [
            (FileFormat::Pdf, 0xad4e6e, 0xf4b7cc),
            (FileFormat::Docs, 0x555ca8, 0xbdc7fa),
            (FileFormat::Sheets, 0x3d705d, 0xabe0c1),
            (FileFormat::Slides, 0x8d5738, 0xf6c7a6),
        ] {
            let palettes = reloaded.palettes(Some(format));
            assert_eq!((palettes.light.accent, palettes.dark.accent), (light, dark));
            assert_eq!((palettes.light.contrast, palettes.dark.contrast), (30, 30));
            assert!(palettes.light.validate(false).is_ok());
            assert!(palettes.dark.validate(true).is_ok());
        }
    }

    #[test]
    fn legacy_theme_seeds_each_editor_before_home_changes() {
        let palettes = Themes {
            light: ThemeValues {
                contrast: 45,
                ..ThemeValues::base(false)
            },
            dark: ThemeValues {
                contrast: 60,
                ..ThemeValues::base(true)
            },
        };
        let mut prefs: Preferences =
            serde_json::from_value(serde_json::json!({"dark": true, "themes": palettes})).unwrap();
        let legacy = prefs.theme(None);
        assert_eq!(
            legacy,
            ThemeProfile {
                mode: ThemeMode::Dark,
                palettes
            }
        );
        prefs.set_theme_mode(ThemeMode::Light);
        assert!(prefs.editor_themes.is_none());
        prefs.set_palettes(None, Themes::default());

        let reloaded: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(reloaded.palettes(None), Themes::default());
        for format in FileFormat::ALL {
            assert_eq!(
                reloaded.theme(Some(format)),
                ThemeProfile {
                    mode: ThemeMode::Light,
                    palettes
                }
            );
        }
    }

    #[test]
    fn profiles_with_editor_modes_keep_their_palettes_and_use_the_global_mode() {
        let base = Themes::default();
        let mut docs = base;
        docs.light.accent = 0x2563ce;
        let profile = serde_json::json!({
            "dark": false,
            "follow_system": false,
            "editor_themes": {
                "pdf": { "mode": "Dark", "palettes": base },
                "docs": { "mode": "System", "palettes": docs },
                "sheets": { "mode": "Light", "palettes": base },
                "slides": { "mode": "Dark", "palettes": base }
            }
        });
        let prefs: Preferences = serde_json::from_value(profile).unwrap();
        assert_eq!(
            prefs.theme(Some(FileFormat::Pdf)),
            ThemeProfile {
                mode: ThemeMode::Light,
                palettes: base
            }
        );
        assert_eq!(
            prefs.theme(Some(FileFormat::Docs)),
            ThemeProfile {
                mode: ThemeMode::Light,
                palettes: docs
            }
        );
    }

    #[test]
    fn legacy_palettes_and_contrast_are_validated_without_a_window() {
        let profile: Preferences = serde_json::from_value(serde_json::json!({
            "dark": true,
            "themes": {
                "light": { "accent": 0, "background": 0xffffff, "foreground": 0x0a0a0a, "contrast": 50 },
                "dark": { "accent": 0xe5e5e5, "background": 0x171717, "foreground": 0xfafafa, "contrast": 50 }
            }
        }))
        .unwrap();
        let Themes { light, dark } = profile.themes;
        assert_eq!(
            light,
            ThemeValues {
                accent: 0,
                background: 0xffffff,
                foreground: 0x0a0a0a,
                contrast: 50,
                comment_accent: 0xc4b5fd,
            }
        );
        assert_eq!(
            dark,
            ThemeValues {
                accent: 0xe5e5e5,
                background: 0x171717,
                foreground: 0xfafafa,
                contrast: 50,
                comment_accent: 0xc4b5fd,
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
