use super::*;

fn draw(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    let bounds = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    draw(view);
}

fn open(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    draw(&mut view);
    click(&mut view, "word-panel-table");
    assert!(view.debug_bounds("word-table-size-1-1").is_some());
    (editor, view)
}

fn dimensions(
    editor: &gpui::Entity<Editor>,
    view: &mut VisualTestContext,
) -> Option<(usize, usize)> {
    view.update(|_, cx| {
        editor
            .read(cx)
            .word()
            .unwrap()
            .session
            .doc
            .body
            .iter()
            .find_map(|b| b.as_table())
            .map(|t| (t.rows[0].cells.len(), t.rows.len()))
    })
}

#[gpui::test]
fn word_table_grid_previews_and_inserts_columns_first(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    for width in [1100., 926., 390., 1100.] {
        view.simulate_resize(size(px(width), px(740.)));
        draw(&mut view);
        let first = view.debug_bounds("word-table-cell-1-1").unwrap();
        let last = view.debug_bounds("word-table-cell-10-8").unwrap();
        assert!(last.right() < px(width));
        assert_eq!(first.size.width, first.size.height);
        assert_eq!(last.right() - first.left(), first.size.width * 10.);
        assert_eq!(last.bottom() - first.top(), first.size.height * 8.);
        assert!(last.bottom() < view.debug_bounds("word-table-custom").unwrap().top());
    }
    let cell = view.debug_bounds("word-table-cell-3-2").unwrap();
    view.simulate_mouse_move(cell.center(), None, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-size-3-2").is_some());
    assert_eq!(dimensions(&editor, &mut view), None);
    click(&mut view, "word-table-cell-3-2");
    assert_eq!(dimensions(&editor, &mut view), Some((3, 2)));
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    assert_eq!(dimensions(&editor, &mut view), None);
}

#[gpui::test]
fn word_table_keyboard_and_custom_dimensions(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_keystrokes("left up right down down enter");
    draw(&mut view);
    assert_eq!(dimensions(&editor, &mut view), Some((2, 3)));
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    click(&mut view, "word-table-custom");
    view.simulate_input("64");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(dimensions(&editor, &mut view), None);
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("11");
    view.simulate_keystrokes("tab");
    view.simulate_input("4");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(dimensions(&editor, &mut view), Some((11, 4)));
}

#[gpui::test]
fn word_table_draw_previews_cancels_and_commits(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-draw");
    let paper = view.debug_bounds("word-paper").unwrap();
    let start = paper.origin + point(px(85.), px(85.));
    let end = start + point(px(120.), px(50.));
    let mods = Modifiers::default();
    for cancel in [true, false] {
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        draw(&mut view);
        let preview = view.debug_bounds("word-table-preview").unwrap();
        assert_eq!(preview.origin, start);
        assert_eq!(preview.size, size(px(120.), px(50.)));
        assert_eq!(dimensions(&editor, &mut view), None);
        if cancel {
            view.simulate_keystrokes("escape");
            draw(&mut view);
        }
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-table-preview").is_none());
        if cancel {
            assert_eq!(dimensions(&editor, &mut view), None);
            click(&mut view, "word-table-draw");
        }
    }
    assert_eq!(dimensions(&editor, &mut view), Some((1, 1)));
}

pub(super) fn populate(session: &mut skaf_docs::Session, dark: bool) {
    use serde_json::json;
    session.run("caret.docEnd", &json!({})).unwrap();
    session
        .run("text.insert", &json!({"text":"\n\n","paragraphs":true}))
        .unwrap();
    session
        .run(
            "insert.table",
            &json!({"cols":3, "rows":5, "style":"GridTable4AccentBlue"}),
        )
        .unwrap();
    let (path, ..) = session.sel.focus.path.cell().unwrap();
    for (r, values) in [
        ["Location", "Elevation", "Conditions"],
        ["North gate", "1,280 m", "Clear"],
        ["Pine saddle", "1,640 m", "Light snow"],
        ["West ridge", "1,970 m", "Windy"],
        ["Lookout", "2,120 m", "Clear"],
    ]
    .iter()
    .enumerate()
    {
        for (c, value) in values.iter().enumerate() {
            let mut cell = path.clone();
            cell.0.extend([r as u32, c as u32, 0]);
            session.set_selection(skaf_docs::Selection::caret(skaf_docs::doc::Pos::new(
                StoryRef::Body,
                cell,
                0,
            )));
            if c == 0 {
                session
                    .run("table.rowHeight", &json!({"height":26}))
                    .unwrap();
            }
            if dark && (r, c) == (2, 1) {
                session
                    .run("table.shading", &json!({"color":"FFEBA9"}))
                    .unwrap();
            }
            session.run("text.insert", &json!({"text":value})).unwrap();
        }
    }
    session.run("table.selectTable", &json!({})).unwrap();
    session
        .run("table.properties", &json!({"valign":"center"}))
        .unwrap();
    session.run("caret.docStart", &json!({})).unwrap();
}

#[gpui::test]
fn word_table_click_formats_the_active_cell_and_restores_the_previous_panel(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    let cell = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.update(cx, |e, _| e.word_mut().unwrap().test_cell_center(1, 2)))
    };
    let position = cell(&mut view);
    view.simulate_click(position, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-format").is_some());
    assert!(view.debug_bounds("word-caret").is_some());
    click(&mut view, "word-table-GridTable4AccentBlue");
    click(&mut view, "word-table-Yellow");
    click(&mut view, "word-table-outside");
    click(&mut view, "word-table-layout-tab");
    view.simulate_resize(size(px(1100.), px(1320.)));
    draw(&mut view);
    click(&mut view, "word-table-Middle");
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let (path, r, c) = session.sel.focus.path.cell().unwrap();
        assert_eq!((r, c), (1, 2));
        let table = session.doc.table(StoryRef::Body, &path).unwrap();
        assert_eq!(table.props.style.as_deref(), Some("GridTable4AccentBlue"));
        let props = &table.rows[r].cells[c].props;
        assert_eq!(props.shading.unwrap().hex().to_uppercase(), "FFEBA9");
        assert_eq!(props.valign, Some(skaf_docs::doc::props::VAlign::Center));
        assert!(table.rows[0].cells[0].props.shading.is_none());
        assert!(!table.props.borders.unwrap().between.unwrap().is_visible());
    });
    click(&mut view, "word-table-table.insertRowBelow");
    assert_eq!(dimensions(&editor, &mut view), Some((3, 3)));
    click(&mut view, "word-table-appearance-tab");
    let outside = view.debug_bounds("word-paper").unwrap().center();
    view.simulate_click(outside, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-grid").is_some());
    assert!(view.debug_bounds("word-ruler-column-1").is_none());
    let position = cell(&mut view);
    view.simulate_click(position, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-format").is_some());
    click(&mut view, "word-panel-close");
    assert!(view.debug_bounds("word-table-format").is_none());
    let position = cell(&mut view);
    view.simulate_click(position, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-format").is_some());
}

fn undo(editor: &gpui::Entity<Editor>, view: &mut VisualTestContext) {
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(view);
}

#[gpui::test]
fn word_table_move_and_resize_preview_cancel_and_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-4-4");
    let mods = Modifiers::default();
    let current = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            session
                .doc
                .body
                .iter()
                .find_map(|b| b.as_table())
                .unwrap()
                .clone()
        })
    };
    let original = current(&mut view);
    assert!(original.props.float.is_none());
    for (name, dx, dy) in [
        ("word-table-move", 12., 42.),
        ("word-table-resize", -45., 37.),
        ("word-table-column-1", 14., 0.),
        ("word-ruler-column-1", -14., 0.),
        ("word-table-row-1", 0., 17.),
    ] {
        for cancel in [true, false] {
            let start = view
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .center();
            let end = start + point(px(dx), px(dy));
            view.simulate_mouse_down(start, MouseButton::Left, mods);
            view.simulate_mouse_move(end, MouseButton::Left, mods);
            draw(&mut view);
            assert_eq!(
                current(&mut view),
                original,
                "{name} mutated during preview"
            );
            assert!(view.debug_bounds("word-caret").is_none());
            let preview = view.debug_bounds(name).unwrap().center();
            assert_ne!(preview, start, "{name} should follow the pointer");
            if name == "word-ruler-column-1" {
                let guide = view.debug_bounds("word-ruler-guide").unwrap();
                let column = view.debug_bounds("word-table-column-1").unwrap();
                assert!((guide.left() - preview.x).abs() <= px(1.));
                assert!((column.center().x - preview.x).abs() <= px(1.));
                assert!((end.x - preview.x).abs() <= px(1.));
            }
            if cancel {
                view.simulate_keystrokes("escape");
                draw(&mut view);
            }
            view.simulate_mouse_up(end, MouseButton::Left, mods);
            draw(&mut view);
            if !cancel {
                let table = current(&mut view);
                match name {
                    "word-table-move" => assert!(table.props.float.is_some()),
                    "word-table-resize" => {
                        assert!(table.grid.iter().sum::<f32>() < original.grid.iter().sum::<f32>());
                        assert!(table.rows.iter().all(|r| r.props.height.is_some()));
                    }
                    "word-table-column-1" => assert!(table.grid[0] > original.grid[0]),
                    "word-ruler-column-1" => {
                        assert!(table.grid[0] < original.grid[0]);
                        assert_eq!(table.grid[1..], original.grid[1..]);
                    }
                    _ => assert!(table.rows[1].props.height.is_some()),
                }
                undo(&editor, &mut view);
            }
            assert_eq!(current(&mut view), original, "{name}");
        }
    }
}

