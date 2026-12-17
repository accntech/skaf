use super::{Appearance, Property, TOOLS, color_channels};
use crate::{Command, Editor, Panel, Preferences, Root, Tool, canvas};
use baya_pdf_engine::Shape;
use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};

#[test]
fn invalid_markup_fields_cannot_produce_invisible_strokes_or_bad_values() {
    let mut appearance = Appearance::initial(Tool::Pen);
    let initial = appearance.clone();
    for (property, invalid) in [
        (Property::Width, "0"),
        (Property::Radius, "-1"),
        (Property::Radius, "inf"),
        (Property::Width, "NaN"),
        (Property::Opacity, "101"),
        (Property::Opacity, "0"),
        (Property::Color, "bad hex"),
        (Property::FillOpacity, "-2"),
    ] {
        assert!(
            property
                .parse(invalid, &mut appearance, Tool::Pen)
                .is_none()
        );
        assert_eq!(appearance, initial);
    }
    Property::Width
        .parse("3.5", &mut appearance, Tool::Pen)
        .unwrap();
    Property::Color
        .parse("#abc", &mut appearance, Tool::Pen)
        .unwrap();
    assert_eq!(appearance.style.width, 3.5);
    assert_eq!(appearance.style.color, color_channels(0xaabbcc));
}

#[gpui::test]
fn radius_stepper_keeps_its_squircle_when_focus_leaves(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(900.), px(800.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        view.update(cx, |e, cx| e.dispatch(Command::Mode(Tool::Box), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        let field = &editor.read(cx).markup.inspector.as_ref().unwrap().fields[&Property::Radius];
        field.clone().update(cx, |input, cx| input.focus(w, cx));
    });
    let inner = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let ring = editor.read(cx).colors().ring.into();
        let (paint, _) = crate::ui::surface::painted(w)
            .find(|(p, _)| p.even_odd.as_bool() && p.color.as_solid() == Some(ring))
            .expect("focused stepper outline");
        paint.bounds.inset(px(2.).scale(w.scale_factor()))
    });
    view.update(|w, cx| w.focus(&editor.read(cx).focus.clone(), cx));
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let line = editor.read(cx).colors().line.into();
        assert!(crate::ui::surface::painted(w).any(|(p, _)| {
            p.even_odd.as_bool()
                && p.color.as_solid() == Some(line)
                && p.bounds.inset(px(1.).scale(w.scale_factor())) == inner
        }));
    });
}

