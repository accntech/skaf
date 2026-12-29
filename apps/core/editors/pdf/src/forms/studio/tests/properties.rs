use super::*;

#[gpui::test]
fn radio_groups_comb_and_choice_settings_survive_save(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, false);
    for (index, kind) in [
        Kind::Radio,
        Kind::Radio,
        Kind::Comb,
        Kind::Check,
        Kind::Signature,
        Kind::Dropdown,
        Kind::List,
        Kind::Date,
    ]
    .into_iter()
    .enumerate()
    {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let action = if index == 1 {
                    StudioAction::AddOption
                } else {
                    StudioAction::Place(kind)
                };
                e.dispatch(Command::Studio(action), w, cx);
            })
        });
        let start = [45., 28. + index as f32 * 55.];
        drag(&mut view, &editor, start, start);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                assert!(e.studio_target().is_some(), "field {index}");
                match kind {
                    Kind::Comb => e.studio_set_property(Property::Cells, "6", cx).unwrap(),
                    Kind::Dropdown | Kind::List => e
                        .studio_set_property(Property::Options, "First, Second, Third", cx)
                        .unwrap(),
                    Kind::Radio if index == 1 => {
                        e.studio_set_property(Property::Export, "Yes", cx).unwrap()
                    }
                    _ => (),
                }
            })
        });
    }
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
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
            let fields = &e.workspace.primary.session.get(id).unwrap().form;
            assert_eq!(fields.len(), 7);
            let radio = fields
                .iter()
                .find(|f| f.kind == FormFieldKind::Radio)
                .unwrap();
            assert_eq!(radio.widgets.len(), 2);
            assert_eq!(radio.export_of(1), Some("Yes"));
            assert!(fields.iter().any(|f| f.is_comb() && f.max_len == Some(6)));
            assert!(fields.iter().any(|f| f.kind == FormFieldKind::Signature));
            assert_eq!(fields.iter().filter(|f| f.options.len() == 3).count(), 2);
        })
    });
}

#[gpui::test]
fn group_properties_and_option_removal_have_distinct_scopes(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            for action in [
                StudioAction::Place(Kind::Radio),
                StudioAction::Center,
                StudioAction::AddOption,
                StudioAction::Center,
            ] {
                e.dispatch(Command::Studio(action), w, cx);
            }
            assert_eq!(e.studio_overlap_count(), 1);
            e.studio_set_property(Property::Measure(super::super::Measure::Top), "50", cx)
                .unwrap();
            assert_eq!(e.studio_overlap_count(), 0);
            e.studio_set_property(Property::Name, "Consent", cx)
                .unwrap();
            e.studio_set_property(Property::Export, "No", cx).unwrap();
            e.dispatch(Command::Studio(StudioAction::Required), w, cx);
            let (f, i) = e.studio_target().unwrap();
            assert!(f.has(field_flags::REQUIRED));
            assert_eq!(f.widgets.len(), 2);
            assert_eq!(f.export_of(i), Some("No"));
            assert!(e.studio.expanded.contains(&0));
            e.dispatch(Command::Studio(StudioAction::Delete), w, cx);
            let remaining = &e.doc().unwrap().form[0];
            assert_eq!(remaining.name, "Consent");
            assert_eq!(remaining.widgets.len(), 1);
            assert_ne!(remaining.export_of(0), Some("No"));
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().form[0].widgets.len(), 2);
            e.dispatch(Command::Studio(StudioAction::Select(0, 0)), w, cx);
            e.dispatch(Command::Studio(StudioAction::DeleteGroup), w, cx);
            assert!(e.doc().unwrap().form.is_empty());
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().form[0].widgets.len(), 2);
        })
    });
}

#[gpui::test]
fn dropdown_selects_another_field_without_leaving_properties(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Detect), w, cx)
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Apply), w, cx);
            e.dispatch(Command::Studio(StudioAction::Select(0, 0)), w, cx);
        });
        w.draw(cx).clear(cx);
    });
    let trigger = view.debug_bounds("studio-switch-field").unwrap();
    view.simulate_click(trigger.center(), Modifiers::default());
    view.simulate_keystrokes("down down enter");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(editor.read(cx).studio_target().unwrap().0.name, "Email");
    });
    assert!(view.debug_bounds("studio-detect").is_none());
    assert!(view.debug_bounds("studio-width").is_some());
}
