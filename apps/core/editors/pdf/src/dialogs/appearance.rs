//! Each color editor keeps incomplete values local until they are valid.
use super::*;
use ::ui::chrome::ToolbarAlignment;
use ::ui::color::parse_hex;
use ::ui::theme::{DEFAULT_FONT_FAMILY, ThemeValues, system_font_names};
use desktop_shell::controls::font_family;
use gpui_component::slider::{Slider, SliderState};

pub(super) struct Setup {
    mode: ThemeMode,
    toolbar_alignment: ToolbarAlignment,
    font_family: String,
    font_names: Vec<String>,
    font_picker: Option<font_family::Picker>,
    cards: [Card; 2],
}

struct Card {
    dark: bool,
    inputs: [Entity<InputState>; 3],
    contrast: Entity<SliderState>,
    copied: bool,
}

impl Setup {
    pub(super) fn new(prefs: &Preferences, w: &mut Window, cx: &mut Context<Editor>) -> Self {
        let mut font_names = system_font_names(cx);
        font_names.push(DEFAULT_FONT_FAMILY.into());
        Self {
            mode: prefs.theme_mode(),
            toolbar_alignment: prefs.toolbar_alignment,
            font_family: prefs.font_family.clone(),
            font_names,
            font_picker: None,
            cards: [
                Card::new(false, prefs.themes.light, w, cx),
                Card::new(true, prefs.themes.dark, w, cx),
            ],
        }
    }

    pub(super) fn update(&self, prefs: &mut Preferences, cx: &App) {
        prefs.set_theme_mode(self.mode);
        prefs.toolbar_alignment = self.toolbar_alignment;
        prefs.font_family.clone_from(&self.font_family);
        for (card, theme) in self
            .cards
            .iter()
            .zip([&mut prefs.themes.light, &mut prefs.themes.dark])
        {
            *theme = card.valid_values(*theme, cx);
        }
    }

    pub(super) fn dismiss_font_picker(&mut self) {
        self.font_picker = None;
    }

