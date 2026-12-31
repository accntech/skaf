use super::*;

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
                .session()
                .doc
                .plain_text(StoryRef::Body),
            original
        );
    });
    click_exam_control(&mut view, "exam-apply-question");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let tab = e.word().unwrap();
        assert_eq!(tab.session().doc.plain_text(StoryRef::Body), expected);
        assert_eq!(tab.session().undo_depth(), 1);
        let formatter = e.dialog.as_ref().unwrap().body.exam_choices().unwrap();
        assert!(formatter.applied_item());
        assert_eq!(formatter.changes(), 1);
    });
    click_exam_control(&mut view, "accept");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let content = e.word().unwrap().session().doc.plain_text(StoryRef::Body);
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
            e.test_word_mut()
                .unwrap()
                .session_mut()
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
            tab.session().doc.plain_text(StoryRef::Body),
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
            e.test_word_mut()
                .unwrap()
                .session_mut()
                .set_selection(range);
            e.dispatch(Command::Word(Action::FormatExamChoices), w, cx);
        });
    });
    click_exam_control(&mut view, "exam-scope-manual");
    click_exam_control(&mut view, "exam-layout-two");
    click_exam_control(&mut view, "accept");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let tab = e.word().unwrap();
        assert_eq!(tab.session().doc.plain_text(StoryRef::Body),
            "16. Which amount applies?\na) 78,000\tc) 90,000\nb) 73,000\td) 81,000  \n17. Next question?");
        assert!(e.dialog.is_none());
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
            e.test_word_mut()
                .unwrap()
                .session_mut()
                .set_selection(skaf_docs::Selection::new(Pos::body(0, 0), Pos::body(0, 3)));
        });
        w.draw(cx).clear(cx);
    });
    let paper = view.debug_bounds("word-paper").unwrap();
    let at = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.test_word_mut().unwrap();
            let layout = tab.session_mut().layout();
            let caret = layout.caret_on(&Pos::body(0, 1), 0).unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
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
        assert_eq!(tab.session().doc.plain_text(StoryRef::Body), "new text");
        assert_eq!(
            tab.session().doc.body[0].as_para().unwrap().runs[0]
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
            let session = editor.test_word_mut().unwrap().session_mut();
            session.view.proofing = false;
            session.set_selection(selection.clone());
        });
        w.draw(cx).clear(cx);
    });
    let paper = view.debug_bounds("word-paper").unwrap();
    let click_at = |view: &mut VisualTestContext, pos: Pos| {
        let at = view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let tab = editor.test_word_mut().unwrap();
                let caret = tab.session_mut().layout().caret_on(&pos, 0).unwrap();
                let scale = tab.viewport().zoom_percent() / 75.;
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
            let session = editor.read(cx).word().unwrap().session();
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
            assert_eq!(
                editor
                    .test_word_mut()
                    .unwrap()
                    .session_mut()
                    .layout()
                    .pages
                    .len(),
                4
            );
            editor.dispatch(Command::Undo, w, cx);
            assert_eq!(
                editor
                    .test_word_mut()
                    .unwrap()
                    .session_mut()
                    .layout()
                    .pages
                    .len(),
                3
            );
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
            let session = editor.test_word_mut().unwrap().session_mut();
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
        assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 1);
    });
    let landscape = view.debug_bounds("word-layout-landscape").unwrap();
    view.simulate_click(landscape.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        let sections = editor.read(cx).word().unwrap().session().doc.sections();
        assert!(!sections[0].1.landscape);
        assert!(sections[1].1.landscape);
    });

    let remove = view.debug_bounds("word-remove-section-1").unwrap();
    view.simulate_click(remove.center(), Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            assert_eq!(session.doc.sections().len(), 1);
            assert!(!session.doc.sections()[0].1.landscape);
            assert_eq!(session.layout().pages.len(), 3);
            editor.dispatch(Command::Undo, w, cx);
            let sections = editor.word().unwrap().session().doc.sections();
            assert_eq!(sections.len(), 2);
            assert!(sections[1].1.landscape);
        });
    });
}

