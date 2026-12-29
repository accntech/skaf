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

fn choose_menu_with_keys(view: &mut VisualTestContext, trigger: &'static str, keys: &str) {
    click(view, trigger);
    // A menu fitted above its trigger can open under the pointer. Start
    // keyboard navigation with no hovered item in either placement.
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    draw(view);
    view.simulate_keystrokes(keys);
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
            .session()
            .doc
            .body
            .iter()
            .find_map(|b| b.as_table())
            .map(|t| (t.rows[0].cells.len(), t.rows.len()))
    })
}

fn choose_table_tool(view: &mut VisualTestContext, label: &'static str) {
    click(view, "word-table-tools");
    click(view, label);
}

#[gpui::test]
fn word_table_context_insert_targets_the_right_clicked_cell(cx: &mut TestAppContext) {
    use serde_json::json;
    use skaf_docs::doc::{Document, Path, Pos};

    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let mut session = skaf_docs::Session::new(Document::from_text("A\tB\nC\tD"));
            session.run("select.all", &json!({})).unwrap();
            session.run("table.fromText", &json!({})).unwrap();
            e.add_word(Default::default(), session.doc, w, cx);
            e.dispatch(Command::Actual, w, cx);
        });
    });
    draw(&mut view);
    let open_context = |view: &mut VisualTestContext| {
        let paper = view.debug_bounds("word-paper").unwrap();
        let at = view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let tab = e.test_word_mut().unwrap();
                let layout = tab.session_mut().layout();
                let pos = Pos::new(StoryRef::Body, Path(vec![0, 1, 0, 0]), 0);
                let caret = layout.caret_on(&pos, 0).unwrap();
                let scale = tab.viewport().zoom_percent() / 75.;
                paper.origin
                    + point(
                        px((caret.x + 2.) * scale),
                        px((caret.top + caret.height / 2.) * scale),
                    )
            })
        });
        view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        draw(view);
        assert!(view.debug_bounds("menu-panel").is_some());
        view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
        draw(view);
    };
    open_context(&mut view);
    view.simulate_keystrokes("down right enter");
    draw(&mut view);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let table = session.doc.body[0].as_table().unwrap();
        let value = |row: usize| {
            table.rows[row].cells[0].blocks[0]
                .as_para()
                .unwrap()
                .text
                .clone()
        };
        assert_eq!(table.rows.len(), 3);
        assert_eq!([value(0), value(1), value(2)], ["A", "", "C"]);
    });

    let auto_fit = |view: &mut VisualTestContext, choice: &str| {
        open_context(view);
        view.simulate_keystrokes(&format!("down down down down down right {choice}enter"));
        draw(view);
    };
    let width = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.read(cx).word().unwrap().session().doc.body[0]
                .as_table()
                .unwrap()
                .props
                .width_pct
        })
    };
    auto_fit(&mut view, "");
    assert_eq!(width(&mut view), None);
    auto_fit(&mut view, "down ");
    assert_eq!(width(&mut view), Some(100.));
}

