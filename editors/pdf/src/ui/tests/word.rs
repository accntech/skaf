use super::*;
use crate::{FileFormat, Form, word::Action};
use skaf_docs::doc::StoryRef;

#[gpui::test]
fn word_tab_edits_unicode_and_keeps_mixed_tabs_separate(cx: &mut TestAppContext) {
    exercise_word_input(cx, 1300., 848., false);
}

#[gpui::test]
fn word_input_dark(cx: &mut TestAppContext) {
    exercise_word_input(cx, 1300., 848., true);
}

#[gpui::test]
fn word_input_compact_light(cx: &mut TestAppContext) {
    exercise_word_input(cx, 390., 740., false);
}

#[gpui::test]
fn word_input_compact_dark(cx: &mut TestAppContext) {
    exercise_word_input(cx, 390., 740., true);
}

fn exercise_word_input(cx: &mut TestAppContext, width: f32, height: f32, dark: bool) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(width), px(height)), |w, cx| {
        let e = cx.new(|cx| {
            Editor::new(
                vec![],
                Preferences {
                    follow_system: false,
                    dark,
                    ..Default::default()
                },
                w,
                cx,
            )
        });
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, cmd| {
        v.update(|w, cx| e.update(cx, |editor, cx| editor.dispatch(cmd, w, cx)))
    };
    draw(&mut v);
    assert!(v.debug_bounds("word-paper").is_some());
    for target in ["word-pages", "word-inspector", "word-save", "word-in"] {
        let bounds = v.debug_bounds(target).unwrap();
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(width) && bounds.bottom() <= px(height),
            "{target} outside {width} × {height}"
        );
    }
    v.simulate_input("Résumé Ω 42");
    draw(&mut v);
    let id = v.update(|_, cx| {
        let editor = e.read(cx);
        let t = editor.word().unwrap();
        assert_eq!(t.session.doc.plain_text(StoryRef::Body), "Résumé Ω 42");
        assert!(t.session.dirty);
        editor.words.active.unwrap()
    });
    dispatch(&mut v, Command::SelectAll);
    dispatch(&mut v, Command::Word(Action::Run("format.bold")));
    draw(&mut v);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx).word().unwrap().session.doc.body[0]
                .as_para()
                .unwrap()
                .runs[0]
                .props
                .bold,
            Some(true)
        )
    });
    dispatch(&mut v, Command::Undo);
    dispatch(&mut v, Command::Redo);
    dispatch(&mut v, Command::New(FileFormat::Pdf));
    dispatch(&mut v, Command::Accept);
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.doc().is_some() && editor.word().is_none());
    });
    dispatch(&mut v, Command::Word(Action::Switch(id)));
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert_eq!(editor.session.docs().len(), 1);
        assert_eq!(
            editor.word().unwrap().session.selected_text(),
            "Résumé Ω 42"
        );
    });
    // The PDF commands are still registered globally. They must not act on
    // the document behind the active Word tab, even at compact widths.
    v.dispatch_action(crate::Organize);
    v.dispatch_action(crate::PrintFile);
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(!editor.grid && editor.dialog.is_none());
        assert_eq!(editor.words.active, Some(id));
        assert_eq!(
            editor.word().unwrap().session.selected_text(),
            "Résumé Ω 42"
        );
    });
    // Use the actual painted paper and real pointer events at 75% and 150%.
    for scale in [1.0, 2.0] {
        dispatch(&mut v, Command::Actual);
        draw(&mut v);
        dispatch(&mut v, Command::Zoom(scale * 0.75));
        draw(&mut v);
        let origin = v.debug_bounds("word-paper").unwrap().origin;
        let (start, end) = v.update(|_, cx| {
            e.update(cx, |editor, _| {
                let session = &mut editor.words.tabs.get_mut(&id).unwrap().session;
                let layout = session.layout();
                let at = |pos| {
                    let k = layout.caret_on(pos, 0).unwrap();
                    origin + point(px(k.x * scale), px((k.top + k.height * 0.5) * scale))
                };
                (at(&session.sel.anchor), at(&session.sel.focus))
            })
        });
        assert_ne!(start, end);
        for position in [start, end] {
            assert!(
                position.x >= px(0.)
                    && position.x < px(width)
                    && position.y >= px(0.)
                    && position.y < px(height),
                "selection outside {width} × {height} at {scale} ({position:?})"
            );
        }
        v.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        draw(&mut v);
        v.update(|_, cx| {
            assert_eq!(
                e.read(cx).word().unwrap().session.selected_text(),
                "Résumé Ω 42"
            )
        });
    }
    for action in ["copy", "cut", "paste"] {
        dispatch(&mut v, Command::Word(Action::Clipboard(action)));
        draw(&mut v);
        let expected = if action == "cut" {
            ""
        } else {
            "Résumé Ω 42"
        };
        v.update(|_, cx| {
            assert_eq!(
                e.read(cx)
                    .word()
                    .unwrap()
                    .session
                    .doc
                    .plain_text(StoryRef::Body)
                    .trim_end(),
                expected
            )
        });
    }
    dispatch(&mut v, Command::SelectAll);
    draw(&mut v);
    // Send the same UTF-16 callbacks used by the platform text service through
    // the tab-scoped input client, including updates to an active composition.
    let mut client = v.update(|w, cx| Editor::test_word_input(e.clone(), w, cx));
    client.replace_and_mark_text_in_range(None, "に", Some(1..1));
    assert_eq!(client.marked_text_range(), Some(0..1));
    client.replace_and_mark_text_in_range(Some(0..1), "日本", Some(2..2));
    draw(&mut v);
    assert_eq!(client.selected_text_range(false).unwrap().range, 2..2);
    assert_eq!(
        client.text_for_range(0..2, &mut None).as_deref(),
        Some("日本")
    );
    let caret = client.bounds_for_range(0..0).unwrap();
    let paper = v.debug_bounds("word-paper").unwrap();
    assert!(paper.contains(&caret.center()));
    assert!(
        caret.origin.x < paper.left() + px(155.),
        "IME candidate anchor must use the start of the selection: {caret:?}"
    );
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert_eq!(client.marked_text_range(), None);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx).word().unwrap().session.selected_text(),
            "Résumé Ω 42"
        )
    });
    client.replace_and_mark_text_in_range(None, "に", Some(1..1));
    client.replace_text_in_range(None, "日本語");
    assert_eq!(client.marked_text_range(), None);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .trim_end(),
            "日本語"
        )
    });
    v.dispatch_action(crate::PreviousTab);
    draw(&mut v);
    client.replace_text_in_range(None, "late input");
    v.dispatch_action(crate::NextTab);
    draw(&mut v);
    client.replace_text_in_range(None, "late input");
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .trim_end(),
            "日本語"
        )
    });
    dispatch(&mut v, Command::Quit);
    draw(&mut v);
    v.update(|_, cx| {
        assert!(matches!(
            e.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::Close(true))
        ))
    });
    dispatch(&mut v, Command::Dismiss);
    dispatch(&mut v, Command::Word(Action::Close(id)));
    dispatch(&mut v, Command::Discard(false));
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.words.tabs.is_empty() && editor.doc().is_some());
    });
}

