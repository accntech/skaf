use super::*;

#[gpui::test]
fn proofing_and_autofill_preserve_the_template(cx: &mut TestAppContext) {
    let _proofing_guard = proofing_test_lock();
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    // Give the full inspector enough vertical space to exercise its buttons directly.
    let window = cx.open_window(size(px(1200.), px(2000.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let e = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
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
    click(&mut view, "word-panel-catalog-switch");
    draw(&mut view);
    view.simulate_input("The quick brwn fox.");
    draw(&mut view);
    let before = view.update(|_, cx| {
        let tab = e.read(cx).word().unwrap();
        (tab.session().sel.clone(), tab.viewport().scroll.offset().y)
    });
    click(&mut view, "word-panel-proof");
    view.run_until_parked();
    draw(&mut view);
    view.update(|_, cx| {
        let tab = e.read(cx).word().unwrap();
        assert_eq!(
            (tab.session().sel.clone(), tab.viewport().scroll.offset().y),
            before
        );
    });
    click(&mut view, "word-proof-issue-0");
    view.run_until_parked();
    draw(&mut view);
    view.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session().selected_text(), "brwn"));
    click(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        assert!(
            !e.read(cx)
                .word()
                .unwrap()
                .session()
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
    std::fs::write(&path, "Name,Amount\nRavi,4\nMorgan,\nZoë,5\n").unwrap();
    click(&mut view, "word-panel-back");
    click(&mut view, "word-panel-mail");
    click(&mut view, "word-autofill-source");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    view.run_until_parked();
    click(&mut view, "word-autofill-match");
    click(&mut view, "word-autofill-insert-0");
    view.simulate_input(", amount due: ");
    click(&mut view, "word-autofill-insert-1");
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::ClosePanel), w, cx)
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-autofill-preview").is_none());
    let paper = view.debug_bounds("word-paper").unwrap();
    let field_center = view.update(|_, cx| {
        e.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            assert!(tab.session().view.autofill_fields);
            let paragraph = tab
                .session()
                .doc
                .para(StoryRef::Body, &skaf_docs::doc::Path(vec![0]))
                .unwrap();
            let (offset, _) = paragraph.objects_with_offsets().next().unwrap();
            let start = skaf_docs::doc::Pos::body(0, offset);
            let end = skaf_docs::doc::Pos::body(0, offset + skaf_docs::doc::para::OBJ.len_utf8());
            let layout = tab.session_mut().layout();
            let before = layout.caret_on(&start, 0).unwrap();
            let after = layout.caret_on(&end, 0).unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
            let x = (before.x + after.x) * 0.5;
            let y = before.top + before.height * 0.5;
            assert_eq!(
                layout.autofill_field_hit(&tab.session().doc, 0, x, y, StoryRef::Body),
                Some(("Name".into(), start))
            );
            paper.origin + point(px(x * scale), px(y * scale))
        })
    });
    view.simulate_click(field_center, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-autofill-field-match").is_some());
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Run("format.bold")), w, cx);
            editor.dispatch(Command::Word(Action::Run("format.italic")), w, cx);
            let tab = editor.test_word_mut().unwrap();
            let (field_start, field_end) = tab.session().sel.ordered();
            assert_eq!(
                field_end.off - field_start.off,
                skaf_docs::doc::para::OBJ.len_utf8()
            );
            let paragraph = tab.session().doc.para_at(&field_start).unwrap();
            let field = paragraph.props_of_char(field_start.off);
            assert_eq!((field.bold, field.italic), (Some(true), Some(true)));
            assert_ne!(paragraph.props_of_char(0).bold, Some(true));

            let selection = tab.session().sel.clone();
            for (command, params) in [
                ("caret.docEnd", serde_json::json!({})),
                ("insert.pageBreak", serde_json::json!({})),
                (
                    "text.insert",
                    serde_json::json!({"text": "Page two amount: "}),
                ),
                (
                    "mailings.insertField",
                    serde_json::json!({"field": "Amount"}),
                ),
            ] {
                tab.session_mut().run(command, &params).unwrap();
            }
            tab.session_mut().set_selection(selection);
        });
    });
    let (source, template_state) = view.update(|_, cx| {
        let editor = e.read(cx);
        let session = editor.word().unwrap().session();
        (
            editor.active_word().unwrap(),
            (
                session.rev(),
                session.undo_history().len(),
                session.sel.clone(),
            ),
        )
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-navigation-list").is_some());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(75));
    view.run_until_parked();
    draw(&mut view);
    let second_page_thumbnail = |view: &mut VisualTestContext| {
        view.update(|_, cx| e.read(cx).word().unwrap().rendered_word_thumbnail(1))
    };
    let template_thumb = second_page_thumbnail(&mut view);
    click(&mut view, "word-autofill-preview");
    let preview_bar = view.debug_bounds("word-autofill-canvas-bar").unwrap();
    let dock = view.debug_bounds("word-page-toolbar").unwrap();
    for id in ["word-jump", "page-total"] {
        assert!(dock.contains(&view.debug_bounds(id).unwrap().center()));
    }
    assert!(view.debug_bounds("word-count").is_none());
    assert!(view.debug_bounds("word-proof-count").is_none());
    let close_preview = view.debug_bounds("word-autofill-close-preview").unwrap();
    assert!(preview_bar.contains(&close_preview.center()));
    assert!(preview_bar.bottom() <= view.debug_bounds("word-canvas").unwrap().top());
    assert!(close_preview.right() <= preview_bar.right());
    let preview = |view: &mut VisualTestContext| {
        view.update(|_, cx| e.read(cx).word().unwrap().rendered_word_page(0))
    };
    let first = preview(&mut view);
    view.run_until_parked();
    draw(&mut view);
    let first_thumb = second_page_thumbnail(&mut view);
    assert_ne!(first_thumb.as_bytes(0), template_thumb.as_bytes(0));
    assert!(view.debug_bounds("word-navigation-list").is_some());
    click(&mut view, "word-page-1");
    assert_eq!(
        view.debug_bounds("word-autofill-canvas-bar"),
        Some(preview_bar)
    );
    view.update(|_, cx| {
        let tab = e.read(cx).word().unwrap();
        assert_eq!(tab.viewport().view.page, 1);
        assert_eq!(tab.session().sel, template_state.2);
    });
    click(&mut view, "word-autofill-row-1");
    let second = preview(&mut view);
    assert_ne!(second.as_bytes(0), first.as_bytes(0));
    view.run_until_parked();
    draw(&mut view);
    assert!(second_page_thumbnail(&mut view).as_bytes(0) != first_thumb.as_bytes(0));
    click(&mut view, "word-autofill-print");
    view.update(|_, cx| assert!(e.read(cx).dialog.is_none()));
    click(&mut view, "word-autofill-select-all");
    click(&mut view, "word-autofill-print");
    view.update(|_, cx| assert!(e.read(cx).dialog.is_none()));
    click(&mut view, "word-autofill-include-1");
    click(&mut view, "word-autofill-close-preview");
    assert!(view.debug_bounds("word-autofill-canvas-bar").is_none());
    assert!(view.debug_bounds("word-autofill-include-1").is_some());
    assert!(std::sync::Arc::ptr_eq(
        &second_page_thumbnail(&mut view),
        &template_thumb,
    ));
    view.update(|w, cx| {
        let editor = e.read(cx);
        assert!(editor.focus.is_focused(w));
        assert_eq!(editor.word().unwrap().session().sel, template_state.2);
    });
    click(&mut view, "word-autofill-row-1");
    assert_eq!(preview(&mut view).as_bytes(0), second.as_bytes(0));
    click(&mut view, "word-autofill-step-1");
    assert!(
        view.debug_bounds("word-autofill-document-preview")
            .is_none()
    );
    assert!(std::sync::Arc::ptr_eq(
        &second_page_thumbnail(&mut view),
        &template_thumb,
    ));
    click(&mut view, "word-autofill-preview");
    assert!(view.debug_bounds("word-autofill-create").is_none());
    let separate = dir.path().join("separate");
    std::fs::create_dir(&separate).unwrap();
    let save_as_pdfs = |view: &mut VisualTestContext,
                        cx: &mut TestAppContext,
                        folder: Option<std::path::PathBuf>| {
        click(view, "word-autofill-save-pdfs");
        assert!(cx.did_prompt_for_paths());
        assert!(!cx.did_prompt_for_new_path());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.directories && !options.files && !options.multiple);
            assert_eq!(options.prompt.as_deref(), Some("Choose folder"));
            folder.map(|path| vec![path])
        });
        view.run_until_parked();
        draw(view);
    };
    save_as_pdfs(&mut view, cx, None);
    assert_eq!(std::fs::read_dir(&separate).unwrap().count(), 0);
    save_as_pdfs(&mut view, cx, Some(separate.clone()));
    let mut files = std::fs::read_dir(&separate)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(files.len(), 2);
    let mut exported = skaf_pdf_engine::Session::new();
    for (path, (record, expected)) in files.iter().zip([
        (1, ["Dear Ravi", "Page two amount: 4"]),
        (3, ["Dear Zoë", "Page two amount: 5"]),
    ]) {
        assert!(
            path.to_string_lossy()
                .ends_with(&format!(" - Record {record}.pdf"))
        );
        let bytes = std::sync::Arc::new(std::fs::read(path).unwrap());
        let id = exported.open("Autofill record", None, bytes, None).unwrap();
        let pdf = exported.get(id).unwrap();
        assert_eq!(pdf.info.pages.len(), 2);
        for (page, expected) in expected.into_iter().enumerate() {
            let text: String = pdf
                .text_blocks(page)
                .into_iter()
                .map(|block| block.text)
                .collect();
            assert!(text.contains(expected), "{text:?}");
            assert!(!text.contains("Morgan"));
        }
    }
    // An existing destination must survive a retry, with no extra PDFs or temp files.
    let original = std::fs::read(&files[0]).unwrap();
    save_as_pdfs(&mut view, cx, Some(separate.clone()));
    assert_eq!(std::fs::read_dir(&separate).unwrap().count(), 2);
    assert_eq!(std::fs::read(&files[0]).unwrap(), original);

    click(&mut view, "word-autofill-print");
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(180));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert!(matches!(editor.dialog.as_ref().unwrap().form, Form::Print));
        assert_eq!(editor.active_word(), Some(source));
        assert_eq!(editor.workspace.secondary.len(), 1);
    });
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    let output = dir.path().join("autofill-print.pdf");
    cx.simulate_new_path_selection(|_| Some(output.clone()));
    view.run_until_parked();
    draw(&mut view);
    assert!(
        view.debug_bounds("word-autofill-document-preview")
            .is_some()
    );
    let mut printed = skaf_pdf_engine::Session::new();
    let bytes = std::sync::Arc::new(std::fs::read(output).unwrap());
    let id = printed.open("Autofill print", None, bytes, None).unwrap();
    let job = printed.get(id).unwrap();
    assert_eq!(job.info.pages.len(), 4);
    for (page, expected) in [
        "Dear Ravi",
        "Page two amount: 4",
        "Dear Zoë",
        "Page two amount: 5",
    ]
    .into_iter()
    .enumerate()
    {
        let text = job
            .text_blocks(page)
            .into_iter()
            .map(|block| block.text)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains(expected), "Page {}: {text:?}", page + 1);
    }
    for (page, name) in [(0, "Ravi"), (2, "Zoë")] {
        let lines = job.text_lines(page);
        assert!(
            lines
                .iter()
                .any(|line| line.text.contains(name) && line.bold && line.italic),
            "The filled name {name} should retain both styles: {lines:?}"
        );
    }
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert_eq!(editor.active_word(), Some(source));
        assert_eq!(editor.workspace.secondary.len(), 1);
        let template = editor.workspace.secondary.get(source).unwrap().session();
        assert!(!template.doc.plain_text(StoryRef::Body).contains("Ravi"));
        assert_eq!(
            (
                template.rev(),
                template.undo_history().len(),
                template.sel.clone(),
            ),
            template_state
        );
    });
}

