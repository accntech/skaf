use super::*;
use crate::{FileFormat, Form, word::Action};
use skaf_docs::doc::StoryRef;

#[gpui::test]
fn word_tab_edits_unicode_and_keeps_mixed_tabs_separate(cx: &mut TestAppContext) {
    exercise_word_input(cx, 1300., 848., false);
}

#[gpui::test]
fn word_input_dark(cx: &mut TestAppContext) {
    exercise_word_input(cx, 1300., 848., true);
}

#[gpui::test]
fn word_input_compact_light(cx: &mut TestAppContext) {
    exercise_word_input(cx, 390., 740., false);
}

#[gpui::test]
fn word_input_compact_dark(cx: &mut TestAppContext) {
    exercise_word_input(cx, 390., 740., true);
}

fn exercise_word_input(cx: &mut TestAppContext, width: f32, height: f32, dark: bool) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(width), px(height)), |w, cx| {
        let e = cx.new(|cx| {
            Editor::new(
                vec![],
                Preferences {
                    follow_system: false,
                    dark,
                    ..Default::default()
                },
                w,
                cx,
            )
        });
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, cmd| {
        v.update(|w, cx| e.update(cx, |editor, cx| editor.dispatch(cmd, w, cx)))
    };
    draw(&mut v);
    assert!(v.debug_bounds("word-paper").is_some());
    for target in ["word-pages", "word-inspector", "word-save", "word-in"] {
        let bounds = v.debug_bounds(target).unwrap();
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(width) && bounds.bottom() <= px(height),
            "{target} outside {width} × {height}"
        );
    }
    v.simulate_input("Résumé Ω 42");
    draw(&mut v);
    let id = v.update(|_, cx| {
        let editor = e.read(cx);
        let t = editor.word().unwrap();
        assert_eq!(t.session.doc.plain_text(StoryRef::Body), "Résumé Ω 42");
        assert!(t.session.dirty);
        editor.words.active.unwrap()
    });
    dispatch(&mut v, Command::SelectAll);
    dispatch(&mut v, Command::Word(Action::Run("format.bold")));
    draw(&mut v);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx).word().unwrap().session.doc.body[0]
                .as_para()
                .unwrap()
                .runs[0]
                .props
                .bold,
            Some(true)
        )
    });
    dispatch(&mut v, Command::Undo);
    dispatch(&mut v, Command::Redo);
    dispatch(&mut v, Command::New(FileFormat::Pdf));
    dispatch(&mut v, Command::Accept);
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.doc().is_some() && editor.word().is_none());
    });
    dispatch(&mut v, Command::Word(Action::Switch(id)));
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert_eq!(editor.session.docs().len(), 1);
        assert_eq!(
            editor.word().unwrap().session.selected_text(),
            "Résumé Ω 42"
        );
    });
    // The PDF commands are still registered globally. They must not act on
    // the document behind the active Word tab, even at compact widths.
    v.dispatch_action(crate::Organize);
    v.dispatch_action(crate::PrintFile);
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(!editor.grid && editor.dialog.is_none());
        assert_eq!(editor.words.active, Some(id));
        assert_eq!(
            editor.word().unwrap().session.selected_text(),
            "Résumé Ω 42"
        );
    });
    // Use the actual painted paper and real pointer events at 75% and 150%.
    for scale in [1.0, 2.0] {
        dispatch(&mut v, Command::Actual);
        draw(&mut v);
        dispatch(&mut v, Command::Zoom(scale * 0.75));
        draw(&mut v);
        let origin = v.debug_bounds("word-paper").unwrap().origin;
        let (start, end) = v.update(|_, cx| {
            e.update(cx, |editor, _| {
                let session = &mut editor.words.tabs.get_mut(&id).unwrap().session;
                let layout = session.layout();
                let at = |pos| {
                    let k = layout.caret_on(pos, 0).unwrap();
                    origin + point(px(k.x * scale), px((k.top + k.height * 0.5) * scale))
                };
                (at(&session.sel.anchor), at(&session.sel.focus))
            })
        });
        assert_ne!(start, end);
        for position in [start, end] {
            assert!(
                position.x >= px(0.)
                    && position.x < px(width)
                    && position.y >= px(0.)
                    && position.y < px(height),
                "selection outside {width} × {height} at {scale} ({position:?})"
            );
        }
        v.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        draw(&mut v);
        v.update(|_, cx| {
            assert_eq!(
                e.read(cx).word().unwrap().session.selected_text(),
                "Résumé Ω 42"
            )
        });
    }
    for action in ["copy", "cut", "paste"] {
        dispatch(&mut v, Command::Word(Action::Clipboard(action)));
        draw(&mut v);
        let expected = if action == "cut" {
            ""
        } else {
            "Résumé Ω 42"
        };
        v.update(|_, cx| {
            assert_eq!(
                e.read(cx)
                    .word()
                    .unwrap()
                    .session
                    .doc
                    .plain_text(StoryRef::Body)
                    .trim_end(),
                expected
            )
        });
    }
    dispatch(&mut v, Command::SelectAll);
    draw(&mut v);
    // Send the same UTF-16 callbacks used by the platform text service through
    // the tab-scoped input client, including updates to an active composition.
    let mut client = v.update(|w, cx| Editor::test_word_input(e.clone(), w, cx));
    client.replace_and_mark_text_in_range(None, "に", Some(1..1));
    assert_eq!(client.marked_text_range(), Some(0..1));
    client.replace_and_mark_text_in_range(Some(0..1), "日本", Some(2..2));
    draw(&mut v);
    assert_eq!(client.selected_text_range(false).unwrap().range, 2..2);
    assert_eq!(
        client.text_for_range(0..2, &mut None).as_deref(),
        Some("日本")
    );
    let caret = client.bounds_for_range(0..0).unwrap();
    let paper = v.debug_bounds("word-paper").unwrap();
    assert!(paper.contains(&caret.center()));
    assert!(
        caret.origin.x < paper.left() + px(155.),
        "IME candidate anchor must use the start of the selection: {caret:?}"
    );
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert_eq!(client.marked_text_range(), None);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx).word().unwrap().session.selected_text(),
            "Résumé Ω 42"
        )
    });
    client.replace_and_mark_text_in_range(None, "に", Some(1..1));
    client.replace_text_in_range(None, "日本語");
    assert_eq!(client.marked_text_range(), None);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .trim_end(),
            "日本語"
        )
    });
    v.dispatch_action(crate::PreviousTab);
    draw(&mut v);
    client.replace_text_in_range(None, "late input");
    v.dispatch_action(crate::NextTab);
    draw(&mut v);
    client.replace_text_in_range(None, "late input");
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .trim_end(),
            "日本語"
        )
    });
    dispatch(&mut v, Command::Quit);
    draw(&mut v);
    v.update(|_, cx| {
        assert!(matches!(
            e.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::Close(crate::ClosePlan::Quit))
        ))
    });
    dispatch(&mut v, Command::Dismiss);
    dispatch(&mut v, Command::Word(Action::Close(id)));
    dispatch(&mut v, Command::Discard);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.words.tabs.is_empty() && editor.doc().is_some());
    });
}

#[gpui::test]
fn word_sidebars_slide_on_desktop_and_over_compact_pages(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |view: &mut VisualTestContext, id| {
        let position = view.debug_bounds(id).unwrap().center();
        view.simulate_click(position, Modifiers::default());
        advance(view, 0);
    };
    let canvas = |view: &mut VisualTestContext| view.debug_bounds("word-canvas").unwrap();
    advance(&mut view, 0);
    let initial = canvas(&mut view);
    click(&mut view, "word-pages");
    advance(&mut view, 45);
    let midway = canvas(&mut view);
    assert!(midway.left() > px(0.) && midway.left() < initial.left());
    advance(&mut view, 200);
    assert_eq!(canvas(&mut view).left(), px(0.));
    click(&mut view, "word-inspector");
    advance(&mut view, 45);
    let midway = canvas(&mut view);
    assert!(midway.right() > initial.right() && midway.right() < px(1100.));
    advance(&mut view, 200);
    assert_eq!(canvas(&mut view).right(), px(1100.));

    view.simulate_resize(size(px(390.), px(740.)));
    advance(&mut view, 0);
    let compact = canvas(&mut view);
    click(&mut view, "word-pages");
    advance(&mut view, 45);
    let left = view.debug_bounds("left-drawer").unwrap();
    assert!(left.left() < px(0.) && left.right() > px(0.));
    advance(&mut view, 200);
    assert_eq!(view.debug_bounds("left-drawer").unwrap().left(), px(0.));
    click(&mut view, "word-inspector");
    advance(&mut view, 45);
    let right = view.debug_bounds("right-drawer").unwrap();
    assert!(right.left() < px(390.) && right.right() > px(390.));
    assert_eq!(canvas(&mut view), compact);
    advance(&mut view, 200);
    assert!(view.debug_bounds("left-drawer").is_none());
    assert_eq!(view.debug_bounds("right-drawer").unwrap().right(), px(390.));
    assert!(view.debug_bounds("word-panel-format").is_some());
    assert!(view.debug_bounds("word-panel-styles").is_none());
    view.update(|_, cx| cx.set_reduce_motion(true));
    click(&mut view, "word-inspector");
    assert!(view.debug_bounds("right-drawer").is_none());
}

