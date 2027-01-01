use super::*;

#[gpui::test]
fn pdf_and_docs_share_the_strip_above_the_canvas(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1200.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        draw(v);
    };
    for width in [360., 1200.] {
        view.simulate_resize(size(px(width), px(760.)));
        draw(&mut view);
        let strip = view.debug_bounds("document-strip").unwrap();
        let canvas = view.update(|_, cx| editor.read(cx).canvas_scroll.bounds());
        assert_eq!(strip.left(), canvas.left());
        assert_eq!(strip.right(), canvas.right());
        assert_eq!(strip.bottom() + px(1.), canvas.top());
        let tab = view.debug_bounds("active-tab").unwrap();
        let close = view.debug_bounds("pdf-document-close-1").unwrap();
        assert_eq!(tab.left(), strip.left());
        assert!(close.center().x > tab.center().x);
        assert!(strip.contains(&tab.center()));
    }
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(crate::FileFormat::Docs), w, cx)
        })
    });
    draw(&mut view);
    click(&mut view, "pdf-document-1");
    assert!(view.update(|_, cx| editor.read(cx).doc().is_some()));
    click(&mut view, "word-document-1");
    assert!(view.update(|_, cx| editor.read(cx).word().is_some()));
    click(&mut view, "pdf-document-1");
    click(&mut view, "pdf-document-close-1");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.workspace.primary.session.docs().is_empty());
        assert!(e.word().is_some());
    });
}