    fn font_control(&self, width: Pixels, cx: &Context<Editor>) -> impl IntoElement {
        let trigger = ::ui::chrome::toolbar_dropdown(
            "app-font",
            "App font",
            self.font_family.clone(),
            width,
            true,
        )
        .text_size(px(13.));
        font_family::popover("app-font-picker", trigger, self.font_picker.as_ref(), cx)
            .on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
                let Some(setup) = editor.dialog.as_mut().and_then(|d| d.body.settings_mut()) else {
                    return;
                };
                let appearance = &mut setup.appearance;
                if *open {
                    let picker = font_family::picker_from_families(
                        "app-font".into(),
                        appearance.font_family.clone(),
                        false,
                        font_family::PickerLayout {
                            width,
                            header_height: px(0.),
                            height: font_family::picker_height,
                        },
                        appearance.font_names.clone(),
                        w,
                        cx,
                    );
                    cx.subscribe_in(&picker, w, Self::select_font).detach();
                    w.focus(&picker.focus_handle(cx), cx);
                    appearance.font_picker = Some(picker);
                } else {
                    appearance.dismiss_font_picker();
                }
                cx.notify();
            }))
    }

    fn select_font(
        editor: &mut Editor,
        picker: &font_family::Picker,
        family: &SharedString,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        let Some(setup) = editor.dialog.as_mut().and_then(|d| d.body.settings_mut()) else {
            return;
        };
        let appearance = &mut setup.appearance;
        if appearance.font_picker.as_ref() == Some(picker) {
            appearance.dismiss_font_picker();
            appearance.font_family = family.to_string();
            editor.save_settings(w, cx);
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
        let selector = row().gap(px(4.)).children(ThemeMode::ALL.map(|mode| {
            let (label, symbol) = mode.presentation();
            ::ui::action_button(
                SharedString::from(format!("theme-mode-{label}")),
                label,
                cx.listener(move |editor, _, w, cx| {
                    if let Some(setup) = editor
                        .dialog
                        .as_mut()
                        .and_then(|d| d.body.settings_mut().map(|s| &mut s.appearance))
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
        let alignment_selector =
            row()
                .gap(px(4.))
                .children(ToolbarAlignment::ALL.map(|alignment| {
                    let (label, symbol) = alignment.presentation();
                    ::ui::action_button(
                        SharedString::from(format!("toolbar-alignment-{label}")),
                        label,
                        cx.listener(move |editor, _, w, cx| {
                            if let Some(setup) = editor
                                .dialog
                                .as_mut()
                                .and_then(|d| d.body.settings_mut().map(|s| &mut s.appearance))
                            {
                                setup.toolbar_alignment = alignment;
                                editor.save_settings(w, cx);
                            }
                        }),
                    )
                    .selected(self.toolbar_alignment == alignment)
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
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Toolbar alignment"),
                    )
                    .child(alignment_selector),
            )
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("App font"))
                    .child(self.font_control(px(width.min(220.)), cx)),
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
        if let Some(dialog) = editor.dialog.as_mut()
            && let Some(setup) = dialog.body.settings_mut().map(|s| &mut s.appearance)
        {
            dialog.error = None;
            setup.cards[usize::from(dark)].copied = false;
            editor.schedule_settings(w, cx);
        }
    }

    fn valid_values(&self, previous: ThemeValues, cx: &App) -> ThemeValues {
        let read = |i: usize| parse_hex(&self.inputs[i].read(cx).value());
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
            parse_hex(&self.inputs[i].read(cx).value())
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
            (Action::Reset, "reset", "Reset theme"),
        ];
        let header = row()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(spacer())
            .children(actions.map(|(action, symbol, label)| {
                let id = format!("{name}-{label}");
                ::ui::action_button(
                    SharedString::from(id),
                    format!("{name}, {label}"),
                    cx.listener(move |editor, _, w, cx| {
                        if let Some(dialog) = editor.dialog.as_mut()
                            && let Some(setup) =
                                dialog.body.settings_mut().map(|s| &mut s.appearance)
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
                let value = parse_hex(&input.read(cx).value());
                row()
                    .child(label)
                    .child(spacer())
                    .child(div().size(px(16.)).squircle_frame(
                        px(4.),
                        value.map(rgb).unwrap_or(c.danger),
                        c.line,
                    ))
                    .child(
                        ::ui::field(input, value.is_none(), |i| {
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
    use super::{DEFAULT_FONT_FAMILY, Editor, Preferences, Root, ToolbarAlignment};
    use crate::preferences::theme::Themes;
    use crate::{OpenSettings, ToggleTheme, menus};
    use ::ui::Colors;
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, rgb, size};
    use gpui_component::ActiveTheme as _;

    #[test]
    fn legacy_preferences_use_default_themes() {
        let legacy: Preferences = serde_json::from_str(r#"{"dark":true,"recent":[]}"#).unwrap();
        assert!(legacy.dark && !legacy.follow_system);
        assert_eq!(legacy.themes, Themes::default());
        assert_eq!(legacy.font_family, DEFAULT_FONT_FAMILY);
        assert_eq!(legacy.toolbar_alignment, ToolbarAlignment::Left);
    }

    #[gpui::test]
    fn toolbar_alignment_setting_persists_applies_and_resets(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ::ui::init(cx);
            menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(1000.), px(760.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let click = |view: &mut VisualTestContext, id: &'static str| {
            view.update(|w, cx| w.draw(cx).clear(cx));
            let center = view.debug_bounds(id).unwrap().center();
            view.simulate_click(center, Default::default());
        };
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert_eq!(::ui::chrome::toolbar_alignment(cx), ToolbarAlignment::Left);
        });
        view.dispatch_action(OpenSettings);
        click(&mut view, "section-Appearance");
        for (id, expected) in [
            ("toolbar-alignment-Center", ToolbarAlignment::Center),
            ("toolbar-alignment-Right", ToolbarAlignment::Right),
            ("toolbar-alignment-Left", ToolbarAlignment::Left),
            ("toolbar-alignment-Center", ToolbarAlignment::Center),
        ] {
            click(&mut view, id);
            view.update(|_, cx| assert_eq!(::ui::chrome::toolbar_alignment(cx), expected));
            assert_eq!(Preferences::load().toolbar_alignment, expected);
        }
        click(&mut view, "reset-section");
        click(&mut view, "reset-section");
        view.update(|_, cx| {
            assert_eq!(::ui::chrome::toolbar_alignment(cx), ToolbarAlignment::Left)
        });
        assert_eq!(
            Preferences::load().toolbar_alignment,
            ToolbarAlignment::Left
        );
    }

    #[gpui::test]
    fn app_font_picker_searches_applies_and_resets(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ::ui::init(cx);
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
        let click = |view: &mut VisualTestContext, id: &'static str| {
            view.update(|w, cx| w.draw(cx).clear(cx));
            let center = view.debug_bounds(id).unwrap().center();
            view.simulate_click(center, Default::default());
        };
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.dispatch_action(OpenSettings);
        click(&mut view, "section-Appearance");
        view.update(|w, cx| {
            assert_eq!(cx.theme().font_family, DEFAULT_FONT_FAMILY);
            // Test platforms need not have any installed font families.
            editor.update(cx, |editor, _| {
                editor
                    .dialog
                    .as_mut()
                    .unwrap()
                    .body
                    .settings_mut()
                    .unwrap()
                    .appearance
                    .font_names
                    .push("Arial".into());
            });
            w.draw(cx).clear(cx);
        });
        click(&mut view, "app-font");
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("app-font-check").is_some());
        view.simulate_input("no matching family");
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("app-font-empty").is_some());
        view.simulate_keystrokes("enter escape");
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("app-font-list").is_none());
        assert!(view.debug_bounds("app-font").is_some());
        click(&mut view, "app-font");
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_input("Arial");
        view.update(|_, cx| assert_eq!(cx.theme().font_family, DEFAULT_FONT_FAMILY));
        view.simulate_keystrokes("enter");
        view.update(|w, cx| {
            assert_eq!(cx.theme().font_family, "Arial");
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("app-font-list").is_none());
        assert_eq!(Preferences::load().font_family, "Arial");
        click(&mut view, "app-font");
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("app-font-check").is_some());
        view.simulate_input("Geist");
        click(&mut view, "app-font-option-0");
        assert_eq!(Preferences::load().font_family, DEFAULT_FONT_FAMILY);
        click(&mut view, "app-font");
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_input("Arial");
        click(&mut view, "app-font-option-0");
        click(&mut view, "theme-mode-Dark");
        view.update(|_, cx| assert_eq!(cx.theme().font_family, "Arial"));
        click(&mut view, "reset-section");
        click(&mut view, "reset-section");
        view.update(|_, cx| assert_eq!(cx.theme().font_family, DEFAULT_FONT_FAMILY));
        assert_eq!(Preferences::load().font_family, DEFAULT_FONT_FAMILY);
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
                    .body
                    .settings()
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
            let controls = editor.colors().controls;
            assert_ne!(controls.background, Colors::new(true).controls.background);
            assert_eq!(cx.theme().input_background(), controls.background.into());
            assert_eq!(
                cx.theme().input_surface.unwrap().hover,
                controls.hover.into()
            );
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
