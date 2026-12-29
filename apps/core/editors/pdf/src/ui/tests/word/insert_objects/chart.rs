use super::*;
use crate::word::DocsPanel;
use serde_json::json;
use skaf_docs::doc::chart::ChartType;

#[gpui::test]
fn word_chart_picker_applies_grid_data_as_one_undoable_edit(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_input("Keep this text");
    draw(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::SelectAll, w, cx);
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Tools)), w, cx);
        });
    });
    draw(&mut view);

    click(&mut view, "word-panel-chart");
    click(&mut view, "word-insert-chart-column");

    let assert_value = |view: &mut VisualTestContext, expected| {
        view.update(|_, cx| {
            let tab = editor.read(cx).word().unwrap();
            assert!(
                tab.session()
                    .doc
                    .plain_text(StoryRef::Body)
                    .contains("Keep this text")
            );
            let (_, object) = skaf_docs::object_selection(tab.session()).unwrap();
            let InlineObject::Graphic { graphic, .. } = object else {
                panic!("expected a chart");
            };
            let chart = graphic.chart.as_ref().unwrap();
            assert_eq!(chart.kind, ChartType::Column);
            assert_eq!(chart.series[0].values[0], Some(expected));
        });
    };
    assert_value(&mut view, 3.2);

    click(&mut view, "word-chart-grid-value-0-0");
    view.dispatch_action(SelectAll);
    view.simulate_input("invalid");
    draw(&mut view);
    click(&mut view, "accept");
    assert!(view.debug_bounds("word-chart-grid-error").is_some());
    assert_value(&mut view, 3.2);

    view.dispatch_action(SelectAll);
    view.simulate_input("17.5");
    draw(&mut view);
    click(&mut view, "accept");
    assert!(view.debug_bounds("word-chart-edit-data").is_some());
    assert_value(&mut view, 17.5);

    click(&mut view, "word-undo");
    assert_value(&mut view, 3.2);
    click(&mut view, "word-redo");
    assert_value(&mut view, 17.5);
}

#[gpui::test]
fn word_chart_gallery_inserts_editable_three_d_column(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Tools)), w, cx);
        });
    });
    draw(&mut view);

    click(&mut view, "word-panel-chart");
    click(&mut view, "word-insert-chart-2d-section");
    assert!(view.debug_bounds("word-insert-chart-column").is_none());
    assert!(view.debug_bounds("word-insert-chart-column3d").is_some());
    click(&mut view, "word-insert-chart-2d-section");
    assert!(view.debug_bounds("word-insert-chart-column").is_some());
    click(&mut view, "word-insert-chart-column3d");
    assert!(view.debug_bounds("word-chart-grid-value-0-0").is_some());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (_, InlineObject::Graphic { graphic, .. }) =
            skaf_docs::object_selection(session).unwrap()
        else {
            panic!("expected a selected chart");
        };
        let model = graphic.chart.as_ref().unwrap();
        assert_eq!(model.kind, ChartType::Column);
        assert!(model.three_d);
    });
}