#[gpui::test]
fn word_open_and_reopen_use_native_session(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap().join("Native.DOCX");
    let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
    session
        .run("text.insert", &serde_json::json!({"text":"Native Word"}))
        .unwrap();
    session
        .run("insert.pageBreak", &serde_json::json!({}))
        .unwrap();
    session
        .run("text.insert", &serde_json::json!({"text": "Second page"}))
        .unwrap();
    skaf_docs::Storage::default()
        .save(&path, &session.doc, true)
        .unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let mut handle = None;
    let window = cx.open_window(size(px(390.), px(740.)), |w, cx| {
        let e = cx.new(|cx| {
            Editor::new(
                vec![path.clone(), path.clone()],
                Preferences::default(),
                w,
                cx,
            )
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.run_until_parked();
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        let editor = e.read(cx);
        assert_eq!(editor.words.tabs.len(), 1);
        assert!(editor.session.docs().is_empty());
        assert_eq!(
            editor
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            "Native Word Second page"
        );
    });
    assert!(v.debug_bounds("word-save").unwrap().right() <= px(390.));
    let click = |v: &mut VisualTestContext, name| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let at = v.debug_bounds(name).unwrap().center();
        v.simulate_click(at, Modifiers::default());
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    assert!(v.debug_bounds("word-page-1").is_none());
    click(&mut v, "word-pages");
    click(&mut v, "word-page-1");
    assert!(v.debug_bounds("word-page-1").is_none());
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.page_hint, 1));
    click(&mut v, "word-previous");
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.page_hint, 0));
    click(&mut v, "word-next");
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.page_hint, 1));

    click(&mut v, "word-inspector");
    v.dispatch_action(crate::Find);
    v.update(|w, cx| w.draw(cx).clear(cx));
    v.simulate_input("Second");
    v.simulate_keystrokes("enter");
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tab = e.read(cx).word().unwrap();
        assert_eq!(tab.session.selected_text(), "Second");
        assert!(!tab.session.dirty);
    });
    click(&mut v, "word-in");
    let zoomed = v.debug_bounds("word-paper").unwrap().size;
    v.update(|w, cx| {
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Pdf), w, cx);
            editor.dispatch(Command::Accept, w, cx);
        });
        w.draw(cx).clear(cx);
    });
    v.dispatch_action(crate::NextTab);
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(e.read(cx).word().unwrap().session.selected_text(), "Second");
    });
    assert_eq!(v.debug_bounds("word-paper").unwrap().size, zoomed);
    v.dispatch_action(crate::PreviousTab);
    v.update(|_, cx| assert!(e.read(cx).doc().is_some()));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[gpui::test]
