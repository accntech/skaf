use super::*;

#[gpui::test]
fn draw_move_resize_and_fill_a_saved_field(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Text)), w, cx)
        })
    });
    drag(&mut view, &editor, [25., 40.], [165., 64.]);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let (field, i) = e.studio_target().unwrap();
            assert_eq!(field.kind, FormFieldKind::Text);
            assert!((field.widgets[i].rect[0] - 25.).abs() < 0.1);
            e.studio_set_property(Property::Name, "Customer", cx)
                .unwrap();
            e.dispatch(Command::Studio(StudioAction::Required), w, cx);
            assert!(e.studio_target().unwrap().0.has(field_flags::REQUIRED));
        })
    });
    drag(&mut view, &editor, [70., 53.], [90., 73.]);
    drag(&mut view, &editor, [185., 84.], [205., 95.]);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let (field, i) = e.studio_target().unwrap();
            let rect = widget_rect(&e.doc().unwrap().info.pages[0], &field.widgets[i]);
            for (got, expected) in rect.into_iter().zip([45., 60., 205., 95.]) {
                assert!((got - expected).abs() < 0.2, "{rect:?}");
            }
            e.dispatch(Command::Studio(StudioAction::Delete), w, cx);
            assert!(e.doc().unwrap().form.is_empty());
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().form[0].name, "Customer");
            let id = e.id().unwrap();
            let out = e.workspace.primary.session.save_bytes(id).unwrap();
            let reopened = e
                .workspace
                .primary
                .session
                .open("Saved.pdf", None, out, None)
                .unwrap();
            e.switch(Some(reopened), cx);
            assert!(e.doc().unwrap().form[0].has(field_flags::REQUIRED));
            e.dispatch(Command::TogglePanel(Panel::Fields), w, cx);
            assert!(!e.in_studio());
        })
    });
    let at = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        e.page_bounds.get().origin + point(px(63. * e.scale), px(75. * e.scale))
    });
    view.simulate_click(at, Modifiers::default());
    view.simulate_keystrokes("a b c enter");
    view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().form[0].value, ["abc"]));
}

#[gpui::test]
fn rotated_field_stays_upright_and_selection_is_page_local(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Rotate(90), w, cx);
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Text)), w, cx);
        })
    });
    drag(&mut view, &editor, [180., 90.], [40., 60.]);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let (field, i) = e.studio_target().unwrap();
            assert_eq!(field.widgets[i].rotation, 90);
            let rect = widget_rect(&e.doc().unwrap().info.pages[0], &field.widgets[i]);
            for (got, expected) in rect.into_iter().zip([40., 60., 180., 90.]) {
                assert!((got - expected).abs() < 0.2, "{rect:?}");
            }
            e.dispatch(Command::Next(1), w, cx);
            assert!(e.studio_target().is_none());
            assert_eq!(e.doc().unwrap().form.len(), 1);
        })
    });
}

#[gpui::test]
fn selection_replaces_creation_and_keyboard_placement_can_be_resized(cx: &mut TestAppContext) {
    use super::super::Measure;
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Text)), w, cx)
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    let placement = view.debug_bounds("studio-placement-panel").unwrap();
    let center = view.debug_bounds("studio-center").unwrap();
    let cancel = view.debug_bounds("studio-stop").unwrap();
    assert!(placement.contains(&center.center()));
    assert!(center.bottom() <= cancel.top());

    view.simulate_keystrokes("enter");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("studio-detect").is_none());
    assert!(view.debug_bounds("studio-rename").is_some());
    assert!(view.debug_bounds("studio-placement-panel").is_none());
    assert!(view.debug_bounds("studio-properties-panel").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let rect = |e: &Editor| {
                let (field, i) = e.studio_target().unwrap();
                widget_rect(&e.doc().unwrap().info.pages[e.page()], &field.widgets[i])
            };
            assert_eq!(rect(e), [143., 254., 277., 276.]);
            assert!(
                e.studio_set_property(Property::Measure(Measure::Width), "NaN", cx)
                    .is_err()
            );
            assert!(
                e.studio_set_property(Property::Measure(Measure::Top), "529", cx)
                    .is_err()
            );
            for (axis, value) in [
                (Measure::Left, "11.5"),
                (Measure::Top, "38"),
                (Measure::Width, "203"),
                (Measure::Height, "32"),
            ] {
                e.studio_set_property(Property::Measure(axis), value, cx)
                    .unwrap();
            }
            for (actual, expected) in rect(e).into_iter().zip([11.5, 38., 214.5, 70.]) {
                assert!((actual - expected).abs() < 0.001);
            }
            let name = e.studio_target().unwrap().0.name.clone();
            let before = e.doc().unwrap().field_look(&name).unwrap();
            e.dispatch(Command::Studio(StudioAction::ToggleBorder), w, cx);
            let after = e.doc().unwrap().field_look(&name).unwrap();
            assert_ne!(before.border.is_some(), after.border.is_some());
            assert_eq!(before.fill, after.fill);
            e.dispatch(Command::Studio(StudioAction::Cancel), w, cx);
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("studio-detect").is_some());
    assert!(view.debug_bounds("studio-rename").is_none());
}

#[gpui::test]
fn compact_placement_has_a_direct_route_back_to_properties(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, false);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Radio)), w, cx);
            e.dispatch(Command::Studio(StudioAction::Center), w, cx);
            assert!(!e.compact_drawers.inspector());
        });
        w.draw(cx).clear(cx);
    });
    // At this zoom the resize grips are farther apart than the 16 pt widget.
    let outline = view.debug_bounds("studio-radio-outline").unwrap();
    assert_eq!(outline.size, size(px(27.), px(27.)));
    let back = view.debug_bounds("studio-return").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    view.update(|w, cx| {
        assert!(editor.read(cx).compact_drawers.inspector());
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("studio-radio-add").is_some());
    assert!(view.debug_bounds("studio-return").is_none());
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        assert!(!editor.read(cx).compact_drawers.inspector());
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("studio-return").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Cancel), w, cx)
        });
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("studio-radio-outline").is_none());
}

#[gpui::test]
fn cancelling_a_studio_drag_prevents_a_late_release_from_inserting_a_field(
    cx: &mut TestAppContext,
) {
    let (mut view, editor) = studio_window(cx, false);
    let [start, end] = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Text)), w, cx)
        });
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        [[25., 40.], [165., 64.]]
            .map(|[x, y]| e.page_bounds.get().origin + point(px(x * e.scale), px(y * e.scale)))
    });
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.studio.canvas.drag().is_some());
            e.dispatch(Command::Studio(StudioAction::Cancel), w, cx);
            assert!(e.studio.canvas.drag().is_none());
        })
    });
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    view.update(|_, cx| assert!(editor.read(cx).doc().unwrap().form.is_empty()));
}
