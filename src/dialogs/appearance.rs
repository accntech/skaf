//! Each color editor keeps incomplete values local until they are valid.
use super::*;
use crate::color::{color_number, hex_color};
use crate::preferences::theme::ThemeValues;
use gpui_component::slider::{Slider, SliderState};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    System,
    Light,
    Dark,
}

pub(super) struct Setup {
    mode: Mode,
    cards: [Card; 2],
}

struct Card {
    dark: bool,
    inputs: [Entity<InputState>; 3],
    contrast: Entity<SliderState>,
    copied: bool,
}

fn hex(value: u32) -> String {
    format!("#{value:06X}")
}

fn parse(text: &str) -> Option<u32> {
    hex_color(text).map(color_number)
}

impl ThemeValues {
    fn fields(self) -> [String; 3] {
        [self.accent, self.background, self.foreground].map(hex)
    }

    fn share(self) -> String {
        format!("BayaPDF/1 {} {}", self.fields().join(" "), self.contrast)
    }

    fn import(text: &str, dark: bool) -> Result<Self> {
        let message = "Copy a Baya PDF theme before importing.";
        let mut parts = text.split_whitespace();
        ensure!(parts.next() == Some("BayaPDF/1"), message);
        let mut next = || parts.next().and_then(parse).context(message);
        let values = Self {
            accent: next()?,
            background: next()?,
            foreground: next()?,
            contrast: parts.next().and_then(|n| n.parse().ok()).context(message)?,
        };
        ensure!(parts.next().is_none(), message);
        values.validate(dark)
    }
}

impl Setup {
    pub(super) fn new(prefs: &Preferences, w: &mut Window, cx: &mut Context<Editor>) -> Self {
        let mode = if prefs.follow_system {
            Mode::System
        } else if prefs.dark {
            Mode::Dark
        } else {
            Mode::Light
        };
        Self {
            mode,
            cards: [
                Card::new(false, prefs.themes.light, w, cx),
                Card::new(true, prefs.themes.dark, w, cx),
            ],
        }
    }

    pub(super) fn update(&self, prefs: &mut Preferences, cx: &App) {
        prefs.follow_system = self.mode == Mode::System;
        if !prefs.follow_system {
            prefs.dark = self.mode == Mode::Dark;
        }
        for (card, theme) in self
            .cards
            .iter()
            .zip([&mut prefs.themes.light, &mut prefs.themes.dark])
        {
            *theme = card.valid_values(*theme, cx);
        }
    }

    pub(super) fn view(
        &self,
        c: Colors,
        width: f32,
        prefs: &Preferences,
        cx: &Context<Editor>,
    ) -> Div {
        let stacked = width < 650.;
        let order = if stacked && prefs.dark {
            [1, 0]
        } else {
            [0, 1]
        };
        let themes = [prefs.themes.light, prefs.themes.dark];
        let modes = [
            (Mode::System, "System", "monitor"),
            (Mode::Light, "Light", "sun"),
            (Mode::Dark, "Dark", "moon"),
        ];
        let selector = row()
            .gap(px(4.))
            .children(modes.map(|(mode, label, symbol)| {
                ui::action_button(
                    SharedString::from(format!("theme-mode-{label}")),
                    label,
                    cx.listener(move |editor, _, w, cx| {
                        if let Some(setup) = editor
                            .dialog
                            .as_mut()
                            .and_then(|d| d.settings.as_mut().map(|s| &mut s.appearance))
                        {
                            setup.mode = mode;
                            editor.save_settings(w, cx);
                        }
                    }),
                )
                .selected(self.mode == mode)
                .h(px(32.))
                .px(px(9.))
                .gap(px(6.))
                .when(width >= 390., |b| b.child(icon(symbol, 15.)))
                .child(label)
            }));
        col()
            .gap(px(16.))
            .mt(px(16.))
            .flex_none()
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Theme"))
                    .child(selector),
            )
            .child(
                div()
                    .flex()
                    .when(stacked, |s| s.flex_col())
                    .gap(px(12.))
                    .children(
                        order.map(|index| self.cards[index].view(c, stacked, themes[index], cx)),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child("Use hex colors such as #0285FF. PDF pages keep their original colors."),
            )
    }
}

#[derive(Clone, Copy)]
enum Action {
    Reset,
    Copy,
    Import,
}

