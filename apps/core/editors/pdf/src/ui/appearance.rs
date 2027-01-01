//! The native appearance and the editor palette must change together.
use super::*;
use ::ui::theme::set_theme;

pub(crate) fn apply(
    prefs: &Preferences,
    profile: ThemeProfile,
    window: &mut Window,
    cx: &mut App,
) -> Colors {
    let native = match profile.mode {
        ThemeMode::System => None,
        ThemeMode::Light => Some(WindowAppearance::Light),
        ThemeMode::Dark => Some(WindowAppearance::Dark),
    };
    cx.set_window_appearance(native);
    install(
        prefs,
        profile,
        is_dark(native.unwrap_or_else(|| cx.window_appearance())),
        window,
        cx,
    )
}

fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn install(
    prefs: &Preferences,
    profile: ThemeProfile,
    dark: bool,
    window: &mut Window,
    cx: &mut App,
) -> Colors {
    let values = if dark {
        profile.palettes.dark
    } else {
        profile.palettes.light
    };
    let mut colors = values.colors(dark);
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
    pub(crate) fn theme_format(&self) -> Option<FileFormat> {
        if self.combine_open() {
            Some(FileFormat::Pdf)
        } else {
            self.active_document().map(|tab| tab.format(self))
        }
    }

    pub(crate) fn apply_appearance(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let profile = self.prefs.theme(self.theme_format());
        self.colors = apply(&self.prefs, profile, w, cx);
        self.appearance_profile = profile;
    }

    pub(crate) fn sync_appearance(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.appearance_profile != self.prefs.theme(self.theme_format()) {
            self.apply_appearance(w, cx);
        }
    }

    pub(crate) fn system_appearance_changed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let profile = self.prefs.theme(self.theme_format());
        let dark = is_dark(cx.window_appearance());
        if profile == self.appearance_profile
            && profile.mode == ThemeMode::System
            && dark != self.colors.dark
        {
            self.colors = install(&self.prefs, profile, dark, w, cx);
            cx.notify();
        }
    }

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
        self.prefs = prefs;
        self.apply_appearance(w, cx);
        cx.notify();
        Ok(())
    }
}
