use super::{Command, Editor, GUIDE, Preferences, Root};
use gpui::{
    AppContext as _, Focusable as _, Modifiers, MouseButton, Point, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::time::Duration;

#[cfg(target_os = "macos")]
#[gpui::test]
fn fullscreen_titlebar_reclaims_the_window_controls_space(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let window = cx.open_window(size(px(1060.), px(760.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let positions = |view: &mut VisualTestContext| {
        view.update(|w, cx| w.draw(cx).clear(cx));
        ["home", "active-tab"].map(|id| view.debug_bounds(id).unwrap().left())
    };
    for (width, padding) in [(1060., 14.), (500., 8.)] {
        view.simulate_resize(size(px(width), px(760.)));
        let normal = positions(&mut view);
        assert_eq!(normal[0], px(84.));
        view.dispatch_action(crate::ToggleFullscreen);
        let [home, tab] = positions(&mut view);
        assert_eq!(home, px(padding));
        assert_eq!(tab - home, normal[1] - normal[0]);
        view.dispatch_action(crate::ToggleFullscreen);
        assert_eq!(positions(&mut view), normal);
    }
}

#[gpui::test]
fn add_image_is_the_only_image_button_in_the_toolbar_and_inspector(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1060.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id| {
        draw(view);
        let button = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(button.size, size(px(32.), px(32.)));
        view.simulate_click(button.center(), Modifiers::default());
    };
    for width in [412., 760., 890., 970., 1060.] {
        view.simulate_resize(size(px(width), px(760.)));
        draw(&mut view);
        let preceding = if width < 760. {
            "more-tools"
        } else {
            "Text · Add, edit or move  T"
        };
        assert!(view.debug_bounds("edit-images").is_none());
        let mut right = px(0.);
        for id in [preceding, "add-image", "search", "save"] {
            let button = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                button.left() >= right && button.right() <= px(width),
                "{id} at {width}px: {button:?}"
            );
            right = button.right();
        }
    }
    click(&mut view, "Text · Add, edit or move  T");
    for add in ["add-image", "add-content-image"] {
        draw(&mut view);
        assert!(view.debug_bounds("select-content-images").is_none());
        click(&mut view, add);
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            None
        });
        view.run_until_parked();
        view.update(|_, cx| assert_eq!(editor.read(cx).tool, crate::Tool::Text));
    }

    click(&mut view, "add-image");
    cx.simulate_path_prompt_response(|_| Some(vec!["document.pdf".into()]));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.tool, crate::Tool::Text);
        assert!(matches!(
            editor.dialog.as_ref().map(|dialog| &dialog.form),
            Some(crate::Form::Error(message)) if message.contains("unsupported file type")
        ));
    });
}

#[gpui::test]
fn compact_drawers_slide_in_and_out(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let width = px(320.);
    let window = cx.open_window(size(width, px(640.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_click(center, Modifiers::default());
        draw(view);
    };
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        draw(view);
    };
    draw(&mut view);

    click(&mut view, "left");
    assert!(view.debug_bounds("left-drawer").unwrap().right() <= px(0.));
    advance(&mut view, 45);
    let left = view.debug_bounds("left-drawer").unwrap();
    assert!(left.left() < px(0.) && left.right() > px(0.));
    advance(&mut view, 200);
    assert_eq!(view.debug_bounds("left-drawer").unwrap().left(), px(0.));
    assert!(view.debug_bounds("nav-page-0").is_some());
    click(&mut view, "Bookmarks");
    assert!(view.debug_bounds("add-bm").is_some());

    view.simulate_keystrokes("escape");
    draw(&mut view);
    advance(&mut view, 45);
    let left = view.debug_bounds("left-drawer").unwrap();
    assert!(left.left() < px(0.) && left.right() > px(0.));
    click(&mut view, "left");
    assert_eq!(view.debug_bounds("left-drawer").unwrap(), left);
    advance(&mut view, 200);
    assert!(view.debug_bounds("add-bm").is_some());

    click(&mut view, "tools");
    assert!(view.debug_bounds("right-drawer").unwrap().left() >= width);
    advance(&mut view, 45);
    let right = view.debug_bounds("right-drawer").unwrap();
    assert!(right.left() < width && right.right() > width);
    advance(&mut view, 200);
    assert!(view.debug_bounds("left-drawer").is_none());
    assert_eq!(view.debug_bounds("right-drawer").unwrap().right(), width);

    view.simulate_click(point(px(10.), px(200.)), Modifiers::default());
    draw(&mut view);
    advance(&mut view, 45);
    let right = view.debug_bounds("right-drawer").unwrap();
    assert!(right.left() < width && right.right() > width);
    advance(&mut view, 200);
    assert!(view.debug_bounds("right-drawer").is_none());
}

#[gpui::test]
fn reader_controls_fit_and_remain_usable_at_phone_widths(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(320.), px(640.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id: &'static str| {
        draw(view);
        let target = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(target.center(), Modifiers::default());
        draw(view);
    };

    for (width, height) in [
        (320., 640.),
        (360., 640.),
        (390., 740.),
        (400., 740.),
        (480., 320.),
        (499., 320.),
        (500., 320.),
        (504., 320.),
        (568., 320.),
        (720., 405.),
        (780., 530.),
    ] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let mut previous_right = px(0.);
        for id in ["left", "open", "more-tools", "search", "tools", "save"] {
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(bounds.left() >= previous_right, "{id} overlaps at {width}");
            assert!(bounds.right() <= px(width), "{id} clips at {width}");
            previous_right = bounds.right();
        }
        let canvas = view.update(|_, cx| editor.read(cx).canvas_scroll.bounds());
        assert!(canvas.left() >= px(0.) && canvas.right() <= px(width));
        if width < 760. {
            assert_eq!(canvas.size.width, px(width));
        }
        let toolbar = view.debug_bounds("page-toolbar").unwrap();
        assert!(
            toolbar.left() >= canvas.left() && toolbar.right() <= canvas.right(),
            "page toolbar {toolbar:?} clips against canvas {canvas:?} at {width}px"
        );
        assert!(toolbar.bottom() <= px(height));
        if let Some(fit) = view.debug_bounds("fit") {
            let snap = view.debug_bounds("canvas-alignment").unwrap();
            assert_eq!(snap.size, fit.size, "Snap and Fit differ at {width}px");
        }
        for id in ["prev", "jump", "next", "zoom", "canvas-alignment"] {
            let control = view.debug_bounds(id).unwrap();
            assert!(
                control.left() >= toolbar.left() && control.right() <= toolbar.right(),
                "{id} clips against the page toolbar at {width}px"
            );
        }
    }

    view.simulate_resize(size(px(320.), px(640.)));
    click(&mut view, "left");
    click(&mut view, "nav-page-1");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.page(), 1);
        assert!(!editor.compact_navigation_open);
    });
    click(&mut view, "next");
    click(&mut view, "more-tools");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.page(), 2);
        assert_eq!(editor.tool, crate::Tool::Pan);
        assert!(!editor.compact_inspector_open);
        assert!(editor.dialog.is_none());
    });
    click(&mut view, "zoom");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(
            editor.tabs[&editor.active.unwrap()].zoom,
            crate::Zoom::Width
        );
        assert_eq!(editor.canvas_scroll.max_offset().x, px(0.));
    });
    click(&mut view, "search");
    view.update(|w, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.panel, Some(crate::Panel::Search));
        assert!(editor.compact_inspector_open);
        assert!(editor.search.focus_handle(cx).is_focused(w));
    });
    click(&mut view, "tools");
    view.update(|_, cx| assert!(!editor.read(cx).compact_inspector_open));
    view.dispatch_action(crate::Organize);
    draw(&mut view);
    assert!(view.debug_bounds("grid-page-0").is_some());
    click(&mut view, "left");
    assert!(view.debug_bounds("g-close").unwrap().right() <= px(320.));
    click(&mut view, "g-close");
    assert!(view.debug_bounds("page-toolbar").is_some());

    view.dispatch_action(crate::NewFile);
    draw(&mut view);
    let dialog = view.debug_bounds("dialog-card").unwrap();
    assert!(dialog.left() >= px(12.) && dialog.right() <= px(308.));
    assert!(view.debug_bounds("accept").unwrap().right() <= dialog.right());
    view.simulate_keystrokes("escape");
    click(&mut view, "home");
    for id in ["open-file", "new", "merge", "example"] {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(bounds.right() <= px(320.), "{id} clips");
    }
    click(&mut view, "merge");
    let combine = view.debug_bounds("combine-submit").unwrap();
    assert!(combine.left() >= px(0.) && combine.right() <= px(320.));
}