fn word_native_save_panel_and_reopen_through_picker_recent_and_drop(cx: &mut TestAppContext) {
    use crate::commands::Pick;
    use skaf_ui::home::Format;
    use std::fs;

    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let path = root.join("Résumé.docx");
    let exported = root.join("Word preview.pdf");
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(390.), px(740.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let redraw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, cmd| {
        v.update(|w, cx| e.update(cx, |editor, cx| editor.dispatch(cmd, w, cx)))
    };
    let click = |v: &mut VisualTestContext, name| {
        redraw(v);
        let at = v.debug_bounds(name).unwrap().center();
        v.simulate_click(at, Modifiers::default());
    };

    redraw(&mut view);
    view.simulate_input("Résumé Ω");
    dispatch(&mut view, Command::SelectAll);
    dispatch(&mut view, Command::Word(Action::Run("format.bold")));
    for target in [None, Some(path.with_extension(""))] {
        click(&mut view, "word-save");
        assert!(cx.did_prompt_for_new_path());
        let cancelled = target.is_none();
        cx.simulate_new_path_selection(|_| target);
        view.run_until_parked();
        view.update(|_, cx| {
            let tab = e.read(cx).word().unwrap();
            assert_eq!(tab.session.dirty, cancelled);
            assert_eq!(tab.storage.path(), (!cancelled).then_some(path.as_path()));
        });
        assert_eq!(path.exists(), !cancelled);
    }

    let saved = fs::read(&path).unwrap();
    let (_, doc) = skaf_docs::Storage::open(&path, saved.clone()).unwrap();
    assert_eq!(doc.plain_text(StoryRef::Body), "Résumé Ω");
    assert_eq!(
        doc.body[0].as_para().unwrap().runs[0].props.bold,
        Some(true)
    );

    click(&mut view, "word-export");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(exported.with_extension("")));
    view.run_until_parked();
    assert!(fs::read(&exported).unwrap().starts_with(b"%PDF-"));
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.session.docs().is_empty());
        assert_eq!(editor.word().unwrap().storage.path(), Some(path.as_path()));
    });

    for route in ["picker", "recent", "drop"] {
        let id = view.update(|_, cx| e.read(cx).words.active.unwrap());
        dispatch(&mut view, Command::Word(Action::Close(id)));
        view.update(|_, cx| assert!(e.read(cx).words.tabs.is_empty()));
        match route {
            "picker" => {
                dispatch(&mut view, Command::Pick(Pick::OpenFormat(Format::Docs)));
                assert!(cx.did_prompt_for_paths());
                cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
            }
            "recent" => dispatch(&mut view, Command::Recent(path.clone())),
            _ => {
                redraw(&mut view);
                let position = point(px(160.), px(380.));
                view.simulate_event(gpui::FileDropEvent::Entered {
                    position,
                    paths: gpui::ExternalPaths([path.clone()].into_iter().collect()),
                });
                view.simulate_event(gpui::FileDropEvent::Submit { position });
                view.simulate_event(gpui::FileDropEvent::Ended);
            }
        }
        view.run_until_parked();
        redraw(&mut view);
        assert!(view.debug_bounds("word-paper").is_some(), "{route}");
        view.update(|_, cx| {
            let editor = e.read(cx);
            let tab = editor.word().unwrap();
            assert!(editor.session.docs().is_empty(), "{route}");
            assert_eq!(editor.words.tabs.len(), 1, "{route}");
            assert_eq!(tab.session.doc.plain_text(StoryRef::Body), "Résumé Ω");
            assert!(!tab.session.dirty);
        });
        assert_eq!(fs::read(&path).unwrap(), saved, "{route}");
    }

    let id = view.update(|_, cx| e.read(cx).words.active.unwrap());
    dispatch(&mut view, Command::Word(Action::Run("caret.docEnd")));
    redraw(&mut view);
    view.simulate_input(" updated");
    dispatch(&mut view, Command::Word(Action::Close(id)));
    dispatch(&mut view, Command::Accept);
    view.run_until_parked();
    view.update(|_, cx| assert!(e.read(cx).words.tabs.is_empty()));
    let (_, updated) = skaf_docs::Storage::open(&path, fs::read(&path).unwrap()).unwrap();
    assert_eq!(updated.plain_text(StoryRef::Body), "Résumé Ω updated");
}

