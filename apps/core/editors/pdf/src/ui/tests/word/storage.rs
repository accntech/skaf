use super::*;

#[gpui::test]
fn word_open_and_reopen_use_native_session(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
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
        assert_eq!(editor.workspace.secondary.len(), 1);
        assert!(editor.workspace.primary.session.docs().is_empty());
        assert_eq!(
            editor
                .word()
                .unwrap()
                .session()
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
        let at = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        v.simulate_click(at, Modifiers::default());
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    assert!(v.debug_bounds("word-page-1").is_none());
    click(&mut v, "word-pages");
    let list = v.debug_bounds("word-navigation-list").unwrap();
    let target = v.debug_bounds("word-page-1").unwrap().center();
    v.simulate_event(gpui::ScrollEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), list.center().y - target.y)),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    click(&mut v, "word-page-1");
    assert!(v.debug_bounds("word-page-1").is_none());
    let canvas = v.debug_bounds("word-canvas").unwrap();
    assert!(canvas.contains(&v.debug_bounds("word-paper").unwrap().center()));
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session().page_hint, 1));
    click(&mut v, "word-previous");
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session().page_hint, 0));
    click(&mut v, "word-next");
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session().page_hint, 1));

    click(&mut v, "word-inspector");
    v.dispatch_action(crate::Find);
    v.update(|w, cx| w.draw(cx).clear(cx));
    v.simulate_input("Second");
    v.simulate_keystrokes("enter");
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tab = e.read(cx).word().unwrap();
        assert_eq!(tab.session().selected_text(), "Second");
        assert!(!tab.session().dirty);
    });
    click(&mut v, "word-panel-close");
    click(&mut v, "zoom");
    select_menu_item_by_label(&mut v, "Zoom in");
    v.simulate_keystrokes("enter");
    v.run_until_parked();
    v.update(|w, cx| w.draw(cx).clear(cx));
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
        assert_eq!(
            e.read(cx).word().unwrap().session().selected_text(),
            "Second"
        );
    });
    assert_eq!(v.debug_bounds("word-paper").unwrap().size, zoomed);
    v.dispatch_action(crate::PreviousTab);
    v.update(|_, cx| assert!(e.read(cx).doc().is_some()));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[gpui::test]
fn word_native_save_panel_and_reopen_through_picker_recent_and_drop(cx: &mut TestAppContext) {
    use crate::commands::Pick;
    use ::ui::home::Format;
    use std::fs;

    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let path = root.join("Résumé.docx");
    let exported = root.join("Word preview.pdf");
    cx.update(|cx| {
        ::ui::init(cx);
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
            assert_eq!(tab.session().dirty, cancelled);
            assert_eq!(tab.storage().path(), (!cancelled).then_some(path.as_path()));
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

    dispatch(&mut view, Command::Word(Action::Export));
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(exported.with_extension("")));
    view.run_until_parked();
    assert!(fs::read(&exported).unwrap().starts_with(b"%PDF-"));
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.workspace.primary.session.docs().is_empty());
        assert_eq!(
            editor.word().unwrap().storage().path(),
            Some(path.as_path())
        );
    });

    for route in ["picker", "recent", "drop"] {
        let id = view.update(|_, cx| e.read(cx).active_word().unwrap());
        dispatch(&mut view, Command::Word(Action::Close(id)));
        view.update(|_, cx| assert!(e.read(cx).workspace.secondary.is_empty()));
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
            assert!(
                editor.workspace.primary.session.docs().is_empty(),
                "{route}"
            );
            assert_eq!(editor.workspace.secondary.len(), 1, "{route}");
            assert_eq!(tab.session().doc.plain_text(StoryRef::Body), "Résumé Ω");
            assert!(!tab.session().dirty);
        });
        assert_eq!(fs::read(&path).unwrap(), saved, "{route}");
    }

    let id = view.update(|_, cx| e.read(cx).active_word().unwrap());
    dispatch(&mut view, Command::Word(Action::Run("caret.docEnd")));
    redraw(&mut view);
    view.simulate_input(" updated");
    dispatch(&mut view, Command::Word(Action::Close(id)));
    dispatch(&mut view, Command::Accept);
    view.run_until_parked();
    view.update(|_, cx| assert!(e.read(cx).workspace.secondary.is_empty()));
    let (_, updated) = skaf_docs::Storage::open(&path, fs::read(&path).unwrap()).unwrap();
    assert_eq!(updated.plain_text(StoryRef::Body), "Résumé Ω updated");
}

