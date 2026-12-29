use super::*;

#[cfg(debug_assertions)]
#[gpui::test]
fn comment_rows_select_reveal_and_protect_the_page_handles(cx: &mut TestAppContext) {
    use super::super::BoxControl;
    use crate::Edit;
    use gpui::{MouseDownEvent, point};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(900.), px(650.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let locked = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(612., 792., 2)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Select from comments.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.goto(1, cx);
            for (text, at) in [("Gate", [550., 80.]), ("Itinerary", [50., 700.])] {
                e.annotate(
                    Shape::Note {
                        at,
                        icon: skaf_pdf_engine::NoteIcon::Star,
                    },
                    text.into(),
                    None,
                    cx,
                )
                .unwrap();
            }
            let locked = e
                .doc()
                .unwrap()
                .info
                .annotations
                .iter()
                .find(|a| a.contents.as_deref() == Some("Itinerary"))
                .unwrap()
                .index;
            e.edit(
                Edit::LockAnnotation {
                    page: 1,
                    index: locked,
                    locked: true,
                },
                cx,
            )
            .unwrap();
            e.goto(0, cx);
            e.dispatch(Command::TogglePanel(Panel::Comments), w, cx);
            e.dispatch(Command::Actual, w, cx);
            locked
        })
    });
    view.run_until_parked();
    for (index, selector) in [
        (0, "comment-1-0"),
        (locked, "comment-1-2"),
        (0, "comment-1-0"),
    ] {
        let row = view
            .debug_bounds(selector)
            .expect("comment list remains visible");
        view.simulate_click(row.center(), Default::default());
        view.run_until_parked();
        // The test window has no display link to deliver the scheduled reveal.
        view.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert_eq!(e.page(), 1);
                assert_eq!(e.panel, Some(Panel::Comments));
                assert!(e.markup.inspector.is_none());
                let (selected, frame) = e.markup.movement.selected.expect("selected comment frame");
                assert_eq!(selected, index);
                let shape = frame.symbol.unwrap();
                let pt = 1. / f64::from(e.scale);
                let outline = shape.outline(pt);
                let knob = outline.rotation_handle(pt, frame.page).1;
                let screen = |[x, y]: [f64; 2]| {
                    e.page_bounds.get().origin
                        + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
                };
                let viewport = e.canvas_scroll.bounds();
                for at in [knob, outline.grip([-1, -1]), outline.grip([1, 1])] {
                    assert!(
                        viewport.contains(&screen(at)),
                        "handle at {:?} outside {viewport:?}",
                        screen(at)
                    );
                }
                let editable = index != locked;
                assert_eq!(
                    frame.pick(knob, e.scale),
                    editable.then_some(BoxControl::Rotate)
                );
                assert_eq!(
                    frame.pick(outline.grip([1, 0]), e.scale),
                    editable.then_some(BoxControl::Resize([1, 0]))
                );
                let down = MouseDownEvent {
                    position: screen(knob),
                    ..Default::default()
                };
                assert_eq!(e.begin_move(&down, w, cx), editable);
                e.markup.cancel_move(cx);
            });
        });
    }
    view.simulate_keystrokes("escape");
    view.update(|_, cx| assert!(editor.read(cx).markup.movement.selected.is_none()));
}

