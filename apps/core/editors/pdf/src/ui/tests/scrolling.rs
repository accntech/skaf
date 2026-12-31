use super::*;

#[gpui::test]
fn all_tools_scrollbar_reaches_the_bottom_in_short_windows(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    for width in [780., 640.] {
        let mut scroll = None;
        let window = cx.open_window(size(px(width), px(530.)), |w, cx| {
            let mut prefs = Preferences::default();
            prefs.reading.show_tools = false;
            let editor = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
            editor.update(cx, |e, cx| {
                e.dispatch(Command::TogglePanel(crate::Panel::Tools), w, cx);
                scroll = Some(e.tools_scroll.clone());
            });
            Root::new(editor, w, cx)
        });
        let scroll = scroll.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| w.draw(cx).clear(cx));
        let viewport = scroll.bounds();
        let bottom = scroll.max_offset().y;
        assert!(bottom > px(0.), "{width}px: {viewport:?}");
        assert_eq!(scroll.offset().y, px(0.));
        let close = view.debug_bounds("close-panel").unwrap();

        view.simulate_click(
            point(viewport.right() - px(6.), viewport.bottom() - px(4.)),
            Modifiers::default(),
        );
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(scroll.offset().y, -bottom, "{width}px: {viewport:?}");
        assert_eq!(view.debug_bounds("close-panel").unwrap(), close);
    }
}

#[gpui::test]
fn continuous_sidebar_scroll_keeps_the_selected_page(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
            let mut prefs = Preferences::default();
            prefs.reading.show_sidebar = true;
            let mut editor = Editor::new(vec![], prefs, w, cx);
            let pdf = editor
                .workspace
                .primary
                .session
                .create_blank(300., 400., 12)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Scrolling.pdf", pdf)
                .unwrap();
            editor.switch(Some(id), cx);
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
    let manual = before + px(35.);
    assert_eq!(sidebar.offset().y, manual);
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
            let mut editor = Editor::new(vec![], single_page_preferences(), w, cx);
            let pdf = editor
                .workspace
                .primary
                .session
                .create_blank(300., 400., 30)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Page lists.pdf", pdf)
                .unwrap();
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
        let interrupted = wheel(&mut view, direct);
        assert_eq!(interrupted, manual);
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
            let mut editor = Editor::with_test_document(w, cx);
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
    let midway = advance(&mut view, 100);
    assert!((midway - line * -1.5).abs() < px(0.01));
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
    let interrupted = wheel(&mut view, direct);
    assert_eq!(interrupted, midway + px(15.));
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
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let scroll = view.update(|w, cx| {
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
fn nested_scrolls_route_wheel_steps_to_the_list_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::{
        App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
        ScrollDelta, ScrollEvent, ScrollHandle, ScrollSource, StatefulInteractiveElement as _,
        Styled as _, TouchPhase, Window, div,
    };

    #[derive(Default, Clone)]
    struct Lists {
        outer: ScrollHandle,
        inner: ScrollHandle,
        tabs: ScrollHandle,
    }

    impl Render for Lists {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let inner = div()
                .id("inner")
                .h(px(140.))
                .overflow_y_scroll()
                .track_scroll(&self.inner)
                .child(div().h(px(900.)));
            let tabs = div()
                .id("tabs")
                .h(px(60.))
                .overflow_x_scroll()
                .track_scroll(&self.tabs)
                .child(div().w(px(1200.)).h_full());
            let outer = div()
                .id("outer")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.outer)
                .child(::ui::smooth_scroll_with(inner, &self.inner))
                .child(::ui::smooth_scroll_with(tabs, &self.tabs))
                .child(div().h(px(1000.)));
            ::ui::smooth_scroll_with(outer, &self.outer)
        }
    }

    cx.update(|cx: &mut App| cx.set_reduce_motion(false));
    let lists = Lists::default();
    let window = cx.open_window(size(px(440.), px(420.)), |_, _| lists.clone());
    let Lists { inner, tabs, outer } = lists;
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.update(|w, cx| w.draw(cx).clear(cx));
    for handle in [&inner, &tabs] {
        v.simulate_event(ScrollEvent {
            position: handle.bounds().center(),
            delta: ScrollDelta::Lines(point(0., -3.)),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        v.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(handle.offset(), Point::default());
        v.background_executor
            .advance_clock(Duration::from_millis(400));
        v.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(outer.offset(), Point::default());
    }
    assert!(inner.offset().y < px(0.));
    assert!(tabs.offset().x < px(0.));
}

#[gpui::test]
fn pdf_edges_only_stretch_during_a_direct_pull(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};

    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    for continuous in [true, false] {
        let mut editor = None;
        let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
            let mut prefs = Preferences::default();
            prefs.reading.continuous = continuous;
            let e = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
            if !continuous {
                // At actual size, a single sheet is taller than the viewport.
                e.update(cx, |e, cx| e.dispatch(Command::Actual, w, cx));
            }
            editor = Some(e.clone());
            Root::new(e, w, cx)
        });
        let editor = editor.unwrap();
        let mut v = VisualTestContext::from_window(window.into(), cx);
        let draw = |v: &mut VisualTestContext, ms| {
            v.background_executor
                .advance_clock(Duration::from_millis(ms));
            v.update(|w, cx| w.draw(cx).clear(cx));
        };
        draw(&mut v, 0);
        let handle = v.update(|_, cx| editor.read(cx).canvas_scroll.clone());
        let bounds = handle.bounds();
        let end = -handle.max_offset().y;
        assert!(end < px(-80.));
        let send = |v: &mut VisualTestContext, delta, touch_phase| {
            v.simulate_event(ScrollEvent {
                position: bounds.center(),
                delta,
                touch_phase,
                modifiers: Modifiers::default(),
                source: ScrollSource::Pointer,
            });
            draw(v, 0);
        };
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), y));
        send(&mut v, pixels(end - px(160.)), TouchPhase::Started);
        send(&mut v, pixels(px(-80.)), TouchPhase::Moved);
        let mut top = handle.bounds().top();
        assert!(top < bounds.top() - px(20.) && top >= bounds.top() - px(32.));
        send(&mut v, pixels(px(0.)), TouchPhase::Ended);
        for ms in [16, 16, 32, 64, 128, 200, 400] {
            draw(&mut v, ms);
            assert_eq!(handle.offset().y, end);
            let next = handle.bounds().top();
            assert!(next >= top && next <= bounds.top());
            top = next;
        }
        assert_eq!(top, bounds.top());
        // Lift before reaching the end, then let the momentum hit it.
        send(&mut v, pixels(px(80.)), TouchPhase::Started);
        send(&mut v, pixels(px(0.)), TouchPhase::Ended);
        assert_eq!(handle.offset().y, end + px(80.));
        for dy in [-50., -40., -10.] {
            let expected = (handle.offset().y + px(dy)).max(end);
            send(&mut v, pixels(px(dy)), TouchPhase::Moved);
            assert_eq!(handle.offset().y, expected);
            draw(&mut v, 35);
            assert_eq!(handle.bounds().top(), bounds.top());
            assert_eq!(handle.offset().y, expected);
        }
        draw(&mut v, 400);
        assert_eq!(handle.offset().y, end);
        send(
            &mut v,
            ScrollDelta::Lines(point(0., -3.)),
            TouchPhase::Moved,
        );
        draw(&mut v, 35);
        assert_eq!(handle.bounds().top(), bounds.top());
        assert_eq!(handle.offset().y, end);
        assert_eq!(
            v.update(|_, cx| editor.read(cx).page()),
            if continuous { 5 } else { 0 }
        );
    }
}
