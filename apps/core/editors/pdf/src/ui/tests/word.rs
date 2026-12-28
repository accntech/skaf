use super::*;
use crate::{FileFormat, Form, word::Action};
use gpui::Entity;
use skaf_docs::doc::StoryRef;

mod focus;
mod insert_objects;
mod link;
mod lists;
mod notes;
mod picture;
mod table;

fn click_exam_control(view: &mut VisualTestContext, id: &'static str) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let at = view.debug_bounds(id).unwrap().center();
    view.simulate_click(at, Modifiers::default());
}

#[gpui::test]
fn exam_formatter_previews_then_applies_in_one_undo_step(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let original = "1. Which amount is right?\na) ₱1\tb) ₱2\tc) ₱3\td) ₱4";
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, cx| {
            editor.add_word(
                Default::default(),
                skaf_docs::doc::Document::from_text(original),
                w,
                cx,
            );
            editor.dispatch(Command::Word(Action::FormatExamChoices), w, cx);
        });
    });
    click_exam_control(&mut view, "exam-layout-stacked");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(
            editor
                .dialog
                .as_ref()
                .unwrap()
                .exam_choices
                .as_ref()
                .unwrap()
                .changes(),
            1
        );
        assert_eq!(
            editor
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body),
            original
        );
    });
    click_exam_control(&mut view, "accept");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor.word().unwrap();
            let text = tab
                .session
                .doc
                .plain_text(StoryRef::Body)
                .replace('\t', " ");
            assert_eq!(
                text,
                "1. Which amount is right?\na) ₱1\nb) ₱2\nc) ₱3\nd) ₱4"
            );
            assert_eq!(tab.session.undo_depth(), 1);
            assert!(editor.dialog.is_none());
            editor.dispatch(Command::Undo, w, cx);
            assert_eq!(
                editor
                    .word()
                    .unwrap()
                    .session
                    .doc
                    .plain_text(StoryRef::Body),
                original
            );
        });
    });
}

#[gpui::test]
fn exam_formatter_can_find_and_format_only_one_question(cx: &mut TestAppContext) {
    use skaf_docs::doc::Document;

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let original =
        "1. First question?\na) 1\tb) 2\tc) 3\td) 4\n2. Second question?\na) A\nb) B\nc) C\nd) D";
    let expected =
        "1. First question?\na) 1\tb) 2\tc) 3\td) 4\n2. Second question?\na) A\tc) C\td) D\nb) B";
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            e.add_word(Default::default(), Document::from_text(original), w, cx);
            e.dispatch(Command::Word(Action::FormatExamChoices), w, cx);
        });
    });
    click_exam_control(&mut view, "exam-question-search");
    view.simulate_input("2");
    click_exam_control(&mut view, "exam-item-layout-three");
    view.update(|_, cx| {
        assert_eq!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body),
            original
        );
    });
    click_exam_control(&mut view, "exam-apply-question");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let tab = e.word().unwrap();
        assert_eq!(tab.session.doc.plain_text(StoryRef::Body), expected);
        assert_eq!(tab.session.undo_depth(), 1);
        let formatter = e.dialog.as_ref().unwrap().exam_choices.as_ref().unwrap();
        assert!(formatter.applied_item());
        assert_eq!(formatter.changes(), 1);
    });
    click_exam_control(&mut view, "accept");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let content = e.word().unwrap().session.doc.plain_text(StoryRef::Body);
        assert_eq!(content, expected);
    });
}

#[gpui::test]
fn exam_formatter_can_format_selected_answers_with_an_unrecognized_stem(cx: &mut TestAppContext) {
    use skaf_docs::{
        Selection,
        doc::{Document, Pos},
    };

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let original = "Read the scenario and choose the best result.\na) 1\nb) 2\nc) 3\nd) 4\ne) 5\nNext section.";
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            e.add_word(Default::default(), Document::from_text(original), w, cx);
            e.word_mut()
                .unwrap()
                .session
                .set_selection(Selection::new(Pos::body(1, 0), Pos::body(5, "e) 5".len())));
            e.dispatch(Command::Word(Action::FormatExamChoices), w, cx);
        });
    });
    click_exam_control(&mut view, "exam-scope-manual");
    click_exam_control(&mut view, "exam-layout-two");
    click_exam_control(&mut view, "accept");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let tab = e.word().unwrap();
        assert_eq!(
            tab.session.doc.plain_text(StoryRef::Body),
            "Read the scenario and choose the best result.\na) 1\td) 4\nb) 2\te) 5\nc) 3\nNext section."
        );
        assert!(e.dialog.is_none());
    });
}

#[gpui::test]
fn exam_formatter_reflows_a_selected_question_and_its_stacked_answers(cx: &mut TestAppContext) {
    use skaf_docs::{
        Selection,
        doc::{Document, Pos},
    };

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let original = "16. Which amount applies?\na) 78,000\nb) 73,000\nc) 90,000\nd) 81,000  \n17. Next question?";
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            e.add_word(Default::default(), Document::from_text(original), w, cx);
            let range = Selection::new(Pos::body(0, 0), Pos::body(4, "d) 81,000".len()));
            e.word_mut().unwrap().session.set_selection(range);
            e.dispatch(Command::Word(Action::FormatExamChoices), w, cx);
        });
    });
    click_exam_control(&mut view, "exam-scope-manual");
    click_exam_control(&mut view, "exam-layout-two");
    click_exam_control(&mut view, "accept");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let tab = e.word().unwrap();
        assert_eq!(tab.session.doc.plain_text(StoryRef::Body),
            "16. Which amount applies?\na) 78,000\tc) 90,000\nb) 73,000\td) 81,000  \n17. Next question?");
        assert!(e.dialog.is_none());
    });
}

#[gpui::test]
fn word_properties_author_edits_and_saves_document_metadata(cx: &mut TestAppContext) {
    use skaf_docs::Storage;

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Author.docx");
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, cx| {
            let session = &mut editor.word_mut().unwrap().session;
            session.author = "Reviewer".into();
            session.doc.core.creator = "Original author".into();
            editor.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Properties)),
                w,
                cx,
            );
        });
    });
    let click = |view: &mut VisualTestContext, id| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let at = view.debug_bounds(id).unwrap().center();
        view.simulate_click(at, Modifiers::default());
    };
    click(&mut view, "word-properties-author-edit");
    view.simulate_input("Discard this");
    click(&mut view, "word-properties-author-cancel");
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(session.doc.core.creator, "Original author");
        assert!(!session.dirty);
    });

    click(&mut view, "word-properties-author-edit");
    view.simulate_input("  Zoë Reyes  ");
    click(&mut view, "word-properties-author-apply");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let session = &editor.word().unwrap().session;
            assert_eq!(session.doc.core.creator, "Zoë Reyes");
            assert_eq!(session.author, "Reviewer");
            assert!(session.dirty);
            editor.dispatch(Command::Save(false), w, cx);
        });
    });
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let (_, reopened) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(reopened.core.creator, "Zoë Reyes");

    click(&mut view, "word-properties-author-edit");
    view.simulate_keystrokes("backspace enter");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .core
                .creator
                .is_empty()
        )
    });
}

#[gpui::test]
fn word_paste_special_uses_the_clicked_selection_and_clipboard_snapshot(cx: &mut TestAppContext) {
    use skaf_docs::doc::{Document, Pos};

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("<b>new</b>".into()));
        editor.update(cx, |e, cx| {
            e.add_word(Default::default(), Document::from_text("old text"), w, cx);
            e.word_mut()
                .unwrap()
                .session
                .set_selection(skaf_docs::Selection::new(Pos::body(0, 0), Pos::body(0, 3)));
        });
        w.draw(cx).clear(cx);
    });
    let paper = view.debug_bounds("word-paper").unwrap();
    let at = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.word_mut().unwrap();
            let layout = tab.session.layout();
            let caret = layout.caret_on(&Pos::body(0, 1), 0).unwrap();
            let scale = tab.zoom_percent() / 75.;
            paper.origin
                + point(
                    px(caret.x * scale),
                    px((caret.top + caret.height / 2.) * scale),
                )
        })
    });
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("different".into()));
    });
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    view.simulate_keystrokes("down down down down down right enter");
    view.run_until_parked();
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.session.doc.plain_text(StoryRef::Body), "new text");
        assert_eq!(
            tab.session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .bold,
            Some(true)
        );
    });
}

#[gpui::test]
fn word_context_columns_formats_only_the_clicked_selection(cx: &mut TestAppContext) {
    use skaf_docs::{
        Selection,
        doc::{Document, Pos},
    };

    let text = "Question\nFirst choice\nSecond choice\nThird choice\nFourth choice\nNext question";
    let selection = Selection::new(Pos::body(1, 0), Pos::body(4, "Fourth choice".len()));
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, cx| {
            editor.add_word(Default::default(), Document::from_text(text), w, cx);
            let session = &mut editor.word_mut().unwrap().session;
            session.view.proofing = false;
            session.set_selection(selection.clone());
        });
        w.draw(cx).clear(cx);
    });
    let paper = view.debug_bounds("word-paper").unwrap();
    let click_at = |view: &mut VisualTestContext, pos: Pos| {
        let at = view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let tab = editor.word_mut().unwrap();
                let caret = tab.session.layout().caret_on(&pos, 0).unwrap();
                let scale = tab.zoom_percent() / 75.;
                paper.origin
                    + point(
                        px(caret.x * scale),
                        px((caret.top + caret.height / 2.) * scale),
                    )
            })
        });
        view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };

    click_at(&mut view, Pos::body(2, 3));
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_keystrokes("up up up right down enter");
    view.run_until_parked();
    let counts = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            assert_eq!(session.sel, selection);
            assert_eq!(session.doc.plain_text(StoryRef::Body), text);
            session
                .doc
                .sections()
                .iter()
                .map(|(_, section)| section.columns.count)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(counts(&mut view), [1, 2, 1]);
    view.update(|w, cx| editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, w, cx)));
    assert_eq!(counts(&mut view), [1]);
}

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
        ::ui::init(cx);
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
    for target in ["word-pages", "word-inspector", "word-save", "zoom"] {
        let bounds = v
            .debug_bounds(target)
            .unwrap_or_else(|| panic!("missing {target} at {width} × {height}"));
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
    // A PDF-only command must leave the document behind the active Word tab alone.
    v.dispatch_action(crate::Organize);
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
                (at(&session.sel.drag.start), at(&session.sel.drag.end))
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
            Some(Form::Close(crate::ClosePlan::Quit))
        ))
    });
    dispatch(&mut v, Command::Dismiss);
    dispatch(&mut v, Command::Word(Action::Close(id)));
    dispatch(&mut v, Command::Discard);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.words.tabs.is_empty() && editor.doc().is_some());
    });
}

#[gpui::test]
fn word_sidebars_slide_on_desktop_and_over_compact_pages(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |view: &mut VisualTestContext, id| {
        let position = view.debug_bounds(id).unwrap().center();
        view.simulate_click(position, Modifiers::default());
        advance(view, 0);
    };
    let canvas = |view: &mut VisualTestContext| view.debug_bounds("word-canvas").unwrap();
    advance(&mut view, 0);
    let initial = canvas(&mut view);
    click(&mut view, "word-pages");
    advance(&mut view, 45);
    let midway = canvas(&mut view);
    assert!(midway.left() > px(0.) && midway.left() < initial.left());
    advance(&mut view, 200);
    assert_eq!(canvas(&mut view).left(), px(0.));
    click(&mut view, "word-inspector");
    advance(&mut view, 45);
    let midway = canvas(&mut view);
    assert!(midway.right() > initial.right() && midway.right() < px(1100.));
    advance(&mut view, 200);
    assert_eq!(canvas(&mut view).right(), px(1100.));

    view.simulate_resize(size(px(390.), px(740.)));
    advance(&mut view, 0);
    let compact = canvas(&mut view);
    click(&mut view, "word-pages");
    advance(&mut view, 45);
    let left = view.debug_bounds("left-drawer").unwrap();
    assert!(left.left() < px(0.) && left.right() > px(0.));
    advance(&mut view, 200);
    assert_eq!(view.debug_bounds("left-drawer").unwrap().left(), px(0.));
    click(&mut view, "word-inspector");
    advance(&mut view, 45);
    let right = view.debug_bounds("right-drawer").unwrap();
    assert!(right.left() < px(390.) && right.right() > px(390.));
    assert_eq!(canvas(&mut view), compact);
    advance(&mut view, 200);
    assert!(view.debug_bounds("left-drawer").is_none());
    assert_eq!(view.debug_bounds("right-drawer").unwrap().right(), px(390.));
    assert!(view.debug_bounds("word-panel-format").is_some());
    assert!(view.debug_bounds("word-panel-drop-cap").is_some());
    assert!(view.debug_bounds("word-panel-styles").is_none());
    view.update(|_, cx| cx.set_reduce_motion(true));
    click(&mut view, "word-inspector");
    assert!(view.debug_bounds("right-drawer").is_none());
}

#[gpui::test]
fn word_toolbar_review_toggles_the_sidebar(cx: &mut TestAppContext) {
    let (_, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        w.draw(cx).clear(cx);
    });
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let position = view.debug_bounds(id).unwrap().center();
        view.simulate_click(position, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
    };

    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-review-changes").is_some());
    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-inspector-scroll").is_none());
    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-review-changes").is_some());
    click(&mut view, "word-inspector");
    assert!(view.debug_bounds("word-panel-format").is_some());
    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-review-changes").is_some());
}

#[gpui::test]
fn word_sidebars_fade_the_divider_highlight(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let colors = view.update(|w, cx| {
        cx.set_reduce_motion(false);
        w.draw(cx).clear(cx);
        editor.read(cx).colors()
    });
    for (id, left) in [
        ("word-navigation-divider", true),
        ("word-inspector-divider", false),
    ] {
        let band = view.debug_bounds(id).unwrap();
        let line_x = if left {
            band.left()
        } else {
            band.right() - px(1.)
        };
        let line = gpui::Bounds::new(point(line_x, band.top()), size(px(1.), band.size.height));
        let sample = |view: &mut VisualTestContext, ms| {
            view.executor().advance_clock(Duration::from_millis(ms));
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                w.rendered_scene()
                    .quads
                    .iter()
                    .rev()
                    .find(|quad| quad.bounds == line.scale(w.scale_factor()))
                    .and_then(|quad| quad.background.as_solid())
                    .unwrap()
            })
        };
        let idle = colors.line.into();
        let highlighted = colors.line.blend(colors.accent.alpha(0.2)).into();
        assert_eq!(sample(&mut view, 0), idle);
        view.simulate_mouse_move(band.center(), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), idle);
        let fading_in = sample(&mut view, 40);
        assert!(fading_in != idle && fading_in != highlighted);
        assert_eq!(sample(&mut view, 150), highlighted);

        view.simulate_mouse_move(point(px(550.), band.center().y), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), highlighted);
        let fading_out = sample(&mut view, 40);
        assert!(fading_out != idle && fading_out != highlighted);
        assert_eq!(sample(&mut view, 150), idle);

        view.update(|_, cx| cx.set_reduce_motion(true));
        view.simulate_mouse_move(band.center(), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), highlighted);
        view.simulate_mouse_move(point(px(550.), band.center().y), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), idle);
        view.update(|_, cx| cx.set_reduce_motion(false));
    }
}

#[gpui::test]
fn word_sidebars_resize_from_their_dividers(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let canvas = |v: &mut VisualTestContext| v.debug_bounds("word-canvas").unwrap();
    let drag = |v: &mut VisualTestContext, divider, x| {
        let from = v.debug_bounds(divider).unwrap().center();
        let to = point(px(x), from.y);
        let modifiers = Modifiers::default();
        v.simulate_mouse_down(from, MouseButton::Left, modifiers);
        v.simulate_mouse_move(
            point((from.x + to.x) / 2., from.y),
            MouseButton::Left,
            modifiers,
        );
        draw(v);
        v.simulate_mouse_move(to, MouseButton::Left, modifiers);
        draw(v);
        v.simulate_mouse_up(to, MouseButton::Left, modifiers);
        draw(v);
    };

    draw(&mut view);
    let initial = canvas(&mut view);
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session.sel.clone());
    drag(&mut view, "word-navigation-divider", 250.);
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), initial.right());
    drag(&mut view, "word-inspector-divider", 780.);
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), px(780.));
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session.sel, selection));

    for toggle in ["word-pages", "word-inspector"] {
        for _ in 0..2 {
            let at = view.debug_bounds(toggle).unwrap().center();
            view.simulate_click(at, Modifiers::default());
            draw(&mut view);
        }
    }
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), px(780.));

    view.simulate_resize(size(px(760.), px(760.)));
    draw(&mut view);
    assert!(canvas(&mut view).size.width >= px(260.));
    view.simulate_resize(size(px(390.), px(740.)));
    draw(&mut view);
    assert!(view.debug_bounds("word-navigation-divider").is_none());
    assert!(view.debug_bounds("word-inspector-divider").is_none());
    view.simulate_resize(size(px(1100.), px(760.)));
    draw(&mut view);
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), px(780.));
}

fn three_page_doc(
    cx: &mut TestAppContext,
    zoom: crate::reading::DefaultZoom,
) -> (gpui::Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.zoom = zoom;
        let e = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        e.update(cx, |e, cx| {
            let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
            for text in ["First", "Second", "Third"] {
                if text != "First" {
                    session
                        .run("insert.pageBreak", &serde_json::json!({}))
                        .unwrap();
                }
                session
                    .run("text.insert", &serde_json::json!({"text": text}))
                    .unwrap();
            }
            e.add_word(Default::default(), session.doc, w, cx);
        });
        editor = Some(e.clone());
        Root::new(e, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

#[gpui::test]
fn word_blank_page_precedes_page_break_and_inserts_in_one_undo_step(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let blank = view.debug_bounds("word-insert-blank-page").unwrap();
    let page_break = view.debug_bounds("word-insert-page-break").unwrap();
    let table = view.debug_bounds("word-panel-table").unwrap();
    assert_eq!(blank.bottom(), page_break.top());
    assert_eq!(page_break.bottom(), table.top());

    view.simulate_click(blank.center(), Modifiers::default());
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            assert_eq!(editor.word_mut().unwrap().session.layout().pages.len(), 5);
            editor.dispatch(Command::Undo, w, cx);
            assert_eq!(editor.word_mut().unwrap().session.layout().pages.len(), 3);
        });
    });
}