#[gpui::test]
fn status_bar_counts_findings_and_toggles_proof_with_pages_closed(cx: &mut TestAppContext) {
    use serde_json::json;

    let _proofing_guard = proofing_test_lock();
    let (editor, mut view) = open_proofing_test(cx, &["a apple.", "The brwn fox."]);
    view.simulate_accessibility_activation();
    let check_count = |view: &mut VisualTestContext, count: usize| {
        let tree = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let label = format!("Spelling and grammar, {count} issues");
        let buttons = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .map(|node| &node["aria"])
            .filter(|aria| aria["role"] == "Button");
        assert!(
            buttons
                .filter_map(|aria| aria["label"].as_str())
                .any(|name| name == label),
            "missing {label}"
        );
    };

    draw_proofing_test(&mut view);
    assert!(view.debug_bounds("word-proof-status").is_none());
    check_count(&mut view, 3);
    assert!(view.debug_bounds("word-navigation-list").is_none());
    let dock = view.debug_bounds("word-page-toolbar").unwrap();
    for id in ["word-count", "word-proof-count", "page-total"] {
        assert!(dock.contains(&view.debug_bounds(id).unwrap().center()));
    }
    check_count(&mut view, 3);

    click_proofing_test(&mut view, "word-proof-count");
    assert!(view.debug_bounds("word-proof-status").is_some());
    check_count(&mut view, 3);
    click_proofing_test(&mut view, "word-proof-count");
    assert!(view.debug_bounds("word-proof-status").is_none());
    check_count(&mut view, 3);

    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session.run("select.text", &json!({"text":"brwn"})).unwrap();
            session
                .run("text.insert", &json!({"text":"brown"}))
                .unwrap();
            cx.notify();
        });
    });
    draw_proofing_test(&mut view);
    view.executor().advance_clock(Duration::from_millis(150));
    draw_proofing_test(&mut view);
    check_count(&mut view, 2);
}