#[gpui::test]
fn overflow_menu_reveals_pdf_and_word_tabs_and_hides_when_they_fit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(360.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| {
        v.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
    };
    draw(&mut view);
    assert!(view.debug_bounds("document-overflow").is_none());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            for _ in 0..3 {
                e.dispatch(Command::New(crate::FileFormat::Docs), w, cx);
            }
        });
    });
    draw(&mut view);
    let choose = |v: &mut VisualTestContext, keys| {
        let button = v.debug_bounds("document-overflow").unwrap();
        let strip = v.debug_bounds("document-strip").unwrap();
        let active = v.debug_bounds("active-tab").unwrap();
        assert_eq!(button.left(), strip.right() + px(1.));
        assert_eq!(button.top(), strip.top());
        assert_eq!(button.bottom(), strip.bottom());
        assert!(active.left() >= strip.left() && active.right() <= strip.right());
        v.simulate_click(button.center(), Modifiers::default());
        draw(v);
        assert!(v.debug_bounds("menu-panel").is_some());
        v.simulate_keystrokes(keys);
        draw(v);
        assert!(v.debug_bounds("menu-panel").is_none());
    };
    let fades = |v: &mut VisualTestContext| {
        let strip = v.debug_bounds("document-strip").unwrap();
        v.update(|w, _| {
            let bounds = strip.scale(w.scale_factor());
            let edge = |left: bool| {
                w.rendered_scene().quads.iter().any(|q| {
                    q.background.as_solid().is_none()
                        && q.bounds.top() == bounds.top()
                        && q.bounds.bottom() == bounds.bottom()
                        && if left {
                            q.bounds.left() == bounds.left()
                        } else {
                            q.bounds.right() == bounds.right()
                        }
                })
            };
            (edge(true), edge(false))
        })
    };
    assert_eq!(fades(&mut view), (true, false));
    let button = view.debug_bounds("document-overflow").unwrap();
    let last = view.debug_bounds("active-tab").unwrap();
    view.update(|w, cx| {
        let line = editor.read(cx).colors().line.into();
        let divider_at = |x| {
            let sample = point(x, last.center().y).scale(w.scale_factor());
            w.rendered_scene().quads.iter().any(|q| {
                q.background.as_solid() == Some(line)
                    && q.bounds.contains(&sample)
                    && q.content_mask.bounds.contains(&sample)
            })
        };
        assert!(!divider_at(last.right() - px(0.5)));
        assert!(divider_at(last.right() + px(0.5)));
    });
    view.simulate_mouse_move(button.center(), None, Modifiers::default());
    draw(&mut view);
    view.update(|w, cx| {
        let hover = editor.read(cx).colors().hover;
        assert!(w.rendered_scene().quads.iter().any(|q| {
            q.bounds == button.scale(w.scale_factor())
                && q.background.as_solid() == Some(hover.into())
                && q.corner_radii == Default::default()
        }));
    });
    choose(&mut view, "down enter");
    assert!(view.update(|_, cx| editor.read(cx).doc().is_some()));
    assert_eq!(fades(&mut view), (false, true));
    view.update(|_, cx| cx.set_reduce_motion(false));
    choose(&mut view, "up enter");
    assert_eq!(
        view.update(|_, cx| editor.read(cx).active_word().unwrap().0),
        3
    );
    let strip = view.debug_bounds("document-strip").unwrap();
    let start = view.debug_bounds("pdf-document-1").unwrap().left();
    assert_eq!(start, strip.left());
    view.executor().advance_clock(Duration::from_millis(75));
    draw(&mut view);
    let midway = view.debug_bounds("pdf-document-1").unwrap().left();
    assert!(midway < start);
    assert_eq!(fades(&mut view), (true, true));
    view.executor().advance_clock(Duration::from_millis(200));
    draw(&mut view);
    assert!(view.debug_bounds("pdf-document-1").unwrap().left() < midway);
    assert_eq!(fades(&mut view), (true, false));
    assert_eq!(
        view.debug_bounds("active-tab").unwrap().right(),
        strip.right()
    );

    view.update(|_, cx| cx.set_reduce_motion(true));
    view.simulate_resize(size(px(1400.), px(760.)));
    draw(&mut view);
    assert!(view.debug_bounds("document-overflow").is_none());
    assert_eq!(fades(&mut view), (false, false));
    view.simulate_resize(size(px(360.), px(760.)));
    draw(&mut view);
    assert!(view.debug_bounds("document-overflow").is_some());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn fullscreen_titlebar_reclaims_the_window_controls_space(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let window = cx.open_window(size(px(1060.), px(760.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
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
        assert_eq!(tab, normal[1]);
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
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
        for id in [preceding, "add-image", "search", "tools"] {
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

#[test]
fn only_the_four_overflow_tools_move_out_of_the_regular_toolbar() {
    use crate::Tool::*;

    for (tool, overflows) in [
        (Select, false),
        (Move, false),
        (Pan, false),
        (Text, false),
        (Highlight, false),
        (Underline, true),
        (Pen, false),
        (Note, false),
        (QrCode, true),
        (Box, true),
        (Sign, true),
        (EditText, false),
        (EditImage, false),
    ] {
        assert_eq!(super::super::overflow_tool(tool), overflows, "{tool:?}");
    }
}

fn button_state(view: &mut VisualTestContext, label: &str) -> serde_json::Value {
    let json = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
    tree["nodes"]
        .as_object()
        .unwrap()
        .values()
        .map(|node| &node["aria"])
        .find(|aria| aria["role"] == "Button" && aria["label"] == label)
        .unwrap_or_else(|| panic!("missing accessible button {label}"))
        .clone()
}

#[gpui::test]
fn titlebar_theme_button_cycles_from_system_and_saves_each_mode(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(900.), px(640.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.simulate_accessibility_activation();
    let system_dark = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        matches!(
            cx.window_appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        )
    });
    button_state(&mut view, "Theme, System. Switch to Light");
    for (label, system, dark) in [
        ("Theme, Light. Switch to Dark", false, false),
        ("Theme, Dark. Switch to System", false, true),
        ("Theme, System. Switch to Light", true, system_dark),
    ] {
        let trigger = view.debug_bounds("theme").unwrap();
        view.simulate_click(trigger.center(), Modifiers::default());
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let editor = editor.read(cx);
            assert_eq!(editor.prefs.follow_system, system);
            assert_eq!(editor.colors().dark, dark);
            let saved = Preferences::load();
            assert_eq!(saved.follow_system, system);
            if !system {
                assert_eq!(saved.dark, dark);
            }
        });
        assert!(view.debug_bounds("menu-panel").is_none());
        button_state(&mut view, label);
    }
    view.dispatch_action(crate::ToggleTheme);
    assert!(!Preferences::load().follow_system);
    view.dispatch_action(crate::UseSystemTheme);
    assert!(Preferences::load().follow_system);
}

#[gpui::test]
fn toolbar_routes_grid_navigation_and_respects_workspace_state(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(970.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.simulate_accessibility_activation();
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(view);
    };
    let click = |view: &mut VisualTestContext, id| {
        let button = view.debug_bounds(id).unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    let pages = view.update(|_, cx| editor.read(cx).count());
    for id in ["undo", "redo"] {
        click(&mut view, id);
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            assert_eq!(e.count(), pages);
        });
    }
    dispatch(&mut view, Command::Blank);
    view.update(|_, cx| assert_eq!(editor.read(cx).count(), pages + 1));
    click(&mut view, "undo");
    view.update(|_, cx| assert_eq!(editor.read(cx).count(), pages));
    click(&mut view, "redo");
    view.update(|_, cx| assert_eq!(editor.read(cx).count(), pages + 1));

    dispatch(&mut view, Command::Grid);
    let select = "Select text or move marks  V";
    assert_eq!(button_state(&mut view, select)["selected"], false);
    view.simulate_resize(size(px(639.), px(760.)));
    draw(&mut view);
    button_state(&mut view, "Page actions");
    click(&mut view, "left");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.grid() && e.compact_drawers.navigation());
    });
    let active = view.update(|_, cx| editor.read(cx).pdf_active().unwrap());
    view.simulate_resize(size(px(600.), px(740.)));
    draw(&mut view);
    assert!(view.debug_bounds("left-drawer").is_some());
    dispatch(&mut view, Command::Ask(crate::Form::CompactTools));
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_some()));
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none() && e.compact_drawers.navigation() && e.grid());
    });
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert_eq!(e.pdf_active(), Some(active));
        assert!(!e.compact_drawers.navigation() && e.grid() && e.focus.is_focused(w));
    });
    view.simulate_resize(size(px(640.), px(760.)));
    draw(&mut view);
    button_state(&mut view, "Return to reader");
    click(&mut view, "left");
    view.update(|_, cx| assert!(!editor.read(cx).grid()));

    view.simulate_resize(size(px(970.), px(760.)));
    draw(&mut view);
    assert_eq!(button_state(&mut view, select)["selected"], true);
    dispatch(&mut view, Command::TogglePanel(crate::Panel::Studio));
    view.update(|_, cx| assert!(editor.read(cx).in_studio()));
    assert_eq!(button_state(&mut view, select)["selected"], false);
    dispatch(&mut view, Command::Home);
    view.update(|_, cx| assert!(editor.read(cx).doc().is_none()));
    assert!(view.debug_bounds(select).is_none());
    assert!(view.debug_bounds("add-image").is_none());
}

