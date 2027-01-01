use super::*;

fn button_paint(view: &mut VisualTestContext, id: &'static str) -> (Hsla, Option<Hsla>) {
    draw(view);
    let bounds = view.debug_bounds(id).unwrap();
    view.update(|w, _| {
        let bounds = bounds.scale(w.scale_factor());
        let mut colors = crate::ui::test_support::painted(w)
            .filter(|(paint, _)| {
                paint.bounds.contains(&bounds.center())
                    && paint.bounds.size.height == bounds.size.height
            })
            .filter_map(|(paint, _)| paint.color.as_solid());
        (
            colors.next().unwrap_or_else(|| panic!("Missing {id} fill")),
            colors.next(),
        )
    })
}

#[gpui::test]
fn print_choices_keep_their_fill_through_click(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.update(|_, cx| cx.set_reduce_motion(false));
    let fill = |view: &mut VisualTestContext, id| button_paint(view, id).0;
    let modifiers = Modifiers::default();
    let mouse = MouseButton::Left;
    let selected = view.update(|_, cx| Hsla::from(editor.read(cx).colors().tint));
    for id in ["Current", "Landscape", "Multiple"] {
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_mouse_move(center, None, modifiers);
        draw(&mut view);
        view.executor().advance_clock(Duration::from_millis(150));
        let hovered = fill(&mut view, id);
        assert_ne!(hovered, selected);

        view.simulate_mouse_down(center, mouse, modifiers);
        assert_eq!(fill(&mut view, id), hovered, "pressed {id}");
        view.simulate_mouse_up(center, mouse, modifiers);
        assert_eq!(fill(&mut view, id), hovered, "released {id}");
        view.executor().advance_clock(Duration::from_millis(150));
        assert_eq!(fill(&mut view, id), selected, "selected {id}");

        view.simulate_mouse_down(center, mouse, modifiers);
        assert_eq!(fill(&mut view, id), selected, "pressed selected {id}");
        view.simulate_mouse_up(center, mouse, modifiers);
        draw(&mut view);
    }
}

#[gpui::test]
fn print_page_choices_fade_the_dark_outline_and_fill_together(cx: &mut TestAppContext) {
    let mut prefs = Preferences {
        follow_system: false,
        dark: true,
        ..Preferences::default()
    };
    let format = Some(crate::FileFormat::Pdf);
    let mut palettes = prefs.palettes(format);
    palettes.dark.accent = 0xcba6f7;
    palettes.dark.background = 0x1e1e2e;
    palettes.dark.foreground = 0xcdd6f4;
    prefs.set_palettes(format, palettes);
    let colors = palettes.dark.colors(true);
    let (mut view, editor) = open_with_preferences(cx, prefs);
    view.update(|w, cx| {
        let range = setup(editor.read(cx)).fields.range.clone();
        range.update(cx, |field, cx| field.set_value("2", w, cx));
        cx.set_reduce_motion(false);
    });
    settle(&mut view);

    let modifiers = Modifiers::default();
    for id in ["Current", "Range", "All"] {
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_mouse_move(center, None, modifiers);
        draw(&mut view);
        view.executor().advance_clock(Duration::from_millis(150));
        let (hover, outline) = button_paint(&mut view, id);
        view.simulate_click(center, modifiers);
        let (first_fill, first_outline) = button_paint(&mut view, id);
        view.executor().advance_clock(Duration::from_millis(60));
        let (mid, mid_outline) = button_paint(&mut view, id);

        let outline = outline.unwrap();
        let mid_outline = mid_outline.unwrap();
        // The framed button fills are opaque. The fading outline gives the transition progress.
        let progress = 1. - mid_outline.a / outline.a;
        assert!(
            progress > 0. && progress < 1.,
            "{id} has an in-progress fade"
        );
        let visible = colors.bg.blend(Rgba::from(mid));
        let expected = colors
            .bg
            .blend(Rgba::from(hover))
            .blend(colors.tint.alpha(progress));
        for (actual, expected) in [
            (visible.r, expected.r),
            (visible.g, expected.g),
            (visible.b, expected.b),
        ] {
            assert!(
                (actual - expected).abs() < 0.002,
                "{id} changes hue during the fade: {visible:?}"
            );
        }
        assert_eq!((first_fill, first_outline), (hover, Some(outline)));
        assert!((mid.a - 1.).abs() < 0.001);

        settle(&mut view);
        assert_eq!(button_paint(&mut view, id), (colors.tint.into(), None));
        let preview = view.update(|_, cx| setup(editor.read(cx)).current_image().cloned().unwrap());
        click(&mut view, id);
        view.update(|_, cx| {
            let current = setup(editor.read(cx)).current_image().unwrap();
            assert!(
                super::super::Arc::ptr_eq(&preview, current),
                "reselecting {id} rebuilt the preview"
            );
        });
    }
}

