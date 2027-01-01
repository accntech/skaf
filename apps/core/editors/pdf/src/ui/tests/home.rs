use super::*;

#[gpui::test]
fn home_returns_to_the_last_active_document(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1120.), px(740.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        draw(v);
    };
    let (pdf, word) = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let pdf = e.pdf_active().unwrap();
            e.dispatch(Command::New(crate::FileFormat::Docs), w, cx);
            (pdf, e.active_word().unwrap())
        })
    });
    for (width, active) in [(1120., (None, Some(word))), (360., (Some(pdf), None))] {
        if active.0.is_some() {
            click(&mut view, "pdf-document-1");
        }
        view.simulate_resize(size(px(width), px(740.)));
        draw(&mut view);
        let (print, save) = if active.0.is_some() {
            ("print", "save")
        } else {
            ("word-print", "word-save")
        };
        let home = view.debug_bounds("home").unwrap();
        let printer = view.debug_bounds(print).unwrap();
        let disk = view.debug_bounds(save).unwrap();
        assert_eq!(home.top(), printer.top());
        assert_eq!(home.top(), disk.top());
        assert!(home.right() <= printer.left() && printer.right() <= disk.left());
        click(&mut view, "home");
        assert!(view.debug_bounds("new").is_some());
        for id in [
            "home",
            print,
            save,
            "titlebar-document",
            "titlebar-tabs",
            "document-strip",
        ] {
            assert!(view.debug_bounds(id).is_none(), "unexpected {id} on Home");
        }
        click(&mut view, "home-back");
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!((e.pdf_active(), e.active_word()), active);
        });
        assert!(view.debug_bounds("home-back").is_none());
    }
    click(&mut view, "home");
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Close(pdf), w, cx)));
    draw(&mut view);
    click(&mut view, "home-back");
    assert!(view.update(|_, cx| editor.read(cx).word().is_some()));
    click(&mut view, "home");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Word(crate::word::Action::Close(word)), w, cx)
        })
    });
    draw(&mut view);
    assert!(view.debug_bounds("new").is_some());
    assert!(view.debug_bounds("home-back").is_none());
    assert!(view.debug_bounds("titlebar-document").is_none());
}

#[gpui::test]
fn recent_menus_copy_and_remove_the_selected_path(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let keep = dir.path().join("other/check.pdf");
    let remove = dir.path().join("check.pdf");
    let pdf = crate::document::session()
        .create_blank(612., 792., 1)
        .unwrap();
    std::fs::write(&remove, pdf.as_slice()).unwrap();
    let prefs = Preferences {
        recent: vec![keep.clone(), remove.clone()],
        ..Default::default()
    };
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let choose = |view: &mut VisualTestContext, keys| {
        draw(view);
        assert!(view.debug_bounds("menu-panel").is_some());
        view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
        draw(view);
        view.simulate_keystrokes(keys);
        view.run_until_parked();
        draw(view);
        assert!(view.debug_bounds("menu-panel").is_none());
    };
    draw(&mut view);
    let at = view.debug_bounds("recent-1").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    choose(&mut view, "down down down enter");
    view.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            remove.to_string_lossy()
        );
    });

    for (id, expected) in [
        ("recent-actions-1", vec![keep]),
        ("recent-actions-0", vec![]),
    ] {
        let bounds = view.debug_bounds(id).unwrap();
        assert_eq!(bounds.size, size(px(24.), px(24.)));
        view.simulate_click(bounds.center(), Modifiers::default());
        choose(&mut view, "up enter");
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(
                editor.pdf_active().is_none()
                    && !editor.files.is_opening()
                    && editor.dialog.is_none()
            );
            assert_eq!(editor.prefs.recent, expected);
            assert_eq!(Preferences::load().recent, expected);
        });
    }
    assert_eq!(std::fs::read(remove).unwrap(), pdf.as_slice());
    assert!(view.debug_bounds("clear").is_none());
    assert!(view.debug_bounds("empty-recents").is_some());
}