fn three_page_doc(
    cx: &mut TestAppContext,
    zoom: crate::reading::DefaultZoom,
) -> (gpui::Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.zoom = zoom;
        let e = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        e.update(cx, |e, cx| {
            let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
            for text in ["First", "Second", "Third"] {
                if text != "First" {
                    session
                        .run("insert.pageBreak", &serde_json::json!({}))
                        .unwrap();
                }
                session
                    .run("text.insert", &serde_json::json!({"text": text}))
                    .unwrap();
            }
            e.add_word(Default::default(), session.doc, w, cx);
        });
        editor = Some(e.clone());
        Root::new(e, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

#[gpui::test]
fn docs_thumbnail_hover_frames_the_paper_without_filling_the_row(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let row = view.debug_bounds("word-page-0").unwrap();
    view.simulate_mouse_move(row.center(), None, Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        let colors = editor.read(cx).colors();
        let center = row.center().scale(w.scale_factor());
        let surface = |color: gpui::Rgba| {
            crate::ui::test_support::painted(w)
                .map(|(paint, _)| paint)
                .find(|p| p.bounds.contains(&center) && p.color.as_solid() == Some(color.into()))
                .map(|p| p.bounds)
        };
        let selection = surface(colors.accent).unwrap();
        let hover = surface(colors.tint).unwrap();
        assert_eq!(hover.inset(px(4.).scale(w.scale_factor())), selection);
        assert!(surface(colors.hover).is_none());
    });
}

#[gpui::test]
fn docs_sidebar_scrolls_the_canvas_to_the_selected_page(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let advance = |v: &mut VisualTestContext, ms| {
        v.background_executor
            .advance_clock(Duration::from_millis(ms));
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id| {
        let position = v.debug_bounds(id).unwrap().center();
        v.simulate_click(position, Modifiers::default());
        advance(v, 0);
    };
    let page =
        |v: &mut VisualTestContext| v.update(|_, cx| editor.read(cx).word().unwrap().view.page);
    advance(&mut view, 0);
    let first = view.debug_bounds("word-paper").unwrap();
    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "word-page-2");
    advance(&mut view, 60);
    assert_eq!(page(&mut view), 2);
    let moving = view.debug_bounds("word-paper-0").unwrap();
    assert!(moving.top() < first.top() && moving.bottom() > first.top());

    // Retarget from the current position, even before the first jump settles.
    click(&mut view, "word-page-0");
    assert_eq!(view.debug_bounds("word-paper").unwrap(), moving);
    advance(&mut view, 300);
    assert_eq!(view.debug_bounds("word-paper").unwrap(), first);
    click(&mut view, "word-page-2");
    advance(&mut view, 300);
    assert_eq!(page(&mut view), 2);
    assert!(view.debug_bounds("word-paper-0").is_none());
    assert_eq!(view.debug_bounds("word-paper").unwrap().top(), first.top());

    // A wheel gesture takes over before the return trip reaches page two.
    click(&mut view, "word-page-0");
    advance(&mut view, 60);
    let third = view.debug_bounds("word-paper-2").unwrap();
    let position = view.debug_bounds("word-canvas").unwrap().center();
    view.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-40.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    advance(&mut view, 300);
    assert_eq!(page(&mut view), 2);
    assert!(view.debug_bounds("word-paper").unwrap().top() < third.top());
}

#[gpui::test]
fn docs_zoom_buttons_animate_and_accumulate_in_both_layouts(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|_, cx| cx.set_reduce_motion(false));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        let percent = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.read(cx).word().unwrap().zoom_percent()
        });
        let paper = view.debug_bounds("word-paper").unwrap();
        assert!((f32::from(paper.size.width) - 612. * percent / 75.).abs() < 1.);
        percent
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let button = view.debug_bounds(id).unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        advance(view, 0)
    };
    for toggle in [false, true] {
        if toggle {
            view.dispatch_action(crate::ToggleContinuous);
        }
        let start = advance(&mut view, 0);
        assert_eq!(click(&mut view, "word-in"), start);
        let middle = advance(&mut view, 50);
        assert!(middle > start && middle < start * 1.2);
        assert_eq!(click(&mut view, "word-in"), middle);
        let end = advance(&mut view, 500);
        assert!((end - start * 1.44).abs() < 0.001);
        assert_eq!(click(&mut view, "word-out"), end);
        let middle = advance(&mut view, 50);
        assert!(middle < end && middle > start * 1.2);
        assert!((advance(&mut view, 500) - start * 1.2).abs() < 0.001);
    }
    view.update(|_, cx| cx.set_reduce_motion(true));
    let before = advance(&mut view, 0);
    assert!((click(&mut view, "word-out") - before / 1.2).abs() < 0.001);
}

#[gpui::test]
fn docs_zoom_percentage_and_page_view_menu_work_at_both_widths(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::ActualSize);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        draw(v);
    };
    let percent = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.read(cx).word().unwrap().zoom_percent().round())
    };
    draw(&mut view);
    click(&mut view, "zoom");
    assert!(view.debug_bounds("zoom-input").is_some());
    view.simulate_keystrokes("6 0 1 enter");
    draw(&mut view);
    assert_eq!(percent(&mut view), 100.);
    assert!(view.debug_bounds("zoom-input").is_some());
    view.simulate_keystrokes("1 2 5 enter");
    draw(&mut view);
    assert_eq!(percent(&mut view), 125.);
    assert!(view.debug_bounds("zoom-input").is_none());
    click(&mut view, "zoom");
    view.simulate_keystrokes("2 0 0 escape");
    draw(&mut view);
    assert!(view.debug_bounds("zoom-input").is_none());
    assert_eq!(percent(&mut view), 125.);
    // Open side panels would cover the canvas as drawers at compact widths.
    click(&mut view, "word-pages");
    click(&mut view, "word-inspector");
    for (width, trigger, keys, expected) in [
        (1100., "page-view", "6 0 0", 600.),
        (320., "zoom", "1 2", 12.),
    ] {
        view.simulate_resize(size(px(width), px(760.)));
        draw(&mut view);
        click(&mut view, trigger);
        assert!(
            view.debug_bounds("menu-panel").is_some(),
            "{trigger} at {width}"
        );
        view.simulate_keystrokes("down down down down down down enter");
        draw(&mut view);
        let popup = view.debug_bounds("zoom-input").unwrap();
        assert!(popup.left() >= px(0.) && popup.right() <= px(width));
        view.simulate_keystrokes(keys);
        click(&mut view, "apply-zoom");
        assert_eq!(percent(&mut view), expected);
    }
    let continuous = view.update(|_, cx| editor.read(cx).word().unwrap().view.continuous);
    click(&mut view, "zoom");
    view.simulate_keystrokes("up up up enter");
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_ne!(tab.view.continuous, continuous);
        assert!(!tab.session.dirty);
    });
}

#[gpui::test]
fn docs_zoom_gestures_keep_the_point_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::{PinchEvent, ScrollDelta, ScrollEvent, TouchPhase};

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    let position = canvas.center() + point(px(35.), px(-60.));
    let paper = |v: &mut VisualTestContext| v.debug_bounds("word-paper").unwrap();
    let initial = paper(&mut view);
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session.sel.clone());
    let modifiers = view.update(|_, cx| Modifiers::secondary_key(cx));
    let wheel = |position, delta| ScrollEvent {
        position,
        delta,
        modifiers,
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    };
    let up = ScrollDelta::Lines(point(0., 3.));
    let sidebar = view.debug_bounds("word-inspector-scroll").unwrap().center();
    view.simulate_event(wheel(sidebar, up));
    draw(&mut view);
    assert_eq!(paper(&mut view), initial);

    view.update(|_, cx| cx.set_reduce_motion(false));
    view.simulate_event(wheel(position, up));
    draw(&mut view);
    let enlarged = paper(&mut view);
    assert!((enlarged.size.width - initial.size.width * 1.2).abs() <= px(1.));
    let anchored = enlarged.origin + (position - initial.origin) * 1.2;
    assert!((anchored.x - position.x).abs() <= px(1.));
    assert!((anchored.y - position.y).abs() <= px(1.));
    view.simulate_event(wheel(position, ScrollDelta::Lines(point(0., -3.))));
    draw(&mut view);
    view.background_executor
        .advance_clock(Duration::from_millis(400));
    draw(&mut view);
    assert!((paper(&mut view).top() - initial.top()).abs() <= px(1.));
    assert!((paper(&mut view).size.width - initial.size.width).abs() <= px(1.));

    view.simulate_event(wheel(position, ScrollDelta::Pixels(point(px(0.), px(8.)))));
    draw(&mut view);
    let precise = paper(&mut view);
    assert!(initial.size.width < precise.size.width && precise.size.width < enlarged.size.width);
    view.simulate_event(PinchEvent {
        position,
        delta: -0.1,
        phase: TouchPhase::Moved,
        ..Default::default()
    });
    draw(&mut view);
    assert!((paper(&mut view).size.width - precise.size.width * 0.9).abs() <= px(1.));
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.session.sel, selection);
        assert!(!tab.session.dirty);
    });
}

