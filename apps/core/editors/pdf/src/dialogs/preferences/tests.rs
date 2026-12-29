use super::{Editor, Form, Preferences, Root};
use gpui::{AppContext as _, Entity, VisualTestContext, px, size};
use skaf_docs_ui::extensions::WordEditorExt;
use std::{sync::Arc, time::Duration};

fn workspace(cx: &mut gpui::TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1040.), px(740.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    (editor, view)
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    view.update(|w, cx| w.draw(cx).clear(cx));
    let center = view.debug_bounds(id).unwrap().center();
    view.simulate_click(center, Default::default());
}

#[gpui::test]
fn autocorrect_setting_applies_to_open_and_new_docs(cx: &mut gpui::TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let add_doc = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.add_word(Default::default(), skaf_docs::doc::Document::new(), w, cx);
            });
        });
    };
    let assert_tabs = |view: &mut VisualTestContext, count, enabled| {
        view.update(|_, cx| {
            let tabs = &editor.read(cx).workspace.secondary;
            assert_eq!(tabs.len(), count);
            for (_, tab) in tabs.iter() {
                let options = &tab.session().prefs.autocorrect;
                assert_eq!(options.replace_text, enabled);
                assert_eq!(options.bullets, enabled);
                assert_eq!(options.numbering, enabled);
            }
        });
    };
    let toggle = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.show(Form::Settings(super::Editing), w, cx);
            });
        });
        click(view, "Auto correct");
    };
    add_doc(&mut view);
    toggle(&mut view);
    assert!(!Preferences::load().editing.autocorrect);
    assert_tabs(&mut view, 1, false);
    click(&mut view, "close-settings");
    add_doc(&mut view);
    assert_tabs(&mut view, 2, false);

    toggle(&mut view);
    assert!(Preferences::load().editing.autocorrect);
    assert_tabs(&mut view, 2, true);
}

#[gpui::test]
fn autocorrect_setting_applies_to_pdf_prose(cx: &mut gpui::TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let check = |view: &mut VisualTestContext, form, expected| {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.show(form, w, cx));
            w.draw(cx).clear(cx);
        });
        view.simulate_input("teh");
        view.simulate_input(" ");
        view.update(|_, cx| {
            let dialog = editor.read(cx).dialog.as_ref().unwrap();
            assert_eq!(dialog.input.as_ref().unwrap().read(cx).value(), expected);
        });
    };
    check(&mut view, Form::EditNote(0, 0, String::new()), "the ");
    check(&mut view, Form::QrCode, "teh ");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.show(Form::Settings(super::Editing), w, cx));
    });
    click(&mut view, "Auto correct");
    check(&mut view, Form::EditNote(0, 0, String::new()), "teh ");
}

#[gpui::test]
fn about_opens_settings_and_reuses_the_current_draft(cx: &mut gpui::TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let assert_about = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let dialog = editor.read(cx).dialog.as_ref().unwrap();
            let setup = dialog.body.settings().unwrap();
            assert_eq!(setup.section, super::About);
            assert!(setup.nav_focus.is_focused(w));
        });
        assert!(view.debug_bounds("reset-section").is_none());
        assert!(view.debug_bounds("close-settings").is_some());
    };

    view.dispatch_action(crate::About);
    assert_about(&mut view);
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert!(editor.read(cx).dialog.is_none());
    });
    view.dispatch_action(crate::OpenSettings);
    click(&mut view, "section-About");
    assert_about(&mut view);
    click(&mut view, "section-Saving");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let dialog = editor.read(cx).dialog.as_ref().unwrap();
        let dpi = dialog.body.settings().unwrap().dpi.clone();
        dpi.update(cx, |input, cx| {
            input.set_value("0", w, cx);
            input.focus(w, cx);
        });
        w.draw(cx).clear(cx);
        assert!(w.is_action_available(&crate::About, cx));
    });
    view.dispatch_action(crate::About);
    assert_about(&mut view);
    click(&mut view, "section-Saving");
    view.update(|_, cx| {
        let dialog = editor.read(cx).dialog.as_ref().unwrap();
        assert_eq!(dialog.body.settings().unwrap().dpi.read(cx).value(), "0");
    });
}

