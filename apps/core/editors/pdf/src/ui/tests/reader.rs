use super::*;

#[gpui::test]
fn pdf_and_word_start_with_closed_sidebars(cx: &mut TestAppContext) {
    cx.update(::ui::init);
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let editor =
            cx.new(|cx| Editor::with_test_document_and_preferences(Preferences::default(), w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("nav-grid").is_none());
    assert!(view.debug_bounds("close-panel").is_none());

    view.update(|w, cx| {
        handle.unwrap().update(cx, |editor, cx| {
            editor.dispatch(Command::New(crate::FileFormat::Docs), w, cx);
        });
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("word-canvas").is_some());
    assert!(view.debug_bounds("word-navigation-list").is_none());
    assert!(view.debug_bounds("word-inspector-scroll").is_none());
}

#[gpui::test]
fn pdf_sidebars_resize_from_their_dividers(cx: &mut TestAppContext) {
    cx.update(::ui::init);
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let editor = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let editor = handle.unwrap();
    let canvas =
        |view: &mut VisualTestContext| view.update(|_, cx| editor.read(cx).canvas_scroll.bounds());
    let drag = |view: &mut VisualTestContext, divider, x| {
        let from = view.debug_bounds(divider).unwrap().center();
        let to = point(px(x), from.y);
        let modifiers = Modifiers::default();
        view.simulate_mouse_down(from, MouseButton::Left, modifiers);
        view.simulate_mouse_move(
            point((from.x + to.x) / 2., from.y),
            MouseButton::Left,
            modifiers,
        );
        draw(view);
        view.simulate_mouse_move(to, MouseButton::Left, modifiers);
        draw(view);
        view.simulate_mouse_up(to, MouseButton::Left, modifiers);
        draw(view);
    };

    draw(&mut view);
    let dock = view.debug_bounds("page-toolbar").unwrap();
    assert!(dock.contains(&view.debug_bounds("page-total").unwrap().center()));
    assert!(view.debug_bounds("nav-grid").unwrap().bottom() <= dock.top());
    let initial_right = canvas(&mut view).right();
    drag(&mut view, "pdf-navigation-divider", 360.);
    assert_eq!(canvas(&mut view).left(), px(360.));
    assert_eq!(canvas(&mut view).right(), initial_right);
    drag(&mut view, "pdf-inspector-divider", 720.);
    assert_eq!(canvas(&mut view).left(), px(360.));
    assert_eq!(canvas(&mut view).right(), px(720.));

    let strip = view.debug_bounds("document-strip").unwrap();
    assert_eq!(strip.left(), canvas(&mut view).left());
    assert_eq!(strip.right(), canvas(&mut view).right());
    assert_eq!(
        strip.top(),
        px(::ui::chrome::TITLEBAR_HEIGHT + ::ui::chrome::TOOLBAR_HEIGHT)
    );
    view.simulate_resize(size(px(728.), px(760.)));
    draw(&mut view);
    assert_eq!(canvas(&mut view).size.width, px(260.));
    view.simulate_resize(size(px(390.), px(740.)));
    draw(&mut view);
    assert!(view.debug_bounds("pdf-navigation-divider").is_none());
    let dock = view.debug_bounds("page-toolbar").unwrap();
    assert!(dock.contains(&view.debug_bounds("page-total").unwrap().center()));
    assert!(view.debug_bounds("pdf-inspector-divider").is_none());
    view.simulate_resize(size(px(1100.), px(760.)));
    draw(&mut view);
    view.executor().advance_clock(Duration::from_millis(200));
    draw(&mut view);
    assert_eq!(canvas(&mut view).left(), px(360.));
    assert_eq!(canvas(&mut view).right(), px(720.));
}

#[gpui::test]
fn all_tools_stays_in_place_when_switching_from_word_to_pdf(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1200.), px(760.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(crate::FileFormat::Docs), w, cx);
            e.dispatch(
                Command::Word(crate::word::Action::Panel(crate::word::DocsPanel::Tools)),
                w,
                cx,
            );
        });
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let word_close = view.debug_bounds("word-panel-close").unwrap();
    let pdf = view.debug_bounds("pdf-document-1").unwrap();
    view.simulate_click(pdf.center(), Modifiers::default());
    draw(&mut view);
    let first = view.debug_bounds("close-panel").unwrap();
    assert_eq!(
        view.debug_bounds("Organize").unwrap().top()
            - view.debug_bounds("Fill & sign").unwrap().bottom(),
        px(16.)
    );
    let top = view.debug_bounds("document-strip").unwrap().top();
    let bottom = view.debug_bounds("page-toolbar").unwrap().top();
    view.update(|w, cx| {
        let editor = editor.read(cx);
        let viewport = w.viewport_size();
        let left = editor.canvas_scroll.bounds().right();
        let inspector =
            gpui::Bounds::new(point(left, top), size(viewport.width - left, bottom - top));
        let background = editor.colors().bg;
        assert!(
            w.rendered_scene().quads.iter().any(|quad| {
                quad.bounds == inspector.scale(w.scale_factor())
                    && quad.background.as_solid() == Some(background.into())
            }),
            "the PDF inspector should be fully opaque on its first frame"
        );
    });
    view.executor().advance_clock(Duration::from_millis(200));
    draw(&mut view);
    assert_eq!(first, view.debug_bounds("close-panel").unwrap());
    assert_eq!(first, word_close);

    // Navigating within the same PDF still slides in each direction.
    for panel in [crate::Panel::Edit, crate::Panel::Tools] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::TogglePanel(panel), w, cx));
        });
        draw(&mut view);
        let x = view.debug_bounds("close-panel").unwrap().left();
        if panel == crate::Panel::Edit {
            assert!(x > first.left());
        } else {
            assert!(x < first.left());
        }
        view.executor().advance_clock(Duration::from_millis(200));
        draw(&mut view);
        assert_eq!(view.debug_bounds("close-panel").unwrap(), first);
    }
}