#[gpui::test]
fn word_pages_panel_adds_edits_and_removes_sections(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    view.update(|w, _| w.activate_window());
    draw(&mut view);
    assert!(view.debug_bounds("word-insert-section-break").is_none());
    assert!(view.debug_bounds("word-edit-section-0").is_some());
    assert!(view.debug_bounds("word-remove-section-0").is_none());

    let start = view.debug_bounds("word-start-section-1").unwrap();
    view.simulate_click(start.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let session = &mut editor.word_mut().unwrap().session;
            assert_eq!(session.doc.sections().len(), 2);
            assert_eq!(session.layout().pages.len(), 3);
        });
    });
    assert!(view.debug_bounds("word-remove-section-0").is_none());
    assert!(view.debug_bounds("word-remove-section-1").is_some());

    let edit = view.debug_bounds("word-edit-section-1").unwrap();
    view.simulate_click(edit.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).word().unwrap().view.page, 1);
    });
    let landscape = view.debug_bounds("word-layout-landscape").unwrap();
    view.simulate_click(landscape.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        let sections = editor.read(cx).word().unwrap().session.doc.sections();
        assert!(!sections[0].1.landscape);
        assert!(sections[1].1.landscape);
    });

    let remove = view.debug_bounds("word-remove-section-1").unwrap();
    view.simulate_click(remove.center(), Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let session = &mut editor.word_mut().unwrap().session;
            assert_eq!(session.doc.sections().len(), 1);
            assert!(!session.doc.sections()[0].1.landscape);
            assert_eq!(session.layout().pages.len(), 3);
            editor.dispatch(Command::Undo, w, cx);
            let sections = editor.word().unwrap().session.doc.sections();
            assert_eq!(sections.len(), 2);
            assert!(sections[1].1.landscape);
        });
    });
}

#[gpui::test]
fn docs_thumbnail_hover_frames_the_paper_without_filling_the_row(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let row = view.debug_bounds("word-page-0").unwrap();
    view.simulate_mouse_move(row.center(), None, Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        let colors = editor.read(cx).colors();
        let center = row.center().scale(w.scale_factor());
        let surface = |color: gpui::Rgba| {
            crate::ui::test_support::painted(w)
                .map(|(paint, _)| paint)
                .find(|p| p.bounds.contains(&center) && p.color.as_solid() == Some(color.into()))
                .map(|p| p.bounds)
        };
        let selection = surface(colors.accent).unwrap();
        let hover = surface(colors.tint).unwrap();
        assert_eq!(hover.inset(px(4.).scale(w.scale_factor())), selection);
        assert!(surface(colors.hover).is_none());
    });
}

#[gpui::test]
fn docs_sidebar_scrolls_the_canvas_to_the_selected_page(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let advance = |v: &mut VisualTestContext, ms| {
        v.background_executor
            .advance_clock(Duration::from_millis(ms));
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id| {
        let position = v.debug_bounds(id).unwrap().center();
        v.simulate_click(position, Modifiers::default());
        advance(v, 0);
    };
    let page =
        |v: &mut VisualTestContext| v.update(|_, cx| editor.read(cx).word().unwrap().view.page);
    advance(&mut view, 0);
    let first = view.debug_bounds("word-paper").unwrap();
    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "word-page-2");
    advance(&mut view, 60);
    assert_eq!(page(&mut view), 2);
    let moving = view.debug_bounds("word-paper-0").unwrap();
    assert!(moving.top() < first.top() && moving.bottom() > first.top());

    // Retarget from the current position, even before the first jump settles.
    click(&mut view, "word-page-0");
    assert_eq!(view.debug_bounds("word-paper").unwrap(), moving);
    advance(&mut view, 300);
    assert_eq!(view.debug_bounds("word-paper").unwrap(), first);
    click(&mut view, "word-page-2");
    advance(&mut view, 300);
    assert_eq!(page(&mut view), 2);
    assert!(view.debug_bounds("word-paper-0").is_none());
    assert_eq!(view.debug_bounds("word-paper").unwrap().top(), first.top());

    // A wheel gesture takes over before the return trip reaches page two.
    click(&mut view, "word-page-0");
    advance(&mut view, 60);
    let third = view.debug_bounds("word-paper-2").unwrap();
    let position = view.debug_bounds("word-canvas").unwrap().center();
    view.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-40.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    advance(&mut view, 300);
    assert_eq!(page(&mut view), 2);
    assert!(view.debug_bounds("word-paper").unwrap().top() < third.top());
}

#[gpui::test]
fn docs_sidebar_animates_to_the_active_page_until_scrolled_manually(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_resize(size(px(1100.), px(520.)));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    advance(&mut view, 0);
    let sidebar = view.update(|_, cx| {
        cx.set_reduce_motion(false);
        editor.read(cx).word().unwrap().nav_scroll.clone()
    });
    let go_to_page = |view: &mut VisualTestContext, page| {
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Page(page)), w, cx);
            });
        });
        advance(view, 0);
    };
    let bottom = -sidebar.max_offset().y;
    assert!(bottom < px(0.));
    go_to_page(&mut view, 2);
    assert_eq!(sidebar.offset().y, px(0.));
    advance(&mut view, 120);
    let halfway = sidebar.offset().y;
    assert!(bottom < halfway && halfway < px(0.));
    advance(&mut view, 240);
    assert_eq!(sidebar.offset().y, bottom);

    go_to_page(&mut view, 0);
    advance(&mut view, 120);
    let before_wheel = sidebar.offset().y;
    assert!(bottom < before_wheel && before_wheel < px(0.));
    view.simulate_event(gpui::ScrollEvent {
        position: sidebar.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(15.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    advance(&mut view, 0);
    let manual = sidebar.offset().y;
    assert!(before_wheel < manual && manual < px(0.));
    advance(&mut view, 300);
    assert_eq!(sidebar.offset().y, manual);

    view.update(|_, cx| cx.set_reduce_motion(true));
    go_to_page(&mut view, 2);
    assert_eq!(sidebar.offset().y, bottom);
}

#[gpui::test]
fn docs_zoom_buttons_animate_and_accumulate_in_both_layouts(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|_, cx| cx.set_reduce_motion(false));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        let percent = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.read(cx).word().unwrap().zoom_percent()
        });
        let paper = view.debug_bounds("word-paper").unwrap();
        assert!((f32::from(paper.size.width) - 612. * percent / 75.).abs() < 1.);
        percent
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let button = view.debug_bounds(id).unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        advance(view, 0)
    };
    for toggle in [false, true] {
        if toggle {
            view.dispatch_action(crate::ToggleContinuous);
        }
        let start = advance(&mut view, 0);
        assert_eq!(click(&mut view, "word-in"), start);
        let middle = advance(&mut view, 50);
        assert!(middle > start && middle < start * 1.2);
        assert_eq!(click(&mut view, "word-in"), middle);
        let end = advance(&mut view, 500);
        assert!((end - start * 1.44).abs() < 0.001);
        assert_eq!(click(&mut view, "word-out"), end);
        let middle = advance(&mut view, 50);
        assert!(middle < end && middle > start * 1.2);
        assert!((advance(&mut view, 500) - start * 1.2).abs() < 0.001);
    }
    view.update(|_, cx| cx.set_reduce_motion(true));
    let before = advance(&mut view, 0);
    assert!((click(&mut view, "word-out") - before / 1.2).abs() < 0.001);
}

#[gpui::test]
fn docs_zoom_percentage_and_page_view_menu_work_at_both_widths(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::ActualSize);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        draw(v);
    };
    let percent = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.read(cx).word().unwrap().zoom_percent().round())
    };
    draw(&mut view);
    click(&mut view, "zoom");
    assert!(view.debug_bounds("zoom-input").is_some());
    view.simulate_keystrokes("6 0 1 enter");
    draw(&mut view);
    assert_eq!(percent(&mut view), 100.);
    assert!(view.debug_bounds("zoom-input").is_some());
    view.simulate_keystrokes("1 2 5 enter");
    draw(&mut view);
    assert_eq!(percent(&mut view), 125.);
    assert!(view.debug_bounds("zoom-input").is_none());
    click(&mut view, "zoom");
    view.simulate_keystrokes("2 0 0 escape");
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_none());
    assert_eq!(percent(&mut view), 125.);
    // Open side panels would cover the canvas as drawers at compact widths.
    click(&mut view, "word-pages");
    click(&mut view, "word-inspector");
    for (width, trigger, keys, expected) in [
        (1100., "page-view", "6 0 0", 600.),
        (320., "zoom", "1 2", 12.),
    ] {
        view.simulate_resize(size(px(width), px(760.)));
        draw(&mut view);
        click(&mut view, trigger);
        assert!(
            view.debug_bounds("menu-panel").is_some(),
            "{trigger} at {width}"
        );
        view.simulate_keystrokes("down down down down down down enter");
        draw(&mut view);
        let popup = view.debug_bounds("zoom-input").unwrap();
        assert!(popup.left() >= px(0.) && popup.right() <= px(width));
        view.simulate_keystrokes(keys);
        click(&mut view, "apply-zoom");
        assert_eq!(percent(&mut view), expected);
    }
    let continuous = view.update(|_, cx| editor.read(cx).word().unwrap().view.continuous);
    click(&mut view, "zoom");
    view.simulate_keystrokes("down down down down down down down enter");
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_ne!(tab.view.continuous, continuous);
        assert!(!tab.session.dirty);
    });
}

#[gpui::test]
fn docs_zoom_gestures_keep_the_point_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::{PinchEvent, ScrollDelta, ScrollEvent, TouchPhase};

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    let position = canvas.center() + point(px(35.), px(-60.));
    let paper = |v: &mut VisualTestContext| v.debug_bounds("word-paper").unwrap();
    let initial = paper(&mut view);
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session.sel.clone());
    let modifiers = view.update(|_, cx| Modifiers::secondary_key(cx));
    let wheel = |position, delta| ScrollEvent {
        position,
        delta,
        modifiers,
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    };
    let up = ScrollDelta::Lines(point(0., 3.));
    let sidebar = view.debug_bounds("word-inspector-scroll").unwrap().center();
    view.simulate_event(wheel(sidebar, up));
    draw(&mut view);
    assert_eq!(paper(&mut view), initial);

    view.update(|_, cx| cx.set_reduce_motion(false));
    view.simulate_event(wheel(position, up));
    draw(&mut view);
    let enlarged = paper(&mut view);
    assert!((enlarged.size.width - initial.size.width * 1.2).abs() <= px(1.));
    let anchored = enlarged.origin + (position - initial.origin) * 1.2;
    assert!((anchored.x - position.x).abs() <= px(1.));
    assert!((anchored.y - position.y).abs() <= px(1.));
    view.simulate_event(wheel(position, ScrollDelta::Lines(point(0., -3.))));
    draw(&mut view);
    view.background_executor
        .advance_clock(Duration::from_millis(400));
    draw(&mut view);
    assert!((paper(&mut view).top() - initial.top()).abs() <= px(1.));
    assert!((paper(&mut view).size.width - initial.size.width).abs() <= px(1.));

    view.simulate_event(wheel(position, ScrollDelta::Pixels(point(px(0.), px(8.)))));
    draw(&mut view);
    let precise = paper(&mut view);
    assert!(initial.size.width < precise.size.width && precise.size.width < enlarged.size.width);
    view.simulate_event(PinchEvent {
        position,
        delta: -0.1,
        phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(&mut view);
    assert!((paper(&mut view).size.width - precise.size.width * 0.9).abs() <= px(1.));
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.session.sel, selection);
        assert!(!tab.session.dirty);
    });
}

#[gpui::test]
fn word_ruler_and_scrollbar_follow_theme_changes(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    for dark in [true, false] {
        let colors = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.prefs.follow_system = false;
                e.prefs.dark = dark;
                e.prefs.themes.dark.background = 0x202540;
                e.prefs.themes.dark.accent = 0x97bcfe;
                e.prefs.themes.light.accent = 0x5934aa;
                e.colors = crate::ui::appearance::apply(&mut e.prefs, w, cx);
                cx.notify();
            });
            w.draw(cx).clear(cx);
            editor.read(cx).colors()
        });
        let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let thumb = point(canvas.right() - px(7.), canvas.top() + px(20.));
        view.simulate_event(gpui::ScrollEvent {
            position: canvas.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-8.))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        let surface = if dark { colors.footer } else { colors.soft };
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(w.rendered_scene().quads.iter().any(|q| {
                q.bounds == ruler.scale(w.scale_factor())
                    && q.background.as_solid() == Some(surface.into())
            }));
        });
        for (pointer, color) in [(canvas.center(), colors.muted), (thumb, colors.accent)] {
            view.simulate_mouse_move(pointer, None, Modifiers::default());
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                assert!(w.rendered_scene().quads.iter().any(|q| {
                    q.bounds.contains(&thumb.scale(w.scale_factor()))
                        && q.background.as_solid() == Some(color.into())
                }));
            });
        }
    }
}