#[gpui::test]
fn word_table_tools_follow_selection_without_moving_the_canvas(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let canvas = |v: &mut VisualTestContext| v.debug_bounds("word-canvas").unwrap();
    let before = canvas(&mut view);
    assert!(view.debug_bounds("word-table-tools").is_none());
    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "word-table-cell-3-2");
    for command in [Command::Undo, Command::Redo] {
        assert_eq!(canvas(&mut view), before);
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(&mut view);
        let visible = dimensions(&editor, &mut view).is_some();
        assert_eq!(view.debug_bounds("word-table-tools").is_some(), visible);
        view.executor().advance_clock(Duration::from_millis(250));
        draw(&mut view);
        assert_eq!(canvas(&mut view), before);
    }
    view.update(|_, cx| cx.set_reduce_motion(true));
    for width in [
        320., 390., 540., 580., 860., 930., 965., 980., 1060., 1100., 1280., 1420., 1720.,
    ] {
        view.simulate_resize(size(px(width), px(800.)));
        draw(&mut view);
        let button = view.debug_bounds("word-table-tools").unwrap();
        let corner = view.debug_bounds("word-table-tools-corner").unwrap();
        let more = view.debug_bounds("word-more").unwrap();
        assert_eq!(corner.bottom_right(), button.bottom_right());
        assert_eq!(button.top(), more.top());
        assert!(button.right() <= more.left());
        assert!(more.right() <= view.debug_bounds("word-search").unwrap().left());
        let save = view.debug_bounds("word-save").unwrap();
        assert!(save.right() <= px(width), "Save at {save:?} in {width}");
    }
    click(&mut view, "word-table-tools-corner");
    click(&mut view, "Select table");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .cell_range()
                .is_some()
        )
    });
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
        let end = view.debug_bounds("word-table-cell-10-6").unwrap();
        view.simulate_mouse_move(end.center(), None, Modifiers::default());
        draw(&mut view);
        let range = view.debug_bounds("word-table-range").unwrap();
        assert_eq!(range.origin, first.origin);
        assert_eq!(range.bottom_right(), end.bottom_right());
        assert!(view.debug_bounds("word-table-size-10-6").is_some());
    }
    let cell = view.debug_bounds("word-table-cell-3-2").unwrap();
    view.simulate_mouse_move(cell.center(), None, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-size-3-2").is_some());
    assert_eq!(
        view.debug_bounds("word-table-range")
            .unwrap()
            .bottom_right(),
        cell.bottom_right()
    );
    assert_eq!(dimensions(&editor, &mut view), None);
    click(&mut view, "word-table-cell-3-2");
    assert_eq!(dimensions(&editor, &mut view), Some((3, 2)));
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    assert_eq!(dimensions(&editor, &mut view), None);
}

#[gpui::test]
fn word_table_keyboard_and_custom_dimensions(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_keystrokes("left up right down down");
    draw(&mut view);
    assert_eq!(
        view.debug_bounds("word-table-range")
            .unwrap()
            .bottom_right(),
        view.debug_bounds("word-table-cell-2-3")
            .unwrap()
            .bottom_right()
    );
    view.simulate_keystrokes("enter");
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
fn word_table_custom_size_updates_preview_and_preserves_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_keystrokes("right right down");
    draw(&mut view);
    click(&mut view, "word-table-custom");
    assert!(view.debug_bounds("word-table-custom-preview-3-2").is_some());
    for width in [1100., 926., 390., 1100.] {
        view.simulate_resize(size(px(width), px(740.)));
        draw(&mut view);
        let columns = view.debug_bounds("number-Columns").unwrap();
        let rows = view.debug_bounds("number-Rows").unwrap();
        let preview = view.debug_bounds("word-table-custom-preview-3-2").unwrap();
        let insert = view.debug_bounds("word-table-insert").unwrap();
        assert_eq!(columns.top(), rows.top());
        assert!(columns.right() < rows.left());
        assert_eq!(columns.left(), preview.left());
        assert_eq!(rows.right(), preview.right());
        assert_eq!(insert.right(), preview.right());
        assert!(rows.bottom() < preview.top() && preview.bottom() < insert.top());
        assert!(insert.right() < px(width));
    }
    click(&mut view, "Increase columns");
    assert!(view.debug_bounds("word-table-custom-preview-4-2").is_some());
    click(&mut view, "word-table-cancel");
    assert!(view.debug_bounds("word-table-size-3-2").is_some());
    view.simulate_keystrokes("right");
    draw(&mut view);
    assert!(view.debug_bounds("word-table-size-4-2").is_some());
    click(&mut view, "word-table-custom");
    click(&mut view, "word-panel-back");
    assert!(view.debug_bounds("word-table-grid").is_some());
    assert_eq!(dimensions(&editor, &mut view), None);
}