#[gpui::test]
fn phone_page_toolbar_fits_a_four_digit_page_number(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(320.), px(640.)), |w, cx| {
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let pdf = editor.session.create_blank(300., 400., 1000).unwrap();
            let id = editor.session.open_new("Long document.pdf", pdf).unwrap();
            editor.switch(Some(id), cx);
            editor.goto(999, cx);
            editor
        });
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let toolbar = view.debug_bounds("page-toolbar").unwrap();
    assert!(toolbar.left() >= px(0.) && toolbar.right() <= px(320.));
    let alignment = view.debug_bounds("canvas-alignment").unwrap();
    assert!(alignment.right() <= toolbar.right());
}

#[gpui::test]
fn page_number_edits_in_place_and_tracks_navigation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let click = |view: &mut VisualTestContext, id: &'static str| {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_click(center, Modifiers::default());
    };
    let check = |view: &mut VisualTestContext, page: usize, text: &str, focused: bool| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let editor = editor.read(cx);
            let input = editor.page_input.read(cx);
            assert!(editor.dialog.is_none());
            assert_eq!(editor.page() + 1, page);
            assert_eq!(input.value().as_str(), text);
            assert_eq!(input.has_selection_focus(w, cx), focused);
            assert_eq!(editor.tool, crate::Tool::Select);
        });
    };

    click(&mut view, "jump");
    view.simulate_keystrokes("3 h");
    check(&mut view, 1, "3", true);
    view.simulate_keystrokes("enter");
    check(&mut view, 3, "3", false);
    view.simulate_keystrokes("left");
    check(&mut view, 2, "2", false);
    click(&mut view, "jump");
    view.simulate_keystrokes("backspace enter");
    check(&mut view, 2, "", true);
    view.simulate_keystrokes("9 9 enter");
    check(&mut view, 2, "99", true);
    view.simulate_keystrokes("1 escape");
    check(&mut view, 2, "2", false);
    click(&mut view, "jump");
    view.simulate_keystrokes("1");
    click(&mut view, "next");
    check(&mut view, 3, "3", false);

    view.dispatch_action(crate::NewFile);
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_keystrokes("1 2 enter");
    check(&mut view, 1, "1", false);
    click(&mut view, "jump");
    view.simulate_keystrokes("1 2 enter");
    check(&mut view, 12, "12", false);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Example, w, cx)));
    check(&mut view, 3, "3", false);
}

#[gpui::test]
fn page_scrollbars_and_floating_toolbar_share_the_canvas(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let scroll = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        editor.read(cx).canvas_scroll.clone()
    });
    let toolbar = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(scroll.max_offset(), Point::default());
    assert!(toolbar.top() > scroll.bounds().top());
    assert!(toolbar.bottom() < scroll.bounds().bottom());

    let command = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(command, w, cx));
            w.draw(cx).clear(cx);
        });
    };
    command(&mut view, Command::Width);
    let viewport = scroll.bounds();
    assert_eq!(scroll.max_offset().x, px(0.));
    assert!(scroll.max_offset().y > px(0.));
    let modifiers = Modifiers::default();
    view.simulate_click(
        point(viewport.right() - px(6.), viewport.bottom() - px(4.)),
        modifiers,
    );
    assert!(scroll.offset().y < px(0.));
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), toolbar);

    command(&mut view, Command::Zoom(2.));
    assert!(scroll.max_offset().x > px(0.));
    assert!(scroll.max_offset().y > px(0.));
    view.simulate_click(
        point(viewport.right() - px(28.), viewport.bottom() - px(6.)),
        modifiers,
    );
    assert!(scroll.offset().x < px(0.));
    assert_eq!(scroll.offset().y, px(0.));

    let grip = view.debug_bounds("page-toolbar-grip").unwrap().center();
    let target = point(viewport.right() + px(20.), viewport.top() - px(20.));
    view.simulate_mouse_down(grip, MouseButton::Left, modifiers);
    view.simulate_mouse_move(grip - point(px(0.), px(20.)), MouseButton::Left, modifiers);
    view.simulate_mouse_move(target, MouseButton::Left, modifiers);
    view.simulate_mouse_up(target, MouseButton::Left, modifiers);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let moved = view.debug_bounds("page-toolbar").unwrap();
    assert!(moved.top() < toolbar.top());
    assert!(moved.top() >= viewport.top());
    assert!(moved.right() <= viewport.right());
    let next = view.debug_bounds("next").unwrap().center();
    view.simulate_click(next, modifiers);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).page(), 1);
        assert!(editor.read(cx).gesture.is_none());
    });
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), moved);
}