#[gpui::test]
fn print_checkbox_label_and_space_toggle_grayscale(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let bounds = view.debug_bounds("grayscale").unwrap();
    let label = gpui::point(bounds.left() + px(70.), bounds.center().y);
    view.simulate_click(label, Default::default());
    draw(&mut view);
    view.update(|_, cx| {
        let print = setup(editor.read(cx));
        assert!(print.options.grayscale && print.changed);
        assert!(print.prepared.is_none());
    });
    view.simulate_keystrokes("space");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    draw(&mut view);
    view.update(|w, cx| {
        assert!(!setup(editor.read(cx)).options.grayscale);
        let scale = w.scale_factor();
        let center = gpui::point(bounds.left() + px(12.), bounds.center().y).scale(scale);
        assert!(
            crate::ui::test_support::painted(w).any(|(paint, _)| {
                paint.bounds.contains(&center)
                    && paint.bounds.size == size(px(22.), px(22.)).scale(scale)
            }),
            "keyboard focus should surround the 16 px checkbox with a 3 px ring"
        );
    });

    // Grayscale forces image printing without changing the stored as-image choice.
    click(&mut view, "grayscale");
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.scroll_to_bottom();
    click(&mut view, "print-more");
    scroll.scroll_to_bottom();
    click(&mut view, "as-image");
    view.update(|_, cx| {
        let options = &setup(editor.read(cx)).options;
        assert!(options.grayscale && !options.as_image);
    });
}

#[gpui::test]
fn print_settings_fade_only_at_scrollable_edges(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(390.), px(520.)));
    draw(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    let fades = |view: &mut VisualTestContext| {
        draw(view);
        view.update(|w, _| {
            let bounds = area.scale(w.scale_factor());
            [bounds.top(), bounds.bottom()].map(|edge| {
                w.rendered_scene().quads.iter().any(|q| {
                    q.background.as_solid().is_none()
                        && q.bounds.size.width == bounds.size.width
                        && (q.bounds.top() == edge || q.bounds.bottom() == edge)
                })
            })
        })
    };
    assert_eq!(fades(&mut view), [false, true]);
    view.simulate_event(gpui::ScrollEvent {
        position: gpui::point(area.center().x, area.bottom() - px(4.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-64.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    assert_eq!(fades(&mut view), [true, true]);
    scroll.scroll_to_bottom();
    assert_eq!(fades(&mut view), [true, false]);
}

#[gpui::test]
fn compact_print_tabs_support_keyboard_navigation(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.update(|w, cx| {
        let s = setup(editor.read(cx));
        assert!(s.printer().is_none());
        w.focus(&s.trigger("Printer", cx), cx);
    });
    view.simulate_keystrokes("tab");
    draw(&mut view);
    view.update(|w, cx| assert!(setup(editor.read(cx)).trigger("Paper", cx).is_focused(w)));
    view.simulate_keystrokes("shift-tab");
    draw(&mut view);
    view.update(|w, cx| assert!(setup(editor.read(cx)).trigger("Printer", cx).is_focused(w)));
    view.simulate_resize(size(px(320.), px(660.)));
    click(&mut view, "Settings");
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.set_offset(gpui::point(px(0.), px(-52.)));
    draw(&mut view);
    let saved = scroll.offset();
    assert!(saved.y < px(0.));
    view.simulate_keystrokes("right enter");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    draw(&mut view);
    view.update(|_, cx| assert!(setup(editor.read(cx)).show_preview));
    view.simulate_keystrokes("left space");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    draw(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.show_preview);
        assert_eq!(s.scroll.offset(), saved);
    });
}

#[gpui::test]
fn print_popups_stay_anchored_and_dismiss_without_clicking_through(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            add_printer(editor.print_setup().unwrap());
            cx.notify();
        })
    });
    for (width, height) in [(1100., 820.), (390., 740.), (320., 660.)] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        for id in ["print-destination", "Sides", "Paper"] {
            let trigger = view.debug_bounds(id).unwrap();
            let settings = view.debug_bounds("print-settings").unwrap();
            let accept = view.debug_bounds("accept").unwrap();
            let preview = view.debug_bounds("print-preview");
            click(&mut view, id);
            let popup = view.debug_bounds("print-popup").unwrap();
            assert_eq!(view.debug_bounds("print-settings"), Some(settings));
            assert_eq!(view.debug_bounds("print-preview"), preview);
            assert_eq!(view.debug_bounds("accept"), Some(accept));
            assert!(view.debug_bounds("print-back").is_none());
            assert_eq!(popup.left(), trigger.left());
            assert_eq!(popup.size.width, trigger.size.width);
            assert_eq!(view.debug_bounds("menu-panel"), Some(popup));
            let first = view.debug_bounds("print-option-0").unwrap();
            assert_eq!(first.left(), popup.left() + px(4.));
            assert!(first.size.height >= px(if width < 760. { 44. } else { 26. }));
            assert!(
                popup.top() >= trigger.bottom() || popup.bottom() <= trigger.top(),
                "{popup:?} {trigger:?}"
            );
            assert!(popup.top() >= px(0.) && popup.bottom() <= px(height));
            // Two complete choices, one row gap and both panel insets.
            let row_height = if width < 760. { 44. } else { 26. };
            assert!(
                popup.size.height >= px(2. * row_height + 2. + 8.),
                "{id} {popup:?}"
            );
            click(&mut view, "cancel");
            assert!(view.debug_bounds("print-popup").is_none());
            assert_eq!(view.debug_bounds("print-settings"), Some(settings));
        }
        click(&mut view, "Sides");
        let popup = view.debug_bounds("print-popup").unwrap();
        view.simulate_click(popup.center(), Default::default());
        settle(&mut view);
        assert!(view.debug_bounds("print-popup").is_none());
        view.update(|w, cx| {
            let s = setup(editor.read(cx));
            assert_eq!(s.options.duplex, super::super::Duplex::LongEdge);
            assert!(s.trigger("Sides", cx).is_focused(w));
        });
        click(&mut view, "Sides");
        view.simulate_keystrokes("home enter");
        settle(&mut view);
    }
}