#[gpui::test]
fn word_table_custom_preview_limits_never_truncate_inserted_size(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-custom");
    view.simulate_input("63");
    view.simulate_keystrokes("tab");
    view.simulate_input("1000");
    draw(&mut view);
    assert!(
        view.debug_bounds("word-table-custom-preview-63-1000")
            .is_some()
    );
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("1001");
    draw(&mut view);
    assert!(view.debug_bounds("word-table-custom-invalid").is_some());
    click(&mut view, "word-table-insert");
    assert_eq!(dimensions(&editor, &mut view), None);
    click(&mut view, "number-input-Rows");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("13");
    draw(&mut view);
    assert!(
        view.debug_bounds("word-table-custom-preview-63-13")
            .is_some()
    );
    click(&mut view, "word-table-insert");
    assert_eq!(dimensions(&editor, &mut view), Some((63, 13)));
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
        view.update(|w, _| {
            let top_edge = point(preview.center().x, preview.top()).scale(w.scale_factor());
            assert!(w.rendered_scene().quads.iter().any(|quad| {
                quad.bounds.contains(&top_edge)
                    && quad.background.as_solid() == Some(gpui::rgb(0xeaf1fc).into())
            }));
        });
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

#[gpui::test]
fn word_table_draw_only_previews_and_commits_lines_that_split_cells(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-2-2");
    choose_table_tool(&mut view, "Table Format");
    choose_menu_with_keys(&mut view, "word-table-border-line", "down down enter");
    choose_table_tool(&mut view, "Draw");
    let (center, next) = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.test_word_mut().unwrap();
            (tab.test_cell_center(0, 0), tab.test_cell_center(1, 1))
        })
    });
    let half = (next - center) * 0.5;
    let across = point(half.x, px(0.));
    let down = point(px(0.), half.y);
    let mods = Modifiers::default();
    for (mid, extent, expected) in [
        (center + across, down, None),
        (center + down, across, None),
        (center, across * 0.25, None),
        (center, across, Some((2, 3))),
        (center, down, Some((3, 2))),
    ] {
        view.simulate_mouse_down(mid - extent, MouseButton::Left, mods);
        view.simulate_mouse_move(mid + extent, MouseButton::Left, mods);
        draw(&mut view);
        let preview = view.debug_bounds("word-table-preview").is_some();
        view.simulate_mouse_up(mid + extent, MouseButton::Left, mods);
        draw(&mut view);
        view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
        assert_eq!(preview, expected.is_some());
        assert_eq!(
            dimensions(&editor, &mut view),
            Some(expected.unwrap_or((2, 2)))
        );
        if expected.is_some() {
            view.update(|_, cx| {
                let session = editor.read(cx).word().unwrap().session();
                let table = session.doc.body.iter().find_map(|b| b.as_table()).unwrap();
                let borders = table.rows[0].cells[0].props.borders.unwrap();
                let edge = if extent == across {
                    borders.outer[2]
                } else {
                    borders.outer[1]
                };
                assert_eq!(
                    edge.unwrap().style,
                    skaf_docs::doc::props::BorderStyle::Dashed
                );
            });
            undo(&editor, &mut view);
            assert_eq!(dimensions(&editor, &mut view), Some((2, 2)));
        }
    }
}

pub(super) fn populate(session: &mut skaf_docs::Session, dark: bool, style: &str) {
    use serde_json::json;
    session.run("caret.docEnd", &json!({})).unwrap();
    session
        .run("text.insert", &json!({"text":"\n\n","paragraphs":true}))
        .unwrap();
    session
        .run("insert.table", &json!({"cols":3, "rows":5, "style":style}))
        .unwrap();
    let (path, ..) = session.sel.drag.end.path.cell().unwrap();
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
fn word_table_edge_buttons_apply_individual_borders(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-2-2");
    view.simulate_resize(size(px(1100.), px(900.)));
    draw(&mut view);
    choose_table_tool(&mut view, "Table Format");
    for (index, id) in [
        "word-table-top",
        "word-table-bottom",
        "word-table-left",
        "word-table-right",
    ]
    .into_iter()
    .enumerate()
    {
        click(&mut view, "word-table-none");
        click(&mut view, id);
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let (path, ..) = session.sel.drag.end.path.cell().unwrap();
            let table = session.doc.table(StoryRef::Body, &path).unwrap();
            let borders = table.props.borders.unwrap();
            let visible = [
                borders.outer[0],
                borders.outer[2],
                borders.outer[3],
                borders.outer[1],
            ]
            .map(|side| side.is_some_and(|line| line.is_visible()));
            assert_eq!(visible, std::array::from_fn(|i| i == index), "{id}");
        });
    }
}

