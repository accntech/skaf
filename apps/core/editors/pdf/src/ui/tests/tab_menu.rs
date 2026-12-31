use super::*;
use crate::{ClosePlan, FileFormat, Form, OpenDocument};
use gpui::Entity;
use std::path::PathBuf;

fn workspace(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1200.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        view.update(cx, |e, cx| {
            for _ in 0..2 {
                e.dispatch(Command::New(FileFormat::Docs), w, cx);
            }
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

#[track_caller]
fn choose(view: &mut VisualTestContext, selector: &'static str, keys: &str) {
    view.update(|w, cx| w.draw(cx).clear(cx));
    let at = view
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector} for {keys}"))
        .center();
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        view.debug_bounds("menu-panel").is_some(),
        "failed to open {selector} menu at {at:?} for {keys}"
    );
    view.simulate_keystrokes(keys);
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("menu-panel").is_none());
}

#[gpui::test]
fn sheets_open_save_and_reopen_in_the_shared_tab_strip(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("Workbook.xlsx");
    let sheet = OpenDocument::Office(0);
    let send = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    send(&mut view, Command::New(FileFormat::Sheets));
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.active_document(), Some(sheet));
        assert_eq!(e.ordered_tabs().len(), 4);
        assert_eq!(cx.windows().len(), 1);
        assert!(e.tab_dirty(sheet).unwrap());
    });
    let workbook = view.debug_bounds("active-tab").unwrap();
    let pdf = view.debug_bounds("pdf-document-1").unwrap();
    let docs = view.debug_bounds("word-document-1").unwrap();
    assert_eq!(workbook.top(), pdf.top());
    assert_eq!(workbook.top(), docs.top());
    assert!(view.debug_bounds("office-document-tab-strip").is_none());
    let status = view.debug_bounds("sheets-status-bar").unwrap();
    assert!(status.bottom() <= px(760.));
    send(&mut view, Command::Home);
    let back = view.update(|_, cx| editor.read(cx).home_back_command().unwrap());
    send(&mut view, back);
    assert!(view.debug_bounds("sheets-formula-bar").is_some());

    send(&mut view, Command::CloseTabs(vec![sheet]));
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::Close(_))
        ))
    });
    send(&mut view, Command::Accept);
    cx.simulate_new_path_selection(|_| None);
    view.run_until_parked();
    view.update(|_, cx| assert_eq!(editor.read(cx).tab_dirty(sheet), Some(true)));

    send(&mut view, Command::CloseTabs(vec![sheet]));
    send(&mut view, Command::Accept);
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).tab_dirty(sheet).is_none()));
    assert!(file.is_file());

    send(&mut view, Command::OpenPaths(vec![file.clone(), file]));
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.ordered_tabs().len(), 4);
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(e.active_document(), Some(OpenDocument::Office(1)));
        assert_eq!(e.tab_dirty(OpenDocument::Office(1)), Some(false));
    });
    assert!(view.debug_bounds("active-tab").is_some());
    send(&mut view, Command::Switch(skaf_pdf_engine::DocId(1)));
    assert!(view.debug_bounds("sheet-document-1").is_some());
    assert!(view.debug_bounds("sheets-formula-bar").is_none());
}

#[test]
fn move_worksheet_to_new_book_opens_a_workspace_tab() -> anyhow::Result<()> {
    use gpui::{
        KeyUpEvent, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    };

    let output = std::env::var_os("SKAF_NEW_BOOK_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        std::sync::Arc::new(::ui::SolarIcons),
        if output.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx
        .open_window(size(px(1200.), px(760.)), |w, cx| {
            let view = cx.new(|cx| Editor::with_test_document(w, cx));
            view.update(cx, |editor, cx| {
                editor.dispatch(Command::New(FileFormat::Sheets), w, cx)
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    cx.update_window(window, |_, w, _| w.activate_window())?;
    cx.run_until_parked();
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &selector_app);
    let capture = |cx: &mut gpui::HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join(name))?;
        }
        Ok(())
    };
    let click = |view: &mut VisualTestContext, selector, button| {
        let at = view.debug_bounds(selector).unwrap().center();
        view.update(|w, cx| {
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: at,
                    button,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: at,
                    button,
                    click_count: 1,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
        });
    };
    let press = |cx: &mut gpui::HeadlessAppContext, keys: &[&'static str]| -> anyhow::Result<()> {
        for key in keys {
            cx.update_window(window, |_, w, cx| {
                let keystroke = Keystroke::parse(key).unwrap();
                w.dispatch_keystroke(keystroke.clone(), cx);
                w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
            })?;
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        }
        Ok(())
    };
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    click(&mut view, "sheets-add-tab", MouseButton::Left);
    capture(&mut cx, "01-source.png")?;
    assert!(view.debug_bounds("worksheet-tab-1").is_some());
    click(&mut view, "worksheet-tab-1", MouseButton::Right);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    press(&mut cx, &["down", "down", "down", "down", "enter"])?;
    capture(&mut cx, "02-move-or-copy.png")?;
    click(&mut view, "worksheet-move-copy-book", MouseButton::Left);
    capture(&mut cx, "03-book-options.png")?;
    press(&mut cx, &["down", "enter"])?;
    capture(&mut cx, "04-new-book-selected.png")?;
    assert!(view.debug_bounds("worksheet-move-copy-row-0").is_none());
    click(&mut view, "worksheet-move-copy-ok", MouseButton::Left);
    capture(&mut cx, "05-destination.png")?;
    let source = OpenDocument::Office(0);
    let destination = OpenDocument::Office(1);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.active_document(), Some(destination));
        assert_eq!(editor.office_tabs.len(), 2);
        assert_eq!(editor.tab_dirty(destination), Some(true));
        assert!(editor.office_tabs[&1].path.is_none());
        assert_eq!(cx.windows().len(), 1);
    });
    assert!(view.debug_bounds("worksheet-tab-0").is_some());
    assert!(view.debug_bounds("worksheet-tab-1").is_none());
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(source.switch_command(), w, cx)
        })
    });
    capture(&mut cx, "06-source-after-move.png")?;
    assert!(view.debug_bounds("worksheet-tab-0").is_some());
    assert!(view.debug_bounds("worksheet-tab-1").is_none());
    Ok(())
}