#[gpui::test]
fn tool_defaults_and_existing_annotation_edits_are_independent(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(780.), px(720.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            for (tool, _) in TOOLS {
                e.dispatch(Command::Mode(tool), w, cx);
                assert_eq!(e.panel, Some(Panel::Edit));
                assert!(e.markup.visible(Panel::Edit, tool));
                let i = e.markup.inspector.as_ref().unwrap();
                assert_eq!(
                    i.fields.contains_key(&Property::Width),
                    matches!(
                        tool,
                        Tool::Underline | Tool::Pen | Tool::Box | Tool::Sign | Tool::Note
                    )
                );
                assert_eq!(
                    i.fields.contains_key(&Property::Fill),
                    matches!(tool, Tool::Box | Tool::Note)
                );
            }
            e.dispatch(Command::TogglePanel(Panel::Edit), w, cx);
            assert_eq!(e.tool, Tool::Select);
            assert!(e.markup.inspector.is_none());
            e.dispatch(Command::Mode(Tool::Box), w, cx);
            e.change_markup(
                |a| {
                    a.style.width = 4.;
                    a.style.fill = Some([0., 1., 0.]);
                    a.style.fill_opacity = Some(0.25);
                },
                w,
                cx,
            );
            let original = e.markup.style(Tool::Box);
            let prefs = Preferences::load();
            let restored = super::Markup::from_preferences(&prefs.editing);
            assert_eq!(restored.style(Tool::Box), original);
            assert_eq!(
                restored.style(Tool::Pen),
                Appearance::initial(Tool::Pen).style
            );
            e.dispatch(Command::Mode(Tool::Pen), w, cx);
            assert_eq!(e.markup.style(Tool::Pen).width, 2.);
            e.dispatch(Command::Mode(Tool::Box), w, cx);
            assert_eq!(e.markup.style(Tool::Box), original);
            let shape = Shape::Rectangle {
                rect: [40., 50., 140., 110.],
            };
            let mark = canvas::Mark::Rectangle(
                super::BoxFrame::from_rect([42., 52., 138., 108.]),
                Default::default(),
                original.clone(),
            );
            e.annotate(shape, String::new(), Some(mark), cx).unwrap();
            let index = e
                .doc()
                .unwrap()
                .info
                .annotations
                .iter()
                .find(|a| a.subtype == "Square")
                .unwrap()
                .index;
            e.format_existing(0, index, w, cx).unwrap();
            let props = |e: &Editor| e.doc().unwrap().comment_props(0, index).unwrap();
            let width = e.markup.inspector.as_ref().unwrap().fields[&Property::Width].clone();
            e.change_markup(|a| a.style.width = 6., w, cx);
            e.change_markup(|a| a.style.fill = Some([1., 0., 0.]), w, cx);
            assert_eq!(props(e).width, Some(6.));
            assert_eq!(props(e).fill, Some([1., 0., 0.]));
            assert_eq!(props(e).fill_opacity, Some(0.25));
            assert_eq!(e.markup.style(Tool::Box), original);
            assert_eq!(
                e.markup.inspector.as_ref().unwrap().fields[&Property::Width],
                width
            );
            // Picking the same value again must leave the preceding edit on top.
            e.change_markup(|a| a.style.fill = Some([1., 0., 0.]), w, cx);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(props(e).width, Some(6.));
            assert_eq!(props(e).fill, original.fill);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(props(e).width, Some(4.));
            e.dispatch(Command::Redo, w, cx);
            assert_eq!(props(e).width, Some(6.));
            e.change_markup(|a| a.style.opacity = 0.5, w, cx);
            assert_eq!(props(e).opacity, 0.5);
            let mut settings = Preferences::load().editing;
            let restored = super::Markup::from_preferences(&settings);
            assert_eq!(restored.style(Tool::Box), original);
            settings.remember_markup_styles = false;
            let restored = super::Markup::from_preferences(&settings);
            assert_eq!(
                restored.style(Tool::Box),
                Appearance::initial(Tool::Box).style
            );
            assert_eq!(
                e.markup.inspected_comment(e.doc().unwrap()),
                Some((0, index))
            );
        });
    });
}

#[gpui::test]
fn underline_width_follows_the_selection_and_edits_keep_the_tool_default(cx: &mut TestAppContext) {
    use baya_pdf_engine::render::{PageRenderer, RenderRequest, RequestKind};
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(900.), px(720.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Mode(Tool::Underline), w, cx);
            let field = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            assert_eq!(field.read(cx).value().as_str(), "1");
            field.update(cx, |input, cx| input.replace_all("3.5", w, cx));
        });
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Mode(Tool::Select), w, cx);
            let doc = e.doc().unwrap();
            let mut renderer = PageRenderer::new(
                doc.display.clone(),
                e.session.render_config(doc.id).unwrap(),
            );
            let text = renderer
                .render(RenderRequest {
                    page: 0,
                    kind: RequestKind::Text,
                    ..Default::default()
                })
                .text
                .unwrap();
            e.preview.text = Some((0, text));
            e.selected_text = Some(0..4);
            e.dispatch(Command::MarkSelection(Tool::Underline), w, cx);
            let index = e
                .doc()
                .unwrap()
                .info
                .annotations
                .iter()
                .find(|a| a.subtype == "Underline")
                .unwrap()
                .index;
            e.format_existing(0, index, w, cx).unwrap();
            let field = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            assert_eq!(field.read(cx).value().as_str(), "3.5");
            e.change_markup(|a| a.style.width = 2., w, cx);
            assert_eq!(
                e.doc().unwrap().comment_props(0, index).unwrap().width,
                Some(2.)
            );
            assert_eq!(e.markup.style(Tool::Underline).width, 3.5);
        });
    });
}

