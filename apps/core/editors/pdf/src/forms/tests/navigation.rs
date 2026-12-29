use super::*;

#[test]
fn repeated_field_labels_are_numbered_in_page_order() {
    let mut labels = ["Phone".into(), "Address".into(), "Phone".into()];
    number_repeated_labels(&mut labels);
    assert_eq!(labels, ["Phone (1 of 2)", "Address", "Phone (2 of 2)"]);
}

#[test]
fn fill_and_sign_labels_and_groups_keep_original_field_targets() {
    let mut session = Session::new();
    let bytes = session.create_blank(400., 500., 2).unwrap();
    let id = session.open_new("Field names.pdf", bytes).unwrap();
    let text = NewField::Text { multiline: false };
    for (page, name, rect, kind) in [
        (1, "Text1", [20., 60., 200., 82.], text.clone()),
        (
            0,
            "14 Telephone Number",
            [20., 130., 200., 152.],
            text.clone(),
        ),
        (0, "2026", [20., 100., 200., 122.], text),
        (
            1,
            "Group1",
            [20., 105., 40., 125.],
            NewField::Radio {
                group: Some("Group1".into()),
                export: "Yes".into(),
            },
        ),
        (
            1,
            "Group1",
            [70., 105., 90., 125.],
            NewField::Radio {
                group: Some("Group1".into()),
                export: "No".into(),
            },
        ),
    ] {
        session
            .apply(
                id,
                Edit::AddField {
                    page,
                    rect,
                    kind,
                    name: Some(name.into()),
                },
            )
            .unwrap();
    }
    session
        .apply(
            id,
            Edit::SetFieldProps {
                name: "Text1".into(),
                props: Box::new(FieldProps {
                    tooltip: Some("Taxpayer name".into()),
                    required: Some(true),
                    ..Default::default()
                }),
            },
        )
        .unwrap();

    let mut fields = session.get(id).unwrap().form.to_vec();
    let mut document_field = fields[0].clone();
    document_field.widgets.clear();
    fields.push(document_field);
    let ordered = targets(&fields);
    let sections = field_rows_by_page(&fields);
    assert!(sections.keys().copied().eq([
        FieldSection::Page(0),
        FieldSection::Page(1),
        FieldSection::Document
    ]));
    assert_eq!(FieldSection::Page(1).label(), "Page 2");
    assert_eq!(FieldSection::Document.label(), "Document fields");
    assert_eq!(sections[&FieldSection::Page(1)].len(), 2);
    assert_eq!(sections[&FieldSection::Document].len(), 1);
    for (&section, rows) in &sections {
        for &(index, target) in rows {
            assert!(ordered[index] == target);
            let (field, widget) = target.resolve(&fields).unwrap();
            assert!(FieldSection::for_widget(widget) == section);
            let label = field_label(field, target.field);
            match field.name.as_str() {
                "Text1" => {
                    assert_eq!(label, "Taxpayer name");
                    assert_eq!(display_values(field, target.widget), "Blank");
                    assert!(
                        field_details(field, widget, &field_pages(&fields))
                            .iter()
                            .any(|s| s == "Required")
                    );
                }
                "14 Telephone Number" => assert_eq!(label, field.name),
                "2026" => assert_eq!(label, format!("Unnamed text field {}", target.field + 1)),
                "Group1" => {
                    assert_eq!(label, format!("Unnamed option group {}", target.field + 1));
                    assert_eq!(display_values(field, target.widget), "No option selected");
                }
                _ => panic!("Unexpected field {}", field.name),
            }
        }
    }
}

#[test]
fn hidden_and_repeated_widgets_preserve_tab_order_and_original_indices() {
    let mut session = Session::new();
    let bytes = session.create_blank(400., 500., 2).unwrap();
    let id = session.open_new("Repeated.pdf", bytes).unwrap();
    session
        .apply(
            id,
            Edit::AddField {
                page: 0,
                rect: [20., 60., 200., 82.],
                kind: NewField::Text { multiline: false },
                name: Some("Name".into()),
            },
        )
        .unwrap();
    let mut field = session.get(id).unwrap().form[0].clone();
    let mut first = field.widgets[0].clone();
    first.tab = 1;
    first.page = Some(1);
    let mut hidden = first.clone();
    hidden.hidden = true;
    hidden.tab = 0;
    let mut second = first.clone();
    second.tab = 2;
    second.page = Some(0);
    second.read_only = true;
    field.widgets = vec![hidden, second, first];
    let mut fields = [field];
    assert!(super::super::fields::has_rows(&fields));
    let ordered = targets(&fields);
    assert_eq!(
        ordered
            .iter()
            .map(|t| (t.field, t.widget))
            .collect::<Vec<_>>(),
        [(0, Some(2)), (0, Some(1))]
    );
    let rows = field_rows_by_page(&fields);
    assert_eq!(rows[&FieldSection::Page(0)][0].0, 1);
    assert_eq!(rows[&FieldSection::Page(1)][0].0, 0);
    let (field, widget) = ordered[1].resolve(&fields).unwrap();
    assert_eq!(
        field_details(field, widget, &field_pages(&fields)),
        ["Read only", "Shares its answer with page 2"]
    );
    assert!(ordered[0].resolve(&[]).is_none());
    fields[0].widgets.truncate(1);
    assert!(!super::super::fields::has_rows(&fields));
    assert!(targets(&fields).is_empty());
    fields[0].widgets.clear();
    assert!(super::super::fields::has_rows(&fields));
    assert_eq!(targets(&fields)[0].widget, None);
}

