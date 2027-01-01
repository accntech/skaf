use super::*;

#[gpui::test]
fn pencil_handles_turn_and_resize_the_strokes_on_a_rotated_page(cx: &mut TestAppContext) {
    use super::super::{BoxControl, Frame};
    use gpui::{Bounds, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(960.), px(740.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(e.clone());
        Root::new(e, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.unwrap().update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(400., 400., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Pencil.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Rotate(90), w, cx);
            let strokes = vec![
                vec![[150., 120.], [155., 175.], [232., 208.]],
                vec![[202., 249.], [250., 280.]],
            ];
            e.annotate(
                Shape::Ink {
                    strokes: strokes.clone(),
                },
                String::new(),
                None,
                cx,
            )
            .unwrap();
            e.format_existing(0, 0, w, cx).unwrap();
            let frame = |e: &Editor| e.markup.size_fields().unwrap().frame;
            let original = frame(e)
                .symbol
                .expect("pencil uses the shared selection frame");
            assert_eq!(original.angle, 0.);
            assert!(frame(e).rectangle.is_none());
            for zoom in [0.4, 1., 3.] {
                let pt = 1. / f64::from(zoom);
                let border = original.outline(pt);
                for dir in [
                    [-1, -1],
                    [0, -1],
                    [1, -1],
                    [-1, 0],
                    [1, 0],
                    [-1, 1],
                    [0, 1],
                    [1, 1],
                ] {
                    assert_eq!(
                        frame(e).pick(border.grip(dir), zoom),
                        Some(BoxControl::Resize(dir))
                    );
                }
                assert_eq!(
                    frame(e).pick(border.rotation_handle(pt, frame(e).page).1, zoom),
                    Some(BoxControl::Rotate)
                );
                assert_eq!(frame(e).pick(original.center, zoom), None);
            }
            e.scale = 2.;
            let origin = point(px(12.), px(24.));
            e.page_bounds
                .set(Bounds::new(origin, size(px(800.), px(800.))));
            let pos = |[x, y]: [f64; 2]| origin + point(px(x as f32 * 2.), px(y as f32 * 2.));
            let mut drag = |e: &mut Editor, start, end, shift| {
                let generation = e.doc().unwrap().edit_generation();
                let modifiers = Modifiers {
                    shift,
                    ..Default::default()
                };
                assert!(e.begin_move(
                    &MouseDownEvent {
                        position: pos(start),
                        modifiers,
                        ..Default::default()
                    },
                    w,
                    cx
                ));
                assert!(e.track_move(
                    &MouseMoveEvent {
                        position: pos(end),
                        modifiers,
                        ..Default::default()
                    },
                    cx
                ));
                assert_eq!(e.doc().unwrap().edit_generation(), generation);
                assert!(e.finish_move(
                    &MouseUpEvent {
                        position: pos(end),
                        modifiers,
                        ..Default::default()
                    },
                    w,
                    cx
                ));
                frame(e).symbol.unwrap()
            };
            let knob = original.outline(0.5).rotation_handle(0.5, frame(e).page).1;
            let [x, y] = original.center;
            let turned = drag(e, knob, [x + 70., y - 65.], true);
            assert!((turned.angle - 45.).abs() < 0.001);
            let right = turned.outline(0.5).grip([1, 0]);
            let wide = drag(e, right, [right[0] + 20., right[1] + 20.], false);
            let close = |a: [f64; 2], b: [f64; 2]| {
                assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 0.001, "{a:?} vs {b:?}")
            };
            close(wide.grip([-1, 0]), turned.grip([-1, 0]));
            close(
                wide.size,
                [original.size[0] + 20_f64.hypot(20.), original.size[1]],
            );
            assert!(!e.markup.draft_changed(cx));
            let bytes = e.workspace.primary.session.save_bytes(id).unwrap();
            let saved = e
                .workspace
                .primary
                .session
                .open("Saved pencil.pdf", None, bytes, None)
                .unwrap();
            let doc = e.workspace.primary.session.get(saved).unwrap();
            let info = &doc.info.pages[0];
            let selected = Frame::for_comment(doc, &doc.info.annotations[0]).unwrap();
            assert_eq!(selected.symbol, Some(wide));
            assert_eq!(doc.comment_props(0, 0).unwrap().width, Some(2.));
            let result = doc.resize_strokes(0, 0).unwrap();
            assert_eq!(result.len(), strokes.len());
            for (src, dst) in strokes.iter().zip(&result) {
                assert_eq!(src.len(), dst.len());
                for (&[u, v], &[a, b]) in src.iter().zip(dst) {
                    let original_point = original.local(info.user_to_view_f64(u, v));
                    let mut expected = original_point;
                    expected[0] += (v - 120.) / 160. * 20_f64.hypot(20.);
                    close(info.user_to_view_f64(a, b), wide.world(expected));
                    assert!(doc.annotation_drag_hit(0, 0, [a, b], 0.));
                }
            }
            e.dispatch(Command::Undo, w, cx);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().resize_strokes(0, 0).unwrap(), strokes);
        });
    });
}

