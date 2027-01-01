use super::*;

#[cfg(debug_assertions)]
#[gpui::test]
fn toolbar_switches_after_applying_text(cx: &mut TestAppContext) {
    let (editor, mut view) = text_toolbar_view(cx);
    let page_point = |view: &mut VisualTestContext, y| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            e.page_bounds.get().origin + point(px(80. * e.scale), px(y * e.scale))
        })
    };
    let first = page_point(&mut view, 110.);
    view.simulate_click(first, Modifiers::default());
    view.simulate_keystrokes("a b c");
    let text_tool = view
        .debug_bounds("Text · Add, edit or move  T")
        .unwrap()
        .center();
    view.simulate_click(text_tool, Modifiers::default());
    view.update(|w, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Clicking the active Text tool closed the draft");
        };
        assert!(e.text_input_focused(w, cx));
        assert_eq!(draft.input.read(cx).value().as_str(), "abc");
        assert!(e.notices.toast().is_none());
    });
    let pan_tool = view.debug_bounds("Pan  H").unwrap().center();
    view.simulate_click(pan_tool, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.tool, Tool::Pan);
        assert!(!e.content.is_editing());
        assert_eq!(e.doc().unwrap().text_blocks(0)[0].text, "abc");
    });

    view.simulate_click(text_tool, Modifiers::default());
    let second = page_point(&mut view, 210.);
    view.simulate_click(second, Modifiers::default());
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("x").unwrap(), cx));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Missing second text draft");
            };
            assert!(draft.preview.checking());
            e.dispatch(Command::Mode(Tool::Highlight), w, cx);
            e.dispatch(Command::Mode(Tool::Select), w, cx);
            assert_eq!(e.tool, Tool::Text);
        });
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.tool, Tool::Select);
            assert!(!e.content.is_editing());
            let doc = e.doc().unwrap();
            assert!(doc.text_blocks(0).iter().any(|block| block.text == "x"));
            assert_eq!(doc.undo_depth(), 2);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().text_blocks(0)[0].text, "abc");
        });
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn document_controls_apply_text_before_acting(cx: &mut TestAppContext) {
    use crate::{Form, Panel, document};
    use gpui::Focusable as _;

    let (editor, mut view) = text_toolbar_view(cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Controls.pdf");
    let id = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let id = e.pdf_active().unwrap();
            document::save(&mut e.workspace.primary.session, id, &path).unwrap();
            id
        })
    });
    let click = |view: &mut VisualTestContext, control| {
        let position = view.debug_bounds(control).unwrap().center();
        view.simulate_click(position, Modifiers::default());
    };
    let start_draft = |view: &mut VisualTestContext, y| {
        click(view, "Text · Add, edit or move  T");
        // The previous page's backdrop intercepts clicks during navigation.
        // A same-page draft raster can still accept input while refreshing.
        // Synchronize only the setup, never the keystroke/command pair.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let position = loop {
            view.run_until_parked();
            let target = view.update(|w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                assert_eq!(e.tool, Tool::Text);
                assert!(e.preview.error().is_none(), "page rendering failed");
                e.inventory()
                    .map(|_| e.page_bounds.get().origin + point(px(80. * e.scale), px(y * e.scale)))
            });
            if let Some(position) = target
                && view.debug_bounds("page-backdrop").is_none()
            {
                break position;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "text target unavailable at {y}, inventory ready = {}",
                target.is_some()
            );
            std::thread::yield_now();
        };
        view.simulate_click(position, Modifiers::default());
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert!(
                e.text_input_focused(w, cx),
                "draft at {y} did not receive focus"
            );
        });
    };
    let has_text = |view: &mut VisualTestContext, page, text| {
        view.run_until_parked();
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.content.continuation.command().is_none());
            assert!(
                editor
                    .doc()
                    .unwrap()
                    .text_blocks(page)
                    .iter()
                    .any(|b| b.text == text),
                "missing {text:?} on page {page} after command completion"
            );
        });
    };

    start_draft(&mut view, 90.);
    view.simulate_keystrokes("a");
    click(&mut view, "save");
    view.update(|_, cx| assert!(!editor.read(cx).doc().unwrap().dirty));
    let mut saved = document::session();
    let bytes = std::sync::Arc::new(std::fs::read(&path).unwrap());
    let saved_id = saved.open("Controls.pdf", None, bytes, None).unwrap();
    assert_eq!(saved.get(saved_id).unwrap().text_blocks(0)[0].text, "a");

    start_draft(&mut view, 150.);
    let find = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("b").unwrap(), cx));
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse(find).unwrap(), cx));
    has_text(&mut view, 0, "b");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert_eq!(e.panel, Some(Panel::Search));
        assert!(e.find_ui.search.read(cx).focus_handle(cx).is_focused(w));
    });

    start_draft(&mut view, 210.);
    view.simulate_keystrokes("c");
    click(&mut view, "comments");
    has_text(&mut view, 0, "c");
    view.update(|_, cx| assert_eq!(editor.read(cx).panel, Some(Panel::Comments)));

    start_draft(&mut view, 270.);
    view.simulate_keystrokes("d");
    click(&mut view, "next");
    has_text(&mut view, 0, "d");
    view.update(|_, cx| assert_eq!(editor.read(cx).page(), 1));

    start_draft(&mut view, 90.);
    view.simulate_keystrokes("e");
    view.update(|_, cx| {
        let Some(Draft::Text(draft)) = editor.read(cx).content.draft.as_ref() else {
            panic!("missing draft before opening document search")
        };
        assert_eq!(draft.input.read(cx).value().as_str(), "e");
    });
    click(&mut view, "titlebar-document");
    has_text(&mut view, 1, "e");
    view.update(|w, cx| w.draw(cx).clear(cx));
    click(&mut view, "new-document");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::NewFile)
            ));
            e.dispatch(Command::Dismiss, w, cx);
        });
    });

    start_draft(&mut view, 150.);
    let depth = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.content.effects.clear();
            e.doc().unwrap().undo_depth()
        })
    });
    // Dispatch Close before the preview worker can finish. The prompt must
    // wait for the edit, even when the previous page is already dirty.
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("f").unwrap(), cx));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Close(id), w, cx);
            assert!(e.dialog.is_none() && e.content.effects.is_empty());
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
            assert!(
                matches!(e.content.continuation.command().map(|pending| &pending.command),
            Some(Command::Close(target)) if *target == id)
            );
        })
    });
    has_text(&mut view, 1, "f");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.pdf_active(), Some(id));
        assert_eq!(e.page(),1);
        assert_eq!(e.doc().unwrap().undo_depth(),depth+1);
        assert!(matches!(e.content.effects.as_slice(),
            [(Command::Close(target), active, 1, at)] if *target == id && *active == id && *at == depth+1));
        assert!(matches!(
            e.dialog.as_ref().map(|d| &d.form),
            Some(Form::Close(crate::ClosePlan::Tabs(_)))
        ));
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn a_pending_text_edit_and_delayed_save_stay_with_the_original_tab(cx: &mut TestAppContext) {
    let (editor, mut view) = text_toolbar_view(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edited.pdf");
    let (origin, other, at) = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        editor.update(cx, |e, _| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(500., 620., 1)
                .unwrap();
            let other = e
                .workspace
                .primary
                .session
                .open_new("Other.pdf", bytes)
                .unwrap();
            let at = e.page_bounds.get().origin + point(px(80. * e.scale), px(110. * e.scale));
            (e.id().unwrap(), other, at)
        })
    });
    view.simulate_click(at, Modifiers::default());
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("a").unwrap(), cx));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Switch(origin), w, cx);
            assert!(e.content.is_editing());
            e.dispatch(Command::Switch(other), w, cx);
            assert_eq!(e.pdf_active(), Some(origin));
            assert!(
                matches!(e.content.continuation.command().map(|p| &p.command),
            Some(Command::Switch(id)) if *id == other)
            );
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.pdf_active(), Some(other));
            assert!(e.content.continuation.command().is_none());
            assert!(e.doc().unwrap().text_blocks(0).is_empty());
            e.dispatch(Command::Switch(origin), w, cx);
            assert_eq!(e.doc().unwrap().text_blocks(0)[0].text, "a");
            e.dispatch(Command::Save(false), w, cx);
            e.dispatch(Command::Switch(other), w, cx);
            assert_eq!(e.pdf_active(), Some(other));
        })
    });
    assert!(!path.exists());
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.pdf_active(), Some(other));
        assert!(e.dialog.is_none() && e.doc().unwrap().path.is_none());
        assert!(e.doc().unwrap().text_blocks(0).is_empty());
        assert!(!e.workspace.primary.session.get(origin).unwrap().dirty);
    });
    let mut check = crate::document::session();
    let id = check
        .open(
            "edited.pdf",
            None,
            std::sync::Arc::new(std::fs::read(path).unwrap()),
            None,
        )
        .unwrap();
    let saved = check.get(id).unwrap();
    assert_eq!(saved.info.pages.len(), 2);
    assert_eq!(saved.text_blocks(0).len(), 1);
    assert_eq!(saved.text_blocks(0)[0].text, "a");
}