#[gpui::test]
fn slides_open_switch_and_save_in_the_shared_tab_strip(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("Field Notes.pptx");
    let slide = OpenDocument::Office(0);
    let docs = view.update(|_, cx| editor.read(cx).active_document().unwrap());
    let send = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    send(&mut view, Command::New(FileFormat::Slides));
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(e.active_document(), Some(slide));
        assert_eq!(slide.format(e), FileFormat::Slides);
        assert_eq!(e.tab_dirty(slide), Some(true));
    });
    let active = view.debug_bounds("active-tab").unwrap();
    assert_eq!(
        active.top(),
        view.debug_bounds("word-document-1").unwrap().top()
    );
    assert!(view.debug_bounds("slides-format-tools").is_some());
    assert!(view.debug_bounds("office-document-tab-strip").is_none());

    send(&mut view, docs.switch_command());
    assert!(view.debug_bounds("word-paper").is_some());
    send(&mut view, slide.switch_command());
    assert!(view.debug_bounds("slides-format-tools").is_some());

    send(&mut view, Command::CloseTabs(vec![slide]));
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::Close(_))
        ));
    });
    send(&mut view, Command::Accept);
    cx.simulate_new_path_selection(|_| None);
    view.run_until_parked();
    view.update(|_, cx| assert_eq!(editor.read(cx).tab_dirty(slide), Some(true)));

    send(&mut view, Command::CloseTabs(vec![slide]));
    send(&mut view, Command::Accept);
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).tab_dirty(slide).is_none()));
    assert!(file.is_file());

    send(&mut view, Command::OpenPaths(vec![file.clone(), file]));
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(e.ordered_tabs().len(), 4);
        assert_eq!(e.active_document(), Some(OpenDocument::Office(1)));
        assert_eq!(e.tab_dirty(OpenDocument::Office(1)), Some(false));
    });
}

#[test]
fn capture_slides_tab() -> anyhow::Result<()> {
    let Some(folder) = std::env::var_os("SKAF_SLIDES_TAB_SCREENSHOTS") else {
        return Ok(());
    };
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        std::sync::Arc::new(::ui::SolarIcons),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(1200.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        cx.new(|cx| Root::new(view, w, cx))
    })?;
    for (name, command) in [
        ("docs-tab.png", Command::New(FileFormat::Docs)),
        ("slides-tab.png", Command::New(FileFormat::Slides)),
        (
            "slides-save-on-close.png",
            Command::CloseTabs(vec![OpenDocument::Office(0)]),
        ),
        ("slides-close-canceled.png", Command::Dismiss),
    ] {
        cx.update_window(window.into(), |root, w, cx| {
            let root = root.downcast::<Root>().unwrap();
            let editor = root.read(cx).view().clone().downcast::<Editor>().unwrap();
            editor.update(cx, |e, cx| e.dispatch(command, w, cx));
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&folder).join(name))?;
    }
    Ok(())
}