#[gpui::test]
fn word_table_style_preview_and_popup_stay_compact(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    let cell = view.update(|_, cx| {
        editor.update(cx, |e, _| e.test_word_mut().unwrap().test_cell_center(0, 1))
    });
    view.simulate_click(cell, Modifiers::default());
    draw(&mut view);

    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let styles = &mut editor.test_word_mut().unwrap().session_mut().doc.styles;
            std::sync::Arc::make_mut(styles).styles.retain(|style| {
                style.kind != skaf_docs::doc::StyleKind::Table || style.id == "TableGrid"
            });
            cx.notify();
        });
    });

    for width in [1100., 390.] {
        view.simulate_resize(size(px(width), px(740.)));
        draw(&mut view);
        let trigger = view.debug_bounds("word-table-style").unwrap();
        let preview = view.debug_bounds("word-table-TableGrid").unwrap();
        assert_eq!(preview.left(), trigger.left());
        assert_eq!(preview.size, size(px(43.), px(34.)));
        click(&mut view, "word-table-style");
        let popup = view.debug_bounds("menu-panel").unwrap();
        assert_eq!(popup.left(), trigger.left());
        assert_eq!(popup.right(), trigger.right());

        view.simulate_mouse_move(popup.center(), None, Modifiers::default());
        draw(&mut view);
        let option = view.debug_bounds("menu-highlight").unwrap();
        let padding = option.left() - popup.left();
        assert!(padding > px(0.));
        assert_eq!(popup.right() - option.right(), padding);
        assert_eq!(option.top() - popup.top(), padding);
        assert_eq!(popup.bottom() - option.bottom(), padding);

        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds("menu-panel").is_none());
    }
}