#[gpui::test]
fn toolbar_breakpoints_preserve_tool_selection_and_menu_focus(cx: &mut TestAppContext) {
    use crate::{Form, Tool};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(969.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.simulate_accessibility_activation();
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let click = |view: &mut VisualTestContext, id| {
        let target = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(target.center(), Modifiers::default());
        draw(view);
    };
    let assert_reader = |view: &mut VisualTestContext, tool| {
        view.update(|w, cx| {
            let editor = editor.read(cx);
            assert_eq!(editor.tool, tool);
            assert!(editor.dialog.is_none());
            assert!(editor.focus.is_focused(w));
        });
    };

    draw(&mut view);
    click(&mut view, "Pan  H");
    assert_reader(&mut view, Tool::Pan);
    assert_eq!(button_state(&mut view, "Pan  H")["selected"], true);
    assert_eq!(button_state(&mut view, "More")["selected"], false);

    click(&mut view, "more-tools");
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::More)
        ));
    });
    assert_eq!(button_state(&mut view, "Underline    U")["selected"], true);
    click(&mut view, "run-0");
    assert_reader(&mut view, Tool::Underline);

    for (width, direct_modes, more, find_width) in [
        (411., false, Some("Choose tool"), Some(44.)),
        (412., false, Some("Choose tool"), Some(44.)),
        (639., false, Some("Choose tool"), Some(44.)),
        (640., false, Some("Choose tool"), Some(44.)),
        (723., false, Some("Choose tool"), Some(44.)),
        (724., true, Some("More"), Some(32.)),
        (759., true, Some("More"), Some(32.)),
        (760., true, Some("More"), Some(32.)),
        (889., true, Some("More"), Some(32.)),
        (890., true, Some("More"), None),
        (969., true, Some("More"), None),
        (970., true, None, None),
        (1039., true, None, None),
        (1040., true, None, None),
    ] {
        view.simulate_resize(size(px(width), px(760.)));
        draw(&mut view);
        assert_eq!(
            view.debug_bounds("Pan  H").is_some(),
            direct_modes,
            "{width}px"
        );
        assert_eq!(
            view.debug_bounds("more-tools").is_some(),
            more.is_some(),
            "{width}px"
        );
        for id in [
            "Underline  U",
            "Rectangle  R · Adds a mark. Underlying text stays readable.",
            "Add or edit QR code  Q",
            "Draw signature · editable ink  S",
        ] {
            assert_eq!(
                view.debug_bounds(id).is_some(),
                more.is_none(),
                "{id} at {width}px"
            );
        }
        assert!(view.debug_bounds("open").is_none(), "{width}px");
        button_state(&mut view, "Find");
        let find = view.debug_bounds("search").unwrap();
        if let Some(expected) = find_width {
            assert_eq!(find.size.width, px(expected), "Find at {width}px");
        } else {
            assert!(find.size.width > px(32.), "Find at {width}px");
        }
        assert_eq!(view.debug_bounds("add-image").is_some(), width >= 412.);
        if more.is_none() {
            let qr = view.debug_bounds("Add or edit QR code  Q").unwrap();
            let sign = view
                .debug_bounds("Draw signature · editable ink  S")
                .unwrap();
            assert!(qr.right() <= sign.left());
        }
        match more {
            Some("More") => assert_eq!(button_state(&mut view, "More")["selected"], true),
            Some(label) => {
                button_state(&mut view, label);
            }
            None => assert_eq!(button_state(&mut view, "Underline  U")["selected"], true),
        }
    }

    click(&mut view, "print");
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::Print)
        ));
    });
    view.simulate_keystrokes("escape");
    view.simulate_resize(size(px(411.), px(760.)));
    draw(&mut view);
    click(&mut view, "more-tools");
    button_state(&mut view, "Add image");
    view.simulate_keystrokes("escape");
    draw(&mut view);
    view.simulate_resize(size(px(412.), px(760.)));
    draw(&mut view);
    click(&mut view, "add-image");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        None
    });
    view.run_until_parked();
    view.simulate_resize(size(px(723.), px(760.)));
    draw(&mut view);
    click(&mut view, "more-tools");
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::CompactTools)
        ));
    });
    view.simulate_keystrokes("escape");
    assert_reader(&mut view, Tool::Underline);
    draw(&mut view);
    click(&mut view, "more-tools");
    view.simulate_keystrokes("down enter");
    assert_reader(&mut view, Tool::Pan);
}

