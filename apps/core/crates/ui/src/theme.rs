//! Shared palette, contrast validation and GPUI theme installation.
use super::*;
use anyhow::{Context as _, Result, ensure};
use gpui_component::Theme;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const DEFAULT_FONT_FAMILY: &str = "Geist";

struct BundledFontFamilies(Vec<String>);

impl Global for BundledFontFamilies {}

pub fn system_font_names(cx: &App) -> Vec<String> {
    let mut names = cx.text_system().all_font_names();
    if let Some(bundled) = cx.try_global::<BundledFontFamilies>() {
        names.retain(|name| !bundled.0.contains(name));
    }
    names
}

pub(crate) fn register_fonts(cx: &mut App) {
    const FONTS: [&[u8]; 4] = [
        include_bytes!("../../../assets/fonts/Geist-Regular.ttf"),
        include_bytes!("../../../assets/fonts/Geist-Medium.ttf"),
        include_bytes!("../../../assets/fonts/Geist-SemiBold.ttf"),
        include_bytes!("../../../assets/fonts/Geist-Bold.ttf"),
    ];
    let text = cx.text_system();
    let installed = text.all_font_names();
    if let Err(error) = text.add_fonts(FONTS.map(Cow::Borrowed).to_vec()) {
        eprintln!("Could not load the bundled Geist font. {error}");
        return;
    }
    let mut bundled = text.all_font_names();
    bundled.retain(|name| installed.binary_search(name).is_err());
    cx.set_global(BundledFontFamilies(bundled));
}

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
    #[serde(default = "default_comment_accent")]
    pub comment_accent: u32,
    pub contrast: u8,
}

