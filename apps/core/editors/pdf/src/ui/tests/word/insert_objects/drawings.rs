use super::*;
use gpui::MouseButton;
use skaf_docs::doc::{
    para::{ShapeKind, Wrap},
    props::TextVert,
};

fn tools(view: &mut VisualTestContext, editor: &Entity<Editor>) {
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Tools)),
                w,
                cx,
            )
        })
    });
    draw(view);
}

fn stroke(view: &mut VisualTestContext) {
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let start = origin + point(px(106.), px(166.));
    let end = start + point(px(165.), px(117.));
    let mods = Modifiers::default();
    view.simulate_mouse_down(start, MouseButton::Left, mods);
    view.simulate_mouse_move(end, MouseButton::Left, mods);
    draw(view);
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(view);
}

fn location(view: &mut VisualTestContext, editor: &Entity<Editor>, inside: bool) -> Point<Pixels> {
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.test_word_mut().unwrap();
            let layout = tab.session_mut().layout();
            let rect = layout.object(&Pos::body(0, 0), 0).unwrap().rect;
            let scale = tab.viewport().zoom_percent() / 75.;
            origin
                + point(
                    px((rect.x + if inside { rect.w / 2. } else { 0. }) * scale),
                    px((rect.y + rect.h / 2.) * scale),
                )
        })
    })
}

#[gpui::test]
fn word_draw_shape_cancel_style_type_and_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-basic-1");
    assert!(view.debug_bounds("word-draw-overlay").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-draw-overlay").is_none());
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .para_at(&Pos::body(0, 0))
                .unwrap()
                .objects
                .is_empty()
        )
    });
    click(&mut view, "word-shape-basic-1");
    stroke(&mut view);
    assert!(view.debug_bounds("word-draw-overlay").is_none());
    assert!(view.debug_bounds("word-shape.fill-swatch-6").is_none());
    click(&mut view, "word-shape-fill");
    click(&mut view, "word-shape.fill-swatch-6");
    assert!(view.debug_bounds("word-shape.fill-swatch-6").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some((
            _,
            InlineObject::Shape {
                kind,
                fill: Some(fill),
                float,
                ..
            },
        )) = skaf_docs::object_selection(session)
        else {
            panic!("missing selected shape")
        };
        assert_eq!(*kind, ShapeKind::RoundedRectangle);
        assert_eq!(float.wrap, Wrap::InFrontOfText);
        assert_eq!(fill.main_color().hex(), "7343A0");
    });
    let mut client = view.update(|w, cx| Editor::test_word_input(editor.clone(), w, cx));
    client.replace_text_in_range(Some(0..1), "");
    view.update(|_, cx| {
        assert!(skaf_docs::object_selection(editor.read(cx).word().unwrap().session()).is_some())
    });
    client.replace_text_in_range(Some(0..1), "Caption");
    draw(&mut view);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(matches!(session.story(), StoryRef(Some(_))));
        assert_eq!(session.doc.plain_text(session.story()), "Caption");
        assert_eq!(
            session.doc.para_at(&Pos::body(0, 0)).unwrap().text,
            OBJ.to_string()
        );
    });
    click(&mut view, "word-undo");
    view.update(|_, cx| {
        assert!(matches!(
            skaf_docs::object_selection(editor.read(cx).word().unwrap().session()),
            Some((_, InlineObject::Shape { story: None, .. }))
        ))
    });
    click(&mut view, "word-undo");
    click(&mut view, "word-undo");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .para_at(&Pos::body(0, 0))
                .unwrap()
                .objects
                .is_empty()
        )
    });
}

#[gpui::test]
fn word_draw_text_box_edit_reenter_and_select_border(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-text-box");
    click(&mut view, "word-text-box-0");
    stroke(&mut view);
    view.simulate_input("Inside");
    draw(&mut view);
    let story = view.update(|_, cx| {
        let s = editor.read(cx).word().unwrap().session();
        assert!(matches!(s.story(), StoryRef(Some(_))));
        assert_eq!(s.doc.plain_text(s.story()), "Inside");
        s.story()
    });
    let outside = view.debug_bounds("word-paper").unwrap().origin + point(px(75.), px(81.));
    view.simulate_click(outside, Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().story(),
            StoryRef::Body
        )
    });
    let center = location(&mut view, &editor, true);
    view.simulate_click(center, Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session().story(), story));
    let edge = location(&mut view, &editor, false);
    view.simulate_click(edge, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-edit-shape-text").is_some());
    click(&mut view, "word-edit-shape-text");
    view.simulate_input(" again");
    draw(&mut view);
    view.update(|_, cx| {
        let s = editor.read(cx).word().unwrap().session();
        assert_eq!(s.doc.plain_text(story), "Inside again");
        assert_eq!(
            s.doc.para_at(&Pos::body(0, 0)).unwrap().text,
            OBJ.to_string()
        );
    });
}

