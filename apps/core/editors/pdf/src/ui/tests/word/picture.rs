use super::*;
use skaf_docs::{
    Storage,
    doc::{Pos, para::InlineObject},
};

fn draw(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    let bounds = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    draw(view);
}

fn open(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor,cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session.run("insert.picture", &serde_json::json!({
                "width":160, "data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            })).unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    // The engine leaves a text caret immediately after a newly inserted picture.
    assert!(view.debug_bounds("word-picture-format").is_none());
    let sheet = view.debug_bounds("word-paper").unwrap();
    let center = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let layout = editor.test_word_mut().unwrap().session_mut().layout();
            let r = layout.object(&Pos::body(0, 0), 0).unwrap().rect;
            let scale = f32::from(sheet.size.width) / layout.pages[0].w;
            sheet.origin + point(px((r.x + r.w / 2.) * scale), px((r.y + r.h / 2.) * scale))
        })
    });
    view.simulate_click(center, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-picture-format").is_some());
    assert!(view.debug_bounds("word-caret").is_none());
    for id in [
        "frame-grip--1--1",
        "frame-grip-1--1",
        "frame-grip--1-1",
        "frame-grip-1-1",
    ] {
        assert!(view.debug_bounds(id).is_some());
    }
    (editor, view)
}

#[gpui::test]
fn word_picture_shadow_checks_before_its_bitmap_commits(cx: &mut TestAppContext) {
    use gpui::{InputEvent as _, MouseDownEvent, MouseUpEvent};

    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-adjust");
    let checkbox = view
        .debug_bounds("word-picture-outer-shadow")
        .unwrap()
        .center();
    let check = |w: &mut gpui::Window, cx: &mut gpui::App| {
        let modifiers = Modifiers::default();
        w.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Left,
                position: checkbox,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        w.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position: checkbox,
                modifiers,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    };
    let (revision, steps) = view.update(|w, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let before = (session.rev(), session.undo_history().len());
        check(w, cx);
        w.draw(cx).clear(cx);
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.rev(), before.0);
        assert!(
            !skaf_docs::picture_appearance::settings(session)
                .unwrap()
                .outer
                .enabled
        );
        before
    });
    // The fields below the checkbox become visible on the pending frame.
    assert!(
        view.debug_bounds("word-picture-outer-shadow-color")
            .is_some()
    );

    draw(&mut view);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_ne!(session.rev(), revision);
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(
            skaf_docs::picture_appearance::settings(session)
                .unwrap()
                .outer
                .enabled
        );
    });
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert!(
        view.debug_bounds("word-picture-outer-shadow-color")
            .is_none()
    );
    view.update(|w, cx| {
        check(w, cx);
        editor.update(cx, |e, cx| {
            e.dispatch(
                Command::Word(crate::word::Action::Run("picture.reset")),
                w,
                cx,
            )
        });
    });
    draw(&mut view);
    assert!(
        view.debug_bounds("word-picture-outer-shadow-color")
            .is_none()
    );
}

#[gpui::test]
fn word_picture_select_resize_cancel_undo_and_return_to_text(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let history = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .undo_history()
                .len()
        })
    };
    let steps = history(&mut view);
    let original = view.debug_bounds("picture-frame").unwrap();
    let start = view.debug_bounds("frame-grip-1-1").unwrap().center();
    let end = start + point(px(36.), px(12.));
    let mods = Modifiers::default();
    for cancel in [true, false] {
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        draw(&mut view);
        let preview = view.debug_bounds("picture-frame").unwrap();
        assert!(preview.size.width > original.size.width + px(22.));
        assert_eq!(preview.size.width, preview.size.height);
        assert_eq!(history(&mut view), steps);
        if cancel {
            view.simulate_keystrokes("escape");
        }
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(
            view.debug_bounds("picture-frame").unwrap(),
            if cancel { original } else { preview }
        );
    }
    assert_eq!(history(&mut view), steps + 1);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(view.debug_bounds("picture-frame").unwrap(), original);
    let free = Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(start, MouseButton::Left, free);
    view.simulate_mouse_up(end, MouseButton::Left, free);
    draw(&mut view);
    let resized = view.debug_bounds("picture-frame").unwrap();
    assert!(resized.size.width > resized.size.height + px(22.));
    view.simulate_click(
        point(resized.right() + px(16.), resized.bottom() - px(3.)),
        mods,
    );
    draw(&mut view);
    assert!(view.debug_bounds("picture-frame").is_none());
    assert!(view.debug_bounds("word-picture-format").is_none());
    assert!(view.debug_bounds("word-panel-format").is_some());
    assert!(view.debug_bounds("word-caret").is_some());
}

fn two_drawings(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext, Pos, Pos) {
    use serde_json::json;
    use skaf_docs::{Selection, doc::StoryRef};

    let (editor, mut view) = open(cx);
    let (picture, shape) = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":104.,"y":130.,"width":96.,"height":96.}),
                )
                .unwrap();
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
            session
                .run("insert.shape", &json!({"kind":"rectangle"}))
                .unwrap();
            session
                .run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":268.,"y":130.,"width":96.,"height":96.}),
                )
                .unwrap();
            let (shape, _) = skaf_docs::object_selection(session).unwrap();
            let picture = session
                .layout()
                .object_at_in(0, 152., 178., 0., StoryRef::Body)
                .unwrap()
                .pos();
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
            cx.notify();
            (picture, shape)
        })
    });
    draw(&mut view);
    (editor, view, picture, shape)
}

#[gpui::test]
fn word_picture_hover_uses_drawing_and_handle_cursors(cx: &mut TestAppContext) {
    use gpui::CursorStyle;
    use serde_json::json;
    use skaf_docs::{Selection, drawing};

    let (editor, mut view, picture, _) = two_drawings(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":picture}))
                .unwrap();
            session
                .run("arrange.rotation", &json!({"degrees":35}))
                .unwrap();
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
            cx.notify();
        })
    });
    draw(&mut view);

    let on_page = |view: &mut VisualTestContext, x: f32, y: f32| {
        let sheet = view.debug_bounds("word-paper").unwrap();
        let scale = view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let layout = editor.test_word_mut().unwrap().session_mut().layout();
                f32::from(sheet.size.width) / layout.pages[0].w
            })
        });
        sheet.origin + point(px(x * scale), px(y * scale))
    };
    let hover = |view: &mut VisualTestContext, cx: &mut TestAppContext, position, style| {
        view.simulate_mouse_move(position, None, Modifiers::default());
        draw(view);
        let cursor = cx.update(|cx| cx.debug_state()["windows"][0]["cursor_style"].clone());
        assert_eq!(cursor, json!(style));
    };
    let image = on_page(&mut view, 152., 178.);
    let text = on_page(&mut view, 85., 77.);
    hover(&mut view, cx, image, CursorStyle::OpenHand);
    assert!(view.debug_bounds("picture-frame").is_none());
    hover(&mut view, cx, text, CursorStyle::IBeam);

    view.simulate_click(image, Modifiers::default());
    draw(&mut view);
    let grip = view.debug_bounds("frame-grip--1--1").unwrap().center();
    let resize = crate::content::handles::Control::Resize([-1, -1]).cursor(35.);
    hover(&mut view, cx, grip, resize);
    let bounds = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .layout()
                .object(&picture, 0)
                .unwrap()
                .bounds()
        })
    });
    let outside = on_page(&mut view, bounds.x + 4., bounds.y + 4.);
    hover(&mut view, cx, outside, CursorStyle::IBeam);

    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run(drawing::LOCK_POSITION, &json!({"locked":true}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    let image = on_page(&mut view, 152., 178.);
    hover(&mut view, cx, image, CursorStyle::Arrow);
}

#[gpui::test]
fn word_picture_multiselects_drawings_from_the_canvas(cx: &mut TestAppContext) {
    let (editor, mut view, picture, shape) = two_drawings(cx);
    let center = |view: &mut VisualTestContext, pos: &Pos| {
        let sheet = view.debug_bounds("word-paper").unwrap();
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let layout = e.test_word_mut().unwrap().session_mut().layout();
                let scale = f32::from(sheet.size.width) / layout.pages[0].w;
                let r = layout.object(pos, 0).unwrap().rect;
                sheet.origin + point(px((r.x + r.w / 2.) * scale), px((r.y + r.h / 2.) * scale))
            })
        })
    };
    let selection = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            (
                skaf_docs::object_selection(session).map(|(pos, _)| pos),
                session.also_selected.clone(),
            )
        })
    };
    let plain = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..plain
    };
    let at = center(&mut view, &picture);
    view.simulate_click(at, plain);
    draw(&mut view);
    let shape_at = center(&mut view, &shape);
    let picture_at = center(&mut view, &picture);
    view.simulate_mouse_down(shape_at, MouseButton::Left, shift);
    view.simulate_mouse_move(shape_at + point(px(1.), px(1.)), MouseButton::Left, plain);
    view.simulate_mouse_up(shape_at, MouseButton::Left, shift);
    draw(&mut view);
    assert_eq!(
        selection(&mut view),
        (Some(picture.clone()), vec![shape.clone()])
    );
    for id in ["word-selected-object-0", "word-selected-object-1"] {
        assert!(view.debug_bounds(id).is_some());
    }
    assert!(view.debug_bounds("frame-grip-1-1").is_none());

    view.simulate_click(shape_at, shift);
    draw(&mut view);
    assert_eq!(selection(&mut view), (Some(picture.clone()), vec![]));
    assert!(view.debug_bounds("frame-grip-1-1").is_some());
    view.simulate_click(shape_at, shift);
    draw(&mut view);
    view.simulate_click(picture_at, shift);
    draw(&mut view);
    assert_eq!(selection(&mut view), (Some(shape.clone()), vec![]));

    let shortcut = view.update(|_, cx| {
        let mac = cx.platform_info().is_mac();
        Modifiers {
            platform: mac,
            control: !mac,
            ..plain
        }
    });
    view.simulate_click(picture_at, shortcut);
    draw(&mut view);
    assert_eq!(
        selection(&mut view),
        (Some(shape.clone()), vec![picture.clone()])
    );
    view.simulate_click(shape_at, plain);
    draw(&mut view);
    assert_eq!(selection(&mut view), (Some(shape), vec![]));
    view.simulate_click(picture_at, shift);
    draw(&mut view);
    let sheet = view.debug_bounds("word-paper").unwrap();
    view.simulate_click(sheet.origin + point(px(8.), px(8.)), plain);
    draw(&mut view);
    assert_eq!(selection(&mut view), (None, vec![]));
    assert!(view.debug_bounds("word-selected-object-0").is_none());
    assert!(view.debug_bounds("word-caret").is_some());
}