fn default_comment_accent() -> u32 {
    0xc4b5fd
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

pub fn contrast_ratio(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub(crate) fn contrast_foreground(background: Rgba) -> Rgba {
    rgb(if luminance(background) > 0.179 {
        0
    } else {
        0xffffff
    })
}

impl ThemeValues {
    pub fn base(dark: bool) -> Self {
        Self {
            accent: if dark { 0xe5e5e5 } else { 0x000000 },
            background: if dark { 0x171717 } else { 0xffffff },
            foreground: if dark { 0xfafafa } else { 0x0a0a0a },
            comment_accent: default_comment_accent(),
            contrast: 50,
        }
    }

    pub fn validate(self, dark: bool) -> Result<Self> {
        ensure!(
            self.contrast <= 100
                && [
                    self.background,
                    self.foreground,
                    self.accent,
                    self.comment_accent
                ]
                .iter()
                .all(|&v| v <= 0xffffff),
            "Invalid theme value."
        );
        let (bg, fg) = (rgb(self.background), rgb(self.foreground));
        ensure!(
            contrast_ratio(bg, fg) >= 4.5,
            "Choose more contrast between background and foreground (at least 4.5:1)."
        );
        ensure!(
            dark == (luminance(bg) < luminance(fg)),
            "Swap the foreground and background colors for this mode."
        );
        Ok(self)
    }

    pub fn fields(self) -> [String; 4] {
        [
            self.accent,
            self.background,
            self.foreground,
            self.comment_accent,
        ]
        .map(|value| format!("#{value:06X}"))
    }

    pub fn share(self) -> String {
        let [accent, background, foreground, comment] = self.fields();
        let contrast = self.contrast;
        if self.comment_accent == default_comment_accent() {
            format!("Skaf/1 {accent} {background} {foreground} {contrast}")
        } else {
            format!("Skaf/2 {accent} {background} {foreground} {comment} {contrast}")
        }
    }

    pub fn import(text: &str, dark: bool) -> Result<Self> {
        let message = "Copy a Skaf theme before importing.";
        let mut parts = text.split_whitespace();
        let custom_comment = match parts.next() {
            Some("Skaf/1") => false,
            Some("Skaf/2") => true,
            _ => anyhow::bail!(message),
        };
        let mut next = || parts.next().and_then(color::parse_hex).context(message);
        let values = Self {
            accent: next()?,
            background: next()?,
            foreground: next()?,
            comment_accent: if custom_comment {
                next()?
            } else {
                default_comment_accent()
            },
            contrast: parts.next().and_then(|n| n.parse().ok()).context(message)?,
        };
        ensure!(parts.next().is_none(), message);
        values.validate(dark)
    }

    pub fn colors(self, dark: bool) -> Colors {
        let mut c = Colors::new(dark);
        let base = Self::base(dark);
        if self.validate(dark).is_err() {
            return c;
        }
        c.comment_accent = rgb(self.comment_accent);
        if (Self {
            comment_accent: base.comment_accent,
            ..self
        }) == base
        {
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
            c.controls = ControlColors::new(bg, fg, c.line, dark, strength);
            c.muted = mix(0.54 + 0.40 * strength);
            if contrast_ratio(c.muted, bg) < 4.5 {
                c.muted = fg;
            }
        }
        // The chosen accent is exact on filled buttons. Adjust its text variant
        // independently so a pale accent never hides a selected tool's label.
        c.button_primary = accent;
        c.button_primary_fg = contrast_foreground(accent);
        c.tint = bg.blend(accent.alpha(0.08 + 0.12 * strength));
        c.accent = if contrast_ratio(accent, c.tint) >= 4.5 && contrast_ratio(accent, bg) >= 4.5 {
            accent
        } else {
            fg
        };
        c.primary = if contrast_ratio(accent, bg) >= 3. {
            accent
        } else {
            fg
        };
        c.ring = c.primary;
        c
    }
}

#[derive(Clone, Copy)]
pub struct ControlColors {
    pub background: Rgba,
    pub hover: Rgba,
    pub pressed: Rgba,
    pub border: Rgba,
}

impl ControlColors {
    fn new(bg: Rgba, fg: Rgba, line: Rgba, dark: bool, contrast: f32) -> Self {
        let mix = |amount| bg.blend(fg.alpha(amount));
        let visible_fill = |amount| {
            let fill = mix(amount);
            if contrast_ratio(fill, fg) >= 4.5 {
                fill
            } else {
                // Shade away from the text when the background is near the contrast limit.
                let opposite = rgb(if dark { 0 } else { 0xffffff });
                bg.blend(opposite.alpha(amount))
            }
        };
        let adjustment = (contrast - 0.5) * 0.06;
        Self {
            background: if dark {
                visible_fill(0.125 + adjustment)
            } else {
                bg
            },
            hover: visible_fill(if dark { 0.165 } else { 0.04 } + adjustment),
            pressed: visible_fill(if dark { 0.205 } else { 0.105 } + adjustment),
            border: if dark { mix(0.25 + adjustment) } else { line },
        }
    }
}

#[derive(Clone, Copy)]
pub struct Colors {
    pub dark: bool,
    pub(crate) button_fg: Rgba,
    pub button_primary: Rgba,
    pub button_primary_fg: Rgba,
    pub comment_accent: Rgba,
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
    pub controls: ControlColors,
}

impl Colors {
    pub fn new(dark: bool) -> Self {
        let base = ThemeValues::base(dark);
        let c = |day, night| rgb(if dark { night } else { day });
        let line = c(0xe5e5e5, 0x303030);
        Self {
            dark,
            // The live shadcn Base UI examples use black for light-mode buttons.
            button_fg: c(0x000000, 0xfafafa),
            button_primary: rgb(base.accent),
            button_primary_fg: c(0xfafafa, 0x171717),
            comment_accent: rgb(base.comment_accent),
            // shadcn neutral tokens. The document canvas is the background,
            // tool surfaces use card colors, and selected tools use accent.
            bg: rgb(base.background),
            footer: c(0xf5f5f5, 0x262626),
            primary: c(0x171717, 0xe5e5e5),
            ring: c(0xa1a1a1, 0x737373),
            soft: c(0xfafafa, 0x171717),
            canvas: c(0xf2f2f2, 0x0a0a0a),
            line,
            fg: rgb(base.foreground),
            muted: c(0x737373, 0xa1a1a1),
            hover: c(0xf5f5f5, 0x262626),
            accent: c(0x171717, 0xfafafa),
            file_icon: rgb(0xe05243),
            tint: c(0xe5e5e5, 0x343434),
            danger: c(0xe7000b, 0xff6467),
            controls: ControlColors::new(
                rgb(base.background),
                rgb(base.foreground),
                line,
                dark,
                0.5,
            ),
        }
    }

    pub fn comment_foreground(self) -> Rgba {
        contrast_foreground(self.comment_accent)
    }

    pub fn comment_ink(self, background: Rgba) -> Rgba {
        let foreground = contrast_foreground(background);
        (0..=20)
            .map(|step| {
                self.comment_accent
                    .blend(foreground.alpha(step as f32 * 0.05))
            })
            .find(|&ink| contrast_ratio(ink, background) >= 3.)
            .unwrap_or(foreground)
    }

    pub fn comment_tint(self) -> Rgba {
        let tint = self.bg.blend(self.comment_accent.alpha(0.14));
        if contrast_ratio(tint, self.fg) >= 4.5 {
            tint
        } else {
            self.bg
        }
    }
}

impl Global for Colors {}

pub fn set_theme(c: Colors, font_family: SharedString, window: &mut Window, cx: &mut App) {
    let dark = c.dark;
    cx.set_global(c);
    cx.set_global(gpui_component::menu::MenuSurfaces {
        choice_height: crate::choice::ROW_HEIGHT,
        choice_gap: crate::choice::GAP,
        choice_offset: crate::choice::OFFSET,
        selection: c.tint.into(),
        scrollbar: |bar, cx| {
            let c = palette(cx);
            // Keep the hit target wider than the thumb in the menu's 8 px gutter.
            bar.styles(|s| {
                s.track(|t| t.width(px(12.)))
                    .thumb(|t| t.width(px(3.)).inset(px(3.)).bg(c.fg.alpha(0.28)))
                    .thumb_hover(|t| t.width(px(5.)).bg(c.fg.alpha(0.46)))
                    .thumb_active(|t| t.width(px(5.)).bg(c.fg.alpha(0.60)))
            })
        },
        current: |cx| {
            div()
                .debug_selector(|| "menu-current".into())
                .absolute()
                .inset_0()
                .squircle(px(5.), palette(cx).tint.alpha(0.65))
                .into_any_element()
        },
        panel: |cx, choice| {
            let c = palette(cx);
            let raised =
                c.bg.blend(rgb(0xffffff).alpha(if c.dark { 0.04 } else { 0.55 }));
            let background = if contrast_ratio(raised, c.fg) >= 4.5 {
                raised
            } else {
                c.bg
            };
            let radius = if choice {
                px(8.)
            } else {
                surface::CONTROL + px(4.)
            };
            div()
                .id("menu-panel")
                .debug_selector(|| "menu-panel".into())
                .absolute()
                .inset_0()
                .squircle_frame(radius, background, c.line)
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
        t.input = c.controls.border.into();
        t.primary = c.primary.into();
        t.primary_foreground = if c.primary == c.button_primary {
            c.button_primary_fg
        } else {
            c.bg
        }
        .into();
        t.popover = c.bg.into();
        t.popover_foreground = c.fg.into();
        t.list_hover = c.hover.into();
        t.ring = c.ring.into();
        t.danger = c.danger.into();
        t.muted = c.footer.into();
        t.muted_foreground = c.muted.into();
        t.scrollbar = transparent_black();
        t.scrollbar_thumb = c.muted.into();
        t.scrollbar_thumb_hover = c.accent.into();
        t.accent = c.hover.into();
        t.accent_foreground = c.accent.into();
        if dark {
            t.switch_thumb = rgb(0x8c8c8c).into();
        }
        theme.radius = surface::CONTROL;
        theme.font_family = font_family;
        theme.input_surface = Some(gpui_component::InputSurface {
            background: c.controls.background.into(),
            hover: c.controls.hover.into(),
            pressed: c.controls.pressed.into(),
        });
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
    use super::{DEFAULT_FONT_FAMILY, ThemeValues, set_theme};
    use gpui::{
        Context, IntoElement, Modifiers, ParentElement, Render, Styled, Window, div, point, px, rgb,
    };
    use gpui_component::{list::ListItem, switch::Switch};

    #[gpui::test]
    fn dark_switch_thumb_contrasts_with_each_track(cx: &mut gpui::TestAppContext) {
        struct Switches;

        impl Render for Switches {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .child(Switch::new("off"))
                    .child(Switch::new("on").checked(true))
            }
        }

        cx.update(crate::init);
        let (_, view) = cx.add_window_view(|_, _| Switches);
        for (accent, checked_thumb) in [(0x479ef5, 0x000000), (0x687000, 0xffffff)] {
            let colors = ThemeValues {
                accent,
                ..ThemeValues::base(true)
            }
            .colors(true);
            view.update(|w, cx| {
                set_theme(colors, DEFAULT_FONT_FAMILY.into(), w, cx);
                w.draw(cx).clear(cx);
                for (track, thumb) in [(0x404040, 0x8c8c8c), (accent, checked_thumb)] {
                    assert!(super::contrast_ratio(rgb(track), rgb(thumb)) >= 3.);
                    for color in [track, thumb] {
                        assert!(
                            w.rendered_scene().quads.iter().any(|quad| {
                                quad.background.as_solid() == Some(rgb(color).into())
                            })
                        );
                    }
                }
            });
        }
    }

    #[gpui::test]
    fn list_hover_follows_theme_changes(cx: &mut gpui::TestAppContext) {
        struct Row;

        impl Render for Row {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                ListItem::new("option").w(px(200.)).h(px(24.))
            }
        }

        cx.update(crate::init);
        let (_, view) = cx.add_window_view(|_, _| Row);
        let pointer = point(px(100.), px(12.));
        view.simulate_mouse_move(pointer, None, Modifiers::default());
        for (dark, background) in [(true, 0x1e1e2e), (false, 0xeff1f5)] {
            let colors = ThemeValues {
                background,
                ..ThemeValues::base(dark)
            }
            .colors(dark);
            view.update(|w, cx| {
                set_theme(colors, DEFAULT_FONT_FAMILY.into(), w, cx);
                w.draw(cx).clear(cx);
                assert!(w.rendered_scene().quads.iter().any(|quad| {
                    quad.bounds.contains(&pointer.scale(w.scale_factor()))
                        && quad.background.as_solid() == Some(colors.hover.into())
                }));
            });
        }
    }

    #[test]
    fn themes_round_trip_and_reject_unreadable_or_malformed_values() {
        let light = ThemeValues {
            accent: 0x0285ff,
            background: 0xffffff,
            foreground: 0x0d0d0d,
            contrast: 45,
            ..ThemeValues::base(false)
        };
        assert!(light.share().starts_with("Skaf/1 "));
        assert_eq!(ThemeValues::import(&light.share(), false).unwrap(), light);
        let custom = ThemeValues {
            comment_accent: 0x8dd3bd,
            ..light
        };
        assert!(custom.share().starts_with("Skaf/2 "));
        assert_eq!(ThemeValues::import(&custom.share(), false).unwrap(), custom);
        assert!(ThemeValues::import("Skaf/2 #0285ff #fff #111 #oops 50", false).is_err());
        assert!(ThemeValues::import(&light.share(), true).is_err());
        assert!(ThemeValues::import("Skaf/1 #abc #fff #eee 50", false).is_err());
        assert!(ThemeValues::import("Skaf/1 #fff #fff #111 101", false).is_err());
        assert!(ThemeValues::import("Skaf/1 #oops #fff #111 50", false).is_err());
    }

    #[test]
    fn comment_accent_keeps_pale_colors_readable_without_changing_the_main_accent() {
        let base = ThemeValues::base(false);
        let colors = base.colors(false);
        assert_eq!(colors.comment_accent, rgb(0xc4b5fd));
        let paper = rgb(0xffffff);
        let ink = colors.comment_ink(paper);
        assert!(ink.b > ink.r && ink.r > ink.g);
        assert!(super::contrast_ratio(ink, paper) >= 3.);
        assert!(super::contrast_ratio(colors.comment_accent, colors.comment_foreground()) >= 4.5);
        let custom = ThemeValues {
            comment_accent: 0x8dd3bd,
            ..base
        }
        .colors(false);
        assert_eq!(custom.comment_accent, rgb(0x8dd3bd));
        assert_eq!(custom.tint, colors.tint);
        assert_eq!(custom.primary, colors.primary);
    }
}