#[gpui::test]
fn word_table_click_formats_the_active_cell_and_restores_the_previous_panel(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    let cell = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |e, _| e.test_word_mut().unwrap().test_cell_center(1, 2))
        })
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
    click(&mut view, "word-table-Right");
    click(&mut view, "word-table-Middle");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (path, r, c) = session.sel.drag.end.path.cell().unwrap();
        assert_eq!((r, c), (1, 2));
        let table = session.doc.table(StoryRef::Body, &path).unwrap();
        assert_eq!(table.props.style.as_deref(), Some("GridTable4AccentBlue"));
        let props = &table.rows[r].cells[c].props;
        assert_eq!(props.shading.unwrap().hex().to_uppercase(), "FFEBA9");
        assert_eq!(props.valign, Some(skaf_docs::doc::props::VAlign::Center));
        assert_eq!(
            skaf_docs::selection_para(session).align,
            skaf_docs::doc::props::Align::Right
        );
        assert!(table.rows[0].cells[0].props.shading.is_none());
        assert!(!table.props.borders.unwrap().seams[0].unwrap().is_visible());
    });
    click(&mut view, "word-table-insert");
    view.simulate_keystrokes("down down enter");
    draw(&mut view);
    assert_eq!(dimensions(&editor, &mut view), Some((3, 3)));
    click(&mut view, "word-table-appearance-tab");
    let outside = view.debug_bounds("word-paper").unwrap().center();
    view.simulate_click(outside, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-grid").is_some());
    assert!(view.debug_bounds("word-ruler-column-1").is_none());
    assert!(view.debug_bounds("word-table-tools").is_none());
    let position = cell(&mut view);
    view.simulate_click(position, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-format").is_some());
    click(&mut view, "word-panel-close");
    assert!(view.debug_bounds("word-table-format").is_none());
    assert!(view.debug_bounds("word-table-tools").is_some());
    let position = cell(&mut view);
    view.simulate_click(position, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-format").is_some());
}

#[gpui::test]
fn word_table_tab_indicator_reverses_and_respects_reduced_motion(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    choose_table_tool(&mut view, "Table Format");
    view.update(|_, cx| cx.set_reduce_motion(false));
    draw(&mut view);

    let pill_left = |view: &mut VisualTestContext| {
        let track = view.debug_bounds("word-table-properties-tabs").unwrap();
        view.update(|w, cx| {
            let track = track.scale(w.scale_factor());
            let fill = editor.read(cx).colors().bg;
            let mut paints = Vec::new();
            for path in &w.rendered_scene().paths {
                path.append_to(&mut paints, &mut Vec::new(), &mut Vec::new());
            }
            paints
                .iter()
                .find(|p| {
                    p.color.as_solid() == Some(fill.into())
                        && track.contains(&p.bounds.center())
                        && p.bounds.size.width > track.size.width / 3.
                        && p.bounds.size.width < track.size.width / 2.
                })
                .expect("selected tab pill inside the track")
                .bounds
                .left()
        })
    };
    let start = pill_left(&mut view);
    click(&mut view, "word-table-layout-tab");
    assert!(view.debug_bounds("word-table-layout").is_some());
    assert_eq!(pill_left(&mut view), start);
    view.executor().advance_clock(Duration::from_millis(45));
    draw(&mut view);
    let midway = pill_left(&mut view);
    assert!(midway > start);
    click(&mut view, "word-table-appearance-tab");
    assert!(view.debug_bounds("word-table-format").is_some());
    assert_eq!(pill_left(&mut view), midway);
    view.executor().advance_clock(Duration::from_millis(220));
    draw(&mut view);
    assert_eq!(pill_left(&mut view), start);

    view.update(|_, cx| cx.set_reduce_motion(true));
    click(&mut view, "word-table-layout-tab");
    assert!(pill_left(&mut view) > midway);
}

fn undo(editor: &gpui::Entity<Editor>, view: &mut VisualTestContext) {
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(view);
}

#[gpui::test]
fn word_table_move_and_resize_preview_cancel_and_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    // Drag each border at its midpoint, clear of intersections at any fit-page scale.
    click(&mut view, "word-table-cell-3-3");
    let mods = Modifiers::default();
    let current = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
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
                e.test_word_mut().unwrap().viewport_mut().set_zoom(zoom);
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
    let pos = view.update(|_, cx| {
        editor.update(cx, |e, _| e.test_word_mut().unwrap().test_cell_center(0, 1))
    });
    let mods = Modifiers::default();
    view.simulate_click(pos, mods);
    draw(&mut view);
    let current = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let (path, row, col) = session.sel.drag.end.path.cell().unwrap();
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
        view.update(|_, cx| {
            editor.update(cx, |e, _| e.test_word_mut().unwrap().test_cell_center(r, c))
        })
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
            .session()
            .cell_range()
            .unwrap();
        assert_eq!((cells.rows, cells.cols), ((0, 1), (0, 1)));
    });
    click(&mut view, "word-table-layout-tab");
    reveal_in_inspector(&mut view, "word-table-table.merge");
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
        let s = editor.read(cx).word().unwrap().session();
        assert!(s.cell_range().is_none());
        assert_eq!(s.sel.drag.end.off, 5);
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn word_table_cursor_follows_tool_switches_and_escape(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let selected = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.read(cx).paper_cursor.table_icon())
    };
    click(&mut view, "word-table-cell-3-2");
    assert_eq!(selected(&mut view), None);
    for (button, icon) in [
        ("Draw", "pencil"),
        ("Eraser", "eraser"),
        ("Border painter", "highlighter"),
    ] {
        choose_table_tool(&mut view, button);
        assert_eq!(selected(&mut view), Some(icon));
    }
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(selected(&mut view), None);
}