#[gpui::test]
fn missing_recent_document_can_be_kept_retried_or_removed(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("check.pdf");
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let keep = other.canonicalize().unwrap().join("check.pdf");
    let pdf = crate::document::session()
        .create_blank(612., 792., 1)
        .unwrap();
    std::fs::write(&keep, pdf.as_slice()).unwrap();
    let prefs = Preferences {
        recent: vec![missing.clone(), keep.clone()],
        ..Default::default()
    };
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(bounds.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    assert!(view.debug_bounds("missing-recent-0").is_some());
    assert!(view.debug_bounds("missing-recent-1").is_none());
    click(&mut view, "recent-actions-0");
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    draw(&mut view);
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert!(view.debug_bounds("remove-from-list").is_some());
    click(&mut view, "accept");
    assert!(view.debug_bounds("missing-recent-0").is_some());

    std::fs::write(&missing, b"broken PDF").unwrap();
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Home, w, cx)));
    draw(&mut view);
    assert!(view.debug_bounds("missing-recent-0").is_none());
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("remove-from-list").is_none());
    click(&mut view, "accept");

    std::fs::remove_file(&missing).unwrap();
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("missing-recent-0").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.enqueue(vec![dir.path().join("unlisted.pdf"), keep.clone()], w, cx);
        })
    });
    click(&mut view, "remove-from-list");
    assert!(view.debug_bounds("remove-from-list").is_none());
    click(&mut view, "accept");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        assert!(editor.pdf_active().is_some());
        assert_eq!(editor.prefs.recent, std::slice::from_ref(&keep));
        assert_eq!(Preferences::load().recent, [keep]);
    });
}

#[gpui::test]
fn expiring_a_notice_does_not_clear_its_replacement(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let mut editor = None;
    let window = cx.open_window(size(px(970.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for message in ["First", "Second"] {
        view.update(|_, cx| editor.update(cx, |e, cx| e.message(message, cx)));
        view.run_until_parked();
        view.executor().advance_clock(Duration::from_millis(2100));
        view.run_until_parked();
        view.update(|_, cx| {
            let toast = editor.read(cx).notices.toast().unwrap();
            assert_eq!(toast.1, message);
        });
    }
    view.executor().advance_clock(Duration::from_secs(2));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).notices.toast().is_none()));
}

#[gpui::test]
fn closing_a_notice_removes_its_message_and_action(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(970.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.message_with_undo("Example", cx));
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("toast-action").is_some());
    let close = view.debug_bounds("toast-close").unwrap();
    view.simulate_click(close.center(), Modifiers::default());
    view.update(|w, cx| {
        let editor = editor.read(cx);
        assert!(editor.notices.toast().is_none() && editor.notices.notice_action().is_none());
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("toast-close").is_none());
}

