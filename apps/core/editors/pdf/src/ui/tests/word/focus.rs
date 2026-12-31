use super::*;

#[gpui::test]
fn word_focus_expands_canvas_and_restores_single_page_chrome(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id| {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(bounds.center(), Modifiers::default());
        draw(view);
    };
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            if e.view_continuous() {
                e.dispatch(Command::ToggleContinuous, w, cx);
            }
        });
    });
    draw(&mut view);
    for (toggle, panel) in [
        ("word-pages", "word-navigation-list"),
        ("word-inspector", "word-inspector-scroll"),
    ] {
        if view.debug_bounds(panel).is_none() {
            click(&mut view, toggle);
        }
    }
    if view.debug_bounds("word-ruler-horizontal").is_none() {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Word(Action::Rulers), w, cx));
        });
        draw(&mut view);
    }
    let canvas = view.debug_bounds("word-canvas").unwrap();
    let chrome = [
        "titlebar-focus",
        "word-insert-blank-page",
        "document-strip",
        "word-navigation-list",
        "word-inspector-scroll",
        "word-ruler-horizontal",
    ];
    for id in chrome {
        assert!(view.debug_bounds(id).is_some(), "missing {id}");
    }

    click(&mut view, "titlebar-focus");
    for id in chrome {
        assert!(view.debug_bounds(id).is_none(), "still showing {id}");
    }
    let full = view.update(|w, _| w.viewport_size());
    let focus_canvas = view.debug_bounds("word-canvas").unwrap();
    assert_eq!(focus_canvas.origin, Point::default());
    assert_eq!(focus_canvas.size, full);
    assert_eq!(
        view.debug_bounds("focus-fade-bottom").unwrap().size.height,
        px(16.)
    );
    assert!(view.debug_bounds("exit-focus").is_some());

    click(&mut view, "word-next");
    assert_eq!(
        view.debug_bounds("focus-fade-top").unwrap().size.height,
        px(16.)
    );
    view.simulate_mouse_move(focus_canvas.center(), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_secs(3));
    draw(&mut view);
    assert_eq!(view.debug_bounds("word-canvas"), Some(focus_canvas));
    assert!(view.debug_bounds("word-page-toolbar").is_none());
    view.simulate_mouse_move(
        point(full.width / 2., full.height - px(4.)),
        None,
        Modifiers::default(),
    );
    draw(&mut view);
    let floating = view.debug_bounds("word-page-toolbar").unwrap();
    assert!(floating.size.width < full.width);
    assert_eq!(floating.bottom(), focus_canvas.bottom() - px(40.));
    assert!(view.debug_bounds("page-toolbar-grip").is_some());
    assert!(view.debug_bounds("word-count").is_none());
    assert!(view.debug_bounds("word-proof-count").is_none());
    assert_eq!(view.debug_bounds("word-canvas"), Some(focus_canvas));
    assert!(view.debug_bounds("exit-focus").is_some());

    view.dispatch_action(crate::ToggleFullscreen);
    assert!(view.update(|w, _| w.is_fullscreen()));
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(view.debug_bounds("word-canvas"), Some(canvas));
    assert!(view.debug_bounds("exit-focus").is_none());
    for id in chrome {
        assert!(view.debug_bounds(id).is_some(), "did not restore {id}");
    }
    view.update(|w, cx| {
        let e = editor.read(cx);
        let tab = e.word().unwrap();
        assert!(!w.is_fullscreen());
        assert!(!e.view_continuous());
        assert_eq!(tab.viewport().view.page, 1);
        assert!(!tab.session().dirty);
    });
}

#[gpui::test]
fn word_focus_action_keeps_editing_available_and_ends_on_tab_switch(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    view.update(|w, _| w.activate_window());
    draw(&mut view);
    let original = view.update(|_, cx| editor.read(cx).active_word().unwrap());
    view.dispatch_action(crate::ToggleFocusMode);
    draw(&mut view);
    assert!(view.debug_bounds("exit-focus").is_some());
    view.simulate_input("In focus");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.word().unwrap().session().dirty);
            e.dispatch(Command::New(FileFormat::Docs), w, cx);
            e.dispatch(Command::Word(Action::Switch(original)), w, cx);
            assert!(e.word().unwrap().session().dirty);
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("titlebar-focus").is_some());
    assert!(view.debug_bounds("exit-focus").is_none());
}