#[gpui::test]
fn delete_key_removes_the_selected_rectangle_and_undo_restores_it(cx: &mut TestAppContext) {
    use gpui::point;
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(960.), px(740.)), |w, cx| {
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
                .create_blank(400., 400., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Rectangles.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            for (label, rect) in [
                ("Selected", [50., 250., 225., 350.]),
                ("Neighbor", [50., 50., 225., 150.]),
            ] {
                e.annotate(Shape::Rectangle { rect }, label.into(), None, cx)
                    .unwrap();
            }
            w.focus(&e.focus, cx);
        });
    });

    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    for key in ["delete", "backspace"] {
        let on_stroke = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let page = &e.doc().unwrap().info.pages[0];
            let [x, y] = page.user_to_view_f64(50., 300.);
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        });
        view.simulate_click(on_stroke, Default::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.markup.selected_component(e.doc(), 0), Some(0));
        });

        view.simulate_keystrokes(key);
        view.update(|_, cx| {
            let e = editor.read(cx);
            let annotations = &e.doc().unwrap().info.annotations;
            assert_eq!(annotations.len(), 1);
            assert_eq!(annotations[0].contents.as_deref(), Some("Neighbor"));
            assert!(e.markup.movement.selected.is_none());
            assert!(e.dialog.is_none());
            assert!(matches!(e.notices.notice_action(), Some(Command::Undo)));
        });

        view.simulate_keystrokes(undo);
        view.update(|_, cx| {
            let annotations = &editor.read(cx).doc().unwrap().info.annotations;
            assert_eq!(annotations.len(), 2);
            assert!(
                annotations
                    .iter()
                    .any(|a| a.contents.as_deref() == Some("Selected"))
            );
        });
    }
}