#[gpui::test]
fn continuous_sidebar_scroll_keeps_the_selected_page(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id| {
        let target = view.debug_bounds(id).unwrap().center();
        view.simulate_click(target, Modifiers::default());
        draw(view);
    };
    let advance = |view: &mut VisualTestContext, ms| {
        view.background_executor
            .advance_clock(Duration::from_millis(ms));
        draw(view);
    };
    let scroll = view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::ToggleContinuous, w, cx));
        w.draw(cx).clear(cx);
        editor.read(cx).canvas_scroll.clone()
    });
    // Reduced motion lands on the destination in one frame.
    click(&mut view, "nav-page-2");
    let destination = scroll.offset().y;
    assert!(destination < -scroll.bounds().size.height);
    click(&mut view, "nav-page-0");
    assert_eq!(scroll.offset().y, px(0.));

    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "nav-page-2");
    advance(&mut view, 50);
    let midway = scroll.offset().y;
    assert!(destination < midway && midway < px(0.));
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.page(), 2);
        assert_eq!(editor.selection, [2].into());
    });

    // A new click reverses direction from the current position.
    click(&mut view, "nav-page-0");
    assert_eq!(scroll.offset().y, midway);
    advance(&mut view, 50);
    assert!(midway < scroll.offset().y && scroll.offset().y < px(0.));
    advance(&mut view, 300);
    assert_eq!(scroll.offset().y, px(0.));
    click(&mut view, "nav-page-2");
    advance(&mut view, 300);
    assert_eq!(scroll.offset().y, destination);

    // Manual scrolling takes over immediately and restores page tracking.
    click(&mut view, "nav-page-0");
    advance(&mut view, 50);
    scroll.set_offset(point(px(0.), destination));
    draw(&mut view);
    advance(&mut view, 300);
    assert_eq!(scroll.offset().y, destination);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 2);
}

#[gpui::test]
fn continuous_page_buttons_scroll_the_document_and_sidebar(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(560.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id, page| {
        let button = view.debug_bounds(id).unwrap().center();
        view.simulate_click(button, Modifiers::default());
        draw(view);
        assert_eq!(view.update(|_, cx| editor.read(cx).page()), page);
    };
    let advance = |view: &mut VisualTestContext, ms| {
        view.background_executor
            .advance_clock(Duration::from_millis(ms));
        draw(view);
    };
    let (canvas, sidebar) = view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::ToggleContinuous, w, cx));
        w.draw(cx).clear(cx);
        let editor = editor.read(cx);
        (editor.canvas_scroll.clone(), editor.nav_scroll.clone())
    });
    let offsets = || (canvas.offset().y, sidebar.offset().y);
    let start = offsets();
    click(&mut view, "next", 1);
    let second = offsets();
    click(&mut view, "next", 2);
    let third = offsets();
    assert!(third.0 < second.0 && third.1 < second.1);
    click(&mut view, "prev", 1);
    click(&mut view, "prev", 0);
    assert_eq!(offsets(), start);

    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "next", 1);
    advance(&mut view, 70);
    let midway = offsets();
    assert!(second.0 < midway.0 && midway.0 < start.0);
    click(&mut view, "next", 2);
    assert_eq!(offsets().0, midway.0);
    advance(&mut view, 70);
    let forward = offsets();
    assert!(third.0 < forward.0 && forward.0 < midway.0);
    assert!(third.1 < forward.1 && forward.1 < start.1);
    advance(&mut view, 400);
    assert_eq!(offsets(), third);

    click(&mut view, "prev", 1);
    advance(&mut view, 70);
    assert!(third.0 < offsets().0 && offsets().0 < second.0);
    advance(&mut view, 400);
    assert_eq!(offsets().0, second.0);
}

#[gpui::test]
fn sidebar_follows_document_scrolling_until_scrolled_manually(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(640.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let pdf = editor.session.create_blank(300., 400., 12).unwrap();
            let id = editor.session.open_new("Scrolling.pdf", pdf).unwrap();
            editor.switch(Some(id), cx);
            editor.dispatch(Command::ToggleContinuous, w, cx);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let advance = |view: &mut VisualTestContext, ms| {
        view.background_executor
            .advance_clock(Duration::from_millis(ms));
        draw(view);
    };
    let wheel = |view: &mut VisualTestContext, position, delta| {
        view.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), delta)),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        draw(view);
    };
    draw(&mut view);
    let (canvas, sidebar) = view.update(|_, cx| {
        cx.set_reduce_motion(false);
        let editor = editor.read(cx);
        (editor.canvas_scroll.clone(), editor.nav_scroll.clone())
    });
    let center = canvas.bounds().center();
    wheel(&mut view, center, -canvas.max_offset().y / 2.);
    let page = view.update(|_, cx| editor.read(cx).page());
    assert!(page > 2);
    assert_eq!(sidebar.offset().y, px(0.));
    advance(&mut view, 45);
    let midway = sidebar.offset().y;
    let target = sidebar.bounds().size.height - px((page + 1) as f32 * crate::canvas::THUMB);
    assert!(target < midway && midway < px(0.));

    // A second scroll continues from the current position and reveals the final row.
    wheel(&mut view, center, -canvas.max_offset().y);
    assert!((sidebar.offset().y - midway).abs() < px(0.01));
    advance(&mut view, 45);
    assert!(sidebar.offset().y < midway);
    advance(&mut view, 450);
    assert_eq!(sidebar.offset().y, -sidebar.max_offset().y);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 11);

    wheel(&mut view, center, canvas.max_offset().y);
    advance(&mut view, 45);
    let before = sidebar.offset().y;
    wheel(&mut view, sidebar.bounds().center(), px(35.));
    let manual = sidebar.offset().y;
    assert_eq!(manual, before + px(35.));
    advance(&mut view, 450);
    assert_eq!(sidebar.offset().y, manual);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 0);
    assert_eq!(canvas.offset().y, px(0.));

    view.update(|_, cx| cx.set_reduce_motion(true));
    wheel(&mut view, center, -canvas.max_offset().y);
    assert_eq!(sidebar.offset().y, -sidebar.max_offset().y);
}