#[gpui::test]
fn word_scrolls_across_sheets_without_moving_the_editing_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id| {
        let position = v.debug_bounds(id).unwrap().center();
        v.simulate_click(position, Modifiers::default());
        draw(v);
    };
    let wheel = |v: &mut VisualTestContext, delta| {
        let position = v.debug_bounds("word-canvas").unwrap().center();
        v.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), delta)),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        draw(v);
    };
    draw(&mut view);
    assert!(view.debug_bounds("word-export").is_none());
    click(&mut view, "word-print");
    assert!(!cx.did_prompt_for_new_path());
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|dialog| &dialog.form),
            Some(Form::Print)
        ));
    });
    view.simulate_keystrokes("escape");
    draw(&mut view);
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));

    let canvas = view.debug_bounds("word-canvas").unwrap();
    let vertical_thumb = |w: &gpui::Window| {
        let scale = w.scale_factor();
        w.rendered_scene().quads.iter().find_map(|q| {
            (q.bounds.right() == (canvas.right() - px(4.)).scale(scale)
                && q.bounds.size.width <= px(8.).scale(scale)
                && q.bounds.size.height >= px(40.).scale(scale))
            .then_some(q.bounds)
        })
    };
    view.update(|w, _| assert!(vertical_thumb(w).is_none()));
    wheel(&mut view, px(-8.));
    wheel(&mut view, px(8.));
    view.update(|w, _| {
        let thumb = vertical_thumb(w).expect("scrolling reveals the document scrollbar");
        assert_eq!(thumb.top(), (canvas.top() + px(4.)).scale(w.scale_factor()));
    });
    let first = view.debug_bounds("word-paper").unwrap();
    wheel(&mut view, canvas.bottom() - first.bottom() - px(230.));
    let first = view.debug_bounds("word-paper").unwrap();
    let second = view.debug_bounds("word-paper-1").unwrap();
    assert!(first.bottom() > canvas.top() && second.top() < canvas.bottom());
    assert_eq!(second.top() - first.bottom(), px(18.));
    // Both sheets have independent scales before the caret changes pages.
    let bottom_band = view.debug_bounds("word-ruler-bottom-0").unwrap();
    let top_band = view.debug_bounds("word-ruler-top-1").unwrap();
    let zero = view.debug_bounds("word-ruler-y-1-0").unwrap().top();
    let one = view.debug_bounds("word-ruler-y-1-1").unwrap().top();
    assert_eq!(bottom_band.bottom(), first.bottom());
    assert_eq!(top_band.top(), second.top());
    assert_eq!(top_band.top() - bottom_band.bottom(), px(18.));
    assert_eq!(zero, second.top());
    assert!((one - zero - second.size.height / 11.).abs() <= px(1.));
    assert!(
        (view.debug_bounds("word-ruler-y-0-11").unwrap().top() - first.bottom()).abs() <= px(1.)
    );
    assert!(view.debug_bounds("word-ruler-y-0-12").is_none());
    assert!(view.debug_bounds("word-ruler-label-y-0-11").is_none());
    assert!(view.debug_bounds("word-ruler-label-y-1-0").is_none());
    let two = view
        .debug_bounds("word-ruler-label-y-1-2")
        .unwrap()
        .center()
        .y;
    assert!((two - zero - second.size.height * (2. / 11.)).abs() <= px(1.));
    // Click on the following sheet while the viewport is still mostly on page one.
    view.simulate_click(
        second.origin
            + point(
                second.size.width * (240. / 612.),
                second.size.width * (82. / 612.),
            ),
        Modifiers::default(),
    );
    draw(&mut view);
    view.simulate_input("!");
    draw(&mut view);
    assert_eq!(view.debug_bounds("word-paper").unwrap().top(), second.top());
    assert_eq!(view.debug_bounds("word-ruler-y-1-0").unwrap().top(), zero);
    let caret = |v: &mut VisualTestContext| {
        let mut input = v.update(|w, cx| Editor::test_word_input(editor.clone(), w, cx));
        input.bounds_for_range(0..0).unwrap().center()
    };
    let position = caret(&mut view);
    assert!(canvas.contains(&position) && second.contains(&position));
    let selection = view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(
            tab.session
                .doc
                .plain_text(StoryRef::Body)
                .contains("Second!")
        );
        assert_eq!(tab.session.page_hint, 1);
        tab.session.sel.clone()
    });
    wheel(&mut view, px(-4000.));
    assert!(view.debug_bounds("word-paper-1").is_none());
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session.sel, selection));
    // Previous must now navigate from the third sheet, even though the caret is on the second.
    click(&mut view, "word-previous");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session.page_hint, 1));
    let second = view.debug_bounds("word-paper").unwrap();
    assert_eq!(second.top(), canvas.top() + px(18.));
    click(&mut view, "word-in");
    assert_eq!(view.debug_bounds("word-paper").unwrap().top(), second.top());
    assert_eq!(
        view.debug_bounds("word-ruler-y-1-0").unwrap().top(),
        second.top()
    );
    click(&mut view, "word-page-0");
    assert_eq!(
        view.debug_bounds("word-paper").unwrap().top(),
        canvas.top() + px(18.)
    );
    wheel(&mut view, px(-4000.));
    view.simulate_input("X");
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(
            tab.session
                .doc
                .plain_text(StoryRef::Body)
                .starts_with("XFirst")
        );
    });
    assert!(canvas.contains(&caret(&mut view)));
}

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
        let at = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        v.simulate_click(at, Modifiers::default());
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    assert!(v.debug_bounds("word-page-1").is_none());
    click(&mut v, "word-pages");
    click(&mut v, "word-page-1");
    assert!(v.debug_bounds("word-page-1").is_none());
    let canvas = v.debug_bounds("word-canvas").unwrap();
    assert!(canvas.contains(&v.debug_bounds("word-paper").unwrap().center()));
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

    dispatch(&mut view, Command::Word(Action::Export));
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
        ::ui::init(cx);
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
    let only = std::env::var("SKAF_WORD_SCREENSHOT_PREFIX").unwrap_or_default();
    use crate::word::DocsPanel;
    let panels = [
        ("styles-dialog-new", DocsPanel::Styles),
        ("styles-dialog-edit", DocsPanel::Styles),
        ("tools", DocsPanel::Tools),
        ("page-color", DocsPanel::PageColor),
        ("page-borders", DocsPanel::PageBorders),
        ("page-art", DocsPanel::PageBorders),
        ("header", DocsPanel::Header),
        ("numbers", DocsPanel::Numbers),
        ("link", DocsPanel::Link),
        ("notes", DocsPanel::Notes),
        ("equation", DocsPanel::Equation),
        ("table", DocsPanel::Table),
        ("shapes", DocsPanel::Shapes),
        ("chart", DocsPanel::Chart),
        ("text-box", DocsPanel::TextBox),
        ("review", DocsPanel::Review),
        ("proof", DocsPanel::Proof),
        ("autofill", DocsPanel::Mail),
        ("live", DocsPanel::Live),
        ("properties", DocsPanel::Properties),
        ("find", DocsPanel::Find),
    ];
    let inspectors = panels.into_iter().flat_map(|(name, panel)| {
        [
            (name, 926., 880., false, Some(panel)),
            (name, 390., 740., true, Some(panel)),
        ]
    });
    let documents = [
        ("docs-shape", 1150., 910., false),
        ("docs-shape-text", 1150., 910., true),
        ("docs-shape-picker", 1150., 910., true),
        ("docs-shape-compact", 390., 740., true),
        ("docs-chart-properties", 1150., 910., false),
        ("docs-chart-floating", 1150., 910., true),
        ("docs-chart-compact", 390., 740., true),
        ("docs-chart-types", 1140., 960., true),
        ("docs-chart-dialog-pie", 1140., 800., true),
        ("docs-chart-dialog", 1300., 900., true),
        ("docs-chart-dialog-compact", 390., 740., false),
        ("docs-chart-dialog-narrow", 320., 640., false),
        ("docs-chart-dialog-short", 926., 440., true),
        ("docs-picture", 1300., 848., false),
        ("docs-picture-adjust", 1100., 850., true),
        ("docs-picture-floating", 1150., 910., true),
        ("docs-picture-compact", 390., 740., true),
        ("docs-picture-crop", 1100., 760., false),
        ("docs-picture-crop-overflow", 1100., 760., false),
        ("docs-picture-crop-compact", 390., 740., false),
        ("docs-picture-layers", 390., 740., false),
        ("pages", 926., 880., false),
        ("outline", 926., 880., false),
        ("pages-compact", 390., 740., true),
        ("outline-compact", 390., 740., true),
        ("docs-link", 390., 740., false),
        ("docs-link-dark", 1100., 760., true),
        ("table-format", 1200., 900., false),
        ("table-format-selection", 1100., 860., true),
        ("table-format-layout", 1200., 1000., false),
        ("table-format-layout-light", 926., 820., false),
        ("table-format-gridlines", 1100., 820., false),
        ("table-format-layout-dark", 926., 880., true),
        ("table-format-dark", 1100., 860., true),
        ("table-format-layout-compact", 390., 780., true),
        ("table-format-compact", 390., 780., false),
        ("table-format-narrow", 926., 820., false),
        ("docs-table-custom", 1300., 848., false),
        ("docs-table-custom-dark", 926., 760., true),
        ("docs-table-custom-compact", 390., 740., true),
        ("docs-table", 1300., 848., false),
        ("docs-table-dark", 926., 760., true),
        ("docs-table-compact", 390., 740., false),
        ("watermark", 926., 880., false),
        ("watermark-dark", 1300., 848., true),
        ("watermark-compact", 390., 740., false),
        ("watermark-picture", 1100., 800., true),
        ("page-setup", 926., 880., false),
        ("page-setup-landscape", 1300., 848., true),
        ("page-setup-compact", 390., 740., false),
        ("docs-format", 926., 960., false),
        ("docs-format-compact", 390., 780., false),
        ("docs-format-dark", 1300., 848., true),
        ("docs-format-font-picker", 1300., 848., true),
        ("docs-wide", 1720., 1080., false),
        ("docs", 1300., 848., false),
        ("docs-continuous", 926., 1050., false),
        ("docs-scrolled", 926., 1050., true),
        ("docs-dark", 1300., 848., true),
        ("docs-narrow", 390., 740., false),
        ("docs-narrow-dark", 390., 740., true),
        ("notice", 1100., 760., false),
        ("notice-dark", 1100., 760., true),
        ("notice-small", 320., 640., false),
    ]
    .into_iter()
    .map(|(name, width, height, dark)| (name, width, height, dark, None));
    for (name, width, height, dark, panel) in inspectors.chain(documents) {
        if !name.starts_with(&only) {
            continue;
        }
        let _proofing_guard = (panel == Some(DocsPanel::Proof)).then(proofing_test_lock);
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(::ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            ::ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut handle = None;
        let mut prefs = Preferences {
            follow_system: false,
            dark,
            ..Default::default()
        };
        let navigation = matches!(
            name,
            "pages" | "pages-compact" | "outline" | "outline-compact"
        );
        if navigation {
            prefs.reading.show_tools = false;
            prefs.reading.show_sidebar = false;
        }
        if name == "table-format-layout-light" {
            prefs.themes.light = ::ui::theme::ThemeValues {
                background: 0xeff1f5,
                foreground: 0x4c4f69,
                accent: 0x8839ef,
                contrast: 50,
            };
        }
        let window=cx.open_window(size(px(width),px(height)),|w,cx|{
            let e=cx.new(|cx|Editor::new(vec![],prefs,w,cx));
            handle = Some(e.clone());
            e.update(cx,|editor,cx|{
                let mut s=skaf_docs::Session::new(skaf_docs::doc::Document::new());
                let text="Alpine field notes\nThe first snow settled across the western ridge overnight. By daybreak, the trail was clear enough to reach the lookout.\n\nObservations\nCloud cover lifted at 09:30. We recorded the temperature and wind direction at each station before returning to camp.";
                s.run("text.insert",&serde_json::json!({"text":text,"paragraphs":true})).unwrap();
                for title in ["Alpine field notes","Observations"]{
                    s.run("select.text",&serde_json::json!({"text":title})).unwrap();
                    s.run("para.style",&serde_json::json!({"style":"Heading 1"})).unwrap();
                }
                if navigation {
                    s.run("select.text", &serde_json::json!({"text":"Observations"})).unwrap();
                    s.run("para.style", &serde_json::json!({"style":"Heading 2"})).unwrap();
                }
                if navigation || matches!(name, "docs-continuous" | "docs-scrolled") {
                    s.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    s.run("insert.pageBreak", &serde_json::json!({})).unwrap();
                    s.run("text.insert", &serde_json::json!({"text": "Return route\nWe followed the stream back to the trailhead.", "paragraphs": true})).unwrap();
                    s.run("select.text", &serde_json::json!({"text": "Return route"})).unwrap();
                    s.run("para.style", &serde_json::json!({"style": "Heading 1"})).unwrap();
                }
                if name.starts_with("table-format") {
                    let style = if name == "table-format-gridlines" { "TableNormal" } else { "GridTable4AccentBlue" };
                    table::populate(&mut s, dark, style);
                }
                editor.add_word(Default::default(),s.doc,w,cx);
                if navigation {
                    editor.dispatch(Command::Word(Action::Pages),w,cx);
                    if name.starts_with("outline") {
                        editor.dispatch(Command::Word(Action::Outline(true)),w,cx);
                    }
                }
                if let Some(panel) = panel {
                    let session = &mut editor.word_mut().unwrap().session;
                    if name == "page-art" {
                        session.run("design.pageBorders", &serde_json::json!({"art": if dark {"apples"} else {"celticKnotwork"}, "width":24.})).unwrap();
                    } else if panel == DocsPanel::PageBorders {
                        session.run("design.pageBorders", &serde_json::json!({"style":"triple", "width":3., "color":"ED7D31"})).unwrap();
                    }
                    if panel == DocsPanel::Link {
                        session.run("select.text",&serde_json::json!({"text":"western ridge"})).unwrap();
                    }
                    if panel == DocsPanel::Review && !dark {
                        session.run("select.text", &serde_json::json!({"text":"western ridge"})).unwrap();
                        session.run("review.newComment", &serde_json::json!({"text":"Confirm the route name."})).unwrap();
                    }
                    if panel == DocsPanel::Proof {
                        session.run("caret.docEnd", &serde_json::json!({})).unwrap();
                        session.run("text.insert", &serde_json::json!({"text":" The quick brwn fox ran accross the feild. We chekced the weahter and packed supllies for tomorow."})).unwrap();
                    }
                    let action = if panel == DocsPanel::Equation {Action::InsertEquation} else {Action::Panel(panel)};
                    editor.dispatch(Command::Word(action),w,cx);
                    if name.starts_with("styles-dialog-") {
                        let id = (name == "styles-dialog-edit").then(|| "Heading2".to_owned());
                        editor.show(Form::WordStyle(id), w, cx);
                    }
                }
                if name == "table-format-gridlines" {
                    editor.word_mut().unwrap().session.view.table_gridlines = true;
                }
                if name.starts_with("table-format-layout") {
                    editor.word_mut().unwrap().preview_table_layout();
                }
                if name.starts_with("table-format") && width > 760. {
                    editor.word_mut().unwrap().set_zoom(crate::Zoom::Width);
                }
                if name.starts_with("docs-shape") {
                    let session = &mut editor.word_mut().unwrap().session;
                    session.run("insert.drawingAt", &serde_json::json!({
                        "kind": if name == "docs-shape-text" { skaf_docs::doc::para::ShapeKind::TextBox } else { skaf_docs::doc::para::ShapeKind::RoundedRectangle },
                        "page":0, "start":[100,270], "end":[280,385]
                    })).unwrap();
                    if name == "docs-shape-text" {
                        session.run("text.insert", &serde_json::json!({"text":"Route notes"})).unwrap();
                    }
                }
                if name.starts_with("docs-chart-") {
                    let session = &mut editor.word_mut().unwrap().session;
                    session.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    let kind = if name.ends_with("-pie") || name == "docs-chart-types" { "pie" } else { "column" };
                    session.run("insert.chart", &serde_json::json!({"type":kind})).unwrap();
                    if matches!(name, "docs-chart-properties" | "docs-chart-floating" | "docs-chart-compact") {
                        session.run("chart.title", &serde_json::json!({"text":"Quarterly sales"})).unwrap();
                    }
                    if name == "docs-chart-floating" {
                        session.run("arrange.bounds", &serde_json::json!({"page":0, "x":94., "y":285.})).unwrap();
                        session.run("chart.colors", &serde_json::json!({"colors":["#14776d", "#67c3a4", "#d4b74e"]})).unwrap();
                    }
                    if name.starts_with("docs-chart-dialog") {
                        editor.open_chart_worksheet(w, cx);
                    }
                }
                if name.starts_with("docs-picture") {
                    let session = &mut editor.word_mut().unwrap().session;
                    session.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    session.run("insert.picture", &serde_json::json!({
                        "path":concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/skaf.png"), "width":245
                    })).unwrap();
                    let mut sel = session.sel.clone();
                    sel.drag.start.off -= skaf_docs::doc::para::OBJ.len_utf8();
                    session.set_selection(sel);
                    if name == "docs-picture-floating" {
                        session.run("arrange.bounds", &serde_json::json!({"page":0, "x":120., "y":210.})).unwrap();
                    }
                    if name == "docs-picture-crop-overflow" {
                        let x = session.layout().pages[0].w - 100.;
                        session.run("arrange.bounds", &serde_json::json!({"page":0, "x":x, "y":280.})).unwrap();
                    }
                    if name == "docs-picture-adjust" {
                        session.run("arrange.rotation", &serde_json::json!({"degrees":15})).unwrap();
                    }
                    editor.word_mut().unwrap().preview_picture_view(name);
                }
                if name.starts_with("docs-link") {
                    if dark {
                        let session = &mut editor.words.tabs.get_mut(&editor.words.active.unwrap()).unwrap().session;
                        session.run("select.text", &serde_json::json!({"text":"western ridge"})).unwrap();
                    }
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Link)), w, cx);
                }
                if name.starts_with("docs-table") {
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Table)), w, cx);
                    if name.starts_with("docs-table-custom") {
                        editor.preview_custom_table(w, cx);
                    } else if dark {
                        editor.word_mut().unwrap().preview_table_size(10, 6);
                    } else if name == "docs-table" {
                        editor.word_mut().unwrap().preview_table_size(4, 3);
                    }
                }
                if name.starts_with("watermark") {
                    let session = &mut editor.word_mut().unwrap().session;
                    if name == "watermark-picture" {
                        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/skaf.png");
                        session.run("watermark.picture", &serde_json::json!({
                            "path":path, "washout":false, "transparency":43.25, "scale":35.
                        })).unwrap();
                    } else if name == "watermark-dark" {
                        session.run("watermark.text", &serde_json::json!({"text":"DRAFT","diagonal":true})).unwrap();
                    }
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Watermark)), w, cx);
                }
                if name.starts_with("page-setup") {
                    if name == "page-setup-landscape" {
                        let session = &mut editor.word_mut().unwrap().session;
                        session.run("layout.size", &serde_json::json!({"name":"A4"})).unwrap();
                        session.run("layout.orientation", &serde_json::json!({"value":"landscape"})).unwrap();
                        session.run("layout.margins", &serde_json::json!({"preset":"narrow"})).unwrap();
                    }
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Layout)), w, cx);
                }
                if name.starts_with("docs-format") {
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Format)), w, cx);
                }
                if name.starts_with("notice") {
                    let (storage, doc) = skaf_docs::Storage::open(
                        std::path::Path::new("Imported.rtf"),
                        br"{\rtf1\ansi Sample}".to_vec(),
                    ).unwrap();
                    editor.add_word(storage,doc,w,cx);
                }
                if matches!(name, "docs" | "docs-dark" | "docs-wide") {
                    let session = &mut editor.words.tabs.get_mut(&editor.words.active.unwrap()).unwrap().session;
                    session.run("file.options", &serde_json::json!({"units":"centimeters"})).unwrap();
                    session.run("para.tabs", &serde_json::json!({"set":[{"pos":315., "align":"left"}]})).unwrap();
                }
            });
            cx.new(|cx|Root::new(e,w,cx))
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        if panel == Some(DocsPanel::Proof) {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        }
        if name.starts_with("table-format")
            || matches!(
                name,
                "docs-chart-types" | "docs-shape-picker" | "docs-format-font-picker"
            )
        {
            cx.update_window(window.into(), |_, w, cx| {
                let position = if name == "docs-shape-picker" {
                    // Fill row in the expanded Appearance section at this viewport.
                    point(px(1040.), px(451.))
                } else if name == "docs-format-font-picker" {
                    // Font family in the desktop toolbar.
                    point(px(267.), px(60.))
                } else if name == "docs-chart-types" {
                    // Chart type in the expanded Appearance section at this viewport.
                    point(px(1000.), px(421.))
                } else {
                    handle
                        .as_ref()
                        .unwrap()
                        .update(cx, |e, _| e.word_mut().unwrap().test_cell_center(2, 1))
                };
                w.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            })?;
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        }
        if name == "table-format-selection" {
            cx.update_window(window.into(), |_, w, cx| {
                handle.as_ref().unwrap().update(cx, |e, cx| {
                    let tab = e.word_mut().unwrap();
                    tab.session
                        .run("table.shading", &serde_json::json!({"color":"C9E1FA"}))
                        .unwrap();
                    tab.session
                        .run("table.selectRow", &serde_json::json!({}))
                        .unwrap();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
        }
        if name.starts_with("docs-picture-crop") {
            cx.update_window(window.into(), |_, w, cx| {
                handle.as_ref().unwrap().update(cx, |e, cx| {
                    e.word_mut().unwrap().preview_crop();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        }
        if name == "docs-scrolled" {
            cx.update_window(window.into(), |_, w, cx| {
                let editor = handle.as_ref().unwrap();
                editor.update(cx, |e, cx| {
                    e.word().unwrap().scroll.set_offset(point(px(0.), px(-67.)));
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
        }
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(if panel.is_some() && dark {
                format!("{name}-compact.png")
            } else {
                format!("{name}.png")
            }))?;
        if panel == Some(DocsPanel::Proof) {
            cx.update_window(window.into(), |_, w, cx| {
                handle.as_ref().unwrap().update(cx, |editor, cx| {
                    editor.dispatch(Command::Word(Action::Run("review.spelling")), w, cx);
                });
                w.draw(cx).clear(cx);
            })?;
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(if dark {
                    "proof-selected-compact.png"
                } else {
                    "proof-selected.png"
                }))?;
        }
        if matches!(name, "docs" | "docs-dark") {
            cx.update_window(window.into(), |_, w, cx| {
                handle.unwrap().update(cx, |e, cx| {
                    e.words
                        .tabs
                        .get_mut(&e.words.active.unwrap())
                        .unwrap()
                        .preview_margin_drag();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(format!("{name}-guide.png")))?;
        }
    }
    Ok(())
}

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
    draw(&mut view);
    let before = view.update(|_, cx| {
        let tab = e.read(cx).word().unwrap();
        (tab.session.sel.clone(), tab.scroll.offset().y)
    });
    click(&mut view, "word-panel-proof");
    view.run_until_parked();
    draw(&mut view);
    view.update(|_, cx| {
        let tab = e.read(cx).word().unwrap();
        assert_eq!((tab.session.sel.clone(), tab.scroll.offset().y), before);
    });
    click(&mut view, "word-proof-issue-0");
    view.run_until_parked();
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
            let tab = editor.word_mut().unwrap();
            assert!(tab.session.view.autofill_fields);
            let paragraph = tab
                .session
                .doc
                .para(StoryRef::Body, &skaf_docs::doc::Path(vec![0]))
                .unwrap();
            let (offset, _) = paragraph.objects_with_offsets().next().unwrap();
            let start = skaf_docs::doc::Pos::body(0, offset);
            let end = skaf_docs::doc::Pos::body(0, offset + skaf_docs::doc::para::OBJ.len_utf8());
            let layout = tab.session.layout();
            let before = layout.caret_on(&start, 0).unwrap();
            let after = layout.caret_on(&end, 0).unwrap();
            let scale = tab.zoom_percent() / 75.;
            let x = (before.x + after.x) * 0.5;
            let y = before.top + before.height * 0.5;
            assert_eq!(
                layout.autofill_field_hit(&tab.session.doc, 0, x, y, StoryRef::Body),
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
            let tab = editor.word_mut().unwrap();
            let (field_start, field_end) = tab.session.sel.ordered();
            assert_eq!(
                field_end.off - field_start.off,
                skaf_docs::doc::para::OBJ.len_utf8()
            );
            let paragraph = tab.session.doc.para_at(&field_start).unwrap();
            let field = paragraph.props_of_char(field_start.off);
            assert_eq!((field.bold, field.italic), (Some(true), Some(true)));
            assert_ne!(paragraph.props_of_char(0).bold, Some(true));

            let selection = tab.session.sel.clone();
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
                tab.session.run(command, &params).unwrap();
            }
            tab.session.set_selection(selection);
        });
    });
    let (source, template_state) = view.update(|_, cx| {
        let editor = e.read(cx);
        let session = &editor.word().unwrap().session;
        (
            editor.words.active.unwrap(),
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
        assert_eq!(tab.view.page, 1);
        assert_eq!(tab.session.sel, template_state.2);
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
        assert_eq!(editor.word().unwrap().session.sel, template_state.2);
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
        assert_eq!(editor.words.active, Some(source));
        assert_eq!(editor.words.tabs.len(), 1);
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
        assert_eq!(editor.words.active, Some(source));
        assert_eq!(editor.words.tabs.len(), 1);
        let template = &editor.words.tabs[&source].session;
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
            .session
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
    assert!(view.debug_bounds("word-autofill-print").is_some());
}

fn proofing_test_lock() -> std::sync::MutexGuard<'static, ()> {
    // The cross-window dictionary test changes the same generation used by
    // each test's in-flight proofing requests.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn open_proofing_test(
    cx: &mut TestAppContext,
    paragraphs: &[&str],
) -> (Entity<Editor>, VisualTestContext) {
    open_proofing_test_with_spelling(cx, paragraphs, false)
}

fn open_proofing_test_with_spelling(
    cx: &mut TestAppContext,
    paragraphs: &[&str],
    check_spelling: bool,
) -> (Entity<Editor>, VisualTestContext) {
    use skaf_docs::doc::{Document, Paragraph, para_block};

    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1300.), px(900.)), |w, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity.update(cx, |editor, cx| {
            let mut doc = Document::new();
            doc.body = paragraphs
                .iter()
                .map(|text| para_block(Paragraph::with_text(*text, Default::default())))
                .collect();
            editor.add_word(Default::default(), doc, w, cx);
            let session = &mut editor.word_mut().unwrap().session;
            session
                .run(
                    "file.options",
                    &serde_json::json!({"checkSpelling": check_spelling}),
                )
                .unwrap();
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

fn draw_proofing_test(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn click_proofing_test(view: &mut VisualTestContext, id: &'static str) {
    let position = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    view.simulate_click(position, Modifiers::default());
    draw_proofing_test(view);
}

fn proofing_panel(view: &mut VisualTestContext, editor: &Entity<Editor>, action: Action) {
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Word(action), w, cx)));
    draw_proofing_test(view);
}

#[gpui::test]
fn proofing_footer_counts_findings_and_toggles_the_sidebar(cx: &mut TestAppContext) {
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

    click_proofing_test(&mut view, "word-proof-count");
    assert!(view.debug_bounds("word-proof-status").is_some());
    check_count(&mut view, 3);
    click_proofing_test(&mut view, "word-proof-count");
    assert!(view.debug_bounds("word-proof-status").is_none());
    check_count(&mut view, 3);

    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = &mut editor.word_mut().unwrap().session;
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
            let session = &mut e.word_mut().unwrap().session;
            assert_eq!(session.selected_text(), "quik");
            session.set_selection(Selection::caret(Pos::body(0, 12)));
            cx.notify();
        });
    });
    draw_proofing_test(&mut view);
    click_proofing_test(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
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
    // Hide the footer so the test can gate the scan started by opening the sidebar.
    proofing_panel(&mut view, &editor, Action::Pages);
    let release_old = view.update(|_, cx| editor.update(cx, |e, _| e.hold_word_proof_scan()));
    proofing_panel(&mut view, &editor, Action::Panel(DocsPanel::Proof));
    proofing_panel(&mut view, &editor, Action::ClosePanel);

    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = &mut e.word_mut().unwrap().session;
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
            editor.read(cx).word().unwrap().session.selected_text(),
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
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session.sel.clone());
    click_proofing_test(&mut view, "word-proof-issue-0");
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).word().unwrap().session.sel, selection);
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
        tab.session.user_dict_path.clone().unwrap()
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
            let has_red = page.as_bytes(0).unwrap().chunks_exact(4).any(|bgra| {
                let red = u16::from(bgra[2]);
                red > u16::from(bgra[1]) + 30 && red > u16::from(bgra[0]) + 30
            });
            (tab.session.rev(), has_red)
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
            let session = &mut editor.word_mut().unwrap().session;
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
        assert_eq!(editor.read(cx).word().unwrap().session.selected_text(), "a");
    });
    click_proofing_test(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        assert_eq!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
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
                .word_mut()
                .unwrap()
                .session
                .run("review.proofing", &serde_json::json!({"value":true}))
                .unwrap();
        });
    });
    let live_underlines = |view: &mut VisualTestContext| {
        use skaf_docs::doc::props::Rgb;
        use skaf_docs::layout::display::{DisplayOptions, Draw, Stroke, page_display};

        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let session = &mut editor.word_mut().unwrap().session;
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
            let session = &editor.read(cx).word().unwrap().session;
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
            let session = &mut editor.word_mut().unwrap().session;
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
                .scroll
                .set_offset(point(px(0.), px(-300.)));
            cx.notify();
        });
    });
    draw_proofing_test(&mut view);
    let snapshot = view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        (tab.session.sel.clone(), tab.scroll.offset().y)
    });
    assert!(snapshot.1 < px(0.));
    release.try_send(()).unwrap();
    draw_proofing_test(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!((tab.session.sel.clone(), tab.scroll.offset().y), snapshot);
    });
    let go_to_tail = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                e.word_mut()
                    .unwrap()
                    .session
                    .set_selection(Selection::caret(Pos::body(0, tail)));
                cx.notify();
            });
        });
        proofing_panel(view, &editor, Action::Run("review.spelling"));
    };
    go_to_tail(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session.selected_text(),
            "quik"
        );
    });
    click_proofing_test(&mut view, "word-proof-next");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session.selected_text(),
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
            .session
            .doc
            .plain_text(StoryRef::Body);
        assert!(!text.contains("quik"));
        assert!(text.ends_with(" dog."));
        assert_eq!(text.matches("brwn").count(), 500);
    });
}