#[gpui::test]
fn titlebar_document_search_switches_tabs_and_opens_recents(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("Ledger")
        .join("Quarterly report.pdf");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    let mut editor = None;
    let window = cx.open_window(size(px(1120.), px(740.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        view.update(cx, |e, cx| {
            std::fs::write(&path, e.doc().unwrap().bytes.as_slice()).unwrap();
            e.prefs.recent = vec![path.clone()];
            e.dispatch(Command::New(crate::FileFormat::Docs), w, cx);
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.simulate_accessibility_activation();
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        draw(v);
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        draw(v);
    };
    draw(&mut view);
    button_state(&mut view, "Document 1.docx — Search documents");
    click(&mut view, "titlebar-document");
    let card = view.debug_bounds("dialog-card").unwrap();
    assert_eq!(card.top(), px(::ui::chrome::TITLEBAR_HEIGHT));
    assert!(view.debug_bounds("document-result-1").is_some());
    assert!(view.debug_bounds("document-result-2").is_none());
    view.simulate_keystrokes("down t s t enter");
    draw(&mut view);
    button_state(&mut view, "Test document.pdf — Search documents");
    click(&mut view, "titlebar-document");
    view.simulate_keystrokes("down enter");
    view.run_until_parked();
    draw(&mut view);
    button_state(&mut view, "Quarterly report.pdf — Search documents");
    click(&mut view, "titlebar-document");
    // The active file also exists in history. Only the two other tabs belong here.
    assert!(view.debug_bounds("document-result-2").is_none());
    click(&mut view, "document-result-1");
    button_state(&mut view, "Document 1.docx — Search documents");
    click(&mut view, "titlebar-document");
    assert!(view.debug_bounds("document-result-2").is_none());
    view.simulate_keystrokes("l e d g e r");
    draw(&mut view);
    assert!(view.debug_bounds("document-result-0").is_some());
    assert!(view.debug_bounds("document-result-1").is_none());
    view.simulate_keystrokes("z z z z z z enter");
    draw(&mut view);
    assert!(view.debug_bounds("documents-empty").is_some());
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none() && e.focus.is_focused(w));
        assert_eq!(e.workspace.primary.session.docs().len(), 2);
        assert!(e.word().is_some());
    });
    click(&mut view, "titlebar-document");
    view.simulate_keystrokes("p d f");
    draw(&mut view);
    let field = view
        .debug_bounds("document-search-field")
        .unwrap()
        .inset(px(::ui::FIELD_GUTTER));
    let close = view.debug_bounds("dismiss").unwrap();
    assert_eq!(field.intersect(&close), close);
    assert_eq!(field.center().y, close.center().y);
    click(&mut view, "dismiss");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none() && e.focus.is_focused(w));
        assert!(e.word().is_some());
    });
    view.simulate_resize(size(px(320.), px(530.)));
    click(&mut view, "titlebar-document");
    let open = view.debug_bounds("browse-documents").unwrap();
    let new = view.debug_bounds("new-document").unwrap();
    assert_eq!(open.center().y, new.center().y);
    assert!(
        new.right() <= open.left()
            && open.right() <= view.debug_bounds("dialog-card").unwrap().right()
    );
    click(&mut view, "new-document");
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(crate::Form::NewFile)
        ));
    });
    view.simulate_keystrokes("escape");
    click(&mut view, "titlebar-document");
    click(&mut view, "browse-documents");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    view.run_until_parked();
}