#[cfg(debug_assertions)]
#[gpui::test]
fn lock_commands_in_comments_and_inspector_survive_reopening(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(940.), px(700.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let blank = e
                .workspace
                .primary
                .session
                .create_blank(400., 500., 2)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Lock.pdf", blank)
                .unwrap();
            e.switch(Some(id), cx);
            e.goto(1, cx);
            e.annotate(
                Shape::Note {
                    at: [80., 350.],
                    icon: Default::default(),
                },
                "Schedule".into(),
                None,
                cx,
            )
            .unwrap();
            e.goto(0, cx);
            e.dispatch(Command::TogglePanel(Panel::Comments), w, cx);
        })
    });
    view.run_until_parked();
    let click = |view: &mut VisualTestContext, id| {
        let b = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(b.center(), Default::default());
        view.run_until_parked();
    };
    let locked = |e: &Editor| e.doc().unwrap().comment_props(1, 0).unwrap().locked;
    click(&mut view, "comment-actions");
    view.simulate_keystrokes("down down down enter");
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(locked(e));
        assert_eq!(e.page(), 0, "a menu action should not navigate");
    });
    click(&mut view, "comment-1-0");
    click(&mut view, "unlock-comment");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.page(), 1);
            assert!(!locked(e));
            assert_eq!(e.markup.selected_comment(e.doc(), 1), Some((1, 0)));
            e.format_existing(1, 0, w, cx).unwrap();
            cx.notify();
        })
    });
    view.run_until_parked();
    click(&mut view, "selection-lock");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(locked(e));
            assert!(e.markup.inspector.is_none());
            let bytes = e
                .workspace
                .primary
                .session
                .save_bytes(e.id().unwrap())
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open("Saved.pdf", None, bytes, None)
                .unwrap();
            e.switch(Some(id), cx);
            e.goto(1, cx);
            assert!(locked(e));
            assert!(e.format_existing(1, 0, w, cx).is_err());
            cx.notify();
        })
    });
    view.run_until_parked();
    let on_page = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let doc = e.doc().unwrap();
        let note = doc
            .info
            .annotations
            .iter()
            .find(|a| a.page == 1 && a.index == 0)
            .unwrap();
        let [l, t, r, b] = super::super::Frame::for_comment(doc, note).unwrap().bounds;
        e.page_bounds.get().origin
            + gpui::point(
                px((l + r) as f32 * e.scale / 2.),
                px((t + b) as f32 * e.scale / 2.),
            )
    });
    view.simulate_click(on_page, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.panel, Some(Panel::Comments));
        assert_eq!(e.markup.selected_comment(e.doc(), 1), Some((1, 0)));
        assert!(!e.markup.moving());
    });
    click(&mut view, "selection-lock");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(!locked(e));
            e.dispatch(Command::Undo, w, cx);
            assert!(locked(e));
            e.dispatch(Command::Redo, w, cx);
            assert!(!locked(e));
        })
    });
}

#[gpui::test]
fn lock_commands_cover_each_markup_tool_and_keep_pending_edits(cx: &mut TestAppContext) {
    use skaf_pdf_engine::Markup;
    cx.update(gpui_component::init);
    let mut entity = None;
    let window = cx.open_window(size(px(960.), px(730.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.unwrap().update(cx, |e, cx| {
            let blank = e
                .workspace
                .primary
                .session
                .create_blank(400., 500., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Marks.pdf", blank)
                .unwrap();
            e.switch(Some(id), cx);
            let text = |kind| Shape::TextMarkup {
                kind,
                quads: vec![[30., 100., 130., 100., 30., 85., 130., 85.]],
            };
            let strokes = || vec![vec![[50., 90.], [105., 60.]]];
            for (tool, shape) in [
                (Tool::Highlight, text(Markup::Highlight)),
                (Tool::Underline, text(Markup::Underline)),
                (
                    Tool::Box,
                    Shape::Rectangle {
                        rect: [20., 120., 100., 200.],
                    },
                ),
                (Tool::Pen, Shape::Ink { strokes: strokes() }),
                (Tool::Sign, Shape::Signature { strokes: strokes() }),
                (
                    Tool::Note,
                    Shape::Note {
                        at: [40., 315.],
                        icon: Default::default(),
                    },
                ),
            ] {
                let contents = if tool == Tool::Sign {
                    "Drawn signature (editable ink)"
                } else {
                    "Mark"
                };
                e.annotate(shape, contents.into(), None, cx).unwrap();
                let index = e
                    .doc()
                    .unwrap()
                    .info
                    .annotations
                    .iter()
                    .filter(|a| a.is_comment())
                    .map(|a| a.index)
                    .max()
                    .unwrap();
                e.format_existing(0, index, w, cx).unwrap();
                assert_eq!(e.markup.inspector.as_ref().unwrap().tool, tool);
                let (lock, locked, enabled) = e.selected_comment_lock(cx).unwrap();
                assert!(enabled && !locked);
                e.dispatch(lock, w, cx);
                assert!(e.doc().unwrap().comment_props(0, index).unwrap().locked);
                let (unlock, locked, enabled) = e.selected_comment_lock(cx).unwrap();
                assert!(enabled && locked);
                e.dispatch(unlock, w, cx);
                assert!(!e.doc().unwrap().comment_props(0, index).unwrap().locked);
            }
            e.format_existing(0, 0, w, cx).unwrap();
            e.markup.change(|a| a.style.opacity = 0.4, w, cx);
            let (command, _, enabled) = e.selected_comment_lock(cx).unwrap();
            assert!(!enabled);
            e.dispatch(command, w, cx);
            assert!(e.markup.draft_changed(cx));
            assert!(!e.doc().unwrap().comment_props(0, 0).unwrap().locked);
        })
    });
}