#[gpui::test]
fn paper_popup_flips_above_a_low_trigger_and_keeps_settings_scrolled(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(320.), px(320.)));
    draw(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    let paper = view.debug_bounds("Paper").unwrap();
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.set_offset(gpui::point(px(0.), area.bottom() - paper.bottom() - px(2.)));
    draw(&mut view);
    let trigger = view.debug_bounds("Paper").unwrap();
    assert!(area.contains(&trigger.center()));
    click(&mut view, "Paper");
    let popup = view.debug_bounds("print-popup").unwrap();
    assert!(
        popup.top() >= px(0.) && popup.bottom() <= trigger.top(),
        "{popup:?} {trigger:?}"
    );
    view.simulate_keystrokes("end");
    draw(&mut view);
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(view.debug_bounds("Paper"), Some(trigger));
    assert!(view.debug_bounds("print-popup").is_none());
}

#[gpui::test]
fn subset_popup_opens_below_at_full_height_when_space_allows(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.scroll_to_bottom();
    click(&mut view, "print-more");
    scroll.scroll_to_bottom();
    draw(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    let subset = view.debug_bounds("Subset").unwrap();
    // Position Subset with 82 px left inside the scroll area; the viewport still has room below.
    let delta = (area.bottom() - px(86.)) - subset.bottom();
    let offset = scroll.offset();
    scroll.set_offset(gpui::point(offset.x, offset.y + delta));
    draw(&mut view);
    let trigger = view.debug_bounds("Subset").unwrap();
    click(&mut view, "Subset");
    let popup = view.debug_bounds("print-popup").unwrap();
    let last = view.debug_bounds("print-option-2").unwrap();
    assert!(popup.top() >= trigger.bottom(), "{popup:?} {trigger:?}");
    assert!(
        last.bottom() <= popup.bottom() - ::ui::choice::INSET,
        "last option must not clip: {last:?} inside {popup:?}"
    );
}

#[gpui::test]
fn print_picker_and_preview_return_to_trigger(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    for width in [1100., 320.] {
        view.simulate_resize(size(px(width), px(720.)));
        click(&mut view, "Paper");
        view.simulate_keystrokes("end escape");
        draw(&mut view);
        view.update(|w, cx| {
            let s = setup(editor.read(cx));
            assert!(s.choices().is_none() && s.trigger("Paper", cx).is_focused(w));
        });
        click(&mut view, "Paper");
        view.simulate_keystrokes("home down enter");
        settle(&mut view);
        view.update(|_, cx| {
            let s = setup(editor.read(cx));
            assert_eq!(s.paper_index(), 1);
            assert!(s.action(cx).1);
        });
        if width < 760. {
            click(&mut view, "Preview");
        }
        click(&mut view, "print-expand");
        click(&mut view, "print-zoom");
        view.simulate_keystrokes("escape");
        draw(&mut view);
        view.update(|w, cx| {
            let s = setup(editor.read(cx));
            assert!(!s.nested() && s.trigger("Enlarge preview", cx).is_focused(w));
        });
    }
}

#[gpui::test]
fn preview_returns_to_invalid_input_on_mobile(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(320.), px(560.)));
    click(&mut view, "Range");
    view.simulate_keystrokes("backspace");
    settle(&mut view);
    click(&mut view, "Preview");
    click(&mut view, "print-fix");
    settle(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    assert!(area.contains(&view.debug_bounds("print-field-error").unwrap().center()));
    view.simulate_input("1-3");
    settle(&mut view);
    view.update(|_, cx| assert!(setup(editor.read(cx)).action(cx).1));
}

