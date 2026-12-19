//! Shared palette, contrast validation and GPUI theme installation.
use super::*;
use anyhow::{Context as _, Result, ensure};
use gpui_component::Theme;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::System => ("System", "monitor"),
            Self::Light => ("Light", "sun"),
            Self::Dark => ("Dark", "moon"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeValues {
    pub accent: u32,
    pub background: u32,
    pub foreground: u32,
    pub contrast: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Themes {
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

fn luminance(Rgba { r, g, b, .. }: Rgba) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn ratio(a: Rgba, b: Rgba) -> f32 {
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
        ensure!(
            self.contrast <= 100
                && [self.background, self.foreground, self.accent]
                    .iter()
                    .all(|&v| v <= 0xffffff),
            "Invalid theme value."
        );
        let (bg, fg) = (rgb(self.background), rgb(self.foreground));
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

    pub fn fields(self) -> [String; 3] {
        [self.accent, self.background, self.foreground].map(|value| format!("#{value:06X}"))
    }

    pub fn share(self) -> String {
        format!("Skaf/1 {} {}", self.fields().join(" "), self.contrast)
    }

    pub fn import(text: &str, dark: bool) -> Result<Self> {
        let message = "Copy a Skaf theme before importing.";
        let mut parts = text.split_whitespace();
        ensure!(parts.next() == Some("Skaf/1"), message);
        let mut next = || parts.next().and_then(color::parse_hex).context(message);
        let values = Self {
            accent: next()?,
            background: next()?,
            foreground: next()?,
            contrast: parts.next().and_then(|n| n.parse().ok()).context(message)?,
        };
        ensure!(parts.next().is_none(), message);
        values.validate(dark)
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

#[derive(Clone, Copy)]
pub struct Colors {
    pub dark: bool,
    pub(crate) button_fg: Rgba,
    pub button_primary: Rgba,
    pub button_primary_fg: Rgba,
    pub bg: Rgba,
    pub footer: Rgba,
    pub primary: Rgba,
    pub ring: Rgba,
    pub soft: Rgba,
    pub canvas: Rgba,
    pub line: Rgba,
    pub fg: Rgba,
    pub muted: Rgba,
    pub hover: Rgba,
    pub accent: Rgba,
    pub file_icon: Rgba,
    pub tint: Rgba,
    pub danger: Rgba,
}

impl Colors {
    pub fn new(dark: bool) -> Self {
        let base = ThemeValues::base(dark);
        let c = |day, night| rgb(if dark { night } else { day });
        Self {
            dark,
            // The live shadcn Base UI examples use black for light-mode buttons.
            button_fg: c(0x000000, 0xfafafa),
            button_primary: rgb(base.accent),
            button_primary_fg: c(0xfafafa, 0x171717),
            // shadcn neutral tokens. The document canvas is the background,
            // tool surfaces use card colors, and selected tools use accent.
            bg: rgb(base.background),
            footer: c(0xf5f5f5, 0x262626),
            primary: c(0x171717, 0xe5e5e5),
            ring: c(0xa1a1a1, 0x737373),
            soft: c(0xfafafa, 0x171717),
            canvas: c(0xf2f2f2, 0x0a0a0a),
            line: c(0xe5e5e5, 0x303030),
            fg: rgb(base.foreground),
            muted: c(0x737373, 0xa1a1a1),
            hover: c(0xf5f5f5, 0x262626),
            accent: c(0x171717, 0xfafafa),
            file_icon: rgb(0xe05243),
            tint: c(0xe5e5e5, 0x343434),
            danger: c(0xe7000b, 0xff6467),
        }
    }
}

impl Global for Colors {}

pub fn set_theme(c: Colors, window: &mut Window, cx: &mut App) {
    let dark = c.dark;
    cx.set_global(c);
    cx.set_global(gpui_component::menu::MenuSurfaces {
        panel: |cx| {
            let c = palette(cx);
            // The menu insets its rows by 4 px. Nest the two contours.
            div()
                .id("menu-panel")
                .debug_selector(|| "menu-panel".into())
                .absolute()
                .inset_0()
                .squircle_frame(surface::CONTROL + px(4.), c.bg, c.line)
                .shadow_md()
                .into_any_element()
        },
        highlight: |color, selected| {
            if selected {
                div()
                    .id("menu-highlight")
                    .debug_selector(|| "menu-highlight".into())
                    .absolute()
                    .inset_0()
                    .squircle(surface::CONTROL, color)
                    .into_any_element()
            } else {
                // Searchable selects track pointer hover separately from keyboard selection.
                surface::face(transparent_black(), transparent_black())
                    .inset_0()
                    .hover(move |s| s.text_color(color))
                    .into_any_element()
            }
        },
    });
    let appearance = if dark {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    };
    Theme::change(appearance, Some(window), cx);
    Theme::update(cx, |theme| {
        let t = &mut theme.colors;
        t.background = c.bg.into();
        t.foreground = c.fg.into();
        t.border = c.line.into();
        t.input = if dark { rgb(0x3a3a3a) } else { c.line }.into();
        t.primary = c.primary.into();
        t.primary_foreground = if c.primary == c.button_primary {
            c.button_primary_fg
        } else {
            c.bg
        }
        .into();
        t.popover = c.bg.into();
        t.popover_foreground = c.fg.into();
        t.ring = c.ring.into();
        t.danger = c.danger.into();
        t.muted = c.footer.into();
        t.muted_foreground = c.muted.into();
        t.accent = c.hover.into();
        t.accent_foreground = c.accent.into();
        theme.radius = surface::CONTROL;
    });
}

pub fn palette(cx: &App) -> Colors {
    use gpui_component::ActiveTheme;
    cx.try_global::<Colors>()
        .copied()
        .unwrap_or_else(|| Colors::new(cx.theme().mode.is_dark()))
}

#[cfg(test)]
mod tests {
    use super::ThemeValues;

    #[test]
    fn themes_round_trip_and_reject_unreadable_or_malformed_values() {
        let light = ThemeValues {
            accent: 0x0285ff,
            background: 0xffffff,
            foreground: 0x0d0d0d,
            contrast: 45,
        };
        assert_eq!(ThemeValues::import(&light.share(), false).unwrap(), light);
        assert!(ThemeValues::import(&light.share(), true).is_err());
        assert!(ThemeValues::import("Skaf/1 #abc #fff #eee 50", false).is_err());
        assert!(ThemeValues::import("Skaf/1 #fff #fff #111 101", false).is_err());
        assert!(ThemeValues::import("Skaf/1 #oops #fff #111 50", false).is_err());
    }
}
