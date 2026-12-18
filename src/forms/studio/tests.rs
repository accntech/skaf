use super::Action as StudioAction;
use super::{Kind, Property, widget_rect};
use crate::{Command, Editor, Panel, Preferences, Root};
use baya_pdf_engine::{FormFieldKind, field_flags};
use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};

pub(super) fn studio_window(
    cx: &mut TestAppContext,
    printed: bool,
) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1120.), px(820.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = if printed {
                e.session
                    .create_from_text(
                        "Test",
                        "Name: ______________________\n\nEmail: ____________________",
                    )
                    .unwrap()
            } else {
                e.session.create_blank(420., 530., 2).unwrap()
            };
            let id = e.session.open_new("Studio.pdf", bytes).unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
            assert!(e.in_studio());
        });
        w.draw(cx).clear(cx);
    });
    (view, editor)
}

fn drag(view: &mut VisualTestContext, editor: &Entity<Editor>, from: [f32; 2], to: [f32; 2]) {
    let [start, end] = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        [from, to]
            .map(|[x, y]| e.page_bounds.get().origin + point(px(x * e.scale), px(y * e.scale)))
    });
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
}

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
            let out = e.session.save_bytes(id).unwrap();
            let reopened = e.session.open("Saved.pdf", None, out, None).unwrap();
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
            let bytes = e.session.save_bytes(e.id().unwrap()).unwrap();
            let id = e.session.open("Saved.pdf", None, bytes, None).unwrap();
            let fields = &e.session.get(id).unwrap().form;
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
fn suggestions_are_optional_and_apply_in_one_undo_step(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    for action in [StudioAction::Cancel, StudioAction::Apply] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Studio(StudioAction::Detect), w, cx)
            })
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert!(!e.studio.suggestions.is_empty());
                assert!(e.doc().unwrap().form.is_empty());
                e.dispatch(Command::Studio(action), w, cx);
            })
        });
    }
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.doc().unwrap().form.len(), 2);
            e.dispatch(Command::Undo, w, cx);
            assert!(e.doc().unwrap().form.is_empty());
        })
    });
}

#[gpui::test]
fn skipping_a_suggestion_drops_its_appearance_edit_too(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    let detect = view
        .debug_bounds("studio-detect")
        .expect("Detect button")
        .center();
    view.simulate_click(detect, Modifiers::default());
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Include(0)), w, cx);
            assert_eq!(e.studio.excluded.len(), 1);
            e.dispatch(Command::Studio(StudioAction::Apply), w, cx);
            assert_eq!(e.doc().unwrap().form.len(), 1);
            assert_eq!(e.doc().unwrap().form[0].name, "Email");
        })
    });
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
fn review_treats_radio_options_as_one_suggestion(cx: &mut TestAppContext) {
    use super::{Edit, NewField, panel::suggestion_rows};
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.studio.generation = Some(e.doc().unwrap().edit_generation());
            let option = |x, label: &str| Edit::AddField {
                page: 0,
                rect: [x, 200., x + 12., 212.],
                name: Some("Consent".into()),
                kind: NewField::Radio {
                    group: Some("Consent".into()),
                    export: label.into(),
                },
            };
            e.studio.suggestions = vec![
                option(25., "Yes"),
                Edit::AddField {
                    page: 0,
                    rect: [25., 100., 150., 130.],
                    name: Some("Signature".into()),
                    kind: NewField::Signature,
                },
                option(95., "No"),
            ];
            let rows = suggestion_rows(&e.studio.suggestions);
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].options, ["Yes", "No"]);
            e.dispatch(Command::Studio(StudioAction::Include(rows[0].index)), w, cx);
            e.dispatch(Command::Studio(StudioAction::Apply), w, cx);
            let fields = &e.doc().unwrap().form;
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].kind, FormFieldKind::Signature);
        })
    });
}