#[gpui::test]
fn word_ruler_and_scrollbar_follow_theme_changes(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    for dark in [true, false] {
        let colors = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.prefs.follow_system = false;
                e.prefs.dark = dark;
                e.prefs.themes.dark.background = 0x202540;
                e.prefs.themes.dark.accent = 0x97bcfe;
                e.prefs.themes.light.accent = 0x5934aa;
                e.colors = crate::ui::appearance::apply(&mut e.prefs, w, cx);
                cx.notify();
            });
            w.draw(cx).clear(cx);
            editor.read(cx).colors()
        });
        let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let thumb = point(canvas.right() - px(7.), canvas.top() + px(20.));
        let surface = if dark { colors.footer } else { colors.soft };
        view.update(|w, _| {
            assert!(w.rendered_scene().quads.iter().any(|q| {
                q.bounds == ruler.scale(w.scale_factor())
                    && q.background.as_solid() == Some(surface.into())
            }));
        });
        for (pointer, color) in [(canvas.center(), colors.muted), (thumb, colors.accent)] {
            view.simulate_mouse_move(pointer, None, Modifiers::default());
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                assert!(w.rendered_scene().quads.iter().any(|q| {
                    q.bounds.contains(&thumb.scale(w.scale_factor()))
                        && q.background.as_solid() == Some(color.into())
                }));
            });
        }
    }
}

#[gpui::test]
fn word_scrolls_across_sheets_without_moving_the_editing_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id| {
        let position = v.debug_bounds(id).unwrap().center();
        v.simulate_click(position, Modifiers::default());
        draw(v);
    };
    let wheel = |v: &mut VisualTestContext, delta| {
        let position = v.debug_bounds("word-canvas").unwrap().center();
        v.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), delta)),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        draw(v);
    };
    draw(&mut view);
    assert!(view.debug_bounds("word-export").is_none());
    click(&mut view, "word-print");
    assert!(!cx.did_prompt_for_new_path());
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));

    let canvas = view.debug_bounds("word-canvas").unwrap();
    view.update(|w, _| {
        let scale = w.scale_factor();
        let thumb = w
            .rendered_scene()
            .quads
            .iter()
            .find(|q| {
                q.bounds.right() == (canvas.right() - px(4.)).scale(scale)
                    && q.bounds.size.width <= px(8.).scale(scale)
                    && q.bounds.size.height >= px(40.).scale(scale)
            })
            .expect("vertical document scrollbar");
        assert_eq!(thumb.bounds.top(), (canvas.top() + px(4.)).scale(scale));
    });
    let first = view.debug_bounds("word-paper").unwrap();
    wheel(&mut view, canvas.bottom() - first.bottom() - px(230.));
    let first = view.debug_bounds("word-paper").unwrap();
    let second = view.debug_bounds("word-paper-1").unwrap();
    assert!(first.bottom() > canvas.top() && second.top() < canvas.bottom());
    assert_eq!(second.top() - first.bottom(), px(18.));
    // Both sheets have independent scales before the caret changes pages.
    let bottom_band = view.debug_bounds("word-ruler-bottom-0").unwrap();
    let top_band = view.debug_bounds("word-ruler-top-1").unwrap();
    let zero = view.debug_bounds("word-ruler-y-1-0").unwrap().top();
    let one = view.debug_bounds("word-ruler-y-1-1").unwrap().top();
    assert_eq!(bottom_band.bottom(), first.bottom());
    assert_eq!(top_band.top(), second.top());
    assert_eq!(top_band.top() - bottom_band.bottom(), px(18.));
    assert_eq!(zero, second.top());
    assert!((one - zero - second.size.height / 11.).abs() <= px(1.));
    assert!(
        (view.debug_bounds("word-ruler-y-0-11").unwrap().top() - first.bottom()).abs() <= px(1.)
    );
    assert!(view.debug_bounds("word-ruler-y-0-12").is_none());
    assert!(view.debug_bounds("word-ruler-label-y-0-11").is_none());
    assert!(view.debug_bounds("word-ruler-label-y-1-0").is_none());
    let two = view
        .debug_bounds("word-ruler-label-y-1-2")
        .unwrap()
        .center()
        .y;
    assert!((two - zero - second.size.height * (2. / 11.)).abs() <= px(1.));
    // Click on the following sheet while the viewport is still mostly on page one.
    view.simulate_click(
        second.origin
            + point(
                second.size.width * (240. / 612.),
                second.size.width * (82. / 612.),
            ),
        Modifiers::default(),
    );
    draw(&mut view);
    view.simulate_input("!");
    draw(&mut view);
    assert_eq!(view.debug_bounds("word-paper").unwrap().top(), second.top());
    assert_eq!(view.debug_bounds("word-ruler-y-1-0").unwrap().top(), zero);
    let caret = |v: &mut VisualTestContext| {
        let mut input = v.update(|w, cx| Editor::test_word_input(editor.clone(), w, cx));
        input.bounds_for_range(0..0).unwrap().center()
    };
    let position = caret(&mut view);
    assert!(canvas.contains(&position) && second.contains(&position));
    let selection = view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(
            tab.session
                .doc
                .plain_text(StoryRef::Body)
                .contains("Second!")
        );
        assert_eq!(tab.session.page_hint, 1);
        tab.session.sel.clone()
    });
    wheel(&mut view, px(-4000.));
    assert!(view.debug_bounds("word-paper-1").is_none());
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session.sel, selection));
    // Previous must now navigate from the third sheet, even though the caret is on the second.
    click(&mut view, "word-previous");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session.page_hint, 1));
    let second = view.debug_bounds("word-paper").unwrap();
    assert_eq!(second.top(), canvas.top() + px(18.));
    click(&mut view, "word-in");
    assert_eq!(view.debug_bounds("word-paper").unwrap().top(), second.top());
    assert_eq!(
        view.debug_bounds("word-ruler-y-1-0").unwrap().top(),
        second.top()
    );
    click(&mut view, "word-page-0");
    assert_eq!(
        view.debug_bounds("word-paper").unwrap().top(),
        canvas.top() + px(18.)
    );
    wheel(&mut view, px(-4000.));
    view.simulate_input("X");
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(
            tab.session
                .doc
                .plain_text(StoryRef::Body)
                .starts_with("XFirst")
        );
    });
    assert!(canvas.contains(&caret(&mut view)));
}

#[gpui::test]
fn word_open_and_reopen_use_native_session(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap().join("Native.DOCX");
    let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
    session
        .run("text.insert", &serde_json::json!({"text":"Native Word"}))
        .unwrap();
    session
        .run("insert.pageBreak", &serde_json::json!({}))
        .unwrap();
    session
        .run("text.insert", &serde_json::json!({"text": "Second page"}))
        .unwrap();
    skaf_docs::Storage::default()
        .save(&path, &session.doc, true)
        .unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let mut handle = None;
    let window = cx.open_window(size(px(390.), px(740.)), |w, cx| {
        let e = cx.new(|cx| {
            Editor::new(
                vec![path.clone(), path.clone()],
                Preferences::default(),
                w,
                cx,
            )
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    v.run_until_parked();
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        let editor = e.read(cx);
        assert_eq!(editor.words.tabs.len(), 1);
        assert!(editor.session.docs().is_empty());
        assert_eq!(
            editor
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            "Native Word Second page"
        );
    });
    assert!(v.debug_bounds("word-save").unwrap().right() <= px(390.));
    let click = |v: &mut VisualTestContext, name| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let at = v.debug_bounds(name).unwrap().center();
        v.simulate_click(at, Modifiers::default());
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    assert!(v.debug_bounds("word-page-1").is_none());
    click(&mut v, "word-pages");
    click(&mut v, "word-page-1");
    assert!(v.debug_bounds("word-page-1").is_none());
    let canvas = v.debug_bounds("word-canvas").unwrap();
    assert!(canvas.contains(&v.debug_bounds("word-paper").unwrap().center()));
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.page_hint, 1));
    click(&mut v, "word-previous");
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.page_hint, 0));
    click(&mut v, "word-next");
    v.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.page_hint, 1));

    click(&mut v, "word-inspector");
    v.dispatch_action(crate::Find);
    v.update(|w, cx| w.draw(cx).clear(cx));
    v.simulate_input("Second");
    v.simulate_keystrokes("enter");
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tab = e.read(cx).word().unwrap();
        assert_eq!(tab.session.selected_text(), "Second");
        assert!(!tab.session.dirty);
    });
    click(&mut v, "word-panel-close");
    click(&mut v, "word-in");
    let zoomed = v.debug_bounds("word-paper").unwrap().size;
    v.update(|w, cx| {
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Pdf), w, cx);
            editor.dispatch(Command::Accept, w, cx);
        });
        w.draw(cx).clear(cx);
    });
    v.dispatch_action(crate::NextTab);
    v.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(e.read(cx).word().unwrap().session.selected_text(), "Second");
    });
    assert_eq!(v.debug_bounds("word-paper").unwrap().size, zoomed);
    v.dispatch_action(crate::PreviousTab);
    v.update(|_, cx| assert!(e.read(cx).doc().is_some()));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[gpui::test]