#[gpui::test]
fn note_controls_auto_apply_and_undo_each_adjustment(cx: &mut TestAppContext) {
    use gpui::Focusable;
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
    let props = |e: &Editor| e.doc().unwrap().comment_props(0, 0).unwrap();
    let rect = |e: &Editor| e.doc().unwrap().info.annotations[0].rect;
    let yellow = Some(color_channels(0xffd100));
    let before = view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = e.session.create_blank(300., 400., 1).unwrap();
            let id = e.session.open_new("Sticky notes.pdf", bytes).unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::Note), w, cx);
            assert_eq!(e.markup.style(Tool::Note).fill, None);
            e.markup.change(
                |a| {
                    a.style.fill = yellow;
                    a.style.width = 2.5;
                },
                w,
                cx,
            );
            e.annotate(
                Shape::Note {
                    at: [60., 200.],
                    icon: Default::default(),
                },
                "Confirm".into(),
                None,
                cx,
            )
            .unwrap();
            assert_eq!(props(e).fill, yellow);
            e.format_existing(0, 0, w, cx).unwrap();
            let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            assert_eq!(width.read(cx).value().as_str(), "2.5");
            rect(e)
        })
    });
    view.run_until_parked();
    let click = |view: &mut VisualTestContext, selector| {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = view
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector} in the sticky-note panel"));
        view.simulate_click(bounds.center(), Default::default());
        view.run_until_parked();
    };
    for (selector, expected) in [
        ("Increase stroke width", 3.),
        ("Decrease stroke width", 2.5),
        ("Increase stroke width", 3.),
    ] {
        click(&mut view, selector);
        view.update(|_, cx| {
            let e = editor.read(cx);
            let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            assert_eq!(width.read(cx).value().as_str(), expected.to_string());
            assert_eq!(props(e).width, Some(expected));
            assert_eq!(rect(e), before);
        });
    }
    click(&mut view, "Decrease icon size by 1 point");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(props(e).width, Some(3.));
            assert_eq!(rect(e)[2], before[2] - 1.);
            assert_eq!(e.markup.style(Tool::Note).fill, yellow);
            assert_eq!(e.markup.style(Tool::Note).width, 2.5);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(rect(e), before);
            assert_eq!(props(e).width, Some(3.));
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(props(e).width, Some(2.5));
        });
    });

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            w.focus(&width.read(cx).focus_handle(cx), cx);
            width.update(cx, |input, cx| input.replace_all("4", w, cx));
            assert_eq!(props(e).width, Some(2.5));
        });
    });
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(props(e).width, Some(4.));
            assert_eq!(e.markup.inspected_comment(e.doc().unwrap()), Some((0, 0)));
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(
                props(e).width,
                Some(2.5),
                "Enter and blur create one undo step"
            );
        });
    });

    for (value, expected) in [("9999", 2.5), ("4.5", 4.5)] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
                w.focus(&width.read(cx).focus_handle(cx), cx);
                width.update(cx, |input, cx| input.replace_all(value, w, cx));
            });
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.run_until_parked();
        view.update(|w, cx| {
            let focus = editor.read(cx).focus.clone();
            w.focus(&focus, cx);
            w.draw(cx).clear(cx);
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(props(e).width, Some(expected));
            assert_eq!(e.markup.inspected_comment(e.doc().unwrap()), Some((0, 0)));
        });
    }

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            w.focus(&width.read(cx).focus_handle(cx), cx);
            width.update(cx, |input, cx| input.replace_all("7", w, cx));
        });
    });
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
        assert_eq!(width.read(cx).value().as_str(), "4.5");
        assert_eq!(props(e).width, Some(4.5));
    });

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let width = &e.markup.inspector.as_ref().unwrap().fields[&Property::Width];
            w.focus(&width.read(cx).focus_handle(cx), cx);
            width.update(cx, |input, cx| input.replace_all("5", w, cx));
            let (lock, _, enabled) = e.selected_comment_lock(cx).unwrap();
            assert!(enabled);
            e.dispatch(lock, w, cx);
            assert_eq!(props(e).width, Some(5.));
            assert!(props(e).locked);
            e.dispatch(Command::Undo, w, cx);
            assert!(!props(e).locked);
            assert_eq!(props(e).width, Some(5.));
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(props(e).width, Some(4.5));
        });
    });
}