#[gpui::test]
fn proofing_suggestions_stay_with_the_displayed_finding(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;
    use skaf_docs::{Selection, doc::Pos};

    let _proofing_guard = proofing_test_lock();
    let (editor, mut view) = open_proofing_test(cx, &["The quick brwn fox.", "The quik dog."]);
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    let second_row = view.debug_bounds("word-proof-issue-1").unwrap();

    let release_a = view.update(|_, cx| editor.update(cx, |e, _| e.hold_word_proof_details()));
    click_proofing_test(&mut view, "word-proof-issue-0");
    assert!(view.debug_bounds("word-suggestion-0").is_none());
    assert_eq!(view.debug_bounds("word-proof-issue-1"), Some(second_row));
    let detail_bounds = view.debug_bounds("word-proof-detail").unwrap();
    let list_bounds = view.debug_bounds("word-proof-list").unwrap();

    let release_b = view.update(|_, cx| editor.update(cx, |e, _| e.hold_word_proof_details()));
    click_proofing_test(&mut view, "word-proof-issue-1");
    release_a.try_send(()).unwrap();
    draw_proofing_test(&mut view);
    assert!(view.debug_bounds("word-suggestion-0").is_none());
    assert_eq!(view.debug_bounds("word-proof-detail"), Some(detail_bounds));
    assert_eq!(view.debug_bounds("word-proof-list"), Some(list_bounds));

    release_b.try_send(()).unwrap();
    draw_proofing_test(&mut view);
    assert_eq!(view.debug_bounds("word-proof-detail"), Some(detail_bounds));
    assert_eq!(view.debug_bounds("word-proof-list"), Some(list_bounds));
    assert_eq!(view.debug_bounds("word-proof-issue-1"), Some(second_row));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            assert_eq!(session.selected_text(), "quik");
            session.set_selection(Selection::caret(Pos::body(0, 12)));
            cx.notify();
        });
    });
    draw_proofing_test(&mut view);
    click_proofing_test(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let text = session.doc.plain_text(StoryRef::Body);
        assert!(text.starts_with("The quick brwn fox.\n"));
        assert!(!text.contains("quik"), "{text:?}");
    });
}