#[gpui::test]
fn docs_sidebar_scrolls_the_canvas_to_the_selected_page(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    // Keep all three thumbnails clickable while retargeting the page animation.
    view.simulate_resize(size(px(1100.), px(850.)));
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
    let page = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.read(cx).word().unwrap().viewport().view.page)
    };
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
            tab.session()
                .doc
                .plain_text(StoryRef::Body)
                .contains("Second!")
        );
        assert_eq!(tab.session().page_hint, 1);
        tab.session().sel.clone()
    });
    wheel(&mut view, px(-4000.));
    assert!(view.debug_bounds("word-paper-1").is_none());
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session().sel, selection));
    // Previous must now navigate from the third sheet, even though the caret is on the second.
    click(&mut view, "word-previous");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session().page_hint, 1));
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
            tab.session()
                .doc
                .plain_text(StoryRef::Body)
                .starts_with("XFirst")
        );
    });
    assert!(canvas.contains(&caret(&mut view)));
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
        v.update(|_, cx| margins(&editor.read(cx).word().unwrap().session().doc))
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
            assert_eq!(e.word().unwrap().viewport().view.page, 1);
            let session = e
                .workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut();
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
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 1));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Show ruler");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    draw(&mut view);
    assert!(view.debug_bounds("word-ruler-horizontal").is_none());
    assert!(view.debug_bounds("word-ruler-vertical").is_none());
}