fn check_frame_controls(cx: &mut TestAppContext, text_box: bool) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    if text_box {
        click(&mut view, "word-panel-text-box");
        click(&mut view, "word-text-box-0");
    } else {
        click(&mut view, "word-panel-shapes");
        click(&mut view, "word-shape-basic-1");
    }
    stroke(&mut view);
    if text_box {
        view.simulate_input("Inside");
        draw(&mut view);
    }
    let frame = |view: &mut VisualTestContext| view.debug_bounds("picture-frame").unwrap();
    let drag = |view: &mut VisualTestContext, resize: bool| {
        let rect = frame(view);
        let start = if resize {
            view.debug_bounds("frame-grip-1-0").unwrap().center()
        } else if text_box {
            rect.origin + point(px(28.), px(0.))
        } else {
            rect.center()
        };
        let end = start + point(px(25.), px(17.));
        let mods = Modifiers::default();
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(view);
    };
    // Compare the unrounded document dimensions. Widget edges snap to whole pixels.
    let dimensions = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let paragraph = session.doc.para_at(&Pos::body(0, 0)).unwrap();
            let (w, h, _) = paragraph
                .objects
                .iter()
                .find_map(InlineObject::frame)
                .unwrap();
            (w, h)
        })
    };
    let (w, h) = dimensions(&mut view);
    drag(&mut view, true);
    let resized = frame(&mut view);
    let (rw, rh) = dimensions(&mut view);
    assert!(rw > w && rh > h, "{w}x{h} resized to {rw}x{rh}");
    assert!(
        (rw / rh - w / h).abs() < 0.001,
        "{w}x{h} resized to {rw}x{rh}"
    );
    drag(&mut view, false);
    let moved = frame(&mut view);
    assert_eq!(dimensions(&mut view), (rw, rh));
    assert!(moved.origin.x > resized.origin.x + px(15.));
    assert!(moved.origin.y > resized.origin.y + px(10.));
    click(&mut view, "word-picture-lock");
    click(&mut view, "word-shape-position-lock");
    drag(&mut view, false);
    drag(&mut view, true);
    assert_eq!(frame(&mut view), moved);
    if text_box {
        view.simulate_click(moved.center(), Modifiers::default());
        view.simulate_input(" again");
        draw(&mut view);
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            assert!(matches!(session.story(), StoryRef(Some(_))));
            assert_eq!(session.doc.plain_text(session.story()), "Inside again");
        });
    }
    click(&mut view, "word-shape-position-lock");
    drag(&mut view, true);
    let (uw, uh) = dimensions(&mut view);
    assert!(uw > rw, "width stayed at {uw} after unlock");
    assert_eq!(uh, rh);
    click(&mut view, "word-undo");
    assert_eq!(frame(&mut view), moved);
}

#[gpui::test]
fn word_draw_shape_moves_resizes_and_locks(cx: &mut TestAppContext) {
    check_frame_controls(cx, false);
}

#[gpui::test]
fn word_canvas_grid_snaps_shape_placement_move_and_resize(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let alignment =
        |view: &mut VisualTestContext| view.update(|_, cx| editor.read(cx).prefs.alignment);
    click(&mut view, "canvas-alignment");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert!(alignment(&mut view).grid);
    assert!(!alignment(&mut view).snap_grid);
    click(&mut view, "canvas-alignment");
    view.simulate_keystrokes("down down enter");
    draw(&mut view);
    assert!(alignment(&mut view).snap_grid);
    assert_eq!(Preferences::load().alignment, alignment(&mut view));

    let drag = |view: &mut VisualTestContext, start, end| {
        let plain = Modifiers::default();
        view.simulate_mouse_down(start, MouseButton::Left, plain);
        view.simulate_mouse_move(end, MouseButton::Left, plain);
        view.simulate_mouse_up(end, MouseButton::Left, plain);
        draw(view);
    };
    let scale = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.read(cx).word().unwrap().viewport().zoom_percent() / 75.)
    };
    let frame = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let tab = editor.test_word_mut().unwrap();
                let rect = tab
                    .session_mut()
                    .layout()
                    .object(&Pos::body(0, 0), 0)
                    .unwrap()
                    .rect;
                [rect.x, rect.y, rect.w, rect.h]
            })
        })
    };
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-basic-1");
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let zoom = scale(&mut view);
    let at = |x, y| origin + point(px(x * zoom), px(y * zoom));
    drag(&mut view, at(100., 146.), at(235., 245.));
    assert_eq!(frame(&mut view), [96., 144., 144., 96.]);

    let center = view.debug_bounds("picture-frame").unwrap().center();
    let zoom = scale(&mut view);
    drag(
        &mut view,
        center,
        center + point(px(29. * zoom), px(38. * zoom)),
    );
    assert_eq!(frame(&mut view), [120., 192., 144., 96.]);

    let grip = view.debug_bounds("frame-grip-1-1").unwrap().center();
    let zoom = scale(&mut view);
    drag(
        &mut view,
        grip,
        grip + point(px(46. * zoom), px(32. * zoom)),
    );
    assert_eq!(frame(&mut view), [120., 192., 192., 128.]);
    click(&mut view, "word-undo");
    assert_eq!(frame(&mut view), [120., 192., 144., 96.]);
}