#[gpui::test]
fn proofing_restarts_only_after_the_previous_scan_exits(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;

    let _proofing_guard = proofing_test_lock();
    let (editor, mut view) = open_proofing_test(cx, &["The quick brwn fox."]);
    // Discard the status bar's initial report so opening Proof starts a gated scan.
    draw_proofing_test(&mut view);
    let release_old = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.close_word_proof();
            e.hold_word_proof_scan()
        })
    });
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    proofing_panel(&mut view, &editor, Action::ClosePanel);

    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.text", &serde_json::json!({"text":"brwn"}))
                .unwrap();
            session
                .run("text.insert", &serde_json::json!({"text":"quik"}))
                .unwrap();
            cx.notify();
        });
    });
    let release_current = view.update(|_, cx| editor.update(cx, |e, _| e.hold_word_proof_scan()));
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    // Release the pending worker's gate first. A second worker running in
    // parallel would now publish while the old one is still held.
    release_current.try_send(()).unwrap();
    draw_proofing_test(&mut view);
    assert!(view.debug_bounds("word-proof-issue-0").is_none());

    release_old.try_send(()).unwrap();
    draw_proofing_test(&mut view);
    click_proofing_test(&mut view, "word-proof-issue-0");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().selected_text(),
            "quik"
        );
    });
}