#[gpui::test]
fn word_table_ruler_tracks_the_drawn_columns_at_different_zooms(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-4-2");
    for zoom in [crate::Zoom::Fit, crate::Zoom::Width] {
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                e.word_mut().unwrap().set_zoom(zoom);
                cx.notify();
            })
        });
        draw(&mut view);
        for (marker, border) in [
            ("word-ruler-column-1", "word-table-column-1"),
            ("word-ruler-column-2", "word-table-column-2"),
            ("word-ruler-column-3", "word-table-column-3"),
            ("word-ruler-column-4", "word-table-column-4"),
        ] {
            let marker = view.debug_bounds(marker).unwrap();
            let border = view.debug_bounds(border).unwrap();
            assert!((marker.center().x - border.center().x).abs() <= px(1.));
        }
    }
}

#[gpui::test]
fn word_table_ruler_separates_cell_margins_from_indents_and_column_borders(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    let pos =
        view.update(|_, cx| editor.update(cx, |e, _| e.word_mut().unwrap().test_cell_center(0, 1)));
    let mods = Modifiers::default();
    view.simulate_click(pos, mods);
    draw(&mut view);
    let current = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            let (path, row, col) = session.sel.focus.path.cell().unwrap();
            assert_eq!((row, col), (0, 1));
            let table = session.doc.table(StoryRef::Body, &path).unwrap();
            let margins = skaf_docs::layout::cell_margins(&session.doc, table, row, col);
            (table.grid.clone(), margins)
        })
    };
    let before = current(&mut view);
    let x = |view: &mut VisualTestContext, id| view.debug_bounds(id).unwrap().center().x;
    let left = x(&mut view, "word-ruler-column-1");
    let right = x(&mut view, "word-ruler-column-2");
    assert!(left < x(&mut view, "word-indent-first"));
    assert!(right > x(&mut view, "word-indent-right"));
    for (id, triangle, side, delta) in [
        ("word-cell-margin-left", "word-indent-first", 1, 16.),
        ("word-cell-margin-right", "word-indent-right", 3, -16.),
    ] {
        let start = view.debug_bounds(id).unwrap().center();
        let end = start + point(px(delta), px(0.));
        for cancel in [true, false] {
            view.simulate_mouse_down(start, MouseButton::Left, mods);
            view.simulate_mouse_move(end, MouseButton::Left, mods);
            draw(&mut view);
            assert_eq!(current(&mut view), before);
            let guide = view.debug_bounds("word-ruler-guide").unwrap();
            assert!((guide.left() - x(&mut view, triangle)).abs() <= px(1.));
            assert_eq!(x(&mut view, "word-ruler-column-1"), left);
            assert_eq!(x(&mut view, "word-ruler-column-2"), right);
            if cancel {
                view.simulate_keystrokes("escape");
            }
            view.simulate_mouse_up(end, MouseButton::Left, mods);
            draw(&mut view);
            if !cancel {
                let (grid, margins) = current(&mut view);
                assert_eq!(grid, before.0);
                assert!(margins[side] > before.1[side]);
                undo(&editor, &mut view);
            }
            assert_eq!(current(&mut view), before);
        }
    }
    for id in [
        "word-indent-first",
        "word-indent-left",
        "word-indent-hanging",
        "word-indent-right",
    ] {
        let start = view.debug_bounds(id).unwrap().center();
        let delta = if id == "word-indent-right" { -12. } else { 12. };
        let end = start + point(px(delta), px(0.));
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_ne!(x(&mut view, id), start.x, "{id}");
        assert_eq!(current(&mut view), before);
        undo(&editor, &mut view);
        assert_eq!(x(&mut view, id), start.x);
    }
}

