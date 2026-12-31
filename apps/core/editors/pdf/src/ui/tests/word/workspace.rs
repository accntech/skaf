use super::*;

#[gpui::test]
fn word_sidebars_slide_on_desktop_and_stack_below_compact_pages(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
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
    let opening = view.debug_bounds("bottom-panels").unwrap();
    assert!(opening.size.height > px(0.) && opening.size.height < px(219.));
    advance(&mut view, 200);
    let row = view.debug_bounds("bottom-panels").unwrap();
    assert_eq!(row.top(), canvas(&mut view).bottom());
    assert_eq!(row.bottom(), compact.bottom());
    assert_eq!(row.size, size(px(390.), px(219.)));
    click(&mut view, "word-inspector");
    advance(&mut view, 200);
    let pages = view.debug_bounds("word-navigation-list").unwrap();
    let tools = view.debug_bounds("word-inspector-scroll").unwrap();
    assert!(pages.right() <= tools.left());
    assert!(row.contains(&pages.center()) && row.contains(&tools.center()));
    assert!(view.debug_bounds("word-panel-format").is_some());
    assert!(view.debug_bounds("word-panel-drop-cap").is_some());
    assert!(view.debug_bounds("word-panel-styles").is_none());
    view.update(|_, cx| cx.set_reduce_motion(true));
    click(&mut view, "word-inspector");
    assert!(view.debug_bounds("word-inspector-scroll").is_none());
    assert!(view.debug_bounds("word-navigation-list").is_some());
    click(&mut view, "word-pages");
    assert!(view.debug_bounds("bottom-panels").is_none());
    assert_eq!(canvas(&mut view), compact);
}

#[gpui::test]
fn word_sidebars_fade_the_divider_highlight(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let colors = view.update(|w, cx| {
        cx.set_reduce_motion(false);
        w.draw(cx).clear(cx);
        editor.read(cx).colors()
    });
    for (id, left) in [
        ("word-navigation-divider", true),
        ("word-inspector-divider", false),
    ] {
        let band = view.debug_bounds(id).unwrap();
        let line_x = if left {
            band.left()
        } else {
            band.right() - px(1.)
        };
        let line = gpui::Bounds::new(point(line_x, band.top()), size(px(1.), band.size.height));
        let sample = |view: &mut VisualTestContext, ms| {
            view.executor().advance_clock(Duration::from_millis(ms));
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                w.rendered_scene()
                    .quads
                    .iter()
                    .rev()
                    .find(|quad| quad.bounds == line.scale(w.scale_factor()))
                    .and_then(|quad| quad.background.as_solid())
                    .unwrap()
            })
        };
        let idle = colors.line.into();
        let highlighted = colors.line.blend(colors.accent.alpha(0.2)).into();
        assert_eq!(sample(&mut view, 0), idle);
        view.simulate_mouse_move(band.center(), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), idle);
        let fading_in = sample(&mut view, 40);
        assert!(fading_in != idle && fading_in != highlighted);
        assert_eq!(sample(&mut view, 150), highlighted);

        view.simulate_mouse_move(point(px(550.), band.center().y), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), highlighted);
        let fading_out = sample(&mut view, 40);
        assert!(fading_out != idle && fading_out != highlighted);
        assert_eq!(sample(&mut view, 150), idle);

        view.update(|_, cx| cx.set_reduce_motion(true));
        view.simulate_mouse_move(band.center(), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), highlighted);
        view.simulate_mouse_move(point(px(550.), band.center().y), None, Modifiers::default());
        assert_eq!(sample(&mut view, 0), idle);
        view.update(|_, cx| cx.set_reduce_motion(false));
    }
}