#[gpui::test]
fn word_chart_drag_resize_and_locks_work_on_the_canvas(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor.test_word_mut().unwrap();
            tab.viewport_mut().view.zoom = crate::Zoom::Scale(0.5);
            tab.session_mut()
                .run("insert.chart", &json!({"type": "column3d"}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let tab = editor.test_word_mut().unwrap();
                let (pos, object) = skaf_docs::object_selection(tab.session()).unwrap();
                let (width, height, _) = object.frame().unwrap();
                let hit = tab
                    .session_mut()
                    .layout()
                    .object(&pos, tab.session().page_hint)
                    .unwrap();
                (width, height, hit.rect.x, hit.rect.y, hit.floating())
            })
        })
    };
    let drag = |view: &mut VisualTestContext, target: &'static str, delta: Point<Pixels>| {
        let at = view.debug_bounds(target).unwrap().center();
        let mods = Modifiers::default();
        view.simulate_mouse_down(at, MouseButton::Left, mods);
        view.simulate_mouse_move(at + delta, MouseButton::Left, mods);
        view.simulate_mouse_up(at + delta, MouseButton::Left, mods);
        draw(view);
    };
    let (width, height, x, y, floating) = state(&mut view);
    assert!(!floating);
    drag(&mut view, "picture-frame", point(px(24.), px(45.)));
    let moved = state(&mut view);
    assert!(moved.4);
    assert!(moved.2 > x + 10. && moved.3 > y + 20.);
    assert_eq!((moved.0, moved.1), (width, height));

    let resize_target = "frame-grip-1-0";
    drag(&mut view, resize_target, point(px(16.), px(0.)));
    let locked_ratio = state(&mut view);
    assert!(locked_ratio.0 > width && locked_ratio.1 > height);
    assert!((locked_ratio.0 / locked_ratio.1 - width / height).abs() < 0.001);
    click(&mut view, "word-picture-lock");
    drag(&mut view, resize_target, point(px(16.), px(0.)));
    let independent = state(&mut view);
    assert!(independent.0 > locked_ratio.0);
    assert_eq!(independent.1, locked_ratio.1);
    click(&mut view, "word-undo");
    assert_eq!(state(&mut view), locked_ratio);

    click(&mut view, "word-chart-position-lock");
    drag(&mut view, "picture-frame", point(px(22.), px(28.)));
    assert_eq!(state(&mut view), locked_ratio);
    drag(&mut view, resize_target, point(px(22.), px(0.)));
    assert_eq!(state(&mut view), locked_ratio);
    click(&mut view, "word-chart-position-lock");
    drag(&mut view, "picture-frame", point(px(22.), px(28.)));
    assert!(state(&mut view).3 > locked_ratio.3 + 10.);

    click(&mut view, "word-chart-edit-data");
    click(&mut view, "word-chart-grid-value-0-0");
    view.dispatch_action(SelectAll);
    view.simulate_input("14");
    draw(&mut view);
    let before = state(&mut view);
    drag(&mut view, resize_target, point(px(-16.), px(0.)));
    assert_eq!(state(&mut view), before);
    click(&mut view, "accept");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (_, InlineObject::Graphic { graphic, .. }) =
            skaf_docs::object_selection(session).unwrap()
        else {
            panic!("expected a selected chart");
        };
        assert_eq!(
            graphic.chart.as_ref().unwrap().series[0].values[0],
            Some(14.)
        );
    });
}

