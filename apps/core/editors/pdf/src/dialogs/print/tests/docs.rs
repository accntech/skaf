use super::*;
use serde_json::json;
use skaf_docs_ui::extensions::WordEditorExt;

fn open_docs(
    cx: &mut TestAppContext,
    doc: skaf_docs::doc::Document,
    setup_tab: impl FnOnce(&mut Editor, &mut gpui::Window, &mut gpui::Context<Editor>),
) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
        crate::menus::install(cx, Default::default());
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(850.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            editor.add_word(skaf_docs::Storage::default(), doc, w, cx);
            setup_tab(&mut editor, w, cx);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    draw(&mut view);
    (view, editor.unwrap())
}

#[gpui::test]
fn docs_print_opens_from_shortcut_and_word_command_and_uses_docs_layout(cx: &mut TestAppContext) {
    let text = ["One", "Two", "Three", "Four"].join("\u{c}");
    let doc = skaf_docs::doc::Document::from_text(&text);
    let (mut view, editor) = open_docs(cx, doc, |_, _, _| {});

    assert!(view.debug_bounds("word-print").is_some());
    view.update(|_, _| {
        let matches = crate::dialogs::menu::matching_tools(false, true, "print");
        assert!(
            matches.iter().any(
                |(_, title, cmd)| *title == "Print" && matches!(cmd, Command::Ask(Form::Print))
            )
        );
    });

    // Open via keyboard shortcut (Cmd+P / Ctrl+P).
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-p"
    } else {
        "ctrl-p"
    });
    settle(&mut view);

    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.is_docs());
        assert!(s.match_document);
        assert!(s.options.mode == Mode::Size);
        assert_eq!(s.options.sizing, super::super::SizeMode::Actual);
        assert_eq!(s.prepared.as_ref().unwrap().sheets().len(), 4);
        assert!(s.action(cx).1);
        assert!(s.autofill_summary().is_none());
    });

    // Docs shows Single / Multiple / Booklet, no Poster, no Orientation in Single, no Print markup on clean doc.
    assert!(view.debug_bounds("Single").is_some());
    assert!(view.debug_bounds("Multiple").is_some());
    assert!(view.debug_bounds("Booklet").is_some());
    assert!(view.debug_bounds("Poster").is_none());
    assert!(view.debug_bounds("Portrait").is_none());
    assert!(view.debug_bounds("Landscape").is_none());
    assert!(view.debug_bounds("print-markup").is_none());
    assert!(view.debug_bounds("print-selection").is_none());
    assert!(view.debug_bounds("Collate").is_none());

    // Switching to Multiple reveals Sheet orientation and reduces sheet count.
    click(&mut view, "Multiple");
    settle(&mut view);
    assert!(view.debug_bounds("Portrait").is_some());
    assert!(view.debug_bounds("Landscape").is_some());
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx))
                .prepared
                .as_ref()
                .unwrap()
                .sheets()
                .len(),
            2
        );
    });

    // Close and open via Docs engine `file.print` UI request.
    click(&mut view, "cancel");
    view.update(|w, cx| {
        assert!(editor.read(cx).dialog.is_none());
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(crate::word::Action::Run("file.print")), w, cx);
        });
    });
    settle(&mut view);
    view.update(|_, cx| {
        assert!(setup(editor.read(cx)).is_docs());
        assert!(setup(editor.read(cx)).prepared.is_some());
    });
}

#[gpui::test]
fn autofill_print_counts_records_and_rendered_pages_before_imposition(cx: &mut TestAppContext) {
    let template = skaf_docs::doc::Document::from_text("Template");
    let (mut view, editor) = open_docs(cx, template, |_, _, _| {});
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let text = ["One", "Two", "Three", "Four"].join("\u{c}");
            let batch = skaf_docs::doc::Document::from_text(&text);
            editor.show_autofill_print(batch, 2, w, cx);
            assert_eq!(
                setup(editor).autofill_summary().as_deref(),
                Some("2 records")
            );
        });
    });

    settle(&mut view);
    assert!(view.debug_bounds("autofill-print-summary").is_some());
    click(&mut view, "Multiple");
    settle(&mut view);
    view.update(|_, cx| {
        let setup = setup(editor.read(cx));
        assert_eq!(setup.prepared.as_ref().unwrap().sheets().len(), 2);
        assert_eq!(
            setup.autofill_summary().as_deref(),
            Some("2 records · 4 pages in batch")
        );
    });

    view.simulate_resize(size(px(320.), px(320.)));
    click(&mut view, "Preview");
    let summary = view.debug_bounds("autofill-print-summary").unwrap();
    let accept = view.debug_bounds("accept").unwrap();
    let card = view.debug_bounds("dialog-card").unwrap();
    assert!(card.contains(&summary.center()));
    assert!(card.contains(&accept.center()));
    assert!(summary.right() <= accept.left() || summary.bottom() <= accept.top());
}

