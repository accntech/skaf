use super::*;

#[gpui::test]
fn reset_and_flatten_apply_immediately_and_offer_undo(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1060.), px(760.)), |w, cx| {
        let entity = cx.new(|cx| Editor::with_test_document(w, cx));
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let name = "Visitor".to_owned();
            e.edit(
                Edit::AddField {
                    page: 0,
                    rect: [20., 20., 180., 42.],
                    kind: NewField::Text { multiline: false },
                    name: Some(name.clone()),
                },
                cx,
            )
            .unwrap();
            e.edit(
                Edit::SetFieldValue {
                    name,
                    value: FieldValue::Text("Fresh snow".into()),
                },
                cx,
            )
            .unwrap();
            e.annotate(
                skaf_pdf_engine::Shape::Note {
                    at: [80., 300.],
                    icon: Default::default(),
                },
                "Check forecast".into(),
                None,
                cx,
            )
            .unwrap();
        });
    });
    for (command, message) in [
        (Command::ResetForm, "Fields reset"),
        (Command::Flatten, "PDF flattened"),
    ] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let flatten = matches!(command, Command::Flatten);
                e.dispatch(command, w, cx);
                assert!(e.dialog.is_none());
                assert_eq!(e.notices.toast.as_ref().unwrap().1, message);
                assert!(matches!(e.notices.notice_action, Some(Command::Undo)));
                let info = &e.doc().unwrap().info;
                if flatten {
                    assert!(info.fields.is_empty());
                    assert!(
                        !info
                            .annotations
                            .iter()
                            .any(|a| a.contents.as_deref() == Some("Check forecast"))
                    );
                } else {
                    assert_ne!(info.fields[0].value.as_deref(), Some("Fresh snow"));
                }
            });
            w.draw(cx).clear(cx);
        });
        let undo = view.debug_bounds("toast-action").unwrap();
        view.simulate_click(undo.center(), Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            let info = &e.doc().unwrap().info;
            assert_eq!(info.fields[0].value.as_deref(), Some("Fresh snow"));
            assert!(
                info.annotations
                    .iter()
                    .any(|a| a.contents.as_deref() == Some("Check forecast"))
            );
            assert!(e.notices.toast.is_none() && e.notices.notice_action.is_none());
        });
    }
}