#[gpui::test]
fn proofing_refreshes_after_undo_redo_and_dictionary_changes(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;

    let _proofing_guard = proofing_test_lock();
    let (editor, mut view) = open_proofing_test(cx, &["The xqzfrumblatq fox.", "The brwn dog."]);
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    click_proofing_test(&mut view, "word-proof-issue-1");
    let list_bounds = view.debug_bounds("word-proof-list").unwrap();
    let release = view.update(|_, cx| editor.update(cx, |e, _| e.hold_word_proof_scan()));
    click_proofing_test(&mut view, "word-suggestion-0");
    assert_eq!(view.debug_bounds("word-proof-list"), Some(list_bounds));
    assert!(view.debug_bounds("word-proof-issue-1").is_some());
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session().sel.clone());
    click_proofing_test(&mut view, "word-proof-issue-0");
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).word().unwrap().session().sel, selection);
    });
    release.try_send(()).unwrap();

    let finish_refresh = |view: &mut VisualTestContext| {
        draw_proofing_test(view);
        view.executor().advance_clock(Duration::from_millis(150));
        draw_proofing_test(view);
    };
    let dispatch = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        finish_refresh(view);
    };
    finish_refresh(&mut view);
    assert!(view.debug_bounds("word-proof-issue-0").is_some());
    assert!(view.debug_bounds("word-proof-issue-1").is_none());

    dispatch(&mut view, Command::Undo);
    assert!(view.debug_bounds("word-proof-issue-1").is_some());
    dispatch(&mut view, Command::Redo);
    assert!(view.debug_bounds("word-proof-issue-0").is_some());
    assert!(view.debug_bounds("word-proof-issue-1").is_none());

    // Model a dictionary change from outside this editor window. Use a word
    // unique to this test because ignored words are shared across windows.
    skaf_docs::Session::new(skaf_docs::doc::Document::new())
        .run(
            "review.ignoreAll",
            &serde_json::json!({"word":"xqzfrumblatq"}),
        )
        .unwrap();
    view.executor().advance_clock(Duration::from_millis(500));
    finish_refresh(&mut view);
    assert!(view.debug_bounds("word-proof-status").is_some());
    assert!(view.debug_bounds("word-proof-issue-0").is_none());
    assert!(view.debug_bounds("word-proof-next").is_none());
}

#[gpui::test]
fn adding_to_dictionary_clears_cached_spelling_marks_and_persists(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;
    use serde_json::json;
    use skaf_docs::proofing::{ProofKey, ProofSnapshot};

    let _proofing_guard = proofing_test_lock();
    let word = "Xqzvembrel";
    let paragraphs = ["The Xqzvembrel fox.", "The Xqzvembrel dog."];
    let (editor, mut view) = open_proofing_test_with_spelling(cx, &paragraphs, true);
    let dictionary = view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        tab.session().user_dict_path.clone().unwrap()
    });
    assert_eq!(
        dictionary,
        Preferences::config_dir()
            .unwrap()
            .join("skaf/custom-dictionary.txt")
    );
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    click_proofing_test(&mut view, "word-proof-issue-0");

    let page_state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let tab = editor.read(cx).word().unwrap();
            let page = tab.rendered_word_page(0);
            let has_red = page
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|bgra| {
                    let red = u16::from(bgra[2]);
                    red > u16::from(bgra[1]) + 30 && red > u16::from(bgra[0]) + 30
                });
            (tab.session().rev(), has_red)
        })
    };
    let (revision, has_red) = page_state(&mut view);
    assert!(has_red);
    click_proofing_test(&mut view, "word-proof-add");
    let updated = page_state(&mut view);
    let saved = std::fs::read_to_string(&dictionary).unwrap();

    // Reset the in-memory word without changing the profile file.
    skaf_docs::Session::new(skaf_docs::doc::Document::new())
        .run("file.options", &json!({"removeWords": [word]}))
        .unwrap();
    let (reopened, mut reopened_view) = open_proofing_test_with_spelling(cx, &paragraphs, true);
    let remaining = reopened_view.update(|_, cx| {
        reopened.update(cx, |editor, _| {
            let session = editor.test_word_mut().unwrap().session_mut();
            let report = ProofSnapshot::new(session, ProofKey::current(session))
                .unwrap()
                .scan(|| false)
                .unwrap();
            session
                .run("file.options", &json!({"removeWords": [word]}))
                .unwrap();
            report.issues.len()
        })
    });
    assert_eq!(updated, (revision, false));
    assert!(saved.lines().any(|entry| entry.eq_ignore_ascii_case(word)));
    assert_eq!(remaining, 0);
}