#[gpui::test]
fn compact_drawers_slide_in_and_out(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let width = px(320.);
    let window = cx.open_window(size(width, px(640.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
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

    view.dispatch_action(crate::ToggleFocusMode);
    draw(&mut view);
    advance(&mut view, 45);
    let right = view.debug_bounds("right-drawer").unwrap();
    assert!(right.left() < width && right.right() > width);
    advance(&mut view, 200);
    assert!(view.debug_bounds("right-drawer").is_none());
    view.dispatch_action(crate::ToggleFocusMode);
    draw(&mut view);
    advance(&mut view, 45);
    let right = view.debug_bounds("right-drawer").unwrap();
    assert!(right.left() < width && right.right() > width);
    advance(&mut view, 200);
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
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
        for id in ["left", "more-tools", "search", "tools"] {
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(bounds.left() >= previous_right, "{id} overlaps at {width}");
            assert!(bounds.right() <= px(width), "{id} clips at {width}");
            previous_right = bounds.right();
        }
        let canvas = view.update(|_, cx| editor.read(cx).canvas_scroll.bounds());
        assert!(canvas.left() >= px(0.) && canvas.right() <= px(width));
        if crate::ui::compact_workspace(width) {
            assert_eq!(canvas.size.width, px(width));
        }
        let toolbar = view.debug_bounds("page-toolbar").unwrap();
        assert_eq!(toolbar.left(), px(0.));
        assert_eq!(toolbar.size, size(px(width), px(30.)));
        assert_eq!(toolbar.bottom(), px(height));
        assert_eq!(toolbar.top(), canvas.bottom());
        assert!(view.debug_bounds("page-toolbar-auto-hide").is_none());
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

    view.simulate_resize(size(px(390.), px(740.)));
    click(&mut view, "left");
    click(&mut view, "tools");
    let row = view.debug_bounds("bottom-panels").unwrap();
    let canvas = view.update(|_, cx| editor.read(cx).canvas_scroll.bounds());
    assert_eq!(row.top(), canvas.bottom());
    assert_eq!(
        row.bottom(),
        view.debug_bounds("page-toolbar").unwrap().top()
    );
    let pages = view.debug_bounds("Pages").unwrap();
    let tools = view.debug_bounds("close-panel").unwrap();
    assert!(pages.right() <= tools.left());
    assert!(row.contains(&pages.center()) && row.contains(&tools.center()));
    click(&mut view, "tools");
    assert!(view.debug_bounds("nav-page-0").is_some());
    click(&mut view, "left");
    assert!(view.debug_bounds("bottom-panels").is_none());

    view.simulate_resize(size(px(320.), px(640.)));
    click(&mut view, "left");
    click(&mut view, "nav-page-1");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.page(), 1);
        assert!(!editor.compact_drawers.navigation());
    });
    click(&mut view, "next");
    click(&mut view, "more-tools");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.page(), 2);
        assert_eq!(editor.tool, crate::Tool::Pan);
        assert!(!editor.compact_drawers.inspector());
        assert!(editor.dialog.is_none());
    });
    click(&mut view, "zoom");
    assert!(view.debug_bounds("menu-panel").is_some());
    assert!(view.debug_bounds("dialog-backdrop").is_none());
    view.simulate_keystrokes("down down enter");
    draw(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(
            editor
                .workspace
                .primary
                .tabs
                .get(&editor.pdf_active().unwrap())
                .unwrap()
                .zoom,
            crate::Zoom::Width
        );
        assert_eq!(editor.canvas_scroll.max_offset().x, px(0.));
    });
    click(&mut view, "search");
    view.update(|w, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.panel, Some(crate::Panel::Search));
        assert!(editor.compact_drawers.inspector());
        assert!(editor.find_ui.search.focus_handle(cx).is_focused(w));
    });
    click(&mut view, "tools");
    view.update(|_, cx| assert!(!editor.read(cx).compact_drawers.inspector()));
    view.dispatch_action(crate::Organize);
    draw(&mut view);
    assert!(view.debug_bounds("grid-page-0").is_some());
    click(&mut view, "left");
    assert!(view.debug_bounds("g-close").unwrap().right() <= px(320.));
    click(&mut view, "g-close");
    assert!(view.debug_bounds("page-toolbar").is_some());

    view.dispatch_action(crate::NewFile);
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let dialog = view.debug_bounds("dialog-card").unwrap();
    assert!(dialog.left() >= px(12.) && dialog.right() <= px(308.));
    assert!(view.debug_bounds("accept").unwrap().right() <= dialog.right());
    view.simulate_keystrokes("escape");
    click(&mut view, "home");
    for id in ["open-file", "new", "merge"] {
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
            let pdf = editor
                .workspace
                .primary
                .session
                .create_blank(300., 400., 1000)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Long document.pdf", pdf)
                .unwrap();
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
    assert!(
        alignment.right() <= view.debug_bounds("zoom").unwrap().left()
            && view.debug_bounds("zoom").unwrap().right() <= toolbar.right()
    );
}