#[gpui::test]
fn word_picture_drags_selected_drawings_and_offers_group_and_lock_actions(cx: &mut TestAppContext) {
    use skaf_docs::drawing;

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let plain = Modifiers::default();
    let center = |view: &mut VisualTestContext, pos: &Pos| {
        let sheet = view.debug_bounds("word-paper").unwrap();
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let layout = e.test_word_mut().unwrap().session_mut().layout();
                let r = layout.object(pos, 0).unwrap().rect;
                let scale = f32::from(sheet.size.width) / layout.pages[0].w;
                sheet.origin + point(px((r.x + r.w / 2.) * scale), px((r.y + r.h / 2.) * scale))
            })
        })
    };
    let picture_at = center(&mut view, &picture);
    view.simulate_click(picture_at, plain);
    draw(&mut view);
    let shape_at = center(&mut view, &shape);
    view.simulate_click(
        shape_at,
        Modifiers {
            shift: true,
            ..plain
        },
    );
    draw(&mut view);
    let outlines = |view: &mut VisualTestContext| {
        ["word-selected-object-0", "word-selected-object-1"]
            .map(|id| view.debug_bounds(id).unwrap().center())
    };
    let history = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .undo_history()
                .len()
        })
    };
    let right_click = |view: &mut VisualTestContext, at| {
        view.simulate_mouse_down(at, MouseButton::Right, plain);
        view.simulate_mouse_up(at, MouseButton::Right, plain);
        draw(view);
    };
    let before = outlines(&mut view);
    let steps = history(&mut view);
    let delta = point(px(36.), px(26.));
    let end = before[1] + delta;
    view.simulate_mouse_down(before[1], MouseButton::Left, plain);
    view.simulate_mouse_move(end, MouseButton::Left, plain);
    draw(&mut view);
    assert_eq!(history(&mut view), steps);
    for (from, to) in before.into_iter().zip(outlines(&mut view)) {
        assert!((to - from - delta).magnitude() < 1.);
    }
    view.simulate_mouse_up(end, MouseButton::Left, plain);
    draw(&mut view);
    let moved = outlines(&mut view);
    for (from, to) in before.into_iter().zip(moved) {
        assert!((to - from - delta).magnitude() < 1.);
    }
    assert_eq!(history(&mut view), steps + 1);

    right_click(&mut view, moved[1]);
    click(&mut view, "word-drawing-lock");
    let locks = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            drawing::selection(session)
                .iter()
                .map(|pos| drawing::is_locked(session, pos))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(locks(&mut view), [true, true]);
    let locked = outlines(&mut view);
    view.simulate_mouse_down(locked[1], MouseButton::Left, plain);
    view.simulate_mouse_move(locked[1] + delta, MouseButton::Left, plain);
    view.simulate_mouse_up(locked[1] + delta, MouseButton::Left, plain);
    draw(&mut view);
    assert_eq!(outlines(&mut view), locked);

    right_click(&mut view, locked[0]);
    click(&mut view, "word-drawing-unlock");
    assert_eq!(locks(&mut view), [false, false]);
    let unlocked = outlines(&mut view);
    right_click(&mut view, unlocked[0]);
    click(&mut view, "word-drawing-group");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(matches!(skaf_docs::object_selection(session), Some((_, InlineObject::Group { children, .. })) if children.len() == 2));
    });
    let group = view.debug_bounds("picture-frame").unwrap().center();
    right_click(&mut view, group);
    click(&mut view, "word-drawing-ungroup");
    assert_eq!(locks(&mut view), [false, false]);
}

#[gpui::test]
fn word_picture_align_and_delete_act_on_every_selected_drawing(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::drawing;

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let picks = [picture, shape];
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            for pos in &picks {
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
            }
            cx.notify();
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let positions = picks
                    .each_ref()
                    .map(|pos| layout.object(pos, 0).map(|hit| hit.rect));
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    positions,
                    layout.pages[0].body,
                )
            })
        })
    };
    let (history, _, prior, _) = state(&mut view);
    click(&mut view, "word-picture-align-center");
    let (after_align, selected, aligned, body) = state(&mut view);
    assert_eq!(selected, picks);
    assert_eq!(after_align, history + 1);
    for (old, new) in prior.into_iter().zip(aligned) {
        let (old, new) = (old.unwrap(), new.unwrap());
        assert_eq!(old.y, new.y);
        assert!((new.x + new.w / 2. - (body.x + body.w / 2.)).abs() < 0.1);
    }

    view.simulate_keystrokes("delete");
    draw(&mut view);
    let (after_delete, selected, hits, _) = state(&mut view);
    assert_eq!(after_delete, after_align + 1);
    assert!(selected.is_empty());
    assert_eq!(hits, [None, None]);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, aligned);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, prior);
}

#[gpui::test]
fn word_picture_aligns_tops_middles_and_bottoms_with_one_undo_each(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::drawing;

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let picks = [shape, picture];
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":picks[0]}))
                .unwrap();
            session
                .run("arrange.bounds", &json!({"height":56.}))
                .unwrap();
            session
                .run("select.addObject", &json!({"pos":picks[1]}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let boxes = picks
                    .each_ref()
                    .map(|pos| layout.object(pos, 0).unwrap().rect);
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    boxes,
                    layout.pages[0].body,
                )
            })
        })
    };
    let (steps, _, before, _) = state(&mut view);
    let mut undo_frames = vec![before];
    for (step, (button, fraction)) in [
        ("word-picture-align-top", 0.),
        ("word-picture-align-middle", 0.5),
        ("word-picture-align-bottom", 1.),
    ]
    .into_iter()
    .enumerate()
    {
        click(&mut view, button);
        let (history, selected, frames, body) = state(&mut view);
        assert_eq!(history, steps + step + 1);
        assert_eq!(selected, picks);
        for (original, aligned) in before.into_iter().zip(frames) {
            let expected_y = body.y + (body.h - aligned.h) * fraction;
            assert!((aligned.y - expected_y).abs() < 0.1);
            assert!((aligned.x - original.x).abs() < 0.1);
            assert_eq!(aligned.h, original.h);
        }
        if fraction < 1. {
            undo_frames.push(frames);
        }
    }
    for expected in undo_frames.into_iter().rev() {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        draw(&mut view);
        assert_eq!(state(&mut view).2, expected);
    }
}

