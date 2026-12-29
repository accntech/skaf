use crate::{Command, Edit, Editor, Form, Preferences, Root};
use gpui::{
    AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext, px, size,
};
use skaf_pdf_engine::{FieldProps, NewField};

fn fixture(
    cx: &mut TestAppContext,
    pages: usize,
    fields: &[(usize, &str, [f64; 4], NewField)],
) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(940.), px(630.)), |w, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(400., 700., pages)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Form choices.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            for &(page, name, rect, ref kind) in fields {
                e.edit(
                    Edit::AddField {
                        page,
                        rect,
                        name: Some(name.into()),
                        kind: kind.clone(),
                    },
                    cx,
                )
                .unwrap();
            }
            w.focus(&e.focus, cx);
        });
        w.draw(cx).clear(cx);
    });
    view.run_until_parked();
    (editor, view)
}

fn answers<'a>(editor: &'a Editor, name: &str) -> &'a [String] {
    &editor
        .doc()
        .unwrap()
        .form
        .iter()
        .find(|field| field.name == name)
        .unwrap()
        .value
}

fn click(view: &mut VisualTestContext, selector: &'static str) {
    view.update(|w, cx| w.draw(cx).clear(cx));
    let bounds = view
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    view.simulate_click(bounds.center(), Modifiers::default());
}

#[gpui::test]
fn choice_dialog_validates_and_preserves_exact_edit_and_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = fixture(
        cx,
        1,
        &[
            (
                0,
                "Team",
                [20., 620., 170., 650.],
                NewField::Combo {
                    options: vec!["Blue".into(), "Green".into()],
                    editable: true,
                },
            ),
            (
                0,
                "Route",
                [20., 555., 170., 610.],
                NewField::List {
                    options: vec!["North".into(), "South".into()],
                    multi: false,
                },
            ),
        ],
    );
    let (team, route, original_depth) = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.edit(
                Edit::SetFieldProps {
                    name: "Team".into(),
                    props: Box::new(FieldProps {
                        required: Some(true),
                        ..Default::default()
                    }),
                },
                cx,
            )
            .unwrap();
            (
                e.form_hit(0, [30., 635.]).unwrap(),
                e.form_hit(0, [30., 585.]).unwrap(),
                e.doc().unwrap().undo_depth(),
            )
        })
    });
    let open = |view: &mut VisualTestContext, index| {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                w.focus(&e.focus, cx);
                // On-page widgets normally open inline. Exercise the actual dialog
                // adapter with an engine-backed field and its original target.
                e.show(Form::Field(index), w, cx);
            });
            w.draw(cx).clear(cx);
        });
    };

    open(&mut view, team);
    view.update(|w, cx| {
        let e = editor.read(cx);
        let d = e.dialog.as_ref().unwrap();
        assert!(matches!(d.form, Form::Field(index) if index == team));
        assert!(d.input.as_ref().unwrap().focus_handle(cx).is_focused(w));
    });
    let combo = view.debug_bounds("field-combo").unwrap();
    let option = view.debug_bounds("field-option-1").unwrap();
    let menu = view.debug_bounds("field-combo-menu").unwrap();
    assert_eq!(combo.left(), menu.left());
    assert_eq!(combo.right(), menu.right());
    assert_eq!(menu.top(), combo.bottom() + px(4.));
    assert_eq!(menu.left() + px(4.), option.left());
    assert_eq!(menu.right() - px(4.), option.right());
    click(&mut view, "accept");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none(), "unmodified draft should close");
        assert!(e.focus.is_focused(w));
        assert_eq!(e.doc().unwrap().undo_depth(), original_depth);
        assert!(answers(e, "Team").iter().all(String::is_empty));
    });

    open(&mut view, team);
    view.simulate_input(" ");
    click(&mut view, "accept");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(
            e.dialog.as_ref().unwrap().error.as_deref(),
            Some("Select an answer before continuing.")
        );
        assert_eq!(e.doc().unwrap().undo_depth(), original_depth);
        assert!(answers(e, "Team").iter().all(String::is_empty));
    });
    click(&mut view, "field-option-1");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let dialog = e.dialog.as_ref().unwrap();
        assert!(dialog.error.is_none());
        assert!(dialog.field_options.as_ref().unwrap().state.is_selected(1));
    });
    assert!(view.debug_bounds("field-option-1").is_none());
    click(&mut view, "cancel");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        assert!(e.focus.is_focused(w));
        assert_eq!(e.doc().unwrap().undo_depth(), original_depth);
        assert!(answers(e, "Team").iter().all(String::is_empty));
    });

    open(&mut view, team);
    view.simulate_input("Custom team");
    click(&mut view, "accept");
    open(&mut view, route);
    view.simulate_keystrokes("down");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let options = e.dialog.as_ref().unwrap().field_options.as_ref().unwrap();
        assert!(options.state.is_selected(1));
        assert!(answers(e, "Route").iter().all(String::is_empty));
    });
    view.simulate_keystrokes("enter");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.dialog.is_none());
            assert!(e.focus.is_focused(w));
            assert_eq!(answers(e, "Team"), ["Custom team"]);
            assert_eq!(answers(e, "Route"), ["South"]);
            assert_eq!(e.doc().unwrap().undo_depth(), original_depth + 2);
            e.dispatch(Command::Undo, w, cx);
            assert!(answers(e, "Route").iter().all(String::is_empty));
            assert_eq!(answers(e, "Team"), ["Custom team"]);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().undo_depth(), original_depth);
            assert!(answers(e, "Team").iter().all(String::is_empty));
        });
    });
}

