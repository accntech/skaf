//! Each color editor keeps incomplete values local until they are valid.
use super::*;
use crate::preferences::theme::{Themes, default_palettes};
use ::ui::chrome::ToolbarAlignment;
use ::ui::color::parse_hex;
use ::ui::theme::{DEFAULT_FONT_FAMILY, ThemeValues, system_font_names};
use desktop_shell::controls::font_family;
use gpui_component::slider::{Slider, SliderState};

pub(super) struct Setup {
    pub(super) format: Option<FileFormat>,
    mode: ThemeMode,
    toolbar_alignment: ToolbarAlignment,
    font_family: String,
    font_names: Vec<String>,
    font_picker: Option<font_family::Picker>,
    cards: [Card; 2],
}

struct Card {
    dark: bool,
    inputs: [Entity<InputState>; 4],
    contrast: Entity<SliderState>,
    copied: bool,
}

impl Setup {
    pub(super) fn new(
        prefs: &Preferences,
        format: Option<FileFormat>,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let mut font_names = system_font_names(cx);
        font_names.push(DEFAULT_FONT_FAMILY.into());
        let palettes = prefs.palettes(format);
        Self {
            format,
            mode: prefs.theme_mode(),
            toolbar_alignment: prefs.toolbar_alignment,
            font_family: prefs.font_family.clone(),
            font_names,
            font_picker: None,
            cards: [
                Card::new(false, palettes.light, w, cx),
                Card::new(true, palettes.dark, w, cx),
            ],
        }
    }

    pub(super) fn update(&self, prefs: &mut Preferences, cx: &App) {
        prefs.toolbar_alignment = self.toolbar_alignment;
        prefs.font_family.clone_from(&self.font_family);
        prefs.set_theme_mode(self.mode);
        let mut palettes = prefs.palettes(self.format);
        for (card, theme) in self
            .cards
            .iter()
            .zip([&mut palettes.light, &mut palettes.dark])
        {
            *theme = card.valid_values(*theme, cx);
        }
        prefs.set_palettes(self.format, palettes);
    }

    pub(super) fn reset(
        &mut self,
        defaults: &Preferences,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.toolbar_alignment = defaults.toolbar_alignment;
        self.font_family.clone_from(&defaults.font_family);
        self.mode = defaults.theme_mode();
        self.load_palettes(self.format, defaults.palettes(self.format), w, cx);
    }

    pub(super) fn load_palettes(
        &mut self,
        format: Option<FileFormat>,
        palettes: Themes,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.format = format;
        self.font_picker = None;
        self.cards = [
            Card::new(false, palettes.light, w, cx),
            Card::new(true, palettes.dark, w, cx),
        ];
    }

