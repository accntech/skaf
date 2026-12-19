//! The native appearance and the editor palette must change together.
use super::*;
use crate::preferences::theme::{self, ThemeValues};

impl ThemeMode {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub(crate) fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::System => ("System", "monitor"),
            Self::Light => ("Light", "sun"),
            Self::Dark => ("Dark", "moon"),
        }
    }
}

fn ratio(a: Rgba, b: Rgba) -> f32 {
    theme::ratio([a.r, a.g, a.b], [b.r, b.g, b.b])
}

impl ThemeValues {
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
        c.button_primary_fg = if theme::luminance([accent.r, accent.g, accent.b]) > 0.179 {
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
        mode: ThemeMode,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if mode == self.prefs.theme_mode() {
            return Ok(());
        }
        let mut prefs = self.prefs.clone();
        prefs.set_theme_mode(mode);
        prefs.persist()?;
        self.colors = apply(&mut prefs, w, cx);
        self.prefs = prefs;
        cx.notify();
        Ok(())
    }
}