#[gpui::test]
fn selection_replaces_creation_and_keyboard_placement_can_be_resized(cx: &mut TestAppContext) {
    use super::Measure;
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Text)), w, cx)
        })
    });
    view.simulate_keystrokes("enter");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("studio-detect").is_none());
    assert!(view.debug_bounds("studio-rename").is_some());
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
fn review_selection_rename_and_type_changes_are_local_until_apply(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Detect), w, cx)
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Reveal(0)), w, cx);
            assert_eq!(e.studio.review_name.as_deref(), Some("Name"));
            assert!(e.studio.excluded.is_empty());
            e.dispatch(Command::Studio(StudioAction::Include(0)), w, cx);
            assert!(
                e.studio_set_property(
                    Property::Suggestion {
                        index: 0,
                        kind: Kind::Signature
                    },
                    "Email",
                    cx
                )
                .is_err()
            );
            e.studio_set_property(
                Property::Suggestion {
                    index: 0,
                    kind: Kind::Signature,
                },
                "Signed",
                cx,
            )
            .unwrap();
            assert!(e.studio.excluded.contains("Signed"));
            assert!(e.doc().unwrap().form.is_empty());
            e.dispatch(Command::Studio(StudioAction::Include(0)), w, cx);
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("studio-edit-0").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Apply), w, cx);
            let doc = e.doc().unwrap();
            assert_eq!(doc.form.len(), 2);
            assert!(
                doc.form
                    .iter()
                    .any(|f| f.name == "Signed" && f.kind == FormFieldKind::Signature)
            );
            e.dispatch(Command::Undo, w, cx);
            assert!(e.doc().unwrap().form.is_empty());
        })
    });
}

#[gpui::test]
fn rejected_review_keeps_edits_and_exclusions(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Detect), w, cx)
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Include(0)), w, cx);
            e.studio.suggestions.push(super::Edit::DeleteField {
                name: "Missing".into(),
            });
            let draft = e.studio.suggestions.clone();
            assert!(e.studio_action(StudioAction::Apply, w, cx).is_err());
            assert_eq!(e.studio.suggestions, draft);
            assert!(e.studio.excluded.contains("Name"));
            assert!(e.doc().unwrap().form.is_empty());
        })
    });
}

#[gpui::test]
fn clicking_a_suggestion_on_paper_reveals_it_without_toggling(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Detect), w, cx)
        })
    });
    view.run_until_parked();
    let center = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let super::Edit::AddField { rect, .. } = &e.studio.suggestions[0] else {
            panic!()
        };
        let [x, y, u, v] = super::content::user_to_view(&e.doc().unwrap().info.pages[0], *rect);
        e.page_bounds.get().origin
            + point(
                px((x + u) as f32 * e.scale / 2.),
                px((y + v) as f32 * e.scale / 2.),
            )
    });
    view.simulate_click(center, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.studio.review_name.as_deref(), Some("Name"));
        assert!(e.studio.excluded.is_empty());
    });
    assert!(view.debug_bounds("studio-edit-0").is_some());
    assert!(view.debug_bounds("studio-type").is_none());
    let edit = view.debug_bounds("studio-edit-0").unwrap();
    view.simulate_click(edit.center(), Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let menu = view.debug_bounds("studio-type").unwrap();
    view.simulate_click(menu.center(), Modifiers::default());
    view.run_until_parked();
    view.simulate_keystrokes("down down enter");
    view.run_until_parked();
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_some());
        assert!(e.studio.suggestion(0).unwrap().kind == Kind::Text);
        w.draw(cx).clear(cx);
    });
    let apply = view.debug_bounds("accept").unwrap();
    view.simulate_click(apply.center(), Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert!(e.studio.reviewing());
        assert!(e.doc().unwrap().form.is_empty());
        assert!(super::panel::suggestion_rows(&e.studio.suggestions)[0].kind == Kind::Check);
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
            e.studio_set_property(Property::Measure(super::Measure::Top), "50", cx)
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
fn splitting_a_detected_group_preserves_exclusions_and_rotation(cx: &mut TestAppContext) {
    use super::{Edit, FieldProps, NewField};
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.studio.generation = Some(e.doc().unwrap().edit_generation());
            for (i, export) in ["Yes", "No"].into_iter().enumerate() {
                let left = 30. + i as f64 * 50.;
                let rect = [left, 100., left + 16., 116.];
                e.studio.suggestions.push(Edit::AddField {
                    page: 0,
                    rect,
                    name: Some("Consent".into()),
                    kind: NewField::Radio {
                        group: Some("Consent".into()),
                        export: export.into(),
                    },
                });
                e.studio.suggestions.push(Edit::SetFieldProps {
                    name: "Consent".into(),
                    props: Box::new(FieldProps {
                        rotation: Some((i, 90)),
                        rect: Some((i, rect)),
                        ..Default::default()
                    }),
                });
            }
            e.dispatch(Command::Studio(StudioAction::Reveal(0)), w, cx);
            e.dispatch(Command::Studio(StudioAction::Include(0)), w, cx);
            e.studio_set_property(
                Property::Suggestion {
                    index: 0,
                    kind: Kind::Check,
                },
                "Answer",
                cx,
            )
            .unwrap();
            assert_eq!(e.studio.excluded.len(), 2);
            assert!(e.studio.excluded.contains("Answer Yes"));
            e.dispatch(Command::Studio(StudioAction::Include(2)), w, cx);
            e.dispatch(Command::Studio(StudioAction::Apply), w, cx);
            let fields = &e.doc().unwrap().form;
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].name, "Answer No");
            assert_eq!(fields[0].kind, FormFieldKind::CheckBox);
            assert_eq!(fields[0].widgets[0].rotation, 90);
        })
    });
}

