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
            let session = &mut editor.word_mut().unwrap().session;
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
            let layout = editor.word_mut().unwrap().session.layout();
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
        let session = &editor.read(cx).word().unwrap().session;
        let before = (session.rev(), session.undo_history().len());
        check(w, cx);
        w.draw(cx).clear(cx);
        let session = &editor.read(cx).word().unwrap().session;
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
        let session = &editor.read(cx).word().unwrap().session;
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
        view.update(|_, cx| editor.read(cx).word().unwrap().session.undo_history().len())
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
            let session = &mut e.word_mut().unwrap().session;
            session
                .run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))
                .unwrap();
            session
                .run(
                    "arrange.bounds",
                    &json!({"page":0,"x":104.,"y":130.,"width":96.,"height":96.}),
                )
                .unwrap();
            session.set_selection(Selection::caret(session.sel.focus.clone()));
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
            session.set_selection(Selection::caret(session.sel.focus.clone()));
            cx.notify();
            (picture, shape)
        })
    });
    draw(&mut view);
    (editor, view, picture, shape)
}

#[gpui::test]
fn word_picture_multiselects_drawings_from_the_canvas(cx: &mut TestAppContext) {
    let (editor, mut view, picture, shape) = two_drawings(cx);
    let center = |view: &mut VisualTestContext, pos: &Pos| {
        let sheet = view.debug_bounds("word-paper").unwrap();
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let layout = e.word_mut().unwrap().session.layout();
                let scale = f32::from(sheet.size.width) / layout.pages[0].w;
                let r = layout.object(pos, 0).unwrap().rect;
                sheet.origin + point(px((r.x + r.w / 2.) * scale), px((r.y + r.h / 2.) * scale))
            })
        })
    };
    let selection = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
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
                let layout = e.word_mut().unwrap().session.layout();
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
        view.update(|_, cx| editor.read(cx).word().unwrap().session.undo_history().len())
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
            let session = &editor.read(cx).word().unwrap().session;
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
        let session = &editor.read(cx).word().unwrap().session;
        assert!(matches!(skaf_docs::object_selection(session), Some((_, InlineObject::Group { children, .. })) if children.len() == 2));
    });
    let group = view.debug_bounds("picture-frame").unwrap().center();
    right_click(&mut view, group);
    click(&mut view, "word-drawing-ungroup");
    assert_eq!(locks(&mut view), [false, false]);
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
        }
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
        assert!(view.debug_bounds("word-picture-format").is_some());
    }
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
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
fn word_picture_moves_inline_and_reopens_picture_format(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let original = view.debug_bounds("picture-frame").unwrap();
    let end = point(original.right() + px(60.), original.bottom() - px(4.));
    let mods = Modifiers::default();
    view.simulate_mouse_down(original.center(), MouseButton::Left, mods);
    view.simulate_mouse_move(end, MouseButton::Left, mods);
    draw(&mut view);
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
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
            let tab = e.word_mut().unwrap();
            tab.view.continuous = true;
            let session = &mut tab.session;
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
            editor.read(cx).word().unwrap().session.undo_history().len(),
            steps
        );
    });
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(view.debug_bounds("picture-frame").unwrap(), preview);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let session = &mut e.word_mut().unwrap().session;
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
            let session = &mut e.word_mut().unwrap().session;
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
            let session = &editor.read(cx).word().unwrap().session;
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
            let session = &editor.read(cx).word().unwrap().session;
            let (_, picture) = skaf_docs::object_selection(session).unwrap();
            picture.frame().unwrap().2.wrap
        })
    };

    assert_eq!(wrap(&mut view), Wrap::Inline);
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
            let session = &editor.read(cx).word().unwrap().session;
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
        let session = &editor.read(cx).word().unwrap().session;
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
        let session = &editor.read(cx).word().unwrap().session;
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
        let session = &editor.read(cx).word().unwrap().session;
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
        session.set_selection(Selection {
            anchor: pos.clone(),
            focus: Pos::body(0, skaf_docs::doc::para::OBJ.len_utf8()),
        });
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
            let s = &editor.read(cx).word().unwrap().session;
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
                    .word_mut()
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
        let session = &editor.read(cx).word().unwrap().session;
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
            let session = &editor.read(cx).word().unwrap().session;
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
        let session = &editor.read(cx).word().unwrap().session;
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
                let session = &mut e.word_mut().unwrap().session;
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
            let session = &editor.read(cx).word().unwrap().session;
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