#[gpui::test]
fn page_number_edits_in_place_and_tracks_navigation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let original = view.update(|_, cx| editor.read(cx).pdf_active().unwrap());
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

    check(&mut view, 1, "1", false);
    assert!(view.debug_bounds("page-increase").is_none());
    assert!(view.debug_bounds("page-decrease").is_none());
    click(&mut view, "next");
    check(&mut view, 2, "2", false);
    click(&mut view, "prev");
    check(&mut view, 1, "1", false);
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
    view.simulate_keystrokes("enter");
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_keystrokes("1 2 enter");
    check(&mut view, 1, "1", false);
    click(&mut view, "jump");
    view.simulate_keystrokes("1 2 enter");
    check(&mut view, 12, "12", false);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Switch(original), w, cx)));
    check(&mut view, 3, "3", false);
}

#[gpui::test]
fn page_scrollbars_end_above_the_docked_toolbar(cx: &mut TestAppContext) {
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
    let scroll = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        editor.read(cx).canvas_scroll.clone()
    });
    let toolbar = view.debug_bounds("page-toolbar").unwrap();
    assert_eq!(scroll.max_offset(), Point::default());
    assert_eq!(toolbar.top(), scroll.bounds().bottom());
    assert_eq!(toolbar.bottom(), px(700.));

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
    let vertical_track = point(viewport.right() - px(6.), viewport.bottom() - px(4.));
    let start = scroll.offset();
    view.simulate_click(vertical_track, modifiers);
    assert_eq!(scroll.offset(), start, "the hidden track ignores clicks");
    view.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-30.))),
        modifiers,
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    let scrolled = scroll.offset();
    assert!(scrolled.y < start.y);
    view.simulate_click(vertical_track, modifiers);
    assert!(
        scroll.offset().y < scrolled.y,
        "scrolling reveals the track"
    );
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), toolbar);

    // Keep the same point on the page at the top of the viewport when zooming.
    scroll.set_offset(point(px(0.), px(-120.)));
    let reading_point = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            f32::from(viewport.top() - e.page_bounds.get().top()) / e.scale
        })
    };
    let before = reading_point(&mut view);
    command(&mut view, Command::Zoom(2.));
    assert!((reading_point(&mut view) - before).abs() < 1.);
    assert!(scroll.max_offset().x > px(0.));
    assert!(scroll.max_offset().y > px(0.));
    let zoomed_y = scroll.offset().y;
    view.simulate_click(
        point(viewport.right() - px(28.), viewport.bottom() - px(6.)),
        modifiers,
    );
    assert!(scroll.offset().x < px(0.));
    assert_eq!(scroll.offset().y, zoomed_y);

    assert!(view.debug_bounds("page-toolbar-grip").is_none());
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), toolbar);
    let next = view.debug_bounds("next").unwrap().center();
    view.simulate_click(next, modifiers);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).page(), 1);
        assert!(editor.read(cx).gesture.is_none());
    });
    assert_eq!(view.debug_bounds("page-toolbar").unwrap(), toolbar);
}