#[gpui::test]
fn word_table_painter_previews_the_selected_pen_on_both_axes(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-2-2");
    choose_table_tool(&mut view, "Table Format");
    for (id, keys) in [
        ("word-table-border-line", "up up up enter"),   // Double
        ("word-table-border-weight", "up up up enter"), // 3 pt
        ("word-table-pen-color", "up enter"),           // Purple
    ] {
        choose_menu_with_keys(&mut view, id, keys);
    }
    choose_table_tool(&mut view, "Border painter");
    let (center, next, scale, rev) = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.test_word_mut().unwrap();
            (
                tab.test_cell_center(0, 0),
                tab.test_cell_center(1, 1),
                tab.viewport().zoom_percent() / 75.,
                tab.session().rev(),
            )
        })
    });
    let mid = (center + next) * 0.5;
    let vertical = point(mid.x, center.y);
    let horizontal = point(center.x, mid.y);
    for hit in [vertical, horizontal] {
        view.simulate_mouse_move(hit, None, Modifiers::default());
        draw(&mut view);
        let hover = view.debug_bounds("word-table-pen-preview").unwrap();
        assert!((hover.center().x - hit.x).abs() <= px(1.));
        assert!((hover.center().y - hit.y).abs() <= px(1.));
        view.update(|w, cx| {
            assert_eq!(editor.read(cx).word().unwrap().session().rev(), rev);
            let mut paints = Vec::new();
            for path in &w.rendered_scene().paths {
                path.append_to(&mut paints, &mut Vec::new(), &mut Vec::new());
            }
            let ink = paints
                .iter()
                .find(|p| {
                    p.color.as_solid() == Some(gpui::rgb(0x6a43ad).into())
                        && p.bounds.contains(&hit.scale(w.scale_factor()))
                })
                .expect("purple hover stroke at the targeted edge");
            let extent = if hit == vertical {
                ink.bounds.size.width
            } else {
                ink.bounds.size.height
            };
            // Double spans 2.4 pen widths, including both outside half-strokes.
            assert!((extent.as_f32() - 2.4 * 3. * scale * w.scale_factor()).abs() < 0.1);
        });
    }
    view.simulate_mouse_move(center, None, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-pen-preview").is_none());
}

#[gpui::test]
fn word_table_painter_follows_the_drag_direction_at_intersections(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    choose_table_tool(&mut view, "Border painter");
    let [first, middle, last, lower] = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.test_word_mut().unwrap();
            [(0, 0), (0, 1), (0, 2), (1, 1)].map(|(row, col)| tab.test_cell_center(row, col))
        })
    });
    let first_divider = (first.x + middle.x) / 2.;
    let second_divider = (middle.x + last.x) / 2.;
    // Draw just inside the row so a perpendicular edge is closer at each crossing.
    let y = (middle.y + lower.y) / 2. + px(1.);
    let start = point(first_divider, y);
    let turn = point(second_divider, y);
    let mods = Modifiers::default();
    view.simulate_mouse_down(start, MouseButton::Left, mods);
    for position in [point(first.x, y), turn] {
        view.simulate_mouse_move(position, Some(MouseButton::Left), mods);
    }
    draw(&mut view);
    view.update(|w, _| {
        let mut backing = w
            .rendered_scene()
            .quads
            .iter()
            .filter(|q| q.background.as_solid() == Some(gpui::rgb(0xeaf1fc).into()))
            .peekable();
        assert!(backing.peek().is_some());
        assert!(backing.all(|q| q.bounds.size.width > q.bounds.size.height));
    });

    let end = point(second_divider, lower.y);
    view.simulate_mouse_move(end, Some(MouseButton::Left), mods);
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let table = doc.body.iter().find_map(|b| b.as_table()).unwrap();
        for row in &table.rows {
            assert!(row.cells[0].props.borders.unwrap_or_default().outer[1].is_none());
            assert!(row.cells[1].props.borders.unwrap_or_default().outer[3].is_none());
        }
        assert!(table.rows[0].cells[0].props.borders.unwrap().outer[2].is_some());
        assert!(table.rows[0].cells[1].props.borders.unwrap().outer[2].is_some());
        assert!(table.rows[1].cells[1].props.borders.unwrap().outer[1].is_some());
    });
}