#[gpui::test]
fn pin_and_close_to_right_follow_visible_order_on_background_tabs(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    choose(&mut view, "word-document-1", "down enter");
    let pinned = view.debug_bounds("word-document-1").unwrap();
    let pdf = view.debug_bounds("pdf-document-1").unwrap();
    assert!(pinned.left() < pdf.left());
    view.update(|_, cx| assert_eq!(editor.read(cx).active_word().unwrap().0, 2));
    choose(&mut view, "pdf-document-1", "up up enter");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.workspace.primary.session.docs().len(), 1);
        assert_eq!(e.workspace.secondary.len(), 1);
        assert_eq!(e.active_word().unwrap().0, 1);
    });
    // Close all leaves the pinned Docs tab open, even from the PDF menu.
    choose(&mut view, "pdf-document-1", "up enter");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.workspace.strip.pinned.len(), 1);
        assert_eq!(e.active_word().unwrap().0, 1);
        assert!(e.workspace.primary.session.docs().is_empty());
    });
    assert!(view.debug_bounds("word-document-close-1").is_none());
    let pin = view.debug_bounds("word-document-unpin-1").unwrap();
    view.simulate_click(pin.center(), Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-document-close-1").is_some());
    choose(&mut view, "active-tab", "up enter");
    view.update(|_, cx| assert!(editor.read(cx).ordered_tabs().is_empty()));
}

#[gpui::test]
fn pinned_tabs_stay_visible_and_skip_bulk_close(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    choose(&mut view, "pdf-document-1", "down enter");
    choose(&mut view, "word-document-1", "down enter");
    // Close to the right must skip the second pin, even when it is dirty.
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.workspace
                .secondary
                .test_tabs_mut()
                .next()
                .unwrap()
                .session_mut()
                .dirty = true;
        })
    });
    choose(&mut view, "pdf-document-1", "up up enter");
    // Open new tabs at the compact width so the side panels start closed.
    view.simulate_resize(size(px(360.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.dialog.is_none());
            assert_eq!(e.ordered_tabs().len(), 2);
            for _ in 0..5 {
                e.dispatch(Command::New(FileFormat::Docs), w, cx);
            }
        })
    });
    let draw = |v: &mut VisualTestContext| {
        v.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        })
    };
    draw(&mut view);
    let pins = view.debug_bounds("pinned-tabs").unwrap();
    let first = view.debug_bounds("pdf-document-1").unwrap();
    let regular = view.debug_bounds("document-strip").unwrap();
    assert_eq!(pins.right(), regular.left());
    assert!(pins.contains(&first.center()));
    assert!(regular.contains(&view.debug_bounds("active-tab").unwrap().center()));
    assert!(view.debug_bounds("document-overflow").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let first_regular = e.ordered_tabs()[2].id;
            e.dispatch(first_regular.switch_command(), w, cx);
        })
    });
    draw(&mut view);
    assert_eq!(view.debug_bounds("pdf-document-1").unwrap(), first);
    assert!(regular.contains(&view.debug_bounds("active-tab").unwrap().center()));
    // Close others protects both pins and keeps the clicked document.
    choose(&mut view, "active-tab", "up up up enter");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.ordered_tabs().len(), 3);
        assert_eq!(e.workspace.strip.pinned.len(), 2);
        assert!(e.dialog.is_none());
    });
}

#[gpui::test]
fn saved_pin_follows_save_as_and_respects_history(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    choose(&mut view, "active-tab", "down enter");
    let saved = dir.join("saved.docx");
    let renamed = dir.join("renamed.docx");
    for file in [&saved, &renamed] {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Save(true), w, cx)));
        cx.simulate_new_path_selection(|_| Some(file.clone()));
        view.run_until_parked();
        view.update(|_, cx| {
            assert_eq!(
                editor.read(cx).prefs.pinned_tabs,
                std::slice::from_ref(file)
            )
        });
    }
    let mut prefs = Preferences::load();
    assert_eq!(prefs.pinned_tabs, std::slice::from_ref(&renamed));
    prefs.startup = crate::preferences::Startup::Restore;
    prefs.open_tabs = vec![saved, renamed];
    let restored = view.update(|w, cx| cx.new(|cx| Editor::new(vec![], prefs, w, cx)));
    view.run_until_parked();
    view.update(|w, cx| {
        restored.update(cx, |e, cx| {
            let tabs = e.ordered_tabs();
            assert_eq!(tabs.len(), 2);
            assert_eq!(tabs[0].name, "renamed.docx");
            assert!(tabs[0].pinned && !tabs[1].pinned);
            // An explicit close releases the pin even when restore is enabled.
            e.dispatch(Command::CloseTabs(vec![tabs[0].id]), w, cx);
            assert!(e.workspace.strip.pinned.is_empty());
            assert!(Preferences::load().pinned_tabs.is_empty());
            e.set_tab_pinned(tabs[1].id, true, cx);
            assert_eq!(Preferences::load().pinned_tabs.len(), 1);
            e.dispatch(Command::ClearRecent, w, cx);
            assert!(e.prefs.pinned_tabs.is_empty());
            e.prefs.remember_recent = false;
            e.set_tab_pinned(tabs[1].id, true, cx);
            assert!(e.prefs.pinned_tabs.is_empty());
        })
    });
}

