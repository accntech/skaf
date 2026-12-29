use super::*;

#[gpui::test]
fn drag_overlaps_keep_offsets_and_print_settings_across_rotations(cx: &mut TestAppContext) {
    use crate::Edit;
    use gpui::{Bounds, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
    use skaf_pdf_engine::{NewAnnotation, Style};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(850.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.unwrap().update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(300., 400., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Overlapping marks.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            for shape in [
                Shape::Rectangle {
                    rect: [30., 40., 270., 370.],
                },
                Shape::Note {
                    at: [120., 230.],
                    icon: Default::default(),
                },
            ] {
                let mut style = Style::default_for(&shape);
                if matches!(shape, Shape::Rectangle { .. }) {
                    style.fill = Some([0., 0., 1.]);
                }
                e.edit(
                    Edit::AddAnnotation(NewAnnotation {
                        page: 0,
                        style,
                        shape,
                        contents: String::new(),
                        author: String::new(),
                    }),
                    cx,
                )
                .unwrap();
            }
            let note = |e: &Editor| {
                let doc = e.doc().unwrap();
                let a = doc
                    .info
                    .annotations
                    .iter()
                    .find(|a| a.subtype == "Text")
                    .unwrap();
                let info = &doc.info.pages[0];
                (
                    a.index,
                    crate::geometry::user_to_view(
                        info,
                        a.shown(a.rect.map(f64::from), info.rotation),
                    ),
                )
            };
            for turn in 0..4 {
                if turn != 0 {
                    e.dispatch(Command::Rotate(90), w, cx);
                }
                let (index, before) = note(e);
                e.scale = 1.5;
                let origin = point(px(22.), px(54.));
                e.page_bounds
                    .set(Bounds::new(origin, size(px(635.), px(635.))));
                let start = origin
                    + point(
                        px((before[0] + 3.) as f32 * e.scale),
                        px((before[1] + 7.) as f32 * e.scale),
                    );
                let end = start + point(px(45.), px(-30.));
                let press = MouseDownEvent {
                    position: start,
                    ..Default::default()
                };
                let release = MouseUpEvent {
                    position: end,
                    ..Default::default()
                };
                let move_event = MouseMoveEvent {
                    position: end,
                    ..Default::default()
                };
                assert!(e.begin_move(&press, w, cx));
                e.track_move(&move_event, cx);
                assert_eq!(note(e).1, before, "the draft is not a PDF edit");
                e.markup.cancel_move(cx);
                assert!(!e.finish_move(&release, w, cx));
                assert!(e.begin_move(&press, w, cx));
                e.track_move(&move_event, cx);
                assert!(e.finish_move(&release, w, cx));
                let after = note(e).1;
                for axis in 0..4 {
                    let delta = if axis % 2 == 0 { 30. } else { -20. };
                    assert!(
                        (after[axis] - before[axis] - delta).abs() < 0.01,
                        "turn {turn}, {after:?} {before:?}"
                    );
                }
                assert_eq!(e.doc().unwrap().note_printable(0, index), Some(false));
                e.dispatch(Command::Undo, w, cx);
                assert_eq!(note(e).1, before);
                let through = MouseDownEvent {
                    modifiers: Modifiers {
                        alt: true,
                        shift: true,
                        ..Default::default()
                    },
                    ..press
                };
                assert!(
                    !e.begin_move(&through, w, cx),
                    "pass through all marks to the page"
                );
                // Reaching through the note should move the rectangle alone.
                let underneath = MouseDownEvent {
                    modifiers: Modifiers {
                        alt: true,
                        ..Default::default()
                    },
                    ..press
                };
                assert!(e.begin_move(&underneath, w, cx));
                assert!(e.finish_move(&release, w, cx));
                assert_eq!(note(e).1, before);
                e.dispatch(Command::Undo, w, cx);
            }
        })
    });
}