#[gpui::test]
fn word_comment_previews_open_the_matching_threads(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(1000.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            let mut session =
                skaf_docs::Session::new(skaf_docs::doc::Document::from_text("Alpha gamma"));
            for (text, comment) in [("Alpha", "Check the name"), ("gamma", "Check the figures")] {
                session.run("select.text", &json!({"text": text})).unwrap();
                session
                    .run("review.newComment", &json!({"text": comment}))
                    .unwrap();
            }
            session.doc.comments.get_mut(&1).unwrap().resolved = true;
            editor.add_word(Default::default(), session.doc, w, cx);
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let selection = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        e.read(cx).word().unwrap().session.sel.clone()
    });
    let first = view.debug_bounds("word-page-comment-0").unwrap().center();
    let second = view.debug_bounds("word-page-comment-1").unwrap().center();
    assert_ne!(first, second);
    assert!(view.debug_bounds("word-comment-preview-1").is_none());
    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(e.read(cx).word().unwrap().session.sel, selection);
    });
    let note = view.debug_bounds("word-comment-preview-1").unwrap();
    assert!(note.bottom() < second.y || note.top() > second.y);
    assert!(view.debug_bounds("word-comment-anchor-1").is_none());

    view.simulate_mouse_move(note.center(), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_millis(350));
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-1").is_some());
    view.simulate_keystrokes("escape");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-1").is_none());

    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let note = view.debug_bounds("word-comment-preview-1").unwrap();
    view.simulate_click(note.center(), Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(e.read(cx).word().unwrap().session.sel, selection);
    });
    assert!(view.debug_bounds("word-comment-anchor-1").is_some());

    view.update(|_, cx| cx.set_reduce_motion(false));
    let first = view.debug_bounds("word-page-comment-0").unwrap().center();
    view.simulate_mouse_move(first, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let start = view.debug_bounds("word-comment-preview-0").unwrap();
    view.executor().advance_clock(Duration::from_millis(120));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let mid_animation = view.debug_bounds("word-comment-preview-0").unwrap();
    view.executor().advance_clock(Duration::from_millis(160));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let note = view.debug_bounds("word-comment-preview-0").unwrap();
    assert!((start.center().y - first.y).abs() < (note.center().y - first.y).abs());
    assert_ne!(start.origin.y, mid_animation.origin.y);
    // Switching threads starts a new entrance and fades the old note in place.
    let second = view.debug_bounds("word-page-comment-1").unwrap().center();
    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let incoming = view.debug_bounds("word-comment-preview-1").unwrap();
    assert_eq!(
        view.debug_bounds("word-comment-preview-0").unwrap().origin,
        note.origin
    );
    view.executor().advance_clock(Duration::from_millis(110));
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-0").is_none());
    let lifted = view.debug_bounds("word-comment-preview-1").unwrap();
    assert_ne!(incoming.origin.y, lifted.origin.y);

    // Leave away from the note, then reenter during the faster exit.
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_millis(65));
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.executor().advance_clock(Duration::from_millis(20));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let closing = view.debug_bounds("word-comment-preview-1").unwrap();
    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let reopening = view.debug_bounds("word-comment-preview-1").unwrap();
    assert!((closing.origin.y - reopening.origin.y).abs() <= px(1.));

    view.simulate_mouse_move(first, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.executor().advance_clock(Duration::from_millis(220));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let edit = view
        .debug_bounds("word-comment-preview-edit-0")
        .unwrap()
        .center();
    view.simulate_click(edit, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-anchor-0").is_some());
    let save = view.debug_bounds("word-save-edit-0").unwrap().center();
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    view.simulate_input("Check the updated name");
    view.simulate_click(save, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let doc = &e.read(cx).word().unwrap().session.doc;
        assert_eq!(
            doc.plain_text(StoryRef::part(doc.comments[&0].part))
                .trim_end(),
            "Check the updated name",
        );
        assert_eq!(
            doc.plain_text(StoryRef::part(doc.comments[&1].part))
                .trim_end(),
            "Check the figures",
        );
    });
    // The popup uses window coordinates even when the document is zoomed
    // enough to scroll horizontally.
    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        e.update(cx, |editor, cx| {
            editor.word_mut().unwrap().set_zoom(crate::Zoom::Scale(3.0));
            cx.notify();
        });
        w.draw(cx).clear(cx);
    });
    view.update(|w, cx| {
        e.read(cx)
            .word()
            .unwrap()
            .scroll
            .set_offset(point(px(-180.), px(0.)));
        w.refresh();
        w.draw(cx).clear(cx);
    });
    let anchor = view.debug_bounds("word-page-comment-1").unwrap().center();
    view.simulate_mouse_move(anchor, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let note = view.debug_bounds("word-comment-preview-1").unwrap();
    assert!(
        (note.center().x - anchor.x).abs() < px(2.),
        "{note:?}, {anchor:?}"
    );
}