#[gpui::test]
fn settings_controls_use_contours_and_save_valid_changes(cx: &mut gpui::TestAppContext) {
    let (editor, mut view) = workspace(cx);
    view.dispatch_action(crate::OpenSettings);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let button = view.debug_bounds("Paper size").unwrap();
    view.update(|w, _| {
        let expected = button.scale(w.scale_factor());
        assert!(
            crate::ui::test_support::painted(w)
                .any(|(paint, curves)| paint.bounds == expected && curves.len() >= 32),
            "paper menu must use the shared continuous contour"
        );
    });
    click(&mut view, "Paper size");
    view.simulate_keystrokes("down");
    crate::ui::test_support::assert_menu_contours(&mut view);
    view.simulate_keystrokes("down enter");
    assert_eq!(Preferences::load().editing.paper, super::Paper::LongBond);
    click(&mut view, "section-Saving");
    let (dpi, canvas) = view.update(|_, cx| {
        let setup = editor
            .read(cx)
            .dialog
            .as_ref()
            .unwrap()
            .body
            .settings()
            .unwrap();
        (setup.dpi.clone(), setup.canvas.clone())
    });
    view.update(|w, cx| {
        canvas.update(cx, |s, cx| s.set_value("#oops", w, cx));
        dpi.update(cx, |s, cx| {
            s.focus(w, cx);
            s.select_all(w, cx);
        });
        w.draw(cx).clear(cx);
    });
    view.simulate_input("300");
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(450));
    view.run_until_parked();
    let saved = Preferences::load();
    assert_eq!(saved.saving.dpi, 300);
    assert_eq!(saved.canvas_color, None);
    view.update(|w, cx| dpi.update(cx, |s, cx| s.set_value("0", w, cx)));
    view.simulate_resize(size(px(360.), px(640.)));
    click(&mut view, "settings-sections");
    view.simulate_keystrokes("down");
    crate::ui::test_support::assert_menu_contours(&mut view);
    view.simulate_keystrokes("down enter");
    view.update(|_, cx| {
        let setup = editor
            .read(cx)
            .dialog
            .as_ref()
            .unwrap()
            .body
            .settings()
            .unwrap();
        assert_eq!(setup.section, super::Appearance);
    });
    click(&mut view, "close-settings");
    assert_eq!(Preferences::load().saving.dpi, 300);
}

#[gpui::test]
fn delayed_settings_write_is_published_only_after_a_successful_retry(
    cx: &mut gpui::TestAppContext,
) {
    use std::fs;

    let (editor, mut view) = workspace(cx);
    view.dispatch_action(crate::OpenSettings);
    click(&mut view, "section-Saving");
    let (dpi, before) = view.update(|w, cx| {
        let e = editor.read(cx);
        e.prefs.persist().unwrap();
        let input = e
            .dialog
            .as_ref()
            .unwrap()
            .body
            .settings()
            .unwrap()
            .dpi
            .clone();
        let before = e.prefs.saving.dpi;
        input.update(cx, |s, cx| {
            s.focus(w, cx);
            s.select_all(w, cx);
        });
        (input, before)
    });
    assert_ne!(before, 300);
    // The test profile is private to this thread. Block directory creation even as root.
    let root = Preferences::config_dir().unwrap();
    let profile = root.join("skaf");
    let saved = root.join("saved-profile");
    let bytes = fs::read(profile.join("preferences.json")).unwrap();
    fs::rename(&profile, &saved).unwrap();
    fs::write(&profile, b"blocked").unwrap();
    view.simulate_input("300");
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(349));
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        let d = e.dialog.as_ref().unwrap();
        assert!(d.error.is_none() && d.body.settings().unwrap().pending.is_some());
        assert_eq!(e.prefs.saving.dpi, before);
    });
    view.executor().advance_clock(Duration::from_millis(2));
    view.run_until_parked();
    fs::remove_file(&profile).unwrap();
    fs::rename(&saved, &profile).unwrap();
    assert_eq!(fs::read(profile.join("preferences.json")).unwrap(), bytes);
    view.update(|_, cx| {
        let e = editor.read(cx);
        let d = e.dialog.as_ref().unwrap();
        assert!(d.error.is_some() && d.body.settings().unwrap().pending.is_none());
        assert_eq!(e.prefs.saving.dpi, before);
        assert_eq!(dpi.read(cx).value().as_str(), "300");
    });
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.as_ref().unwrap().error.is_none());
        assert_eq!(e.prefs.saving.dpi, 300);
    });
    assert_eq!(Preferences::load().saving.dpi, 300);
}