#[gpui::test]
fn proofing_next_distinguishes_grammar_findings_at_the_same_range(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;

    let _proofing_guard = proofing_test_lock();
    let (editor, mut view) = open_proofing_test(cx, &["a apple."]);
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    click_proofing_test(&mut view, "word-proof-issue-0");
    click_proofing_test(&mut view, "word-proof-next");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().selected_text(),
            "a"
        );
    });
    click_proofing_test(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        assert_eq!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .plain_text(StoryRef::Body),
            "an apple."
        );
    });
}

#[gpui::test]
fn proofing_groups_repeated_words_and_ignores_at_the_requested_scope(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;
    use skaf_docs::proofing::{ProofKey, ProofSnapshot};

    let _proofing_guard = proofing_test_lock();
    let paragraphs = ["The brwn fox.", "The brwn fox.", "The quik dog."];
    let (editor, mut view) = open_proofing_test(cx, &paragraphs);
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("review.proofing", &serde_json::json!({"value":true}))
                .unwrap();
        });
    });
    let live_underlines = |view: &mut VisualTestContext| {
        use skaf_docs::doc::props::Rgb;
        use skaf_docs::layout::display::{DisplayOptions, Draw, Stroke, page_display};

        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let session = editor.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let display = DisplayOptions {
                    spelling_exceptions: skaf_docs::proofing::spelling_display_exceptions(session),
                    ..Default::default()
                };
                page_display(&session.doc, &layout.pages[0], &display)
                    .iter()
                    .filter(|draw| {
                        matches!(
                            draw,
                            Draw::Line {
                                color: Rgb(224, 36, 36),
                                stroke: Stroke::Wave,
                                ..
                            }
                        )
                    })
                    .count()
            })
        })
    };
    assert_eq!(live_underlines(&mut view), 3);
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));

    let list = view.debug_bounds("word-proof-list").unwrap();
    let detail = view.debug_bounds("word-proof-detail").unwrap();
    let status = view.debug_bounds("word-proof-status").unwrap();
    let filter = view.debug_bounds("word-proof-filter").unwrap();
    let ignore_once = view.debug_bounds("word-proof-ignore-once").unwrap();
    let ignore_all = view.debug_bounds("word-proof-ignore").unwrap();
    let add = view.debug_bounds("word-proof-add").unwrap();
    let previous = view.debug_bounds("word-proof-previous").unwrap();
    let next = view.debug_bounds("word-proof-next").unwrap();
    assert!(status.bottom() <= filter.top());
    assert!(filter.bottom() <= detail.top());
    assert!(detail.bottom() <= list.top());
    assert!(
        status.size.height <= px(30.),
        "status count and navigation should stay on one row, got {:?}",
        status.size.height
    );
    assert!(
        (previous.top() - next.top()).abs() <= px(1.),
        "previous and next buttons should align vertically"
    );
    assert!(
        (ignore_once.top() - ignore_all.top()).abs() <= px(1.),
        "ignore once and ignore all should sit side by side"
    );
    assert!(
        (add.left() - ignore_once.left()).abs() <= px(1.),
        "Add to dictionary should align to the left edge, not center"
    );
    assert!(
        add.bottom() <= detail.bottom(),
        "Add to dictionary should remain visible without clipping"
    );
    assert!(view.debug_bounds("word-proof-issue-0").is_some());
    assert!(view.debug_bounds("word-proof-issue-1").is_none());
    assert!(view.debug_bounds("word-proof-issue-2").is_some());
    assert!(view.debug_bounds("word-proof-next-page").is_none());

    // Switching to Grammar filter hides spelling findings and shows the empty view.
    click_proofing_test(&mut view, "word-proof-filter-2");
    assert!(view.debug_bounds("word-proof-empty").is_some());
    assert!(view.debug_bounds("word-proof-issue-0").is_none());
    click_proofing_test(&mut view, "word-proof-filter-0");
    assert!(view.debug_bounds("word-proof-issue-0").is_some());

    click_proofing_test(&mut view, "word-proof-next");
    let remaining = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            ProofSnapshot::new(session, ProofKey::current(session))
                .unwrap()
                .scan(|| false)
                .unwrap()
                .issues
                .len()
        })
    };
    let refresh = |view: &mut VisualTestContext| {
        view.executor().advance_clock(Duration::from_millis(150));
        draw_proofing_test(view);
    };
    click_proofing_test(&mut view, "word-proof-ignore-once");
    assert_eq!(remaining(&mut view), 2);
    assert_eq!(live_underlines(&mut view), 2);
    refresh(&mut view);
    let undo_bar = view.debug_bounds("word-proof-undo-bar").unwrap();
    let undo_ignore = view.debug_bounds("word-proof-undo-ignore").unwrap();
    assert!(
        undo_ignore.right() <= undo_bar.right() && undo_ignore.left() > undo_bar.left(),
        "Undo button should sit on the right inside the inline undo bar"
    );
    click_proofing_test(&mut view, "word-proof-undo-ignore");
    assert_eq!(remaining(&mut view), 3);
    assert_eq!(live_underlines(&mut view), 3);
    refresh(&mut view);

    click_proofing_test(&mut view, "word-proof-issue-0");
    click_proofing_test(&mut view, "word-proof-ignore");
    assert_eq!(remaining(&mut view), 1);
    assert_eq!(live_underlines(&mut view), 1);
    refresh(&mut view);
    view.update(|_, cx| {
        let doc = editor.update(cx, |editor, _| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session.set_selection(skaf_docs::Selection::caret(skaf_docs::doc::Pos::body(0, 0)));
            let (result, _) =
                skaf_docs::proofing::run_next(session, &serde_json::json!({}), None).unwrap();
            assert_eq!(result["text"], "quik");
            session.doc.clone()
        });
        let another = skaf_docs::Session::new(doc);
        let report = ProofSnapshot::new(&another, ProofKey::current(&another))
            .unwrap()
            .scan(|| false)
            .unwrap();
        assert_eq!(report.issues.len(), 3);
    });
    click_proofing_test(&mut view, "word-proof-undo-ignore");
    assert_eq!(live_underlines(&mut view), 3);
}