#[gpui::test]
fn autofill_search_and_bulk_selection_preserve_the_print_batch(cx: &mut TestAppContext) {
    use std::fmt::Write as _;

    cx.update(|cx| {
        ::ui::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workshop.csv");
    let mut csv =
        String::from("Name,Workshop,Session\nRavi,Marbling,Friday\nZoë,Bookbinding,Thursday\n");
    for row in 2..2503 {
        writeln!(csv, "Participant {row},Letterpress,Wednesday").unwrap();
    }
    csv.push_str("Ari,Bookbinding,Thursday\n");
    std::fs::write(&path, csv).unwrap();

    let mut editor = None;
    let window = cx.open_window(size(px(1200.), px(1000.)), |w, cx| {
        let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
        session
            .run("text.insert", &serde_json::json!({"text":"Dear "}))
            .unwrap();
        session
            .run("mailings.insertField", &serde_json::json!({"field":"Name"}))
            .unwrap();
        let shell = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        shell.update(cx, |e, cx| {
            e.add_word(Default::default(), session.doc, w, cx);
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Mail)),
                w,
                cx,
            );
        });
        editor = Some(shell.clone());
        Root::new(shell, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        draw(v);
        let target = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(target.center(), Modifiers::default());
        draw(v);
    };
    let undo = |v: &mut VisualTestContext| {
        v.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        });
        draw(v);
    };
    click(&mut view, "word-autofill-source");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    click(&mut view, "word-autofill-match");
    click(&mut view, "word-autofill-preview");

    click(&mut view, "word-autofill-print");
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
    click(&mut view, "word-autofill-select-all");
    click(&mut view, "word-autofill-row-0");
    view.simulate_keystrokes("end");
    draw(&mut view);
    let list = view.debug_bounds("word-autofill-results").unwrap();
    let card = view.debug_bounds("word-autofill-selection-card").unwrap();
    assert!(view.debug_bounds("word-autofill-undo-notice").is_none());
    assert!((card.bottom() - list.bottom() - px(1.)).abs() <= px(0.5));
    assert!(
        view.debug_bounds("word-autofill-row-2503")
            .unwrap()
            .bottom()
            <= list.bottom()
    );
    view.simulate_keystrokes("home");
    undo(&mut view);
    click(&mut view, "word-autofill-include-0");
    view.simulate_keystrokes("end");
    draw(&mut view);
    assert!(view.debug_bounds("word-autofill-row-2503").is_some());
    view.simulate_keystrokes("home");
    draw(&mut view);
    assert!(view.debug_bounds("word-autofill-row-0").is_some());
    click(&mut view, "word-autofill-search");
    assert_eq!(
        view.debug_bounds("word-autofill-search")
            .unwrap()
            .size
            .height,
        px(38.)
    );
    view.update(|_, cx| cx.set_reduce_motion(false));
    draw(&mut view);
    view.simulate_input("bookbinding thursday");
    draw(&mut view);
    assert!(view.debug_bounds("word-autofill-row-0").is_none());
    assert!(view.debug_bounds("word-autofill-row-1").is_some());
    assert!(view.debug_bounds("word-autofill-row-2503").is_some());
    assert!(
        view.debug_bounds("word-autofill-outgoing-results")
            .is_some()
    );
    view.executor().advance_clock(Duration::from_millis(180));
    draw(&mut view);
    assert!(
        view.debug_bounds("word-autofill-outgoing-results")
            .is_none()
    );
    view.update(|_, cx| cx.set_reduce_motion(true));

    click(&mut view, "word-autofill-select-all");
    click(&mut view, "word-autofill-selected");
    assert!(view.debug_bounds("word-autofill-row-0").is_none());
    assert!(view.debug_bounds("word-autofill-row-1").is_some());
    assert!(view.debug_bounds("word-autofill-row-2503").is_some());
    undo(&mut view);
    assert!(view.debug_bounds("word-autofill-row-0").is_none());
    assert!(view.debug_bounds("word-autofill-row-1").is_none());
    assert!(view.debug_bounds("word-autofill-row-2503").is_none());
    click(&mut view, "word-autofill-all-rows");
    assert!(view.debug_bounds("word-autofill-row-0").is_none());
    assert!(view.debug_bounds("word-autofill-row-1").is_some());
    assert!(view.debug_bounds("word-autofill-row-2503").is_some());
    click(&mut view, "word-autofill-select-all");
    click(&mut view, "word-autofill-selected");
    click(&mut view, "word-autofill-show-all-selected");
    for id in [
        "word-autofill-row-0",
        "word-autofill-row-1",
        "word-autofill-row-2503",
    ] {
        assert!(view.debug_bounds(id).is_some(), "missing {id}");
    }
    assert!(view.debug_bounds("word-autofill-row-2").is_none());

    click(&mut view, "word-autofill-clear-selection");
    assert!(view.debug_bounds("word-autofill-row-0").is_none());
    assert!(view.debug_bounds("word-autofill-clear-selection").is_none());
    let empty = view.debug_bounds("word-autofill-empty-results").unwrap();
    let card = view.debug_bounds("word-autofill-selection-card").unwrap();
    assert!(view.debug_bounds("word-autofill-undo-notice").is_none());
    assert!(card.bottom() - empty.bottom() <= px(2.));
    undo(&mut view);
    assert!(view.debug_bounds("word-autofill-row-0").is_some());
    assert!(view.debug_bounds("word-autofill-row-1").is_some());
    assert!(view.debug_bounds("word-autofill-row-2503").is_some());

    let from = view
        .debug_bounds("word-inspector-divider")
        .unwrap()
        .center();
    let to = point(px(1190.), from.y);
    let modifiers = Modifiers::default();
    view.simulate_mouse_down(from, MouseButton::Left, modifiers);
    view.simulate_mouse_move(to, MouseButton::Left, modifiers);
    draw(&mut view);
    view.simulate_mouse_move(to, MouseButton::Left, modifiers);
    view.simulate_mouse_up(to, MouseButton::Left, modifiers);
    draw(&mut view);
    let stepper = view.debug_bounds("word-autofill-stepper").unwrap();
    let preview = view.debug_bounds("word-autofill-step-2").unwrap();
    let toolbar = view.debug_bounds("word-autofill-list-toolbar").unwrap();
    let row_filter = view.debug_bounds("word-autofill-row-filter").unwrap();
    let search = view.debug_bounds("word-autofill-search").unwrap();
    let result_count = view.debug_bounds("word-autofill-result-count").unwrap();
    let clear = view.debug_bounds("word-autofill-clear-selection").unwrap();
    let selected = view.debug_bounds("word-autofill-selected").unwrap();
    assert!(stepper.size.width < px(224.));
    assert!(preview.right() <= stepper.right());
    assert!(search.top() >= toolbar.top() && search.bottom() <= toolbar.bottom());
    assert!(search.left() >= toolbar.left() && search.right() <= toolbar.right());
    assert!(row_filter.left() >= toolbar.left() && row_filter.right() <= toolbar.right());
    assert!(result_count.left() >= row_filter.right() && result_count.right() <= toolbar.right());
    assert!(clear.top() >= toolbar.bottom());
    assert!(selected.top() >= toolbar.top() && selected.bottom() <= toolbar.bottom());
    assert!(selected.left() >= toolbar.left() && selected.right() <= toolbar.right());

    view.simulate_resize(size(px(390.), px(1200.)));
    click(&mut view, "word-autofill-view-document");
    assert!(
        view.debug_bounds("word-autofill-document-preview")
            .is_some()
    );
    click(&mut view, "word-autofill-back-to-rows");
    assert!(view.debug_bounds("word-autofill-row-0").is_some());
    click(&mut view, "word-autofill-view-document");
    click(&mut view, "word-autofill-close-preview");
    assert!(view.debug_bounds("word-autofill-row-0").is_some());
    assert!(view.debug_bounds("word-autofill-canvas-bar").is_none());
    view.simulate_input("Updated: ");
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let text = editor
            .word()
            .unwrap()
            .session()
            .doc
            .plain_text(StoryRef::Body);
        assert!(text.contains("Updated: "), "{text:?}");
    });
    click(&mut view, "word-autofill-print");
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
    click(&mut view, "word-autofill-row-0");
    assert!(
        view.debug_bounds("word-autofill-document-preview")
            .is_some()
    );

    view.simulate_resize(size(px(320.), px(320.)));
    draw(&mut view);
    let inspector = view.debug_bounds("word-inspector-scroll").unwrap();
    let list = view.debug_bounds("word-autofill-results").unwrap();
    view.simulate_event(gpui::ScrollEvent {
        position: inspector.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), inspector.origin.y - list.origin.y)),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    draw(&mut view);
    let row = view.debug_bounds("word-autofill-include-0").unwrap();
    assert!(
        inspector.contains(&row.center()),
        "inspector {inspector:?}, row {row:?}"
    );
    reveal_in_inspector(&mut view, "word-autofill-print");
    let dock = view.debug_bounds("word-page-toolbar").unwrap();
    assert!(inspector.bottom() <= dock.top());
}