#[gpui::test]
fn word_picture_aligns_to_a_picked_key_without_moving_it(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::drawing;

    let (editor, mut view, picture, _) = two_drawings(cx);
    let picks = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":picture}))
                .unwrap();
            session
                .run(drawing::LOCK_POSITION, &json!({"locked":true}))
                .unwrap();
            let key = skaf_docs::object_selection(session).unwrap().0;
            let layout = session.layout();
            let shape = layout
                .object_at_in(0, 316., 178., 0., skaf_docs::doc::StoryRef::Body)
                .unwrap()
                .pos();
            session.set_selection(skaf_docs::Selection::caret(shape.clone()));
            session
                .run("select.addObject", &json!({"pos":shape}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":268.,"y":310.,"width":64.,"height":78.}),
                )
                .unwrap();
            session
                .run("arrange.rotation", &json!({"degrees":22.}))
                .unwrap();
            let peer = skaf_docs::object_selection(session).unwrap().0;
            session
                .run("select.addObject", &json!({"pos":key}))
                .unwrap();
            cx.notify();
            [peer, key]
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let frames = picks
                    .each_ref()
                    .map(|pos| layout.object(pos, 0).unwrap().bounds());
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    frames,
                )
            })
        })
    };
    let (steps, _, before) = state(&mut view);
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-key");
    assert!(view.debug_bounds("word-key-object").is_none());
    click(&mut view, "word-selected-object-1");
    assert!(view.debug_bounds("word-key-object").is_some());
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    assert_eq!(state(&mut view), (steps, picks.to_vec(), before));

    click(&mut view, "word-picture-align-right");
    let (history, selected, right) = state(&mut view);
    assert_eq!((history, selected), (steps + 1, picks.to_vec()));
    assert_eq!(right[1], before[1]);
    assert!((right[0].right() - right[1].right()).abs() < 0.1);
    assert!(view.debug_bounds("word-key-object").is_some());

    click(&mut view, "word-picture-align-bottom");
    let (history, selected, bottom) = state(&mut view);
    assert_eq!((history, selected), (steps + 2, picks.to_vec()));
    assert_eq!(bottom[1], before[1]);
    assert!((bottom[0].bottom() - bottom[1].bottom()).abs() < 0.1);
    for expected in [right, before] {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        draw(&mut view);
        assert_eq!(state(&mut view).2, expected);
    }
}

#[gpui::test]
fn word_picture_matches_the_key_size_and_keeps_the_selection(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::{Selection, drawing};

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let picks = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":shape}))
                .unwrap();
            session
                .run("arrange.bounds", &json!({"width":55,"height":72}))
                .unwrap();
            session.set_selection(Selection::caret(picture.clone()));
            session
                .run("select.addObject", &json!({"pos":picture}))
                .unwrap();
            session
                .run("arrange.rotation", &json!({"degrees":24.}))
                .unwrap();
            session
                .run(drawing::LOCK_POSITION, &json!({"locked":true}))
                .unwrap();
            let key = skaf_docs::object_selection(session).unwrap().0;
            let peer = session
                .layout()
                .object_at_in(0, 290., 150., 0., shape.story)
                .unwrap()
                .pos();
            session.set_selection(Selection::caret(peer.clone()));
            for pos in [&peer, &key] {
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
            }
            cx.notify();
            [peer, key]
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    picks
                        .each_ref()
                        .map(|pos| layout.object(pos, 0).unwrap().rect),
                )
            })
        })
    };
    let (steps, _, before) = state(&mut view);
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-key");
    click(&mut view, "word-picture-match-size-both");
    assert_eq!(state(&mut view), (steps, picks.to_vec(), before));
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    click(&mut view, "word-picture-match-size-width");
    let (history, selected, width) = state(&mut view);
    assert_eq!((history, selected), (steps + 1, picks.to_vec()));
    assert_eq!(width[1], before[1]);
    assert_eq!(width[0].w, before[1].w);
    assert_eq!(width[0].h, before[0].h);
    assert!(view.debug_bounds("word-key-object").is_some());

    click(&mut view, "word-picture-match-size-height");
    let (history, selected, matched) = state(&mut view);
    assert_eq!((history, selected), (steps + 2, picks.to_vec()));
    assert_eq!(matched[1], before[1]);
    assert_eq!((matched[0].w, matched[0].h), (before[1].w, before[1].h));
    click(&mut view, "word-picture-match-size-both");
    assert_eq!(state(&mut view), (steps + 2, picks.to_vec(), matched));
    for expected in [width, before] {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        draw(&mut view);
        assert_eq!(state(&mut view).2, expected);
    }
}

#[gpui::test]
fn word_picture_matches_key_position_on_each_axis(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::drawing;

    let (editor, mut view, key, peer) = two_drawings(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":peer}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":268,"y":280,"width":55,"height":70}),
                )
                .unwrap();
            session
                .run("arrange.rotation", &json!({"degrees":23}))
                .unwrap();
            session
                .run("select.addObject", &json!({"pos":key}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    [&peer, &key].map(|pos| layout.object(pos, 0).unwrap().rect),
                )
            })
        })
    };
    let (steps, picks, before) = state(&mut view);
    assert_eq!(picks, vec![peer.clone(), key.clone()]);
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-key");
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    click(&mut view, "word-picture-match-position-x");
    let mut expected_x = before;
    expected_x[0].x = before[1].x;
    assert_eq!(state(&mut view), (steps + 1, picks.clone(), expected_x));
    assert!(view.debug_bounds("word-key-object").is_some());
    click(&mut view, "word-picture-match-position-y");
    let mut expected_both = expected_x;
    expected_both[0].y = before[1].y;
    assert_eq!(state(&mut view), (steps + 2, picks.clone(), expected_both));
    for expected in [expected_x, before] {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        draw(&mut view);
        assert_eq!(state(&mut view).2, expected);
    }

    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session.also_selected.clear();
            session
                .run("select.addObject", &json!({"pos":key}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    click(&mut view, "word-picture-match-position-both");
    assert_eq!(state(&mut view), (steps + 1, picks.clone(), expected_both));
    click(&mut view, "word-picture-match-position-both");
    assert_eq!(state(&mut view), (steps + 1, picks, expected_both));
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, before);
}

#[gpui::test]
fn word_picture_matches_all_selected_rotations_with_one_undo(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::{Selection, drawing};

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let picks = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("insert.shape", &json!({"kind":"ellipse"}))
                .unwrap();
            session
                .run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":408,"y":130,"width":96,"height":96}),
                )
                .unwrap();
            let ellipse = skaf_docs::object_selection(session).unwrap().0;
            for (pos, degrees, flip_h, flip_v) in [
                (ellipse, 75., true, true),
                (shape, 12.5, false, true),
                (picture.clone(), -24., true, false),
            ] {
                session.set_selection(Selection::caret(pos.clone()));
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
                session
                    .run(
                        "arrange.rotation",
                        &json!({"degrees":degrees,"flipH":flip_h,"flipV":flip_v}),
                    )
                    .unwrap();
            }
            session
                .run(drawing::LOCK_POSITION, &json!({"locked":true}))
                .unwrap();
            let layout = session.layout();
            let picks = [316., 152., 456.].map(|x| {
                layout
                    .object_at_in(0, x, 178., 0., picture.story)
                    .unwrap()
                    .pos()
            });
            session.set_selection(Selection::caret(picks[0].clone()));
            for pos in &picks {
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
            }
            cx.notify();
            picks
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    picks.each_ref().map(|pos| layout.object(pos, 0).unwrap()),
                )
            })
        })
    };
    let (steps, _, before) = state(&mut view);
    assert_eq!(before[1].spin.deg, 336.);
    let mut expected = before.clone();
    for hit in &mut expected {
        hit.spin.deg = before[1].spin.deg;
    }
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-key");
    click(&mut view, "word-picture-match-rotation");
    assert_eq!(state(&mut view), (steps, picks.to_vec(), before.clone()));
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    click(&mut view, "word-picture-match-rotation");
    assert_eq!(
        state(&mut view),
        (steps + 1, picks.to_vec(), expected.clone())
    );
    assert!(view.debug_bounds("word-key-object").is_some());
    click(&mut view, "word-picture-match-rotation");
    assert_eq!(
        state(&mut view),
        (steps + 1, picks.to_vec(), expected.clone())
    );

    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, before);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Redo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, expected);
}