#[gpui::test]
fn word_sidebars_resize_from_their_dividers(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let canvas = |v: &mut VisualTestContext| v.debug_bounds("word-canvas").unwrap();
    let drag = |v: &mut VisualTestContext, divider, x| {
        let from = v.debug_bounds(divider).unwrap().center();
        let to = point(px(x), from.y);
        let modifiers = Modifiers::default();
        v.simulate_mouse_down(from, MouseButton::Left, modifiers);
        v.simulate_mouse_move(
            point((from.x + to.x) / 2., from.y),
            MouseButton::Left,
            modifiers,
        );
        draw(v);
        v.simulate_mouse_move(to, MouseButton::Left, modifiers);
        draw(v);
        v.simulate_mouse_up(to, MouseButton::Left, modifiers);
        draw(v);
    };

    draw(&mut view);
    let initial = canvas(&mut view);
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session().sel.clone());
    drag(&mut view, "word-navigation-divider", 250.);
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), initial.right());
    drag(&mut view, "word-inspector-divider", 780.);
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), px(780.));
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session().sel, selection));

    for toggle in ["word-pages", "word-inspector"] {
        for _ in 0..2 {
            let at = view.debug_bounds(toggle).unwrap().center();
            view.simulate_click(at, Modifiers::default());
            draw(&mut view);
        }
    }
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), px(780.));

    view.simulate_resize(size(px(760.), px(760.)));
    draw(&mut view);
    assert!(canvas(&mut view).size.width >= px(260.));
    view.simulate_resize(size(px(390.), px(740.)));
    draw(&mut view);
    assert!(view.debug_bounds("word-navigation-divider").is_none());
    assert!(view.debug_bounds("word-inspector-divider").is_none());
    view.simulate_resize(size(px(1100.), px(760.)));
    draw(&mut view);
    assert_eq!(canvas(&mut view).left(), px(250.));
    assert_eq!(canvas(&mut view).right(), px(780.));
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
fn docs_sidebar_animates_to_the_active_page_until_scrolled_manually(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_resize(size(px(1100.), px(520.)));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    advance(&mut view, 0);
    let sidebar = view.update(|_, cx| {
        cx.set_reduce_motion(false);
        editor.read(cx).word().unwrap().nav_scroll().clone()
    });
    let go_to_page = |view: &mut VisualTestContext, page| {
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Page(page)), w, cx);
            });
        });
        advance(view, 0);
    };
    let bottom = -sidebar.max_offset().y;
    assert!(bottom < px(0.));
    go_to_page(&mut view, 2);
    assert_eq!(sidebar.offset().y, px(0.));
    advance(&mut view, 120);
    let halfway = sidebar.offset().y;
    assert!(bottom < halfway && halfway < px(0.));
    advance(&mut view, 240);
    assert_eq!(sidebar.offset().y, bottom);

    go_to_page(&mut view, 0);
    advance(&mut view, 120);
    let before_wheel = sidebar.offset().y;
    assert!(bottom < before_wheel && before_wheel < px(0.));
    view.simulate_event(gpui::ScrollEvent {
        position: sidebar.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(15.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    advance(&mut view, 0);
    let manual = sidebar.offset().y;
    assert!(before_wheel < manual && manual < px(0.));
    advance(&mut view, 300);
    assert_eq!(sidebar.offset().y, manual);

    view.update(|_, cx| cx.set_reduce_motion(true));
    go_to_page(&mut view, 2);
    assert_eq!(sidebar.offset().y, bottom);
}

#[gpui::test]
fn docs_zoom_buttons_animate_and_accumulate_in_both_layouts(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|_, cx| cx.set_reduce_motion(false));
    let advance = |view: &mut VisualTestContext, ms| {
        view.executor().advance_clock(Duration::from_millis(ms));
        let percent = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.read(cx).word().unwrap().viewport().zoom_percent()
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
        v.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .viewport()
                .zoom_percent()
                .round()
        })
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
    let continuous =
        view.update(|_, cx| editor.read(cx).word().unwrap().viewport().view.continuous);
    click(&mut view, "zoom");
    view.simulate_keystrokes("down down down down down down down enter");
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_ne!(tab.viewport().view.continuous, continuous);
        assert!(!tab.session().dirty);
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
    let selection = view.update(|_, cx| editor.read(cx).word().unwrap().session().sel.clone());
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
        assert_eq!(tab.session().sel, selection);
        assert!(!tab.session().dirty);
    });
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
        ::ui::init(cx);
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
            assert!(editor.workspace.primary.session.docs().is_empty());
            assert_eq!(editor.workspace.secondary.len(), 1);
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
        assert_eq!(editor.workspace.secondary.len(), 1);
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
        assert_eq!(editor.workspace.secondary.len(), 1);
    });

    assert_eq!(fs::read(pdf_path).unwrap(), source_pdf.as_slice());
    assert_eq!(fs::read(word_path).unwrap(), source_word);
    assert_eq!(fs::read(broken_path).unwrap(), broken);
}