#[gpui::test]
fn word_draw_text_box_moves_resizes_and_edits_while_locked(cx: &mut TestAppContext) {
    check_frame_controls(cx, true);
}

#[gpui::test]
fn word_draw_vertical_box_from_keyboard(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-text-box");
    click(&mut view, "word-text-box-1");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.simulate_input("Vertical");
    draw(&mut view);
    view.update(|_, cx| {
        let s = editor.read(cx).word().unwrap().session();
        let StoryRef(Some(id)) = s.story() else {
            panic!("caret outside box")
        };
        assert_eq!(s.doc.parts[&id].body.vert, TextVert::Vert);
        assert_eq!(s.doc.plain_text(s.story()), "Vertical");
    });
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-edit-shape-text").is_some());
}

#[gpui::test]
fn word_freeform_draw_and_edit_points_undo_as_separate_steps(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-freeform-0");
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let at = |x, y| origin + point(px(x), px(y));
    let start = at(110., 166.);
    let mods = Modifiers::default();
    for p in [start, at(185., 252.), at(118., 254.)] {
        view.simulate_click(p, mods);
        draw(&mut view);
    }
    assert!(view.debug_bounds("word-draw-overlay").is_some());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(
            session
                .doc
                .para_at(&Pos::body(0, 0))
                .unwrap()
                .objects
                .is_empty()
        );
    });
    view.simulate_click(start + point(px(3.), px(2.)), mods);
    draw(&mut view);
    assert!(view.debug_bounds("word-draw-overlay").is_none());
    let original = view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (pos, shape) = skaf_docs::object_selection(session).expect("selected freeform");
        assert!(matches!(shape,
            InlineObject::Shape { kind: ShapeKind::Freeform, freeform: Some(f), fill: Some(_), .. }
                if f.paths[0].closed && f.paths[0].pts.len() == 3 && !f.is_ink()));
        (pos, shape.clone())
    });
    click(&mut view, "word-shape-position-lock");
    assert!(view.debug_bounds("word-edit-freeform-points").is_none());
    click(&mut view, "word-undo");
    click(&mut view, "word-edit-freeform-points");
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let start = origin + point(px(110.), px(166.));
    let moved = start - point(px(30.), px(18.));
    view.simulate_mouse_down(start, MouseButton::Left, mods);
    view.simulate_mouse_move(moved, MouseButton::Left, mods);
    draw(&mut view);
    view.simulate_mouse_up(moved, MouseButton::Left, mods);
    draw(&mut view);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (pos, shape) = skaf_docs::object_selection(session).expect("edited freeform");
        assert_eq!(pos, original.0);
        assert_ne!(*shape, original.1);
        assert!(shape.frame().unwrap().0 > original.1.frame().unwrap().0);
    });
    view.simulate_keystrokes("escape");
    draw(&mut view);
    click(&mut view, "word-undo");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(
            skaf_docs::object_selection(session),
            Some((original.0.clone(), &original.1))
        );
    });
    click(&mut view, "word-undo");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(
            session
                .doc
                .para_at(&Pos::body(0, 0))
                .unwrap()
                .objects
                .is_empty()
        );
    });
}