#[gpui::test]
fn rectangle_corner_handles_follow_rotation_and_commit_only_on_release(cx: &mut TestAppContext) {
    use super::super::{BoxControl, Corners};
    use gpui::{Bounds, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(960.), px(740.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(e.clone());
        Root::new(e, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.unwrap().update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(400., 400., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Corners.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.annotate(
                Shape::Rectangle {
                    rect: [100., 145., 300., 255.],
                },
                "Room".into(),
                None,
                cx,
            )
            .unwrap();
            e.format_existing(0, 0, w, cx).unwrap();
            let frame = |e: &Editor| e.markup.size_fields().unwrap().frame;
            let corners = |e: &Editor| Corners::read(e.doc().unwrap(), 0, 0);
            let origin = point(px(12.), px(24.));
            e.scale = 2.;
            e.page_bounds
                .set(Bounds::new(origin, size(px(800.), px(800.))));
            let pos = |[x, y]: [f64; 2]| origin + point(px(x as f32 * 2.), px(y as f32 * 2.));
            let drag = |e: &mut Editor,
                        start,
                        end,
                        w: &mut gpui::Window,
                        cx: &mut gpui::Context<Editor>| {
                let generation = e.doc().unwrap().edit_generation();
                assert!(e.begin_move(
                    &MouseDownEvent {
                        position: pos(start),
                        ..Default::default()
                    },
                    w,
                    cx
                ));
                assert!(e.track_move(
                    &MouseMoveEvent {
                        position: pos(end),
                        ..Default::default()
                    },
                    cx
                ));
                assert_eq!(e.doc().unwrap().edit_generation(), generation);
                assert!(e.finish_move(
                    &MouseUpEvent {
                        position: pos(end),
                        ..Default::default()
                    },
                    w,
                    cx
                ));
            };
            let first = frame(e);
            let shape = first.symbol.unwrap();
            for zoom in [0.5, 1., 3.] {
                let widgets = first
                    .rectangle
                    .unwrap()
                    .widgets(shape, zoom)
                    .collect::<Vec<_>>();
                assert_eq!(widgets.len(), 4);
                for (dir, at) in widgets {
                    assert_eq!(first.pick(at, zoom), Some(BoxControl::Radius(dir)));
                    let inward = [0, 1].map(|i| at[i] - 12. * f64::from(dir[i]));
                    let result = first.rectangle.unwrap().drag(shape, dir, at, inward);
                    assert_eq!(result.radius, 12.);
                    assert_eq!(
                        first.pick(shape.outline(1. / zoom as f64).grip(dir), zoom),
                        Some(BoxControl::Resize(dir))
                    );
                }
            }
            let rect = first.rectangle.unwrap();
            let square = super::super::BoxFrame {
                size: [110.; 2],
                angle: 37.,
                ..shape
            };
            for (dir, at) in rect.widgets(square, 2.) {
                let rounded = rect.drag(square, dir, at, square.center);
                assert_eq!(rounded.radius, rect.limit(square));
                let [x, y] = square.local(at);
                let dest = square.world([x - 15. * f64::from(dir[0]), y - 15. * f64::from(dir[1])]);
                assert_eq!(rect.drag(square, dir, at, dest).radius, 15.);
            }
            let widget = first
                .rectangle
                .unwrap()
                .widgets(shape, e.scale)
                .next()
                .unwrap()
                .1;
            drag(e, widget, [widget[0] + 17., widget[1] + 17.], w, cx);
            let radius = corners(e).radius;
            assert_eq!(radius, 17.);
            assert_eq!(frame(e).bounds, first.bounds);
            assert!(!e.markup.draft_changed(cx));
            let knob = shape.outline(0.5).rotation_handle(0.5, first.page).1;
            drag(e, knob, [260., 140.], w, cx);
            let turned = frame(e);
            let shape = turned.symbol.unwrap();
            assert!((shape.angle - 45.).abs() < 0.01);
            assert!((corners(e).radius - radius).abs() < 0.01);
            let (dir, at) = turned
                .rectangle
                .unwrap()
                .widgets(shape, e.scale)
                .last()
                .unwrap();
            assert_eq!(turned.pick(at, e.scale), Some(BoxControl::Radius(dir)));
            drag(e, at, shape.center, w, cx);
            let max = turned.rectangle.unwrap().limit(shape);
            assert!((corners(e).radius - max).abs() < 0.001);
            assert!(!e.markup.draft_changed(cx));
            e.dispatch(Command::Undo, w, cx);
            assert!((corners(e).radius - radius).abs() < 0.01);
            e.format_existing(0, 0, w, cx).unwrap();
            e.change_markup(
                |a| {
                    a.corners = Corners {
                        radius: 16.,
                        squircle: true,
                    };
                },
                w,
                cx,
            );
            assert_eq!(
                corners(e),
                Corners {
                    radius: 16.,
                    squircle: true
                }
            );
            e.format_existing(0, 0, w, cx).unwrap();
            let f = frame(e);
            let shape = f.symbol.unwrap();
            let (dir, at) = f.rectangle.unwrap().widgets(shape, e.scale).next().unwrap();
            drag(e, at, shape.grip(dir), w, cx);
            assert_eq!(
                corners(e),
                Corners {
                    radius: 0.,
                    squircle: true
                }
            );
            assert!((frame(e).symbol.unwrap().angle - 45.).abs() < 0.01);
        })
    });
}