#[test]
fn word_three_d_charts_persist_with_editable_data_and_dimensional_faces() -> anyhow::Result<()> {
    use skaf_docs::doc::{
        Document,
        graphic::{Graphic, GraphicItem},
    };
    let dir = tempfile::tempdir()?;
    let faces = |graphic: &Graphic| {
        graphic
            .items
            .iter()
            .filter(|item| matches!(item, GraphicItem::Path { fill: Some(_), .. }))
            .count()
    };
    for kind in ChartType::THREE_D {
        let id = kind.id_3d().unwrap();
        let mut session = skaf_docs::Session::new(Document::new());
        session.run("insert.chart", &json!({"type": kind.id()}))?;
        session.run(
            "chart.editData",
            &json!({"categories":["A","B","C"], "series":[{"name":"Count","values":[12, 8, 14]}]}),
        )?;
        let assert_chart = |session: &skaf_docs::Session, three_d| {
            let (_, InlineObject::Graphic { graphic, .. }) =
                skaf_docs::object_selection(session).unwrap()
            else {
                panic!("expected a selected {id} chart")
            };
            let model = graphic.chart.as_ref().unwrap();
            assert_eq!(model.kind, kind);
            assert_eq!(model.three_d, three_d);
            assert_eq!(model.series[0].values, [Some(12.), Some(8.), Some(14.)]);
            faces(graphic)
        };
        let flat = assert_chart(&session, false);
        session.run("chart.type", &json!({"type": id}))?;
        assert!(assert_chart(&session, true) > flat);
        session.run("edit.undo", &json!({}))?;
        assert_eq!(assert_chart(&session, false), flat);
        session.run("edit.redo", &json!({}))?;
        let dimensional = assert_chart(&session, true);
        let path = dir.path().join(format!("{id}.docx"));
        Storage::default().save(&path, &session.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let Some(InlineObject::Graphic { graphic, .. }) = doc
            .para_at(&doc.start_of(StoryRef::Body))
            .and_then(|p| p.object_at(0))
        else {
            panic!("missing {id} chart");
        };
        let model = graphic
            .chart
            .as_ref()
            .unwrap_or_else(|| panic!("{id} no longer editable"));
        assert_eq!(model.kind, kind);
        assert!(model.three_d);
        assert_eq!(model.series[0].values, [Some(12.), Some(8.), Some(14.)]);
        assert_eq!(faces(graphic), dimensional);
    }
    Ok(())
}

#[gpui::test]
fn word_chart_worksheet_is_floating_and_cancel_is_non_destructive(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"column"}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    click(&mut view, "word-chart-edit-data");
    let sheet = view.debug_bounds("dialog-card").unwrap();
    let backdrop = view.debug_bounds("dialog-backdrop").unwrap();
    assert_eq!(sheet.center(), backdrop.center());
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::ChartData)
        ))
    });
    assert_eq!(sheet.size.width, ::ui::dialog::WIDTH);
    let edit = view.debug_bounds("word-chart-edit-data").unwrap();
    let lock = view.debug_bounds("word-chart-position-lock").unwrap();
    assert_eq!(lock.size, size(px(32.), px(32.)));
    let transform = view.debug_bounds("word-picture-transform").unwrap();
    assert_eq!(lock.center().y, transform.center().y);
    assert!(lock.left() >= transform.right());
    assert!(edit.bottom() <= transform.top());
    assert!(view.debug_bounds("word-picture-alt").is_none());
    for id in [
        "word-chart-grid-value-0-2",
        "word-chart-style",
        "word-chart-position-lock",
        "word-picture-lock",
        "word-chart-accessibility",
    ] {
        assert!(view.debug_bounds(id).is_some(), "missing {id}");
    }
    assert!(view.debug_bounds("word-chart-Series-next").is_none());
    let start = view
        .debug_bounds("word-chart-worksheet-handle")
        .unwrap()
        .center();
    let delta = point(px(25.), px(-58.));
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    view.simulate_mouse_move(start + delta, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(start + delta, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    let moved = view.debug_bounds("dialog-card").unwrap();
    assert_eq!(moved.origin, sheet.origin + delta);
    let revision = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.read(cx).word().unwrap().session().rev())
    };
    let original = revision(&mut view);
    click(&mut view, "word-chart-grid-value-0-2");
    view.dispatch_action(SelectAll);
    view.simulate_input("98");
    draw(&mut view);
    let preview = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.update(cx, |editor, _| editor.chart_preview_model()))
    };
    assert_eq!(preview(&mut view).unwrap().series[2].values[0], Some(98.));
    assert_eq!(revision(&mut view), original);
    click(&mut view, "word-chart-edit-data");
    click(&mut view, "word-chart-grid-value-0-2");
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-chart-worksheet").is_none());
    assert!(preview(&mut view).is_none());
    assert_eq!(revision(&mut view), original);
    click(&mut view, "word-chart-edit-data");
    assert!(view.debug_bounds("word-chart-close-data").is_none());
    // Backward traversal from the first field wraps to the primary action.
    click(&mut view, "word-chart-grid-name-0");
    view.simulate_keystrokes("shift-tab");
    draw(&mut view);
    view.simulate_keystrokes("enter");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-chart-worksheet").is_none());
    assert_eq!(revision(&mut view), original);
}

#[gpui::test]
fn word_chart_worksheet_keeps_drafts_across_pages_and_blocks_background_edits(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"column"}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    click(&mut view, "word-chart-edit-data");
    click(&mut view, "word-chart-grid-value-0-0");
    view.dispatch_action(SelectAll);
    view.simulate_input("67.25");
    draw(&mut view);
    click(&mut view, "word-chart-add-series");
    assert!(view.debug_bounds("word-chart-grid-name-3").is_some());
    click(&mut view, "word-chart-Series-previous");
    click(&mut view, "word-chart-add-row");
    click(&mut view, "word-chart-delete-row-4");
    click(&mut view, "word-chart-palette-1");
    click(&mut view, "word-chart-show-legend");
    click(&mut view, "word-chart-data-labels");
    click(&mut view, "word-undo");
    assert!(view.debug_bounds("word-chart-worksheet").is_some());
    click(&mut view, "word-redo");
    assert!(view.debug_bounds("word-chart-worksheet").is_some());
    click(&mut view, "word-chart-edit-data");
    click(&mut view, "accept");
    assert!(view.debug_bounds("word-chart-worksheet").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (_, InlineObject::Graphic { graphic, .. }) =
            skaf_docs::object_selection(session).unwrap()
        else {
            panic!("chart lost")
        };
        let model = graphic.chart.as_ref().unwrap();
        assert!(!model.data_labels);
        assert!(model.legend.is_some());
        assert!(model.series[0].fill.is_none());
        assert_eq!(model.categories.len(), 4);
        assert_eq!(model.series.len(), 4);
        assert_eq!(model.series[0].values[0], Some(67.25));
    });
}