#[gpui::test]
fn word_scribble_keeps_drag_samples_on_release(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-freeform-1");
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let at = |x, y| origin + point(px(x), px(y));
    let mods = Modifiers::default();
    view.simulate_mouse_down(at(112., 162.), MouseButton::Left, mods);
    for sample in [at(165., 193.), at(210., 185.), at(224., 244.)] {
        view.simulate_mouse_move(sample, MouseButton::Left, mods);
        draw(&mut view);
    }
    view.simulate_mouse_up(at(265., 251.), MouseButton::Left, mods);
    draw(&mut view);
    assert!(view.debug_bounds("word-draw-overlay").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(matches!(
            skaf_docs::object_selection(session),
            Some((_, InlineObject::Shape { kind: ShapeKind::Freeform, freeform: Some(f), fill: None, .. }))
                if !f.paths[0].closed && f.paths[0].pts.len() == 5 && !f.is_ink()
        ));
    });
}

#[gpui::test]
fn word_shape_inspector_edits_geometry_and_solid_appearance(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-basic-1");
    stroke(&mut view);
    assert!(view.debug_bounds("word-picture-alt").is_none());
    reveal_in_inspector(&mut view, "word-shape-accessibility");
    click(&mut view, "word-shape-accessibility");
    assert!(view.debug_bounds("word-picture-alt").is_some());
    reveal_in_inspector(&mut view, "word-picture-alt");
    click(&mut view, "word-shape-accessibility");
    reveal_in_inspector(&mut view, "number-input-X");
    for (id, value) in [
        ("number-input-X", "126 pt"),
        ("number-input-Y", "2 in"),
        ("number-input-Outline width", "1.5 pt"),
        ("number-input-Fill opacity", "60%"),
    ] {
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            assert!(
                skaf_docs::object_selection(session).is_some(),
                "lost selection after {id}: {:?}",
                session.sel
            );
        });
    }
    click(&mut view, "word-shape-outline");
    click(&mut view, "word-shape.outline-swatch-7");
    reveal_in_inspector(&mut view, "word-shape.effects-0");
    click(&mut view, "word-shape.effects-0");
    reveal_in_inspector(&mut view, "word-shape.effects-1");
    click(&mut view, "word-shape.effects-1");
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let session = e.test_word_mut().unwrap().session_mut();
            let (
                pos,
                InlineObject::Shape {
                    stroke,
                    stroke_width,
                    fill:
                        Some(skaf_docs::doc::fill::Fill::Flat(skaf_docs::doc::wordart::ColorOpacity {
                            color,
                            transparency,
                        })),
                    effects,
                    ..
                },
            ) = skaf_docs::object_selection(session).unwrap()
            else {
                panic!("expected a solid shape")
            };
            assert_eq!(*stroke_width, 1.5);
            assert_eq!(stroke.unwrap().hex(), "C13038");
            assert_eq!(color.hex(), "156082");
            assert_eq!(*transparency, 40.);
            assert!(effects.shadow.is_some() && effects.glow.is_some());
            let rect = session.layout().object(&pos, 0).unwrap().rect;
            assert!(
                (rect.x - 126.).abs() < 0.01 && (rect.y - 144.).abs() < 0.01,
                "{rect:?}"
            );
        });
    });
    click(&mut view, "word-shape-fill");
    click(&mut view, "word-shape.fill-none");
    assert!(view.debug_bounds("word-shape-opacity").is_none());
    click(&mut view, "word-undo");
    assert!(view.debug_bounds("word-shape-opacity").is_some());
}

#[gpui::test]
fn word_shape_text_mode_prioritizes_text_and_exits_to_frame(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-text-box");
    click(&mut view, "word-text-box-0");
    stroke(&mut view);
    view.simulate_input("Caption");
    draw(&mut view);
    let text = view.debug_bounds("word-shape-editing-text").unwrap();
    let transform = view.debug_bounds("word-picture-transform").unwrap();
    assert!(text.origin.y < transform.origin.y);
    click(&mut view, "word-shape.alignText-1");
    view.update(|_, cx| {
        let s = editor.read(cx).word().unwrap().session();
        let StoryRef(Some(id)) = s.story() else {
            panic!("left text mode")
        };
        assert_eq!(
            s.doc.parts[&id].body.anchor,
            skaf_docs::doc::props::VAlign::Center
        );
    });
    click(&mut view, "word-select-shape");
    assert!(view.debug_bounds("word-select-shape").is_none());
    assert!(view.debug_bounds("word-edit-shape-text").is_some());
    let text = view.debug_bounds("word-shape-text").unwrap();
    let appearance = view.debug_bounds("word-shape-appearance").unwrap();
    assert!(text.origin.y > appearance.origin.y);
}