#[gpui::test]
fn close_all_resumes_after_save_and_stops_on_cancel(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let dispatch = |v: &mut VisualTestContext, cmd| {
        v.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(cmd, w, cx)))
    };
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            for tab in e.workspace.secondary.test_tabs_mut() {
                tab.session_mut().dirty = true;
            }
        })
    });
    choose(&mut view, "pdf-document-1", "up enter");
    let check_prompt = |v: &mut VisualTestContext, id| {
        v.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.active_word().unwrap().0, id);
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::Close(ClosePlan::Tabs(_)))
            ));
        })
    };
    check_prompt(&mut view, 2);
    dispatch(&mut view, Command::Accept);
    cx.simulate_new_path_selection(|_| None);
    view.run_until_parked();
    view.update(|_, cx| assert_eq!(editor.read(cx).ordered_tabs().len(), 3));
    choose(&mut view, "active-tab", "up enter");
    dispatch(&mut view, Command::Accept);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.docx");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert!(path.is_file());
    check_prompt(&mut view, 1);
    dispatch(&mut view, Command::Dismiss);
    view.update(|_, cx| assert_eq!(editor.read(cx).ordered_tabs().len(), 2));
    let id = view.update(|_, cx| editor.read(cx).active_word().unwrap());
    dispatch(&mut view, Command::CloseTabs(vec![OpenDocument::Word(id)]));
    dispatch(&mut view, Command::Discard);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.doc().is_some());
        assert!(e.dialog.is_none());
    });
}

#[gpui::test]
fn file_actions_target_the_clicked_tab(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_input("Background text");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(
                Command::Switch(e.workspace.primary.session.docs()[0].id),
                w,
                cx,
            )
        })
    });
    choose(&mut view, "word-document-2", "down down enter");
    assert!(cx.did_prompt_for_new_path());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("menu.docx");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    choose(&mut view, "active-tab", "down down down enter");
    view.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            path.to_string_lossy()
        );
    });
}

#[gpui::test]
fn mixed_tabs_prompt_in_order_and_return_home_without_quitting(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_from_text("Example", "Text from PDF")
                .unwrap();
            e.workspace
                .primary
                .session
                .open_new("Example.pdf", bytes)
                .unwrap();
            e.workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut()
                .dirty = true;
            cx.notify();
        });
    });
    choose(&mut view, "pdf-document-1", "up enter");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.word().is_some());
            e.dispatch(Command::Discard, w, cx);
            assert!(e.doc().unwrap().dirty);
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::Close(ClosePlan::Tabs(_)))
            ));
            e.dispatch(Command::Accept, w, cx);
        })
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.pdf");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert!(path.is_file());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.ordered_tabs().is_empty());
        assert!(e.dialog.is_none());
    });
}

#[gpui::test]
fn quit_restores_discarded_word_tabs_in_workspace_order(cx: &mut TestAppContext) {
    let (editor, mut view) = workspace(cx);
    let dir = tempfile::tempdir().unwrap();
    let pdf_path = dir.path().join("report.pdf");
    let word_path = dir.path().join("notes.docx");
    let doc = skaf_docs::doc::Document::from_text("Saved notes");
    skaf_docs::Storage::default()
        .save(&word_path, &doc, true)
        .unwrap();
    let (storage, doc) =
        skaf_docs::Storage::open(&word_path, std::fs::read(&word_path).unwrap()).unwrap();

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let pdf = e
                .workspace
                .primary
                .session
                .create_blank(612., 792., 1)
                .unwrap();
            std::fs::write(&pdf_path, pdf.as_ref()).unwrap();
            e.workspace
                .primary
                .session
                .open(
                    "report.pdf",
                    Some(pdf_path.to_string_lossy().into_owned()),
                    pdf,
                    None,
                )
                .unwrap();
            e.add_word(storage, doc, w, cx);
            let id = e.active_word().unwrap();
            e.test_word_mut().unwrap().session_mut().dirty = true;
            e.prefs.remember_recent = true;
            e.prefs.recent = vec![pdf_path.clone(), word_path.clone()];
            e.dispatch(Command::Quit, w, cx);
            assert!(matches!(
                e.dialog.as_ref().map(|dialog| &dialog.form),
                Some(Form::Close(ClosePlan::Quit))
            ));

            e.close_word(id, true, cx);
            assert_eq!(e.restorable_tab_paths(), [pdf_path.clone(), word_path]);
            e.dispatch(Command::Dismiss, w, cx);
            assert_eq!(e.restorable_tab_paths(), [pdf_path]);
        });
    });
}