#[gpui::test]
fn word_chart_compact_worksheet_returns_to_properties(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type": "column"}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    click(&mut view, "word-chart-edit-data");
    let sheet = view.debug_bounds("dialog-card").unwrap();
    assert!(view.debug_bounds("dialog-backdrop").is_some());
    assert!(sheet.left() >= px(0.) && sheet.right() <= px(390.));
    for id in [
        "word-chart-grid-value-0-2",
        "word-chart-delete-row-0",
        "word-chart-delete-series-2",
        "word-chart-add-series",
        "cancel",
        "accept",
    ] {
        assert!(
            sheet.contains(&view.debug_bounds(id).unwrap().center()),
            "{id}"
        );
    }
    for (name_id, remove_id) in [
        ("word-chart-grid-name-0", "word-chart-delete-series-0"),
        ("word-chart-grid-name-1", "word-chart-delete-series-1"),
        ("word-chart-grid-name-2", "word-chart-delete-series-2"),
    ] {
        let name = view.debug_bounds(name_id).unwrap();
        let remove = view.debug_bounds(remove_id).unwrap();
        assert!(
            remove.left() >= name.right(),
            "{remove_id} must stay to the right of its name: {name:?} {remove:?}"
        );
        assert!(
            (remove.center().y - name.center().y).abs() <= px(1.),
            "{remove_id} must align with its name: {name:?} {remove:?}"
        );
    }
    for (category_id, remove_id) in [
        ("word-chart-grid-category-0", "word-chart-delete-row-0"),
        ("word-chart-grid-category-1", "word-chart-delete-row-1"),
        ("word-chart-grid-category-2", "word-chart-delete-row-2"),
        ("word-chart-grid-category-3", "word-chart-delete-row-3"),
    ] {
        let category = view.debug_bounds(category_id).unwrap();
        let remove = view.debug_bounds(remove_id).unwrap();
        assert!(
            (remove.center().y - category.center().y).abs() <= px(1.),
            "{remove_id} must align with its category: {category:?} {remove:?}"
        );
    }
    click(&mut view, "word-chart-delete-series-1");
    assert!(view.debug_bounds("word-chart-grid-name-2").is_none());
    click(&mut view, "word-chart-delete-row-1");
    assert!(view.debug_bounds("word-chart-grid-category-3").is_none());
    click(&mut view, "cancel");
    assert!(view.debug_bounds("word-chart-worksheet").is_none());
    assert!(view.debug_bounds("word-chart-edit-data").is_some());

    // Background undo must wait for the modal to be dismissed.
    click(&mut view, "word-chart-edit-data");
    assert!(view.debug_bounds("word-chart-grid-name-2").is_some());
    assert!(view.debug_bounds("word-chart-grid-category-3").is_some());
    click(&mut view, "word-chart-add-row");
    click(&mut view, "accept");
    click(&mut view, "word-chart-edit-data");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, w, cx));
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-chart-worksheet").is_some());
    assert!(view.debug_bounds("word-chart-grid-category-4").is_some());
    click(&mut view, "cancel");
    assert!(view.debug_bounds("word-chart-worksheet").is_none());
    assert!(view.debug_bounds("word-chart-edit-data").is_some());
}