#[gpui::test]
fn document_picker_shortcuts_work_from_the_search_field(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(920.), px(620.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let show = |v: &mut VisualTestContext| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let title = v.debug_bounds("titlebar-document").unwrap();
        v.simulate_click(title.center(), Modifiers::default());
        v.simulate_keystrokes("p d f");
    };
    let (new_key, open_key, new_hint, open_hint) = if cfg!(target_os = "macos") {
        ("cmd-n", "cmd-o", "kbd:cmd-n", "kbd:cmd-o")
    } else {
        ("ctrl-n", "ctrl-o", "kbd:ctrl-n", "kbd:ctrl-o")
    };
    show(&mut view);
    view.update(|w, cx| w.draw(cx).clear(cx));
    for (key, id) in [(new_hint, "new-document"), (open_hint, "browse-documents")] {
        let hint = view.debug_bounds(key).unwrap();
        let button = view.debug_bounds(id).unwrap();
        assert_eq!(hint.intersect(&button), hint);
    }
    view.simulate_keystrokes(new_key);
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("run-0").is_some());
    assert!(view.debug_bounds("document-search-field").is_none());
    view.simulate_keystrokes("escape");
    show(&mut view);
    view.simulate_keystrokes(open_key);
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    view.run_until_parked();
    assert!(view.debug_bounds("dialog-card").is_none());
}