#[gpui::test]
fn drag_overlaps_keep_offsets_and_print_settings_across_rotations(cx: &mut TestAppContext) {
    use crate::Edit;
    use baya_pdf_engine::{NewAnnotation, Style};
    use gpui::{Bounds, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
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
            let bytes = e.session.create_blank(300., 400., 1).unwrap();
            let id = e.session.open_new("Overlapping marks.pdf", bytes).unwrap();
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
                    crate::content::user_to_view(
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
    use baya_pdf_engine::{Edit, NewAnnotation, Style};
    use gpui::{Bounds, MouseDownEvent, MouseUpEvent, point};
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
            let bytes = e.session.create_blank(300., 400., 1).unwrap();
            let id = e.session.open_new("Resize.pdf", bytes).unwrap();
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
                let bytes = e.session.save_bytes(id).unwrap();
                e.session.mark_saved(id, bytes, None).unwrap();
                let doc = e.session.get(id).unwrap();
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
    use super::BoxControl;
    use baya_pdf_engine::{Edit, NewAnnotation, NoteIcon, Style};
    use gpui::{Bounds, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point};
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
            let blank = e.session.create_blank(400., 400., 1).unwrap();
            let id = e.session.open_new("Star note.pdf", blank).unwrap();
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
            let bytes = e.session.save_bytes(id).unwrap();
            let saved = e.session.open("Saved star.pdf", None, bytes, None).unwrap();
            let doc = e.session.get(saved).unwrap();
            let saved_frame = super::Frame::for_mark(doc, 0, &doc.info.annotations[0])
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

#[cfg(debug_assertions)]
#[gpui::test]
fn comment_rows_select_reveal_and_protect_the_page_handles(cx: &mut TestAppContext) {
    use super::BoxControl;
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
            let bytes = e.session.create_blank(612., 792., 2).unwrap();
            let id = e
                .session
                .open_new("Select from comments.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.goto(1, cx);
            for (text, at) in [("Gate", [550., 80.]), ("Itinerary", [50., 700.])] {
                e.annotate(
                    Shape::Note {
                        at,
                        icon: baya_pdf_engine::NoteIcon::Star,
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
            let blank = e.session.create_blank(400., 500., 2).unwrap();
            let id = e.session.open_new("Lock.pdf", blank).unwrap();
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
            let bytes = e.session.save_bytes(e.id().unwrap()).unwrap();
            let id = e.session.open("Saved.pdf", None, bytes, None).unwrap();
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
        let [l, t, r, b] = super::Frame::for_comment(doc, note).unwrap().bounds;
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
    use baya_pdf_engine::Markup;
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
            let blank = e.session.create_blank(400., 500., 1).unwrap();
            let id = e.session.open_new("Marks.pdf", blank).unwrap();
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

#[gpui::test]
fn pencil_handles_turn_and_resize_the_strokes_on_a_rotated_page(cx: &mut TestAppContext) {
    use super::{BoxControl, Frame};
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
            let bytes = e.session.create_blank(400., 400., 1).unwrap();
            let id = e.session.open_new("Pencil.pdf", bytes).unwrap();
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
            let bytes = e.session.save_bytes(id).unwrap();
            let saved = e
                .session
                .open("Saved pencil.pdf", None, bytes, None)
                .unwrap();
            let doc = e.session.get(saved).unwrap();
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
            let bytes = e.session.create_blank(400., 400., 1).unwrap();
            let id = e.session.open_new("Rectangles.pdf", bytes).unwrap();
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
            assert!(matches!(e.notice_action, Some(Command::Undo)));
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
    use super::{BoxControl, Corners};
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
            let bytes = e.session.create_blank(400., 400., 1).unwrap();
            let id = e.session.open_new("Corners.pdf", bytes).unwrap();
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
            let square = super::BoxFrame {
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