#[gpui::test]
fn combine_converts_word_alongside_pdf_and_preserves_both_sources(cx: &mut TestAppContext) {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let word_path = root.join("Source.docx");
    let pdf_path = root.join("Source.pdf");
    let broken_path = root.join("Broken.pdf");
    let broken = b"%PDF-1.7\ninvalid";
    let heading = "Word content in the combined PDF";
    let mut source = skaf_docs::Session::new(skaf_docs::doc::Document::new());
    source
        .run("layout.size", &serde_json::json!({"name":"Letter"}))
        .unwrap();
    source
        .run("text.insert", &serde_json::json!({"text": heading}))
        .unwrap();
    skaf_docs::Storage::default()
        .save(&word_path, &source.doc, true)
        .unwrap();
    let source_word = fs::read(&word_path).unwrap();
    let source_pdf = crate::document::session()
        .create_blank(410., 720., 1)
        .unwrap();
    fs::write(&pdf_path, source_pdf.as_slice()).unwrap();
    fs::write(&broken_path, broken).unwrap();

    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![word_path.clone()], Preferences::default(), w, cx));
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            assert!(editor.word().is_some());
            editor.dispatch(Command::OpenPaths(vec![broken_path.clone()]), w, cx);
        });
        w.draw(cx).clear(cx);
    });
    view.run_until_parked();
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            assert!(editor.session.docs().is_empty());
            assert_eq!(editor.words.tabs.len(), 1);
            assert!(matches!(
                editor.dialog.as_ref().map(|d| &d.form),
                Some(Form::Error(_))
            ));
            editor.dispatch(Command::Dismiss, w, cx);
            editor.dispatch(Command::Pick(crate::commands::Pick::Combine), w, cx);
        });
        w.draw(cx).clear(cx);
    });

    let click = |v: &mut VisualTestContext, name| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let at = v.debug_bounds(name).unwrap().center();
        v.simulate_click(at, Modifiers::default());
    };
    click(&mut view, "combine-empty-add");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![pdf_path.clone(), word_path.clone()]));
    view.run_until_parked();
    click(&mut view, "combine-submit");
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert!(!editor.combine_open());
        assert_eq!(editor.words.tabs.len(), 1);
        let combined = editor.doc().unwrap();
        assert_eq!(combined.name, "Combined.pdf");
        let sizes = combined
            .info
            .pages
            .iter()
            .map(|p| (p.width, p.height))
            .collect::<Vec<_>>();
        assert_eq!(sizes, [(410., 720.), (612., 792.)]);
        assert!(
            combined
                .text_blocks(1)
                .iter()
                .any(|block| block.text == heading)
        );
    });
    let note = "PDF annotation after combining Word and PDF";
    let annotated_path = root.join("Annotated result.pdf");
    let result_id = view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            editor
                .annotate(
                    skaf_pdf_engine::Shape::Note {
                        at: [80., 300.],
                        icon: Default::default(),
                    },
                    note.into(),
                    None,
                    cx,
                )
                .unwrap();
            let id = editor.doc().unwrap().id;
            editor.dispatch(Command::Save(false), w, cx);
            id
        })
    });
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(annotated_path.clone()));
    view.run_until_parked();
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            assert!(!editor.doc().unwrap().dirty);
            editor.dispatch(Command::Close(result_id), w, cx);
            assert!(editor.word().is_some());
            editor.dispatch(Command::OpenPaths(vec![annotated_path.clone()]), w, cx);
        });
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = e.read(cx);
        let reopened = editor.doc().unwrap();
        assert_eq!(reopened.path.as_deref(), annotated_path.to_str());
        assert_eq!(reopened.info.pages.len(), 2);
        assert_eq!(reopened.info.annotations.len(), 1);
        assert_eq!(reopened.info.annotations[0].contents.as_deref(), Some(note));
        assert_eq!(editor.words.tabs.len(), 1);
    });

    assert_eq!(fs::read(pdf_path).unwrap(), source_pdf.as_slice());
    assert_eq!(fs::read(word_path).unwrap(), source_word);
    assert_eq!(fs::read(broken_path).unwrap(), broken);
}