#[gpui::test]
fn word_chart_dialog_keeps_actions_visible_in_short_windows(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"column"}))
                .unwrap();
            editor.open_chart_worksheet(w, cx);
        });
    });
    draw(&mut view);
    for (width, height) in [(926., 348.), (390., 348.), (320., 340.)] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let sheet = view.debug_bounds("dialog-card").unwrap();
        let header = view.debug_bounds("word-chart-worksheet-handle").unwrap();
        let body = view.debug_bounds("word-chart-worksheet-body").unwrap();
        let footer = view.debug_bounds("word-chart-worksheet-footer").unwrap();
        assert!(header.top() >= sheet.top() && header.bottom() <= body.top());
        assert!(body.bottom() <= footer.top() && footer.bottom() <= sheet.bottom());
        assert!(body.size.height > px(48.));
        assert!(
            view.debug_bounds("word-chart-grid-value-3-2")
                .unwrap()
                .bottom()
                > body.bottom()
        );
        for id in ["word-chart-add-row", "word-chart-add-series"] {
            let button = view.debug_bounds(id).unwrap();
            assert!(sheet.contains(&button.center()) && button.bottom() <= footer.top());
        }
        for id in ["cancel", "accept"] {
            let button = view.debug_bounds(id).unwrap();
            assert!(footer.contains(&button.center()), "clipped {id} at {width}");
        }
    }
    click(&mut view, "word-chart-add-row");
    // Scrolling a newly focused field uses geometry from its first layout.
    view.update(|window, cx| window.simulate_next_frame(cx));
    draw(&mut view);
    let body = view.debug_bounds("word-chart-worksheet-body").unwrap();
    let added = view.debug_bounds("word-chart-grid-category-4").unwrap();
    assert!(
        added.top() >= body.top() && added.bottom() <= body.bottom(),
        "new row {added:?} outside {body:?}"
    );
    click(&mut view, "word-chart-delete-row-4");
    click(&mut view, "cancel");
    assert!(view.debug_bounds("word-chart-worksheet").is_none());
    view.update(|w, cx| assert!(editor.read(cx).focus.is_focused(w)));
}

#[gpui::test]
fn word_chart_pie_dialog_shows_only_relevant_guidance_and_applies_on_enter(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"pie"}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    click(&mut view, "word-chart-edit-data");
    assert!(view.debug_bounds("word-chart-extra-series").is_none());
    click(&mut view, "word-chart-add-series");
    assert!(view.debug_bounds("word-chart-extra-series").is_some());
    click(&mut view, "word-chart-delete-series-1");
    assert!(view.debug_bounds("word-chart-delete-series-0").is_none());
    assert!(view.debug_bounds("word-chart-extra-series").is_none());
    click(&mut view, "word-chart-grid-value-2-0");
    view.dispatch_action(SelectAll);
    view.simulate_input("25");
    draw(&mut view);
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("dialog-card").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (_, InlineObject::Graphic { graphic, .. }) =
            skaf_docs::object_selection(session).unwrap()
        else {
            panic!("missing chart")
        };
        assert_eq!(
            graphic.chart.as_ref().unwrap().series[0].values[2],
            Some(25.)
        );
    });
}

#[gpui::test]
fn word_chart_title_updates_live_preserves_spaces_and_undoes_as_one_edit(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run(
                    "insert.chart",
                    &json!({"type":"column", "title":"Original"}),
                )
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    let title = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let (_, InlineObject::Graphic { graphic, .. }) =
                skaf_docs::object_selection(session).unwrap()
            else {
                panic!("chart missing")
            };
            graphic.chart.as_ref().unwrap().title.clone()
        })
    };
    let undo_depth = |v: &mut VisualTestContext| {
        v.update(|_, cx| editor.read(cx).word().unwrap().session().undo_depth())
    };
    let initial_depth = undo_depth(&mut view);
    click(&mut view, "word-chart-title");
    view.dispatch_action(SelectAll);
    view.simulate_input("Temporary");
    draw(&mut view);
    assert_eq!(undo_depth(&mut view), initial_depth + 1);
    view.dispatch_action(SelectAll);
    view.simulate_input("Original");
    draw(&mut view);
    assert_eq!(title(&mut view).as_deref(), Some("Original"));
    assert_eq!(undo_depth(&mut view), initial_depth);
    view.dispatch_action(SelectAll);
    for part in ["Ogi", " ", "Sales"] {
        view.simulate_input(part);
        draw(&mut view);
        assert!(view.debug_bounds("word-chart-apply-title").is_none());
    }
    assert_eq!(title(&mut view).as_deref(), Some("Ogi Sales"));
    view.simulate_keystrokes("enter");
    draw(&mut view);
    click(&mut view, "word-undo");
    assert_eq!(title(&mut view).as_deref(), Some("Original"));
    click(&mut view, "word-redo");
    assert_eq!(title(&mut view).as_deref(), Some("Ogi Sales"));
    click(&mut view, "word-chart-title");
    view.dispatch_action(SelectAll);
    view.simulate_keystrokes("backspace");
    draw(&mut view);
    assert_eq!(title(&mut view), None);
    click(&mut view, "word-chart-edit-data");
    click(&mut view, "cancel");
    assert_eq!(title(&mut view), None);
}