#[gpui::test]
fn empty_recents_opens_the_picker_and_accepts_dropped_files(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(320.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let bounds = view.debug_bounds("empty-recents").unwrap();
    assert!(bounds.left() >= px(16.) && bounds.right() <= px(304.));
    let position = bounds.center();
    view.simulate_click(position, Modifiers::default());
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    view.run_until_parked();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("report.pdf");
    let pdf = crate::document::session()
        .create_blank(612., 792., 1)
        .unwrap();
    std::fs::write(&path, pdf.as_slice()).unwrap();
    view.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths([path.clone()].into_iter().collect()),
    });
    view.simulate_event(gpui::FileDropEvent::Submit { position });
    view.simulate_event(gpui::FileDropEvent::Ended);
    view.run_until_parked();
    assert_eq!(Preferences::load().recent, [path]);
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn new_file_choices_work_from_home_the_picker_and_native_actions(cx: &mut TestAppContext) {
    use crate::{FileFormat, Form};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(980.), px(640.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        draw(v);
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        draw(v);
    };
    let check = |v: &mut VisualTestContext, expected| {
        v.run_until_parked();
        draw(v);
        if expected == FileFormat::Docs {
            assert!(v.debug_bounds("word-paper").is_some());
            v.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    assert!(e.dialog.is_none());
                    assert!(!e.word().unwrap().session().dirty);
                    e.dispatch(Command::Home, w, cx);
                })
            });
            draw(v);
            return;
        }
        v.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.workspace.primary.session.docs().is_empty());
            if expected == FileFormat::Pdf {
                assert!(matches!(
                    e.dialog.as_ref().map(|d| &d.form),
                    Some(Form::New(_))
                ));
            } else {
                assert!(e.dialog.is_none());
                assert_eq!(cx.windows().len(), 1);
                assert_eq!(e.active_document().unwrap().format(e), expected);
            }
        });
        if expected == FileFormat::Pdf {
            v.simulate_keystrokes("escape");
        } else {
            v.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Home, w, cx)));
        }
        draw(v);
        v.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
    };
    for width in [980., 700., 320.] {
        view.simulate_resize(size(px(width), px(530.)));
        for (format, id, item) in [
            (FileFormat::Pdf, "new-pdf", "run-0"),
            (FileFormat::Docs, "new-docs", "run-1"),
            (FileFormat::Sheets, "new-sheets", "run-2"),
            (FileFormat::Slides, "new-slides", "run-3"),
        ] {
            draw(&mut view);
            let bounds = view.debug_bounds(id).unwrap();
            assert!(
                bounds.left() >= px(16.) && bounds.right() <= px(width - 16.),
                "{id}: {bounds:?}"
            );
            assert!(bounds.size.height >= px(44.) && bounds.bottom() <= px(530.));
            click(&mut view, id);
            check(&mut view, format);
            click(&mut view, "new");
            click(&mut view, item);
            check(&mut view, format);
        }
    }
    view.dispatch_action(crate::NewFile);
    draw(&mut view);
    view.simulate_keystrokes("down down enter");
    check(&mut view, FileFormat::Sheets);
    view.dispatch_action(crate::NewDocument);
    check(&mut view, FileFormat::Docs);
    view.dispatch_action(crate::NewSheet);
    check(&mut view, FileFormat::Sheets);
    view.dispatch_action(crate::NewSlide);
    check(&mut view, FileFormat::Slides);
    view.dispatch_action(crate::NewPdfFile);
    check(&mut view, FileFormat::Pdf);
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn startup_and_search_use_the_same_editor_for_each_format(cx: &mut TestAppContext) {
    use crate::{FileFormat, preferences::Startup};
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    for (startup, format, query) in [
        (Startup::NewDocument, FileFormat::Docs, "new word"),
        (Startup::NewSheet, FileFormat::Sheets, "new excel"),
        (Startup::NewSlide, FileFormat::Slides, "new powerpoint"),
    ] {
        let before = cx.update(|cx| cx.windows().len());
        let prefs = Preferences {
            startup,
            ..Default::default()
        };
        let mut editor = None;
        let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            editor = Some(view.clone());
            if format == FileFormat::Docs {
                assert!(view.read(cx).word().is_some());
            } else {
                assert!(view.read(cx).dialog.is_none());
            }
            Root::new(view, w, cx)
        });
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| w.draw(cx).clear(cx));
        if format == FileFormat::Docs {
            assert!(view.debug_bounds("word-paper").is_some());
        } else {
            assert!(view.debug_bounds("dialog-card").is_none());
            view.run_until_parked();
            view.update(|_, cx| {
                let editor = editor.as_ref().unwrap().read(cx);
                assert_eq!(cx.windows().len(), before + 1);
                assert_eq!(editor.active_document().unwrap().format(editor), format);
            });
        }
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.dispatch_action(crate::Palette);
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_input(query);
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_keystrokes("enter");
        view.update(|w, cx| w.draw(cx).clear(cx));
        let editor = editor.unwrap();
        if format == FileFormat::Docs {
            view.update(|_, cx| assert_eq!(editor.read(cx).workspace.secondary.len(), 2));
        } else {
            view.run_until_parked();
            view.update(|_, cx| {
                assert!(editor.read(cx).dialog.is_none());
                assert_eq!(cx.windows().len(), before + 1);
                assert_eq!(editor.read(cx).office_tabs.len(), 2);
            });
        }
    }
}

#[test]
fn capture_home() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_HOME_SCREENSHOTS") else {
        return Ok(());
    };
    for (name, width, height, dark) in [
        ("home", 1120., 740., false),
        ("home-dark", 840., 600., true),
        ("home-with-document", 1120., 740., true),
        ("home-narrow", 320., 530., false),
        ("home-medium", 700., 530., false),
        ("new-file", 920., 680., false),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(::ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            ::ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(width), px(height)), |w, cx| {
            let prefs = Preferences {
                follow_system: false,
                dark,
                ..Default::default()
            };
            let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            view.update(cx, |editor, cx| match name {
                "home-with-document" => {
                    editor.dispatch(Command::New(crate::FileFormat::Docs), w, cx);
                    editor.dispatch(Command::Home, w, cx);
                }
                "new-file" => editor.dispatch(Command::Ask(crate::Form::NewFile), w, cx),
                _ => {}
            });
            cx.new(|cx| Root::new(view, w, cx))
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("{name}.png")))?;
    }
    Ok(())
}