#[gpui::test]
fn word_comment_reply_resolve_and_reopen(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(|cx| {
        ::ui::init(cx);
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
    click(&mut view, "word-panel-review");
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
                .plain_text(StoryRef::part(reply.part))
                .trim_end(),
            "Checked the figures"
        );
    });
    for (filter, action, resolved) in [
        ("word-comment-filter-0", "word-resolve-0", true),
        ("word-comment-filter-1", "word-reopen-0", false),
    ] {
        click(&mut view, filter);
        click(&mut view, action);
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session.doc;
            assert_eq!(doc.comments[&0].resolved, resolved);
            assert!(doc.plain_text(StoryRef::Body).contains("Alpha gamma"));
        });
    }

    click(&mut view, "word-track-changes");
    for (action, expected) in [
        ("word-reject-all", "Alpha gamma"),
        ("word-accept-all", "Alpha delta"),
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
        click(&mut view, "word-bulk-confirm");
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
fn two_live_windows_exchange_unsaved_edits_and_detach(cx: &mut TestAppContext) {
    use std::time::Duration;
    cx.update(|cx| {
        ::ui::init(cx);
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
    click(&mut a, "word-panel-live");
    click(&mut a, "word-live-create");
    cx.simulate_new_path_selection(|_| Some(target.with_extension("")));
    a.run_until_parked();
    check(&mut a, &alice, "First", false);
    let (mut b, bob) = open(cx);
    click(&mut b, "word-panel-live");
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

#[gpui::test]
fn word_wheel_eases_and_trackpad_stretches_only_the_scrolled_surface(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(650.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.zoom = crate::reading::DefaultZoom::FitWidth;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        Root::new(editor, w, cx)
    });
    let mut v = VisualTestContext::from_window(window.into(), cx);
    let advance = |v: &mut VisualTestContext, ms| {
        v.background_executor
            .advance_clock(Duration::from_millis(ms));
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let scroll = |v: &mut VisualTestContext, position, delta, touch_phase| {
        v.simulate_event(ScrollEvent {
            position,
            delta,
            touch_phase,
            modifiers: Modifiers::default(),
            source: ScrollSource::Pointer,
        });
        advance(v, 0);
    };
    advance(&mut v, 0);
    let canvas = v.debug_bounds("word-canvas").unwrap();
    let paper = |v: &mut VisualTestContext| v.debug_bounds("word-paper").unwrap();
    let inspector = v.debug_bounds("word-inspector-scroll").unwrap();
    let first = paper(&mut v);
    assert!(first.bottom() > canvas.bottom());
    let step = ScrollDelta::Lines(point(0., -3.));
    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    assert_eq!(paper(&mut v), first);
    advance(&mut v, 35);
    let middle = paper(&mut v).top();
    advance(&mut v, 500);
    assert!(first.top() > middle && middle > paper(&mut v).top());

    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    advance(&mut v, 35);
    let caught = paper(&mut v);
    v.simulate_click(canvas.center(), Modifiers::default());
    advance(&mut v, 500);
    assert_eq!(paper(&mut v), caught);

    let pixels = |dy| ScrollDelta::Pixels(point(px(0.), px(dy)));
    // Precise packets follow the finger with no synthetic motion after release.
    let start = paper(&mut v).top();
    scroll(&mut v, canvas.center(), pixels(-80.), TouchPhase::Started);
    assert_eq!(paper(&mut v).top(), start - px(80.));
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    advance(&mut v, 400);
    assert_eq!(paper(&mut v).top(), start - px(80.));
    scroll(&mut v, canvas.center(), pixels(-2000.), TouchPhase::Started);
    scroll(&mut v, canvas.center(), pixels(-75.), TouchPhase::Moved);
    let stretched = paper(&mut v).bottom();
    assert_eq!(v.debug_bounds("word-inspector-scroll").unwrap(), inspector);
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    // A held edge returns from rest, with no outward kick on release.
    let mut previous = stretched;
    for ms in [16, 16, 16, 32, 40, 80, 200, 400] {
        advance(&mut v, ms);
        let current = paper(&mut v).bottom();
        assert!(
            current >= previous,
            "edge moved back out: {previous:?} → {current:?}"
        );
        previous = current;
    }
    let bottom = paper(&mut v).bottom();
    assert!(
        (bottom - (canvas.bottom() - crate::canvas::PAGE_TOOLBAR_CLEARANCE - px(18.))).abs()
            < px(1.)
    );
    assert!(stretched < bottom - px(24.) && stretched >= bottom - px(32.5));

    // Release inside the document. Only momentum reaches the end.
    scroll(&mut v, canvas.center(), pixels(80.), TouchPhase::Started);
    assert!(paper(&mut v).bottom() > bottom);
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    for dy in [-50., -40., -10.] {
        let expected = (paper(&mut v).bottom() + px(dy)).max(bottom);
        scroll(&mut v, canvas.center(), pixels(dy), TouchPhase::Moved);
        advance(&mut v, 16);
        assert!((paper(&mut v).bottom() - expected).abs() < px(0.01));
    }
    advance(&mut v, 400);
    assert_eq!(paper(&mut v).bottom(), bottom);
    for _ in 0..3 {
        scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
        advance(&mut v, 50);
        assert_eq!(paper(&mut v).bottom(), bottom);
    }

    // The inspector has the same resistance, independent of the paper.
    scroll(&mut v, inspector.center(), pixels(90.), TouchPhase::Started);
    let pulled = v.debug_bounds("word-inspector-scroll").unwrap().top();
    assert!(pulled > inspector.top() + px(10.) && pulled <= inspector.top() + px(32.));
    assert_eq!(paper(&mut v).bottom(), bottom);
    scroll(&mut v, inspector.center(), pixels(0.), TouchPhase::Ended);
    advance(&mut v, 750);
    assert_eq!(v.debug_bounds("word-inspector-scroll").unwrap(), inspector);
    v.update(|_, cx| cx.set_reduce_motion(true));
    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    advance(&mut v, 50);
    assert_eq!(paper(&mut v).bottom(), bottom);
}

#[gpui::test]
fn docs_uses_shared_opening_settings_and_keeps_layout_changes_local(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = single_page_preferences();
        prefs.reading.show_sidebar = false;
        prefs.reading.show_tools = false;
        prefs.editing.paper = crate::editing::Paper::Legal;
        prefs.editing.landscape = true;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    assert_eq!(canvas.size.width, px(1100.));
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.view.zoom, crate::Zoom::Fit);
        assert!(!tab.view.continuous && !tab.session.dirty);
        let section = &tab.session.doc.last_section;
        assert!(section.landscape);
        assert_eq!((section.page_w, section.page_h), (1008., 612.));
    });
    view.simulate_input("First");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Word(Action::Run("insert.pageBreak")), w, cx);
        })
    });
    draw(&mut view);
    view.simulate_input("Second");
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 1));
    assert!(view.debug_bounds("word-paper-0").is_none());
    view.dispatch_action(crate::PreviousPage);
    draw(&mut view);
    view.simulate_event(gpui::ScrollEvent {
        position: canvas.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-4000.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 0));
    assert!(view.debug_bounds("word-paper-1").is_none());
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    assert!(view.debug_bounds("word-paper-1").is_some());
    view.dispatch_action(crate::NextPage);
    draw(&mut view);
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(!tab.view.continuous);
        assert_eq!(tab.view.page, 1);
    });
    assert!(view.debug_bounds("word-paper-0").is_none());
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.dispatch_action(crate::NewDocument);
    draw(&mut view);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.words.tabs.len(), 2);
        assert!(!e.word().unwrap().view.continuous);
    });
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
            let id = e.words.active.unwrap();
            e.dispatch(Command::Word(Action::Close(id)), w, cx);
            e.prefs = Preferences::load();
            e.dispatch(Command::Recent(path.clone()), w, cx);
        });
    });
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tab = editor.read(cx).word().unwrap();
        assert!(tab.view.continuous);
        assert_eq!(tab.view.page, 1);
        assert_eq!(tab.session.page_hint, 1);
        assert_eq!(tab.view.zoom, crate::Zoom::Scale(1.));
        assert!(!tab.session.doc.last_section.landscape && !tab.session.dirty);
    });
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[gpui::test]
fn word_rulers_edit_all_four_margins_and_round_trip(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, command| {
        v.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(v);
    };
    let margins = |doc: &skaf_docs::doc::Document| {
        let s = &doc.last_section;
        [s.margin_left, s.margin_right, s.margin_top, s.margin_bottom]
    };
    let current = |v: &mut VisualTestContext| {
        v.update(|_, cx| margins(&editor.read(cx).word().unwrap().session.doc))
    };
    draw(&mut view);
    let original = current(&mut view);
    let paper = view.debug_bounds("word-paper").unwrap();
    let left = view.debug_bounds("word-ruler-vertical").unwrap();
    assert_eq!(left.top(), paper.top());
    assert_eq!(left.bottom(), paper.bottom());
    assert!(left.right() < paper.left());
    let check_bands = |view: &mut VisualTestContext, top: f32, bottom: f32| {
        let start = view.debug_bounds("word-ruler-top-0").unwrap();
        let end = view.debug_bounds("word-ruler-bottom-0").unwrap();
        let zero = view.debug_bounds("word-ruler-y-0-0").unwrap().top();
        assert_eq!(start.top(), paper.top());
        assert_eq!(zero, paper.top());
        assert_eq!(
            view.debug_bounds("word-ruler-x-0").unwrap().left(),
            paper.left()
        );
        let x_two = view
            .debug_bounds("word-ruler-label-x-2")
            .unwrap()
            .center()
            .x;
        assert!((x_two - paper.left() - paper.size.width * (2. / 8.5)).abs() <= px(1.));
        let one = view.debug_bounds("word-ruler-y-0-1").unwrap().top();
        assert!((one - zero - paper.size.height / 11.).abs() <= px(1.));
        assert_eq!(end.bottom(), paper.bottom());
        let scale = paper.size.width / 612.;
        assert!((start.size.height - scale * top).abs() <= px(1.));
        assert!((end.size.height - scale * bottom).abs() <= px(1.));
        for (edge, id) in [
            (start.bottom(), "word-margin-top"),
            (end.top(), "word-margin-bottom"),
        ] {
            assert!((edge - view.debug_bounds(id).unwrap().center().y).abs() <= px(1.));
        }
    };
    check_bands(&mut view, original[2], original[3]);
    let mods = Modifiers::default();
    let mut expected = original;
    for (index, (handle, x, y)) in [
        ("word-margin-left", 1., 0.),
        ("word-margin-right", -1., 0.),
        ("word-margin-top", 0., 1.),
        ("word-margin-bottom", 0., -1.),
    ]
    .into_iter()
    .enumerate()
    {
        let from = view.debug_bounds(handle).unwrap().center();
        let delta = paper.size.width * (18. / 612.);
        let to = from + point(delta * x, delta * y);
        view.simulate_mouse_down(from, gpui::MouseButton::Left, mods);
        view.simulate_mouse_move(to, gpui::MouseButton::Left, mods);
        draw(&mut view);
        let guide = view.debug_bounds("word-ruler-guide").unwrap();
        let marker = view.debug_bounds(handle).unwrap().center();
        if x != 0. {
            assert!((guide.left() - marker.x).abs() <= px(1.));
            assert!((guide.left() - to.x).abs() <= px(1.));
            assert_eq!(guide.size.width, px(1.));
        } else {
            assert!((guide.top() - marker.y).abs() <= px(1.));
            assert!((guide.top() - to.y).abs() <= px(1.));
            assert_eq!(guide.size.height, px(1.));
        }
        let mut preview = expected;
        preview[index] += 18.;
        check_bands(&mut view, preview[2], preview[3]);
        assert_eq!(current(&mut view), expected, "preview changed {handle}");
        view.simulate_mouse_up(to, gpui::MouseButton::Left, mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-ruler-guide").is_none());
        let before = expected;
        expected[index] += 18.;
        check_bands(&mut view, expected[2], expected[3]);
        assert_eq!(
            current(&mut view),
            expected,
            "dragging {handle} from {from:?} to {to:?} on {paper:?}"
        );
        dispatch(&mut view, Command::Undo);
        assert_eq!(current(&mut view), before);
        dispatch(&mut view, Command::Redo);
        assert_eq!(current(&mut view), expected);
    }
    let from = view.debug_bounds("word-margin-top").unwrap().center();
    let to = from + point(px(0.), px(22.));
    view.simulate_mouse_down(from, gpui::MouseButton::Left, mods);
    view.simulate_mouse_move(to, gpui::MouseButton::Left, mods);
    view.simulate_keystrokes("escape");
    view.simulate_mouse_up(to, gpui::MouseButton::Left, mods);
    assert_eq!(current(&mut view), expected);
    dispatch(&mut view, Command::Word(Action::Rulers));
    assert!(view.debug_bounds("word-ruler-horizontal").is_none());
    assert!(view.debug_bounds("word-ruler-vertical").is_none());
    dispatch(&mut view, Command::Word(Action::Rulers));
    assert!(view.debug_bounds("word-ruler-horizontal").is_some());
    assert!(view.debug_bounds("word-ruler-vertical").is_some());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Margined.docx");
    dispatch(&mut view, Command::Save(false));
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let (_, saved) = skaf_docs::Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(margins(&saved), expected);
}

#[gpui::test]
fn word_navigation_tracks_pages_and_folds_nested_headings(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let session = &mut e.word_mut().unwrap().session;
            for (title, style) in [
                ("First", "Heading 1"),
                ("Second", "Heading 2"),
                ("Third", "Heading 1"),
            ] {
                session
                    .run("select.text", &serde_json::json!({"text":title}))
                    .unwrap();
                session
                    .run("para.style", &serde_json::json!({"style":style}))
                    .unwrap();
            }
            e.dispatch(Command::Word(Action::Page(0)), w, cx);
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-nav-prev").is_none());
    assert!(view.debug_bounds("word-nav-next").is_none());
    assert!(view.debug_bounds("Increase page number, 1 to 3").is_none());
    assert!(view.debug_bounds("Decrease page number, 1 to 3").is_none());
    click(&mut view, "word-next");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 1));
    click(&mut view, "word-previous");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 0));
    click(&mut view, "word-nav-outline");
    assert!(view.debug_bounds("word-heading-1").is_some());
    click(&mut view, "word-fold-0");
    assert!(view.debug_bounds("word-heading-1").is_none());
    assert!(view.debug_bounds("word-heading-2").is_some());
    click(&mut view, "word-fold-0");
    click(&mut view, "word-heading-1");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 1));
    click(&mut view, "word-jump");
    view.simulate_input("3");
    view.simulate_keystrokes("enter");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 2));
}

#[gpui::test]
fn word_outline_page_field_and_formatting_menu(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id| {
        draw(v);
        let position = v
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        v.simulate_click(position, Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    click(&mut view, "word-jump");
    view.simulate_input("2");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.word().unwrap().view.page, 1);
            let session = &mut e
                .words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session;
            session
                .run("select.text", &serde_json::json!({"text":"Second"}))
                .unwrap();
            session
                .run("para.style", &serde_json::json!({"style":"Heading 1"}))
                .unwrap();
            e.dispatch(Command::Word(Action::Page(0)), w, cx);
        })
    });
    click(&mut view, "word-nav-outline");
    click(&mut view, "word-heading-0");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 1));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Show ruler");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    draw(&mut view);
    assert!(view.debug_bounds("word-ruler-horizontal").is_none());
    assert!(view.debug_bounds("word-ruler-vertical").is_none());
}

#[gpui::test]
fn word_font_actions_keep_the_selection_and_support_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = &mut e
                .words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session;
            for (id, params) in [
                ("select.text", serde_json::json!({"text":"First"})),
                ("text.insert", serde_json::json!({"text":"two WORDS. next"})),
                ("select.text", serde_json::json!({"text":"two WORDS. next"})),
                ("format.size", serde_json::json!({"size":14})),
                ("format.bold", serde_json::json!({"value":true})),
            ] {
                session.run(id, &params).unwrap();
            }
            cx.notify();
        });
    });
    let check = |v: &mut VisualTestContext, text: &str, size: f32| {
        v.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            assert_eq!(session.selected_text(), text);
            let para = session.doc.body[0].as_para().unwrap();
            for run in &para.runs {
                assert_eq!(run.props.size, Some(size));
                assert_eq!(run.props.bold, Some(true));
            }
        });
    };
    view.simulate_resize(size(px(1300.), px(900.)));
    click(&mut view, "word-grow");
    check(&mut view, "two WORDS. next", 16.);
    click(&mut view, "word-shrink");
    check(&mut view, "two WORDS. next", 14.);
    click(&mut view, "word-case");
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    check(&mut view, "two WORDS. next", 14.);
    for (keys, expected) in [
        ("down enter", "Two words. Next"),
        ("down down enter", "two words. next"),
        ("down down down enter", "TWO WORDS. NEXT"),
        ("down down down down enter", "Two Words. Next"),
        ("up enter", "tWO wORDS. nEXT"),
    ] {
        click(&mut view, "word-case-corner");
        view.simulate_keystrokes(keys);
        view.run_until_parked();
        check(&mut view, expected, 14.);
    }
    click(&mut view, "word-undo");
    check(&mut view, "Two Words. Next", 14.);
    click(&mut view, "word-case");
    check(&mut view, "tWO wORDS. nEXT", 14.);
    assert!(view.debug_bounds("menu-panel").is_none());

    let at = view.debug_bounds("word-case").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    view.run_until_parked();
    click(&mut view, "lowercase");
    check(&mut view, "two words. next", 14.);

    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let title = view.debug_bounds("Capitalize Each Word").unwrap().center();
    view.simulate_mouse_move(title, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(title, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    check(&mut view, "Two Words. Next", 14.);

    click(&mut view, "word-pages");
    click(&mut view, "word-inspector");
    view.simulate_resize(size(px(390.), px(740.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Increase font size");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    check(&mut view, "Two Words. Next", 16.);
    click(&mut view, "word-inspector");
    click(&mut view, "word-panel-format");
    click(&mut view, "word-format-shrink");
    click(&mut view, "word-format-case-corner");
    view.simulate_keystrokes("down down enter");
    check(&mut view, "two words. next", 14.);
    click(&mut view, "word-format-case-corner");
    click(&mut view, "tOGGLE cASE");
    check(&mut view, "TWO WORDS. NEXT", 14.);
    click(&mut view, "word-format-case");
    check(&mut view, "two words. next", 14.);
}

#[gpui::test]
fn word_spacing_flyout_picks_lines_and_opens_custom_spacing(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::LineSpacing;

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        draw(v);
    };
    let spacing = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            skaf_docs::selection_para(&editor.read(cx).word().unwrap().session).line_spacing
        })
    };
    view.simulate_resize(size(px(1300.), px(900.)));
    draw(&mut view);
    click(&mut view, "word-line-spacing-corner");
    for label in [
        "1.0",
        "1.15",
        "1.5",
        "2.0",
        "2.5",
        "3.0",
        "Line Spacing Options…",
    ] {
        assert!(view.debug_bounds(label).is_some(), "missing {label}");
    }
    click(&mut view, "2.5");
    assert_eq!(spacing(&mut view), LineSpacing::Multiple(2.5));
    assert!(view.debug_bounds("menu-panel").is_none());

    let at = view.debug_bounds("word-line-spacing").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    draw(&mut view);
    let triple = view.debug_bounds("3.0").unwrap().center();
    view.simulate_mouse_move(triple, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(triple, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(spacing(&mut view), LineSpacing::Multiple(3.));

    click(&mut view, "word-line-spacing");
    click(&mut view, "Line Spacing Options…");
    assert!(view.debug_bounds("word-format-line-spacing").is_some());
    click(&mut view, "word-format-spacing-corner");
    click(&mut view, "1.15");
    assert_eq!(spacing(&mut view), LineSpacing::Multiple(1.15));
}

#[gpui::test]
fn word_paragraph_shading_and_borders_preserve_partial_selection(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Rgb;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_resize(size(px(1300.), px(900.)));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.word_mut()
                .unwrap()
                .session
                .run("select.text", &serde_json::json!({"text":"irs"}))
                .unwrap();
            cx.notify();
        });
    });
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        draw(v);
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        draw(v);
    };
    let paragraph = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            assert_eq!(session.selected_text(), "irs");
            let first = session.doc.body[0].as_para().unwrap();
            assert!(
                first
                    .runs
                    .iter()
                    .all(|r| r.props.shading.is_none() && r.props.color.is_none())
            );
            session.doc.styles.resolve_para(&first.props)
        })
    };
    draw(&mut view);
    let color = view.debug_bounds("word-color").unwrap();
    let picker = view.debug_bounds("word-color-picker").unwrap();
    for (main, corner) in [
        ("word-shading", "word-shading-corner"),
        ("word-borders", "word-borders-corner"),
    ] {
        let tool = view.debug_bounds(main).unwrap();
        let corner = view.debug_bounds(corner).unwrap();
        assert_eq!(tool.size, color.size);
        assert_eq!(corner.size, picker.size);
        assert_eq!(corner.bottom_right(), tool.bottom_right());
        assert!(!corner.contains(&tool.center()));
        let menu = if main == "word-shading" {
            "word-shading-palette"
        } else {
            "Bottom Border"
        };
        for button in [MouseButton::Left, MouseButton::Right] {
            view.simulate_mouse_down(tool.center(), button, Modifiers::default());
            view.run_until_parked();
            if button == MouseButton::Left {
                view.executor().advance_clock(Duration::from_millis(400));
            }
            draw(&mut view);
            view.simulate_mouse_up(tool.center(), button, Modifiers::default());
            draw(&mut view);
            assert!(view.debug_bounds(menu).is_some(), "{main} {button:?}");
            view.simulate_keystrokes("escape");
            draw(&mut view);
            assert!(view.debug_bounds(menu).is_none());
            assert_eq!(paragraph(&mut view).shading, None);
            assert_eq!(paragraph(&mut view).borders, None);
        }
    }
    click(&mut view, "word-shading");
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(217, 217, 217)));
    assert!(view.debug_bounds("word-shading-palette").is_none());
    click(&mut view, "word-shading-corner");
    assert!(view.debug_bounds("word-shading-palette").is_some());
    assert!(view.debug_bounds("word-color-gradient").is_none());
    click(&mut view, "word-shading-swatch-63");
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(255, 255, 0)));
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(217, 217, 217)));
    click(&mut view, "word-shading");
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(255, 255, 0)));
    click(&mut view, "word-shading-corner");
    click(&mut view, "word-shading-none");
    assert_eq!(paragraph(&mut view).shading, None);
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(255, 255, 0)));
    click(&mut view, "word-shading");
    assert_eq!(paragraph(&mut view).shading, None);

    let at = view.debug_bounds("word-shading").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    draw(&mut view);
    let red = view
        .debug_bounds("word-shading-swatch-61")
        .unwrap()
        .center();
    view.simulate_mouse_move(red, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(red, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(255, 0, 0)));

    click(&mut view, "word-borders");
    assert!(paragraph(&mut view).borders.unwrap().outer[2].is_some());
    assert!(view.debug_bounds("Bottom Border").is_none());
    click(&mut view, "word-borders-corner");
    click(&mut view, "Left Border");
    let edges = paragraph(&mut view).borders.unwrap();
    assert!(edges.outer[2].is_some() && edges.outer[3].is_some() && edges.outer[1].is_none());
    click(&mut view, "word-borders");
    let bottom = paragraph(&mut view).borders.unwrap();
    assert!(bottom.outer[2].is_some() && bottom.outer[3].is_none());
    click(&mut view, "word-borders");
    assert_eq!(paragraph(&mut view).borders, Some(edges));
    click(&mut view, "word-borders-corner");
    click(&mut view, "No Border");
    assert_eq!(paragraph(&mut view).borders, None);
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).borders, Some(edges));
    click(&mut view, "word-borders");
    assert_eq!(paragraph(&mut view).borders, None);
    click(&mut view, "word-undo");

    click(&mut view, "word-line-spacing");
    click(&mut view, "Line Spacing Options…");
    click(&mut view, "word-format-borders-corner");
    click(&mut view, "All Borders");
    let all = paragraph(&mut view).borders.unwrap();
    assert!(all.outer[0].is_some() && all.outer[1].is_some() && all.seams[0].is_some());
    click(&mut view, "word-format-shading-corner");
    click(&mut view, "word-color-more");
    view.simulate_input("#175AC7");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(0x17, 0x5a, 0xc7)));
    assert_eq!(paragraph(&mut view).borders, Some(all));
    // The Format panel and toolbar share both choices, even after undo.
    click(&mut view, "word-undo");
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).borders, Some(edges));
    click(&mut view, "word-borders");
    click(&mut view, "word-shading");
    assert_eq!(paragraph(&mut view).borders, Some(all));
    assert_eq!(paragraph(&mut view).shading, Some(Rgb(0x17, 0x5a, 0xc7)));

    view.simulate_resize(size(px(640.), px(760.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Paragraph shading…");
    view.simulate_keystrokes("enter");
    click(&mut view, "word-shading-none");
    assert_eq!(paragraph(&mut view).shading, None);
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Paragraph borders");
    view.simulate_keystrokes("enter");
    select_menu_item_by_label(&mut view, "No Border");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(paragraph(&mut view).borders, None);
}

#[gpui::test]
fn word_line_spacing_menu_toggles_paragraph_gaps_independently(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = &mut e.word_mut().unwrap().session;
            session.run("select.all", &serde_json::json!({})).unwrap();
            session
                .run(
                    "para.spacing",
                    &serde_json::json!({"before": 0, "after": 0}),
                )
                .unwrap();
            cx.notify();
        });
    });
    let check = |v: &mut VisualTestContext, before, after| {
        v.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            assert!(session.selected_text().contains("Third"));
            for paragraph in session.doc.body.iter().filter_map(|block| block.as_para()) {
                let props = session.doc.styles.resolve_para(&paragraph.props);
                assert_eq!((props.space_before, props.space_after), (before, after));
            }
        });
    };
    let toggle = |v: &mut VisualTestContext, keys| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
        if let Some(corner) = v.debug_bounds("word-line-spacing-corner") {
            v.simulate_click(corner.center(), Modifiers::default());
            v.run_until_parked();
        } else {
            let button = v.debug_bounds("word-more").unwrap();
            v.simulate_click(button.center(), Modifiers::default());
            v.run_until_parked();
            select_menu_item_by_label(v, "Line spacing");
            v.simulate_keystrokes("enter");
        }
        v.simulate_keystrokes(keys);
        v.run_until_parked();
    };
    for width in [1300., 640.] {
        view.simulate_resize(size(px(width), px(760.)));
        toggle(&mut view, "up up enter");
        check(&mut view, 12., 0.);
        toggle(&mut view, "up enter");
        check(&mut view, 12., 8.);
        toggle(&mut view, "up up enter");
        check(&mut view, 0., 8.);
        toggle(&mut view, "up enter");
        check(&mut view, 0., 0.);
    }
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    check(&mut view, 0., 8.);
}