impl Card {
    fn new(dark: bool, values: ThemeValues, w: &mut Window, cx: &mut Context<Editor>) -> Self {
        let values = values
            .validate(dark)
            .unwrap_or_else(|_| ThemeValues::base(dark));
        let inputs = values.fields().map(|text| {
            let input = cx.new(|cx| InputState::new(w, cx).default_value(text));
            cx.subscribe_in(&input, w, move |editor, _, event, w, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => editor.save_settings(w, cx),
                InputEvent::Change => Self::changed(editor, dark, w, cx),
                _ => cx.notify(),
            })
            .detach();
            input
        });
        let contrast = cx.new(|_| SliderState::new().default_value(f32::from(values.contrast)));
        cx.subscribe_in(&contrast, w, move |editor, _, _, w, cx| {
            Self::changed(editor, dark, w, cx)
        })
        .detach();
        Self {
            dark,
            inputs,
            contrast,
            copied: false,
        }
    }

    fn changed(editor: &mut Editor, dark: bool, w: &mut Window, cx: &mut Context<Editor>) {
        if let Some(dialog) = &mut editor.dialog
            && let Some(setup) = dialog.settings.as_mut().map(|s| &mut s.appearance)
        {
            dialog.error = None;
            setup.cards[usize::from(dark)].copied = false;
            editor.schedule_settings(w, cx);
        }
    }

    fn valid_values(&self, previous: ThemeValues, cx: &App) -> ThemeValues {
        let read = |i: usize| parse(&self.inputs[i].read(cx).value());
        let mut next = ThemeValues {
            accent: read(0).unwrap_or(previous.accent),
            background: read(1).unwrap_or(previous.background),
            foreground: read(2).unwrap_or(previous.foreground),
            contrast: self.contrast.read(cx).value().start().round() as u8,
        };
        if next.validate(self.dark).is_err() {
            next.background = previous.background;
            next.foreground = previous.foreground;
        }
        next
    }

    fn values(&self, cx: &App) -> Result<ThemeValues> {
        let read = |i: usize| {
            parse(&self.inputs[i].read(cx).value())
                .context("Enter a three- or six-digit hex color.")
        };
        ThemeValues {
            accent: read(0)?,
            background: read(1)?,
            foreground: read(2)?,
            contrast: self.contrast.read(cx).value().start().round() as u8,
        }
        .validate(self.dark)
    }

    fn run(&mut self, action: Action, w: &mut Window, cx: &mut Context<Editor>) -> Result<()> {
        let values = match action {
            Action::Reset => ThemeValues::base(self.dark),
            Action::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.values(cx)?.share()));
                self.copied = true;
                return Ok(());
            }
            Action::Import => {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default();
                ThemeValues::import(&text, self.dark)?
            }
        };
        self.copied = false;
        for (input, value) in self.inputs.iter().zip(values.fields()) {
            input.update(cx, |field, cx| field.set_value(value, w, cx));
        }
        self.contrast
            .update(cx, |s, cx| s.set_value(f32::from(values.contrast), w, cx));
        Ok(())
    }

    fn view(&self, c: Colors, stacked: bool, previous: ThemeValues, cx: &Context<Editor>) -> Div {
        let dark = self.dark;
        let name = if dark { "Dark theme" } else { "Light theme" };
        let values = self.valid_values(previous, cx);
        let error = self.values(cx).err();
        let preview = values.colors(dark);
        let actions = [
            (Action::Import, "clipboard", "Import theme from clipboard"),
            (
                Action::Copy,
                if self.copied { "check" } else { "copy" },
                "Copy theme",
            ),
            (Action::Reset, "rotate-ccw", "Reset theme"),
        ];
        let header = row()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(spacer())
            .children(actions.map(|(action, symbol, label)| {
                let id = format!("{name}-{label}");
                ui::action_button(
                    SharedString::from(id),
                    format!("{name}, {label}"),
                    cx.listener(move |editor, _, w, cx| {
                        if let Some(dialog) = &mut editor.dialog
                            && let Some(setup) = dialog.settings.as_mut().map(|s| &mut s.appearance)
                        {
                            dialog.error = setup.cards[usize::from(dark)]
                                .run(action, w, cx)
                                .err()
                                .map(|e| e.to_string());
                            if dialog.error.is_none() && !matches!(action, Action::Copy) {
                                editor.save_settings(w, cx);
                            }
                            cx.notify();
                        }
                    }),
                )
                .size(px(28.))
                .child(icon(symbol, 15.))
                .tip(label)
            }));
        let sample = row()
            .h(px(72.))
            .flex_none()
            .px(px(12.))
            .gap(px(10.))
            .squircle_frame(px(8.), preview.bg, preview.line)
            .text_color(preview.fg)
            .child(icon("file-text", 20.).text_color(preview.accent))
            .child(
                col()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().child("Field notes.pdf"))
                    .child(
                        div()
                            .text_color(preview.muted)
                            .text_size(px(12.))
                            .child("Preview"),
                    ),
            )
            .child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .squircle(px(6.), rgb(values.accent))
                    .text_color(preview.button_primary_fg)
                    .child("PDF"),
            );
        let fields = ["Accent", "Background", "Foreground"]
            .into_iter()
            .zip(&self.inputs)
            .map(|(label, input)| {
                let value = parse(&input.read(cx).value());
                row()
                    .child(label)
                    .child(spacer())
                    .child(div().size(px(16.)).squircle_frame(
                        px(4.),
                        value.map(rgb).unwrap_or(c.danger),
                        c.line,
                    ))
                    .child(
                        ui::field(input, value.is_none(), |i| {
                            i.aria_label(format!("{name} {label}"))
                        })
                        .w(px(110.))
                        .mr(px(-6.)),
                    )
            });
        col()
            .min_w_0()
            .when(!stacked, |s| s.flex_1())
            .when(stacked, |s| s.flex_none())
            .p(px(12.))
            .squircle_frame(px(10.), c.bg, c.line)
            .child(header.mb(px(10.)))
            .child(sample.mb(px(8.)))
            .children(fields)
            .when_some(error, |s, err| {
                s.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.danger)
                        .child(err.to_string()),
                )
            })
            .child(
                row()
                    .h(px(36.))
                    .gap(px(10.))
                    .child("Contrast")
                    .child(div().min_w_0().flex_1().child(
                        Slider::new(&self.contrast).accessibility_label(format!("{name} contrast")),
                    ))
                    .child(self.contrast.read(cx).value().to_string()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Editor, Preferences, Root, ThemeValues};
    use crate::preferences::theme::Themes;
    use crate::{OpenSettings, ToggleTheme, menus};
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, rgb, size};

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
        assert!(ThemeValues::import("BayaPDF/1 #abc #fff #eee 50", false).is_err());
        assert!(ThemeValues::import("BayaPDF/1 #fff #fff #111 101", false).is_err());
        assert!(ThemeValues::import("BayaPDF/1 #oops #fff #111 50", false).is_err());
        let legacy: Preferences = serde_json::from_str(r#"{"dark":true,"recent":[]}"#).unwrap();
        assert!(legacy.dark && !legacy.follow_system);
        assert_eq!(legacy.themes, Themes::default());
    }

    #[gpui::test]
    fn appearance_dialog_auto_applies_valid_values_and_rejects_unreadable_pairs(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1000.), px(760.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
        let click = |view: &mut VisualTestContext, id: &'static str| {
            draw(view);
            let center = view.debug_bounds(id).unwrap().center();
            view.simulate_click(center, Default::default());
        };
        let set = |view: &mut VisualTestContext, card: usize, field: usize, value: &'static str| {
            view.update(|w, cx| {
                let input = editor
                    .read(cx)
                    .dialog
                    .as_ref()
                    .unwrap()
                    .settings
                    .as_ref()
                    .unwrap()
                    .appearance
                    .cards[card]
                    .inputs[field]
                    .clone();
                input.update(cx, |s, cx| s.set_value(value, w, cx));
            });
        };
        draw(&mut view);
        view.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-,"
        });
        click(&mut view, "section-Appearance");
        click(&mut view, "theme-mode-Dark");
        set(&mut view, 0, 0, "#0285FF");
        set(&mut view, 1, 1, "#202540");
        set(&mut view, 1, 2, "#222");
        view.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        view.run_until_parked();
        view.update(|_, cx| assert_ne!(editor.read(cx).colors().fg, rgb(0x222222)));
        set(&mut view, 1, 2, "#ffffff");
        click(&mut view, "close-settings");
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            assert_eq!(editor.colors().bg, rgb(0x202540));
            assert_eq!(editor.colors().fg, rgb(0xffffff));
            assert_eq!(editor.prefs.themes, Preferences::load().themes);
            assert!(!editor.dirty());
        });
        draw(&mut view);
        view.dispatch_action(ToggleTheme);
        view.update(|_, cx| assert_eq!(editor.read(cx).colors().button_primary, rgb(0x0285ff)));
        draw(&mut view);
        view.dispatch_action(OpenSettings);
        click(&mut view, "section-Appearance");
        click(&mut view, "Light theme-Copy theme");
        click(&mut view, "Light theme-Reset theme");
        click(&mut view, "Light theme-Import theme from clipboard");
        click(&mut view, "theme-mode-System");
        click(&mut view, "close-settings");
        let prefs = Preferences::load();
        assert!(prefs.follow_system);
        assert_eq!(prefs.themes.light.accent, 0x0285ff);
        draw(&mut view);
        view.dispatch_action(OpenSettings);
        view.simulate_resize(size(px(320.), px(400.)));
        set(&mut view, 0, 0, "#az");
        click(&mut view, "close-settings");
        view.update(|_, cx| assert_eq!(editor.read(cx).colors().button_primary, rgb(0x0285ff)));
    }
}