#[gpui::test]
fn word_picture_matches_flip_axes_to_the_key(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::{Selection, drawing};

    let (editor, mut view, key, peer) = two_drawings(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            for (pos, degrees, flip_h, flip_v) in
                [(&key, 71, true, false), (&peer, 23, false, true)]
            {
                session.set_selection(Selection::caret(pos.clone()));
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
                session
                    .run(
                        "arrange.rotation",
                        &json!({"degrees":degrees,"flipH":flip_h,"flipV":flip_v}),
                    )
                    .unwrap();
            }
            session
                .run("select.addObject", &json!({"pos":key}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    [&peer, &key].map(|pos| layout.object(pos, 0).unwrap().spin),
                )
            })
        })
    };
    let (steps, picks, before) = state(&mut view);
    assert_eq!(picks, vec![peer.clone(), key.clone()]);
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-key");
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    reveal_in_inspector(&mut view, "word-picture-match-flip-horizontal");
    click(&mut view, "word-picture-match-flip-horizontal");
    let mut horizontal = before;
    horizontal[0] =
        skaf_docs::doc::geom::Spin::new(before[0].deg, before[1].flip_h(), before[0].flip_v());
    assert_eq!(state(&mut view), (steps + 1, picks.clone(), horizontal));
    assert!(view.debug_bounds("word-key-object").is_some());
    reveal_in_inspector(&mut view, "word-picture-match-flip-vertical");
    click(&mut view, "word-picture-match-flip-vertical");
    let mut both = horizontal;
    both[0] =
        skaf_docs::doc::geom::Spin::new(before[0].deg, before[1].flip_h(), before[1].flip_v());
    assert_eq!(state(&mut view), (steps + 2, picks.clone(), both));
    reveal_in_inspector(&mut view, "word-picture-match-flip-both");
    click(&mut view, "word-picture-match-flip-both");
    assert_eq!(state(&mut view), (steps + 2, picks, both));
    for expected in [horizontal, before] {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        draw(&mut view);
        assert_eq!(state(&mut view).2, expected);
    }
}

#[gpui::test]
fn word_picture_matches_the_key_shapes_fill_border_and_effects(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::{Selection, drawing};

    let (editor, mut view, _, peer) = two_drawings(cx);
    let key = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("insert.shape", &json!({"kind":"ellipse"}))
                .unwrap();
            session
                .run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":415,"y":135,"width":70,"height":55}),
                )
                .unwrap();
            session
                .run(
                    "shape.fill",
                    &json!({"gradient":{"angle":45,"stops":[
                        {"pos":0,"color":"175AC7"}, {"pos":100,"color":"7E45B8"}
                    ]}}),
                )
                .unwrap();
            session
                .run(
                    "shape.outline",
                    &json!({"color":"AF1B43","width":3,"dash":"dashDot","cap":"rnd"}),
                )
                .unwrap();
            session
                .run(
                    "shape.effects",
                    &json!({"shadow":"offsetBottomRight","glow":6,"softEdge":2}),
                )
                .unwrap();
            let key = skaf_docs::object_selection(session).unwrap().0;
            session.set_selection(Selection::caret(peer.clone()));
            for pos in [&peer, &key] {
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
            }
            cx.notify();
            key
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            (
                session.undo_history().len(),
                drawing::selection(session),
                [&peer, &key].map(|pos| {
                    session
                        .doc
                        .para_at(pos)
                        .unwrap()
                        .object_at(pos.off)
                        .unwrap()
                        .clone()
                }),
            )
        })
    };
    let (steps, _, before) = state(&mut view);
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-key");
    click(&mut view, "word-picture-key-picker");
    click(&mut view, "word-picture-key-choice-1");
    click(&mut view, "word-picture-match-style");
    let (history, selection, after) = state(&mut view);
    assert_eq!(
        (history, selection),
        (steps + 1, vec![peer.clone(), key.clone()])
    );
    assert!(view.debug_bounds("word-key-object").is_some());
    let style = |object: &InlineObject| match object {
        InlineObject::Shape {
            fill,
            stroke,
            stroke_width,
            effects,
            extra,
            ..
        } => (
            fill.clone(),
            *stroke,
            *stroke_width,
            *effects,
            extra.cap,
            extra.dash.clone(),
        ),
        _ => panic!("expected a shape"),
    };
    assert_ne!(style(&before[0]), style(&before[1]));
    assert_eq!(style(&after[0]), style(&before[1]));
    assert_eq!(after[1], before[1]);
    assert_eq!(after[0].frame().unwrap().0, before[0].frame().unwrap().0);
    click(&mut view, "word-picture-match-style");
    assert_eq!(state(&mut view).0, steps + 1);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, before);
}

#[gpui::test]
fn word_picture_aligns_to_selection_bounds_and_undoes_each_axis(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::drawing;

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let picks = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":shape}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":270.,"y":310.,"width":56.,"height":80.}),
                )
                .unwrap();
            session
                .run("arrange.rotation", &json!({"degrees":30.}))
                .unwrap();
            let shape = skaf_docs::object_selection(session).unwrap().0;
            session
                .run("select.addObject", &json!({"pos":picture}))
                .unwrap();
            cx.notify();
            [shape, picture]
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let frames = picks
                    .each_ref()
                    .map(|pos| layout.object(pos, 0).unwrap().bounds());
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    frames,
                )
            })
        })
    };
    let (steps, _, before) = state(&mut view);
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-selection");
    assert_eq!(state(&mut view), (steps, picks.to_vec(), before));

    click(&mut view, "word-picture-align-center");
    let (count, selected, centered) = state(&mut view);
    assert_eq!((count, selected), (steps + 1, picks.to_vec()));
    let center = (before[0].x.min(before[1].x) + before[0].right().max(before[1].right())) / 2.;
    for (old, new) in before.into_iter().zip(centered) {
        assert!((new.x + new.w / 2. - center).abs() < 0.1);
        assert!((new.y - old.y).abs() < 0.1);
    }

    click(&mut view, "word-picture-align-bottom");
    let (count, selected, aligned) = state(&mut view);
    assert_eq!((count, selected), (steps + 2, picks.to_vec()));
    let bottom = centered[0].bottom().max(centered[1].bottom());
    for (old, new) in centered.into_iter().zip(aligned) {
        assert!((new.bottom() - bottom).abs() < 0.1);
        assert!((new.x - old.x).abs() < 0.1);
    }
    for expected in [centered, before] {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        draw(&mut view);
        assert_eq!(state(&mut view).2, expected);
    }
    click(&mut view, "word-picture-align-target");
    click(&mut view, "word-picture-align-to-margins");
    assert_eq!(state(&mut view).0, steps);
}

