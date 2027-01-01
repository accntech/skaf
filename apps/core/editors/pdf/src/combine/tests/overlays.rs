use super::super::{CombinePhase, OverlayState};
use super::*;

fn empty_workspace(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    combine_with_preferences(
        cx,
        Preferences {
            startup: crate::preferences::Startup::Home,
            ..Default::default()
        },
    )
}

#[gpui::test]
fn sources_menu_routes_pickers_across_the_compact_boundary(cx: &mut TestAppContext) {
    let (editor, mut view) = empty_workspace(cx);
    let mut compact_top = None;
    for width in [759., 760.] {
        view.simulate_resize(size(px(width), px(630.)));
        for (button, folders) in [("combine-menu-file", false), ("combine-menu-folder", true)] {
            click(&mut view, "combine-sources-0");
            let menu = view.debug_bounds("combine-menu-file").unwrap();
            assert!(menu.left() >= px(0.) && menu.right() <= px(width));
            if width == 759. {
                compact_top = Some(menu.top());
            } else {
                assert_eq!(menu.top(), compact_top.unwrap() + px(4.));
            }
            click(&mut view, "combine-menu-open");
            view.update(|_, cx| {
                assert!(
                    editor.read(cx).combine.as_ref().unwrap().overlay() == Some(Overlay::Sources)
                );
            });
            click(&mut view, button);
            assert!(cx.did_prompt_for_paths());
            cx.simulate_path_prompt_response(|options| {
                assert_eq!(
                    (options.files, options.directories, options.multiple),
                    (!folders, folders, true)
                );
                None
            });
            view.run_until_parked();
            view.update(|_, cx| {
                let ws = editor.read(cx).combine.as_ref().unwrap();
                assert!(ws.overlay().is_none() && !ws.choosing());
                assert!(ws.items.is_empty() && ws.sources.is_empty() && ws.error.is_none());
            });
        }
    }
}

#[gpui::test]
fn open_files_filters_sources_and_adds_only_selected_tabs(cx: &mut TestAppContext) {
    let (editor, mut view) = empty_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Disk.pdf");
    let bytes = document::session().create_blank(300., 400., 1).unwrap();
    std::fs::write(&path, bytes.as_slice()).unwrap();
    let [first, second] = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let ids = ["First.pdf", "Second.pdf"].map(|name| {
                e.workspace
                    .primary
                    .session
                    .open_new(name, bytes.clone())
                    .unwrap()
            });
            cx.notify();
            ids
        })
    });
    // This fresh session numbers the two independent, pathless documents 1 and 2.
    assert_eq!((first.0, second.0), (1, 2));
    click(&mut view, "combine-empty-open");
    draw(&mut view);
    assert!(view.debug_bounds("combine-open-files-dialog").is_some());
    assert!(view.debug_bounds("combine-overlay-close-0").is_none());
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.open_selection, [first, second].into());
    });
    click(&mut view, "combine-open-doc-1");
    click(&mut view, "combine-open-doc-2");
    click(&mut view, "combine-open-confirm");
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert!(ws.overlay() == Some(Overlay::OpenFiles) && ws.open_selection.is_empty());
    });
    click(&mut view, "combine-open-doc-2");
    click(&mut view, "combine-open-cancel");
    view.update(|_, cx| assert!(editor.read(cx).combine.as_ref().unwrap().sources.is_empty()));
    click(&mut view, "combine-sources-0");
    click(&mut view, "combine-menu-open");
    click(&mut view, "combine-open-doc-2");
    click(&mut view, "combine-open-confirm");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let ws = e.combine.as_ref().unwrap();
            assert_eq!(ws.sources.len(), 1);
            assert_eq!(ws.sources[&0].doc, Some(first));
            assert!(ws.sources[&0].path.is_none());
            e.add_combine_paths(vec![path.clone()], w, cx);
            e.workspace
                .primary
                .session
                .open(
                    "Disk.pdf",
                    Some(path.to_string_lossy().into_owned()),
                    bytes,
                    None,
                )
                .unwrap();
        });
    });
    view.run_until_parked();
    click(&mut view, "combine-sources-0");
    click(&mut view, "combine-menu-open");
    assert!(view.debug_bounds("combine-open-doc-1").is_none());
    assert!(view.debug_bounds("combine-open-doc-2").is_some());
    assert!(view.debug_bounds("combine-open-doc-3").is_none());
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.open_selection, [second].into());
        assert!(ws.sources[&1].doc.is_none());
        assert_eq!(ws.sources[&1].path.as_ref(), Some(&path));
    });
    click(&mut view, "combine-open-confirm");
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.sources.len(), 3);
        assert_eq!(ws.sources[&2].doc, Some(second));
        assert!(
            ws.sources
                .values()
                .all(|s| matches!(s.status, SourceStatus::Ready(_)))
        );
    });
}

