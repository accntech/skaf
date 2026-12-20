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
    click(&mut view, "word-table-Middle");
    click(&mut view, "word-table-outside");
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
    let outside = view.debug_bounds("word-paper").unwrap().center();
    view.simulate_click(outside, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-table-grid").is_some());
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