#[gpui::test]
fn dialog_details_follow_the_selected_linked_widget(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let window = cx.open_window(size(px(940.), px(720.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(400., 500., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Linked.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.edit(
                Edit::AddField {
                    page: 0,
                    rect: [20., 60., 200., 82.],
                    name: Some("Address".into()),
                    kind: NewField::Text { multiline: false },
                },
                cx,
            )
            .unwrap();
            e.edit(
                Edit::DuplicatePages {
                    pages: vec![0],
                    at: Some(1),
                },
                cx,
            )
            .unwrap();
            for page in [0, 1] {
                let target = e.form_hit(page, [30., 70.]).expect("linked widget");
                let (_, details, _, initial) = e.form_dialog(target);
                assert_eq!(
                    details,
                    format!(
                        "Address\nPage {} · Shares its answer with page {}",
                        page + 1,
                        2 - page
                    )
                );
                assert_eq!(initial.as_deref(), Some(""));
            }
            assert_eq!(
                e.form_dialog(usize::MAX).1,
                "This field is no longer available."
            );
        });
        Root::new(editor, w, cx)
    });
    let view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
}

#[gpui::test]
fn form_choices_and_tab_navigation_work_without_a_mouse(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(940.), px(720.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(400., 500., 2)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Choices.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor.panel = Some(Panel::Fields);
            let options = vec!["First".into(), "Second".into(), "Third".into()];
            for (page, kind) in [
                (
                    0,
                    NewField::Combo {
                        options: options.clone(),
                        editable: false,
                    },
                ),
                (
                    1,
                    NewField::List {
                        options,
                        multi: true,
                    },
                ),
            ] {
                editor
                    .edit(
                        Edit::AddField {
                            page,
                            rect: [32., 64., 192., 108.],
                            kind,
                            name: Some(format!("choice{}", page + 1)),
                        },
                        cx,
                    )
                    .unwrap();
            }
            for (x, export) in [(32., "North"), (64., "South")] {
                editor
                    .edit(
                        Edit::AddField {
                            page: 1,
                            rect: [x, 135., x + 18., 153.],
                            kind: NewField::Radio {
                                group: Some("direction".into()),
                                export: export.into(),
                            },
                            name: Some("direction".into()),
                        },
                        cx,
                    )
                    .unwrap();
            }
            editor
                .edit(
                    Edit::SetFieldValue {
                        name: "choice1".into(),
                        value: FieldValue::ChoiceIndices(vec![0]),
                    },
                    cx,
                )
                .unwrap();
            w.focus(&editor.focus, cx);
        });
        w.draw(cx).clear(cx);
    });
    view.simulate_keystrokes("tab");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let current = editor.read(cx);
        assert!(current.dialog.is_none());
        assert_eq!(current.inline_field.as_ref().unwrap().index, 0);
    });
    view.simulate_keystrokes("down tab");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let current = editor.read(cx);
        assert_eq!(current.page(), 1);
        assert_eq!(current.doc().unwrap().form[0].value, ["Second"]);
        assert!(current.dialog.is_none());
        assert_eq!(current.inline_field.as_ref().unwrap().index, 1);
    });
    view.simulate_keystrokes("space down space enter");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let current = editor.read(cx);
        assert!(current.dialog.is_none());
        assert_eq!(current.doc().unwrap().form[1].value, ["First", "Second"]);
        editor.update(cx, |editor, cx| {
            editor.panel = None;
            let target = editor.form_hit(1, [36., 140.]).expect("radio widget");
            editor.open_form_field(target, w, cx).unwrap();
        });
    });
    view.simulate_keystrokes("down enter");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let current = editor.read(cx);
        assert!(current.dialog.is_none());
        assert!(current.inline_field.is_none());
        let field = current
            .doc()
            .unwrap()
            .form
            .iter()
            .find(|field| field.name == "direction")
            .unwrap();
        assert_eq!(field.export_values(), ["South"]);
        editor.update(cx, |editor, cx| {
            let target = editor.form_hit(0, [40., 72.]).expect("dropdown widget");
            editor.open_form_field(target, w, cx).unwrap();
        });
    });
    view.simulate_keystrokes("tab");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let current = editor.read(cx);
        assert_eq!(current.panel, None);
        assert_eq!(current.page(), 1);
        assert!(current.dialog.is_none());
        assert_eq!(current.inline_field.as_ref().unwrap().index, 1);
    });
}