#[gpui::test]
fn word_spacing_flyout_picks_lines_and_opens_custom_spacing(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::LineSpacing;

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        draw(v);
    };
    let spacing = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            skaf_docs::selection_para(editor.read(cx).word().unwrap().session()).line_spacing
        })
    };
    view.simulate_resize(size(px(1300.), px(900.)));
    draw(&mut view);
    click(&mut view, "word-line-spacing-corner");
    for label in [
        "1.0",
        "1.15",
        "1.5",
        "2.0",
        "2.5",
        "3.0",
        "Line Spacing Options…",
    ] {
        assert!(view.debug_bounds(label).is_some(), "missing {label}");
    }
    click(&mut view, "2.5");
    assert_eq!(spacing(&mut view), LineSpacing::Multiple(2.5));
    assert!(view.debug_bounds("menu-panel").is_none());

    let at = view.debug_bounds("word-line-spacing").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    draw(&mut view);
    let triple = view.debug_bounds("3.0").unwrap().center();
    view.simulate_mouse_move(triple, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(triple, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(spacing(&mut view), LineSpacing::Multiple(3.));

    click(&mut view, "word-line-spacing");
    click(&mut view, "Line Spacing Options…");
    assert!(view.debug_bounds("word-format-line-spacing").is_some());
    click(&mut view, "word-format-spacing-corner");
    click(&mut view, "1.15");
    assert_eq!(spacing(&mut view), LineSpacing::Multiple(1.15));
}

#[gpui::test]
fn word_toolbar_lists_work_without_a_lists_panel(cx: &mut TestAppContext) {
    use skaf_docs::doc::section::NumFormat;

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        draw(v);
    };
    view.update(|w, _| w.activate_window());
    view.run_until_parked();
    draw(&mut view);
    assert!(view.debug_bounds("word-panel-lists").is_none());
    assert!(view.debug_bounds("word-panel-format").is_some());
    view.simulate_resize(size(px(1720.), px(740.)));
    draw(&mut view);
    let state = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session().doc;
            let p = doc
                .styles
                .resolve_para(&doc.body[0].as_para().unwrap().props);
            p.numbering
                .and_then(|n| doc.numbering.level(n.num(), n.level()))
                .map(|l| l.format)
        })
    };
    click(&mut view, "word-bullets");
    assert_eq!(state(&mut view), Some(NumFormat::Bullet));
    click(&mut view, "word-numbering");
    assert_eq!(state(&mut view), Some(NumFormat::Decimal));
    click(&mut view, "word-numbering");
    assert_eq!(state(&mut view), None);
}

