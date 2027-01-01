use super::*;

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
                assert!(!e.studio.review.suggestions().is_empty());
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
            assert_eq!(e.studio.review.proposal().unwrap().excluded.len(), 1);
            e.dispatch(Command::Studio(StudioAction::Apply), w, cx);
            assert_eq!(e.doc().unwrap().form.len(), 1);
            assert_eq!(e.doc().unwrap().form[0].name, "Email");
        })
    });
}

#[gpui::test]
fn review_treats_radio_options_as_one_suggestion(cx: &mut TestAppContext) {
    use super::super::{Edit, NewField, suggestions::suggestion_rows};
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let option = |x, label: &str| Edit::AddField {
                page: 0,
                rect: [x, 200., x + 12., 212.],
                name: Some("Consent".into()),
                kind: NewField::Radio {
                    group: Some("Consent".into()),
                    export: label.into(),
                },
            };
            e.stage_test_review().edits = vec![
                option(25., "Yes"),
                Edit::AddField {
                    page: 0,
                    rect: [25., 100., 150., 130.],
                    name: Some("Signature".into()),
                    kind: NewField::Signature,
                },
                option(95., "No"),
            ];
            let rows = suggestion_rows(e.studio.review.suggestions());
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
            assert_eq!(e.studio.review.focused(), Some("Name"));
            assert!(e.studio.review.proposal().unwrap().excluded.is_empty());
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
            assert!(e.studio.review.excluded("Signed"));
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
            e.studio.review.proposal_mut().unwrap().edits.push(super::super::Edit::DeleteField {
                name: "Missing".into(),
            });
            let draft = e.studio.review.suggestions().to_vec();
            assert!(e.studio_action(StudioAction::Apply, w, cx).is_err());
            assert_eq!(e.studio.review.suggestions(), draft);
            assert!(e.studio.review.excluded("Name"));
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
        let super::super::Edit::AddField { rect, .. } = &e.studio.review.suggestions()[0] else {
            panic!()
        };
        let [x, y, u, v] = crate::geometry::user_to_view(&e.doc().unwrap().info.pages[0], *rect);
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
        assert_eq!(e.studio.review.focused(), Some("Name"));
        assert!(e.studio.review.proposal().unwrap().excluded.is_empty());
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
        assert!(
            super::super::suggestions::suggestion_rows(e.studio.review.suggestions())[0].kind
                == Kind::Check
        );
    });
}

#[gpui::test]
fn splitting_a_detected_group_preserves_exclusions_and_rotation(cx: &mut TestAppContext) {
    use super::super::{Edit, FieldProps, NewField};
    let (mut view, editor) = studio_window(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let proposal = e.stage_test_review();
            for (i, export) in ["Yes", "No"].into_iter().enumerate() {
                let left = 30. + i as f64 * 50.;
                let rect = [left, 100., left + 16., 116.];
                proposal.edits.push(Edit::AddField {
                    page: 0,
                    rect,
                    name: Some("Consent".into()),
                    kind: NewField::Radio {
                        group: Some("Consent".into()),
                        export: export.into(),
                    },
                });
                proposal.edits.push(Edit::SetFieldProps {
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
            assert_eq!(e.studio.review.proposal().unwrap().excluded.len(), 2);
            assert!(e.studio.review.excluded("Answer Yes"));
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
            assert!(!e.compact_drawers.inspector());
        });
        w.draw(cx).clear(cx);
    });
    let back = view.debug_bounds("studio-return").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.compact_drawers.inspector());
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
        assert!(!e.compact_drawers.inspector());
        assert_eq!(e.studio.review.focused(), Some("Updated"));
        assert!(e.studio.review.excluded("Updated"));
        w.draw(cx).clear(cx);
    });
    let back = view.debug_bounds("studio-return").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.compact_drawers.inspector() && e.studio.reviewing());
            e.dispatch(Command::Studio(StudioAction::Cancel), w, cx);
            assert!(!e.studio.reviewing());
        });
    });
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
            assert!(e.compact_drawers.inspector());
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
            assert!(e.compact_drawers.inspector());
            assert_eq!(
                e.studio.suggestion(0).unwrap().name,
                if accept { "Full Payment" } else { "Name" }
            );
            assert!(e.studio.review.proposal().unwrap().excluded.is_empty());
            assert!(e.doc().unwrap().form.is_empty());
            w.draw(cx).clear(cx);
        });
    }
}