#[gpui::test]
fn word_paragraph_scrub_reflows_the_page_before_release(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let frame = |v: &mut VisualTestContext| {
        let caret = v.debug_bounds("word-caret").unwrap().top();
        v.update(|_, cx| {
            let tab = editor.read(cx).word().unwrap();
            (
                caret,
                tab.rendered_word_page(0),
                tab.session.rev(),
                tab.session.undo_history().len(),
            )
        })
    };
    view.update(|w, _| w.activate_window());
    view.run_until_parked();
    draw(&mut view);
    let format = view.debug_bounds("word-panel-format").unwrap().center();
    view.simulate_click(format, Modifiers::default());
    view.run_until_parked();
    draw(&mut view);
    let label = view
        .debug_bounds("word-format-before-label")
        .unwrap()
        .center();
    let drag = |v: &mut VisualTestContext, dx| {
        let end = point(label.x + px(dx), label.y);
        v.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        draw(v);
        end
    };
    let (start_y, original, rev, history) = frame(&mut view);
    view.simulate_mouse_down(label, MouseButton::Left, Modifiers::default());
    drag(&mut view, 40.);
    let (middle, first, during, steps) = frame(&mut view);
    assert!(middle > start_y);
    assert!(first.as_bytes(0) != original.as_bytes(0));
    assert_eq!((during, steps), (rev, history));
    let end = drag(&mut view, 80.);
    let (end_y, second, during, steps) = frame(&mut view);
    assert!(end_y > middle);
    assert!(second.as_bytes(0) != first.as_bytes(0));
    assert_eq!((during, steps), (rev, history));
    view.simulate_keystrokes("escape");
    draw(&mut view);
    let (restored, cancelled, after, steps) = frame(&mut view);
    assert_eq!((restored, after, steps), (start_y, rev, history));
    assert!(cancelled.as_bytes(0) == original.as_bytes(0));
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());

    view.simulate_mouse_down(label, MouseButton::Left, Modifiers::default());
    drag(&mut view, 40.);
    drag(&mut view, 80.);
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    let (committed, page, _, steps) = frame(&mut view);
    assert_eq!((committed, steps), (end_y, history + 1));
    assert!(page.as_bytes(0) == second.as_bytes(0));
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    let (undone, page, _, steps) = frame(&mut view);
    assert_eq!((undone, steps), (start_y, history));
    assert!(page.as_bytes(0) == original.as_bytes(0));
}

#[gpui::test]
fn word_toolbar_lists_work_without_a_lists_panel(cx: &mut TestAppContext) {
    use skaf_docs::doc::section::NumFormat;

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    view.update(|w, _| w.activate_window());
    view.run_until_parked();
    draw(&mut view);
    assert!(view.debug_bounds("word-panel-lists").is_none());
    assert!(view.debug_bounds("word-panel-format").is_some());
    view.simulate_resize(size(px(1720.), px(740.)));
    draw(&mut view);
    let state = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session.doc;
            let p = doc
                .styles
                .resolve_para(&doc.body[0].as_para().unwrap().props);
            p.numbering
                .and_then(|n| doc.numbering.level(n.num(), n.level()))
                .map(|l| l.format)
        })
    };
    click(&mut view, "word-bullets");
    assert_eq!(state(&mut view), Some(NumFormat::Bullet));
    click(&mut view, "word-numbering");
    assert_eq!(state(&mut view), Some(NumFormat::Decimal));
    click(&mut view, "word-numbering");
    assert_eq!(state(&mut view), None);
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
    let revision =
        |v: &mut VisualTestContext| v.update(|_, cx| editor.read(cx).word().unwrap().session.rev());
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
fn word_paragraph_panel_pairs_fields_and_edits_independent_options(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    view.update(|w, _| w.activate_window());
    view.run_until_parked();
    draw(&mut view);
    click(&mut view, "word-panel-format");
    for width in [390., 926., 1300.] {
        view.simulate_resize(size(px(width), px(980.)));
        draw(&mut view);
        let rows = [
            (
                "word-format-before",
                "word-format-before-label",
                "word-format-before-increase",
                "word-format-before-decrease",
            ),
            (
                "word-format-after",
                "word-format-after-label",
                "word-format-after-increase",
                "word-format-after-decrease",
            ),
        ];
        let panel = view.debug_bounds("word-inspector-scroll").unwrap();
        let mut previous: Option<gpui::Bounds<gpui::Pixels>> = None;
        for (id, label, up, down) in rows {
            let field = view.debug_bounds(id).unwrap();
            let label = view.debug_bounds(label).unwrap();
            let up = view.debug_bounds(up).unwrap();
            let down = view.debug_bounds(down).unwrap();
            assert!(
                panel.left() <= label.left()
                    && label.right() < field.left()
                    && field.right() <= panel.right()
            );
            assert_eq!(label.center().y, field.center().y);
            assert!(
                field.top() <= up.top()
                    && up.bottom() <= down.top()
                    && down.bottom() <= field.bottom()
            );
            assert!(field.center().x < up.left() && up.right() <= field.right());
            assert_eq!(field.right() - up.right(), px(1.), "{id} at {width}px");
            assert_eq!(up.left(), down.left());
            assert_eq!(up.right(), down.right());
            if let Some(prev) = previous {
                assert_eq!(field.left(), prev.left());
                assert!(prev.bottom() < field.top());
            }
            previous = Some(field);
        }
        assert!(view.debug_bounds("word-format-special").is_none());
        assert!(view.debug_bounds("word-format-by").is_none());
        assert!(view.debug_bounds("word-format-indent-left").is_none());
        assert!(view.debug_bounds("word-format-indent-right").is_none());
        assert!(view.debug_bounds("word-format-indent-first").is_none());
        let line = view.debug_bounds("word-format-line-spacing").unwrap();
        let after = view.debug_bounds("word-format-after").unwrap();
        assert_eq!(line.left(), after.left());
        assert!(after.bottom() < line.top());
    }
    let paragraph = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session.doc;
            doc.styles
                .resolve_para(&doc.body[0].as_para().unwrap().props)
        })
    };
    let initial = paragraph(&mut view);
    click(&mut view, "word-format-para.alignCenter");
    assert_eq!(
        paragraph(&mut view).align,
        skaf_docs::doc::props::Align::Center
    );
    click(&mut view, "word-format-before");
    view.simulate_input("7.5");
    view.simulate_keystrokes("enter");
    assert_eq!(paragraph(&mut view).space_before, 7.5);
    draw(&mut view);
    let label = view
        .debug_bounds("word-format-before-label")
        .unwrap()
        .center();
    let end = point(label.x + px(20.), label.y + px(28.));
    view.simulate_mouse_down(label, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    for dx in [4., 12., 20.] {
        view.simulate_mouse_move(
            point(label.x + px(dx), end.y),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        draw(&mut view);
    }
    assert_eq!(paragraph(&mut view).space_before, 7.5);
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(paragraph(&mut view).space_before, 12.5);
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).space_before, 7.5);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(label, MouseButton::Left, shift);
    view.simulate_mouse_move(end, Some(MouseButton::Left), shift);
    draw(&mut view);
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(paragraph(&mut view).space_before, 57.5);
    view.simulate_mouse_down(label, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    draw(&mut view);
    view.simulate_keystrokes("escape");
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(paragraph(&mut view).space_before, 57.5);
    click(&mut view, "word-format-after");
    view.simulate_input("20");
    view.simulate_keystrokes("escape");
    assert_eq!(paragraph(&mut view).space_after, initial.space_after);
    click(&mut view, "word-format-line-spacing");
    view.simulate_input("0");
    view.simulate_keystrokes("enter");
    assert_eq!(paragraph(&mut view).line_spacing, initial.line_spacing);
    view.simulate_input("1.37");
    view.simulate_keystrokes("enter");
    assert_eq!(
        paragraph(&mut view).line_spacing,
        skaf_docs::doc::props::LineSpacing::Multiple(1.37)
    );
    draw(&mut view);
    click(&mut view, "word-format-line-spacing-increase");
    assert_eq!(
        paragraph(&mut view).line_spacing,
        skaf_docs::doc::props::LineSpacing::Multiple(1.38)
    );
    click(&mut view, "word-format-line-spacing-decrease");
    assert_eq!(
        paragraph(&mut view).line_spacing,
        skaf_docs::doc::props::LineSpacing::Multiple(1.37)
    );
    click(&mut view, "word-format-before");
    view.simulate_input("3.25");
    view.simulate_keystrokes("tab");
    view.simulate_input("2.5");
    view.simulate_keystrokes("enter");
    assert_eq!(paragraph(&mut view).space_before, 3.25);
    assert_eq!(paragraph(&mut view).space_after, 2.5);
    click(&mut view, "word-format-before-increase");
    assert_eq!(paragraph(&mut view).space_before, 4.25);
    click(&mut view, "word-format-after");
    view.simulate_input("8.5");
    click(&mut view, "word-format-after-decrease");
    assert_eq!(paragraph(&mut view).space_after, 7.5);
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).space_after, 2.5);
    click(&mut view, "word-format-before");
    view.simulate_keystrokes("down");
    assert_eq!(paragraph(&mut view).space_before, 3.25);
    view.simulate_keystrokes("up enter");
    assert_eq!(paragraph(&mut view).space_before, 4.25);
    for (key, expected) in [
        ("exactly", skaf_docs::doc::props::LineSpacing::fixed(14.5)),
        ("atLeast", skaf_docs::doc::props::LineSpacing::minimum(14.5)),
    ] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let session = &mut e.word_mut().unwrap().session;
                session
                    .run("para.lineSpacing", &serde_json::json!({ (key):12. }))
                    .unwrap();
                cx.notify();
            });
            w.draw(cx).clear(cx);
        });
        click(&mut view, "word-format-line-spacing");
        view.simulate_input("14.5");
        view.simulate_keystrokes("enter");
        assert_eq!(paragraph(&mut view).line_spacing, expected);
    }
    draw(&mut view);
    assert!(view.debug_bounds("para.keepNext").is_none());
    click(&mut view, "word-format-pagination");
    click(&mut view, "para.keepNext");
    click(&mut view, "para.widowControl");
    let changed = paragraph(&mut view);
    assert_ne!(changed.keep_next, initial.keep_next);
    assert_ne!(changed.widow_control, initial.widow_control);
    assert_eq!(changed.keep_lines, initial.keep_lines);
    assert_eq!(changed.page_break_before, initial.page_break_before);
    click(&mut view, "word-undo");
    assert_eq!(paragraph(&mut view).widow_control, initial.widow_control);
    assert_eq!(paragraph(&mut view).keep_next, changed.keep_next);
}

#[gpui::test]
fn word_toolbar_fits_across_responsive_breakpoints(cx: &mut TestAppContext) {
    let (_editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    for width in [
        320., 390., 540., 580., 620., 660., 760., 860., 890., 930., 965., 980., 1060., 1100.,
        1280., 1380., 1420., 1720.,
    ] {
        view.simulate_resize(size(px(width), px(800.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("word-open").is_none(), "{width}px");
        assert!(view.debug_bounds("word-style").is_none());
        assert!(view.debug_bounds("word-font").is_some(), "font at {width}");
        assert!(
            view.debug_bounds("word-font-size").is_some(),
            "font size at {width}"
        );
        assert!(view.debug_bounds("word-more").is_some());
        for control in ["format.bold", "format.italic", "format.underline"] {
            assert_eq!(
                view.debug_bounds(control).is_some(),
                width >= 620.,
                "{control} at {width}"
            );
        }
        assert_eq!(
            view.debug_bounds("word-color").is_some(),
            width >= 660.,
            "word-color at {width}"
        );
        for control in ["word-grow", "word-shrink", "word-case"] {
            assert_eq!(
                view.debug_bounds(control).is_some(),
                width >= 860.,
                "{control} at {width}"
            );
        }
        for id in [
            "word-bullet-picker",
            "word-number-picker",
            "word-multilevel-picker",
        ] {
            assert_eq!(
                view.debug_bounds(id).is_some(),
                width >= 1100.,
                "{id} at {width}"
            );
        }
        let spacing = view.debug_bounds("word-line-spacing");
        assert_eq!(spacing.is_some(), width >= 1280., "spacing at {width}");
        if let Some(spacing) = spacing {
            let justify = view.debug_bounds("para.justify").unwrap();
            assert!(
                spacing.left() >= justify.right() && spacing.left() <= justify.right() + px(4.)
            );
            let shading = view.debug_bounds("word-shading").unwrap();
            let borders = view.debug_bounds("word-borders").unwrap();
            assert!(
                shading.left() >= spacing.right() && shading.left() <= spacing.right() + px(4.)
            );
            assert!(
                borders.left() >= shading.right() && borders.left() <= shading.right() + px(4.)
            );
            assert!(borders.right() <= view.debug_bounds("word-bullets").unwrap().left());
        }
        let save = view.debug_bounds("word-save").unwrap();
        assert!(save.right() <= px(width), "Save at {save:?} in {width}");
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let controls = view.debug_bounds("word-page-toolbar").unwrap();
        let toggle = view.debug_bounds("page-toolbar-auto-hide").unwrap();
        let alignment = view.debug_bounds("canvas-alignment").unwrap();
        assert!(
            alignment.right() <= controls.right(),
            "Alignment clips at {width}"
        );
        assert!(
            toggle.right() <= controls.right(),
            "Auto-hide clips at {width}"
        );
        assert!(
            controls.left() >= canvas.left() && controls.right() <= canvas.right(),
            "Controls at {controls:?} in {canvas:?} at {width}"
        );
    }
}

#[gpui::test]
fn word_rulers_measure_from_paper_edges_in_centimeters(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::ActualSize);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let position = view.debug_bounds("word-ruler-horizontal").unwrap().center();
    view.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let menu = view.debug_bounds("menu-panel").expect("ruler units menu");
    view.simulate_click(
        point(menu.center().x, menu.top() + menu.size.height * 0.75),
        Modifiers::default(),
    );
    view.run_until_parked();
    for zoom in [0.6, 1., 1.25] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let t = e.words.tabs.get_mut(&e.words.active.unwrap()).unwrap();
                assert!((t.session.units().pt_per_unit() - 72. / 2.54).abs() < 0.001);
                t.view.zoom = crate::Zoom::Scale(zoom);
                cx.notify();
            });
            w.draw(cx).clear(cx)
        });
        let left = view.debug_bounds("word-margin-left").unwrap().center().x;
        let paper = view.debug_bounds("word-paper").unwrap();
        let cm = paper.size.width / (8.5 * 2.54);
        let x_three = view
            .debug_bounds("word-ruler-label-x-3")
            .unwrap()
            .center()
            .x;
        let y_three = view
            .debug_bounds("word-ruler-label-y-0-3")
            .unwrap()
            .center()
            .y;
        assert!((x_three - paper.left() - cm * 3.).abs() <= px(1.));
        assert!((y_three - paper.top() - cm * 3.).abs() <= px(1.));
        let text = view.debug_bounds("word-ruler-text").unwrap();
        if zoom == 0.6 {
            // Both axes count the 2.54 cm margins, with no numerals in the shading.
            assert_eq!(
                view.debug_bounds("word-ruler-x-0").unwrap().left(),
                paper.left()
            );
            assert_eq!(
                view.debug_bounds("word-ruler-y-0-0").unwrap().top(),
                paper.top()
            );
            assert!(view.debug_bounds("word-ruler-x--1").is_none());
            assert!(view.debug_bounds("word-ruler-label-x-1").is_none());
            assert!(view.debug_bounds("word-ruler-label-x-20").is_none());
            assert!(view.debug_bounds("word-ruler-label-y-0-1").is_none());
            assert!(view.debug_bounds("word-ruler-label-y-0-26").is_none());
            assert!(view.debug_bounds("word-ruler-x-1").unwrap().left() < text.left());
            assert!(view.debug_bounds("word-ruler-x-20").unwrap().left() > text.right());
        }
        assert!((text.left() - left).abs() <= px(1.));
        assert!(
            (text.right() - view.debug_bounds("word-margin-right").unwrap().center().x).abs()
                <= px(1.)
        );
    }
}