#[gpui::test]
fn combine_option_sections_toggle_independently_from_home(cx: &mut TestAppContext) {
    let (_, mut view) = empty_workspace(cx);
    click(&mut view, "combine-options-0");
    draw(&mut view);
    assert!(view.debug_bounds("combine-options-dialog").is_some());
    assert!(view.debug_bounds("combine-overlay-close-0").is_some());
    assert!(view.debug_bounds("combine-open-cancel").is_none());
    click(&mut view, "combine-section-output");
    draw(&mut view);
    assert!(view.debug_bounds("combine-reduce").is_none());
    assert!(view.debug_bounds("combine-skip").is_some());
    click(&mut view, "combine-section-output");
    click(&mut view, "combine-section-sources");
    draw(&mut view);
    assert!(view.debug_bounds("combine-reduce").is_some());
    assert!(view.debug_bounds("combine-skip").is_none());
    click(&mut view, "combine-options-done");
}

#[test]
fn capture_combine_workspace() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_PDF_SCREENSHOTS") else {
        return Ok(());
    };
    for (name, overlay, width, height, dark) in [
        ("combine-empty", None, 926., 700., true),
        ("combine-empty-compact", None, 390., 740., false),
        ("combine-options", Some(Overlay::Options), 926., 880., false),
        (
            "combine-options-compact",
            Some(Overlay::Options),
            390.,
            740.,
            true,
        ),
        (
            "combine-open-files",
            Some(Overlay::OpenFiles),
            926.,
            880.,
            false,
        ),
        (
            "combine-open-files-compact",
            Some(Overlay::OpenFiles),
            390.,
            740.,
            true,
        ),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(::ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            ::ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(width), px(height)), |w, cx| {
            let prefs = Preferences {
                follow_system: false,
                dark,
                ..Default::default()
            };
            let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            view.update(cx, |e, cx| {
                e.dispatch(Command::Pick(Pick::Combine), w, cx);
                if overlay == Some(Overlay::OpenFiles) {
                    let bytes = document::session().create_blank(300., 400., 1).unwrap();
                    for name in ["First.pdf", "Second.pdf"] {
                        e.workspace
                            .primary
                            .session
                            .open_new(name, bytes.clone())
                            .unwrap();
                    }
                }
                if let Some(overlay) = overlay {
                    e.show_combine_overlay(overlay, w, cx);
                }
            });
            cx.new(|cx| Root::new(view, w, cx))
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("{name}.png")))?;
    }
    Ok(())
}

#[gpui::test]
fn options_save_on_done_escape_and_backdrop_and_feed_the_next_merge(cx: &mut TestAppContext) {
    let (editor, mut view) = empty_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let ready = folder.path().join("Ready.pdf");
    let failed = folder.path().join("Broken.pdf");
    std::fs::write(
        &ready,
        document::session()
            .create_blank(300., 400., 1)
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    std::fs::write(&failed, b"broken").unwrap();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.prefs.persist().unwrap();
            e.add_combine_paths(vec![ready, failed], w, cx);
        })
    });
    view.run_until_parked();
    let flags = |o: super::super::Options| (o.reduce_size, o.skip_unavailable);
    let mut before = (false, false);
    for (toggle, expected) in [
        ("combine-reduce", (true, false)),
        ("combine-skip", (true, true)),
        ("combine-reduce", (false, true)),
    ] {
        click(&mut view, "combine-options-0");
        click(&mut view, toggle);
        assert_eq!(flags(Preferences::load().combine), before);
        match expected {
            (true, false) => click(&mut view, "combine-options-done"),
            (true, true) => view.simulate_keystrokes("escape"),
            _ => view.simulate_click(point(px(8.), px(300.)), Modifiers::default()),
        }
        view.run_until_parked();
        assert_eq!(flags(Preferences::load().combine), expected);
        view.update(|_, cx| {
            let e = editor.read(cx);
            let ws = e.combine.as_ref().unwrap();
            assert!(ws.overlay().is_none() && ws.error.is_none());
            assert_eq!(flags(e.prefs.combine), expected);
            let plan = ws.merge_plan().unwrap();
            assert_eq!(flags(plan.options), expected);
            assert_eq!((plan.skipped, plan.inputs.len()), (1, 1));
            assert_eq!(ws.can_combine(), expected.1);
        });
        before = expected;
    }
}