#[gpui::test]
fn inline_combo_matches_the_field_and_keeps_editable_input(cx: &mut TestAppContext) {
    let (editor, mut view) = fixture(
        cx,
        1,
        &[(
            0,
            "Team",
            [80., 600., 320., 630.],
            NewField::Combo {
                options: vec!["Blue".into(), "Green".into()],
                editable: true,
            },
        )],
    );
    view.simulate_keystrokes("tab");
    view.update(|w, cx| w.draw(cx).clear(cx));
    let trigger = view.debug_bounds("inline-form-field").unwrap();
    let menu = view.debug_bounds("inline-choice-popup").unwrap();
    let first = view.debug_bounds("inline-combo-row-0").unwrap();
    let second = view.debug_bounds("inline-combo-row-1").unwrap();
    // PDF widget coordinates can land between physical pixels after zooming.
    let pixel = view.update(|w, _| px(1. / w.scale_factor()));
    assert!(
        (menu.right() - trigger.right()).abs() <= pixel,
        "{menu:?} {trigger:?}"
    );
    assert!((menu.top() - trigger.bottom() - px(4.)).abs() <= pixel);
    assert_eq!(first.left(), menu.left() + px(4.));
    assert_eq!(second.top(), first.bottom() + px(2.));
    assert_eq!(second.bottom(), menu.bottom() - px(4.));
    view.simulate_input("Other");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("inline-choice-popup").is_none());
    view.simulate_keystrokes("enter");
    view.update(|_, cx| assert_eq!(answers(editor.read(cx), "Team"), ["Other"]));
}

#[gpui::test]
fn tab_focuses_inline_choices_and_reveals_keyboard_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = fixture(
        cx,
        2,
        &[
            (
                0,
                "Name",
                [20., 620., 170., 650.],
                NewField::Text { multiline: false },
            ),
            (
                1,
                "Options",
                [20., 620., 170., 672.],
                NewField::List {
                    options: (0..14).map(|i| format!("Option {i}")).collect(),
                    multi: false,
                },
            ),
        ],
    );
    let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
    view.simulate_keystrokes("tab");
    view.simulate_input("Visitor");
    view.simulate_keystrokes("tab");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.page(), 1);
        let focus = e.inline_field.as_ref().unwrap();
        assert_eq!(focus.index, 1);
        assert!(focus.choice_focused(w, cx));
        assert_eq!(focus.choice_scroll().offset().y, px(0.));
        assert_eq!(answers(e, "Name"), ["Visitor"]);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
    });
    for _ in 1..14 {
        view.simulate_keystrokes("down");
        view.update(|w, cx| w.draw(cx).clear(cx));
    }
    view.update(|w, cx| {
        let e = editor.read(cx);
        let focus = e.inline_field.as_ref().unwrap();
        assert!(focus.choice_focused(w, cx));
        assert!(focus.choice_scroll().offset().y < px(0.));
    });
    view.simulate_keystrokes("enter");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.inline_field.is_none());
            assert_eq!(answers(e, "Options"), ["Option 13"]);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
            e.dispatch(Command::Undo, w, cx);
            assert!(answers(e, "Options").iter().all(String::is_empty));
            assert_eq!(answers(e, "Name"), ["Visitor"]);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        });
    });
}

#[gpui::test]
fn immediate_checkbox_toggles_independent_and_linked_widgets(cx: &mut TestAppContext) {
    let (editor, mut view) = fixture(
        cx,
        1,
        &[(0, "Confirm", [20., 620., 40., 640.], NewField::CheckBox)],
    );
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let point = [30., 630.];
            let selected = |e: &Editor, page| {
                let index = e.form_hit(page, point).unwrap();
                let (field, widget) = e.form_field_at(index).unwrap();
                field.widget_on(widget.unwrap())
            };
            let depth = e.doc().unwrap().undo_depth();
            let index = e.form_hit(0, point).unwrap();
            assert!(!e.linked_field_name("Confirm"));
            assert!(!selected(e, 0));
            e.open_form_field(index, w, cx).unwrap();
            assert!(e.dialog.is_none() && e.inline_field.is_none());
            assert!(selected(e, 0));
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            e.dispatch(Command::Undo, w, cx);
            assert!(!selected(e, 0));

            e.edit(
                Edit::DuplicatePages {
                    pages: vec![0],
                    at: Some(1),
                },
                cx,
            )
            .unwrap();
            assert!(e.linked_field_name("Confirm"));
            assert!(!selected(e, 0) && !selected(e, 1));
            let depth = e.doc().unwrap().undo_depth();
            let index = e.form_hit(1, point).unwrap();
            e.open_form_field(index, w, cx).unwrap();
            assert!(e.dialog.is_none() && e.inline_field.is_none());
            assert!(selected(e, 0) && selected(e, 1));
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            e.dispatch(Command::Undo, w, cx);
            assert!(!selected(e, 0) && !selected(e, 1));
        });
    });
}

#[gpui::test]
fn composing_inline_text_keeps_navigation_keys_with_the_input(cx: &mut TestAppContext) {
    let (editor, mut view) = fixture(
        cx,
        1,
        &[(
            0,
            "Name",
            [20., 620., 170., 650.],
            NewField::Text { multiline: false },
        )],
    );
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.start_inline_field(0, 0, w, cx).unwrap();
            let before = answers(e, "Name").to_vec();
            e.inline_field.as_ref().unwrap().mark_input(w, cx);
            for key in ["enter", "tab", "escape"] {
                assert!(!e.inline_key(&gpui::Keystroke::parse(key).unwrap(), w, cx));
                assert!(e.inline_field.is_some());
                assert_eq!(answers(e, "Name"), before);
            }
        })
    });
}