#[gpui::test]
fn resizing_in_view_axes_survives_save_and_undo(cx: &mut TestAppContext) {
    use gpui::{Bounds, MouseDownEvent, MouseUpEvent, point};
    use skaf_pdf_engine::{Edit, NewAnnotation, Style};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(850.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.unwrap().update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(300., 400., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Resize.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            let shape = Shape::Rectangle {
                rect: [50., 80., 150., 180.],
            };
            e.edit(
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    style: Style::default_for(&shape),
                    shape,
                    contents: String::new(),
                    author: String::new(),
                }),
                cx,
            )
            .unwrap();
            for turn in 0..4 {
                if turn != 0 {
                    e.dispatch(Command::Rotate(90), w, cx);
                }
                e.format_existing(0, 0, w, cx).unwrap();
                e.scale = 2.;
                let origin = point(px(14.), px(30.));
                e.page_bounds
                    .set(Bounds::new(origin, size(px(800.), px(800.))));
                let before = e.markup.size_fields().unwrap().frame;
                let [l, t, r, b] = before.bounds.map(|n| n as f32);
                let start = origin + point(px(r * 2. + 3.5), px(t + b));
                let down = MouseDownEvent {
                    position: start,
                    ..Default::default()
                };
                let up = MouseUpEvent {
                    position: start + point(px(40.), px(24.)),
                    ..Default::default()
                };
                assert!(e.begin_move(&down, w, cx));
                e.markup.cancel_move(cx);
                assert!(!e.finish_move(&up, w, cx));
                assert!(e.begin_move(&down, w, cx));
                assert!(e.finish_move(&up, w, cx));
                let resized = e.markup.size_fields().unwrap().frame;
                assert_eq!(resized.bounds.map(|v| v as f32), [l, t, r + 20., b]);
                assert!(!e.markup.draft_changed(cx));
                let height = e.markup.size_fields().unwrap().inputs[1].clone();
                height.update(cx, |i, cx| i.set_value("9999", w, cx));
                assert!(!e.finish_markup_size(w, cx));
                height.update(cx, |i, cx| i.set_value("65", w, cx));
                let bytes = e.workspace.primary.session.save_bytes(id).unwrap();
                e.workspace
                    .primary
                    .session
                    .mark_saved(id, bytes, None)
                    .unwrap();
                let doc = e.workspace.primary.session.get(id).unwrap();
                assert!(!resized.current(doc, 0));
                e.markup.after_save(doc, resized.generation);
                assert!(e.markup.size_fields().unwrap().frame.current(doc, 0));
                assert!(e.finish_markup_size(w, cx));
                assert_eq!(
                    e.markup
                        .size_fields()
                        .unwrap()
                        .frame
                        .bounds
                        .map(|v| v as f32),
                    [l, t, r + 20., t + 65.]
                );
                e.dispatch(Command::Undo, w, cx);
                e.format_existing(0, 0, w, cx).unwrap();
                assert_eq!(e.markup.size_fields().unwrap().frame.bounds, resized.bounds);
                e.dispatch(Command::Undo, w, cx);
            }
        });
    });
}

#[gpui::test]
fn star_note_uses_text_handles_for_resize_turn_and_move(cx: &mut TestAppContext) {
    use super::super::BoxControl;
    use gpui::{Bounds, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
    use skaf_pdf_engine::{Edit, NewAnnotation, NoteIcon, Style};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(850.)), |w, cx| {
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
                .create_blank(400., 400., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Star note.pdf", blank)
                .unwrap();
            e.switch(Some(id), cx);
            let shape = Shape::Note {
                at: [130., 220.],
                icon: NoteIcon::Star,
            };
            let green = color_channels(0x58df85);
            let style = Style {
                color: [0.; 3],
                fill: Some(green),
                ..Style::default_for(&shape)
            };
            e.edit(
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    shape,
                    style,
                    contents: "Check".into(),
                    author: String::new(),
                }),
                cx,
            )
            .unwrap();
            e.edit(
                Edit::ResizeAnnotation {
                    page: 0,
                    index: 0,
                    rect: [130., 140., 210., 220.],
                },
                cx,
            )
            .unwrap();
            e.format_existing(0, 0, w, cx).unwrap();
            let frame = |e: &Editor| e.markup.size_fields().unwrap().frame;
            let original = frame(e).symbol.unwrap();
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
            let origin = point(px(12.), px(20.));
            e.page_bounds
                .set(Bounds::new(origin, size(px(800.), px(800.))));
            let pos = |[x, y]: [f64; 2]| origin + point(px(2. * x as f32), px(2. * y as f32));
            let mut drag = |e: &mut Editor, start, end, shift| {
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
                e.track_move(
                    &MouseMoveEvent {
                        position: pos(end),
                        modifiers,
                        ..Default::default()
                    },
                    cx,
                );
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
            let right = original.outline(0.5).grip([1, 0]);
            let wide = drag(e, right, [right[0] + 30., right[1]], false);
            assert_eq!(wide.size, [110., 80.]);
            let knob = wide.outline(0.5).rotation_handle(0.5, [400.; 2]).1;
            let [x, y] = wide.center;
            let turned = drag(e, knob, [x + 44., y - 42.], true);
            assert!((turned.angle - 45.).abs() < 0.01);
            for i in 0..2 {
                assert!((wide.size[i] - turned.size[i]).abs() < 0.01);
                assert!((wide.center[i] - turned.center[i]).abs() < 0.01);
            }
            let used = turned.outline(0.5);
            let border = used.world([used.size[0] * 0.25, 0.]);
            let moved = drag(e, border, [border[0] + 24., border[1] - 15.], false);
            assert!((moved.center[0] - turned.center[0] - 24.).abs() < 0.01);
            assert!((moved.center[1] - turned.center[1] + 15.).abs() < 0.01);
            assert!((moved.angle - 45.).abs() < 0.01);
            assert_eq!(
                e.doc().unwrap().comment_props(0, 0).unwrap().fill,
                Some(green)
            );
            let bytes = e.workspace.primary.session.save_bytes(id).unwrap();
            let saved = e
                .workspace
                .primary
                .session
                .open("Saved star.pdf", None, bytes, None)
                .unwrap();
            let doc = e.workspace.primary.session.get(saved).unwrap();
            let saved_frame = super::super::Frame::for_mark(doc, 0, &doc.info.annotations[0])
                .unwrap()
                .symbol
                .unwrap();
            assert_eq!(saved_frame, moved);
            e.dispatch(Command::Undo, w, cx);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(
                e.doc().unwrap().note_orientation(0, 0),
                Some([0., 110. / 80.])
            );
        });
    });
}