#[gpui::test]
fn docs_print_markup_selection_and_collate_follow_document_and_copies(cx: &mut TestAppContext) {
    let text = ["First page", "Second page", "Third page"].join("\u{c}");
    let doc = skaf_docs::doc::Document::from_text(&text);
    let (mut view, editor) = open_docs(cx, doc, |editor, _, _| {
        let tab = editor.test_word_mut().unwrap();
        tab.session_mut().prefs.print_markup = true;
        tab.session_mut()
            .run("review.newComment", &json!({"text": "Check totals"}))
            .unwrap();
        // Select across pages 2 and 3.
        let layout = tab.session_mut().layout();
        let start = layout
            .hit(1, 0., 0., skaf_docs::doc::StoryRef::Body)
            .unwrap();
        let end = layout
            .hit(2, 50., 0., skaf_docs::doc::StoryRef::Body)
            .unwrap();
        tab.session_mut()
            .set_selection(skaf_docs::Selection::new(start, end));
    });

    click(&mut view, "word-print");
    settle(&mut view);

    // Print markup and Selected pages (2–3) are both shown.
    assert!(view.debug_bounds("print-markup").is_some());
    assert!(view.debug_bounds("print-selection").is_some());
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.selection, vec![1, 2]);
        assert!(s.docs.as_ref().unwrap().markup);
    });

    // Selecting Selected pages prints only pages 2 and 3.
    click(&mut view, "print-selection");
    settle(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx))
                .prepared
                .as_ref()
                .unwrap()
                .sheets()
                .len(),
            2
        );
    });

    // Toggle Print markup off and verify it re-renders cleanly.
    click(&mut view, "print-markup");
    settle(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.docs.as_ref().unwrap().markup);
        assert!(s.prepared.is_some());
    });

    // Add a physical printer: Collate stays hidden at 1 copy, appears at 2 copies.
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let s = editor.print_setup().unwrap();
            s.printers = vec![pdf::spool::Printer {
                name: "Office".into(),
                description: "Office Laser".into(),
                default: true,
                two_sided: Some(true),
            }];
            s.discovering = None;
            s.load_printer(Some(0), &Default::default(), w, cx);
            editor.refresh_print(w, cx);
            cx.notify();
        });
    });
    settle(&mut view);
    assert!(view.debug_bounds("Collate").is_none());
    view.update(|_, cx| {
        let (_, details) = setup(editor.read(cx)).job_summary(cx);
        assert!(!details.contains("Collated"), "{details}");
    });

    click(&mut view, "copies-more");
    draw(&mut view);
    assert!(view.debug_bounds("Collate").is_some());
    view.update(|_, cx| {
        let (_, details) = setup(editor.read(cx)).job_summary(cx);
        assert!(details.contains("2 copies"), "{details}");
        assert!(details.contains("Collated"), "{details}");
    });

    click(&mut view, "Collate");
    click(&mut view, "print-option-1");
    draw(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.collate());
        let (_, details) = s.job_summary(cx);
        assert!(details.contains("Uncollated"), "{details}");
    });
}

#[gpui::test]
fn docs_print_save_pdf_keeps_links_and_remembers_range(cx: &mut TestAppContext) {
    let doc = skaf_docs::doc::Document::from_text(&["Alpha", "Beta", "Gamma"].join("\u{c}"));
    let (mut view, editor) = open_docs(cx, doc, |editor, _, _| {
        let tab = editor.test_word_mut().unwrap();
        tab.session_mut()
            .run(
                "insert.link",
                &json!({"url": "https://example.org", "text": "Reference"}),
            )
            .unwrap();
    });

    click(&mut view, "word-print");
    settle(&mut view);

    // Save as PDF preserves links.
    let saved = view.update(|_, cx| {
        let bytes = setup(editor.read(cx))
            .prepared
            .as_ref()
            .unwrap()
            .pdf()
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    });
    assert!(saved.contains("/Annots") && saved.contains("/Link"));

    // Enter a custom range, save to disk, and verify the range is remembered on reopen.
    click(&mut view, "Range");
    view.simulate_input("1-2");
    settle(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx))
                .prepared
                .as_ref()
                .unwrap()
                .sheets()
                .len(),
            2
        );
    });

    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("doc-print.pdf");
    cx.simulate_new_path_selection(|_| Some(out.clone()));
    view.run_until_parked();
    assert!(std::fs::read(&out).unwrap().starts_with(b"%PDF"));

    view.update(|_, cx| {
        assert!(editor.read(cx).dialog.is_none());
        assert_eq!(editor.read(cx).word().unwrap().print_range(), Some("1-2"));
    });

    // Reopen and verify the remembered range is restored.
    click(&mut view, "word-print");
    settle(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx))
                .fields
                .range
                .read(cx)
                .value()
                .as_ref(),
            "1-2"
        );
    });
}

#[gpui::test]
fn docs_print_match_document_preserves_mixed_section_sizes(cx: &mut TestAppContext) {
    let doc = skaf_docs::doc::Document::from_text("Portrait section");
    let (mut view, editor) = open_docs(cx, doc, |editor, _, _| {
        let tab = editor.test_word_mut().unwrap();
        tab.session_mut()
            .run("layout.break", &json!({"kind": "nextPage"}))
            .unwrap();
        tab.session_mut()
            .run("text.insert", &json!({"text": "Landscape legal section"}))
            .unwrap();
        tab.session_mut()
            .run("layout.size", &json!({"name": "Legal"}))
            .unwrap();
        tab.session_mut()
            .run("layout.orientation", &json!({"value": "landscape"}))
            .unwrap();
    });

    click(&mut view, "word-print");
    settle(&mut view);

    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        let sheets = s.prepared.as_ref().unwrap().sheets();
        assert_eq!(sheets.len(), 2);
        assert!((sheets[0].size.0 - 612.).abs() < 1. && (sheets[0].size.1 - 792.).abs() < 1.);
        assert!((sheets[1].size.0 - 1008.).abs() < 1. && (sheets[1].size.1 - 612.).abs() < 1.);
        assert_eq!(s.paper_label(), "Mixed paper sizes");
    });
}
