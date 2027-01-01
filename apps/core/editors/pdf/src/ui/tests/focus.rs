use super::*;

#[gpui::test]
fn continuous_reading_and_focus_share_page_navigation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1050.), px(700.)), |w, cx| {
        let view = cx
            .new(|cx| Editor::with_test_document_and_preferences(single_page_preferences(), w, cx));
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
    view.simulate_keystrokes("down down down down down down down enter");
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
    assert!(view.debug_bounds("document-strip").is_none());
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
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
fn focus_chrome_slides_both_ways_and_reverses_in_place(cx: &mut TestAppContext) {
    let (mut view, editor) = focus_motion_view(cx);
    let scroll = view.update(|_, cx| editor.read(cx).canvas_scroll.clone());
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let normal = scroll.bounds();
    let toolbar = view.debug_bounds("page-toolbar").unwrap();
    let tools = view.debug_bounds("tools").unwrap();
    let full = view.update(|w, _| w.viewport_size());
    assert!(normal.left() > px(0.) && normal.right() < full.width);
    assert!(normal.top() > px(0.));
    let chrome_opacity = |view: &mut VisualTestContext| {
        let height = scroll.bounds().size.height
            + view.debug_bounds("document-strip").unwrap().size.height
            + px(1.);
        view.update(|w, _| {
            [
                size(full.width, px(::ui::chrome::TOOLBAR_HEIGHT)),
                size(normal.left(), height),
                size(full.width - normal.right(), height),
            ]
            .map(|surface| {
                w.rendered_scene()
                    .quads
                    .iter()
                    .find(|q| q.bounds.size == surface.scale(w.scale_factor()))
                    .and_then(|q| q.background.as_solid())
                    .unwrap_or_else(|| panic!("missing chrome surface {surface:?}"))
                    .a
            })
        })
    };

    advance(&mut view, 40);
    let fading = chrome_opacity(&mut view);
    // A slow start leaves more ink visible than a linear fade at 40 ms.
    assert!(fading.iter().all(|a| *a > 0.82 && *a < 1.), "{fading:?}");
    let midway = scroll.bounds();
    assert!(midway.left() > px(0.) && midway.left() < normal.left());
    assert!(midway.right() < full.width && midway.right() > normal.right());
    assert!(midway.top() > px(0.) && midway.top() < normal.top());
    assert!(view.debug_bounds("tools").unwrap().top() < tools.top());
    let moving = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(moving.size, toolbar.size);
    assert!(moving.top() > toolbar.top() && moving.top() < full.height);
    assert!((midway.bottom() - moving.top()).abs() <= px(1.));
    view.dispatch_action(crate::ToggleFocusMode);
    advance(&mut view, 0);
    assert_eq!(scroll.bounds(), midway);
    assert_eq!(chrome_opacity(&mut view), fading);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), moving);
    advance(&mut view, 250);
    assert_eq!(scroll.bounds(), normal);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), toolbar);

    view.dispatch_action(crate::ToggleFocusMode);
    advance(&mut view, 0);
    advance(&mut view, 250);
    assert_eq!(scroll.bounds().size, full);
    assert!(view.debug_bounds("tools").is_none());
    let focused = view.debug_bounds("page-toolbar").unwrap();
    view.simulate_keystrokes("escape");
    advance(&mut view, 0);
    advance(&mut view, 40);
    let returning = scroll.bounds();
    let appearing = chrome_opacity(&mut view);
    for (out, back) in fading.into_iter().zip(appearing) {
        assert!((out + back - 1.).abs() < 0.01, "{out} vs {back}");
    }
    assert!(returning.left() > px(0.) && returning.left() < normal.left());
    assert!(returning.right() < full.width && returning.right() > normal.right());
    assert!(returning.top() > px(0.) && returning.top() < normal.top());
    let departing = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(departing.size, focused.size);
    assert!(departing.bottom() > focused.bottom());
    assert!(view.debug_bounds("focus-fade-bottom").is_some());
    advance(&mut view, 100);
    let arriving = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(arriving.size, toolbar.size);
    assert!(arriving.top() > toolbar.top() && arriving.top() < full.height);
    assert!((scroll.bounds().bottom() - arriving.top()).abs() <= px(1.));
    advance(&mut view, 150);
    assert!(view.debug_bounds("focus-fade-bottom").is_none());
    assert_eq!(scroll.bounds(), normal);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), toolbar);
}

#[gpui::test]
fn escape_from_focus_mode_returns_to_a_normal_window(cx: &mut TestAppContext) {
    let (mut view, editor) = focus_motion_view(cx);
    view.dispatch_action(crate::ToggleFullscreen);
    assert!(view.update(|w, _| w.is_fullscreen()));

    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        assert!(editor.read(cx).focus_mode().is_none());
        assert!(!w.is_fullscreen());
    });
}