#[gpui::test]
fn word_toolbar_fits_across_responsive_breakpoints(cx: &mut TestAppContext) {
    let (_editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    for width in [
        320., 390., 540., 580., 620., 660., 760., 860., 890., 930., 965., 980., 1060., 1100.,
        1280., 1380., 1420., 1720.,
    ] {
        view.simulate_resize(size(px(width), px(800.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("word-open").is_none(), "{width}px");
        assert!(view.debug_bounds("word-style").is_none());
        assert!(view.debug_bounds("word-font").is_some(), "font at {width}");
        assert!(
            view.debug_bounds("word-font-size").is_some(),
            "font size at {width}"
        );
        assert!(view.debug_bounds("word-more").is_some());
        for control in ["format.bold", "format.italic", "format.underline"] {
            assert_eq!(
                view.debug_bounds(control).is_some(),
                width >= 620.,
                "{control} at {width}"
            );
        }
        assert_eq!(
            view.debug_bounds("word-color").is_some(),
            width >= 660.,
            "word-color at {width}"
        );
        for control in ["word-grow", "word-shrink", "word-case"] {
            assert_eq!(
                view.debug_bounds(control).is_some(),
                width >= 860.,
                "{control} at {width}"
            );
        }
        for id in [
            "word-bullet-picker",
            "word-number-picker",
            "word-multilevel-picker",
        ] {
            assert_eq!(
                view.debug_bounds(id).is_some(),
                width >= 1100.,
                "{id} at {width}"
            );
        }
        let spacing = view.debug_bounds("word-line-spacing");
        assert_eq!(spacing.is_some(), width >= 1280., "spacing at {width}");
        if let Some(spacing) = spacing {
            let justify = view.debug_bounds("para.justify").unwrap();
            assert!(
                spacing.left() >= justify.right() && spacing.left() <= justify.right() + px(4.)
            );
            let shading = view.debug_bounds("word-shading").unwrap();
            let borders = view.debug_bounds("word-borders").unwrap();
            assert!(
                shading.left() >= spacing.right() && shading.left() <= spacing.right() + px(4.)
            );
            assert!(
                borders.left() >= shading.right() && borders.left() <= shading.right() + px(4.)
            );
            assert!(borders.right() <= view.debug_bounds("word-bullets").unwrap().left());
        }
        let save = view.debug_bounds("word-save").unwrap();
        assert!(save.right() <= px(width), "Save at {save:?} in {width}");
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let controls = view.debug_bounds("word-page-toolbar").unwrap();
        let words = view.debug_bounds("word-count").unwrap();
        let proof = view.debug_bounds("word-proof-count").unwrap();
        assert!(
            words.size.width > px(0.) && words.right() <= proof.left(),
            "{width}: {words:?} {proof:?}"
        );
        assert!(
            proof.top() >= controls.top() && proof.bottom() <= controls.bottom(),
            "{width}: {proof:?}"
        );
        assert!(view.debug_bounds("page-toolbar-auto-hide").is_none());
        let alignment = view.debug_bounds("canvas-alignment").unwrap();
        assert!(
            alignment.right() <= controls.right(),
            "Alignment clips at {width}"
        );
        assert_eq!(controls.left(), px(0.));
        assert_eq!(controls.size, size(px(width), px(30.)));
        if let Some(row) = view.debug_bounds("bottom-panels") {
            assert_eq!(row.top(), canvas.bottom());
            assert_eq!(row.bottom(), controls.top());
        } else {
            assert_eq!(controls.top(), canvas.bottom());
        }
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
                let t = e
                    .workspace
                    .secondary
                    .test_tab_mut(e.active_word().unwrap())
                    .unwrap();
                assert!((t.session().units().pt_per_unit() - 72. / 2.54).abs() < 0.001);
                t.viewport_mut().view.zoom = crate::Zoom::Scale(zoom);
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
            let doc = &editor.read(cx).word().unwrap().session().doc;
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
    assert_eq!(strip.right(), ruler.right());
    assert_eq!(
        strip.top(),
        px(::ui::chrome::TITLEBAR_HEIGHT + ::ui::chrome::TOOLBAR_HEIGHT)
    );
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
    view.update(|_, cx| assert_eq!(editor.read(cx).active_word().unwrap().0, 1));
    let close = view.debug_bounds("word-document-close-2").unwrap();
    view.simulate_click(close.center(), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).workspace.secondary.len(), 1);
        assert_eq!(editor.read(cx).active_word().unwrap().0, 1);
    });
}

#[gpui::test]
fn more_pickers_replace_the_menu_on_the_first_frame(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let color = ("Font color…", "word-color-palette");
    let highlight = ("Text highlight color…", "word-highlight-palette");
    let bullet_library = ("Bullet Library…", "word-list-gallery");
    let numbering_library = ("Numbering Library…", "word-list-gallery");
    let multilevel_list = ("Multilevel List…", "word-list-gallery");
    let inset = px(6.);
    for (width, height, reduced, (label, selector)) in [
        (320., 640., false, color),
        (360., 420., true, color),
        (320., 640., true, highlight),
        (640., 460., false, highlight),
        (900., 740., false, highlight),
        (390., 740., false, bullet_library),
        (926., 740., true, numbering_library),
        (926., 740., false, multilevel_list),
    ] {
        view.update(|_, cx| cx.set_reduce_motion(reduced));
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let button = view.debug_bounds("word-more").unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        draw(&mut view);
        let position = select_menu_item_by_label(&mut view, label).center();
        let menu = view.debug_bounds("menu-panel").unwrap();
        view.simulate_mouse_move(position, None, Modifiers::default());
        view.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
        // Dispatch the release without letting the test executor draw extra frames.
        view.update(|w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
        });
        draw(&mut view);
        let picker = view.debug_bounds(selector).unwrap_or_else(|| {
            panic!(
                "missing {selector} on first frame at {width}, menu {menu:?}, row {position:?}, panel {:?}",
                view.debug_bounds("menu-panel")
            )
        });
        let panel = view.debug_bounds("menu-panel").unwrap();
        assert_eq!(panel.origin, menu.origin, "{selector} at {width}");
        assert_eq!(panel.size.width, menu.size.width);
        assert!(panel.bottom() <= px(height));
        assert_eq!(picker.left(), menu.left() + inset);
        assert_eq!(picker.right(), menu.right() - inset);
        let back = view.debug_bounds("word-more-back").unwrap();
        assert_eq!(back.top(), menu.top() + inset);
        assert_eq!(picker.top(), back.bottom());
        view.simulate_click(back.center(), Modifiers::default());
        draw(&mut view);
        assert!(view.debug_bounds(selector).is_none());
        assert!(view.debug_bounds("word-more-back").is_none());
        // Clear any hover on the row that appeared under the back button.
        view.simulate_mouse_move(button.center(), None, Modifiers::default());
        draw(&mut view);
        // Back transfers keyboard focus to More without closing the popup.
        select_menu_item_by_label(&mut view, label);
        assert_eq!(view.debug_bounds("menu-panel"), Some(menu));
        view.simulate_keystrokes("enter");
        draw(&mut view);
        assert!(
            view.debug_bounds(selector).is_some(),
            "could not reopen {selector} at {width}"
        );
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds(selector).is_none());
        view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));
    }
}