#[gpui::test]
fn compact_review_can_collapse_and_return_without_losing_drafts(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Detect), w, cx);
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Reveal(0)), w, cx);
            assert!(!e.compact_inspector_open);
        });
        w.draw(cx).clear(cx);
    });
    let back = view.debug_bounds("studio-return").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.compact_inspector_open);
            e.dispatch(Command::Studio(StudioAction::Include(0)), w, cx);
            e.studio_set_property(
                Property::Suggestion {
                    index: 0,
                    kind: Kind::Text,
                },
                "Updated",
                cx,
            )
            .unwrap();
        });
        w.draw(cx).clear(cx);
    });
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(!e.compact_inspector_open);
        assert_eq!(e.studio.review_name.as_deref(), Some("Updated"));
        assert!(e.studio.excluded.contains("Updated"));
        w.draw(cx).clear(cx);
    });
    let back = view.debug_bounds("studio-return").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.compact_inspector_open && e.studio.reviewing());
            e.dispatch(Command::Studio(StudioAction::Cancel), w, cx);
            assert!(!e.studio.reviewing());
        });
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

#[gpui::test]
fn compact_placement_has_a_direct_route_back_to_properties(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, false);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Place(Kind::Radio)), w, cx);
            e.dispatch(Command::Studio(StudioAction::Center), w, cx);
            assert!(!e.compact_inspector_open);
        });
        w.draw(cx).clear(cx);
    });
    // At this zoom the resize grips are farther apart than the 16 pt widget.
    let outline = view.debug_bounds("studio-radio-outline").unwrap();
    assert_eq!(outline.size, size(px(27.), px(27.)));
    let back = view.debug_bounds("studio-return").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    view.update(|w, cx| {
        assert!(editor.read(cx).compact_inspector_open);
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("studio-radio-add").is_some());
    assert!(view.debug_bounds("studio-return").is_none());
    view.simulate_keystrokes("escape");
    view.update(|w, cx| {
        assert!(!editor.read(cx).compact_inspector_open);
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
fn compact_pencil_edits_only_its_own_suggestion_on_apply(cx: &mut TestAppContext) {
    let (mut view, editor) = studio_window(cx, true);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::Detect), w, cx);
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Studio(StudioAction::ReturnToInspector), w, cx)
        });
        w.draw(cx).clear(cx);
    });
    let pencil = view.debug_bounds("studio-edit-0").unwrap();
    for accept in [false, true] {
        view.simulate_click(pencil.center(), Modifiers::default());
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert!(e.compact_inspector_open);
            let input = e.dialog.as_ref().unwrap().input.clone().unwrap();
            assert_eq!(input.read(cx).value().as_str(), "Name");
            input.update(cx, |state, cx| state.set_value("Full Payment", w, cx));
            w.draw(cx).clear(cx);
        });
        let target = view
            .debug_bounds(if accept { "accept" } else { "cancel" })
            .unwrap();
        view.simulate_click(target.center(), Modifiers::default());
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            assert!(e.compact_inspector_open);
            assert_eq!(
                e.studio.suggestion(0).unwrap().name,
                if accept { "Full Payment" } else { "Name" }
            );
            assert!(e.studio.excluded.is_empty());
            assert!(e.doc().unwrap().form.is_empty());
            w.draw(cx).clear(cx);
        });
    }
}