fn word_native_save_panel_and_reopen_through_picker_recent_and_drop(cx: &mut TestAppContext) {
    use crate::commands::Pick;
    use skaf_ui::home::Format;
    use std::fs;

    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let path = root.join("Résumé.docx");
    let exported = root.join("Word preview.pdf");
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(390.), px(740.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let redraw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, cmd| {
        v.update(|w, cx| e.update(cx, |editor, cx| editor.dispatch(cmd, w, cx)))
    };
    let click = |v: &mut VisualTestContext, name| {
        redraw(v);
        let at = v.debug_bounds(name).unwrap().center();
        v.simulate_click(at, Modifiers::default());
    };

    redraw(&mut view);
    view.simulate_input("Résumé Ω");
    dispatch(&mut view, Command::SelectAll);
    dispatch(&mut view, Command::Word(Action::Run("format.bold")));
    for target in [None, Some(path.with_extension(""))] {
        click(&mut view, "word-save");
        assert!(cx.did_prompt_for_new_path());
        let cancelled = target.is_none();
        cx.simulate_new_path_selection(|_| target);
        view.run_until_parked();
        view.update(|_, cx| {
            let tab = e.read(cx).word().unwrap();
            assert_eq!(tab.session.dirty, cancelled);
            assert_eq!(tab.storage.path(), (!cancelled).then_some(path.as_path()));
        });
        assert_eq!(path.exists(), !cancelled);
    }

    let saved = fs::read(&path).unwrap();
    let (_, doc) = skaf_docs::Storage::open(&path, saved.clone()).unwrap();
    assert_eq!(doc.plain_text(StoryRef::Body), "Résumé Ω");
    assert_eq!(
        doc.body[0].as_para().unwrap().runs[0].props.bold,
        Some(true)
    );

    dispatch(&mut view, Command::Word(Action::Export));
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(exported.with_extension("")));
    view.run_until_parked();
    assert!(fs::read(&exported).unwrap().starts_with(b"%PDF-"));
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.session.docs().is_empty());
        assert_eq!(editor.word().unwrap().storage.path(), Some(path.as_path()));
    });

    for route in ["picker", "recent", "drop"] {
        let id = view.update(|_, cx| e.read(cx).words.active.unwrap());
        dispatch(&mut view, Command::Word(Action::Close(id)));
        view.update(|_, cx| assert!(e.read(cx).words.tabs.is_empty()));
        match route {
            "picker" => {
                dispatch(&mut view, Command::Pick(Pick::OpenFormat(Format::Docs)));
                assert!(cx.did_prompt_for_paths());
                cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
            }
            "recent" => dispatch(&mut view, Command::Recent(path.clone())),
            _ => {
                redraw(&mut view);
                let position = point(px(160.), px(380.));
                view.simulate_event(gpui::FileDropEvent::Entered {
                    position,
                    paths: gpui::ExternalPaths([path.clone()].into_iter().collect()),
                });
                view.simulate_event(gpui::FileDropEvent::Submit { position });
                view.simulate_event(gpui::FileDropEvent::Ended);
            }
        }
        view.run_until_parked();
        redraw(&mut view);
        assert!(view.debug_bounds("word-paper").is_some(), "{route}");
        view.update(|_, cx| {
            let editor = e.read(cx);
            let tab = editor.word().unwrap();
            assert!(editor.session.docs().is_empty(), "{route}");
            assert_eq!(editor.words.tabs.len(), 1, "{route}");
            assert_eq!(tab.session.doc.plain_text(StoryRef::Body), "Résumé Ω");
            assert!(!tab.session.dirty);
        });
        assert_eq!(fs::read(&path).unwrap(), saved, "{route}");
    }

    let id = view.update(|_, cx| e.read(cx).words.active.unwrap());
    dispatch(&mut view, Command::Word(Action::Run("caret.docEnd")));
    redraw(&mut view);
    view.simulate_input(" updated");
    dispatch(&mut view, Command::Word(Action::Close(id)));
    dispatch(&mut view, Command::Accept);
    view.run_until_parked();
    view.update(|_, cx| assert!(e.read(cx).words.tabs.is_empty()));
    let (_, updated) = skaf_docs::Storage::open(&path, fs::read(&path).unwrap()).unwrap();
    assert_eq!(updated.plain_text(StoryRef::Body), "Résumé Ω updated");
}

#[gpui::test]
fn combine_converts_word_alongside_pdf_and_preserves_both_sources(cx: &mut TestAppContext) {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let word_path = root.join("Source.docx");
    let pdf_path = root.join("Source.pdf");
    let broken_path = root.join("Broken.pdf");
    let broken = b"%PDF-1.7\ninvalid";
    let heading = "Word content in the combined PDF";
    let mut source = skaf_docs::Session::new(skaf_docs::doc::Document::new());
    source
        .run("layout.size", &serde_json::json!({"name":"Letter"}))
        .unwrap();
    source
        .run("text.insert", &serde_json::json!({"text": heading}))
        .unwrap();
    skaf_docs::Storage::default()
        .save(&word_path, &source.doc, true)
        .unwrap();
    let source_word = fs::read(&word_path).unwrap();
    let source_pdf = crate::document::session()
        .create_blank(410., 720., 1)
        .unwrap();
    fs::write(&pdf_path, source_pdf.as_slice()).unwrap();
    fs::write(&broken_path, broken).unwrap();

    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![word_path.clone()], Preferences::default(), w, cx));
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            assert!(editor.word().is_some());
            editor.dispatch(Command::OpenPaths(vec![broken_path.clone()]), w, cx);
        });
        w.draw(cx).clear(cx);
    });
    view.run_until_parked();
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            assert!(editor.session.docs().is_empty());
            assert_eq!(editor.words.tabs.len(), 1);
            assert!(matches!(
                editor.dialog.as_ref().map(|d| &d.form),
                Some(Form::Error(_))
            ));
            editor.dispatch(Command::Dismiss, w, cx);
            editor.dispatch(Command::Pick(crate::commands::Pick::Combine), w, cx);
        });
        w.draw(cx).clear(cx);
    });

    let click = |v: &mut VisualTestContext, name| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let at = v.debug_bounds(name).unwrap().center();
        v.simulate_click(at, Modifiers::default());
    };
    click(&mut view, "combine-empty-add");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![pdf_path.clone(), word_path.clone()]));
    view.run_until_parked();
    click(&mut view, "combine-submit");
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = e.read(cx);
        assert!(!editor.combine_open());
        assert_eq!(editor.words.tabs.len(), 1);
        let combined = editor.doc().unwrap();
        assert_eq!(combined.name, "Combined.pdf");
        let sizes = combined
            .info
            .pages
            .iter()
            .map(|p| (p.width, p.height))
            .collect::<Vec<_>>();
        assert_eq!(sizes, [(410., 720.), (612., 792.)]);
        assert!(
            combined
                .text_blocks(1)
                .iter()
                .any(|block| block.text == heading)
        );
    });
    let note = "PDF annotation after combining Word and PDF";
    let annotated_path = root.join("Annotated result.pdf");
    let result_id = view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            editor
                .annotate(
                    skaf_pdf_engine::Shape::Note {
                        at: [80., 300.],
                        icon: Default::default(),
                    },
                    note.into(),
                    None,
                    cx,
                )
                .unwrap();
            let id = editor.doc().unwrap().id;
            editor.dispatch(Command::Save(false), w, cx);
            id
        })
    });
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(annotated_path.clone()));
    view.run_until_parked();
    view.update(|w, cx| {
        e.update(cx, |editor, cx| {
            assert!(!editor.doc().unwrap().dirty);
            editor.dispatch(Command::Close(result_id), w, cx);
            assert!(editor.word().is_some());
            editor.dispatch(Command::OpenPaths(vec![annotated_path.clone()]), w, cx);
        });
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = e.read(cx);
        let reopened = editor.doc().unwrap();
        assert_eq!(reopened.path.as_deref(), annotated_path.to_str());
        assert_eq!(reopened.info.pages.len(), 2);
        assert_eq!(reopened.info.annotations.len(), 1);
        assert_eq!(reopened.info.annotations[0].contents.as_deref(), Some(note));
        assert_eq!(editor.words.tabs.len(), 1);
    });

    assert_eq!(fs::read(pdf_path).unwrap(), source_pdf.as_slice());
    assert_eq!(fs::read(word_path).unwrap(), source_word);
    assert_eq!(fs::read(broken_path).unwrap(), broken);
}