#[gpui::test]
fn sidebar_and_organizer_wheels_ease_independently_and_yield_to_direct_input(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(560.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let pdf = editor.session.create_blank(300., 400., 30).unwrap();
            let id = editor.session.open_new("Page lists.pdf", pdf).unwrap();
            editor.switch(Some(id), cx);
            for index in 0..20 {
                editor
                    .edit(
                        crate::Edit::AddBookmark {
                            parent: vec![],
                            index,
                            title: format!("Bookmark {index}"),
                            page: 0,
                            left: None,
                            top: None,
                        },
                        cx,
                    )
                    .unwrap();
            }
            editor
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let (pages, bookmarks, grid, canvas, line) = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        (
            e.nav_scroll.clone(),
            e.bookmark_scroll.clone(),
            e.grid_scroll.clone(),
            e.canvas_scroll.clone(),
            w.line_height(),
        )
    });
    let advance = |view: &mut VisualTestContext, ms| {
        view.background_executor
            .advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    for (id, scroll) in [
        ("Pages", &pages),
        ("Bookmarks", &bookmarks),
        ("Grid", &grid),
    ] {
        if id == "Bookmarks" {
            view.update(|w, cx| {
                editor.update(cx, |e, cx| e.dispatch(Command::ToggleContinuous, w, cx))
            });
            advance(&mut view, 0);
            let position = view.debug_bounds(id).unwrap().center();
            view.simulate_click(position, Modifiers::default());
            advance(&mut view, 0);
        } else if id == "Grid" {
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    e.dispatch(Command::Grid, w, cx);
                    e.selection = [0, 2].into();
                });
            });
            advance(&mut view, 0);
        }
        let wheel = |view: &mut VisualTestContext, delta| {
            view.simulate_event(gpui::ScrollEvent {
                position: scroll.bounds().center(),
                delta,
                modifiers: Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            advance(view, 0);
            scroll.offset().y
        };
        let start = canvas.offset();
        view.update(|_, cx| cx.set_reduce_motion(false));
        let step = gpui::ScrollDelta::Lines(point(0., -3.));
        assert_eq!(wheel(&mut view, step), px(0.), "{id}");
        advance(&mut view, 35);
        let midway = scroll.offset().y;
        assert!(line * -3. < midway && midway < px(0.), "{id} {midway:?}");
        wheel(&mut view, step);
        advance(&mut view, 400);
        assert_eq!(scroll.offset().y, line * -6., "{id}");

        wheel(&mut view, step);
        advance(&mut view, 35);
        let manual = scroll.offset().y + px(15.);
        let direct = gpui::ScrollDelta::Pixels(point(px(0.), px(15.)));
        assert_eq!(wheel(&mut view, direct), manual);
        advance(&mut view, 400);
        assert_eq!(scroll.offset().y, manual);
        view.update(|_, cx| cx.set_reduce_motion(true));
        // Reduced motion uses the native list's line height and settles immediately.
        let immediate = wheel(&mut view, step);
        assert!(immediate < manual, "{id}");
        advance(&mut view, 400);
        assert_eq!(scroll.offset().y, immediate, "{id}");
        assert_eq!(canvas.offset(), start);
        assert_eq!(view.update(|_, cx| editor.read(cx).page()), 0);
        if id == "Grid" {
            assert_eq!(
                view.update(|_, cx| editor.read(cx).selection.clone()),
                [0, 2].into()
            );
            view.update(|_, cx| cx.set_reduce_motion(false));
            wheel(&mut view, step);
            advance(&mut view, 35);
            let before_drag = grid.offset();
            let tile = view.debug_bounds("grid-page-5").unwrap().center();
            view.simulate_mouse_down(tile, MouseButton::Left, Modifiers::default());
            let moving = tile + point(px(12.), px(0.));
            view.simulate_mouse_move(moving, MouseButton::Left, Modifiers::default());
            assert!(view.update(|_, cx| cx.has_active_drag()));
            advance(&mut view, 400);
            assert_eq!(grid.offset(), before_drag);
            view.simulate_mouse_up(moving, MouseButton::Left, Modifiers::default());
        }
    }
}

#[gpui::test]
fn continuous_wheel_and_bookmarks_animate_and_yield_to_direct_scrolling(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            editor
                .edit(
                    crate::Edit::AddBookmark {
                        parent: vec![],
                        index: 0,
                        title: "Destination".into(),
                        page: 3,
                        left: None,
                        top: None,
                    },
                    cx,
                )
                .unwrap();
            editor.dispatch(Command::ToggleContinuous, w, cx);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let (scroll, line) = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        (editor.read(cx).canvas_scroll.clone(), w.line_height())
    });
    let advance = |view: &mut VisualTestContext, ms| {
        view.background_executor
            .advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
        scroll.offset().y
    };
    let click = |view: &mut VisualTestContext, id| {
        let position = view.debug_bounds(id).unwrap().center();
        view.simulate_click(position, Modifiers::default());
        advance(view, 0)
    };
    let wheel = |view: &mut VisualTestContext, delta| {
        view.simulate_event(gpui::ScrollEvent {
            position: scroll.bounds().center(),
            delta,
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        advance(view, 0)
    };
    click(&mut view, "Bookmarks");
    let destination = click(&mut view, "outline-0");
    assert!(destination < -scroll.bounds().size.height);
    view.simulate_keystrokes("home");
    assert_eq!(advance(&mut view, 0), px(0.));
    view.update(|_, cx| cx.set_reduce_motion(false));

    let step = gpui::ScrollDelta::Lines(point(0., -3.));
    assert_eq!(wheel(&mut view, step), px(0.));
    let midway = advance(&mut view, 35);
    assert!(midway < px(0.) && midway > line * -3.);
    wheel(&mut view, step);
    let start = advance(&mut view, 400);
    assert_eq!(start, line * -6.);

    assert_eq!(click(&mut view, "outline-0"), start);
    let midway = advance(&mut view, 80);
    assert!(destination < midway && midway < start);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 3);
    assert_eq!(advance(&mut view, 300), destination);

    wheel(&mut view, step);
    let midway = advance(&mut view, 35);
    let direct = gpui::ScrollDelta::Pixels(point(px(0.), px(15.)));
    assert_eq!(wheel(&mut view, direct), midway + px(15.));
    assert_eq!(advance(&mut view, 400), midway + px(15.));
}