#[cfg(debug_assertions)]
#[gpui::test]
fn deferred_commands_ignore_another_document_or_page(cx: &mut TestAppContext) {
    use crate::Panel;
    let (editor, mut view) = text_toolbar_view(cx);
    let at = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        e.page_bounds.get().origin + point(px(80. * e.scale), px(110. * e.scale))
    });
    view.simulate_click(at, Modifiers::default());
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("a").unwrap(), cx));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let origin = e.id().unwrap();
            e.content.effects.clear();
            // Navigation normally waits. Hold real captures outside the slot so
            // we can deliver them to the receiver after changing the target.
            let held = [false, true].map(|other_doc| {
                e.dispatch(Command::TogglePanel(Panel::Comments), w, cx);
                let pending = e.content.continuation.take_command().unwrap();
                assert_eq!(pending.document.0, origin);
                assert_eq!(pending.page, 0);
                (other_doc, pending)
            });
            e.content.clear();
            for (other_doc, pending) in held {
                if other_doc {
                    let bytes = e
                        .workspace
                        .primary
                        .session
                        .create_blank(500., 620., 1)
                        .unwrap();
                    let id = e
                        .workspace
                        .primary
                        .session
                        .open_new("Other.pdf", bytes)
                        .unwrap();
                    e.switch(Some(id), cx);
                } else {
                    e.goto(1, cx);
                }
                assert_eq!(e.pdf_active() != Some(origin), other_doc);
                assert_eq!(e.page(), usize::from(!other_doc));
                let state = |e: &Editor| {
                    let doc = e.doc().unwrap();
                    (
                        e.pdf_active(),
                        e.page(),
                        e.selection.clone(),
                        e.panel,
                        e.tool,
                        doc.undo_depth(),
                        doc.edit_generation(),
                    )
                };
                let before = state(e);
                let isolated_focus = cx.focus_handle();
                w.focus(&isolated_focus, cx);
                assert!(isolated_focus.is_focused(w));
                pending.resume(e, w, cx);
                assert_eq!(state(e), before);
                assert!(isolated_focus.is_focused(w));
                assert!(e.content.effects.is_empty() && e.content.continuation.command().is_none());
            }
        });
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.content.effects.is_empty() && e.content.continuation.command().is_none());
        assert_ne!(e.panel, Some(Panel::Comments));
        assert_eq!(e.doc().unwrap().undo_depth(), 0);
    });
}