#[gpui::test]
fn word_outline_toolbar_fits_the_canvas(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id| {
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    draw(&mut view);
    if view.debug_bounds("word-navigation-list").is_none() {
        click(&mut view, "word-pages");
    }
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.run_word("view.outline", serde_json::json!({}), w, cx)
        });
    });

    for (width, height, full) in [
        (320., 320., false),
        (735., 760., false),
        (1400., 760., true),
        (860., 760., false),
    ] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let bar = view.debug_bounds("word-outline-bar").unwrap();
        if width == 860. {
            assert!(view.debug_bounds("word-navigation-list").is_some());
            assert!(view.debug_bounds("word-inspector-divider").is_some());
            assert!(bar.size.width < px(600.));
        }
        let controls = [
            "word-outline-level",
            "word-outline-show-level",
            "word-outline-close",
        ]
        .into_iter()
        .chain(full.then_some("word-outline-formatting"))
        .chain((!full).then_some("word-outline-more"));
        for id in controls {
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                bar.left() <= bounds.left() && bounds.right() <= bar.right(),
                "{id} at {width}"
            );
        }
        assert_eq!(view.debug_bounds("word-outline-promote").is_some(), full);
    }

    click(&mut view, "word-outline-more");
    assert!(view.debug_bounds("menu-panel").is_some());
    select_menu_item_by_label(&mut view, "Promote heading");
    select_menu_item_by_label(&mut view, "Show first line only");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    draw(&mut view);
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .view
                .outline
                .first_line_only
        );
    });
    click(&mut view, "word-outline-close");
    assert!(view.debug_bounds("word-outline-bar").is_none());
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
            let session = e
                .workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut();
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
            let session = editor.read(cx).word().unwrap().session();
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
fn word_paragraph_shading_and_borders_preserve_partial_selection(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Rgb;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_resize(size(px(1300.), px(900.)));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.test_word_mut()
                .unwrap()
                .session_mut()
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
            let session = editor.read(cx).word().unwrap().session();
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
            let session = e.test_word_mut().unwrap().session_mut();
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
            let session = editor.read(cx).word().unwrap().session();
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
                tab.session().rev(),
                tab.session().undo_history().len(),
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
        let before = view.debug_bounds("word-format-before").unwrap();
        let after = view.debug_bounds("word-format-after").unwrap();
        assert_eq!(before.top(), after.top());
        assert!(before.right() < after.left());
        for (id, label, up, down) in rows {
            let field = view.debug_bounds(id).unwrap();
            let label = view.debug_bounds(label).unwrap();
            let up = view.debug_bounds(up).unwrap();
            let down = view.debug_bounds(down).unwrap();
            assert!(
                panel.left() <= label.left()
                    && panel.left() <= field.left()
                    && field.right() <= panel.right()
            );
            assert!(label.bottom() <= field.top());
            assert!(
                field.top() <= up.top()
                    && up.bottom() <= down.top()
                    && down.bottom() <= field.bottom()
            );
            assert!(field.center().x < up.left() && up.right() <= field.right());
            assert_eq!(field.right() - up.right(), px(1.), "{id} at {width}px");
            assert_eq!(up.left(), down.left());
            assert_eq!(up.right(), down.right());
        }
        assert!(view.debug_bounds("word-format-special").is_none());
        assert!(view.debug_bounds("word-format-by").is_none());
        assert!(view.debug_bounds("word-format-indent-left").is_none());
        assert!(view.debug_bounds("word-format-indent-right").is_none());
        assert!(view.debug_bounds("word-format-indent-first").is_none());
        let line = view.debug_bounds("word-format-line-spacing").unwrap();
        let mode = view.debug_bounds("word-format-spacing-corner").unwrap();
        assert_eq!(mode.left(), before.left());
        assert_eq!(line.left(), after.left());
        assert!(after.bottom() < line.top());
    }
    let paragraph = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session().doc;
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
                let session = e.test_word_mut().unwrap().session_mut();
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
fn word_ruler_places_moves_and_removes_paragraph_tabs(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::{TabAlign, TabLeader, TabStop};
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let stops = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let t = editor.read(cx).word().unwrap();
            t.session()
                .doc
                .styles
                .resolve_para(
                    &t.session()
                        .doc
                        .para_at(&t.session().sel.drag.end)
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
            e.test_word_mut()
                .unwrap()
                .session_mut()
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
            assert!(
                icon.size.height >= px(30.) && icon.size.height <= px(32.),
                "{id} at {width}: {:?}",
                icon.size
            );
            assert!(
                icon.left() >= x && icon.right() <= panel.right(),
                "{id} at {width}"
            );
            x = icon.right();
        }
        let underline = view.debug_bounds("word-format-underline").unwrap();
        let options = view.debug_bounds("word-format-underline-corner").unwrap();
        let strike = view.debug_bounds("word-format-strike").unwrap();
        assert!(
            underline.size.width > options.size.width,
            "at {width}: underline {underline:?}, options {options:?}"
        );
        assert_eq!(underline.right(), options.left(), "at {width}");
        assert!(options.right() <= strike.left(), "at {width}");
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
        view.debug_bounds("word-format-paragraph").unwrap().top()
            - view.debug_bounds("word-format-character").unwrap().bottom(),
        px(16.)
    );
    click(&mut view, "word-format-character");
    assert!(view.debug_bounds("word-format-bold").is_some());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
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
            let session = e
                .workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut();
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
        let session = editor.read(cx).word().unwrap().session();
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
        let session = e.word().unwrap().session();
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
        let session = editor.read(cx).word().unwrap().session();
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
            editor.read(cx).word().unwrap().session().doc.body[0]
                .as_para()
                .unwrap()
                .runs[0]
                .props
                .size
        })
    };
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut()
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

    // Hover uses one fill across the field. The open chevron keeps that fill
    // when the pointer leaves the control.
    let toggle = view.debug_bounds("word-font-size-toggle").unwrap();
    let assert_hover_fill = |v: &mut VisualTestContext, open| {
        draw(v);
        v.update(|w, cx| {
            let hover = ::ui::palette(cx).controls.hover.into();
            let scale = w.scale_factor();
            let toggle = toggle.scale(scale);
            let mut paints = Vec::new();
            for path in &w.rendered_scene().paths {
                path.append_to(&mut paints, &mut Vec::new(), &mut Vec::new());
            }
            assert!(paints.iter().any(|paint| {
                paint.color.as_solid() == Some(hover)
                    && if open {
                        toggle.contains(&paint.bounds.center())
                            && paint.bounds.size.width <= toggle.size.width
                    } else {
                        paint.bounds.contains(&input_pos.scale(scale))
                            && paint.bounds.contains(&toggle.center())
                            && paint.bounds.size.width <= trigger.size.width.scale(scale)
                    }
            }));
        });
    };
    view.simulate_mouse_move(toggle.center(), None, Modifiers::default());
    assert_hover_fill(&mut view, false);

    // Clicking the chevron opens the preset popup below the trigger.
    click(&mut view, "word-font-size-toggle");
    let popup = view.debug_bounds("word-font-size-list").unwrap();
    assert!(popup.top() >= trigger.bottom());
    view.simulate_mouse_move(
        point(trigger.center().x, trigger.top() - px(8.)),
        None,
        Modifiers::default(),
    );
    assert_hover_fill(&mut view, true);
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
            let session = e.test_word_mut().unwrap().session_mut();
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
            let session = e.word().unwrap().session();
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
            let session = editor.read(cx).word().unwrap().session();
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
        let session = editor.read(cx).word().unwrap().session();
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
                .workspace
                .secondary
                .test_tab_mut(editor.active_word().unwrap())
                .unwrap();
            tab.session_mut()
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
    let undo_before = view.update(|_, cx| editor.read(cx).word().unwrap().session().undo_depth());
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
        let session = editor.read(cx).word().unwrap().session();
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
    view.update(|_, cx| assert!(!editor.read(cx).word().unwrap().session().view.styles_pane));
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
                .workspace
                .secondary
                .test_tab_mut(editor.active_word().unwrap())
                .unwrap();
            tab.session_mut()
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
                .session()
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