#[gpui::test]
fn focus_mode_follows_theme_changes_while_reading(cx: &mut TestAppContext) {
    use crate::{FileFormat, preferences::theme::default_palettes};
    use gpui_component::ActiveTheme as _;

    let (mut view, editor) = focus_motion_view(cx);
    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        editor.update(cx, |e, cx| {
            e.prefs.follow_system = false;
            e.prefs.dark = false;
            e.apply_appearance(w, cx);
        });
    });
    let palettes = default_palettes(Some(FileFormat::Pdf));
    let check_theme = |view: &mut VisualTestContext, dark| {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let toolbar = view.debug_bounds("page-toolbar").unwrap();
        let field = view.debug_bounds("jump").unwrap();
        assert!(view.debug_bounds("exit-focus").is_some());
        view.update(|w, cx| {
            let colors = if dark { palettes.dark } else { palettes.light }.colors(dark);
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
                    super::super::test_support::painted(w).any(|(paint, _)| {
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
    let position = scroll.bounds().center();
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
fn focus_toolbar_fades_on_idle_and_reveals_at_the_bottom(cx: &mut TestAppContext) {
    let (mut view, _) = focus_motion_view(cx);
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let dock = view.debug_bounds("page-toolbar").unwrap();
    advance(&mut view, 60);
    assert!(view.debug_bounds("page-view").is_some());
    let departing_dock = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(departing_dock.size, dock.size);
    assert!(departing_dock.top() > dock.top());
    advance(&mut view, 75);
    let arriving_float = view.debug_bounds("page-toolbar").unwrap();
    advance(&mut view, 125);
    let floating = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(arriving_float.size, floating.size);
    assert!(arriving_float.bottom() > floating.bottom());
    assert!(floating.size.width < dock.size.width);
    assert!(floating.bottom() < dock.bottom());
    // The 260 ms Focus transition above counts toward the 2.2 s idle delay.
    advance(&mut view, 1940);
    advance(&mut view, 80);
    let fading = view.debug_bounds("page-toolbar").unwrap();
    assert!(fading.bottom() > floating.bottom());
    advance(&mut view, 200);
    assert!(view.debug_bounds("page-toolbar").is_none());
    assert!(view.debug_bounds("exit-focus").is_none());

    let bottom = view.update(|w, _| w.viewport_size().height);
    view.simulate_mouse_move(point(px(525.), bottom - px(4.)), None, Modifiers::default());
    advance(&mut view, 0);
    advance(&mut view, 200);
    assert_eq!(view.debug_bounds("page-toolbar"), Some(floating));

    view.simulate_mouse_move(point(px(525.), px(300.)), None, Modifiers::default());
    advance(&mut view, 2500);
    advance(&mut view, 200);
    assert!(view.debug_bounds("page-toolbar").is_none());
    view.dispatch_action(crate::ToggleFullscreen);
    advance(&mut view, 0);
    let showing = view.debug_bounds("page-toolbar").unwrap();
    assert!(view.update(|w, _| w.is_fullscreen()));
    advance(&mut view, 200);
    let shown = view.debug_bounds("page-toolbar").unwrap();
    assert!(shown.bottom() < showing.bottom());
    advance(&mut view, 2500);
    advance(&mut view, 200);
    assert!(view.debug_bounds("page-toolbar").is_none());

    view.dispatch_action(crate::ToggleFocusMode);
    advance(&mut view, 0);
    advance(&mut view, 250);
    view.dispatch_action(crate::ToggleFullscreen);
    advance(&mut view, 0);
    let entering = view.debug_bounds("page-toolbar").unwrap();
    let height = view.update(|w, _| w.viewport_size().height);
    advance(&mut view, 200);
    let docked = view.debug_bounds("page-toolbar").unwrap();
    assert!(entering.bottom() > docked.bottom());
    assert_eq!(docked.bottom(), height);
    advance(&mut view, 3000);
    assert_eq!(view.debug_bounds("page-toolbar"), Some(docked));
}

#[gpui::test]
fn focus_overlays_pass_scroll_through_and_leave_with_the_reader(cx: &mut TestAppContext) {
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
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    view.dispatch_action(crate::ToggleFocusMode);
    draw(&mut view);
    let scroll = view.update(|_, cx| editor.read(cx).canvas_scroll.clone());
    for (id, delta) in [
        ("focus-fade-bottom", -120.),
        ("focus-fade-top", 120.),
        ("page-toolbar", -60.),
    ] {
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
        let view = cx
            .new(|cx| Editor::with_test_document_and_preferences(single_page_preferences(), w, cx));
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
        assert_eq!(bar.bottom(), px(height - 40.));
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
    let original = view.debug_bounds("page-toolbar").unwrap();
    let grip = view.debug_bounds("page-toolbar-grip").unwrap().center();
    view.simulate_mouse_down(grip, MouseButton::Left, modifiers);
    view.simulate_mouse_move(
        grip + point(px(12.), px(-12.)),
        MouseButton::Left,
        modifiers,
    );
    draw(&mut view);
    let end = point(px(1000.), px(120.));
    view.simulate_mouse_move(end, MouseButton::Left, modifiers);
    draw(&mut view);
    view.simulate_mouse_up(end, MouseButton::Left, modifiers);
    draw(&mut view);
    let floating = view.debug_bounds("page-toolbar").unwrap();
    assert!(floating.top() < original.top() && floating.right() > original.right());
    assert!(floating.right() <= px(1050.));
    let target = view.debug_bounds("next").unwrap().center();
    view.simulate_click(target, modifiers);
    draw(&mut view);
    assert_eq!(view.update(|_, cx| editor.read(cx).page()), 2);
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), floating);

    view.simulate_mouse_move(floating.center(), None, modifiers);
    view.executor().advance_clock(Duration::from_secs(4));
    draw(&mut view);
    assert_eq!(view.debug_bounds("page-toolbar"), Some(floating));
    view.simulate_mouse_move(point(px(500.), px(400.)), None, modifiers);
    view.executor().advance_clock(Duration::from_secs(4));
    draw(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_none());

    view.simulate_mouse_move(floating.center(), None, modifiers);
    draw(&mut view);
    assert_eq!(view.debug_bounds("page-toolbar"), Some(floating));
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
    view.simulate_mouse_move(point(px(525.), px(695.)), None, modifiers);
    draw(&mut view);
    assert_eq!(view.debug_bounds("page-toolbar"), Some(floating));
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