#[gpui::test]
fn word_copy_without_typed_extension_keeps_read_only_flavor(cx: &mut TestAppContext) {
    use std::fs;
    cx.update(|cx| {
        ::ui::init(cx);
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
fn docs_restores_opted_in_page_and_zoom_without_changing_the_file(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("Reading.docx");
    let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
    session
        .run("insert.pageBreak", &serde_json::json!({}))
        .unwrap();
    session
        .run("text.insert", &serde_json::json!({"text":"Second"}))
        .unwrap();
    skaf_docs::Storage::default()
        .save(&path, &session.doc, true)
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.remember_page = true;
        prefs.reading.remember_zoom = true;
        prefs.editing.landscape = true;
        let editor = cx.new(|cx| Editor::new(vec![path.clone()], prefs, w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.dispatch_action(crate::NextPage);
    view.dispatch_action(crate::ActualSize);
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        editor.update(cx, |e, cx| {
            e.flush_reading_history();
            let id = e.active_word().unwrap();
            e.dispatch(Command::Word(Action::Close(id)), w, cx);
            e.prefs = Preferences::load();
            e.dispatch(Command::Recent(path.clone()), w, cx);
        });
    });
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tab = editor.read(cx).word().unwrap();
        assert!(tab.viewport().view.continuous);
        assert_eq!(tab.viewport().view.page, 1);
        assert_eq!(tab.session().page_hint, 1);
        assert_eq!(tab.viewport().view.zoom, crate::Zoom::Scale(1.));
        assert!(!tab.session().doc.last_section.landscape && !tab.session().dirty);
    });
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[gpui::test]
fn word_paragraph_steppers_and_lists_respect_read_only_documents(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protected.docx");
    skaf_docs::Storage::default()
        .save(&path, &skaf_docs::doc::Document::from_text("Sample"), true)
        .unwrap();
    let (storage, doc) =
        skaf_docs::Storage::open(&path.with_extension("docm"), std::fs::read(path).unwrap())
            .unwrap();
    assert!(storage.read_only());
    view.simulate_resize(size(px(926.), px(980.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.add_word(storage, doc, w, cx);
        });
        w.draw(cx).clear(cx);
    });
    let revision = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.read(cx).word().unwrap().session().rev())
    };
    let original = revision(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Format)),
                w,
                cx,
            )
        });
        w.draw(cx).clear(cx);
    });
    for id in ["word-format-before-increase", "word-format-after-increase"] {
        let button = view.debug_bounds(id).unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        view.run_until_parked();
        assert_eq!(revision(&mut view), original);
    }
    view.simulate_resize(size(px(1300.), px(980.)));
    view.update(|w, cx| w.draw(cx).clear(cx));
    for (button, picker) in [
        ("word-bullets", "word-bullet-picker"),
        ("word-numbering", "word-number-picker"),
        ("word-multilevel", "word-multilevel-picker"),
    ] {
        assert!(view.debug_bounds(picker).is_none());
        let bounds = view.debug_bounds(button).unwrap();
        view.simulate_click(bounds.center(), Modifiers::default());
        view.run_until_parked();
        assert!(view.debug_bounds("word-list-gallery").is_none());
        assert_eq!(revision(&mut view), original);
    }
}

