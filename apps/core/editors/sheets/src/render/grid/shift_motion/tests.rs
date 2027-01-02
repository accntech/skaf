use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{AppContext as _, HeadlessAppContext, TestAppContext, VisualTestContext, px, size};
use skaf_sheets_engine::{CellValue, WorkbookSession};

use super::{CellRange, InsertAxis};
use crate::{
    OfficeView, PreparedOffice, RedoOffice, Root, UndoOffice,
    document::{GRID_COLUMNS, GRID_ROWS},
};

#[test]
fn structural_edits_animate_visible_cells_and_respect_reduced_motion() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEETS_SHIFT_MOTION_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("Project plan.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, entry) in [
        ["Phase", "Owner", "Status", "Due"],
        ["Plan", "Amira", "Ready", "Mon"],
        ["Design", "Daniel", "Active", "Tue"],
        ["Build", "Mina", "Pending", "Wed"],
        ["Review", "Leah", "Pending", "Thu"],
    ]
    .into_iter()
    .enumerate()
    {
        for (column, value) in entry.into_iter().enumerate() {
            book.edit_cell(0, row as u32, column as u32, CellValue::Text(value))?;
        }
    }
    book.format_cells(0, (0, 0), (0, 3), |style| style.fill = Some(0xd9ede3))?;
    book.format_cells(0, (1, 1), (3, 1), |style| style.fill = Some(0xffedc2))?;
    let group_member = book.add_sheet()?;
    book.edit_cell(group_member, 1, 1, CellValue::Text("Grouped"))?;
    book.edit_cell(group_member, 1, 2, CellValue::Text("Neighbor"))?;
    let unrelated_sheet = book.add_sheet()?;
    std::fs::write(&path, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(path)?;

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    app.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut editor = None;
    let window = app
        .open_window(size(px(760.), px(370.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_inspector = false;
                view.show_navigation = false;
                view
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut selectors = TestAppContext::single();
    selectors.app = app.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selectors);

    let draw = |app: &mut HeadlessAppContext| -> anyhow::Result<()> {
        app.run_until_parked();
        app.update_window(window, |_, w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        })?;
        Ok(())
    };
    let apply = |app: &mut HeadlessAppContext, range, axis, insert| -> anyhow::Result<()> {
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.shift_cells(range, axis, insert, w, cx));
        })?;
        draw(app)
    };
    let step_history = |app: &mut HeadlessAppContext, visual: &mut VisualTestContext, redo| {
        if redo {
            visual.dispatch_action(RedoOffice);
        } else {
            visual.dispatch_action(UndoOffice);
        }
        draw(app)
    };
    let offset = |app: &mut HeadlessAppContext, visual: &mut VisualTestContext, axis| {
        let origin = app.update(|cx| editor.read(cx).sheets.grid.scroll.bounds.get().origin);
        let moved = visual
            .debug_bounds("sheet-structure-moving-cells")
            .unwrap()
            .origin
            - origin;
        match axis {
            InsertAxis::Down => moved.y,
            InsertAxis::Right => moved.x,
        }
    };
    let item = |app: &mut HeadlessAppContext, sheet, (row, column)| {
        app.update(|cx| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .grid_cell(sheet, row, column)
                .unwrap()
                .map(|cell| cell.text)
        })
    };
    let step = Duration::from_nanos(16_666_667);
    draw(&mut app)?;

    let cases = [
        (
            "cell",
            CellRange::new((1, 1), (1, 1)),
            InsertAxis::Right,
            (1, 2),
            (0., 0.),
        ),
        (
            "row",
            CellRange::new((1, 0), (1, GRID_COLUMNS - 1)),
            InsertAxis::Down,
            (2, 1),
            (48., 0.),
        ),
        (
            "column",
            CellRange::new((0, 1), (GRID_ROWS - 1, 1)),
            InsertAxis::Right,
            (1, 2),
            (0., 12.),
        ),
    ];
    for (kind, range, direction, destination, viewport_offset) in cases {
        app.update_window(window, |_, _, cx| {
            editor.update(cx, |view, cx| {
                view.sheets.grid.restore_offset(viewport_offset);
                cx.notify();
            });
        })?;
        draw(&mut app)?;
        let hit = visual.debug_bounds("sheet-cell-B2").unwrap();
        for insert in [true, false] {
            let action = if insert { "insert" } else { "delete" };
            apply(&mut app, range, direction, insert)?;
            for (prefix, redo) in [("", None), ("undo-", Some(false)), ("redo-", Some(true))] {
                if let Some(redo) = redo {
                    step_history(&mut app, &mut visual, redo)?;
                }
                let inserting = insert == redo.unwrap_or(true);
                let expected_cell = if inserting { destination } else { (1, 1) };
                assert_eq!(item(&mut app, 0, expected_cell).as_deref(), Some("Amira"));
                assert_eq!(visual.debug_bounds("sheet-cell-B2"), Some(hit));
                assert_eq!(
                    app.update(|cx| editor.read(cx).sheets.grid.offset()),
                    viewport_offset
                );

                let start = offset(&mut app, &mut visual, direction);
                assert!(
                    if inserting {
                        start < px(0.)
                    } else {
                        start > px(0.)
                    },
                    "{prefix}{action} {kind}"
                );
                for frame in 0..=12 {
                    if let Some(output) = &output {
                        app.capture_screenshot(window)?
                            .save(output.join(format!("{prefix}{action}-{kind}-{frame:02}.png")))?;
                    }
                    if frame == 4 {
                        let middle = offset(&mut app, &mut visual, direction).abs();
                        assert!(middle < start.abs() && middle > px(0.));
                    }
                    app.advance_clock(step);
                    draw(&mut app)?;
                }
                assert!(
                    visual
                        .debug_bounds("sheet-structure-moving-cells")
                        .is_none()
                );
            }
        }
    }

    app.update(|cx| cx.set_reduce_motion(true));
    apply(&mut app, cases[0].1, cases[0].2, true)?;
    assert!(
        visual
            .debug_bounds("sheet-structure-moving-cells")
            .is_none()
    );
    assert_eq!(item(&mut app, 0, (1, 2)).as_deref(), Some("Amira"));
    step_history(&mut app, &mut visual, false)?;
    assert!(
        visual
            .debug_bounds("sheet-structure-moving-cells")
            .is_none()
    );
    assert_eq!(item(&mut app, 0, (1, 1)).as_deref(), Some("Amira"));
    step_history(&mut app, &mut visual, true)?;
    assert!(
        visual
            .debug_bounds("sheet-structure-moving-cells")
            .is_none()
    );
    assert_eq!(item(&mut app, 0, (1, 2)).as_deref(), Some("Amira"));

    app.update(|cx| {
        cx.set_reduce_motion(false);
        editor.update(cx, |view, cx| {
            view.sheets.worksheet_group = Some(0..=group_member);
            cx.notify();
        });
    });
    apply(&mut app, cases[0].1, cases[0].2, true)?;
    let switch_sheet = |app: &mut HeadlessAppContext, sheet| -> anyhow::Result<()> {
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.select_tab(sheet, w, cx);
                view.sheets.grid.focus(w, cx);
            });
        })?;
        draw(app)
    };
    switch_sheet(&mut app, unrelated_sheet)?;
    step_history(&mut app, &mut visual, false)?;
    assert!(
        visual
            .debug_bounds("sheet-structure-moving-cells")
            .is_none()
    );
    assert_eq!(
        item(&mut app, group_member, (1, 1)).as_deref(),
        Some("Grouped")
    );

    switch_sheet(&mut app, group_member)?;
    step_history(&mut app, &mut visual, true)?;
    assert!(offset(&mut app, &mut visual, InsertAxis::Right) < px(0.));
    assert_eq!(
        item(&mut app, group_member, (1, 2)).as_deref(),
        Some("Grouped")
    );

    let occupied = CellRange::new((1, 2), (1, 2));
    apply(&mut app, occupied, InsertAxis::Right, false)?;
    assert_eq!(
        item(&mut app, group_member, (1, 2)).as_deref(),
        Some("Neighbor")
    );
    step_history(&mut app, &mut visual, false)?;
    assert!(offset(&mut app, &mut visual, InsertAxis::Right) < px(0.));
    assert_eq!(
        item(&mut app, group_member, (1, 2)).as_deref(),
        Some("Grouped")
    );
    assert_eq!(
        item(&mut app, group_member, (1, 3)).as_deref(),
        Some("Neighbor")
    );
    Ok(())
}