#[gpui::test]
fn word_shape_color_picker_grid_and_apply(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-basic-1");
    stroke(&mut view);
    click(&mut view, "word-shape-fill");
    let theme = view.debug_bounds("word-shape.fill-theme-0").unwrap();
    let white = view.debug_bounds("word-shape.fill-swatch-1").unwrap();
    let gray = view.debug_bounds("word-shape.fill-swatch-2").unwrap();
    let black = view.debug_bounds("word-shape.fill-swatch-0").unwrap();
    assert_eq!(theme.left(), white.left());
    assert_eq!(white.bottom(), gray.top());
    assert_eq!(gray.bottom(), black.top());
    assert_eq!(
        view.debug_bounds("word-shape.fill-theme-9")
            .unwrap()
            .right(),
        view.debug_bounds("word-shape.fill-swatch-29")
            .unwrap()
            .right()
    );
    // White is present in the theme, presets and history. Only one is selected.
    view.simulate_accessibility_activation();
    click(&mut view, "word-shape.fill-swatch-7");
    click(&mut view, "word-shape-fill");
    click(&mut view, "word-shape.fill-swatch-1");
    click(&mut view, "word-shape-fill");
    let tree = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let whites = tree["nodes"]
        .as_object()
        .unwrap()
        .values()
        .map(|node| &node["aria"])
        .filter(|aria| {
            aria["label"]
                .as_str()
                .is_some_and(|label| label.starts_with("Fill ") && label.ends_with("#FFFFFF"))
        })
        .collect::<Vec<_>>();
    assert_eq!(whites.len(), 3);
    assert_eq!(
        whites
            .iter()
            .filter(|aria| aria["selected"] == true)
            .count(),
        1
    );
    click(&mut view, "word-shape.fill-hex");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("#xyz");
    draw(&mut view);
    click(&mut view, "word-shape.fill-apply");
    assert!(view.debug_bounds("word-shape.fill-hex").is_some());
    click(&mut view, "word-shape.fill-hex");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("#abc");
    draw(&mut view);
    click(&mut view, "word-shape.fill-apply");
    assert!(view.debug_bounds("word-shape.fill-hex").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some((
            _,
            InlineObject::Shape {
                fill: Some(fill), ..
            },
        )) = skaf_docs::object_selection(session)
        else {
            panic!("lost shape fill")
        };
        assert_eq!(fill.main_color().hex(), "AABBCC");
    });
}

#[gpui::test]
fn word_shape_color_picker_custom_recent_and_sample(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-basic-1");
    stroke(&mut view);
    click(&mut view, "word-shape-fill");
    click(&mut view, "word-shape.fill-hex");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("#A4516E");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    click(&mut view, "word-shape-outline");
    click(&mut view, "word-shape.outline-recent-0");
    click(&mut view, "word-shape-fill");
    click(&mut view, "word-shape-sample");
    assert!(view.debug_bounds("word-sample-overlay").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-sample-overlay").is_none());
    click(&mut view, "word-shape-fill");
    click(&mut view, "word-shape-sample");
    let paper = view.debug_bounds("word-paper").unwrap();
    view.simulate_click(paper.origin + point(px(48.), px(45.)), Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-sample-overlay").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some((
            _,
            InlineObject::Shape {
                stroke,
                fill: Some(fill),
                ..
            },
        )) = skaf_docs::object_selection(session)
        else {
            panic!("lost selection")
        };
        assert_eq!(stroke.unwrap().hex(), "A4516E");
        assert_eq!(fill.main_color().hex(), "FFFFFF");
    });
}

#[gpui::test]
fn word_shape_inline_gradient_hides_inapplicable_controls(cx: &mut TestAppContext) {
    use serde_json::json;

    let (editor, mut view) = open(cx);
    tools(&mut view, &editor);
    click(&mut view, "word-panel-shapes");
    click(&mut view, "word-shape-basic-1");
    stroke(&mut view);
    assert!(view.debug_bounds("word-shape-x").is_some());
    assert!(view.debug_bounds("word-shape-opacity").is_some());
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            session
                .run("arrange.wrap", &json!({"wrap":Wrap::Inline}))
                .unwrap();
            session
                .run(
                    "shape.fill",
                    &json!({"gradient":{"angle":45,"stops":[
                        {"pos":0,"color":"175AC7"}, {"pos":100,"color":"7E45B8"}
                    ]}}),
                )
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-shape-fill").is_some());
    assert!(view.debug_bounds("word-shape-opacity").is_none());
    assert!(view.debug_bounds("word-shape-x").is_none());
    assert!(view.debug_bounds("word-shape-y").is_none());
}