    fn editor_tabs(&self, c: Colors, w: &mut Window, cx: &mut Context<Editor>) -> impl IntoElement {
        let [pdf, docs, sheets, slides] = FileFormat::ALL.map(Some);
        let formats = [None, pdf, docs, sheets, slides];
        let selected = formats
            .iter()
            .position(|&format| format == self.format)
            .unwrap();
        let triggers = formats.map(|format| {
            let label = format.map_or("Home", FileFormat::name);
            ::ui::action_button(
                SharedString::from(format!("theme-editor-{label}")),
                label,
                cx.listener(move |editor, _, w, cx| editor.select_theme_editor(format, w, cx)),
            )
            .px(px(4.))
            .child(label)
        });
        ::ui::tabs::segmented(
            ("editor-theme-tabs", 0),
            "Editor theme",
            selected,
            triggers,
            c,
            w,
            cx,
        )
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
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Div {
        let stacked = width < 650.;
        let palettes = prefs.palettes(self.format);
        let order = if stacked && c.dark {
            [1, 0]
        } else {
            [0, 1]
        };
        let themes = [palettes.light, palettes.dark];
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
            .gap(px(12.))
            .mt(px(16.))
            .flex_none()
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
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("App mode"))
                    .child(selector),
            )
            .child(self.editor_tabs(c, w, cx))
            .child(
                col()
                    .id("editor-theme-panel")
                    .role(Role::TabPanel)
                    .aria_label(self.format.map_or("Home", FileFormat::name))
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .when(stacked, |s| s.flex_col())
                            .gap(px(12.))
                            .children(order.map(|index| {
                                self.cards[index].view(c, stacked, themes[index], self.format, cx)
                            })),
                    )
                    .child(div().text_size(px(12.)).text_color(c.muted).child(
                        "Use hex colors such as #0285FF. Documents keep their original colors.",
                    )),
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
            comment_accent: read(3).unwrap_or(previous.comment_accent),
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
            comment_accent: read(3)?,
            contrast: self.contrast.read(cx).value().start().round() as u8,
        }
        .validate(self.dark)
    }

    fn run(
        &mut self,
        action: Action,
        format: Option<FileFormat>,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Result<()> {
        let values = match action {
            Action::Reset => {
                let palettes = default_palettes(format);
                if self.dark {
                    palettes.dark
                } else {
                    palettes.light
                }
            }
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

    fn view(
        &self,
        c: Colors,
        stacked: bool,
        previous: ThemeValues,
        format: Option<FileFormat>,
        cx: &Context<Editor>,
    ) -> Div {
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
            (Action::Reset, "restart", "Reset theme"),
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
                                .run(action, setup.format, w, cx)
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
        let (sample_name, badge) = match format {
            None => ("Recent files", "Home"),
            Some(FileFormat::Pdf) => ("Field notes.pdf", "PDF"),
            Some(FileFormat::Docs) => ("Field notes.docx", "Docs"),
            Some(FileFormat::Sheets) => ("Inventory.xlsx", "Sheets"),
            Some(FileFormat::Slides) => ("Field report.pptx", "Slides"),
        };
        let symbol = format.map_or("home", FileFormat::symbol);
        let sample = row()
            .h(px(72.))
            .flex_none()
            .px(px(12.))
            .gap(px(10.))
            .squircle_frame(px(8.), preview.bg, preview.line)
            .text_color(preview.fg)
            .child(icon(symbol, 20.).text_color(preview.accent))
            .child(
                col()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().child(sample_name))
                    .child(
                        div()
                            .text_color(preview.muted)
                            .text_size(px(12.))
                            .child("Preview"),
                    ),
            )
            .child(
                row()
                    .size(px(27.))
                    .flex_none()
                    .justify_center()
                    .squircle(px(6.), preview.comment_accent)
                    .child(icon("message-square", 15.).text_color(preview.comment_foreground())),
            )
            .child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .squircle(px(6.), rgb(values.accent))
                    .text_color(preview.button_primary_fg)
                    .child(badge),
            );
        let fields = ["Accent", "Background", "Foreground", "Comment accent"]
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
    use super::{
        DEFAULT_FONT_FAMILY, Editor, Preferences, Root, ToolbarAlignment, default_palettes,
    };
    use crate::preferences::theme::{ThemeMode, Themes};
    use crate::{Command, FileFormat, OpenSettings, ToggleTheme, menus};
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
    fn editor_palettes_follow_mixed_tabs_in_the_global_mode(cx: &mut TestAppContext) {
        let capture_dir =
            std::env::var_os("SKAF_EDITOR_THEME_SCREENSHOTS").map(std::path::PathBuf::from);
        let headless = capture_dir.as_ref().map(|_| {
            gpui::HeadlessAppContext::with_platform(
                gpui_platform::current_text_system(),
                std::sync::Arc::new(::ui::SolarIcons),
                gpui_platform::current_headless_renderer,
            )
        });
        let mut capture_cx = headless.as_ref().map(|headless| {
            // The headless app provides the renderer; the visual test context drives the clicks.
            let mut cx = TestAppContext::single();
            cx.app = headless.app.clone();
            cx.background_executor = headless.background_executor().clone();
            cx.foreground_executor = headless.foreground_executor().clone();
            cx
        });
        let cx = capture_cx.as_mut().unwrap_or(cx);
        cx.update(|cx| {
            ::ui::init(cx);
            menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1160.), px(865.)), |w, cx| {
            let prefs = Preferences {
                follow_system: false,
                ..Preferences::default()
            };
            let view = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let capture = |view: &mut VisualTestContext, name| {
            if let Some(dir) = &capture_dir {
                view.run_until_parked();
                view.update(|w, cx| {
                    w.draw(cx).clear(cx);
                    w.render_to_image().unwrap().save(dir.join(name)).unwrap();
                });
            }
        };
        let click = |view: &mut VisualTestContext, id: &'static str| {
            view.update(|w, cx| w.draw(cx).clear(cx));
            let center = view.debug_bounds(id).unwrap().center();
            view.simulate_click(center, Default::default());
        };
        let send = |view: &mut VisualTestContext, command| {
            view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        };
        let select_appearance = |view: &mut VisualTestContext| {
            view.update(|w, cx| w.draw(cx).clear(cx));
            view.dispatch_action(OpenSettings);
            click(view, "section-Appearance");
        };
        let selected_editor = |view: &mut VisualTestContext| {
            view.update(|_, cx| {
                editor
                    .read(cx)
                    .dialog
                    .as_ref()
                    .unwrap()
                    .body
                    .settings()
                    .unwrap()
                    .appearance
                    .format
            })
        };
        let assert_colors = |view: &mut VisualTestContext, dark, accent| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let colors = editor.read(cx).colors();
                assert_eq!(colors.dark, dark);
                assert_eq!(colors.button_primary, rgb(accent));
                assert_eq!(::ui::theme::palette(cx).button_primary, rgb(accent));
                assert_eq!(cx.theme().mode.is_dark(), dark);
            });
        };
        let edit_color =
            |view: &mut VisualTestContext, dark: bool, field: usize, color: &'static str| {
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
                        .cards[usize::from(dark)]
                    .inputs[field]
                        .clone();
                    input.update(cx, |input, cx| input.set_value(color, w, cx));
                });
            };

        view.simulate_accessibility_activation();
        select_appearance(&mut view);
        assert_eq!(selected_editor(&mut view), Some(FileFormat::Pdf));
        let tabs = view.debug_bounds("editor-theme-tabs").unwrap();
        assert!(tabs.top() >= view.debug_bounds("theme-mode-Light").unwrap().bottom());
        assert!(tabs.bottom() <= view.debug_bounds("Light theme-Reset theme").unwrap().top());
        view.update(|w, _| {
            let tree: serde_json::Value =
                serde_json::from_str(&w.debug_a11y_tree_json().unwrap()).unwrap();
            let nodes = tree["nodes"].as_object().unwrap();
            assert!(nodes.values().any(|node| {
                node["aria"]["role"] == "TabList" && node["aria"]["label"] == "Editor theme"
            }));
            assert!(nodes.values().any(|node| {
                node["aria"]["role"] == "Tab"
                    && node["aria"]["label"] == "PDF"
                    && node["aria"]["selected"] == true
            }));
            for label in ["Light theme Comment accent", "Dark theme Comment accent"] {
                assert!(nodes.values().any(|node| node["aria"]["label"] == label));
            }
        });
        capture(&mut view, "00-pdf-defaults.png");
        edit_color(&mut view, false, 0, "#2563CE");
        edit_color(&mut view, true, 0, "#A6DFBC");
        edit_color(&mut view, false, 3, "#BBA6ED");
        edit_color(&mut view, true, 3, "#A2D9CE");
        capture(&mut view, "01-pdf-settings.png");
        // Switching before the debounce expires saves both palette edits to PDF.
        click(&mut view, "theme-editor-Docs");
        click(&mut view, "theme-mode-Dark");
        assert_colors(&mut view, true, 0xa6dfbc);
        edit_color(&mut view, true, 0, "#97BCFE");
        capture(&mut view, "02-docs-settings.png");
        click(&mut view, "theme-editor-Slides");
        view.update(|_, cx| {
            let appearance = &editor
                .read(cx)
                .dialog
                .as_ref()
                .unwrap()
                .body
                .settings()
                .unwrap()
                .appearance;
            assert_eq!(appearance.mode, ThemeMode::Dark);
        });
        edit_color(&mut view, true, 0, "#FFAC6B");
        click(&mut view, "close-settings");
        assert_colors(&mut view, true, 0xa6dfbc);
        view.update(|_, cx| {
            assert_eq!(editor.read(cx).colors().comment_accent, rgb(0xa2d9ce));
            assert_eq!(::ui::theme::palette(cx).comment_accent, rgb(0xa2d9ce));
        });
        assert_eq!(
            Preferences::load()
                .palettes(Some(FileFormat::Pdf))
                .dark
                .comment_accent,
            0xa2d9ce
        );
        capture(&mut view, "03-pdf-dark.png");

        send(&mut view, Command::New(FileFormat::Docs));
        assert_colors(&mut view, true, 0x97bcfe);
        send(&mut view, Command::New(FileFormat::Sheets));
        assert_colors(&mut view, true, 0xabe0c1);
        send(&mut view, Command::New(FileFormat::Slides));
        assert_colors(&mut view, true, 0xffac6b);
        click(&mut view, "pdf-document-1");
        assert_colors(&mut view, true, 0xa6dfbc);
        click(&mut view, "word-document-1");
        assert_colors(&mut view, true, 0x97bcfe);
        capture(&mut view, "04-docs-tab-dark.png");

        select_appearance(&mut view);
        assert_eq!(selected_editor(&mut view), Some(FileFormat::Docs));
        click(&mut view, "theme-editor-PDF");
        click(&mut view, "Dark theme-Reset theme");
        let pdf = Preferences::load().palettes(Some(FileFormat::Pdf));
        assert_eq!(pdf.dark, default_palettes(Some(FileFormat::Pdf)).dark);
        assert_eq!(pdf.light.accent, 0x2563ce);
        assert_eq!(pdf.light.comment_accent, 0xbba6ed);
        click(&mut view, "theme-editor-Slides");
        click(&mut view, "reset-section");
        click(&mut view, "reset-section");
        click(&mut view, "close-settings");
        let saved = Preferences::load();
        assert_eq!(saved.theme_mode(), ThemeMode::System);
        assert_eq!(
            saved.palettes(Some(FileFormat::Slides)),
            default_palettes(Some(FileFormat::Slides))
        );
        assert_eq!(saved.palettes(Some(FileFormat::Docs)).dark.accent, 0x97bcfe);
        assert_eq!(saved.palettes(Some(FileFormat::Pdf)).light.accent, 0x2563ce);
        click(&mut view, "theme");
        assert_eq!(Preferences::load().theme_mode(), ThemeMode::Light);
        assert_colors(&mut view, false, 0x555ca8);
        click(&mut view, "pdf-document-1");
        assert_colors(&mut view, false, 0x2563ce);
        capture(&mut view, "05-pdf-tab-light.png");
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
