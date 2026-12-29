use super::*;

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
        let view = cx.new(|cx| Editor::with_test_document(w, cx));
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
        let (paint, _) = crate::ui::test_support::painted(w)
            .find(|(p, _)| p.even_odd.as_bool() && p.color.as_solid() == Some(ring))
            .expect("focused stepper outline");
        paint.bounds.inset(px(2.).scale(w.scale_factor()))
    });
    view.update(|w, cx| w.focus(&editor.read(cx).focus.clone(), cx));
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let line = editor.read(cx).colors().line.into();
        assert!(crate::ui::test_support::painted(w).any(|(p, _)| {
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
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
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
            let restored = super::super::Markup::from_preferences(&prefs.editing);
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
                super::super::BoxFrame::from_rect([42., 52., 138., 108.]),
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
            let restored = super::super::Markup::from_preferences(&settings);
            assert_eq!(restored.style(Tool::Box), original);
            settings.remember_markup_styles = false;
            let restored = super::super::Markup::from_preferences(&settings);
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
    use skaf_pdf_engine::UnderlineStyle;
    use skaf_pdf_engine::render::{PageRenderer, RenderRequest, RequestKind};
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1120.), px(720.)), |w, cx| {
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let pdf = editor
                .workspace
                .primary
                .session
                .create_from_text("Notes", "Selected text")
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Notes.pdf", pdf)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
        });
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let button = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(button.center(), gpui::Modifiers::default());
        v.run_until_parked();
    };
    click(&mut view, "Underline  U-corner");
    click(&mut view, "Dot-dash underline");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.tool, Tool::Underline);
            assert_eq!(e.markup.underline_style(), UnderlineStyle::DotDash);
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
                e.workspace.primary.session.render_config(doc.id).unwrap(),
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
            assert_eq!(
                e.doc().unwrap().underline_style(0, index),
                UnderlineStyle::DotDash
            );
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
    click(&mut view, "markup-underline-style");
    click(&mut view, "Wavy underline");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let index = e.doc().unwrap().info.annotations[0].index;
            assert_eq!(
                e.doc().unwrap().underline_style(0, index),
                UnderlineStyle::Wave
            );
            assert_eq!(e.markup.underline_style(), UnderlineStyle::DotDash);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(
                e.doc().unwrap().underline_style(0, index),
                UnderlineStyle::DotDash
            );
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
                .open_new("Sticky notes.pdf", bytes)
                .unwrap();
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