#[test]
fn capture_word() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_WORD_SCREENSHOTS") else {
        return Ok(());
    };
    for (name, width, height, dark) in [
        ("docs-wide", 1720., 1080., false),
        ("docs", 1300., 848., false),
        ("docs-continuous", 926., 1050., false),
        ("docs-scrolled", 926., 1050., true),
        ("docs-dark", 1300., 848., true),
        ("docs-narrow", 390., 740., false),
        ("docs-narrow-dark", 390., 740., true),
        ("notice", 1100., 760., false),
        ("notice-dark", 1100., 760., true),
        ("notice-small", 320., 640., false),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(skaf_ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            skaf_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut handle = None;
        let window=cx.open_window(size(px(width),px(height)),|w,cx|{
            let e=cx.new(|cx|Editor::new(vec![],Preferences{follow_system:false,dark,..Default::default()},w,cx));
            handle = Some(e.clone());
            e.update(cx,|editor,cx|{
                let mut s=skaf_docs::Session::new(skaf_docs::doc::Document::new());
                let text="Alpine field notes\nThe first snow settled across the western ridge overnight. By daybreak, the trail was clear enough to reach the lookout.\n\nObservations\nCloud cover lifted at 09:30. We recorded the temperature and wind direction at each station before returning to camp.";
                s.run("text.insert",&serde_json::json!({"text":text,"paragraphs":true})).unwrap();
                for title in ["Alpine field notes","Observations"]{
                    s.run("select.text",&serde_json::json!({"text":title})).unwrap();
                    s.run("para.style",&serde_json::json!({"style":"Heading 1"})).unwrap();
                }
                if matches!(name, "docs-continuous" | "docs-scrolled") {
                    s.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    s.run("insert.pageBreak", &serde_json::json!({})).unwrap();
                    s.run("text.insert", &serde_json::json!({"text": "Return route\nWe followed the stream back to the trailhead.", "paragraphs": true})).unwrap();
                    s.run("select.text", &serde_json::json!({"text": "Return route"})).unwrap();
                    s.run("para.style", &serde_json::json!({"style": "Heading 1"})).unwrap();
                }
                editor.add_word(Default::default(),s.doc,w,cx);
                if name.starts_with("notice") {
                    let (storage, doc) = skaf_docs::Storage::open(
                        std::path::Path::new("Imported.rtf"),
                        br"{\rtf1\ansi Sample}".to_vec(),
                    ).unwrap();
                    editor.add_word(storage,doc,w,cx);
                }
                if matches!(name, "docs" | "docs-dark" | "docs-wide") {
                    let session = &mut editor.words.tabs.get_mut(&editor.words.active.unwrap()).unwrap().session;
                    session.run("file.options", &serde_json::json!({"units":"centimeters"})).unwrap();
                    session.run("para.tabs", &serde_json::json!({"set":[{"pos":315., "align":"left"}]})).unwrap();
                }
            });
            cx.new(|cx|Root::new(e,w,cx))
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        if name == "docs-scrolled" {
            cx.update_window(window.into(), |_, w, cx| {
                let editor = handle.as_ref().unwrap();
                editor.update(cx, |e, cx| {
                    e.word().unwrap().scroll.set_offset(point(px(0.), px(-67.)));
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
        }
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("{name}.png")))?;
        if matches!(name, "docs" | "docs-dark") {
            cx.update_window(window.into(), |_, w, cx| {
                handle.unwrap().update(cx, |e, cx| {
                    e.words
                        .tabs
                        .get_mut(&e.words.active.unwrap())
                        .unwrap()
                        .preview_margin_drag();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(format!("{name}-guide.png")))?;
        }
    }
    Ok(())
}

#[gpui::test]
fn proofing_and_local_letters_preserve_the_template(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    // Give the full inspector enough vertical space to exercise its buttons directly.
    let window = cx.open_window(size(px(1200.), px(2000.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        draw(v);
        let target = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(target.center(), Modifiers::default());
        draw(v);
    };
    draw(&mut view);
    view.simulate_input("The quick brwn fox.");
    click(&mut view, "word-panel-proof");
    view.update(|w, cx| {
        e.update(cx, |s, cx| {
            s.dispatch(Command::Word(Action::Run("review.spelling")), w, cx)
        })
    });
    draw(&mut view);
    view.update(|_, cx| assert_eq!(e.read(cx).word().unwrap().session.selected_text(), "brwn"));
    click(&mut view, "word-suggestion-0");
    view.update(|_, cx| {
        assert!(
            !e.read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .plain_text(StoryRef::Body)
                .contains("brwn")
        )
    });
    view.update(|w, cx| e.update(cx, |s, cx| s.dispatch(Command::SelectAll, w, cx)));
    draw(&mut view);
    view.simulate_input("Dear ");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("people.csv");
    std::fs::write(&path, "Name\nRavi\nZoë\n").unwrap();
    click(&mut view, "word-panel-back");
    click(&mut view, "word-panel-mail");
    click(&mut view, "word-recipients");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    view.run_until_parked();
    click(&mut view, "word-merge-field-0");
    let source = view.update(|_, cx| e.read(cx).words.active.unwrap());
    click(&mut view, "word-merge");
    view.update(|_, cx| {
        let editor = e.read(cx);
        let tab = editor.word().unwrap();
        assert_eq!(editor.words.tabs.len(), 2);
        assert!(tab.session.dirty && tab.storage.path().is_none());
        let text = tab.session.doc.plain_text(StoryRef::Body);
        assert!(
            text.contains("Dear Ravi") && text.contains("Dear Zoë"),
            "{text:?}"
        );
        let template = &editor.words.tabs[&source];
        assert!(
            !template
                .session
                .doc
                .plain_text(StoryRef::Body)
                .contains("Ravi")
        );
        assert_eq!(template.session.merge.rows.len(), 2);
    });
}

#[gpui::test]
fn word_comment_reply_resolve_and_reopen(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(2400.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            let mut s = skaf_docs::Session::new(skaf_docs::doc::Document::from_text("Alpha gamma"));
            s.author = "Robin".to_owned();
            s.run("select.text", &json!({"text":"Alpha"})).unwrap();
            s.run("review.newComment", &json!({"text":"Check"}))
                .unwrap();
            editor.add_word(Default::default(), s.doc, w, cx);
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, name: &'static str| {
        draw(v);
        let at = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        v.simulate_click(at, Modifiers::default());
        draw(v);
    };
    click(&mut view, "word-panel-review");
    click(&mut view, "word-reply-0");
    view.simulate_input("Discard this");
    click(&mut view, "word-cancel-reply-0");
    view.update(|_, cx| assert!(!e.read(cx).word().unwrap().session.dirty));
    click(&mut view, "word-reply-0");
    view.simulate_input("Checked the figures");
    click(&mut view, "word-post-0");
    view.update(|_, cx| {
        let session = &e.read(cx).word().unwrap().session;
        assert!(session.dirty);
        assert_eq!(session.doc.comments.len(), 2);
        let reply = &session.doc.comments[&1];
        assert_eq!(reply.parent, Some(0));
        assert_eq!(
            session
                .doc
                .plain_text(StoryRef::Part(reply.part))
                .trim_end(),
            "Checked the figures"
        );
    });
    for resolved in [true, false] {
        click(&mut view, "word-resolve-0");
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session.doc;
            assert_eq!(doc.comments[&0].resolved, resolved);
            assert!(doc.plain_text(StoryRef::Body).contains("Alpha gamma"));
        });
    }

    click(&mut view, "word-tool-Track changes");
    for (action, expected) in [
        ("word-tool-Reject all", "Alpha gamma"),
        ("word-tool-Accept all", "Alpha delta"),
    ] {
        view.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Run("caret.docEnd")), w, cx);
            });
        });
        draw(&mut view);
        view.simulate_keystrokes("shift-left shift-left shift-left shift-left shift-left");
        view.simulate_input("delta");
        click(&mut view, action);
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session.doc;
            assert_eq!(doc.plain_text(StoryRef::Body), expected);
            assert_eq!(doc.comments.len(), 2);
        });
    }
}

#[gpui::test]
fn word_copy_without_typed_extension_keeps_read_only_flavor(cx: &mut TestAppContext) {
    use std::fs;
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("example.docx");
    skaf_docs::Storage::default()
        .save(
            &source,
            &skaf_docs::doc::Document::from_text("Sample"),
            true,
        )
        .unwrap();
    let original = fs::read(&source).unwrap();
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(848.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for ext in ["docm", "dotm"] {
        // Exercise the extension guard independently of the package content.
        let path = source.with_extension(ext);
        fs::write(&path, &original).unwrap();
        let (storage, doc) = skaf_docs::Storage::open(&path, original.clone()).unwrap();
        assert!(storage.read_only());
        view.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.add_word(storage, doc, w, cx);
                editor.dispatch(Command::Save(true), w, cx);
            })
        });
        let copy = root.join(format!("copy-{ext}"));
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(copy.clone()));
        view.run_until_parked();
        assert_eq!(fs::read(copy.with_extension(ext)).unwrap(), original);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!copy.with_extension("docx").exists());
    }
}

#[gpui::test]
fn two_live_windows_exchange_unsaved_edits_and_detach(cx: &mut TestAppContext) {
    use std::time::Duration;
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let open = |cx: &mut TestAppContext| {
        let mut handle = None;
        let window = cx.open_window(size(px(1300.), px(2600.)), |w, cx| {
            let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::New(FileFormat::Docs), w, cx)
            });
            handle = Some(e.clone());
            Root::new(e, w, cx)
        });
        let mut v = VisualTestContext::from_window(window.into(), cx);
        v.update(|w, cx| w.draw(cx).clear(cx));
        (v, handle.unwrap())
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
    };
    let check = |v: &mut VisualTestContext, e: &gpui::Entity<Editor>, text: &str, dirty: bool| {
        v.update(|w, cx| {
            w.draw(cx).clear(cx);
            let editor = e.read(cx);
            let tab = editor.word().unwrap();
            assert_eq!(tab.session.doc.plain_text(StoryRef::Body), text);
            assert_eq!(tab.session.dirty, dirty);
            assert!(editor.dialog.is_none());
        });
    };
    let tick = |v: &mut VisualTestContext| {
        for _ in 0..3 {
            v.executor().advance_clock(Duration::from_millis(700));
            v.run_until_parked();
        }
    };
    let end = |v: &mut VisualTestContext, e: &gpui::Entity<Editor>| {
        v.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Run("caret.docEnd")), w, cx)
            })
        });
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("Shared.skaflive");
    let (mut a, alice) = open(cx);
    a.simulate_input("First");
    click(&mut a, "word-panel-live");
    click(&mut a, "word-live-create");
    cx.simulate_new_path_selection(|_| Some(target.with_extension("")));
    a.run_until_parked();
    check(&mut a, &alice, "First", false);
    let (mut b, bob) = open(cx);
    click(&mut b, "word-panel-live");
    click(&mut b, "word-live-join");
    cx.simulate_path_prompt_response(|opts| {
        assert!(opts.directories && !opts.files);
        Some(vec![target.clone()])
    });
    b.run_until_parked();
    check(&mut b, &bob, "First", false);
    end(&mut a, &alice);
    a.simulate_input(" — Café");
    check(&mut a, &alice, "First — Café", true);
    tick(&mut a);
    check(&mut b, &bob, "First — Café", false);
    end(&mut b, &bob);
    b.simulate_input(" 東京");
    tick(&mut b);
    check(&mut a, &alice, "First — Café 東京", false);
    click(&mut b, "word-live-leave");
    end(&mut b, &bob);
    b.simulate_input(" private");
    tick(&mut b);
    check(&mut b, &bob, "First — Café 東京 private", true);
    check(&mut a, &alice, "First — Café 東京", false);
    let (_, saved) = skaf_docs::live::Peer::join(&target).unwrap();
    assert_eq!(saved.plain_text(StoryRef::Body), "First — Café 東京");
    a.dispatch_action(crate::PreviousTab);
    check(&mut a, &alice, "First", true);
}