#[gpui::test]
fn closing_a_save_toast_over_the_word_ruler_does_not_edit_the_document(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::ActualSize);
    let revision = view.update(|w, cx| {
        let revision = editor.update(cx, |e, cx| {
            e.message("Saved Word Mail Merge Sample.docx", cx);
            e.word().unwrap().session().rev()
        });
        w.draw(cx).clear(cx);
        revision
    });
    let close = view.debug_bounds("toast-close").unwrap().center();
    let ruler = view.debug_bounds("word-ruler-text").unwrap();
    assert!(
        ruler.contains(&close),
        "close button at {close:?} must overlap the ruler at {ruler:?}"
    );

    view.simulate_click(close, Modifiers::default());
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.notices.toast().is_none());
        assert_eq!(e.word().unwrap().session().rev(), revision);
        w.draw(cx).clear(cx);
    });

    view.simulate_click(close, Modifiers::default());
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_ne!(tab.session().rev(), revision);
    });
}

#[gpui::test]
fn word_save_notice_stays_inside_the_active_document(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let (storage, doc) = skaf_docs::Storage::open(
        std::path::Path::new("Imported.rtf"),
        br"{\rtf1\ansi Sample}".to_vec(),
    )
    .unwrap();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.add_word(storage, doc, w, cx));
        w.draw(cx).clear(cx);
    });
    let strip = view.debug_bounds("document-strip").unwrap();
    let notice = view.debug_bounds("word-save-notice").unwrap();
    let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
    assert_eq!(notice.left(), ruler.left());
    assert_eq!(notice.right(), ruler.right());
    assert!((notice.top() - strip.bottom()).abs() <= px(1.));
    assert_eq!(notice.bottom(), ruler.top());

    let first = view.debug_bounds("word-document-1").unwrap();
    view.simulate_click(first.center(), Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-save-notice").is_none());
    assert_eq!(view.debug_bounds("document-strip").unwrap(), strip);
}