#[gpui::test]
fn word_chart_type_menu_shows_all_previews_and_updates_the_trigger(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"pie"}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-chart-current-pie").is_some());
    assert!(view.debug_bounds("word-chart-theme").is_none());
    click(&mut view, "word-chart-type");
    draw(&mut view);
    let trigger = view.debug_bounds("word-chart-type").unwrap();
    let panel = view.debug_bounds("menu-panel").unwrap();
    let current = view.debug_bounds("word-chart-current-pie").unwrap();
    let pie = view.debug_bounds("word-chart-option-pie").unwrap();
    assert_eq!(panel.right(), trigger.right(), "{panel:?} {trigger:?}");
    assert_eq!(current.left(), pie.left(), "{current:?} {pie:?} {panel:?}");
    let selected = view
        .debug_bounds("menu-current")
        .expect("persistent selection");
    assert!(selected.contains(&pie.center()));
    let mut previous = None;
    for id in [
        "word-chart-option-column",
        "word-chart-option-columnStacked",
        "word-chart-option-bar",
        "word-chart-option-barStacked",
        "word-chart-option-line",
        "word-chart-option-area",
        "word-chart-option-pie",
        "word-chart-option-doughnut",
        "word-chart-option-scatter",
        "word-chart-option-column3d",
        "word-chart-option-columnStacked3d",
        "word-chart-option-bar3d",
        "word-chart-option-barStacked3d",
        "word-chart-option-line3d",
        "word-chart-option-area3d",
        "word-chart-option-pie3d",
    ] {
        let icon = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(
            icon.size.width >= px(24.) && icon.size.height >= px(16.),
            "{id}: {icon:?}"
        );
        if let Some(last) = previous {
            assert!(icon.top() >= last, "overlapping {id}");
        }
        previous = Some(icon.bottom());
    }
    let mut top = |id| view.debug_bounds(id).unwrap().top();
    assert!(
        top("word-chart-option-column3d") - top("word-chart-option-scatter")
            > top("word-chart-option-scatter") - top("word-chart-option-doughnut")
    );
    click(&mut view, "word-chart-option-columnStacked3d");
    assert!(
        view.debug_bounds("word-chart-current-columnStacked3d")
            .is_some()
    );
    click(&mut view, "word-undo");
    assert!(view.debug_bounds("word-chart-current-pie").is_some());
}

