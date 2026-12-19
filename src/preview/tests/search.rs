use super::*;

#[gpui::test]
fn find_shows_progress_and_slides_in_the_latest_results(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::Search, w, cx));
        w.draw(cx).clear(cx);
    });
    let controls = view.debug_bounds("next-find").unwrap();
    view.update(|w, cx| {
        cx.set_reduce_motion(false);
        editor.update(cx, |e, cx| e.find("Alpine".into(), true, cx));
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("find-spinner").is_some());
    assert!(view.debug_bounds("find-results").is_none());

    view.background_executor
        .advance_clock(Duration::from_millis(140));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("find-spinner").is_none());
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
            assert_eq!(e.result, 1);
        });
        w.draw(cx).clear(cx);
    });
    assert_eq!(view.debug_bounds("find-results"), Some(settled));

    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        editor.update(cx, |e, cx| {
            e.find("needle-never-in-the-sample".into(), true, cx);
            e.find("Alpine".into(), true, cx);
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
fn refreshing_search_after_undo_does_not_jump_to_the_first_match(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Jump(2), w, cx);
            e.panel = Some(super::super::Panel::Search);
            e.query = "Alpine".into();
            add_stroke(e, cx);
            e.dispatch(Command::Undo, w, cx);
            assert!(e.searching);
        });
    });
    view.background_executor
        .advance_clock(Duration::from_millis(200));
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(!e.searching);
        assert_eq!(e.results[0].0, 0);
        assert_eq!(e.page(), 2);
        assert_eq!(e.results[e.result].0, e.page());
    });
}
