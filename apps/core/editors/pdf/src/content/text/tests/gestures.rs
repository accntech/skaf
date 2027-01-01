use super::*;

#[cfg(debug_assertions)]
#[gpui::test]
fn text_drag_mode_moves_and_deletes_blocks_without_typing(cx: &mut TestAppContext) {
    use crate::Edit;
    use gpui::{Focusable as _, MouseButton};
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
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
                .open_new("Text.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            for (text, y) in [("Text to move", 460.), ("Neighbor", 240.)] {
                e.edit(
                    Edit::AddText {
                        page: 0,
                        text: skaf_pdf_engine::AddedText {
                            rect: [60., y, 260., y + 30.],
                            text: text.into(),
                            size: 20.,
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
            }
            e.dispatch(Command::Mode(Tool::Text), w, cx);
            e.prepare_content_targets(cx);
        });
    });
    let pos = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let doc = e.doc().unwrap();
            let block = doc
                .text_blocks(0)
                .into_iter()
                .find(|b| b.text == "Text to move")
                .unwrap();
            let [l, b, r, t] = block.rect;
            let [x, y] = doc.info.pages[0].user_to_view_f64((l + r) / 2., (b + t) / 2.);
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        })
    };

    let mods = Modifiers::default();
    let origin = pos(&mut view);
    view.simulate_click(origin, mods);
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Expected a text edit draft");
        };
        let input = d.input.clone();
        assert!(input.read(cx).focus_handle(cx).is_focused(w));
        super::super::select(&input, 1, 1, cx);
    });
    view.simulate_keystrokes("backspace");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!("Expected a text edit draft");
        };
        assert_eq!(d.input.read(cx).value().as_str(), "ext to move");
        assert_eq!(e.doc().unwrap().text_blocks(0).len(), 2);
    });

    let click_mode = |view: &mut VisualTestContext, id| {
        let button = view.debug_bounds(id).unwrap().center();
        view.simulate_click(button, mods);
    };
    click_mode(&mut view, "text-mode-drag");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.text_drag_mode() && e.focus.is_focused(w));
    });
    click_mode(&mut view, "text-mode-edit");
    view.update(|w, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!("Expected the same text edit draft");
        };
        assert!(d.input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(d.input.read(cx).value().as_str(), "ext to move");
    });
    click_mode(&mut view, "text-mode-drag");
    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    let delete_and_undo = |view: &mut VisualTestContext, key| {
        view.simulate_keystrokes(key);
        view.update(|_, cx| {
            let e = editor.read(cx);
            let blocks = e.doc().unwrap().text_blocks(0);
            assert_eq!(blocks.len(), 1);
            assert_eq!(blocks[0].text, "Neighbor");
            assert!(e.dialog.is_none() && e.content.draft.is_none());
            assert!(matches!(e.notices.notice_action(), Some(Command::Undo)));
        });
        view.simulate_keystrokes(undo);
    };
    delete_and_undo(&mut view, "backspace");

    let origin = pos(&mut view);
    let offset = point(px(58.), px(42.));
    let destination = origin + offset;
    view.simulate_mouse_down(origin, MouseButton::Left, mods);
    view.simulate_mouse_move(destination, MouseButton::Left, mods);
    view.simulate_mouse_up(destination, MouseButton::Left, mods);
    let moved = pos(&mut view);
    assert!((moved.x - origin.x - offset.x).abs() < px(2.));
    assert!((moved.y - origin.y - offset.y).abs() < px(2.));

    view.simulate_click(moved, mods);
    delete_and_undo(&mut view, "delete");
    assert!((pos(&mut view).x - moved.x).abs() < px(2.));
}

