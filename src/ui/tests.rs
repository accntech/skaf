use super::{Command, Editor, GUIDE, Preferences, Root};
use gpui::{
    AppContext as _, Focusable as _, Modifiers, MouseButton, Point, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::time::Duration;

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

    view.dispatch_action(crate::ToggleFocusMode);
    draw(&mut view);
    assert!(view.debug_bounds("exit-focus").is_some());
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

    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(scroll.bounds(), original);
    assert!(view.debug_bounds("tools").is_some());
    assert!(view.debug_bounds("exit-focus").is_none());

    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(!editor.continuous());
        assert_eq!(editor.page() + 1, editor.count());
    });
    assert_eq!(scroll.offset(), Point::default());
}

#[gpui::test]
fn focus_controls_stay_outside_the_canvas_at_wide_and_narrow_widths(cx: &mut TestAppContext) {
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
    view.dispatch_action(crate::ToggleFocusMode);
    for continuous in [false, true] {
        for (width, height) in [(1720., 1080.), (500., 640.), (320., 640.)] {
            view.simulate_resize(size(px(width), px(height)));
            draw(&mut view);
            let controls = view.debug_bounds("focus-controls").unwrap();
            let exit = view.debug_bounds("exit-focus").unwrap();
            assert!(view.debug_bounds("page-toolbar").is_none());
            assert!(controls.left() >= px(0.) && controls.right() <= px(width));
            view.update(|_, cx| {
                let editor = editor.read(cx);
                let canvas = editor.canvas_scroll.bounds();
                let paper = editor.page_bounds.get();
                assert_eq!(editor.continuous(), continuous);
                assert_eq!(editor.canvas_scroll.offset().y, px(0.));
                assert!(paper.top() >= canvas.top() + px(14.));
                assert!(paper.bottom() <= canvas.bottom() - px(14.));
                assert!(exit.bottom() <= canvas.top());
                if width < 500. {
                    assert!(
                        controls.top() >= canvas.bottom(),
                        "{controls:?} covers {canvas:?}"
                    );
                    assert!(controls.bottom() <= px(height));
                } else {
                    assert!(controls.bottom() <= canvas.top());
                    assert!(controls.right() <= exit.left());
                }
            });
            let page_view = view.debug_bounds("page-view").unwrap().center();
            view.simulate_click(page_view, Modifiers::default());
            draw(&mut view);
            assert!(view.debug_bounds("dialog-card").is_some());
            view.simulate_keystrokes("escape");
            draw(&mut view);
        }
        view.dispatch_action(crate::ToggleContinuous);
    }
    let exit = view.debug_bounds("exit-focus").unwrap().center();
    view.simulate_click(exit, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_some());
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