#[gpui::test]
fn word_wheel_eases_and_trackpad_stretches_only_the_scrolled_surface(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(650.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.zoom = crate::reading::DefaultZoom::FitWidth;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        Root::new(editor, w, cx)
    });
    let mut v = VisualTestContext::from_window(window.into(), cx);
    let advance = |v: &mut VisualTestContext, ms| {
        v.background_executor
            .advance_clock(Duration::from_millis(ms));
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let scroll = |v: &mut VisualTestContext, position, delta, touch_phase| {
        v.simulate_event(ScrollEvent {
            position,
            delta,
            touch_phase,
            modifiers: Modifiers::default(),
            source: ScrollSource::Pointer,
        });
        advance(v, 0);
    };
    advance(&mut v, 0);
    let canvas = v.debug_bounds("word-canvas").unwrap();
    let paper = |v: &mut VisualTestContext| v.debug_bounds("word-paper").unwrap();
    let inspector = v.debug_bounds("word-inspector-scroll").unwrap();
    let first = paper(&mut v);
    assert!(first.bottom() > canvas.bottom());
    let step = ScrollDelta::Lines(point(0., -3.));
    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    assert_eq!(paper(&mut v), first);
    advance(&mut v, 35);
    let middle = paper(&mut v).top();
    advance(&mut v, 500);
    assert!(first.top() > middle && middle > paper(&mut v).top());

    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    advance(&mut v, 35);
    let caught = paper(&mut v);
    v.simulate_click(canvas.center(), Modifiers::default());
    advance(&mut v, 500);
    assert_eq!(paper(&mut v), caught);

    let pixels = |dy| ScrollDelta::Pixels(point(px(0.), px(dy)));
    // Precise packets follow the finger with no synthetic motion after release.
    let start = paper(&mut v).top();
    scroll(&mut v, canvas.center(), pixels(-80.), TouchPhase::Started);
    assert_eq!(paper(&mut v).top(), start - px(80.));
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    advance(&mut v, 400);
    assert_eq!(paper(&mut v).top(), start - px(80.));
    scroll(&mut v, canvas.center(), pixels(-2000.), TouchPhase::Started);
    scroll(&mut v, canvas.center(), pixels(-75.), TouchPhase::Moved);
    let stretched = paper(&mut v).bottom();
    assert_eq!(v.debug_bounds("word-inspector-scroll").unwrap(), inspector);
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    // A held edge returns from rest, with no outward kick on release.
    let mut previous = stretched;
    for ms in [16, 16, 16, 32, 40, 80, 200, 400] {
        advance(&mut v, ms);
        let current = paper(&mut v).bottom();
        assert!(
            current >= previous,
            "edge moved back out: {previous:?} → {current:?}"
        );
        previous = current;
    }
    let bottom = paper(&mut v).bottom();
    assert!(
        (bottom - (canvas.bottom() - crate::canvas::PAGE_TOOLBAR_CLEARANCE - px(18.))).abs()
            < px(1.)
    );
    assert!(stretched < bottom - px(24.) && stretched >= bottom - px(32.5));

    // Release inside the document. Only momentum reaches the end.
    scroll(&mut v, canvas.center(), pixels(80.), TouchPhase::Started);
    assert!(paper(&mut v).bottom() > bottom);
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    for dy in [-50., -40., -10.] {
        let expected = (paper(&mut v).bottom() + px(dy)).max(bottom);
        scroll(&mut v, canvas.center(), pixels(dy), TouchPhase::Moved);
        advance(&mut v, 16);
        assert!((paper(&mut v).bottom() - expected).abs() < px(0.01));
    }
    advance(&mut v, 400);
    assert_eq!(paper(&mut v).bottom(), bottom);
    for _ in 0..3 {
        scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
        advance(&mut v, 50);
        assert_eq!(paper(&mut v).bottom(), bottom);
    }

    // The inspector has the same resistance, independent of the paper.
    scroll(&mut v, inspector.center(), pixels(90.), TouchPhase::Started);
    let pulled = v.debug_bounds("word-inspector-scroll").unwrap().top();
    assert!(pulled > inspector.top() + px(10.) && pulled <= inspector.top() + px(32.));
    assert_eq!(paper(&mut v).bottom(), bottom);
    scroll(&mut v, inspector.center(), pixels(0.), TouchPhase::Ended);
    advance(&mut v, 750);
    assert_eq!(v.debug_bounds("word-inspector-scroll").unwrap(), inspector);
    v.update(|_, cx| cx.set_reduce_motion(true));
    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    advance(&mut v, 50);
    assert_eq!(paper(&mut v).bottom(), bottom);
}

#[gpui::test]
fn docs_uses_shared_opening_settings_and_keeps_layout_changes_local(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = single_page_preferences();
        prefs.reading.show_sidebar = false;
        prefs.reading.show_tools = false;
        prefs.editing.paper = crate::editing::Paper::Legal;
        prefs.editing.landscape = true;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    assert_eq!(canvas.size.width, px(1100.));
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.view.zoom, crate::Zoom::Fit);
        assert!(!tab.view.continuous && !tab.session.dirty);
        let section = &tab.session.doc.last_section;
        assert!(section.landscape);
        assert_eq!((section.page_w, section.page_h), (1008., 612.));
    });
    view.simulate_input("First");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Word(Action::Run("insert.pageBreak")), w, cx);
        })
    });
    draw(&mut view);
    view.simulate_input("Second");
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 1));
    assert!(view.debug_bounds("word-paper-0").is_none());
    view.dispatch_action(crate::PreviousPage);
    draw(&mut view);
    view.simulate_event(gpui::ScrollEvent {
        position: canvas.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-4000.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 0));
    assert!(view.debug_bounds("word-paper-1").is_none());
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    assert!(view.debug_bounds("word-paper-1").is_some());
    view.dispatch_action(crate::NextPage);
    draw(&mut view);
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(!tab.view.continuous);
        assert_eq!(tab.view.page, 1);
    });
    assert!(view.debug_bounds("word-paper-0").is_none());
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.dispatch_action(crate::NewDocument);
    draw(&mut view);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.words.tabs.len(), 2);
        assert!(!e.word().unwrap().view.continuous);
    });
}

