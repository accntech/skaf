use super::*;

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
        assert!(e.grid && e.compact_navigation_open);
    });
    let active = view.update(|_, cx| editor.read(cx).active.unwrap());
    view.simulate_resize(size(px(600.), px(740.)));
    draw(&mut view);
    assert!(view.debug_bounds("left-drawer").is_some());
    dispatch(&mut view, Command::Ask(crate::Form::CompactTools));
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_some()));
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none() && e.compact_navigation_open && e.grid);
    });
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert_eq!(e.active, Some(active));
        assert!(!e.compact_navigation_open && e.grid && e.focus.is_focused(w));
    });
    view.simulate_resize(size(px(640.), px(760.)));
    draw(&mut view);
    button_state(&mut view, "Return to reader");
    click(&mut view, "left");
    view.update(|_, cx| assert!(!editor.read(cx).grid));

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
        (759., false, Some("Choose tool"), Some(44.)),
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
        let find = view.debug_bounds("search").unwrap();
        if let Some(find_width) = find_width {
            assert_eq!(find.size.width, px(find_width), "{width}px");
        } else {
            assert!(find.size.width > px(32.), "{width}px");
        }
        button_state(&mut view, "Find");
        for id in ["open", "save"] {
            let button = view.debug_bounds(id).unwrap();
            if let Some(expected) = find_width {
                assert_eq!(button.size.width, px(expected), "{id} at {width}px");
            } else {
                assert!(button.size.width > px(32.), "{id} at {width}px");
            }
        }
        assert_eq!(view.debug_bounds("add-image").is_some(), width >= 412.);
        assert_eq!(view.debug_bounds("print").is_some(), width >= 1040.);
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
    button_state(&mut view, "Add image…");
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
    view.simulate_resize(size(px(759.), px(760.)));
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