#[gpui::test]
fn thumbnail_hover_and_keyboard_focus_follow_the_paper(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(640.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
            let mut paths = super::super::test_support::painted(w)
                .map(|(p, _)| p)
                .filter(|p| {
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
    let palettes = crate::preferences::theme::default_palettes(Some(crate::FileFormat::Pdf));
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
            let colors = if dark { palettes.dark } else { palettes.light }.colors(dark);
            view.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    e.prefs.follow_system = false;
                    e.prefs.dark = dark;
                    e.apply_appearance(w, cx);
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
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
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
fn status_bar_zoom_slider_tracks_and_adjusts_docs_and_pdf(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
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
    for docs in [false, true] {
        if docs {
            view.dispatch_action(crate::NewDocument);
        }
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Actual, w, cx));
        });
        draw(&mut view);
        let slider_value = |view: &mut VisualTestContext| {
            view.update(|_, cx| editor.read(cx).zoom_slider.read(cx).value().end())
        };
        assert_eq!(slider_value(&mut view), 100.);
        let minus = view
            .debug_bounds(if docs { "word-out" } else { "out" })
            .unwrap();
        let slider = view.debug_bounds("zoom-slider").unwrap();
        let plus = view
            .debug_bounds(if docs { "word-in" } else { "in" })
            .unwrap();
        let alignment = view.debug_bounds("canvas-alignment").unwrap();
        let percent = view.debug_bounds("zoom").unwrap();
        assert!(alignment.right() <= minus.left());
        assert!(minus.right() <= slider.left() && slider.right() <= plus.left());
        assert!(plus.right() <= percent.left());

        view.simulate_click(
            point(slider.right() - px(14.), slider.center().y),
            Modifiers::default(),
        );
        draw(&mut view);
        let value = slider_value(&mut view);
        assert!(value > 100.);
        assert_eq!(
            view.update(|_, cx| editor.read(cx).zoom_target()),
            value / 100.
        );
        view.simulate_keystrokes("left left");
        draw(&mut view);
        assert_eq!(slider_value(&mut view), value - 2.);

        view.simulate_click(plus.center(), Modifiers::default());
        draw(&mut view);
        assert!((slider_value(&mut view) - (value - 2.) * 1.2).abs() <= 0.5);
    }
    view.simulate_resize(size(px(320.), px(700.)));
    draw(&mut view);
    assert!(view.debug_bounds("zoom-slider").is_none());
    assert!(view.debug_bounds("zoom").is_some());
}