#[gpui::test]
fn word_picture_distributes_drawings_on_both_axes_with_one_undo_each(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::{Selection, drawing};

    let (editor, mut view, picture, shape) = two_drawings(cx);
    let picks = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("select.addObject", &json!({"pos":shape}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":240.,"y":248.,"width":56.,"height":80.}),
                )
                .unwrap();
            session
                .run("arrange.rotation", &json!({"degrees":30.}))
                .unwrap();
            let shape = skaf_docs::object_selection(session).unwrap().0;
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
            session
                .run("insert.shape", &json!({"kind":"ellipse"}))
                .unwrap();
            session
                .run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":432.,"y":428.,"width":88.,"height":62.}),
                )
                .unwrap();
            let third = skaf_docs::object_selection(session).unwrap().0;
            session.set_selection(Selection::caret(session.sel.drag.end.clone()));
            for pos in [&shape, &picture, &third] {
                session
                    .run("select.addObject", &json!({"pos":pos}))
                    .unwrap();
            }
            cx.notify();
            [picture, shape, third]
        })
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let boxes = picks
                    .each_ref()
                    .map(|pos| layout.object(pos, 0).unwrap().bounds());
                (
                    session.undo_history().len(),
                    drawing::selection(session),
                    boxes,
                )
            })
        })
    };
    let (history, selection, before) = state(&mut view);
    assert_eq!(selection.len(), 3);
    click(&mut view, "word-picture-distribute-horizontal");
    let (steps, selected, horizontal) = state(&mut view);
    assert_eq!(selected, selection);
    assert_eq!(steps, history + 1);
    assert_eq!([horizontal[0], horizontal[2]], [before[0], before[2]]);
    assert!((horizontal[1].y - before[1].y).abs() < 0.1);
    assert!(
        (horizontal[1].x - horizontal[0].right() - (horizontal[2].x - horizontal[1].right())).abs()
            < 0.1
    );

    click(&mut view, "word-picture-distribute-vertical");
    let (steps, selected, vertical) = state(&mut view);
    assert_eq!(selected, selection);
    assert_eq!(steps, history + 2);
    assert_eq!([vertical[0], vertical[2]], [before[0], before[2]]);
    assert!((vertical[1].x - horizontal[1].x).abs() < 0.1);
    assert!(
        (vertical[1].y - vertical[0].bottom() - (vertical[2].y - vertical[1].bottom())).abs() < 0.1
    );

    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, horizontal);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(state(&mut view).2, before);
}

#[gpui::test]
fn word_picture_format_size_and_alt_text_survive_save(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    for (id, value) in [
        ("word-picture-width", "144 pt"),
        ("word-picture-height", "96 pt"),
        ("word-picture-angle", "30"),
        ("word-picture-alt", "Paper boat"),
    ] {
        if id == "word-picture-height" {
            click(&mut view, "word-picture-lock");
        } else if id == "word-picture-alt" {
            reveal_in_inspector(&mut view, "word-picture-accessibility");
            click(&mut view, "word-picture-accessibility");
        }
        reveal_in_inspector(&mut view, id);
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
        assert!(view.debug_bounds("word-picture-format").is_some());
    }
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (pos, _) = skaf_docs::object_selection(session).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.docx");
        Storage::default().save(&path, &session.doc, true).unwrap();
        let (_, doc) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        let Some(InlineObject::Image {
            w, h, alt, float, ..
        }) = doc.para_at(&pos).unwrap().object_at(pos.off)
        else {
            panic!("lost image")
        };
        assert_eq!(float.spin().deg, 30.);
        assert_eq!((*w, *h, alt.as_str()), (144., 96., "Paper boat"));
    });
}

#[gpui::test]
fn word_picture_free_drag_resize_and_padlocks(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let session = editor.test_word_mut().unwrap().session_mut();
                let (pos, _) = skaf_docs::object_selection(session).unwrap();
                let hit = session.layout().object(&pos, 0).unwrap();
                (
                    hit.rect,
                    hit.floating(),
                    skaf_docs::drawing::is_locked(session, &pos),
                )
            })
        })
    };
    let drag = |view: &mut VisualTestContext, selector: &'static str, dx, dy| {
        let at = view.debug_bounds(selector).unwrap().center();
        let end = at + point(px(dx), px(dy));
        let mods = Modifiers::default();
        view.simulate_mouse_down(at, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(view);
    };
    let (before, floating, locked) = state(&mut view);
    assert!(!floating && !locked);
    drag(&mut view, "picture-frame", 42., 35.);
    let (moved, floating, _) = state(&mut view);
    assert!(floating && moved.x > before.x && moved.y > before.y);
    assert_eq!((moved.w, moved.h), (before.w, before.h));

    drag(&mut view, "frame-grip-1-0", 16., 0.);
    let (scaled, _, _) = state(&mut view);
    assert!(scaled.w > moved.w && scaled.h > moved.h);
    assert!((scaled.w / scaled.h - moved.w / moved.h).abs() < 0.001);
    click(&mut view, "word-picture-lock");
    click(&mut view, "word-picture-position-lock");
    drag(&mut view, "picture-frame", 26., 17.);
    drag(&mut view, "frame-grip-1-1", 22., 15.);
    let (fixed, _, locked) = state(&mut view);
    assert!(locked);
    assert_eq!(
        [fixed.x, fixed.y, fixed.w, fixed.h],
        [scaled.x, scaled.y, scaled.w, scaled.h]
    );
    click(&mut view, "word-picture-position-lock");
    drag(&mut view, "frame-grip-1-0", 16., 0.);
    let (free, _, locked) = state(&mut view);
    assert!(!locked && free.w > scaled.w);
    assert_eq!(free.h, scaled.h);
    click(&mut view, "word-undo");
    assert_eq!(state(&mut view).0.w, scaled.w);

    click(&mut view, "word-picture-wrapping");
    click(&mut view, "word-picture-wrap");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert!(!state(&mut view).1);
}

#[gpui::test]
fn word_picture_alt_drag_stays_inline_and_reopens_picture_format(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let original = view.debug_bounds("picture-frame").unwrap();
    let end = point(original.right() + px(60.), original.bottom() - px(4.));
    let mods = Modifiers {
        alt: true,
        ..Default::default()
    };
    view.simulate_mouse_down(original.center(), MouseButton::Left, mods);
    view.simulate_mouse_move(end, MouseButton::Left, mods);
    draw(&mut view);
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (pos, object) = skaf_docs::object_selection(session).unwrap();
        assert_eq!(pos, Pos::body(0, "First".len()));
        assert!(!object.is_floating());
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Word(Action::ClosePanel), w, cx)
        })
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-picture-format").is_none());
    click(&mut view, "picture-frame");
    assert!(view.debug_bounds("word-picture-format").is_some());
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(view.debug_bounds("picture-frame").unwrap(), original);
}

#[gpui::test]
fn word_picture_drags_through_wrap_onto_next_page(cx: &mut TestAppContext) {
    use skaf_docs::doc::para::{Anchor, Wrap, WrapText};

    let (editor, mut view) = open(cx);
    let steps = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let tab = e.test_word_mut().unwrap();
            tab.viewport_mut().view.continuous = true;
            let session = tab.session_mut();
            let bottom = session.layout().pages[0].h;
            session
                .run("arrange.wrap", &serde_json::json!({"wrap":"through"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &serde_json::json!({"page":0, "x":140., "y":bottom-295., "width":222., "height":295.}),
                )
                .unwrap();
            cx.notify();
            session.undo_history().len()
        })
    });
    draw(&mut view);
    let height = view.debug_bounds("word-paper").unwrap().size.height;
    view.update(|_, cx| {
        editor
            .read(cx)
            .word()
            .unwrap()
            .viewport()
            .scroll
            .set_offset(point(px(0.), -height * 0.45));
    });
    draw(&mut view);
    let original = view.debug_bounds("picture-frame").unwrap();
    let second = view.debug_bounds("word-paper-1").unwrap();
    let start = original.center();
    let end = point(start.x, second.top() + original.size.height / 2. + px(24.));
    let mods = Modifiers::default();
    view.simulate_mouse_down(start, MouseButton::Left, mods);
    view.simulate_mouse_move(end, MouseButton::Left, mods);
    draw(&mut view);
    let preview = view.debug_bounds("picture-frame").unwrap();
    assert!((preview.center().y - end.y).abs() < px(1.));
    assert!((preview.center().x - start.x).abs() < px(1.));
    view.update(|_, cx| {
        assert_eq!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .undo_history()
                .len(),
            steps
        );
    });
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(view.debug_bounds("picture-frame").unwrap(), preview);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            let (pos, object) = skaf_docs::object_selection(session).unwrap();
            let (_, _, float) = object.frame().unwrap();
            assert_eq!(float.wrap, Wrap::Through);
            assert_eq!(float.wrap_text, WrapText::BothSides);
            assert_eq!(float.v_rel, Anchor::Paragraph);
            assert_eq!(session.layout().object(&pos, 0).unwrap().page, 1);
            assert_eq!(session.undo_history().len(), steps + 1);
            e.dispatch(Command::Undo, w, cx);
        })
    });
    draw(&mut view);
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let session = e.test_word_mut().unwrap().session_mut();
            let (pos, _) = skaf_docs::object_selection(session).unwrap();
            let layout = session.layout();
            let hit = layout.object(&pos, 0).unwrap();
            assert_eq!(hit.page, 0);
            assert_eq!(hit.rect.bottom(), layout.pages[0].h);
        })
    });
}