#[gpui::test]
fn word_underline_flyout_applies_the_sample_and_remembers_it(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Underline;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut()
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
            cx.notify();
        });
    });
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), Modifiers::default());
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let check = |v: &mut VisualTestContext, style| {
        v.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            assert_eq!(session.selected_text(), "First");
            assert_eq!(
                session.doc.body[0].as_para().unwrap().runs[0]
                    .props
                    .underline,
                Some(style)
            );
        });
    };
    for (sample, style) in [
        ("Single underline", Underline::Single),
        ("Double underline", Underline::Double),
        ("Thick underline", Underline::Thick),
        ("Dotted underline", Underline::Dotted),
        ("Dashed underline", Underline::Dash),
        ("Dot-dash underline", Underline::DotDash),
        ("Dot-dot-dash underline", Underline::DotDotDash),
        ("Wavy underline", Underline::Wave),
    ] {
        click(&mut view, "format.underline-corner");
        assert!(view.debug_bounds("menu-panel").is_some());
        click(&mut view, sample);
        assert!(view.debug_bounds("menu-panel").is_none());
        check(&mut view, style);
    }
    click(&mut view, "word-undo");
    check(&mut view, Underline::DotDotDash);
    click(&mut view, "word-redo");
    check(&mut view, Underline::Wave);
    click(&mut view, "format.underline");
    check(&mut view, Underline::None);
    click(&mut view, "format.underline");
    check(&mut view, Underline::Wave);
    let at = view.debug_bounds("format.underline").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    check(&mut view, Underline::Wave);
    click(&mut view, "Thick underline");
    check(&mut view, Underline::Thick);
    // The pointer can move straight from a held tool to the desired style.
    view.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let dotted = view.debug_bounds("Dotted underline").unwrap().center();
    view.simulate_mouse_move(dotted, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(dotted, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    check(&mut view, Underline::Dotted);
    click(&mut view, "format.underline-corner");
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("Dotted underline").is_none());
    check(&mut view, Underline::Dotted);
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    view.run_until_parked();
    click(&mut view, "Dashed underline");
    check(&mut view, Underline::Dash);
    view.simulate_resize(size(px(620.), px(740.)));
    click(&mut view, "format.underline-corner");
    view.simulate_keystrokes("down down enter");
    view.run_until_parked();
    check(&mut view, Underline::Double);
    view.simulate_resize(size(px(390.), px(740.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Underline");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    check(&mut view, Underline::None);
}

#[gpui::test]
fn word_highlight_palette_applies_only_native_highlights(cx: &mut TestAppContext) {
    use skaf_docs::doc::props::Highlight;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_accessibility_activation();
    view.simulate_resize(size(px(1380.), px(800.)));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.test_word_mut()
                .unwrap()
                .session_mut()
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
            cx.notify();
        })
    });
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |v: &mut VisualTestContext, name: &'static str| {
        draw(v);
        let bounds = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        draw(v);
    };
    let check = |v: &mut VisualTestContext, expected: Highlight| {
        v.update(|w, cx| {
            let e = editor.read(cx);
            let session = e.word().unwrap().session();
            assert!(e.focus.is_focused(w));
            assert_eq!(session.selected_text(), "First");
            let props = &session.doc.body[0].as_para().unwrap().runs[0].props;
            assert_eq!(props.highlight.unwrap_or_default(), expected);
            assert_eq!(props.color, None);
            assert_eq!(props.shading, None);
        });
    };
    click(&mut view, "word-highlight");
    check(&mut view, Highlight::Yellow);
    let tool = view.debug_bounds("word-highlight").unwrap();
    assert_eq!(
        view.debug_bounds("word-highlight-picker")
            .unwrap()
            .bottom_right(),
        tool.bottom_right()
    );
    view.simulate_mouse_down(tool.center(), MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(tool.center(), MouseButton::Right, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-highlight-palette").is_some());
    let tree = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let nodes = tree["nodes"].as_object().unwrap();
    for color in Highlight::ALL {
        assert!(
            nodes
                .values()
                .any(|node| node["aria"]["label"] == color.name()),
            "missing {color:?}"
        );
    }
    click(&mut view, "word-highlight-cyan");
    check(&mut view, Highlight::Turquoise);
    click(&mut view, "word-undo");
    check(&mut view, Highlight::Yellow);
    view.simulate_mouse_down(tool.center(), MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(400));
    draw(&mut view);
    view.simulate_mouse_up(tool.center(), MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-highlight-palette").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    check(&mut view, Highlight::Yellow);
    click(&mut view, "word-highlight");
    check(&mut view, Highlight::Turquoise);
    view.update(|_, cx| {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("highlight.docx");
        let doc = &editor.read(cx).word().unwrap().session().doc;
        skaf_docs::Storage::default()
            .save(&path, doc, true)
            .unwrap();
        let (_, saved) = skaf_docs::Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved.body[0].as_para().unwrap().runs[0].props.highlight,
            Some(Highlight::Turquoise)
        );
    });
    click(&mut view, "word-highlight-picker");
    click(&mut view, "word-highlight-contrast");
    click(&mut view, "word-highlight-black");
    assert!(view.debug_bounds("word-highlight-palette").is_some());
    click(&mut view, "word-highlight-none");
    check(&mut view, Highlight::None);
    view.simulate_resize(size(px(320.), px(640.)));
    click(&mut view, "word-more");
    select_menu_item_by_label(&mut view, "Text highlight color…");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let palette = view.debug_bounds("word-highlight-palette").unwrap();
    assert!(palette.left() >= px(0.) && palette.right() <= px(320.));
    click(&mut view, "word-highlight-yellow");
    check(&mut view, Highlight::Yellow);
}