#[gpui::test]
fn continuous_keyboard_navigation_eases_turns_and_accumulates_steps(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let scroll = view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::ToggleContinuous, w, cx));
        w.draw(cx).clear(cx);
        editor.read(cx).canvas_scroll.clone()
    });
    let advance = |view: &mut VisualTestContext, ms| {
        view.background_executor
            .advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
        scroll.offset().y
    };
    let press = |view: &mut VisualTestContext, keys| {
        view.simulate_keystrokes(keys);
        advance(view, 0)
    };
    // Compare animated destinations against the reduced-motion shortcuts.
    let step = press(&mut view, "pagedown");
    assert_eq!(press(&mut view, "pageup"), px(0.));
    let second = press(&mut view, "right");
    let last = press(&mut view, "end");
    assert!(last < second && second < px(0.));
    assert_eq!(press(&mut view, "home"), px(0.));
    view.update(|_, cx| cx.set_reduce_motion(false));

    for (keys, end) in [
        ("right", second),
        ("left", px(0.)),
        ("end", last),
        ("home", px(0.)),
        ("pagedown", step),
        ("pageup", px(0.)),
        ("down down", px(-80.)),
        ("up", px(-40.)),
    ] {
        let start = scroll.offset().y;
        assert_eq!(press(&mut view, keys), start, "{keys}");
        let midway = advance(&mut view, 50);
        assert!(start.min(end) < midway && midway < start.max(end), "{keys}");
        assert_eq!(advance(&mut view, 400), end, "{keys}");
    }

    press(&mut view, "end");
    let midway = advance(&mut view, 100);
    assert_eq!(press(&mut view, "right"), midway);
    assert_eq!(advance(&mut view, 150), last);
    press(&mut view, "pageup");
    advance(&mut view, 40);
    scroll.set_offset(point(px(0.), px(-20.)));
    assert_eq!(advance(&mut view, 400), px(-20.));
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 0);
}

#[gpui::test]
fn continuous_reading_and_focus_share_page_navigation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let target = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(target.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    let scroll = view.update(|_, cx| editor.read(cx).canvas_scroll.clone());
    let original = scroll.bounds();

    click(&mut view, "page-view");
    view.simulate_keystrokes("down down down down down down enter");
    draw(&mut view);
    assert!(view.update(|_, cx| editor.read(cx).continuous()));
    assert!(scroll.max_offset().y > original.size.height);

    view.simulate_event(gpui::ScrollEvent {
        position: scroll.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-40.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    draw(&mut view);
    assert_eq!(scroll.offset().y, px(-40.));
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 0);
    view.simulate_keystrokes("pagedown");
    draw(&mut view);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 1);
    let reading_point = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let editor = editor.read(cx);
            f32::from(scroll.bounds().top() - editor.page_bounds.get().top()) / editor.scale
        })
    };
    let before_focus = reading_point(&mut view);

    click(&mut view, "titlebar-focus");
    assert!(view.debug_bounds("titlebar-focus").is_none());
    assert!(view.debug_bounds("exit-focus").is_some());
    assert!(view.debug_bounds("focus-fade-top").is_some());
    assert!(view.debug_bounds("focus-fade-bottom").is_some());
    assert!(view.debug_bounds("tools").is_none());
    assert!(view.debug_bounds("nav-page-0").is_none());
    assert!(scroll.bounds().size.width > original.size.width);
    assert!(scroll.bounds().size.height > original.size.height);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 1);
    assert!((reading_point(&mut view) - before_focus).abs() < 1.);

    view.dispatch_action(crate::LastPage);
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.page() + 1, editor.count());
    });
    assert!(scroll.offset().y < -original.size.height);
    assert!(view.debug_bounds("focus-fade-top").is_some());
    assert!(view.debug_bounds("focus-fade-bottom").is_none());
    view.dispatch_action(crate::FirstPage);
    draw(&mut view);
    assert!(view.debug_bounds("focus-fade-top").is_none());
    assert!(view.debug_bounds("focus-fade-bottom").is_some());
    view.dispatch_action(crate::LastPage);
    draw(&mut view);

    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(!view.update(|w, _| w.is_fullscreen()));
    assert_eq!(scroll.bounds(), original);
    assert!(view.debug_bounds("titlebar-focus").is_some());
    assert!(view.debug_bounds("tools").is_some());
    assert!(view.debug_bounds("exit-focus").is_none());
    assert!(view.debug_bounds("focus-fade-top").is_none());

    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(!editor.continuous());
        assert_eq!(editor.page() + 1, editor.count());
    });
    assert_eq!(scroll.offset(), Point::default());
}

fn focus_motion_view(cx: &mut TestAppContext) -> (VisualTestContext, gpui::Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.dispatch_action(crate::ToggleFocusMode);
    view.update(|w, cx| w.draw(cx).clear(cx));
    (view, editor.unwrap())
}

#[gpui::test]
fn escape_from_focus_mode_returns_to_a_normal_window(cx: &mut TestAppContext) {
    let (mut view, editor) = focus_motion_view(cx);
    view.dispatch_action(crate::ToggleFullscreen);
    assert!(view.update(|w, _| w.is_fullscreen()));

    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        assert!(editor.read(cx).focus_mode.is_none());
        assert!(!w.is_fullscreen());
    });
}

#[gpui::test]
fn focus_mode_follows_theme_changes_while_reading(cx: &mut TestAppContext) {
    use gpui_component::ActiveTheme as _;

    let (mut view, _) = focus_motion_view(cx);
    view.update(|_, cx| cx.set_reduce_motion(true));
    let check_theme = |view: &mut VisualTestContext, dark| {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let toolbar = view.debug_bounds("page-toolbar").unwrap();
        let field = view.debug_bounds("jump").unwrap();
        assert!(view.debug_bounds("exit-focus").is_some());
        view.update(|w, cx| {
            let colors = super::Colors::new(dark);
            let scale = w.scale_factor();
            assert!(
                w.rendered_scene().quads.iter().any(|q| {
                    q.bounds.size == w.viewport_size().scale(scale)
                        && q.background.as_solid() == Some(colors.canvas.into())
                }),
                "canvas did not follow theme (dark={dark})"
            );
            for (bounds, fill) in [
                (toolbar, colors.bg.into()),
                (field, cx.theme().input_background()),
            ] {
                assert!(
                    super::surface::painted(w).any(|(paint, _)| {
                        paint.bounds.contains(&bounds.center().scale(scale))
                            && paint.bounds.size.width <= bounds.size.width.scale(scale)
                            && paint.color.as_solid() == Some(fill)
                    }),
                    "missing themed surface at {bounds:?} (dark={dark})"
                );
            }
        });
    };
    check_theme(&mut view, false);
    view.dispatch_action(crate::ToggleTheme);
    check_theme(&mut view, true);
    view.dispatch_action(crate::ToggleContinuous);
    check_theme(&mut view, true);
    view.dispatch_action(crate::ToggleTheme);
    check_theme(&mut view, false);
}