#[gpui::test]
fn proofing_f7_shows_and_replaces_an_issue_beyond_the_list(cx: &mut TestAppContext) {
    use crate::word::DocsPanel;
    use skaf_docs::{Selection, doc::Pos};

    let _proofing_guard = proofing_test_lock();
    let text = format!("{}The quik dog.", "The brwn fox. ".repeat(500));
    let tail = text.rfind("quik").unwrap();
    let (editor, mut view) = open_proofing_test(cx, &[&text]);
    let release = view.update(|_, cx| editor.update(cx, |e, _| e.hold_word_proof_scan()));
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.word()
                .unwrap()
                .viewport()
                .scroll
                .set_offset(point(px(0.), px(-300.)));
            cx.notify();
        });
    });
    draw_proofing_test(&mut view);
    let snapshot = view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        (tab.session().sel.clone(), tab.viewport().scroll.offset().y)
    });
    assert!(snapshot.1 < px(0.));
    release.try_send(()).unwrap();
    draw_proofing_test(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(
            (tab.session().sel.clone(), tab.viewport().scroll.offset().y),
            snapshot
        );
    });
    let go_to_tail = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                e.test_word_mut()
                    .unwrap()
                    .session_mut()
                    .set_selection(Selection::caret(Pos::body(0, tail)));
                cx.notify();
            });
        });
        proofing_panel(view, &editor, Action::Run("review.spelling"));
    };
    go_to_tail(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().selected_text(),
            "quik"
        );
    });
    click_proofing_test(&mut view, "word-proof-next");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().selected_text(),
            "brwn"
        );
    });
    go_to_tail(&mut view);
    click_proofing_test(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        let text = editor
            .read(cx)
            .word()
            .unwrap()
            .session()
            .doc
            .plain_text(StoryRef::Body);
        assert!(!text.contains("quik"));
        assert!(text.ends_with(" dog."));
        assert_eq!(text.matches("brwn").count(), 500);
    });
}