#[gpui::test]
fn word_table_drag_selects_cells_then_returns_to_typing(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-3");
    let cell = |view: &mut VisualTestContext, r, c| {
        view.update(|_, cx| editor.update(cx, |e, _| e.word_mut().unwrap().test_cell_center(r, c)))
    };
    let start = cell(&mut view, 0, 0);
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    let end = cell(&mut view, 1, 1);
    view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        let cells = editor
            .read(cx)
            .word()
            .unwrap()
            .session
            .cell_range()
            .unwrap();
        assert_eq!((cells.rows, cells.cols), ((0, 1), (0, 1)));
    });
    click(&mut view, "word-table-layout-tab");
    click(&mut view, "word-table-table.merge");
    assert_eq!(dimensions(&editor, &mut view), Some((2, 3)));
    assert!(view.debug_bounds("word-ruler-column-0").is_some());
    assert!(view.debug_bounds("word-ruler-column-1").is_none());
    assert!(view.debug_bounds("word-ruler-column-2").is_some());
    assert!(view.debug_bounds("word-ruler-column-3").is_some());
    undo(&editor, &mut view);
    assert!(view.debug_bounds("word-ruler-column-1").is_some());
    let pos = cell(&mut view, 1, 1);
    view.simulate_click(pos, Modifiers::default());
    draw(&mut view);
    view.simulate_input("hello");
    view.update(|_, cx| {
        let s = &editor.read(cx).word().unwrap().session;
        assert!(s.cell_range().is_none());
        assert_eq!(s.sel.focus.off, 5);
    });
}