#[test]
fn capture_word() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_WORD_SCREENSHOTS") else {
        return Ok(());
    };
    for (name, width, height, dark) in [
        ("docs", 1300., 848., false),
        ("docs-dark", 1300., 848., true),
        ("docs-narrow", 390., 740., false),
        ("docs-narrow-dark", 390., 740., true),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(skaf_ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            skaf_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let window=cx.open_window(size(px(width),px(height)),|w,cx|{
            let e=cx.new(|cx|Editor::new(vec![],Preferences{follow_system:false,dark,..Default::default()},w,cx));
            e.update(cx,|editor,cx|{
                let mut s=skaf_docs::Session::new(skaf_docs::doc::Document::new());
                let text="Alpine field notes\nThe first snow settled across the western ridge overnight. By daybreak, the trail was clear enough to reach the lookout.\n\nObservations\nCloud cover lifted at 09:30. We recorded the temperature and wind direction at each station before returning to camp.";
                s.run("text.insert",&serde_json::json!({"text":text,"paragraphs":true})).unwrap();
                for title in ["Alpine field notes","Observations"]{
                    s.run("select.text",&serde_json::json!({"text":title})).unwrap();
                    s.run("para.style",&serde_json::json!({"style":"Heading 1"})).unwrap();
                }
                editor.add_word(Default::default(),s.doc,w,cx);
            });
            cx.new(|cx|Root::new(e,w,cx))
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("{name}.png")))?;
    }
    Ok(())
}