#[gpui::test]
fn word_ruler_places_moves_and_removes_paragraph_tabs(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::{TabAlign, TabLeader, TabStop};
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let stops = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let t = editor.read(cx).word().unwrap();
            t.session
                .doc
                .styles
                .resolve_para(
                    &t.session
                        .doc
                        .para_at(&t.session.sel.drag.end)
                        .unwrap()
                        .props,
                )
                .tabs
        })
    };
    let dispatch = |v: &mut VisualTestContext, command| {
        v.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(v);
    };
    draw(&mut view);
    let origin = view.debug_bounds("word-margin-left").unwrap().center();
    let inch = view.debug_bounds("word-paper").unwrap().size.width / 8.5;
    let mods = Modifiers::default();
    assert!(view.debug_bounds("word-default-tab-36").is_some());
    let selector = view.debug_bounds("word-tab-selector").unwrap();
    view.simulate_click(selector.center(), mods);
    draw(&mut view);
    view.simulate_click(origin + point(inch * 2., px(0.)), mods);
    draw(&mut view);
    let center = TabStop {
        pos: 144.,
        appearance: From::from((TabAlign::Center, TabLeader::None)),
    };
    assert_eq!(stops(&mut view), vec![center]);
    assert!(view.debug_bounds("word-default-tab-36").is_none());
    assert!(view.debug_bounds("word-default-tab-144").is_none());
    assert!(view.debug_bounds("word-default-tab-180").is_some());
    let from = view.debug_bounds("word-tab-stop-144").unwrap().center();
    let to = from + point(inch, px(0.));
    view.simulate_mouse_down(from, MouseButton::Left, mods);
    view.simulate_mouse_move(to, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(stops(&mut view), vec![center]);
    view.simulate_mouse_up(to, MouseButton::Left, mods);
    draw(&mut view);
    let moved = TabStop {
        pos: 216.,
        ..center
    };
    assert_eq!(stops(&mut view), vec![moved]);
    dispatch(&mut view, Command::Undo);
    assert_eq!(stops(&mut view), vec![center]);
    dispatch(&mut view, Command::Redo);
    let from = view.debug_bounds("word-tab-stop-216").unwrap().center();
    let away = from + point(px(0.), px(50.));
    for cancel in [true, false] {
        view.simulate_mouse_down(from, MouseButton::Left, mods);
        view.simulate_mouse_move(away, MouseButton::Left, mods);
        if cancel {
            view.simulate_keystrokes("escape");
        }
        view.simulate_mouse_up(away, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(stops(&mut view), if cancel { vec![moved] } else { vec![] });
    }
    dispatch(&mut view, Command::Undo);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Tabs.docx");
    dispatch(&mut view, Command::Save(false));
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let (_, saved) = skaf_docs::Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        saved
            .styles
            .resolve_para(&saved.body[0].as_para().unwrap().props)
            .tabs,
        vec![moved]
    );
}

#[gpui::test]
fn word_ruler_hanging_indent_keeps_first_line_still(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let inch = view.debug_bounds("word-paper").unwrap().size.width / 8.5;
    let mods = Modifiers::default();
    for (name, delta, expected) in [
        ("word-indent-hanging", 0.5, (36., -36., 0.)),
        ("word-indent-left", 0.25, (54., -36., 0.)),
        ("word-indent-first", 0.25, (54., -18., 0.)),
        ("word-indent-right", -0.5, (54., -18., 36.)),
    ] {
        let from = view.debug_bounds(name).unwrap().center();
        let to = from + point(inch * delta, px(0.));
        view.simulate_mouse_down(from, MouseButton::Left, mods);
        if name == "word-indent-left" {
            // A one-step drag stays inside the grip below the ruler.
            let near = from + point(inch / 16., px(0.));
            view.simulate_mouse_move(near, MouseButton::Left, mods);
            draw(&mut view);
            assert!((view.debug_bounds(name).unwrap().center().x - near.x).abs() <= px(1.));
        }
        view.simulate_mouse_move(to, MouseButton::Left, mods);
        draw(&mut view);
        let origin = view.debug_bounds("word-margin-left").unwrap().center().x;
        for (id, pts) in [
            ("word-indent-hanging", expected.0),
            ("word-indent-left", expected.0),
            ("word-indent-first", expected.0 + expected.1),
            ("word-indent-right", 468. - expected.2),
        ] {
            let x = view.debug_bounds(id).unwrap().center().x;
            assert!(
                (x - origin - inch * (pts / 72.)).abs() <= px(1.),
                "{name} preview of {id}"
            );
        }
        view.simulate_mouse_up(to, MouseButton::Left, mods);
        draw(&mut view);
        view.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session.doc;
            let p = doc
                .styles
                .resolve_para(&doc.body[0].as_para().unwrap().props);
            assert_eq!(
                (p.indent_left, p.indent_first, p.indent_right),
                expected,
                "{name}"
            );
            assert!(p.tabs.is_empty());
        });
    }
}

#[gpui::test]
fn closing_a_save_toast_over_the_word_ruler_does_not_edit_the_document(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::ActualSize);
    let revision = view.update(|w, cx| {
        let revision = editor.update(cx, |e, cx| {
            e.message("Saved Word Mail Merge Sample.docx", cx);
            e.word().unwrap().session.rev()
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
        assert!(e.toast.is_none());
        assert_eq!(e.word().unwrap().session.rev(), revision);
        w.draw(cx).clear(cx);
    });

    view.simulate_click(close, Modifiers::default());
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_ne!(tab.session.rev(), revision);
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
    assert_eq!(notice.left(), strip.left());
    assert_eq!(notice.right(), strip.right());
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
        assert!(!editor.read(cx).word().unwrap().session.dirty);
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
fn word_document_strip_is_above_rulers_and_switches_and_closes_files(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        })
    });
    draw(&mut view);
    let strip = view.debug_bounds("document-strip").unwrap();
    let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
    let canvas = view.debug_bounds("word-canvas").unwrap();
    let grip = view.debug_bounds("word-indent-left").unwrap();
    let default_stop = view.debug_bounds("word-default-tab-36").unwrap();
    let baseline = view.debug_bounds("word-ruler-baseline").unwrap();
    let spine = view.debug_bounds("word-ruler-spine").unwrap();
    assert_eq!(spine.top(), baseline.top());
    assert_eq!(spine.right(), baseline.left());
    assert_eq!(baseline.bottom(), canvas.top());
    assert_eq!(ruler.bottom(), canvas.top());
    assert_eq!(grip.top(), canvas.top());
    assert_eq!(default_stop.top(), canvas.top());
    assert!((ruler.top() - strip.bottom()).abs() <= px(1.));
    assert_eq!(strip.left(), ruler.left());
    assert!(strip.contains(&view.debug_bounds("active-tab").unwrap().center()));
    let first = view.debug_bounds("word-document-1").unwrap();
    view.simulate_mouse_move(first.center(), None, Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        let hover = editor.read(cx).colors().hover;
        let mut face = first;
        face.size.width -= px(1.); // Leave the right divider visible.
        assert!(
            w.rendered_scene().quads.iter().any(|q| {
                q.bounds == face.scale(w.scale_factor())
                    && q.background.as_solid() == Some(hover.into())
                    && q.corner_radii == Default::default()
            }),
            "the tab hover should fill square corners up to the divider"
        );
    });
    view.simulate_click(first.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).words.active.unwrap().0, 1));
    let close = view.debug_bounds("word-document-close-2").unwrap();
    view.simulate_click(close.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).words.tabs.len(), 1);
        assert_eq!(editor.read(cx).words.active.unwrap().0, 1);
    });
}

fn select_menu_item_by_label(
    view: &mut VisualTestContext,
    label: &str,
) -> gpui::Bounds<gpui::Pixels> {
    view.simulate_accessibility_activation();
    for _ in 0..40 {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let tree = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        if tree["nodes"].as_object().unwrap().values().any(|node| {
            let aria = &node["aria"];
            aria["role"] == "MenuItem" && aria["label"] == label && aria["selected"] == true
        }) {
            return view.debug_bounds("menu-highlight").unwrap();
        }
        view.simulate_keystrokes("down");
    }
    panic!("Could not select the {label} menu item");
}

#[gpui::test]
fn more_pickers_replace_the_menu_on_the_first_frame(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let color = ("Font color…", "word-color-palette");
    let highlight = ("Text highlight color…", "word-highlight-palette");
    let bullet_library = ("Bullet Library…", "word-list-gallery");
    let numbering_library = ("Numbering Library…", "word-list-gallery");
    let multilevel_list = ("Multilevel List…", "word-list-gallery");
    let inset = px(6.);
    for (width, height, reduced, (label, selector)) in [
        (320., 640., false, color),
        (360., 420., true, color),
        (320., 640., true, highlight),
        (640., 460., false, highlight),
        (900., 740., false, highlight),
        (390., 740., false, bullet_library),
        (926., 740., true, numbering_library),
        (926., 740., false, multilevel_list),
    ] {
        view.update(|_, cx| cx.set_reduce_motion(reduced));
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let button = view.debug_bounds("word-more").unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        draw(&mut view);
        let position = select_menu_item_by_label(&mut view, label).center();
        let menu = view.debug_bounds("menu-panel").unwrap();
        view.simulate_mouse_move(position, None, Modifiers::default());
        view.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
        // Dispatch the release without letting the test executor draw extra frames.
        view.update(|w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
        });
        draw(&mut view);
        let picker = view.debug_bounds(selector).unwrap_or_else(|| {
            panic!(
                "missing {selector} on first frame at {width}, menu {menu:?}, row {position:?}, panel {:?}",
                view.debug_bounds("menu-panel")
            )
        });
        let panel = view.debug_bounds("menu-panel").unwrap();
        assert_eq!(panel.origin, menu.origin, "{selector} at {width}");
        assert_eq!(panel.size.width, menu.size.width);
        assert!(panel.bottom() <= px(height));
        assert_eq!(picker.left(), menu.left() + inset);
        assert_eq!(picker.right(), menu.right() - inset);
        let back = view.debug_bounds("word-more-back").unwrap();
        assert_eq!(back.top(), menu.top() + inset);
        assert_eq!(picker.top(), back.bottom());
        view.simulate_click(back.center(), Modifiers::default());
        draw(&mut view);
        assert!(view.debug_bounds(selector).is_none());
        assert!(view.debug_bounds("word-more-back").is_none());
        // Clear any hover on the row that appeared under the back button.
        view.simulate_mouse_move(button.center(), None, Modifiers::default());
        draw(&mut view);
        // Back transfers keyboard focus to More without closing the popup.
        select_menu_item_by_label(&mut view, label);
        assert_eq!(view.debug_bounds("menu-panel"), Some(menu));
        view.simulate_keystrokes("enter");
        draw(&mut view);
        assert!(
            view.debug_bounds(selector).is_some(),
            "could not reopen {selector} at {width}"
        );
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds(selector).is_none());
        view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));
    }
}

#[gpui::test]
fn word_text_format_shares_toolbar_icons_and_preserves_the_selection(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Underline;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let target = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(target.center(), Modifiers::default());
        draw(v);
    };
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            e.word_mut()
                .unwrap()
                .session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Format)),
                w,
                cx,
            );
        });
    });
    for width in [1300., 926., 390.] {
        view.simulate_resize(size(px(width), px(900.)));
        draw(&mut view);
        let panel = view.debug_bounds("word-inspector-scroll").unwrap();
        let mut x = panel.left();
        for id in [
            "word-format-bold",
            "word-format-italic",
            "word-format-underline",
            "word-format-strike",
            "word-format-super",
            "word-format-sub",
        ] {
            let icon = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(icon.size, size(px(32.), px(32.)), "{id} at {width}");
            assert!(
                icon.left() >= x && icon.right() <= panel.right(),
                "{id} at {width}"
            );
            x = icon.right();
        }
        click(&mut view, "word-format-font");
        assert!(view.debug_bounds("word-font-search").is_some());
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds("word-font-list").is_none());
    }
    click(&mut view, "word-format-bold");
    click(&mut view, "word-format-italic");
    click(&mut view, "word-format-underline-corner");
    click(&mut view, "Double underline");
    click(&mut view, "word-format-underline");
    click(&mut view, "word-format-underline");
    click(&mut view, "word-format-color-picker");
    assert!(view.debug_bounds("word-color-palette").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    click(&mut view, "word-format-character");
    assert!(view.debug_bounds("word-format-bold").is_none());
    assert_eq!(
        view.debug_bounds("word-format-appearance").unwrap().top()
            - view.debug_bounds("word-format-character").unwrap().bottom(),
        px(16.)
    );
    click(&mut view, "word-format-character");
    assert!(view.debug_bounds("word-format-bold").is_some());
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(session.selected_text(), "First");
        let props = &session.doc.body[0].as_para().unwrap().runs[0].props;
        assert_eq!(props.bold, Some(true));
        assert_eq!(props.italic, Some(true));
        assert_eq!(props.underline, Some(Underline::Double));
    });
}

#[gpui::test]
fn word_font_picker_filters_without_editing_the_document(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id| {
        draw(v);
        let position = v
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        v.simulate_click(position, Modifiers::default());
        draw(v);
    };
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let session = &mut e
                .words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session;
            session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
        })
    });
    click(&mut view, "word-font");
    let search = view.debug_bounds("word-font-search").unwrap();
    let current = view.debug_bounds("word-font-active").unwrap();
    let menu = view.debug_bounds("menu-panel").unwrap();
    let trigger = view.debug_bounds("word-font").unwrap();
    assert_eq!(menu.right(), trigger.right());
    assert!(menu.size.width >= trigger.size.width);
    assert!(current.top() >= search.bottom());
    assert!(current.contains(&view.debug_bounds("word-font-check").unwrap().center()));
    view.simulate_input("a");
    draw(&mut view);
    let first = view.debug_bounds("word-font-option-0").unwrap();
    assert_eq!(first.left(), menu.left() + px(4.));
    assert_eq!(
        view.debug_bounds("word-font-label-0").unwrap().left(),
        menu.left() + px(9.)
    );
    assert_eq!(first.top(), search.bottom());
    assert_eq!(view.debug_bounds("word-font-active"), Some(first));
    view.simulate_keystrokes("down");
    draw(&mut view);
    assert_eq!(
        view.debug_bounds("word-font-active").unwrap(),
        view.debug_bounds("word-font-option-1").unwrap()
    );
    assert_eq!(view.debug_bounds("word-font-search"), Some(search));
    view.simulate_keystrokes("backspace");
    draw(&mut view);
    assert_eq!(view.debug_bounds("word-font-active"), Some(current));
    view.simulate_input("zzzzzzzz");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-empty").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(session.selected_text(), "First");
        assert!(
            session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .font
                .is_none()
        );
    });
    click(&mut view, "word-font");
    view.simulate_input("tmnrm");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-option-0").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.focus.is_focused(w));
        let session = &e.word().unwrap().session;
        assert_eq!(session.selected_text(), "First");
        assert_eq!(
            session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .font
                .as_deref(),
            Some("Times New Roman")
        );
    });
    view.simulate_resize(size(px(390.), px(740.)));
    click(&mut view, "word-font");
    let menu = view.debug_bounds("menu-panel").unwrap();
    assert!(menu.left() >= px(0.) && menu.right() <= px(390.));
    assert!(view.debug_bounds("word-font-list").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_none());
    view.simulate_resize(size(px(320.), px(640.)));
    click(&mut view, "word-font");
    let menu = view.debug_bounds("menu-panel").unwrap();
    assert!(menu.left() >= px(0.) && menu.right() <= px(320.));
    view.simulate_input("grgia");
    click(&mut view, "word-font-option-0");
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(
            session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .font
                .as_deref(),
            Some("Georgia")
        );
    });
}

#[gpui::test]
fn word_font_size_allows_typing_and_popup_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id| {
        draw(v);
        let position = v
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        v.simulate_click(position, Modifiers::default());
        draw(v);
    };
    let current_run_size = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            editor.read(cx).word().unwrap().session.doc.body[0]
                .as_para()
                .unwrap()
                .runs[0]
                .props
                .size
        })
    };
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
        })
    });
    draw(&mut view);

    // Click inside the editable number field (left of the toggle button) and type a custom size.
    let trigger = view.debug_bounds("word-font-size").unwrap();
    let input_pos = point(trigger.left() + px(16.), trigger.center().y);
    view.simulate_click(input_pos, Modifiers::default());
    draw(&mut view);
    view.simulate_input("15");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(current_run_size(&mut view), Some(15.));
    view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));

    // Escape discards the typed draft without editing the document.
    view.simulate_click(input_pos, Modifiers::default());
    draw(&mut view);
    view.simulate_input("44");
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(current_run_size(&mut view), Some(15.));
    view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));

    // Clicking the chevron opens the preset popup below the trigger.
    click(&mut view, "word-font-size-toggle");
    let popup = view.debug_bounds("word-font-size-list").unwrap();
    assert!(popup.top() >= trigger.bottom());
    // Index 13 in SIZES is 20 pt.
    click(&mut view, "word-font-size-option-13");
    assert!(view.debug_bounds("word-font-size-list").is_none());
    assert_eq!(current_run_size(&mut view), Some(20.));
    view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));

    // Reopening shows the check on 20 pt, and ArrowDown + Enter selects 22 pt.
    click(&mut view, "word-font-size-toggle");
    assert!(view.debug_bounds("word-font-size-check").is_some());
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-size-list").is_none());
    assert_eq!(current_run_size(&mut view), Some(22.));

    // Out-of-range input is ignored and leaves the document size unchanged.
    view.simulate_click(input_pos, Modifiers::default());
    draw(&mut view);
    view.simulate_input("0");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(current_run_size(&mut view), Some(22.));
}

