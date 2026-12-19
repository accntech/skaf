use super::*;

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
            let colors = super::super::Colors::new(dark);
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
                    super::super::surface::painted(w).any(|(paint, _)| {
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