#[gpui::test]
fn page_widgets_accept_typing_and_pointer_choices_without_dialogs(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(960.), px(760.)), |w, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(420., 530., 1)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Inline widgets.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            for (name, rect, kind) in [
                (
                    "Name",
                    [36., 355., 265., 380.],
                    NewField::Text { multiline: false },
                ),
                (
                    "Team",
                    [36., 292., 225., 317.],
                    NewField::Combo {
                        options: vec!["Blue".into(), "Green".into()],
                        editable: false,
                    },
                ),
                (
                    "Route",
                    [36., 215., 55., 234.],
                    NewField::Radio {
                        group: Some("Route".into()),
                        export: "North".into(),
                    },
                ),
                (
                    "Route",
                    [72., 215., 91., 234.],
                    NewField::Radio {
                        group: Some("Route".into()),
                        export: "South".into(),
                    },
                ),
                ("Confirm", [36., 175., 55., 194.], NewField::CheckBox),
                (
                    "Equipment",
                    [36., 96., 240., 132.],
                    NewField::List {
                        options: vec![
                            "Gloves".into(),
                            "Harness".into(),
                            "Helmet".into(),
                            "Goggles".into(),
                        ],
                        multi: false,
                    },
                ),
            ] {
                editor
                    .edit(
                        Edit::AddField {
                            page: 0,
                            rect,
                            kind,
                            name: Some(name.into()),
                        },
                        cx,
                    )
                    .unwrap();
            }
            editor
                .edit(
                    Edit::SetFieldProps {
                        name: "Name".into(),
                        props: Box::new(FieldProps {
                            required: Some(true),
                            ..Default::default()
                        }),
                    },
                    cx,
                )
                .unwrap();
            editor
                .edit(
                    Edit::SetFieldValue {
                        name: "Team".into(),
                        value: FieldValue::ChoiceIndices(vec![0]),
                    },
                    cx,
                )
                .unwrap();
            // Only two rows fit, so the appearance scrolls to Helmet and Goggles.
            editor
                .edit(
                    Edit::SetFieldValue {
                        name: "Equipment".into(),
                        value: FieldValue::ChoiceIndices(vec![3]),
                    },
                    cx,
                )
                .unwrap();
        });
        w.draw(cx).clear(cx);
    });

    let at = |view: &mut VisualTestContext, x: f64, y: f64| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let page = e.page_bounds.get();
            let [x, y] = e.doc().unwrap().info.pages[0].user_to_view_f64(x, y);
            page.origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        })
    };
    let text = at(&mut view, 64., 366.);
    view.simulate_click(text, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert!(e.inline_field.is_some());
    });
    view.simulate_keystrokes("s a m enter");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert!(e.inline_field.is_none());
        assert_eq!(
            e.doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Name")
                .unwrap()
                .value,
            ["sam"]
        );
    });

    view.simulate_click(text, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_keystrokes("backspace tab");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(editor.read(cx).inline_field.as_ref().unwrap().index, 0);
    });
    view.simulate_keystrokes("escape");

    let combo = at(&mut view, 200., 300.);
    view.simulate_click(combo, Modifiers::default());
    let choice = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert!(e.inline_field.is_some());
        let below = e.doc().unwrap().info.pages[0].user_to_view_f64(45., 292.);
        let below = e.page_bounds.get().origin
            + point(px(below[0] as f32 * e.scale), px(below[1] as f32 * e.scale));
        below + point(px(18.), px(41.))
    });
    view.simulate_click(choice, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.inline_field.is_none());
        assert_eq!(
            e.doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Team")
                .unwrap()
                .value,
            ["Green"]
        );
    });

    let south = at(&mut view, 81., 225.);
    view.simulate_click(south, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert_eq!(
            e.doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Route")
                .unwrap()
                .export_values(),
            ["South"]
        );
    });

    let checkbox = at(&mut view, 46., 184.);
    view.simulate_click(checkbox, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert!(e.inline_field.is_none());
        assert!(
            e.doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Confirm")
                .unwrap()
                .widget_on(0)
        );
        assert_eq!(
            e.doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Name")
                .unwrap()
                .value,
            ["sam"]
        );
    });

    let helmet = at(&mut view, 60., 122.);
    view.update(|_, cx| {
        let e = editor.read(cx);
        let equipment = e
            .doc()
            .unwrap()
            .form
            .iter()
            .find(|field| field.name == "Equipment")
            .unwrap();
        assert_eq!(equipment.widgets[0].list.unwrap().top, 2);
        assert_eq!(equipment.value, ["Goggles"]);
    });
    view.simulate_click(helmet, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        let equipment = e
            .doc()
            .unwrap()
            .form
            .iter()
            .find(|field| field.name == "Equipment")
            .unwrap();
        assert_eq!(equipment.value, ["Helmet"]);
    });

    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let id = editor.id().unwrap();
            editor
                .edit(
                    Edit::Protect(Protection {
                        open_password: Some("fixture-reader".into()),
                        permissions_password: Some("fixture-owner".into()),
                        changes: Changes::FillSign,
                        copy: false,
                        ..Default::default()
                    }),
                    cx,
                )
                .unwrap();
            let bytes = editor.workspace.primary.session.save_bytes(id).unwrap();
            let restricted = editor
                .workspace
                .primary
                .session
                .open("Restricted.pdf", None, bytes, Some("fixture-reader"))
                .unwrap();
            editor.switch(Some(restricted), cx);
            assert!(!editor.doc().unwrap().allows_copying());
            assert!(editor.doc().unwrap().allows_form_filling());
        });
        cx.write_to_clipboard(ClipboardItem::new_string("clipboard sentinel".into()));
        w.draw(cx).clear(cx);
    });
    let text = at(&mut view, 64., 366.);
    view.simulate_click(text, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert!(editor.read(cx).inline_field.is_some());
    });
    view.dispatch_action(Copy);
    view.dispatch_action(Cut);
    view.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("clipboard sentinel")
        );
    });
    view.simulate_keystrokes("enter");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.inline_field.is_none());
        let name = e
            .doc()
            .unwrap()
            .form
            .iter()
            .find(|field| field.name == "Name")
            .unwrap();
        assert_eq!(name.value, ["sam"]);
    });
}