#[gpui::test]
fn word_picture_rotates_from_handle_and_sidebar(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let angle = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let Some((_, InlineObject::Image { float, .. })) = skaf_docs::object_selection(session)
            else {
                panic!("no picture selected")
            };
            float.spin().deg
        })
    };
    let knob = view.debug_bounds("frame-rotate").unwrap().center();
    let center = view.debug_bounds("picture-frame").unwrap().center();
    let target = center + point(center.y - knob.y, px(3.));
    let mods = Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(knob, MouseButton::Left, mods);
    view.simulate_mouse_move(target, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(angle(&mut view), 0.);
    let moved = view.debug_bounds("frame-rotate").unwrap().center();
    assert!(moved.x > center.x && (moved.y - center.y).abs() < px(1.));
    view.simulate_mouse_up(target, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(angle(&mut view), 90.);
    click(&mut view, "word-picture-right");
    assert_eq!(angle(&mut view), 180.);
    click(&mut view, "word-picture-left");
    assert_eq!(angle(&mut view), 90.);
    for _ in 0..3 {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    }
    draw(&mut view);
    assert_eq!(angle(&mut view), 0.);
    assert_eq!(view.debug_bounds("frame-rotate").unwrap().center(), knob);
}

#[gpui::test]
fn word_picture_wrap_menu_changes_text_flow(cx: &mut TestAppContext) {
    use skaf_docs::doc::para::Wrap;

    let (editor, mut view) = open(cx);
    let wrap = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let (_, picture) = skaf_docs::object_selection(session).unwrap();
            picture.frame().unwrap().2.wrap
        })
    };

    assert_eq!(wrap(&mut view), Wrap::Inline);
    assert!(view.debug_bounds("word-picture-wrap").is_none());
    click(&mut view, "word-picture-wrapping");
    assert!(view.debug_bounds("word-picture-wrap-sides").is_none());
    click(&mut view, "word-picture-wrap");
    view.simulate_keystrokes("down down down down enter");
    draw(&mut view);
    assert_eq!(wrap(&mut view), Wrap::Through);
    assert!(view.debug_bounds("word-picture-wrap-sides").is_some());
    assert!(view.debug_bounds("word-picture-anchor").is_some());

    click(&mut view, "word-picture-wrap");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert_eq!(wrap(&mut view), Wrap::Inline);
    assert!(view.debug_bounds("word-picture-wrap-sides").is_none());
    assert!(view.debug_bounds("word-picture-anchor").is_none());
}

#[gpui::test]
fn word_picture_effect_menu_previews_before_applying(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let Some((_, InlineObject::Image { media, .. })) = skaf_docs::object_selection(session)
            else {
                panic!("expected a selected picture");
            };
            (
                session.undo_history().len(),
                skaf_docs::picture_appearance::saved_settings(&session.doc.media[media])
                    .and_then(|(_, effect)| effect),
            )
        })
    };
    click(&mut view, "word-picture-adjust");
    let before = state(&mut view);
    click(&mut view, "word-picture-artistic-effects");
    draw(&mut view);
    for id in [
        "word-picture-effect-preview-none",
        "word-picture-effect-preview-blur",
        "word-picture-effect-preview-sharpen",
        "word-picture-effect-preview-invert",
        "word-picture-effect-preview-posterize",
        "word-picture-effect-preview-pixelate",
    ] {
        assert!(view.debug_bounds(id).is_some(), "missing {id}");
    }
    assert_eq!(state(&mut view), before);
    click(&mut view, "word-picture-effect-preview-invert");
    assert_eq!(state(&mut view), (before.0 + 1, Some("invert".into())));
}

#[gpui::test]
fn word_picture_crop_flip_adjust_and_layers(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-flip-h");
    click(&mut view, "word-picture-crop");
    assert!(view.debug_bounds("word-picture-tabs").is_none());
    click(&mut view, "word-picture-crop-ratio");
    view.simulate_keystrokes("down down down down enter");
    draw(&mut view);
    click(&mut view, "word-picture-crop-apply");
    assert!(view.debug_bounds("word-picture-tabs").is_some());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some((
            _,
            InlineObject::Image {
                w, h, float, crop, ..
            },
        )) = skaf_docs::object_selection(session)
        else {
            panic!("no picture")
        };
        assert!(float.flip_h);
        assert_eq!((*w, *h), (120., 67.5));
        assert!(crop[1] > 0. && crop[1] == crop[3]);
    });
    click(&mut view, "word-picture-crop");
    click(&mut view, "word-picture-crop-reset");
    click(&mut view, "word-picture-crop-apply");
    click(&mut view, "word-picture-adjust");
    assert!(view.debug_bounds("word-picture-width").is_none());
    for id in [
        "word-picture-style-simpleFrame",
        "word-picture-style-thickFrame",
        "word-picture-style-rounded",
        "word-picture-style-softEdge",
        "word-picture-style-shadow",
    ] {
        assert!(view.debug_bounds(id).is_none());
    }
    let inspector = view.debug_bounds("word-inspector-scroll").unwrap();
    for id in ["word-picture-border-color", "word-picture-border-width"] {
        let bounds = view.debug_bounds(id).unwrap();
        assert!(bounds.top() >= inspector.top() && bounds.bottom() <= inspector.bottom());
    }
    for (id, value) in [
        ("word-picture-border-color", "#175AC7"),
        ("word-picture-border-width", "1"),
    ] {
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
    }
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some((_, InlineObject::Image { crop, .. })) = skaf_docs::object_selection(session)
        else {
            panic!("no picture")
        };
        assert_eq!(*crop, [0.; 4]);
        let appearance = skaf_docs::picture_appearance::settings(session).unwrap();
        assert_eq!(appearance.border_color, [0x17, 0x5A, 0xC7]);
        assert_eq!(appearance.border_width, 1);
    });
    click(&mut view, "word-picture-remove-border");
    assert!(view.debug_bounds("word-picture-remove-border").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let appearance = skaf_docs::picture_appearance::settings(session).unwrap();
        assert_eq!(appearance.border_width, 0);
        assert_eq!(appearance.border_color, [0x17, 0x5A, 0xC7]);
    });
    click(&mut view, "word-picture-layers");
    click(&mut view, "word-picture-layer-0");
    assert!(view.debug_bounds("word-picture-selection-pane").is_some());
    click(&mut view, "word-picture-properties");
    assert!(view.debug_bounds("word-picture-width").is_some());
}