#[gpui::test]
fn word_save_notice_dismissal_is_local_to_the_open_tab(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let open = |view: &mut VisualTestContext, name: &str| {
        let (storage, doc) =
            skaf_docs::Storage::open(std::path::Path::new(name), br"{\rtf1\ansi Sample}".to_vec())
                .unwrap();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.add_word(storage, doc, w, cx));
            w.draw(cx).clear(cx);
        });
    };
    view.simulate_resize(size(px(320.), px(740.)));
    open(&mut view, "First.rtf");
    let narrow = view.debug_bounds("word-save-notice").unwrap();
    let close = view.debug_bounds("word-dismiss-save-notice").unwrap();
    assert!(close.right() <= narrow.right() && close.left() > narrow.center().x);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    view.simulate_click(close.center(), Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert!(editor.read(cx).focus.is_focused(w));
        assert!(!editor.read(cx).word().unwrap().session().dirty);
    });
    assert!(view.debug_bounds("word-save-notice").is_none());
    assert_eq!(
        view.debug_bounds("word-canvas").unwrap().top(),
        canvas.top() - narrow.size.height
    );

    view.simulate_resize(size(px(1100.), px(760.)));
    open(&mut view, "Second.rtf");
    let wide = view.debug_bounds("word-save-notice").unwrap();
    assert!(narrow.size.height > wide.size.height);
    let first = view.debug_bounds("word-document-2").unwrap();
    view.simulate_click(first.center(), Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-save-notice").is_none());
}

#[gpui::test]
fn word_edit_copy_keeps_the_source_tab_read_only(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.docx");
    skaf_docs::Storage::default()
        .save(
            &path,
            &skaf_docs::doc::Document::from_text("Original"),
            true,
        )
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let (storage, doc) =
        skaf_docs::Storage::open(&path.with_extension("docm"), original.clone()).unwrap();
    let source = view.update(|w, cx| {
        editor.update(cx, |e, cx| e.add_word(storage, doc, w, cx));
        w.draw(cx).clear(cx);
        editor.read(cx).active_word().unwrap()
    });
    let edit = view.debug_bounds("word-edit-copy").unwrap();
    view.simulate_click(edit.center(), Modifiers::default());
    view.update(|_, cx| {
        let shell = editor.read(cx);
        assert_ne!(shell.active_word(), Some(source));
        assert!(
            shell
                .workspace
                .secondary
                .get(source)
                .unwrap()
                .storage()
                .read_only()
        );
        let copy = shell.word().unwrap();
        assert!(!copy.storage().read_only() && copy.storage().path().is_none());
        assert_eq!(copy.session().doc.plain_text(StoryRef::Body), "Original");
    });
    assert_eq!(std::fs::read(path).unwrap(), original);
}