#[gpui::test]
fn zoom_popup_validates_applies_and_dismisses_in_both_toolbar_layouts(cx: &mut TestAppContext) {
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
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let button = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(button.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    click(&mut view, "zoom");
    let popup = view.debug_bounds("zoom-input").unwrap();
    assert!(popup.bottom() <= view.debug_bounds("zoom").unwrap().top());
    assert!(view.debug_bounds("dialog-backdrop").is_none());
    let initial = view.update(|_, cx| editor.read(cx).scale);
    view.simulate_keystrokes("6 0 1 enter");
    draw(&mut view);
    assert_eq!(view.update(|_, cx| editor.read(cx).scale), initial);
    assert!(view.debug_bounds("zoom-input").is_some());
    view.simulate_keystrokes("1 2 5 enter");
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_none());
    assert_eq!(view.update(|_, cx| editor.read(cx).scale), 1.25);

    for (width, trigger) in [(1050., "page-view"), (320., "zoom")] {
        view.simulate_resize(size(px(width), px(700.)));
        draw(&mut view);
        click(&mut view, trigger);
        assert!(view.debug_bounds("menu-panel").is_some());
        view.simulate_keystrokes("down down down down down down enter");
        draw(&mut view);
        assert!(view.debug_bounds("menu-panel").is_none());
        let popup = view.debug_bounds("zoom-input").unwrap();
        assert!(popup.left() >= px(0.) && popup.right() <= px(width));
        view.simulate_keystrokes("1 5 0");
        click(&mut view, "apply-zoom");
        assert_eq!(view.update(|_, cx| editor.read(cx).scale), 1.5);
        assert!(view.debug_bounds("zoom-input").is_none());
    }
    for (keys, expected) in [
        ("down down down down down enter", crate::Zoom::Scale(1.)),
        ("down down down down enter", crate::Zoom::Scale(1.2)),
        ("down down down enter", crate::Zoom::Scale(1.)),
        ("down enter", crate::Zoom::Fit),
    ] {
        click(&mut view, "zoom");
        view.simulate_keystrokes(keys);
        draw(&mut view);
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert_eq!(
                editor
                    .workspace
                    .primary
                    .tabs
                    .get(&editor.pdf_active().unwrap())
                    .unwrap()
                    .zoom,
                expected
            );
        });
    }
    click(&mut view, "zoom");
    // Focus mode is the final item in Page view.
    view.simulate_keystrokes("up enter");
    draw(&mut view);
    assert!(view.update(|_, cx| editor.read(cx).focus_mode().is_some()));
    click(&mut view, "zoom");
    view.simulate_mouse_move(point(px(100.), px(200.)), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_secs(3));
    draw(&mut view);
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_keystrokes("down down down down down down enter");
    draw(&mut view);
    view.executor().advance_clock(Duration::from_secs(3));
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_none());
    assert!(view.update(|_, cx| editor.read(cx).focus_mode().is_some()));
    view.dispatch_action(crate::ToggleFocusMode);
    view.simulate_resize(size(px(1050.), px(700.)));
    draw(&mut view);
    let before = view.update(|_, cx| editor.read(cx).scale);
    click(&mut view, "zoom");
    view.simulate_keystrokes("2 0 0 escape");
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_none());
    assert_eq!(view.update(|_, cx| editor.read(cx).scale), before);
    click(&mut view, "zoom");
    view.simulate_click(point(px(8.), px(80.)), Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_none());
}

#[gpui::test]
fn zoom_buttons_animate_and_accumulate_steps_in_both_page_layouts(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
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
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert!((f32::from(e.page_bounds.get().size.width) - 612. * e.scale).abs() < 1.);
            e.scale
        })
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let button = view.debug_bounds(id).unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        advance(view, 0)
    };
    for continuous in [false, true] {
        if continuous {
            view.dispatch_action(crate::ToggleContinuous);
        }
        let start = advance(&mut view, 0);
        assert_eq!(click(&mut view, "in"), start);
        let middle = advance(&mut view, 50);
        assert!(middle > start && middle < start * 1.2);
        assert_eq!(click(&mut view, "in"), middle);
        let end = advance(&mut view, 500);
        assert!((end - start * 1.2 * 1.2).abs() < 0.0001);
        assert_eq!(click(&mut view, "out"), end);
        let middle = advance(&mut view, 50);
        assert!(middle < end && middle > start * 1.2);
        assert!((advance(&mut view, 500) - start * 1.2).abs() < 0.0001);
    }
    view.update(|_, cx| cx.set_reduce_motion(true));
    let start = advance(&mut view, 0);
    assert!((click(&mut view, "out") - start / 1.2).abs() < 0.0001);
}