#[test]
fn word_picture_appearance_follows_the_crop() -> anyhow::Result<()> {
    use image::{Rgba, RgbaImage};
    use serde_json::json;
    use skaf_docs::{
        Selection,
        doc::Document,
        layout::crop_window,
        picture_appearance::{Appearance, Shadow},
    };

    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source.png");
    let contents = RgbaImage::from_fn(160, 120, |x, y| Rgba([x as u8, y as u8, 180, 255]));
    contents.save(&source)?;
    let mut original = skaf_docs::editor_session(Document::new());
    original.run("insert.picture", &json!({"path": source}))?;
    let pos = Pos::body(0, 0);
    let session = || {
        let mut session = skaf_docs::editor_session(original.doc.clone());
        session.set_selection(Selection::new(
            pos.clone(),
            Pos::body(0, skaf_docs::doc::para::OBJ.len_utf8()),
        ));
        session
    };
    let picture = |doc: &Document| {
        let InlineObject::Image { media, crop, .. } =
            doc.para_at(&pos).unwrap().object_at(pos.off).unwrap()
        else {
            panic!("missing picture");
        };
        (*crop, doc.media[media].clone())
    };
    let crop = json!({"left": 0.25, "top": 0.125, "right": 0.375, "bottom": 0.25});
    for (command, params, edge) in [
        (
            "picture.appearance",
            json!(Appearance {
                radius: 12,
                ..Appearance::default()
            }),
            [0; 4],
        ),
        (
            "picture.appearance",
            json!(Appearance {
                outer: Shadow {
                    enabled: true,
                    x: 4,
                    y: 5,
                    blur: 0,
                    ..Shadow::default()
                },
                ..Appearance::default()
            }),
            [40, 15, 180, 255],
        ),
        (
            "picture.border",
            json!({"color": "B91C1C", "width": 6}),
            [185, 28, 28, 255],
        ),
        (
            "picture.appearance",
            json!(Appearance {
                border_color: [185, 28, 28],
                border_width: 6,
                ..Appearance::default()
            }),
            [185, 28, 28, 255],
        ),
    ] {
        let mut styled_first = session();
        styled_first.run(command, &params)?;
        let uncropped = picture(&styled_first.doc);
        styled_first.run("picture.crop", &crop)?;
        let cropped = picture(&styled_first.doc);
        let (source_crop, _) = skaf_docs::picture_appearance::crop_geometry(&styled_first).unwrap();
        for (actual, expected) in source_crop.into_iter().zip([0.25, 0.125, 0.375, 0.25]) {
            assert!((actual - expected).abs() < 1e-5);
        }
        let image = image::load_from_memory(&cropped.1)?.into_rgba8();
        let [left, top, width, height] = crop_window(cropped.0);
        let x = (left * f64::from(image.width())).round() as u32;
        let y = (top * f64::from(image.height())).round() as u32;
        assert_eq!(image.get_pixel(x, y).0, edge, "{params}");
        if params["outer"]["enabled"].as_bool() == Some(true) {
            let right = ((left + width) * f64::from(image.width())).round() as u32 - 1;
            let bottom = ((top + height) * f64::from(image.height())).round() as u32 - 1;
            assert_eq!(image.get_pixel(right, bottom).0, [0, 0, 0, 115]);
        }
        assert_eq!(image.get_pixel(0, 0).0, [0; 4]);

        let mut cropped_first = session();
        cropped_first.run("picture.crop", &crop)?;
        cropped_first.run(command, &params)?;
        assert_eq!(picture(&cropped_first.doc), cropped);

        let (preview, _, _) =
            skaf_docs::picture_appearance::preview_crop_source(&mut styled_first).unwrap();
        assert_eq!(picture(&preview), picture(&original.doc));
        assert_eq!(picture(&styled_first.doc), cropped);
        assert!(styled_first.undo());
        assert_eq!(picture(&styled_first.doc), uncropped);

        let saved = tempfile::tempdir()?;
        let path = saved.path().join("styled.docx");
        Storage::default().save(&path, &cropped_first.doc, true)?;
        let (_, reopened) = Storage::open(&path, std::fs::read(&path)?)?;
        let (reopened_crop, reopened_bytes) = picture(&reopened);
        assert_eq!(reopened_bytes, cropped.1);
        for (actual, expected) in reopened_crop.into_iter().zip(cropped.0) {
            assert!((actual - expected).abs() < 1e-5);
        }
    }
    Ok(())
}

#[gpui::test]
fn word_picture_tab_indicator_slides_to_each_segment(cx: &mut TestAppContext) {
    use gpui::{Bounds, Pixels};

    let (editor, mut view) = open(cx);
    view.update(|_, cx| cx.set_reduce_motion(false));
    draw(&mut view);
    let track = view.debug_bounds("word-picture-tabs").unwrap();
    let tabs = [
        "word-picture-properties",
        "word-picture-adjust",
        "word-picture-layers",
    ]
    .map(|id| view.debug_bounds(id).unwrap());
    assert!(tabs[1].size.width > tabs[0].size.width);
    assert!(tabs[0].size.width > tabs[2].size.width);
    let indicator = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            let track = track.scale(w.scale_factor());
            let ink = editor.read(cx).colors().bg;
            let bounds = crate::ui::test_support::painted(w)
                .find(|(paint, _)| {
                    paint.color.as_solid() == Some(ink.into())
                        && track.contains(&paint.bounds.center())
                        && paint.bounds.size.width.0 / w.scale_factor()
                            >= f32::from(tabs[2].size.width) - 1.
                })
                .expect("selected picture tab indicator")
                .0
                .bounds;
            (
                px(bounds.left().0 / w.scale_factor()),
                px(bounds.size.width.0 / w.scale_factor()),
            )
        })
    };
    let assert_landed = |(left, width): (Pixels, Pixels), tab: Bounds<Pixels>| {
        assert!((left - tab.left()).abs() <= px(1.));
        assert!((width - tab.size.width).abs() <= px(1.));
    };
    let start = indicator(&mut view);
    assert_landed(start, tabs[0]);
    click(&mut view, "word-picture-adjust");
    assert!(view.debug_bounds("word-picture-adjustments").is_some());
    assert_eq!(indicator(&mut view), start);
    view.executor().advance_clock(Duration::from_millis(45));
    draw(&mut view);
    let midway = indicator(&mut view);
    assert!(midway.0 > start.0 && midway.0 < tabs[1].left());
    assert!(midway.1 > start.1 && midway.1 < tabs[1].size.width);
    view.executor().advance_clock(Duration::from_millis(195));
    draw(&mut view);
    assert_landed(indicator(&mut view), tabs[1]);

    click(&mut view, "word-picture-layers");
    assert!(view.debug_bounds("word-picture-selection-pane").is_some());
    view.executor().advance_clock(Duration::from_millis(195));
    draw(&mut view);
    assert_landed(indicator(&mut view), tabs[2]);
}

#[gpui::test]
fn word_picture_sliders_preserve_each_other_and_the_source(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-adjust");
    let values = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let s = editor.read(cx).word().unwrap().session();
            let Some((_, InlineObject::Image { fx, media, .. })) = skaf_docs::object_selection(s)
            else {
                panic!("no image")
            };
            (*fx, media.clone(), s.undo_history().len())
        })
    };
    let before = values(&mut view);
    for (i, id) in [
        "word-picture-slider-0",
        "word-picture-slider-1",
        "word-picture-slider-2",
    ]
    .into_iter()
    .enumerate()
    {
        let r = view.debug_bounds(id).unwrap();
        let end = r.center() + point(r.size.width * 0.25, px(0.));
        let mods = Modifiers::default();
        let start = if i == 2 {
            point(r.left(), r.center().y)
        } else {
            r.center()
        };
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        // The first move starts GPUI's drag. The next moves the captured thumb.
        view.simulate_mouse_move(start + point(px(12.), px(0.)), MouseButton::Left, mods);
        draw(&mut view);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(values(&mut view).2, before.2 + i);
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let preview = e
                    .test_word_mut()
                    .unwrap()
                    .preview_adjustments()
                    .unwrap_or_else(|| panic!("no live preview for {id}"));
                assert!(preview[i] > 0);
            })
        });
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(values(&mut view).2, before.2 + i + 1);
    }
    let (adjusted, media, _) = values(&mut view);
    assert!(adjusted.bright > 0 && adjusted.contrast > 0 && adjusted.transparency > 0);
    assert_eq!(before.1, media);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("adjusted.docx");
        Storage::default().save(&path, &session.doc, true).unwrap();
        let (_, doc) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        let Some(InlineObject::Image { fx, .. }) =
            doc.para_at(&Pos::body(0, 0)).unwrap().object_at(0)
        else {
            panic!("lost image")
        };
        assert_eq!(*fx, adjusted);
    });
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(values(&mut view).0.transparency, 0);
}