#[gpui::test]
fn focus_previous_leaves_the_last_page_at_fractional_zoom(cx: &mut TestAppContext) {
    let (mut view, editor) = focus_motion_view(cx);
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let scroll = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Zoom(0.6 / e.scale), w, cx);
            e.canvas_scroll.clone()
        })
    });
    advance(&mut view, 350);
    // The final pages can all fit together without extending the scroll range.
    for height in [700., 1080., 1600.] {
        view.simulate_resize(size(px(1050.), px(height)));
        advance(&mut view, 0);
        view.simulate_mouse_move(point(px(525.), px(height - 5.)), None, Modifiers::default());
        view.dispatch_action(crate::LastPage);
        advance(&mut view, 350);
        advance(&mut view, 16);
        let bottom = scroll.offset().y;
        assert_eq!(view.update(|_, cx| editor.read(cx).page()), 5);
        let paper = view.update(|_, cx| editor.read(cx).page_bounds.get());
        let margin = scroll.bounds().bottom() - paper.bottom();
        assert!(
            (margin - px(15.)).abs() < px(1.),
            "bottom margin: {margin:?}"
        );
        assert!((bottom + scroll.max_offset().y).abs() < px(1.));
        for (button, page) in [("prev", 4), ("prev", 3), ("next", 4), ("next", 5)] {
            let before = scroll.offset().y;
            let center = view.debug_bounds(button).unwrap().center();
            view.simulate_click(center, Modifiers::default());
            for ms in [0, 1, 16, 80, 250, 16] {
                advance(&mut view, ms);
            }
            assert_eq!(
                view.update(|_, cx| editor.read(cx).page()),
                page,
                "{button} at {height}"
            );
            if button == "prev" {
                assert!(
                    scroll.offset().y > before,
                    "Previous did not scroll at {height}"
                );
            } else {
                assert!(
                    scroll.offset().y < before,
                    "Next did not scroll at {height}"
                );
            }
        }
        assert_eq!(scroll.offset().y, bottom);
    }
}

#[gpui::test]
fn focus_scroll_eases_steps_and_yields_to_direct_input(cx: &mut TestAppContext) {
    let (mut view, editor) = focus_motion_view(cx);
    let scroll = view.update(|_, cx| editor.read(cx).canvas_scroll.clone());
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        draw(view);
    };
    let wheel = |view: &mut VisualTestContext, position, delta| {
        view.simulate_event(gpui::ScrollEvent {
            position,
            delta,
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        draw(view);
    };
    advance(&mut view, 350);
    let position = view.debug_bounds("page-toolbar").unwrap().center();
    let sheet = || scroll.offset().y;
    let start = sheet();
    let step = gpui::ScrollDelta::Lines(point(0., -3.));
    wheel(&mut view, position, step);
    assert_eq!(sheet(), start);
    advance(&mut view, 35);
    let halfway = sheet();
    assert!(halfway < start);
    wheel(&mut view, position, step);
    assert_eq!(sheet(), halfway);
    advance(&mut view, 450);
    let end = sheet();
    assert!(end < halfway && start - end > (start - halfway) * 2.);
    view.simulate_keystrokes("down");
    draw(&mut view);
    assert_eq!(sheet(), end);
    advance(&mut view, 40);
    assert!(sheet() < end && sheet() > end - px(40.));
    let manual = sheet() + px(10.);
    wheel(
        &mut view,
        point(px(525.), px(350.)),
        gpui::ScrollDelta::Pixels(point(px(0.), px(10.))),
    );
    assert_eq!(sheet(), manual);
    advance(&mut view, 400);
    assert_eq!(sheet(), manual);
    assert!(view.debug_bounds("focus-fade-top").is_some());
    wheel(
        &mut view,
        position,
        gpui::ScrollDelta::Pixels(point(px(0.), px(500.))),
    );
    assert_eq!(sheet(), start);
    advance(&mut view, 40);
    assert!(view.debug_bounds("focus-fade-top").is_some());
    advance(&mut view, 350);
    assert!(view.debug_bounds("focus-fade-top").is_none());
    view.dispatch_action(crate::NextPage);
    draw(&mut view);
    assert_eq!(sheet(), start);
    advance(&mut view, 80);
    let midway = sheet();
    assert!(midway < start);
    advance(&mut view, 350);
    assert!(sheet() < midway);
    let bottom = -scroll.max_offset().y;
    wheel(
        &mut view,
        position,
        gpui::ScrollDelta::Pixels(point(px(0.), bottom)),
    );
    assert!((sheet() - bottom).abs() < px(1.));
    advance(&mut view, 40);
    assert!(view.debug_bounds("focus-fade-bottom").is_some());
    advance(&mut view, 350);
    assert!(view.debug_bounds("focus-fade-bottom").is_none());
    assert!(view.debug_bounds("focus-fade-top").is_some());
}

#[gpui::test]
fn focus_toolbar_eases_in_and_reverses_while_hiding(cx: &mut TestAppContext) {
    let (mut view, _) = focus_motion_view(cx);
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    #[track_caller]
    fn y(view: &mut VisualTestContext) -> gpui::Pixels {
        view.debug_bounds("page-toolbar")
            .expect("visible toolbar")
            .top()
    }
    advance(&mut view, 16);
    let entering = y(&mut view);
    advance(&mut view, 44);
    let midway = y(&mut view);
    advance(&mut view, 300);
    let shown = y(&mut view);
    assert!(entering > midway && midway > shown);
    // Advance to the idle deadline, then sample partway through the exit.
    advance(&mut view, 2200 - 360);
    advance(&mut view, 75);
    let hiding = y(&mut view);
    assert!(hiding > shown && hiding < entering);
    view.simulate_mouse_move(point(px(520.), px(695.)), None, Modifiers::default());
    advance(&mut view, 0);
    assert!((y(&mut view) - hiding).abs() < px(1.));
    advance(&mut view, 300);
    assert_eq!(y(&mut view), shown);
    advance(&mut view, 2400);
    advance(&mut view, 300);
    assert!(view.debug_bounds("page-toolbar").is_none());
}

#[gpui::test]
fn focus_fades_pass_scroll_through_and_leave_with_the_reader(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    view.dispatch_action(crate::ToggleFocusMode);
    draw(&mut view);
    let scroll = view.update(|_, cx| editor.read(cx).canvas_scroll.clone());
    for (id, delta) in [("focus-fade-bottom", -120.), ("focus-fade-top", 120.)] {
        let bounds = view.debug_bounds(id).unwrap();
        let before = scroll.offset().y;
        view.simulate_event(gpui::ScrollEvent {
            position: bounds.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        draw(&mut view);
        assert_eq!(scroll.offset().y, before + px(delta));
    }
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    assert!(view.debug_bounds("exit-focus").is_some());
    assert!(!view.update(|_, cx| editor.read(cx).continuous()));
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Extract, w, cx)));
    draw(&mut view);
    assert!(view.debug_bounds("exit-focus").is_none());
    assert!(view.debug_bounds("focus-fade-bottom").is_none());
    assert!(view.debug_bounds("tools").is_some());
}