#[gpui::test]
fn proofing_and_local_letters_preserve_the_template(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    // Give the full inspector enough vertical space to exercise its buttons directly.
    let window = cx.open_window(size(px(1200.), px(2000.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        draw(v);
        let target = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(target.center(), Modifiers::default());
        draw(v);
    };
    draw(&mut view);
    view.simulate_input("The quick brwn fox.");
    view.update(|w, cx| {
        e.update(cx, |s, cx| {
            s.dispatch(Command::Word(Action::Run("review.spelling")), w, cx)
        })
    });
    draw(&mut view);
    view.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.selected_text(), "brwn"));
    click(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        assert!(
            !e.read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .contains("brwn")
        )
    });
    view.update(|w, cx| e.update(cx, |s, cx| s.dispatch(Command::SelectAll, w, cx)));
    draw(&mut view);
    view.simulate_input("Dear ");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.csv");
    std::fs::write(&path, "Name\nRavi\nZoë\n").unwrap();
    click(&mut view, "word-recipients");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    view.run_until_parked();
    click(&mut view, "word-merge-field-0");
    let source = view.update(|_, cx| e.read(cx).words.active.unwrap());
    click(&mut view, "word-merge");
    view.update(|_, cx| {
        let editor = e.read(cx);
        let tab = editor.word().unwrap();
        assert_eq!(editor.words.tabs.len(), 2);
        assert!(tab.session.dirty && tab.storage.path().is_none());
        let text = tab.session.doc.plain_text(StoryRef::Body);
        assert!(
            text.contains("Dear Ravi") && text.contains("Dear Zoë"),
            "{text:?}"
        );
        let template = &editor.words.tabs[&source];
        assert!(
            !template
                .session
                .doc
                .plain_text(StoryRef::Body)
                .contains("Ravi")
        );
        assert_eq!(template.session.merge.rows.len(), 2);
    });
}

#[gpui::test]
fn word_comment_reply_resolve_and_reopen(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(2400.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            let mut s = skaf_docs::Session::new(skaf_docs::doc::Document::from_text("Alpha gamma"));
            s.author = "Robin".to_owned();
            s.run("select.text", &json!({"text":"Alpha"})).unwrap();
            s.run("review.newComment", &json!({"text":"Check"}))
                .unwrap();
            editor.add_word(Default::default(), s.doc, w, cx);
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, name: &'static str| {
        draw(v);
        let at = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        v.simulate_click(at, Modifiers::default());
        draw(v);
    };
    click(&mut view, "word-reply-0");
    view.simulate_input("Discard this");
    click(&mut view, "word-cancel-reply-0");
    view.update(|_, cx| assert!(!e.read(cx).word().unwrap().session.dirty));
    click(&mut view, "word-reply-0");
    view.simulate_input("Checked the figures");
    click(&mut view, "word-post-0");
    view.update(|_, cx| {
        let session = &e.read(cx).word().unwrap().session;
        assert!(session.dirty);
        assert_eq!(session.doc.comments.len(), 2);
        let reply = &session.doc.comments[&1];
        assert_eq!(reply.parent, Some(0));
        assert_eq!(
            session
                .doc
                .plain_text(StoryRef::Part(reply.part))
                .trim_end(),
            "Checked the figures"
        );
    });
    for resolved in [true, false] {
        click(&mut view, "word-resolve-0");
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session.doc;
            assert_eq!(doc.comments[&0].resolved, resolved);
            assert!(doc.plain_text(StoryRef::Body).contains("Alpha gamma"));
        });
    }

    click(&mut view, "word-tool-Track changes");
    for (action, expected) in [
        ("word-tool-Reject all", "Alpha gamma"),
        ("word-tool-Accept all", "Alpha delta"),
    ] {
        view.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Run("caret.docEnd")), w, cx);
            });
        });
        draw(&mut view);
        view.simulate_keystrokes("shift-left shift-left shift-left shift-left shift-left");
        view.simulate_input("delta");
        click(&mut view, action);
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session.doc;
            assert_eq!(doc.plain_text(StoryRef::Body), expected);
            assert_eq!(doc.comments.len(), 2);
        });
    }
}