#[gpui::test]
fn overlays_trap_focus_restore_the_opener_and_obey_merge_lock(cx: &mut TestAppContext) {
    let (editor, mut view) = empty_workspace(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(300., 400., 1)
                .unwrap();
            e.workspace
                .primary
                .session
                .open_new("Open.pdf", bytes)
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    // Pointer down focuses the button before pointer up opens the menu.
    let button = view.debug_bounds("combine-sources-0").unwrap().center();
    view.simulate_mouse_down(button, MouseButton::Left, Modifiers::default());
    let opener = view.update(|w, cx| w.focused(cx).unwrap());
    view.simulate_mouse_up(button, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    view.update(|w, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert!(!opener.is_focused(w) && ws.overlay_focus.contains_focused(w, cx));
    });
    let mut visited = Vec::new();
    click(&mut view, "combine-menu-open");
    for key in ["tab", "tab", "tab", "tab", "shift-tab"] {
        view.simulate_keystrokes(key);
        view.update(|w, cx| {
            let ws = editor.read(cx).combine.as_ref().unwrap();
            assert!(ws.overlay() == Some(Overlay::OpenFiles));
            assert!(ws.overlay_focus.contains_focused(w, cx));
            let focus = w.focused(cx).unwrap();
            if !visited.contains(&focus) {
                visited.push(focus);
            }
        });
    }
    assert!(visited.len() > 1, "Tab must move between controls");
    click(&mut view, "combine-open-cancel");
    view.update(|w, _| assert!(opener.is_focused(w)));
    click(&mut view, "combine-options-0");
    let card = view.debug_bounds("combine-options-done").unwrap();
    view.executor()
        .advance_clock(std::time::Duration::from_millis(48));
    draw(&mut view);
    assert_eq!(view.debug_bounds("combine-options-done"), Some(card));
    view.simulate_click(
        point(card.left() - px(16.), card.center().y),
        Modifiers::default(),
    );
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let ws = e.combine.as_mut().unwrap();
            assert!(ws.overlay() == Some(Overlay::Options));
            let OverlayState::Open { return_focus, .. } = &mut ws.overlay_state else {
                panic!("expected open options overlay");
            };
            *return_focus = None;
        })
    });
    view.simulate_click(point(px(8.), px(300.)), Modifiers::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let ws = e.combine.as_mut().unwrap();
            assert!(ws.focus.is_focused(w) && ws.overlay().is_none());
            ws.phase = CombinePhase::Combining;
            e.show_combine_overlay(Overlay::Options, w, cx);
            cx.notify();
        })
    });
    click(&mut view, "combine-options-0");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .combine
                .as_ref()
                .unwrap()
                .overlay()
                .is_none()
        )
    });
}

#[gpui::test]
fn combine_options_rise_into_place(cx: &mut TestAppContext) {
    let (_, mut view) = open_combine_workspace(cx);
    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "combine-options-0");
    let mut top = |ms| {
        view.executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        draw(&mut view);
        view.debug_bounds("combine-options-done").unwrap().top()
    };
    let start = top(0);
    let middle = top(48);
    let end = top(147);
    assert!(start > middle && middle > end);
    assert_eq!(start - end, px(12.));
}

#[gpui::test]
fn a_late_file_picker_cannot_add_sources_to_a_reopened_workspace(cx: &mut TestAppContext) {
    let (editor, mut view) = empty_workspace(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("picked.pdf");
    let bytes = document::session().create_blank(300., 400., 1).unwrap();
    std::fs::write(&file, bytes.as_slice()).unwrap();
    click(&mut view, "combine-empty-add");
    assert!(cx.did_prompt_for_paths());
    let current = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let previous = e.combine.as_ref().unwrap();
            assert!(previous.choosing());
            let id = previous.id;
            e.close_combine(cx);
            e.open_combine(w, cx);
            let current = e.combine.as_ref().unwrap().id;
            assert_ne!(current, id);
            current
        })
    });
    cx.simulate_path_prompt_response(|_| Some(vec![file]));
    view.run_until_parked();
    draw(&mut view);
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.id, current);
        assert!(ws.sources.is_empty() && ws.items.is_empty());
        assert!(!ws.choosing() && ws.error.is_none());
    });
    assert!(view.debug_bounds("combine-empty-add").is_some());
}
