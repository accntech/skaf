//! The native appearance and the editor palette must change together.
use super::*;
use ::ui::theme::set_theme;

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
        colors.controls.border = colors.line;
        colors.ring = colors.fg;
    }
    set_theme(colors, prefs.font_family.clone().into(), window, cx);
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