#[gpui::test]
fn long_titlebar_document_leaves_the_window_controls_accessible(cx: &mut TestAppContext) {
    cx.update(::ui::init);
    let window = cx.open_window(size(px(1200.), px(700.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        view.update(cx, |e, cx| {
            let pdf = e
                .workspace
                .primary
                .session
                .create_blank(612., 792., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new(format!("{}review.pdf", "Annual ".repeat(30)), pdf)
                .unwrap();
            e.switch(Some(id), cx);
        });
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for width in [320., 360., 520., 760., 1120., 1600.] {
        view.simulate_resize(size(px(width), px(700.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("new-tab").is_none());
        let mut right = px(0.);
        for id in [
            "home",
            "print",
            "save",
            "titlebar-document",
            "commands",
            "titlebar-focus",
            "theme",
            "titlebar-settings",
        ] {
            if width < 520. && matches!(id, "titlebar-focus" | "theme" | "titlebar-settings") {
                continue;
            }
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                bounds.left() >= right
                    && bounds.right() <= px(width)
                    && bounds.top() >= px(0.)
                    && bounds.bottom() < px(::ui::chrome::TITLEBAR_HEIGHT),
                "{id} at {width}: {bounds:?}"
            );
            if matches!(id, "home" | "print" | "save") {
                let target = if width < 760. { px(32.) } else { px(24.) };
                assert_eq!(bounds.size, size(target, target), "{id} at {width}px");
            }
            if id == "titlebar-document" {
                assert!(bounds.size.width >= px(80.), "{width}: {bounds:?}");
                if width >= 1120. {
                    assert!(
                        (bounds.center().x - px(width / 2.)).abs() <= px(1.),
                        "{width}: {bounds:?}"
                    );
                }
            }
            right = bounds.right();
        }
    }
}

#[gpui::test]
fn status_bar_stays_visible_in_docs_and_pdf(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1200.), px(760.)), |w, cx| {
        // A profile saved before the dock became permanent must not hide it.
        let prefs: Preferences = serde_json::from_str(
            r#"{"reading":{"auto_hide_page_toolbar":true,"always_show_focus_toolbar":false,"continuous":false}}"#,
        ).unwrap();
        assert!(!prefs.reading.continuous);
        let view = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, id: &'static str| {
        let target = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(target.center(), Modifiers::default());
        draw(v);
    };
    let idle = |v: &mut VisualTestContext| {
        v.simulate_mouse_move(point(px(520.), px(300.)), None, Modifiers::default());
        v.executor().advance_clock(Duration::from_secs(3));
        draw(v);
    };
    draw(&mut view);
    idle(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_some());
    view.dispatch_action(crate::NewDocument);
    draw(&mut view);
    let bar = view.debug_bounds("word-page-toolbar").unwrap();
    assert_eq!(
        view.debug_bounds("word-canvas").unwrap().bottom(),
        bar.top()
    );
    assert!(view.debug_bounds("page-toolbar-auto-hide").is_none());
    idle(&mut view);
    assert_eq!(view.debug_bounds("word-page-toolbar"), Some(bar));
    click(&mut view, "page-view");
    idle(&mut view);
    assert!(view.debug_bounds("menu-panel").is_some());
    assert!(view.debug_bounds("word-page-toolbar").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    idle(&mut view);
    assert_eq!(view.debug_bounds("word-page-toolbar"), Some(bar));
    view.update(|w, cx| {
        assert!(
            w.is_action_available(&crate::GoToPage, cx),
            "focus after menu dismissal: {:?}",
            w.focused(cx)
        );
    });
    view.dispatch_action(crate::GoToPage);
    draw(&mut view);
    assert!(view.debug_bounds("word-jump").is_some());
    idle(&mut view);
    assert!(view.debug_bounds("word-jump").is_some());
    assert!(view.update(|w, cx| {
        editor
            .read(cx)
            .word()
            .unwrap()
            .page_input()
            .focus_handle(cx)
            .is_focused(w)
    }));
    view.simulate_keystrokes("escape");
    draw(&mut view);

    click(&mut view, "pdf-document-1");
    assert!(view.debug_bounds("page-toolbar").is_some());
    idle(&mut view);
    assert_eq!(view.debug_bounds("page-toolbar"), Some(bar));
    click(&mut view, "canvas-alignment");
    idle(&mut view);
    assert!(view.debug_bounds("menu-panel").is_some());
    assert!(view.debug_bounds("page-toolbar").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    view.simulate_resize(size(px(360.), px(760.)));
    draw(&mut view);
    assert!(view.debug_bounds("page-toolbar-auto-hide").is_none());
    click(&mut view, "zoom");
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    idle(&mut view);
    assert!(view.debug_bounds("page-toolbar").is_some());
}

#[gpui::test]
fn toolbar_alignment_repositions_pdf_and_docs_tools_without_overlap(cx: &mut TestAppContext) {
    use ::ui::chrome::ToolbarAlignment;

    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1400.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let set_alignment = |v: &mut VisualTestContext, alignment: ToolbarAlignment| {
        v.update(|_, cx| ::ui::chrome::set_toolbar_alignment(alignment, cx));
        draw(v);
    };
    let check_order = |v: &mut VisualTestContext,
                       width: f32,
                       leading: &'static str,
                       first_tool: &'static str,
                       last_tool: &'static str,
                       trailing: &'static str,
                       alignment: ToolbarAlignment,
                       assert_centered: bool| {
        let lead = v
            .debug_bounds(leading)
            .unwrap_or_else(|| panic!("missing {leading}"));
        let first = v
            .debug_bounds(first_tool)
            .unwrap_or_else(|| panic!("missing {first_tool}"));
        let last = v
            .debug_bounds(last_tool)
            .unwrap_or_else(|| panic!("missing {last_tool}"));
        let trail = v
            .debug_bounds(trailing)
            .unwrap_or_else(|| panic!("missing {trailing}"));
        assert!(
            lead.right() <= first.left()
                && last.right() <= trail.left()
                && trail.right() <= px(width),
            "{alignment:?} at {width}px: lead={lead:?}, first={first:?}, last={last:?}, trail={trail:?}"
        );
        let left_gap = first.left() - lead.right();
        let right_gap = trail.left() - last.right();
        match alignment {
            ToolbarAlignment::Left => assert!(left_gap < right_gap, "{alignment:?} at {width}px"),
            ToolbarAlignment::Right => assert!(right_gap < left_gap, "{alignment:?} at {width}px"),
            ToolbarAlignment::Center if assert_centered => {
                let group_center = (first.left() + last.right()) * 0.5;
                assert!(
                    (group_center - px(width * 0.5)).abs() <= px(2.),
                    "expected centered at {width}px, got {group_center:?}"
                );
            }
            ToolbarAlignment::Center => {}
        }
    };

    for alignment in ToolbarAlignment::ALL {
        set_alignment(&mut view, alignment);
        check_order(
            &mut view,
            1400.,
            "redo",
            "Select text or move marks  V",
            "Draw signature · editable ink  S",
            "search",
            alignment,
            true,
        );
    }

    view.simulate_resize(size(px(412.), px(760.)));
    for alignment in ToolbarAlignment::ALL {
        set_alignment(&mut view, alignment);
        check_order(
            &mut view,
            412.,
            "left",
            "more-tools",
            "add-image",
            "search",
            alignment,
            true,
        );
    }

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(crate::FileFormat::Docs), w, cx)
        })
    });
    for (width, assert_centered) in [(1600., true), (1280., false)] {
        view.simulate_resize(size(px(width), px(760.)));
        for alignment in ToolbarAlignment::ALL {
            set_alignment(&mut view, alignment);
            check_order(
                &mut view,
                width,
                "word-redo",
                "word-font",
                "word-more",
                "word-search",
                alignment,
                assert_centered,
            );
        }
    }
}