#[gpui::test]
fn focus_toolbar_floats_over_continuous_pages_and_restores_single_page(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1720.), px(1080.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let normal_toolbar = view.debug_bounds("page-toolbar").unwrap();
    view.dispatch_action(crate::NextPage);
    draw(&mut view);
    view.dispatch_action(crate::ToggleFocusMode);
    for (width, height) in [(1720., 1080.), (500., 640.), (320., 640.), (1050., 700.)] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        view.update(|_, cx| {
            let editor = editor.read(cx);
            let canvas = editor.canvas_scroll.bounds();
            assert!(editor.continuous());
            assert_eq!(editor.page(), 1);
            assert_eq!(canvas.origin, Point::default());
            assert_eq!(canvas.size, size(px(width), px(height)));
            assert!(editor.canvas_scroll.max_offset().y > px(height));
            assert!((editor.page_bounds.get().center().x - px(width / 2.)).abs() < px(1.));
        });
        let bar = view.debug_bounds("page-toolbar").unwrap();
        assert!(bar.left() >= px(0.) && bar.right() <= px(width));
        assert!((bar.center().x - px(width / 2.)).abs() < px(1.));
        assert!(bar.bottom() < px(height) && bar.bottom() > px(height - 70.));
        let mut right = bar.left();
        for id in [
            "page-toolbar-grip",
            "prev",
            "jump",
            "next",
            "zoom",
            "exit-focus",
        ] {
            let control = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                control.left() >= right && control.right() <= bar.right(),
                "{id} at {width}: {bar:?} {control:?}"
            );
            right = control.right();
        }
        assert!(view.debug_bounds("canvas-alignment").is_none());
        if width >= 500. {
            for id in ["in", "out", "fit"] {
                assert!(view.debug_bounds(id).is_some());
            }
        }
    }
    let modifiers = Modifiers::default();
    let grip = view.debug_bounds("page-toolbar-grip").unwrap().center();
    let target = point(px(110.), px(130.));
    view.simulate_mouse_down(grip, MouseButton::Left, modifiers);
    view.simulate_mouse_move(grip - point(px(0.), px(20.)), MouseButton::Left, modifiers);
    view.simulate_mouse_move(target, MouseButton::Left, modifiers);
    view.simulate_mouse_up(target, MouseButton::Left, modifiers);
    draw(&mut view);
    let moved = view.debug_bounds("page-toolbar").unwrap();
    assert!(moved.center().y < px(180.) && moved.left() >= px(0.));
    let target = view.debug_bounds("next").unwrap().center();
    view.simulate_click(target, modifiers);
    draw(&mut view);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 2);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), moved);

    view.simulate_mouse_move(point(px(500.), px(400.)), None, modifiers);
    view.executor().advance_clock(Duration::from_secs(4));
    draw(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_none());
    view.dispatch_action(crate::GoToPage);
    draw(&mut view);
    view.executor().advance_clock(Duration::from_secs(4));
    draw(&mut view);
    assert!(view.debug_bounds("jump").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    view.executor().advance_clock(Duration::from_secs(4));
    draw(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_none());
    view.simulate_mouse_move(point(px(520.), px(695.)), None, modifiers);
    draw(&mut view);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), moved);
    view.simulate_mouse_move(moved.center(), None, modifiers);
    view.executor().advance_clock(Duration::from_secs(4));
    draw(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_some());
    let target = view.debug_bounds("exit-focus").unwrap().center();
    view.simulate_click(target, modifiers);
    view.simulate_resize(size(px(1720.), px(1080.)));
    draw(&mut view);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), normal_toolbar);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(!editor.continuous());
        assert_eq!(editor.page(), 2);
        assert_eq!(editor.canvas_scroll.offset(), Point::default());
    });
}