#[gpui::test]
fn drag_text_handles_commit_each_adjustment_and_keep_selection(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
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
                .open_new("Handles.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::Text), w, cx);
            e.prepare_content_targets(cx);
        });
        w.draw(cx).clear(cx);
    });
    view.run_until_parked();
    let pos = |view: &mut VisualTestContext, [x, y]: [f64; 2]| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        })
    };
    let area = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Missing text selection")
            };
            assert!(d.preview.error().is_none(), "{:?}", d.preview.error());
            (d.area, 1. / f64::from(e.scale))
        })
    };
    let drag = |view: &mut VisualTestContext, from, to| {
        let from = pos(view, from);
        let to = pos(view, to);
        let mods = Modifiers::default();
        view.simulate_mouse_down(from, MouseButton::Left, mods);
        view.simulate_mouse_move(to, MouseButton::Left, mods);
        view.simulate_mouse_up(to, MouseButton::Left, mods);
        view.run_until_parked();
    };
    let click = pos(&mut view, [90., 205.]);
    view.simulate_click(click, Modifiers::default());
    view.simulate_keystrokes("a b c");
    let (before, pt) = area(&mut view);
    let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
    let bottom = before.outline(pt).grip([0, 1]);
    drag(&mut view, bottom, [bottom[0], bottom[1] + 38.]);
    let (taller, pt) = area(&mut view);
    assert!((taller.size[1] - before.size[1] - 38.).abs() < 0.1);
    let border = taller.outline(pt);
    let at = border.world([border.size[0] * 0.25, 0.]);
    drag(&mut view, at, [at[0] + 13., at[1] + 25.]);
    let (moved, pt) = area(&mut view);
    assert!((moved.center[0] - taller.center[0] - 13.).abs() < 0.1);
    assert!((moved.center[1] - taller.center[1] - 25.).abs() < 0.1);
    let rotate = moved.outline(pt).rotation_handle(pt, [500., 620.]).1;
    let handle = pos(&mut view, rotate);
    let halfway = [moved.center[0] + 18., moved.center[1] - 36.];
    let destination = [moved.center[0] + 36., moved.center[1] - 36.];
    let end = pos(&mut view, destination);
    let mods = Modifiers::default();
    view.simulate_mouse_down(handle, MouseButton::Left, mods);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            // Both moves arrive before the renderer gets to finish the first one.
            e.text_move(halfway, false, w, cx);
            e.text_move(destination, false, w, cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Missing text during rotation");
            };
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
            assert!(d.preview.checking());
            assert!((d.area.angle - 45.).abs() < 0.01);
            assert_eq!(d.visible_area(), moved);
        });
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Missing text after rotation preview");
        };
        assert_eq!(d.visible_area(), d.area);
        assert!((d.angle() - 45.).abs() < 0.01);
        let block = &d.preview.result().unwrap().after.blocks[0];
        assert!((d.angle() + block.rotation).abs() < 0.01);
    });
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    let (turned, pt) = area(&mut view);
    assert!((turned.angle - 45.).abs() < 0.01);
    let right = turned.outline(pt).grip([1, 0]);
    drag(&mut view, right, right);
    view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth + 3));
    drag(&mut view, right, [right[0] + 14., right[1] + 14.]);
    let (wider, _) = area(&mut view);
    assert!((wider.size[0] - turned.size[0] - 14. * 2_f64.sqrt()).abs() < 0.01);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 4);
            let block = &e.doc().unwrap().text_blocks(0)[0];
            assert_eq!(block.text, "abc");
            assert!((block.rotation + 45.).abs() < 0.01);
            e.dispatch(Command::Undo, w, cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Undo closed the text inspector");
            };
            assert_eq!(d.area, turned);
            assert!((e.doc().unwrap().text_blocks(0)[0].rotation + 45.).abs() < 0.01);
            e.dispatch(Command::Undo, w, cx);
            assert!(e.doc().unwrap().text_blocks(0)[0].rotation.abs() < 0.01);
            e.dispatch(Command::Undo, w, cx);
            e.dispatch(Command::Undo, w, cx);
            assert!(e.doc().unwrap().text_blocks(0).is_empty());
        })
    });
}