#[gpui::test]
fn enlarged_preview_supports_stepped_zoom_gestures_and_thumbs(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    // Changing a setting retains the previous displayed image during refresh (no flicker).
    click(&mut view, "grayscale");
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.current_image().is_none());
        assert!(matches!(
            s.preview_raster,
            super::super::PreviewRaster::Retained(_)
        ));
    });
    settle(&mut view);
    click(&mut view, "grayscale");
    settle(&mut view);

    click(&mut view, "print-expand");
    settle(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.preview_expanded());
        assert!(s.continuous);
        assert_eq!(s.preview_zoom, super::super::PreviewZoom::Fit);
        assert!(s.show_thumbs);
    });

    // Stepped zoom controls and toggle.
    click(&mut view, "print-zoom-in");
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx)).preview_zoom,
            super::super::PreviewZoom::Percent(125)
        );
    });
    click(&mut view, "print-zoom-in");
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx)).preview_zoom,
            super::super::PreviewZoom::Percent(150)
        );
    });
    click(&mut view, "print-zoom");
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx)).preview_zoom,
            super::super::PreviewZoom::Fit
        );
    });
    click(&mut view, "print-zoom-out");
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx)).preview_zoom,
            super::super::PreviewZoom::Percent(75)
        );
    });
    view.simulate_keystrokes("0");
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            setup(editor.read(cx)).preview_zoom,
            super::super::PreviewZoom::Fit
        );
    });

    // Continuous scroll advances to the next sheet as you scroll down,
    // and the thumbnail sidebar follows into view when reaching distant sides.
    let pan_center = view.debug_bounds("print-pan").unwrap().center();
    view.simulate_event(gpui::ScrollEvent {
        position: pan_center,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-480.))),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    settle(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.preview_scroll.offset().y < px(0.));
        assert!(s.index >= 1);
    });

    // Scroll all the way to the last side: sidebar follows so side 6 is scrolled into view.
    view.simulate_event(gpui::ScrollEvent {
        position: pan_center,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-4000.))),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    settle(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 5);
        assert!(s.thumbs_scroll.offset().y < px(0.));
    });

    // Clicking a thumbnail in the sidebar scrolls the main preview back to that side.
    click(&mut view, "print-thumb-2");
    settle(&mut view);
    let side_2_y = view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 2);
        s.preview_scroll.offset().y
    });
    click(&mut view, "print-thumb-5");
    settle(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 5);
        assert!(s.preview_scroll.offset().y < side_2_y);
    });

    // Switching off continuous scroll turns single-side gesture flipping on.
    click(&mut view, "print-continuous");
    draw(&mut view);
    view.update(|_, cx| assert!(!setup(editor.read(cx)).continuous));
    view.simulate_keystrokes("left");
    settle(&mut view);
    view.update(|_, cx| assert_eq!(setup(editor.read(cx)).index, 4));
    view.simulate_event(gpui::ScrollEvent {
        position: pan_center,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-60.))),
        touch_phase: gpui::TouchPhase::Started,
        ..Default::default()
    });
    settle(&mut view);
    view.update(|_, cx| assert_eq!(setup(editor.read(cx)).index, 5));
    click(&mut view, "print-continuous");
    draw(&mut view);
    view.update(|_, cx| assert!(setup(editor.read(cx)).continuous));

    // Pinch gesture zooms smoothly.
    view.simulate_event(gpui::PinchEvent {
        position: pan_center,
        delta: 0.35,
        phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    draw(&mut view);
    view.update(|_, cx| assert!(setup(editor.read(cx)).preview_zoom.is_zoomed()));
    view.simulate_keystrokes("0");
    draw(&mut view);

    // Page strip toggle lives in the floating HUD.
    click(&mut view, "print-thumbs");
    view.update(|_, cx| assert!(!setup(editor.read(cx)).show_thumbs));
    click(&mut view, "print-thumbs");
    view.update(|_, cx| assert!(setup(editor.read(cx)).show_thumbs));

    // Escape returns to the print dialog trigger.
    view.simulate_keystrokes("escape");
    draw(&mut view);
    view.update(|w, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.preview_expanded() && s.trigger("Enlarge preview", cx).is_focused(w));
    });
}