#[gpui::test]
fn word_table_gridlines_paint_and_erase_on_the_page(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    click(&mut view, "word-table-gridlines");
    assert!(view.debug_bounds("word-table-gridline").is_some());
    let pos = view.debug_bounds("word-table-column-1").unwrap();
    let hit = point(pos.center().x, pos.top() + pos.size.height * 0.25);
    for tool in ["word-table-paint", "word-table-erase"] {
        click(&mut view, tool);
        view.simulate_mouse_move(hit, None, Modifiers::default());
        draw(&mut view);
        assert!(view.debug_bounds("word-table-pen-preview").is_some());
        view.simulate_click(hit, Modifiers::default());
        draw(&mut view);
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds("word-table-pen-preview").is_none());
        if tool == "word-table-erase" {
            assert_eq!(dimensions(&editor, &mut view), Some((2, 2)));
        } else {
            view.update(|_, cx| {
                let s = &editor.read(cx).word().unwrap().session;
                let t = s.doc.body.iter().find_map(|b| b.as_table()).unwrap();
                assert!(t.rows[0].cells[0].props.borders.unwrap().right.is_some());
            });
        }
        undo(&editor, &mut view);
        assert_eq!(dimensions(&editor, &mut view), Some((3, 2)));
    }
}

#[gpui::test]
fn word_table_layout_applies_measurements_in_document_or_explicit_units(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.word_mut()
                .unwrap()
                .session
                .run("file.options", &serde_json::json!({"units":"centimeters"}))
                .unwrap();
        })
    });
    view.simulate_resize(size(px(1200.), px(1720.)));
    draw(&mut view);
    click(&mut view, "word-table-properties");
    click(&mut view, "word-table-layout-tab");
    for (id, text) in [
        ("word-table-measure-0", "1.27"),
        ("word-table-measure-8", "12 pt"),
        ("word-table-measure-9", "9 pt"),
        ("word-table-measure-1", "2 in"),
    ] {
        let field = view.debug_bounds(id).unwrap();
        view.simulate_click(
            point(field.center().x, field.bottom() - px(20.)),
            Modifiers::default(),
        );
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(text);
        view.simulate_keystrokes("enter");
        draw(&mut view);
    }
    view.update(|_, cx| {
        let s = &editor.read(cx).word().unwrap().session;
        let (path, r, c) = s.sel.focus.path.cell().unwrap();
        let table = s.doc.table(StoryRef::Body, &path).unwrap();
        assert!((table.rows[r].props.height.unwrap() - 36.).abs() < 0.001);
        assert_eq!(table.grid[c], 144.);
        let cell = skaf_docs::layout::cell_margins(&s.doc, table, r, c);
        assert_eq!([cell[1], cell[3]], [12., 9.]);
        assert_ne!(
            skaf_docs::layout::cell_margins(&s.doc, table, r, c + 1),
            cell
        );
    });
    undo(&editor, &mut view);
    view.update(|_, cx| {
        let s = &editor.read(cx).word().unwrap().session;
        let (path, r, c) = s.sel.focus.path.cell().unwrap();
        let table = s.doc.table(StoryRef::Body, &path).unwrap();
        assert!((table.rows[r].props.height.unwrap() - 36.).abs() < 0.001);
        assert_ne!(table.grid[c], 144.);
    });
}
