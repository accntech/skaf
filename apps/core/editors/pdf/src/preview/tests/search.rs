use super::*;

fn searchable_editor(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            for page in [0, 2] {
                e.edit(
                    crate::Edit::AddText {
                        page,
                        text: skaf_pdf_engine::AddedText {
                            rect: [72., 660., 180., 690.],
                            text: "Orchard".into(),
                            size: 14.,
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
            }
        });
    });
    (editor, view)
}

#[gpui::test]
fn find_shows_progress_and_slides_in_the_latest_results(cx: &mut TestAppContext) {
    let (editor, mut view) = searchable_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::Search, w, cx));
        w.draw(cx).clear(cx);
    });
    let controls = view.debug_bounds("next-find").unwrap();
    let indicator_bounds = |view: &mut VisualTestContext, selector| {
        let field = view.debug_bounds("find-field").unwrap();
        let indicator = view.debug_bounds(selector).unwrap();
        (indicator.origin - field.origin, indicator.size)
    };
    let indicator = indicator_bounds(&mut view, "find-icon");
    view.update(|w, cx| {
        cx.set_reduce_motion(false);
        editor.update(cx, |e, cx| e.find("Orchard".into(), true, cx));
        w.draw(cx).clear(cx);
    });
    assert_eq!(indicator_bounds(&mut view, "find-spinner"), indicator);
    assert!(view.debug_bounds("find-icon").is_none());
    assert!(view.debug_bounds("find-results").is_none());

    view.background_executor
        .advance_clock(Duration::from_millis(140));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("find-spinner").is_none());
    assert_eq!(indicator_bounds(&mut view, "find-icon"), indicator);
    let entering = view.debug_bounds("find-results").unwrap();
    assert_eq!(
        view.debug_bounds("next-find").unwrap().top(),
        controls.top()
    );

    view.background_executor
        .advance_clock(Duration::from_millis(200));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let settled = view.debug_bounds("find-results").unwrap();
    let remaining_slide = entering.top() - settled.top();
    assert!(remaining_slide > px(0.) && remaining_slide <= px(10.));
    assert_eq!(view.debug_bounds("next-find"), Some(controls));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Match(false), w, cx);
            assert_eq!(e.find_ui.result(), Some(1));
        });
        w.draw(cx).clear(cx);
    });
    assert_eq!(view.debug_bounds("find-results"), Some(settled));

    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        editor.update(cx, |e, cx| {
            e.find("needle-never-in-the-document".into(), true, cx);
            e.find("Orchard".into(), true, cx);
        });
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("find-spinner").is_some());
    view.background_executor
        .advance_clock(Duration::from_millis(140));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("find-spinner").is_none());
    assert_eq!(view.debug_bounds("find-results"), Some(settled));

    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.find(String::new(), true, cx));
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("find-spinner").is_none());
    assert!(view.debug_bounds("find-results").is_none());
}

#[gpui::test]
fn fuzzy_pdf_find_maps_a_typo_to_the_matched_glyphs(cx: &mut TestAppContext) {
    let (editor, mut view) = searchable_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::Search, w, cx));
        w.draw(cx).clear(cx);
    });
    view.simulate_input("Orhcard");
    view.background_executor
        .advance_clock(Duration::from_millis(140));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.update(|_, cx| assert!(editor.read(cx).find_ui.results().is_empty()));

    let checkbox = view.debug_bounds("pdf-find-fuzzy").unwrap();
    view.simulate_click(checkbox.center(), Modifiers::default());
    view.background_executor
        .advance_clock(Duration::from_millis(140));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.find_ui.results().len(), 2);
        for (_, glyphs, excerpt) in editor.find_ui.results() {
            assert_eq!(glyphs.len(), 7);
            assert!(excerpt.text.contains("Orchard"));
        }
    });
}

#[gpui::test]
fn refreshing_search_after_undo_does_not_jump_to_the_first_match(cx: &mut TestAppContext) {
    let (editor, mut view) = searchable_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Jump(2), w, cx);
            e.panel = Some(super::super::Panel::Search);
            e.find_ui.query = "Orchard".into();
            add_stroke(e, cx);
            e.dispatch(Command::Undo, w, cx);
            assert!(e.find_ui.searching());
        });
    });
    view.background_executor
        .advance_clock(Duration::from_millis(200));
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(!e.find_ui.searching());
        assert_eq!(e.find_ui.results()[0].0, 0);
        assert_eq!(e.page(), 2);
        assert_eq!(e.find_ui.results()[e.find_ui.result().unwrap()].0, e.page());
    });
}