#[gpui::test]
fn word_picture_crop_drag_move_cancel_and_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let snapshot = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let Some((_, InlineObject::Image { crop, .. })) = skaf_docs::object_selection(session)
            else {
                panic!("no image")
            };
            (*crop, session.undo_history().len())
        })
    };
    let original = snapshot(&mut view);
    click(&mut view, "word-picture-crop");
    let frame = view.debug_bounds("word-crop-frame").unwrap();
    assert!(view.debug_bounds("frame-rotate").is_none());
    let corner = view.debug_bounds("word-crop-grip-1-1").unwrap().center();
    let mods = Modifiers::default();
    let end = corner - point(frame.size.width * 0.25, frame.size.height * 0.3);
    view.simulate_mouse_down(corner, MouseButton::Left, mods);
    view.simulate_mouse_move(end, MouseButton::Left, mods);
    draw(&mut view);
    let kept = view.debug_bounds("word-crop-frame").unwrap();
    assert!((kept.size.width - frame.size.width * 0.75).abs() < px(1.));
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    let end = kept.center() + point(px(6.), px(4.));
    view.simulate_mouse_down(kept.center(), MouseButton::Left, mods);
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    let moved = view.debug_bounds("word-crop-frame").unwrap();
    assert!((moved.left() - kept.left() - px(6.)).abs() < px(1.));
    assert_eq!(snapshot(&mut view), original);
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let committed = snapshot(&mut view);
    assert_eq!(committed.1, original.1 + 1);
    assert!(committed.0.iter().all(|edge| *edge > 0.));
    for escape in [false, true] {
        click(&mut view, "word-picture-crop");
        let restored = view.debug_bounds("word-crop-frame").unwrap();
        assert!((restored.size.width - moved.size.width).abs() < px(1.));
        click(&mut view, "word-picture-crop-reset");
        assert!(
            (view.debug_bounds("word-crop-frame").unwrap().size.width - frame.size.width).abs()
                < px(1.)
        );
        if escape {
            view.simulate_keystrokes("escape");
            draw(&mut view);
        } else {
            click(&mut view, "word-picture-crop-cancel");
        }
        assert_eq!(snapshot(&mut view), committed);
    }
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(snapshot(&mut view), original);
}

#[gpui::test]
fn word_picture_crop_numeric_offsets_are_drafts(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-crop");
    let frame = view.debug_bounds("word-crop-frame").unwrap();
    click(&mut view, "word-picture-offsets");
    click(&mut view, "word-picture-crop-left");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("25%");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let kept = view.debug_bounds("word-crop-frame").unwrap();
    assert!((kept.size.width - frame.size.width * 0.75).abs() < px(1.));
    click(&mut view, "word-picture-crop-right");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("90");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(view.debug_bounds("word-crop-frame").unwrap(), kept);
    click(&mut view, "word-picture-crop-bottom");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("10");
    click(&mut view, "word-picture-crop-apply");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some((_, InlineObject::Image { crop, .. })) = skaf_docs::object_selection(session)
        else {
            panic!("no picture")
        };
        assert_eq!(*crop, [0.25, 0., 0., 0.1]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cropped.docx");
        Storage::default().save(&path, &session.doc, true).unwrap();
        let (_, reopened) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        let Some(InlineObject::Image { crop: saved, .. }) =
            reopened.para_at(&Pos::body(0, 0)).unwrap().object_at(0)
        else {
            panic!("lost cropped picture")
        };
        assert_eq!(saved, crop);
    });
}

#[gpui::test]
fn word_picture_crop_outside_paper(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    for top_left in [true, false] {
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let session = e.test_word_mut().unwrap().session_mut();
                let layout = session.layout();
                let page = &layout.pages[0];
                let (x, y) = if top_left {
                    (-60., -60.)
                } else {
                    (page.w - 48., page.h - 60.)
                };
                session
                    .run(
                        "arrange.bounds",
                        &serde_json::json!({
                            "page":0, "x":x, "y":y, "width":150., "height":140.
                        }),
                    )
                    .unwrap();
                session
                    .run(
                        "arrange.rotation",
                        &serde_json::json!({
                            "degrees": if top_left {15} else {0}
                        }),
                    )
                    .unwrap();
                cx.notify();
            });
        });
        draw(&mut view);
        let original_paper = view.debug_bounds("word-paper").unwrap();
        click(&mut view, "word-picture-crop");
        let paper = view.debug_bounds("word-paper").unwrap();
        let frame = view.debug_bounds("word-crop-frame").unwrap();
        let id = if top_left {
            "word-crop-grip--1--1"
        } else {
            "word-crop-grip-1-1"
        };
        let start = view.debug_bounds(id).unwrap().center();
        assert!(view.debug_bounds("word-canvas").unwrap().contains(&start));
        if top_left {
            assert!(start.x < paper.left() && start.y < paper.top());
        } else {
            assert!(start.x > paper.right() && start.y > paper.bottom());
        }
        let delta = if top_left { px(15.) } else { px(-15.) };
        let end = start + point(delta, delta);
        let mods = Modifiers::default();
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        let kept = view.debug_bounds("word-crop-frame").unwrap();
        assert!(kept.size.width < frame.size.width && kept.size.height < frame.size.height);
        if top_left {
            click(&mut view, "word-picture-crop-cancel");
        } else {
            click(&mut view, "word-picture-crop-apply");
        }
        assert!(view.debug_bounds("word-crop-frame").is_none());
        assert_eq!(
            view.debug_bounds("word-paper").unwrap().size,
            original_paper.size
        );
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let Some((_, InlineObject::Image { crop, .. })) = skaf_docs::object_selection(session)
            else {
                panic!("lost selected picture")
            };
            if top_left {
                assert_eq!(*crop, [0.; 4]);
            } else {
                assert!(crop[2] > 0. && crop[3] > 0.);
            }
        });
    }
}

#[gpui::test]
fn word_picture_crop_compact_keeps_canvas_interactive(cx: &mut TestAppContext) {
    let (_editor, mut view) = open(cx);
    view.simulate_resize(size(px(390.), px(740.)));
    draw(&mut view);
    click(&mut view, "word-picture-crop");
    let frame = view.debug_bounds("word-crop-frame").unwrap();
    assert!(frame.bottom() < view.debug_bounds("word-picture-crop-ratio").unwrap().top());
    let start = view.debug_bounds("word-crop-grip-1-0").unwrap().center();
    let end = start - point(px(10.), px(0.));
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    let trimmed = view.debug_bounds("word-crop-frame").unwrap();
    assert!((trimmed.size.width - frame.size.width + px(10.)).abs() < px(1.));
    click(&mut view, "word-picture-crop-cancel");
    assert!(view.debug_bounds("word-picture-crop").is_some());
}

#[gpui::test]
fn word_picture_properties_show_contextual_transform_and_quick_actions(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    for id in [
        "word-picture-x",
        "word-picture-y",
        "word-picture-alt",
        "word-picture-wrap",
        "word-picture-align-left",
    ] {
        assert!(view.debug_bounds(id).is_none(), "{id}");
    }
    for id in [
        "word-picture-original",
        "word-picture-crop",
        "word-picture-change",
        "word-picture-background",
        "word-picture-compress",
    ] {
        assert!(view.debug_bounds(id).is_some(), "{id}");
    }
    click(&mut view, "word-picture-accessibility");
    assert!(view.debug_bounds("word-picture-alt").is_some());
    click(&mut view, "word-picture-accessibility");
    click(&mut view, "word-picture-arrange");
    assert!(view.debug_bounds("word-picture-align-left").is_some());
    click(&mut view, "word-picture-arrange");
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.test_word_mut()
                .unwrap()
                .session_mut()
                .run(
                    "arrange.bounds",
                    &serde_json::json!({"page":0, "x":110., "y":160.}),
                )
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    for (id, value) in [("number-input-X", "2 in"), ("number-input-Y", "200 pt")] {
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
    }
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let s = e.test_word_mut().unwrap().session_mut();
            let (pos, _) = skaf_docs::object_selection(s).unwrap();
            let r = s.layout().object(&pos, 0).unwrap().rect;
            assert!(
                (r.x - 144.).abs() < 0.1 && (r.y - 200.).abs() < 0.1,
                "position {}, {}",
                r.x,
                r.y
            );
        });
    });
}

#[gpui::test]
fn word_picture_adjustment_fields_validate_and_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-adjust");
    assert!(view.debug_bounds("word-picture-crop").is_none());
    let values = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let s = editor.read(cx).word().unwrap().session();
            let (_, InlineObject::Image { fx, .. }) = skaf_docs::object_selection(s).unwrap()
            else {
                panic!("no image")
            };
            (
                [fx.bright, fx.contrast, fx.transparency],
                s.undo_history().len(),
            )
        })
    };
    let before = values(&mut view).1;
    for (id, value) in [
        ("number-input-Brightness", "-15%"),
        ("number-input-Contrast", "12.5"),
        ("number-input-Transparency", "35%"),
        ("number-input-Transparency", "-1"),
    ] {
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
    }
    assert_eq!(values(&mut view), ([-15000, 12500, 35000], before + 3));
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(values(&mut view).0, [-15000, 12500, 0]);
}