#[gpui::test]
fn word_table_pens_drag_across_borders_and_undo_one_stroke(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-2-3");
    let (first, right, last) = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e.test_word_mut().unwrap();
            (
                tab.test_cell_center(0, 0),
                tab.test_cell_center(0, 1),
                tab.test_cell_center(2, 0),
            )
        })
    });
    let table = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session().doc;
            doc.body.iter().find_map(|b| b.as_table()).unwrap().clone()
        })
    };
    let original = table(&mut view);
    let x = (first.x + right.x) / 2.;
    let start = point(x, first.y);
    let end = point(x, last.y);
    let outside = view.debug_bounds("word-pages").unwrap().center();
    let mods = Modifiers::default();

    for tool in ["Border painter", "Eraser"] {
        choose_table_tool(&mut view, tool);
        view.simulate_mouse_down(first, MouseButton::Left, mods);
        view.simulate_mouse_move(start, Some(MouseButton::Left), mods);
        view.simulate_mouse_move(end, Some(MouseButton::Left), mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-table-stroke-edge").is_some());
        assert_eq!(table(&mut view), original);

        view.simulate_mouse_up(outside, MouseButton::Left, mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-table-stroke-edge").is_none());
        for row in &table(&mut view).rows {
            if tool == "Eraser" {
                assert_eq!(row.cells.len(), 1);
            } else {
                assert!(row.cells[0].props.borders.unwrap().outer[1].is_some());
                assert!(row.cells[1].props.borders.unwrap().outer[3].is_some());
            }
        }
        view.simulate_mouse_move(first, None, mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-table-stroke-edge").is_none());
        undo(&editor, &mut view);
        assert_eq!(table(&mut view), original);

        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, Some(MouseButton::Left), mods);
        view.simulate_keystrokes("escape");
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert!(view.debug_bounds("word-table-stroke-edge").is_none());
        assert_eq!(table(&mut view), original);
    }
}

#[gpui::test]
fn word_table_gridlines_paint_and_erase_on_the_page(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    choose_table_tool(&mut view, "View gridlines");
    assert!(view.debug_bounds("word-table-gridline").is_some());
    let pos = view.debug_bounds("word-table-column-1").unwrap();
    let hit = point(pos.center().x, pos.top() + pos.size.height * 0.25);
    for tool in ["Border painter", "Eraser"] {
        choose_table_tool(&mut view, tool);
        view.simulate_mouse_move(hit, None, Modifiers::default());
        draw(&mut view);
        assert!(view.debug_bounds("word-table-pen-preview").is_some());
        view.simulate_click(hit, Modifiers::default());
        draw(&mut view);
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds("word-table-pen-preview").is_none());
        if tool == "Eraser" {
            assert_eq!(dimensions(&editor, &mut view), Some((2, 2)));
        } else {
            view.update(|_, cx| {
                let s = editor.read(cx).word().unwrap().session();
                let t = s.doc.body.iter().find_map(|b| b.as_table()).unwrap();
                assert!(t.rows[0].cells[0].props.borders.unwrap().outer[1].is_some());
            });
        }
        undo(&editor, &mut view);
        assert_eq!(dimensions(&editor, &mut view), Some((3, 2)));
    }
}

#[gpui::test]
fn word_table_sections_preserve_state_and_follow_cell_selection(cx: &mut TestAppContext) {
    let (_, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    choose_table_tool(&mut view, "Table Format");
    assert!(
        view.debug_bounds("word-table-section-Table borders")
            .is_some()
    );
    assert!(view.debug_bounds("bandedRows").is_none());
    click(&mut view, "word-table-section-Style options");
    assert!(view.debug_bounds("bandedRows").is_some());
    click(&mut view, "word-table-Yellow");
    click(&mut view, "word-table-section-Table style");
    assert!(view.debug_bounds("word-table-style").is_none());
    click(&mut view, "word-table-layout-tab");
    click(&mut view, "word-table-section-Cell size");
    choose_menu_with_keys(&mut view, "word-table-select", "down down enter");
    click(&mut view, "word-table-appearance-tab");
    assert!(view.debug_bounds("bandedRows").is_some());
    assert!(view.debug_bounds("word-table-style").is_none());
    assert!(
        view.debug_bounds("word-table-section-Cell borders")
            .is_some()
    );
    assert!(view.debug_bounds("word-table-fill-mixed").is_some());
    click(&mut view, "word-table-Blue");
    assert!(view.debug_bounds("word-table-fill").is_some());
    click(&mut view, "word-table-layout-tab");
    assert!(view.debug_bounds("word-table-measure-0").is_none());
}

#[gpui::test]
fn word_table_layout_selects_cells_from_quick_actions(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    choose_table_tool(&mut view, "Table Format");
    click(&mut view, "word-table-layout-tab");
    let select = view.debug_bounds("word-table-select").unwrap();
    let insert = view.debug_bounds("word-table-insert").unwrap();
    assert_eq!(select.left(), insert.left());
    assert!(select.bottom() <= insert.top());
    click(&mut view, "word-table-section-Quick actions");
    assert!(view.debug_bounds("word-table-select").is_none());
    click(&mut view, "word-table-section-Quick actions");

    for (option, keys, count) in [
        ("Column", "down down down enter", 2),
        ("Cell", "down enter", 1),
        ("Row", "down down enter", 3),
        ("Table", "down down down down enter", 6),
    ] {
        choose_menu_with_keys(&mut view, "word-table-select", keys);
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            assert!(session.cell_range().is_some());
            assert_eq!(skaf_docs::selected_cells(session).len(), count, "{option}");
        });
    }
}

