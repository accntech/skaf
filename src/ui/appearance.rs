//! The native appearance and the editor palette must change together.
use super::*;
use serde::{Deserialize, Serialize};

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

fn luminance(color: Rgba) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn ratio(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl ThemeValues {
    pub fn base(dark: bool) -> Self {
        let c = Colors::new(dark);
        Self {
            accent: u32::from(c.button_primary) >> 8,
            background: u32::from(c.bg) >> 8,
            foreground: u32::from(c.fg) >> 8,
            contrast: 50,
        }
    }

    pub fn validate(self, dark: bool) -> Result<Self> {
        let (bg, fg) = (rgb(self.background), rgb(self.foreground));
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

    pub fn colors(self, dark: bool) -> Colors {
        let mut c = Colors::new(dark);
        let base = Self::base(dark);
        if self == base || self.validate(dark).is_err() {
            return c;
        }
        let (bg, fg, accent) = (rgb(self.background), rgb(self.foreground), rgb(self.accent));
        let strength = f32::from(self.contrast) / 100.;
        let mix = |amount| bg.blend(fg.alpha(amount));
        if self.background != base.background
            || self.foreground != base.foreground
            || self.contrast != base.contrast
        {
            c.bg = bg;
            c.fg = fg;
            c.button_fg = fg;
            c.canvas = if dark {
                bg.blend(rgb(0).alpha(0.48))
            } else {
                mix(0.055)
            };
            c.soft = mix(0.02);
            c.footer = mix(0.05);
            c.hover = mix(0.04 + 0.06 * strength);
            c.line = mix(0.08 + 0.28 * strength);
            c.muted = mix(0.54 + 0.40 * strength);
            if ratio(c.muted, bg) < 4.5 {
                c.muted = fg;
            }
        }
        // The chosen accent is exact on filled buttons. Adjust its text variant
        // independently so a pale accent never hides a selected tool's label.
        c.button_primary = accent;
        c.button_primary_fg = if luminance(accent) > 0.179 {
            rgb(0)
        } else {
            rgb(0xffffff)
        };
        c.tint = bg.blend(accent.alpha(0.08 + 0.12 * strength));
        c.accent = if ratio(accent, c.tint) >= 4.5 && ratio(accent, bg) >= 4.5 {
            accent
        } else {
            fg
        };
        c.primary = if ratio(accent, bg) >= 3. { accent } else { fg };
        c.ring = c.primary;
        c
    }
}

pub(crate) fn apply(prefs: &mut Preferences, window: &mut Window, cx: &mut App) -> Colors {
    if prefs.follow_system {
        cx.set_window_appearance(None);
        return sync_system(prefs, window, cx);
    }
    cx.set_window_appearance(Some(if prefs.dark {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    }));
    install(prefs, window, cx)
}

pub(crate) fn sync_system(prefs: &mut Preferences, window: &mut Window, cx: &mut App) -> Colors {
    prefs.dark = matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    install(prefs, window, cx)
}

fn install(prefs: &Preferences, window: &mut Window, cx: &mut App) -> Colors {
    let values = if prefs.dark {
        prefs.themes.dark
    } else {
        prefs.themes.light
    };
    let mut colors = values.colors(prefs.dark);
    if let Some(canvas) = prefs.canvas_color {
        colors.canvas = rgb(canvas);
    }
    if prefs.increase_contrast {
        colors.muted = colors.fg;
        colors.line = colors.bg.blend(colors.fg.alpha(0.5));
        colors.ring = colors.fg;
    }
    set_theme(colors, window, cx);
    colors
}

impl Editor {
    pub(crate) fn save_appearance(
        &mut self,
        mut prefs: Preferences,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        prefs.persist()?;
        self.colors = apply(&mut prefs, w, cx);
        self.prefs = prefs;
        cx.notify();
        Ok(())
    }
}