#[gpui::test]
fn thumbnail_hover_and_keyboard_focus_follow_the_paper(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(640.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let surface = |view: &mut VisualTestContext, page: &'static str, color: gpui::Rgba| {
        draw(view);
        let center = view.debug_bounds(page).unwrap().center();
        view.update(|w, _| {
            let mut paths = super::surface::painted(w).map(|(p, _)| p).filter(|p| {
                p.bounds.contains(&center.scale(w.scale_factor()))
                    && p.color
                        .as_solid()
                        .is_some_and(|c| c.alpha(1.) == color.into())
            });
            let paint = paths.next()?;
            assert!(paths.next().is_none(), "duplicate surface on {page}");
            assert_eq!(
                paint.bounds.intersect(&paint.content_mask.bounds),
                paint.bounds,
                "clipped {page}"
            );
            Some((paint.bounds, paint.color.as_solid().unwrap().a))
        })
    };
    for (grid, first, second) in [
        (false, "nav-page-0", "nav-page-1"),
        (true, "grid-page-0", "grid-page-1"),
    ] {
        if grid {
            view.simulate_resize(size(px(780.), px(530.)));
            view.update(|w, cx| {
                editor.update(cx, |editor, cx| editor.dispatch(Command::Grid, w, cx))
            });
        }
        for dark in [false, true] {
            let colors = super::Colors::new(dark);
            view.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    e.prefs.dark = dark;
                    e.colors = crate::ui::appearance::apply(&mut e.prefs, w, cx);
                    e.reveal_page(0);
                    e.reveal_grid_page(0);
                    cx.notify();
                });
            });
            draw(&mut view);
            // Finish the grid entrance before sampling the independent hover fade.
            view.update(|_, cx| cx.set_reduce_motion(false));
            view.background_executor
                .advance_clock(Duration::from_millis(200));
            draw(&mut view);
            let cell = view
                .debug_bounds(first)
                .unwrap_or_else(|| panic!("missing {first} in dark={dark}"));
            let next = view.debug_bounds(second).unwrap();
            view.simulate_mouse_move(cell.center(), None, Modifiers::default());
            draw(&mut view);
            view.background_executor
                .advance_clock(Duration::from_millis(45));
            let (hover, alpha) = surface(&mut view, first, colors.tint).unwrap();
            assert!(alpha > 0. && alpha < 1.);
            view.background_executor
                .advance_clock(Duration::from_millis(120));
            assert_eq!(surface(&mut view, first, colors.tint), Some((hover, 1.)));
            let selection = surface(&mut view, first, colors.accent).unwrap();
            let padding = view.update(|w, _| px(4.).scale(w.scale_factor()));
            assert_eq!(hover.inset(padding), selection.0);
            assert!(surface(&mut view, first, colors.muted).is_none());
            view.simulate_mouse_down(cell.center(), gpui::MouseButton::Left, Modifiers::default());
            assert_eq!(surface(&mut view, first, colors.tint), Some((hover, 1.)));
            assert!(surface(&mut view, first, colors.muted).is_none());
            view.simulate_mouse_up(cell.center(), gpui::MouseButton::Left, Modifiers::default());

            view.simulate_mouse_move(next.center(), None, Modifiers::default());
            draw(&mut view);
            view.background_executor
                .advance_clock(Duration::from_millis(45));
            let remaining = surface(&mut view, first, colors.tint).unwrap().1;
            assert!(remaining > 0. && remaining < 1.);
            view.update(|_, cx| cx.set_reduce_motion(true));
            assert!(surface(&mut view, first, colors.tint).is_none());
            let unselected = surface(&mut view, second, colors.tint).unwrap();
            if grid {
                view.simulate_click(cell.center(), Modifiers::default());
            } else {
                let pages = view.debug_bounds("Pages").unwrap();
                view.simulate_click(pages.center(), Modifiers::default());
                draw(&mut view);
                view.simulate_keystrokes("tab tab");
            }
            view.simulate_keystrokes("tab");
            assert_eq!(surface(&mut view, second, colors.muted), Some(unselected));
            view.simulate_keystrokes("shift-tab");
            assert_eq!(surface(&mut view, first, colors.muted), Some((hover, 1.)));
            assert_eq!(surface(&mut view, first, colors.accent), Some(selection));
            assert_eq!(view.debug_bounds(first).unwrap(), cell);
            view.simulate_keystrokes("tab tab tab");
            let last = if grid { "grid-page-3" } else { "nav-page-3" };
            assert!(surface(&mut view, last, colors.muted).is_some());
            view.update(|_, cx| assert_eq!(editor.read(cx).page(), 0));
        }
    }
}

#[gpui::test]
fn organizer_actions_fit_in_the_left_panel(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor.update(cx, |s, cx| {
            s.dispatch(Command::Grid, w, cx);
            s.dispatch(Command::TogglePanel(crate::Panel::Tools), w, cx);
        });
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for (width, inspector) in [(780., 224.), (1300., 248.)] {
        view.simulate_resize(size(px(width), px(530.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        let mut controls = Vec::<(&str, gpui::Bounds<gpui::Pixels>)>::new();
        for id in [
            "g-close", "g-left", "g-right", "g-delete", "g-export", "g-split", "g-dupe", "g-blank",
            "g-import", "g-prev", "g-next",
        ] {
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(bounds.right() <= px(crate::outputs::extract::RAIL_WIDTH));
            if id == "g-split" {
                assert!(bounds.bottom() <= px(530.), "Split requires scrolling");
            }
            for (other, previous) in &controls {
                assert!(
                    bounds.left() >= previous.right()
                        || bounds.right() <= previous.left()
                        || bounds.top() >= previous.bottom()
                        || bounds.bottom() <= previous.top(),
                    "{id} overlaps {other}"
                );
            }
            controls.push((id, bounds));
        }
        let page = view.debug_bounds("grid-page-0").unwrap();
        assert!(page.left() >= px(crate::outputs::extract::RAIL_WIDTH));
        assert!(page.right() <= px(width - inspector));
    }
}

#[gpui::test]
fn removing_a_recent_document_only_forgets_its_path(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let keep = dir.path().join("other/check.pdf");
    let remove = dir.path().join("check.pdf");
    std::fs::write(&remove, GUIDE).unwrap();
    let prefs = Preferences {
        recent: vec![keep.clone(), remove.clone()],
        ..Default::default()
    };
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for (id, expected) in [("remove-recent-1", vec![keep]), ("remove-recent-0", vec![])] {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = view.debug_bounds(id).unwrap();
        view.simulate_click(bounds.center(), Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.active.is_none() && !editor.opening && editor.dialog.is_none());
            assert_eq!(editor.prefs.recent, expected);
            assert_eq!(Preferences::load().recent, expected);
        });
    }
    assert_eq!(std::fs::read(remove).unwrap(), GUIDE);
    assert!(view.debug_bounds("clear").is_none());
}

#[gpui::test]
fn missing_recent_document_can_be_kept_retried_or_removed(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("check.pdf");
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let keep = other.canonicalize().unwrap().join("check.pdf");
    std::fs::write(&keep, GUIDE).unwrap();
    let prefs = Preferences {
        recent: vec![missing.clone(), keep.clone()],
        ..Default::default()
    };
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(bounds.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    assert!(view.debug_bounds("missing-recent-0").is_some());
    assert!(view.debug_bounds("missing-recent-1").is_none());
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("remove-from-list").is_some());
    click(&mut view, "accept");
    assert!(view.debug_bounds("missing-recent-0").is_some());

    std::fs::write(&missing, b"broken PDF").unwrap();
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Home, w, cx)));
    draw(&mut view);
    assert!(view.debug_bounds("missing-recent-0").is_none());
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("remove-from-list").is_none());
    click(&mut view, "accept");

    std::fs::remove_file(&missing).unwrap();
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("missing-recent-0").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.enqueue(vec![dir.path().join("unlisted.pdf"), keep.clone()], w, cx);
        })
    });
    click(&mut view, "remove-from-list");
    assert!(view.debug_bounds("remove-from-list").is_none());
    click(&mut view, "accept");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        assert!(editor.active.is_some());
        assert_eq!(editor.prefs.recent, std::slice::from_ref(&keep));
        assert_eq!(Preferences::load().recent, [keep]);
    });
}