#[gpui::test]
fn word_underline_flyout_applies_the_sample_and_remembers_it(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Underline;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
            cx.notify();
        });
    });
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let check = |v: &mut VisualTestContext, style| {
        v.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            assert_eq!(session.selected_text(), "First");
            assert_eq!(
                session.doc.body[0].as_para().unwrap().runs[0]
                    .props
                    .underline,
                Some(style)
            );
        });
    };
    for (sample, style) in [
        ("Single underline", Underline::Single),
        ("Double underline", Underline::Double),
        ("Thick underline", Underline::Thick),
        ("Dotted underline", Underline::Dotted),
        ("Dashed underline", Underline::Dash),
        ("Dot-dash underline", Underline::DotDash),
        ("Dot-dot-dash underline", Underline::DotDotDash),
        ("Wavy underline", Underline::Wave),
    ] {
        click(&mut view, "format.underline-corner");
        assert!(view.debug_bounds("menu-panel").is_some());
        click(&mut view, sample);
        assert!(view.debug_bounds("menu-panel").is_none());
        check(&mut view, style);
    }
    click(&mut view, "word-undo");
    check(&mut view, Underline::DotDotDash);
    click(&mut view, "word-redo");
    check(&mut view, Underline::Wave);
    click(&mut view, "format.underline");
    check(&mut view, Underline::None);
    click(&mut view, "format.underline");
    check(&mut view, Underline::Wave);
    let at = view.debug_bounds("format.underline").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    check(&mut view, Underline::Wave);
    click(&mut view, "Thick underline");
    check(&mut view, Underline::Thick);
    // The pointer can move straight from a held tool to the desired style.
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let dotted = view.debug_bounds("Dotted underline").unwrap().center();
    view.simulate_mouse_move(dotted, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(dotted, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    check(&mut view, Underline::Dotted);
    click(&mut view, "format.underline-corner");
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("Dotted underline").is_none());
    check(&mut view, Underline::Dotted);
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    view.run_until_parked();
    click(&mut view, "Dashed underline");
    check(&mut view, Underline::Dash);
    view.simulate_resize(size(px(620.), px(740.)));
    click(&mut view, "format.underline-corner");
    view.simulate_keystrokes("down down enter");
    view.run_until_parked();
    check(&mut view, Underline::Double);
    view.simulate_resize(size(px(390.), px(740.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Underline");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    check(&mut view, Underline::None);
}

#[gpui::test]
fn word_font_color_preserves_selection_and_remembers_the_last_choice(cx: &mut TestAppContext) {
    use skaf_docs::doc::{
        props::{Rgb, TextColor},
        wordart::TextFill,
    };
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = &mut e.word_mut().unwrap().session;
            session.doc.settings.theme_colors[4] = Rgb(1, 2, 3);
            session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
            cx.notify();
        })
    });
    let check = |v: &mut VisualTestContext, color, gradient| {
        v.update(|w, cx| {
            let e = editor.read(cx);
            let session = &e.word().unwrap().session;
            assert!(e.focus.is_focused(w));
            assert_eq!(session.selected_text(), "First");
            let props = &session.doc.body[0].as_para().unwrap().runs[0].props;
            assert_eq!(props.color, color);
            assert_eq!(
                matches!(
                    props.text_effects.as_ref().and_then(|fx| fx.fill.as_ref()),
                    Some(TextFill::Gradient { .. })
                ),
                gradient
            );
        });
    };
    view.update(|w, cx| w.draw(cx).clear(cx));
    let tool = view.debug_bounds("word-color").unwrap();
    let corner = view.debug_bounds("word-color-picker").unwrap();
    assert_eq!(
        tool.size,
        view.debug_bounds("format.underline").unwrap().size
    );
    assert_eq!(corner.bottom_right(), tool.bottom_right());
    assert!(!corner.contains(&tool.center()));
    click(&mut view, "word-color-picker");
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    check(&mut view, None, false);
    click(&mut view, "word-color-picker");
    click(&mut view, "word-color-swatch-4");
    assert!(view.debug_bounds("word-color-palette").is_none());
    check(&mut view, Some(TextColor::explicit(Rgb(1, 2, 3))), false);
    click(&mut view, "word-undo");
    check(&mut view, None, false);
    // Opening the picker must not reapply the remembered color on release.
    for (at, button) in [
        (tool.center(), MouseButton::Left),
        (tool.center(), MouseButton::Right),
        (corner.center(), MouseButton::Right),
    ] {
        view.simulate_mouse_down(at, button, Modifiers::default());
        view.run_until_parked();
        if button == MouseButton::Left {
            view.executor().advance_clock(Duration::from_millis(400));
            view.run_until_parked();
        }
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("word-color-palette").is_some());
        view.simulate_mouse_up(at, button, Modifiers::default());
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("word-color-palette").is_some());
        view.simulate_keystrokes("escape");
        view.run_until_parked();
        check(&mut view, None, false);
    }
    view.simulate_mouse_down(tool.center(), MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(
        tool.bottom_right() + point(px(2.), px(2.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-color-palette").is_none());
    check(&mut view, None, false);
    click(&mut view, "word-color");
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-color-palette").is_none());
    check(&mut view, Some(TextColor::explicit(Rgb(1, 2, 3))), false);
    click(&mut view, "word-color-picker");
    click(&mut view, "word-color-gradient");
    click(&mut view, "word-color-gradient-0");
    check(&mut view, Some(TextColor::explicit(Rgb(1, 2, 3))), true);
    click(&mut view, "word-color-picker");
    click(&mut view, "word-color-auto");
    check(&mut view, Some(TextColor::Auto), false);
    click(&mut view, "word-undo");
    check(&mut view, Some(TextColor::explicit(Rgb(1, 2, 3))), true);
    // The shades share one outline but each band remains a separate target.
    for (swatch, row) in [
        ("word-color-swatch-70", 0.),
        ("word-color-swatch-90", 2.),
        ("word-color-swatch-110", 4.),
    ] {
        click(&mut view, "word-color-picker");
        click(&mut view, "word-color-more");
        click(&mut view, swatch);
        let shade = Rgb::from_hsl(0., 0.82, 0.85 - row * 0.175);
        check(&mut view, Some(TextColor::explicit(shade)), false);
    }
    // Remember a low-contrast color, then restore the dark shade.
    click(&mut view, "word-color-picker");
    click(&mut view, "word-color-swatch-0");
    click(&mut view, "word-undo");
    let dark_red = Some(TextColor::explicit(Rgb::from_hsl(
        0.,
        0.82,
        0.85 - 4. * 0.175,
    )));
    check(&mut view, dark_red, false);
    view.simulate_resize(size(px(660.), px(740.)));
    click(&mut view, "word-color-picker");
    let bounds = view.debug_bounds("word-color-palette").unwrap();
    assert!(bounds.left() >= px(0.) && bounds.right() <= px(660.));
    let white = view.debug_bounds("word-color-swatch-0").unwrap();
    let gradient = view.debug_bounds("word-color-gradient").unwrap();
    click(&mut view, "word-color-contrast");
    assert_eq!(view.debug_bounds("word-color-swatch-0"), Some(white));
    assert_eq!(view.debug_bounds("word-color-gradient"), Some(gradient));
    click(&mut view, "word-color-swatch-0");
    click(&mut view, "word-color-swatch-10");
    click(&mut view, "word-color-swatch-63");
    click(&mut view, "word-color-gradient");
    assert!(view.debug_bounds("word-color-swatch-1").is_some());
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    click(&mut view, "word-color");
    check(&mut view, dark_red, false);
    click(&mut view, "word-color-picker");
    click(&mut view, "word-color-swatch-1");
    check(&mut view, Some(TextColor::explicit(Rgb::BLACK)), false);
    click(&mut view, "word-color-picker");
    click(&mut view, "word-color-more");
    click(&mut view, "word-color-swatch-70");
    view.simulate_input("#fff");
    click(&mut view, "word-color-apply");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    assert!(view.debug_bounds("word-color-apply").is_some());
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("#123abc");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    check(
        &mut view,
        Some(TextColor::explicit(Rgb(0x12, 0x3a, 0xbc))),
        false,
    );
    click(&mut view, "word-color-picker");
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    assert!(view.debug_bounds("word-color-palette").is_none());
    check(
        &mut view,
        Some(TextColor::explicit(Rgb(0x12, 0x3a, 0xbc))),
        false,
    );

    view.simulate_resize(size(px(320.), px(640.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Font color…");
    view.simulate_keystrokes("enter");
    // Turn off the contrast filter to make gradients available again.
    click(&mut view, "word-color-contrast");
    for page in ["word-color-more", "word-color-gradient"] {
        click(&mut view, page);
        assert!(view.debug_bounds("word-more-back").is_none());
        click(&mut view, "word-color-back");
        assert!(view.debug_bounds("word-more-back").is_some());
    }
    click(&mut view, "word-color-swatch-68");
    check(
        &mut view,
        Some(TextColor::explicit(Rgb(0, 0x20, 0x60))),
        false,
    );
}

#[gpui::test]
fn word_highlight_palette_applies_only_native_highlights(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Highlight;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_accessibility_activation();
    view.simulate_resize(size(px(1380.), px(800.)));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.word_mut()
                .unwrap()
                .session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
            cx.notify();
        })
    });
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, name: &'static str| {
        draw(v);
        let bounds = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        draw(v);
    };
    let check = |v: &mut VisualTestContext, expected: Highlight| {
        v.update(|w, cx| {
            let e = editor.read(cx);
            let session = &e.word().unwrap().session;
            assert!(e.focus.is_focused(w));
            assert_eq!(session.selected_text(), "First");
            let props = &session.doc.body[0].as_para().unwrap().runs[0].props;
            assert_eq!(props.highlight.unwrap_or_default(), expected);
            assert_eq!(props.color, None);
            assert_eq!(props.shading, None);
        });
    };
    click(&mut view, "word-highlight");
    check(&mut view, Highlight::Yellow);
    let tool = view.debug_bounds("word-highlight").unwrap();
    assert_eq!(
        view.debug_bounds("word-highlight-picker")
            .unwrap()
            .bottom_right(),
        tool.bottom_right()
    );
    view.simulate_mouse_down(tool.center(), MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(tool.center(), MouseButton::Right, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-highlight-palette").is_some());
    let tree = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let nodes = tree["nodes"].as_object().unwrap();
    for color in Highlight::ALL {
        assert!(
            nodes
                .values()
                .any(|node| node["aria"]["label"] == color.name()),
            "missing {color:?}"
        );
    }
    click(&mut view, "word-highlight-cyan");
    check(&mut view, Highlight::Turquoise);
    click(&mut view, "word-undo");
    check(&mut view, Highlight::Yellow);
    view.simulate_mouse_down(tool.center(), MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    draw(&mut view);
    view.simulate_mouse_up(tool.center(), MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-highlight-palette").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    check(&mut view, Highlight::Yellow);
    click(&mut view, "word-highlight");
    check(&mut view, Highlight::Turquoise);
    view.update(|_, cx| {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("highlight.docx");
        let doc = &editor.read(cx).word().unwrap().session.doc;
        skaf_docs::Storage::default()
            .save(&path, doc, true)
            .unwrap();
        let (_, saved) = skaf_docs::Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved.body[0].as_para().unwrap().runs[0].props.highlight,
            Some(Highlight::Turquoise)
        );
    });
    click(&mut view, "word-highlight-picker");
    click(&mut view, "word-highlight-contrast");
    click(&mut view, "word-highlight-black");
    assert!(view.debug_bounds("word-highlight-palette").is_some());
    click(&mut view, "word-highlight-none");
    check(&mut view, Highlight::None);
    view.simulate_resize(size(px(320.), px(640.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Text highlight color…");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let palette = view.debug_bounds("word-highlight-palette").unwrap();
    assert!(palette.left() >= px(0.) && palette.right() <= px(320.));
    click(&mut view, "word-highlight-yellow");
    check(&mut view, Highlight::Yellow);
}

#[gpui::test]
fn formatting_menu_keeps_rows_even_and_endpoints_visible(cx: &mut TestAppContext) {
    let (_editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    for (width, height) in [(390., 740.), (640., 460.)] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let button = view.debug_bounds("word-more").unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        draw(&mut view);
        let panel = view.debug_bounds("menu-panel").unwrap();
        assert!(panel.top() >= button.bottom() && panel.bottom() <= px(height));

        let first = select_menu_item_by_label(&mut view, "Paragraph style");
        assert!(first.top() > panel.top());

        let strike = select_menu_item_by_label(&mut view, "Strikethrough");
        let font = select_menu_item_by_label(&mut view, "Font color…");
        let highlight = select_menu_item_by_label(&mut view, "Text highlight color…");
        let alignment = select_menu_item_by_label(&mut view, "Alignment");
        assert_eq!(strike.size.height, font.size.height);
        assert_eq!(highlight.size.height, font.size.height);
        assert_eq!(alignment.size.height, font.size.height);
        assert_eq!(font.top() - strike.top(), highlight.top() - font.top());
        assert_eq!(
            alignment.top() - highlight.top(),
            highlight.top() - font.top()
        );

        let last = select_menu_item_by_label(&mut view, "Outline view");
        assert!(last.top() > panel.top() && last.bottom() < panel.bottom());
        assert_eq!(strike.size.height, last.size.height);
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds("menu-panel").is_none());
    }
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
        editor.read(cx).words.active.unwrap()
    });
    let edit = view.debug_bounds("word-edit-copy").unwrap();
    view.simulate_click(edit.center(), Modifiers::default());
    view.update(|_, cx| {
        let shell = editor.read(cx);
        assert_ne!(shell.words.active, Some(source));
        assert!(shell.words.tabs[&source].storage.read_only());
        let copy = shell.word().unwrap();
        assert!(!copy.storage.read_only() && copy.storage.path().is_none());
        assert_eq!(copy.session.doc.plain_text(StoryRef::Body), "Original");
    });
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[gpui::test]
fn word_styles_pane_applies_creates_and_clears_styles(cx: &mut TestAppContext) {
    use serde_json::json;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id| {
        draw(v);
        let position = v
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        v.simulate_click(position, Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    let expect_style = |v: &mut VisualTestContext, id: Option<&str>| {
        v.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            let paragraph = session.doc.para_at(&session.sel.drag.end).unwrap();
            assert_eq!(paragraph.props.style.as_deref(), id);
        });
    };
    click(&mut view, "word-styles");
    assert!(view.debug_bounds("word-current-style").is_some());
    click(&mut view, "word-style-Heading1");
    expect_style(&mut view, Some("Heading1"));
    click(&mut view, "word-current-style-edit");
    assert!(view.debug_bounds("word-style-dialog").is_some());
    click(&mut view, "cancel");
    expect_style(&mut view, Some("Heading1"));
    let heading = view.debug_bounds("word-style-Heading2").unwrap().center();
    view.simulate_mouse_move(heading, None, Modifiers::default());
    draw(&mut view);
    click(&mut view, "word-style-edit-Heading2");
    click(&mut view, "word-style-edit-italic");
    click(&mut view, "accept");
    expect_style(&mut view, Some("Heading1"));
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(
            session.doc.styles.get("Heading2").unwrap().chr.italic,
            Some(true)
        );
    });
    click(&mut view, "word-style-guides");
    assert!(view.debug_bounds("word-page-style-guide").is_some());
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor
                .words
                .tabs
                .get_mut(&editor.words.active.unwrap())
                .unwrap();
            tab.session
                .run("select.text", &json!({"text": "First"}))
                .unwrap();
            editor.dispatch(Command::Word(Action::Run("format.bold")), w, cx);
        });
    });
    click(&mut view, "word-direct-formatting-guides");
    assert!(
        view.debug_bounds("word-page-direct-formatting-guide")
            .is_some()
    );
    let undo_before = view.update(|_, cx| editor.read(cx).word().unwrap().session.undo_depth());
    click(&mut view, "word-style-new");
    assert!(view.debug_bounds("word-style-dialog").is_some());
    view.simulate_input("Report heading");
    let select_all = if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    };
    click(&mut view, "word-style-font");
    assert!(view.debug_bounds("word-font-search").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-style-dialog").is_some());
    assert!(view.debug_bounds("word-font-search").is_none());
    click(&mut view, "word-style-font");
    view.simulate_input("Georgia");
    click(&mut view, "word-font-option-0");
    assert!(view.debug_bounds("word-font-search").is_none());
    click(&mut view, "word-style-size");
    view.simulate_keystrokes(select_all);
    view.simulate_input("22");
    click(&mut view, "accept");
    draw(&mut view);
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let new = session.doc.styles.find("Report heading").unwrap();
        assert_eq!(new.based_on.as_deref(), Some("Heading1"));
        assert_eq!(new.chr.bold, Some(true));
        assert_eq!(new.chr.font.as_deref(), Some("Georgia"));
        assert_eq!(session.undo_depth(), undo_before + 1);
        assert_eq!(new.chr.size, Some(22.));
        assert_eq!(
            session
                .doc
                .para_at(&session.sel.drag.end)
                .unwrap()
                .props
                .style
                .as_deref(),
            Some(new.id.as_str())
        );
    });
    click(&mut view, "word-styles-clear");
    expect_style(&mut view, None);
    click(&mut view, "word-styles");
    assert!(view.debug_bounds("word-current-style").is_none());
    view.update(|_, cx| assert!(!editor.read(cx).word().unwrap().session.view.styles_pane));
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Run("styles.apply")), w, cx);
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-current-style").is_some());

    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor
                .words
                .tabs
                .get_mut(&editor.words.active.unwrap())
                .unwrap();
            tab.session
                .run("select.text", &json!({"text": "First"}))
                .unwrap();
            cx.notify();
        });
    });
    click(&mut view, "word-styles-select-all");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .has_style_selection()
        )
    });

    for (width, height) in [(1100., 530.), (320., 640.)] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let add = view.debug_bounds("word-style-new").unwrap();
        let filter = view.debug_bounds("word-style-filter").unwrap();
        assert!(add.right() <= filter.left());
        assert_eq!(add.center().y, filter.center().y);
        let list = view.debug_bounds("word-style-list").unwrap();
        assert!(list.size.height > px(36.));
        for id in [
            "word-styles-clear",
            "word-style-guides",
            "word-direct-formatting-guides",
        ] {
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                bounds.top() >= list.bottom(),
                "{id} overlaps the style list"
            );
            assert!(
                bounds.bottom() <= px(height),
                "{id} is outside the viewport"
            );
        }
    }
}