#[gpui::test]
fn word_copy_without_typed_extension_keeps_read_only_flavor(cx: &mut TestAppContext) {
    use std::fs;
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("example.docx");
    skaf_docs::Storage::default()
        .save(
            &source,
            &skaf_docs::doc::Document::from_text("Sample"),
            true,
        )
        .unwrap();
    let original = fs::read(&source).unwrap();
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(848.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for ext in ["docm", "dotm"] {
        // Exercise the extension guard independently of the package content.
        let path = source.with_extension(ext);
        fs::write(&path, &original).unwrap();
        let (storage, doc) = skaf_docs::Storage::open(&path, original.clone()).unwrap();
        assert!(storage.read_only());
        view.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.add_word(storage, doc, w, cx);
                editor.dispatch(Command::Save(true), w, cx);
            })
        });
        let copy = root.join(format!("copy-{ext}"));
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(copy.clone()));
        view.run_until_parked();
        assert_eq!(fs::read(copy.with_extension(ext)).unwrap(), original);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!copy.with_extension("docx").exists());
    }
}

#[gpui::test]
fn two_live_windows_exchange_unsaved_edits_and_detach(cx: &mut TestAppContext) {
    use std::time::Duration;
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let open = |cx: &mut TestAppContext| {
        let mut handle = None;
        let window = cx.open_window(size(px(1300.), px(2600.)), |w, cx| {
            let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::New(FileFormat::Docs), w, cx)
            });
            handle = Some(e.clone());
            Root::new(e, w, cx)
        });
        let mut v = VisualTestContext::from_window(window.into(), cx);
        v.update(|w, cx| w.draw(cx).clear(cx));
        (v, handle.unwrap())
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
    };
    let check = |v: &mut VisualTestContext, e: &gpui::Entity<Editor>, text: &str, dirty: bool| {
        v.update(|w, cx| {
            w.draw(cx).clear(cx);
            let editor = e.read(cx);
            let tab = editor.word().unwrap();
            assert_eq!(tab.session.doc.plain_text(StoryRef::Body), text);
            assert_eq!(tab.session.dirty, dirty);
            assert!(editor.dialog.is_none());
        });
    };
    let tick = |v: &mut VisualTestContext| {
        for _ in 0..3 {
            v.executor().advance_clock(Duration::from_millis(700));
            v.run_until_parked();
        }
    };
    let end = |v: &mut VisualTestContext, e: &gpui::Entity<Editor>| {
        v.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Run("caret.docEnd")), w, cx)
            })
        });
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("Shared.skaflive");
    let (mut a, alice) = open(cx);
    a.simulate_input("First");
    click(&mut a, "word-live-create");
    cx.simulate_new_path_selection(|_| Some(target.with_extension("")));
    a.run_until_parked();
    check(&mut a, &alice, "First", false);
    let (mut b, bob) = open(cx);
    click(&mut b, "word-live-join");
    cx.simulate_path_prompt_response(|opts| {
        assert!(opts.directories && !opts.files);
        Some(vec![target.clone()])
    });
    b.run_until_parked();
    check(&mut b, &bob, "First", false);
    end(&mut a, &alice);
    a.simulate_input(" — Café");
    check(&mut a, &alice, "First — Café", true);
    tick(&mut a);
    check(&mut b, &bob, "First — Café", false);
    end(&mut b, &bob);
    b.simulate_input(" 東京");
    tick(&mut b);
    check(&mut a, &alice, "First — Café 東京", false);
    click(&mut b, "word-live-leave");
    end(&mut b, &bob);
    b.simulate_input(" private");
    tick(&mut b);
    check(&mut b, &bob, "First — Café 東京 private", true);
    check(&mut a, &alice, "First — Café 東京", false);
    let (_, saved) = skaf_docs::live::Peer::join(&target).unwrap();
    assert_eq!(saved.plain_text(StoryRef::Body), "First — Café 東京");
    a.dispatch_action(crate::PreviousTab);
    check(&mut a, &alice, "First", true);
}