#[gpui::test]
fn docs_restores_opted_in_page_and_zoom_without_changing_the_file(cx: &mut TestAppContext) {
    cx.update(|cx| {
        skaf_ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("Reading.docx");
    let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
    session
        .run("insert.pageBreak", &serde_json::json!({}))
        .unwrap();
    session
        .run("text.insert", &serde_json::json!({"text":"Second"}))
        .unwrap();
    skaf_docs::Storage::default()
        .save(&path, &session.doc, true)
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.remember_page = true;
        prefs.reading.remember_zoom = true;
        prefs.editing.landscape = true;
        let editor = cx.new(|cx| Editor::new(vec![path.clone()], prefs, w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.dispatch_action(crate::NextPage);
    view.dispatch_action(crate::ActualSize);
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        editor.update(cx, |e, cx| {
            e.flush_reading_history();
            let id = e.words.active.unwrap();
            e.dispatch(Command::Word(Action::Close(id)), w, cx);
            e.prefs = Preferences::load();
            e.dispatch(Command::Recent(path.clone()), w, cx);
        });
    });
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let tab = editor.read(cx).word().unwrap();
        assert!(tab.view.continuous);
        assert_eq!(tab.view.page, 1);
        assert_eq!(tab.session.page_hint, 1);
        assert_eq!(tab.view.zoom, crate::Zoom::Scale(1.));
        assert!(!tab.session.doc.last_section.landscape && !tab.session.dirty);
    });
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[gpui::test]
fn word_rulers_edit_all_four_margins_and_round_trip(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, command| {
        v.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(v);
    };
    let margins = |doc: &skaf_docs::doc::Document| {
        let s = &doc.last_section;
        [s.margin_left, s.margin_right, s.margin_top, s.margin_bottom]
    };
    let current = |v: &mut VisualTestContext| {
        v.update(|_, cx| margins(&editor.read(cx).word().unwrap().session.doc))
    };
    draw(&mut view);
    let original = current(&mut view);
    let paper = view.debug_bounds("word-paper").unwrap();
    let left = view.debug_bounds("word-ruler-vertical").unwrap();
    assert_eq!(left.top(), paper.top());
    assert_eq!(left.bottom(), paper.bottom());
    assert!(left.right() < paper.left());
    let check_bands = |view: &mut VisualTestContext, top: f32, bottom: f32| {
        let start = view.debug_bounds("word-ruler-top-0").unwrap();
        let end = view.debug_bounds("word-ruler-bottom-0").unwrap();
        let zero = view.debug_bounds("word-ruler-y-0-0").unwrap().top();
        assert_eq!(start.top(), paper.top());
        assert_eq!(zero, paper.top());
        assert_eq!(
            view.debug_bounds("word-ruler-x-0").unwrap().left(),
            paper.left()
        );
        let x_two = view
            .debug_bounds("word-ruler-label-x-2")
            .unwrap()
            .center()
            .x;
        assert!((x_two - paper.left() - paper.size.width * (2. / 8.5)).abs() <= px(1.));
        let one = view.debug_bounds("word-ruler-y-0-1").unwrap().top();
        assert!((one - zero - paper.size.height / 11.).abs() <= px(1.));
        assert_eq!(end.bottom(), paper.bottom());
        let scale = paper.size.width / 612.;
        assert!((start.size.height - scale * top).abs() <= px(1.));
        assert!((end.size.height - scale * bottom).abs() <= px(1.));
        for (edge, id) in [
            (start.bottom(), "word-margin-top"),
            (end.top(), "word-margin-bottom"),
        ] {
            assert!((edge - view.debug_bounds(id).unwrap().center().y).abs() <= px(1.));
        }
    };
    check_bands(&mut view, original[2], original[3]);
    let mods = Modifiers::default();
    let mut expected = original;
    for (index, (handle, x, y)) in [
        ("word-margin-left", 1., 0.),
        ("word-margin-right", -1., 0.),
        ("word-margin-top", 0., 1.),
        ("word-margin-bottom", 0., -1.),
    ]
    .into_iter()
    .enumerate()
    {
        let from = view.debug_bounds(handle).unwrap().center();
        let delta = paper.size.width * (18. / 612.);
        let to = from + point(delta * x, delta * y);
        view.simulate_mouse_down(from, gpui::MouseButton::Left, mods);
        view.simulate_mouse_move(to, gpui::MouseButton::Left, mods);
        draw(&mut view);
        let guide = view.debug_bounds("word-ruler-guide").unwrap();
        let marker = view.debug_bounds(handle).unwrap().center();
        if x != 0. {
            assert!((guide.left() - marker.x).abs() <= px(1.));
            assert!((guide.left() - to.x).abs() <= px(1.));
            assert_eq!(guide.size.width, px(1.));
        } else {
            assert!((guide.top() - marker.y).abs() <= px(1.));
            assert!((guide.top() - to.y).abs() <= px(1.));
            assert_eq!(guide.size.height, px(1.));
        }
        let mut preview = expected;
        preview[index] += 18.;
        check_bands(&mut view, preview[2], preview[3]);
        assert_eq!(current(&mut view), expected, "preview changed {handle}");
        view.simulate_mouse_up(to, gpui::MouseButton::Left, mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-ruler-guide").is_none());
        let before = expected;
        expected[index] += 18.;
        check_bands(&mut view, expected[2], expected[3]);
        assert_eq!(
            current(&mut view),
            expected,
            "dragging {handle} from {from:?} to {to:?} on {paper:?}"
        );
        dispatch(&mut view, Command::Undo);
        assert_eq!(current(&mut view), before);
        dispatch(&mut view, Command::Redo);
        assert_eq!(current(&mut view), expected);
    }
    let from = view.debug_bounds("word-margin-top").unwrap().center();
    let to = from + point(px(0.), px(22.));
    view.simulate_mouse_down(from, gpui::MouseButton::Left, mods);
    view.simulate_mouse_move(to, gpui::MouseButton::Left, mods);
    view.simulate_keystrokes("escape");
    view.simulate_mouse_up(to, gpui::MouseButton::Left, mods);
    assert_eq!(current(&mut view), expected);
    dispatch(&mut view, Command::Word(Action::Rulers));
    assert!(view.debug_bounds("word-ruler-horizontal").is_none());
    assert!(view.debug_bounds("word-ruler-vertical").is_none());
    dispatch(&mut view, Command::Word(Action::Rulers));
    assert!(view.debug_bounds("word-ruler-horizontal").is_some());
    assert!(view.debug_bounds("word-ruler-vertical").is_some());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Margined.docx");
    dispatch(&mut view, Command::Save(false));
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let (_, saved) = skaf_docs::Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(margins(&saved), expected);
}

#[gpui::test]
fn word_outline_page_field_and_formatting_menu(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id| {
        draw(v);
        let position = v
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        v.simulate_click(position, Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    click(&mut view, "word-jump");
    view.simulate_input("2");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.word().unwrap().view.page, 1);
            let session = &mut e
                .words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session;
            session
                .run("select.text", &serde_json::json!({"text":"Second"}))
                .unwrap();
            session
                .run("para.style", &serde_json::json!({"style":"Heading 1"}))
                .unwrap();
            e.dispatch(Command::Word(Action::Page(0)), w, cx);
        })
    });
    click(&mut view, "word-nav-outline");
    click(&mut view, "word-heading-0");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().view.page, 1));
    click(&mut view, "word-more");
    view.simulate_keystrokes("up enter");
    view.run_until_parked();
    draw(&mut view);
    assert!(view.debug_bounds("word-ruler-horizontal").is_none());
    assert!(view.debug_bounds("word-ruler-vertical").is_none());
}

#[gpui::test]
fn word_toolbar_fits_across_responsive_breakpoints(cx: &mut TestAppContext) {
    let (_editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    for width in [
        320., 390., 540., 760., 860., 890., 965., 980., 1060., 1280., 1380., 1720.,
    ] {
        view.simulate_resize(size(px(width), px(800.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("word-open").is_none(), "{width}px");
        assert!(view.debug_bounds("word-style").is_none());
        assert!(view.debug_bounds("word-more").is_some());
        let save = view.debug_bounds("word-save").unwrap();
        assert!(save.right() <= px(width), "Save at {save:?} in {width}");
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let controls = view.debug_bounds("word-page-toolbar").unwrap();
        assert!(
            controls.left() >= canvas.left() && controls.right() <= canvas.right(),
            "Controls at {controls:?} in {canvas:?} at {width}"
        );
    }
}

#[gpui::test]
fn word_rulers_measure_from_paper_edges_in_centimeters(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::ActualSize);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let position = view.debug_bounds("word-ruler-horizontal").unwrap().center();
    view.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let menu = view.debug_bounds("menu-panel").expect("ruler units menu");
    view.simulate_click(
        point(menu.center().x, menu.top() + menu.size.height * 0.75),
        Modifiers::default(),
    );
    view.run_until_parked();
    for zoom in [0.6, 1., 1.25] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let t = e.words.tabs.get_mut(&e.words.active.unwrap()).unwrap();
                assert!((t.session.units().pt_per_unit() - 72. / 2.54).abs() < 0.001);
                t.view.zoom = crate::Zoom::Scale(zoom);
                cx.notify();
            });
            w.draw(cx).clear(cx)
        });
        let left = view.debug_bounds("word-margin-left").unwrap().center().x;
        let paper = view.debug_bounds("word-paper").unwrap();
        let cm = paper.size.width / (8.5 * 2.54);
        let x_three = view
            .debug_bounds("word-ruler-label-x-3")
            .unwrap()
            .center()
            .x;
        let y_three = view
            .debug_bounds("word-ruler-label-y-0-3")
            .unwrap()
            .center()
            .y;
        assert!((x_three - paper.left() - cm * 3.).abs() <= px(1.));
        assert!((y_three - paper.top() - cm * 3.).abs() <= px(1.));
        let text = view.debug_bounds("word-ruler-text").unwrap();
        if zoom == 0.6 {
            // Both axes count the 2.54 cm margins, with no numerals in the shading.
            assert_eq!(
                view.debug_bounds("word-ruler-x-0").unwrap().left(),
                paper.left()
            );
            assert_eq!(
                view.debug_bounds("word-ruler-y-0-0").unwrap().top(),
                paper.top()
            );
            assert!(view.debug_bounds("word-ruler-x--1").is_none());
            assert!(view.debug_bounds("word-ruler-label-x-1").is_none());
            assert!(view.debug_bounds("word-ruler-label-x-20").is_none());
            assert!(view.debug_bounds("word-ruler-label-y-0-1").is_none());
            assert!(view.debug_bounds("word-ruler-label-y-0-26").is_none());
            assert!(view.debug_bounds("word-ruler-x-1").unwrap().left() < text.left());
            assert!(view.debug_bounds("word-ruler-x-20").unwrap().left() > text.right());
        }
        assert!((text.left() - left).abs() <= px(1.));
        assert!(
            (text.right() - view.debug_bounds("word-margin-right").unwrap().center().x).abs()
                <= px(1.)
        );
    }
}