#[gpui::test]
fn word_table_layout_discloses_split_and_data_controls(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    view.simulate_resize(size(px(1100.), px(1200.)));
    draw(&mut view);
    choose_table_tool(&mut view, "Table Format");
    click(&mut view, "word-table-layout-tab");
    let header = view.debug_bounds("word-table-section-Transform").unwrap();
    for id in [
        "word-table-section-Cell alignment",
        "word-table-section-Advanced",
        "word-table-section-Data",
    ] {
        assert_eq!(view.debug_bounds(id).unwrap().size.width, header.size.width);
    }
    assert!(view.debug_bounds("word-table-split-options").is_none());
    assert!(view.debug_bounds("word-table-formula-insert").is_none());
    click(&mut view, "word-table-section-Cell size");
    assert!(view.debug_bounds("word-table-measure-0").is_none());
    click(&mut view, "word-table-section-Cell size");
    assert!(view.debug_bounds("word-table-measure-0").is_some());
    click(&mut view, "word-table-split");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-table-split-options").is_some());
    click(&mut view, "word-table-split-cancel");
    assert!(view.debug_bounds("word-table-split-options").is_none());
    assert_eq!(dimensions(&editor, &mut view), Some((3, 2)));
    click(&mut view, "word-table-split");
    view.simulate_keystrokes("down enter");
    draw(&mut view);
    click(&mut view, "word-table-split-cells");
    assert!(view.debug_bounds("word-table-split-options").is_none());
    assert_eq!(dimensions(&editor, &mut view), Some((4, 2)));
    undo(&editor, &mut view);
    assert_eq!(dimensions(&editor, &mut view), Some((3, 2)));
    click(&mut view, "word-table-section-Data");
    assert!(view.debug_bounds("word-table-formula-insert").is_some());
}

#[gpui::test]
fn word_table_layout_applies_measurements_in_document_or_explicit_units(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-table-cell-3-2");
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            e.test_word_mut()
                .unwrap()
                .session_mut()
                .run("file.options", &serde_json::json!({"units":"centimeters"}))
                .unwrap();
        })
    });
    view.simulate_resize(size(px(1200.), px(1720.)));
    draw(&mut view);
    choose_table_tool(&mut view, "Table Format");
    click(&mut view, "word-table-layout-tab");
    assert!(view.debug_bounds("word-table-measure-8").is_none());
    click(&mut view, "word-table-section-Advanced");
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
        let s = editor.read(cx).word().unwrap().session();
        let (path, r, c) = s.sel.drag.end.path.cell().unwrap();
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
        let s = editor.read(cx).word().unwrap().session();
        let (path, r, c) = s.sel.drag.end.path.cell().unwrap();
        let table = s.doc.table(StoryRef::Body, &path).unwrap();
        assert!((table.rows[r].props.height.unwrap() - 36.).abs() < 0.001);
        assert_ne!(table.grid[c], 144.);
    });
}