#[gpui::test]
fn pdf_document_info_edits_metadata_inline(cx: &mut TestAppContext) {
    cx.update(::ui::init);
    let mut handle = None;
    let window = cx.open_window(size(px(926.), px(780.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        w.activate_window();
        editor.update(cx, |e, cx| {
            e.dispatch(Command::TogglePanel(crate::Panel::Properties), w, cx);
        });
    });
    let click = |view: &mut VisualTestContext, id| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let at = view.debug_bounds(id).unwrap().center();
        view.simulate_click(at, Modifiers::default());
    };

    click(&mut view, "Edit title");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert!(
            e.metadata_input
                .as_ref()
                .unwrap()
                .field
                .focus_handle(cx)
                .is_focused(w)
        );
    });
    view.simulate_input("Discard this title");
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.metadata_input.is_none());
        assert_eq!(e.panel, Some(crate::Panel::Properties));
        assert!(!e.doc().unwrap().dirty);
    });

    click(&mut view, "Edit title");
    view.simulate_input("  Field notes  ");
    view.simulate_keystrokes("enter");
    click(&mut view, "Edit author");
    view.simulate_input("Discard this author");
    click(&mut view, "Cancel author edit");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let doc = e.doc().unwrap();
        assert!(e.metadata_input.is_none());
        assert_eq!(doc.info_value("Title").as_deref(), Some("Field notes"));
        assert_eq!(doc.info_value("Author"), None);
        assert_eq!(doc.undo_depth(), 1);
    });

    click(&mut view, "Edit author");
    view.simulate_input("Zoë Reyes");
    click(&mut view, "Apply author");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let doc = e.doc().unwrap();
        assert_eq!(doc.info_value("Author").as_deref(), Some("Zoë Reyes"));
        let bytes = e.workspace.primary.session.save_bytes(doc.id).unwrap();
        let mut reopened = crate::document::session();
        let id = reopened.open_new("Saved.pdf", bytes).unwrap();
        let doc = reopened.get(id).unwrap();
        assert_eq!(doc.info_value("Title").as_deref(), Some("Field notes"));
        assert_eq!(doc.info_value("Author").as_deref(), Some("Zoë Reyes"));
    });

    click(&mut view, "Edit author");
    view.simulate_keystrokes("backspace enter");
    view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        assert_eq!(doc.info_value("Author"), None);
        assert_eq!(doc.undo_depth(), 3);
    });
}

#[gpui::test]
fn pdf_sections_remember_each_open_documents_layout(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(926.), px(780.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let show_properties = |e: &mut Editor, w: &mut gpui::Window, cx: &mut gpui::Context<Editor>| {
        if e.panel != Some(crate::Panel::Properties) {
            e.dispatch(Command::TogglePanel(crate::Panel::Properties), w, cx);
        }
    };
    let first = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            show_properties(e, w, cx);
            e.pdf_active().unwrap()
        })
    });
    draw(&mut view);
    assert!(view.debug_bounds("Edit title").is_some());
    let header = view.debug_bounds("pdf-metadata").unwrap();
    view.simulate_click(header.center(), Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("Edit title").is_none());
    assert_eq!(
        view.debug_bounds("pdf-security").unwrap().top()
            - view.debug_bounds("pdf-metadata").unwrap().bottom(),
        px(16.)
    );
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(612., 792., 1)
                .unwrap();
            let other = e
                .workspace
                .primary
                .session
                .open_new("Another.pdf", bytes)
                .unwrap();
            e.switch(Some(other), cx);
            show_properties(e, w, cx);
        })
    });
    draw(&mut view);
    assert!(view.debug_bounds("Edit title").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.switch(Some(first), cx);
            show_properties(e, w, cx);
        })
    });
    draw(&mut view);
    assert!(view.debug_bounds("Edit title").is_none());
    let header = view.debug_bounds("pdf-metadata").unwrap();
    view.simulate_click(header.center(), Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("Edit title").is_some());
}

#[gpui::test]
fn pdf_pages_and_bookmarks_keep_same_layout_without_sliding(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(640.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        draw(view);
    };
    draw(&mut view);

    let tabs_pages = view.debug_bounds("pdf-navigator-tabs").unwrap();
    assert!(view.debug_bounds("nav-page-0").is_some());

    let bookmarks_btn = view.debug_bounds("Bookmarks").unwrap().center();
    view.simulate_click(bookmarks_btn, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("add-bm").is_some());
    assert_eq!(view.debug_bounds("pdf-navigator-tabs").unwrap(), tabs_pages);
    advance(&mut view, 50);
    assert_eq!(view.debug_bounds("pdf-navigator-tabs").unwrap(), tabs_pages);
    advance(&mut view, 250);
    assert_eq!(view.debug_bounds("pdf-navigator-tabs").unwrap(), tabs_pages);

    let pages_btn = view.debug_bounds("Pages").unwrap().center();
    view.simulate_click(pages_btn, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("nav-page-0").is_some());
    assert_eq!(view.debug_bounds("pdf-navigator-tabs").unwrap(), tabs_pages);
}