#[test]
fn capture_settings() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_SETTINGS_SCREENSHOTS") else {
        return Ok(());
    };
    for &(section, label, _) in &super::SECTIONS {
        for (name, width, height, dark) in [
            ("desktop", 1040., 740., false),
            ("compact", 360., 720., true),
        ] {
            let mut cx = gpui::HeadlessAppContext::with_platform(
                gpui_platform::current_text_system(),
                Arc::new(::ui::SolarIcons),
                gpui_platform::current_headless_renderer,
            );
            cx.update(|cx| {
                gpui_component::init(cx);
                cx.set_reduce_motion(true);
            });
            let window = cx.open_window(size(px(width), px(height)), |w, cx| {
                let view = cx.new(|cx| {
                    let mut prefs = Preferences {
                        follow_system: false,
                        dark,
                        ..Default::default()
                    };
                    prefs.themes.light.accent = 0x0285ff;
                    prefs.themes.light.contrast = 45;
                    prefs.themes.light.foreground = 0x0d0d0d;
                    prefs.themes.dark.foreground = 0xffffff;
                    prefs.themes.dark.accent = 0x339cff;
                    prefs.themes.dark.background = 0x181818;
                    prefs.themes.dark.contrast = 60;
                    let mut editor = Editor::new(vec![], prefs, w, cx);
                    editor.show(Form::Settings(section), w, cx);
                    editor
                });
                cx.new(|cx| Root::new(view, w, cx))
            })?;
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(format!("{label}-{name}.png")))?;
            if section == super::General {
                // Open Paper size on desktop and the section picker at compact width.
                let (x, y) = if dark { (110., 85.) } else { (835., 321.) };
                let position = gpui::point(px(x), px(y));
                cx.update_window(window.into(), |_, w, cx| {
                    w.dispatch_event(
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            position,
                            button: gpui::MouseButton::Left,
                            click_count: 1,
                            modifiers: Default::default(),
                            first_mouse: false,
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            position,
                            button: gpui::MouseButton::Left,
                            click_count: 1,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                })?;
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| {
                    w.draw(cx).clear(cx);
                    w.dispatch_action(Box::new(gpui_base::actions::SelectDown), cx);
                })?;
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
                cx.capture_screenshot(window.into())?
                    .save(std::path::Path::new(&dir).join(format!("Dropdown-{name}.png")))?;
            }
        }
    }
    Ok(())
}

#[gpui::test]
fn reading_preferences_save_and_reset_page_toolbar_visibility(cx: &mut gpui::TestAppContext) {
    let (_, mut view) = workspace(cx);
    view.dispatch_action(crate::OpenSettings);
    click(&mut view, "section-Reading");
    click(&mut view, "Page toolbar");
    view.simulate_keystrokes("up enter");
    let reading = Preferences::load().reading;
    assert!(reading.auto_hide_page_toolbar);
    assert!(!reading.always_show_focus_toolbar);
    click(&mut view, "reset-section");
    click(&mut view, "reset-section");
    assert!(!Preferences::load().reading.auto_hide_page_toolbar);
}