#[gpui::test]
fn word_chart_delete_row_preserves_other_rows_across_series_and_pages(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"column"}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let selected = |v: &mut VisualTestContext| {
        v.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let (_, InlineObject::Graphic { graphic, .. }) =
                skaf_docs::object_selection(session).unwrap()
            else {
                panic!("missing chart");
            };
            graphic.chart.clone().unwrap()
        })
    };
    let before = selected(&mut view);
    click(&mut view, "word-chart-edit-data");
    click(&mut view, "word-chart-delete-row-1");
    assert!(view.debug_bounds("word-chart-delete-row-3").is_none());
    click(&mut view, "cancel");
    assert_eq!(selected(&mut view).categories, before.categories);
    click(&mut view, "word-chart-edit-data");
    for _ in 0..3 {
        click(&mut view, "word-chart-add-row");
    }
    click(&mut view, "word-chart-delete-row-6");
    assert!(view.debug_bounds("word-chart-Rows-previous").is_none());
    click(&mut view, "word-chart-delete-row-5");
    click(&mut view, "word-chart-delete-row-4");
    click(&mut view, "word-chart-add-series");
    click(&mut view, "word-chart-grid-value-2-3");
    view.simulate_input("92");
    draw(&mut view);
    click(&mut view, "word-chart-Series-previous");
    assert!(view.debug_bounds("word-chart-remove").is_none());
    click(&mut view, "word-chart-delete-row-1");
    click(&mut view, "accept");
    let after = selected(&mut view);
    assert_eq!(after.categories, ["Q1", "Q3", "Q4"]);
    for (original, kept) in before.series.iter().zip(&after.series) {
        let mut values = original.values.clone();
        values.remove(1);
        assert_eq!(kept.values, values);
    }
    assert_eq!(after.series[3].values, [None, Some(92.), None]);
    click(&mut view, "word-chart-edit-data");
    click(&mut view, "word-chart-delete-series-1");
    click(&mut view, "accept");
    let fewer = selected(&mut view);
    assert_eq!(fewer.series.len(), 3);
    assert_eq!(fewer.series[1].name, before.series[2].name);
    assert_eq!(fewer.series[2].values, after.series[3].values);
    click(&mut view, "word-undo");
    click(&mut view, "word-undo");
    assert_eq!(selected(&mut view).categories, before.categories);
    click(&mut view, "word-chart-edit-data");
    for _ in 0..4 {
        click(&mut view, "word-chart-delete-row-0");
    }
    click(&mut view, "accept");
    assert_eq!(selected(&mut view).categories, ["Q4"]);
}

#[gpui::test]
fn word_chart_properties_follow_the_selected_frame(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run("insert.chart", &json!({"type":"column"}))
                .unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    for id in [
        "word-chart-x",
        "word-chart-y",
        "word-picture-angle",
        "word-picture-wrap",
        "word-picture-alt",
    ] {
        assert!(view.debug_bounds(id).is_none(), "{id}");
    }
    click(&mut view, "word-chart-accessibility");
    assert!(view.debug_bounds("word-picture-alt").is_some());
    click(&mut view, "word-chart-accessibility");
    click(&mut view, "word-chart-wrapping");
    click(&mut view, "word-picture-wrap");
    view.simulate_keystrokes("down down enter");
    draw(&mut view);
    click(&mut view, "word-chart-wrapping");
    for (id, value) in [("number-input-X", "120 pt"), ("number-input-Y", "2 in")] {
        click(&mut view, id);
        view.dispatch_action(SelectAll);
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
    }
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let session = editor.test_word_mut().unwrap().session_mut();
            let (pos, _) = skaf_docs::object_selection(session).unwrap();
            let r = session.layout().object(&pos, 0).unwrap().rect;
            assert!(
                (r.x - 120.).abs() < 0.1 && (r.y - 144.).abs() < 0.1,
                "position {}, {}",
                r.x,
                r.y
            );
        })
    });
}

#[gpui::test]
fn word_chart_appearance_restores_theme_and_legend_position(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let s = e.test_word_mut().unwrap().session_mut();
            s.run("insert.chart", &json!({"type":"column"})).unwrap();
            s.run("chart.legend", &json!({"pos":"left"})).unwrap();
            cx.notify();
        })
    });
    draw(&mut view);
    let model = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let s = editor.read(cx).word().unwrap().session();
            let (_, InlineObject::Graphic { graphic, .. }) =
                skaf_docs::object_selection(s).unwrap()
            else {
                panic!("chart missing")
            };
            graphic.chart.clone().unwrap()
        })
    };
    click(&mut view, "word-chart-palette-1");
    assert!(model(&mut view).series.iter().all(|s| s.fill.is_some()));
    click(&mut view, "word-chart-theme");
    assert!(model(&mut view).series.iter().all(|s| s.fill.is_none()));
    click(&mut view, "word-chart-show-legend");
    assert!(model(&mut view).legend.is_none());
    assert!(view.debug_bounds("word-chart-legend").is_none());
    click(&mut view, "word-chart-show-legend");
    assert_eq!(
        model(&mut view).legend,
        Some(skaf_docs::doc::chart::LegendPos::Left)
    );
    click(&mut view, "word-chart-data-labels");
    assert!(model(&mut view).data_labels);
    click(&mut view, "word-undo");
    assert!(!model(&mut view).data_labels);
}