#[gpui::test]
fn word_ruler_places_moves_and_removes_paragraph_tabs(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::{TabAlign, TabLeader, TabStop};
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let stops = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let t = editor.read(cx).word().unwrap();
            t.session
                .doc
                .styles
                .resolve_para(&t.session.doc.para_at(&t.session.sel.focus).unwrap().props)
                .tabs
        })
    };
    let dispatch = |v: &mut VisualTestContext, command| {
        v.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(v);
    };
    draw(&mut view);
    let origin = view.debug_bounds("word-margin-left").unwrap().center();
    let inch = view.debug_bounds("word-paper").unwrap().size.width / 8.5;
    let mods = Modifiers::default();
    assert!(view.debug_bounds("word-default-tab-36").is_some());
    let selector = view.debug_bounds("word-tab-selector").unwrap();
    view.simulate_click(selector.center(), mods);
    draw(&mut view);
    view.simulate_click(origin + point(inch * 2., px(0.)), mods);
    draw(&mut view);
    let center = TabStop {
        pos: 144.,
        align: TabAlign::Center,
        leader: TabLeader::None,
    };
    assert_eq!(stops(&mut view), vec![center]);
    assert!(view.debug_bounds("word-default-tab-36").is_none());
    assert!(view.debug_bounds("word-default-tab-144").is_none());
    assert!(view.debug_bounds("word-default-tab-180").is_some());
    let from = view.debug_bounds("word-tab-stop-144").unwrap().center();
    let to = from + point(inch, px(0.));
    view.simulate_mouse_down(from, MouseButton::Left, mods);
    view.simulate_mouse_move(to, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(stops(&mut view), vec![center]);
    view.simulate_mouse_up(to, MouseButton::Left, mods);
    draw(&mut view);
    let moved = TabStop {
        pos: 216.,
        ..center
    };
    assert_eq!(stops(&mut view), vec![moved]);
    dispatch(&mut view, Command::Undo);
    assert_eq!(stops(&mut view), vec![center]);
    dispatch(&mut view, Command::Redo);
    let from = view.debug_bounds("word-tab-stop-216").unwrap().center();
    let away = from + point(px(0.), px(50.));
    for cancel in [true, false] {
        view.simulate_mouse_down(from, MouseButton::Left, mods);
        view.simulate_mouse_move(away, MouseButton::Left, mods);
        if cancel {
            view.simulate_keystrokes("escape");
        }
        view.simulate_mouse_up(away, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(stops(&mut view), if cancel { vec![moved] } else { vec![] });
    }
    dispatch(&mut view, Command::Undo);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Tabs.docx");
    dispatch(&mut view, Command::Save(false));
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let (_, saved) = skaf_docs::Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        saved
            .styles
            .resolve_para(&saved.body[0].as_para().unwrap().props)
            .tabs,
        vec![moved]
    );
}

#[gpui::test]
fn word_ruler_hanging_indent_keeps_first_line_still(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let inch = view.debug_bounds("word-paper").unwrap().size.width / 8.5;
    let mods = Modifiers::default();
    for (name, delta, expected) in [
        ("word-indent-hanging", 0.5, (36., -36., 0.)),
        ("word-indent-left", 0.25, (54., -36., 0.)),
        ("word-indent-first", 0.25, (54., -18., 0.)),
        ("word-indent-right", -0.5, (54., -18., 36.)),
    ] {
        let from = view.debug_bounds(name).unwrap().center();
        let to = from + point(inch * delta, px(0.));
        view.simulate_mouse_down(from, MouseButton::Left, mods);
        if name == "word-indent-left" {
            // A one-step drag stays inside the grip below the ruler.
            let near = from + point(inch / 16., px(0.));
            view.simulate_mouse_move(near, MouseButton::Left, mods);
            draw(&mut view);
            assert!((view.debug_bounds(name).unwrap().center().x - near.x).abs() <= px(1.));
        }
        view.simulate_mouse_move(to, MouseButton::Left, mods);
        draw(&mut view);
        let origin = view.debug_bounds("word-margin-left").unwrap().center().x;
        for (id, pts) in [
            ("word-indent-hanging", expected.0),
            ("word-indent-left", expected.0),
            ("word-indent-first", expected.0 + expected.1),
            ("word-indent-right", 468. - expected.2),
        ] {
            let x = view.debug_bounds(id).unwrap().center().x;
            assert!(
                (x - origin - inch * (pts / 72.)).abs() <= px(1.),
                "{name} preview of {id}"
            );
        }
        view.simulate_mouse_up(to, MouseButton::Left, mods);
        draw(&mut view);
        view.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session.doc;
            let p = doc
                .styles
                .resolve_para(&doc.body[0].as_para().unwrap().props);
            assert_eq!(
                (p.indent_left, p.indent_first, p.indent_right),
                expected,
                "{name}"
            );
            assert!(p.tabs.is_empty());
        });
    }
}

#[gpui::test]
fn word_save_notice_stays_inside_the_active_document(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let (storage, doc) = skaf_docs::Storage::open(
        std::path::Path::new("Imported.rtf"),
        br"{\rtf1\ansi Sample}".to_vec(),
    )
    .unwrap();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.add_word(storage, doc, w, cx));
        w.draw(cx).clear(cx);
    });
    let strip = view.debug_bounds("document-strip").unwrap();
    let notice = view.debug_bounds("word-save-notice").unwrap();
    let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
    assert_eq!(notice.left(), strip.left());
    assert_eq!(notice.right(), strip.right());
    assert!((notice.top() - strip.bottom()).abs() <= px(1.));
    assert_eq!(notice.bottom(), ruler.top());

    let first = view.debug_bounds("word-document-1").unwrap();
    view.simulate_click(first.center(), Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-save-notice").is_none());
    assert_eq!(view.debug_bounds("document-strip").unwrap(), strip);
}

#[gpui::test]
fn word_save_notice_dismissal_is_local_to_the_open_tab(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let open = |view: &mut VisualTestContext, name: &str| {
        let (storage, doc) =
            skaf_docs::Storage::open(std::path::Path::new(name), br"{\rtf1\ansi Sample}".to_vec())
                .unwrap();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.add_word(storage, doc, w, cx));
            w.draw(cx).clear(cx);
        });
    };
    view.simulate_resize(size(px(320.), px(740.)));
    open(&mut view, "First.rtf");
    let narrow = view.debug_bounds("word-save-notice").unwrap();
    let close = view.debug_bounds("word-dismiss-save-notice").unwrap();
    assert!(close.right() <= narrow.right() && close.left() > narrow.center().x);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    view.simulate_click(close.center(), Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert!(editor.read(cx).focus.is_focused(w));
        assert!(!editor.read(cx).word().unwrap().session.dirty);
    });
    assert!(view.debug_bounds("word-save-notice").is_none());
    assert_eq!(
        view.debug_bounds("word-canvas").unwrap().top(),
        canvas.top() - narrow.size.height
    );

    view.simulate_resize(size(px(1100.), px(760.)));
    open(&mut view, "Second.rtf");
    let wide = view.debug_bounds("word-save-notice").unwrap();
    assert!(narrow.size.height > wide.size.height);
    let first = view.debug_bounds("word-document-2").unwrap();
    view.simulate_click(first.center(), Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-save-notice").is_none());
}

#[gpui::test]
fn word_document_strip_is_above_rulers_and_switches_and_closes_files(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        })
    });
    draw(&mut view);
    let strip = view.debug_bounds("document-strip").unwrap();
    let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
    let canvas = view.debug_bounds("word-canvas").unwrap();
    let grip = view.debug_bounds("word-indent-left").unwrap();
    let default_stop = view.debug_bounds("word-default-tab-36").unwrap();
    let baseline = view.debug_bounds("word-ruler-baseline").unwrap();
    let spine = view.debug_bounds("word-ruler-spine").unwrap();
    assert_eq!(spine.top(), baseline.top());
    assert_eq!(spine.right(), baseline.left());
    assert_eq!(baseline.bottom(), canvas.top());
    assert_eq!(ruler.bottom(), canvas.top());
    assert_eq!(grip.top(), canvas.top());
    assert_eq!(default_stop.top(), canvas.top());
    assert!((ruler.top() - strip.bottom()).abs() <= px(1.));
    assert_eq!(strip.left(), ruler.left());
    assert!(strip.contains(&view.debug_bounds("active-tab").unwrap().center()));
    let first = view.debug_bounds("word-document-1").unwrap();
    view.simulate_mouse_move(first.center(), None, Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        let hover = editor.read(cx).colors().hover;
        let mut face = first;
        face.size.width -= px(1.); // Leave the right divider visible.
        assert!(
            w.rendered_scene().quads.iter().any(|q| {
                q.bounds == face.scale(w.scale_factor())
                    && q.background.as_solid() == Some(hover.into())
                    && q.corner_radii == Default::default()
            }),
            "the tab hover should fill square corners up to the divider"
        );
    });
    view.simulate_click(first.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).words.active.unwrap().0, 1));
    let close = view.debug_bounds("word-document-close-2").unwrap();
    view.simulate_click(close.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).words.tabs.len(), 1);
        assert_eq!(editor.read(cx).words.active.unwrap().0, 1);
    });
}

#[gpui::test]
fn word_font_picker_filters_without_editing_the_document(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id| {
        draw(v);
        let position = v
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        v.simulate_click(position, Modifiers::default());
        draw(v);
    };
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let session = &mut e
                .words
                .tabs
                .get_mut(&e.words.active.unwrap())
                .unwrap()
                .session;
            session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
        })
    });
    click(&mut view, "word-font");
    view.simulate_input("zzzzzzzz");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-empty").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(session.selected_text(), "First");
        assert!(
            session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .font
                .is_none()
        );
    });
    click(&mut view, "word-font");
    view.simulate_input("tmnrm");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-option-0").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.focus.is_focused(w));
        let session = &e.word().unwrap().session;
        assert_eq!(session.selected_text(), "First");
        assert_eq!(
            session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .font
                .as_deref(),
            Some("Times New Roman")
        );
    });
    view.simulate_resize(size(px(390.), px(740.)));
    click(&mut view, "word-more");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));
    click(&mut view, "word-more");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    view.simulate_input("grgia");
    click(&mut view, "word-font-option-0");
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(
            session.doc.body[0].as_para().unwrap().runs[0]
                .props
                .font
                .as_deref(),
            Some("Georgia")
        );
    });
}
