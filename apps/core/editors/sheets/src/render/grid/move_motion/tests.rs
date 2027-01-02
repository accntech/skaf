use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AppContext as _, HeadlessAppContext, Hsla, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px, rgb, size,
};
use skaf_sheets_engine::{CellValue, WorkbookSession};

use super::{CellRange, InsertAxis, SheetMove};
use crate::{OfficeView, PreparedOffice, RedoOffice, Root, UndoOffice};

#[test]
fn movement_bands_match_shift_drag_with_overlapping_and_disjoint_lanes() {
    for axis in [InsertAxis::Down, InsertAxis::Right] {
        let range = |first, lane, last, last_lane| {
            CellRange::new(
                axis.coordinates((first, lane)),
                axis.coordinates((last, last_lane)),
            )
        };
        let source = range(3, 2, 4, 3);
        for destination in [range(0, 2, 1, 3), range(7, 1, 8, 2), range(1, 6, 2, 7)] {
            let edit = SheetMove {
                sheet: 0,
                source,
                destination,
                insert: Some(axis),
            };
            let bands = edit.translations();
            for row in 0..12 {
                for column in 0..12 {
                    let original = (row, column);
                    let translate = |from: CellRange, to: CellRange| {
                        (
                            to.first.0 + row - from.first.0,
                            to.first.1 + column - from.first.1,
                        )
                    };
                    let actual: Vec<_> = bands
                        .iter()
                        .filter(|(from, _)| from.contains(original))
                        .map(|&(from, to)| translate(from, to))
                        .collect();
                    let expected = if source.contains(original) {
                        translate(source, destination)
                    } else {
                        axis.shifted_cell(source, destination, false, original)
                    };
                    if expected == original {
                        assert!(actual.is_empty());
                    } else {
                        assert_eq!(actual, [expected]);
                    }
                }
            }
        }
    }
}

#[test]
fn dragging_cells_and_axis_selections_animates_the_move_and_history() -> anyhow::Result<()> {
    let capture = std::env::var_os("SKAF_SHEETS_MOVE_CAPTURE").map(PathBuf::from);
    if let Some(dir) = &capture {
        std::fs::create_dir_all(dir)?;
    }
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("Project plan.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, column, value) in [
        (0, 0, "Phase"),
        (0, 1, "Owner"),
        (0, 2, "Status"),
        (0, 3, "Due"),
        (1, 0, "Plan"),
        (1, 1, "Amira"),
        (1, 2, "Ready"),
        (1, 3, "Mon"),
        (2, 0, "Design"),
        (2, 1, "Mina"),
        (2, 2, "Active"),
        (3, 0, "Review"),
        (3, 1, "Leah"),
        (3, 2, "Pending"),
    ] {
        book.edit_cell(0, row, column, CellValue::Text(value))?;
    }
    book.format_cells(0, (0, 0), (0, 3), |style| style.fill = Some(0xd9ede3))?;
    book.format_cells(0, (1, 1), (1, 1), |style| style.fill = Some(0xffedc2))?;
    std::fs::write(&path, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(path)?;
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if capture.is_some() {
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
    let item = |app: &mut HeadlessAppContext, (row, column)| {
        app.update(|cx| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .grid_cell(0, row, column)
                .unwrap()
                .map(|cell| cell.text)
        })
    };
    let selector = "sheet-transfer-moving-selection";
    let horizontal_gridlines = |app: &mut HeadlessAppContext| {
        app.update_window(window, |_, w, _| {
            let sample = 620. * w.scale_factor();
            let color = Hsla::from(rgb(0xd4d4d4));
            w.painted_quads()
                .into_iter()
                .filter(|quad| {
                    quad.background.as_solid() == Some(color)
                        && quad.bounds.size.width.0 > quad.bounds.size.height.0 * 10.
                        && quad.bounds.left().0 <= sample
                        && sample < quad.bounds.right().0
                        && quad.content_mask.bounds.left().0 <= sample
                        && sample < quad.content_mask.bounds.right().0
                })
                .map(|quad| quad.bounds.top().0.round() as i32)
                .collect::<BTreeSet<_>>()
        })
    };
    let playback = |app: &mut HeadlessAppContext,
                    visual: &mut VisualTestContext,
                    name: &str,
                    redo|
     -> anyhow::Result<()> {
        let initial = visual.debug_bounds(selector).unwrap().origin;
        let mut row_separators = Vec::new();
        for i in 0..=12 {
            if name.ends_with("row") {
                row_separators.push(horizontal_gridlines(app)?);
            }
            if let Some(dir) = &capture {
                app.capture_screenshot(window)?
                    .save(dir.join(format!("{name}-{i:02}.png")))?;
            }
            if i == 4 {
                let later = visual.debug_bounds(selector).unwrap().origin;
                assert_ne!(later, initial);
                if name.ends_with("row") {
                    assert_eq!(later.x, initial.x);
                    assert_eq!(later.y > initial.y, redo);
                } else {
                    assert_eq!(later.x > initial.x, redo);
                    if name.ends_with("column") {
                        assert_eq!(later.y, initial.y);
                    }
                }
            }
            app.advance_clock(Duration::from_nanos(16_666_667));
            draw(app)?;
        }
        if name.ends_with("row") {
            let settled = horizontal_gridlines(app)?;
            assert!(!settled.is_empty());
            for (frame, separators) in row_separators.into_iter().enumerate() {
                assert_eq!(separators, settled, "{name} frame {frame}");
            }
        }
        assert!(visual.debug_bounds(selector).is_none());
        Ok(())
    };

    draw(&mut app)?;
    let cases = [
        ("cell", "sheet-cell-B2", "sheet-cell-D5", (4, 3)),
        ("row", "sheet-row-header-1", "sheet-cell-B5", (3, 1)),
        ("column", "sheet-col-header-1", "sheet-cell-E2", (1, 3)),
    ];
    for (name, selection, target, destination) in cases {
        let select = visual.debug_bounds(selection).unwrap().center();
        visual.simulate_click(select, Modifiers::default());
        draw(&mut app)?;
        let b2 = visual.debug_bounds("sheet-cell-B2").unwrap();
        let start = if name == "column" {
            point(b2.left() + px(1.), b2.center().y)
        } else {
            point(b2.center().x, b2.top() + px(1.))
        };
        let end = visual.debug_bounds(target).unwrap().center();
        let modifiers = Modifiers {
            shift: name != "cell",
            ..Default::default()
        };
        visual.simulate_mouse_down(start, MouseButton::Left, modifiers);
        visual.simulate_mouse_move(end, MouseButton::Left, modifiers);
        visual.simulate_mouse_up(end, MouseButton::Left, modifiers);
        draw(&mut app)?;
        assert_eq!(
            item(&mut app, destination).as_deref(),
            Some("Amira"),
            "{name}"
        );
        if name != "cell" {
            assert!(
                visual
                    .debug_bounds("sheet-transfer-moving-neighbors")
                    .is_some()
            );
            assert_eq!(
                item(&mut app, (1, 1)).as_deref(),
                Some(if name == "row" { "Mina" } else { "Ready" })
            );
        }
        assert_eq!(visual.debug_bounds("sheet-cell-B2"), Some(b2));
        playback(&mut app, &mut visual, &format!("move-{name}"), true)?;
        visual.dispatch_action(UndoOffice);
        draw(&mut app)?;
        assert_eq!(item(&mut app, (1, 1)).as_deref(), Some("Amira"));
        playback(&mut app, &mut visual, &format!("undo-{name}"), false)?;
        visual.dispatch_action(RedoOffice);
        draw(&mut app)?;
        assert_eq!(item(&mut app, destination).as_deref(), Some("Amira"));
        playback(&mut app, &mut visual, &format!("redo-{name}"), true)?;
        app.update(|cx| cx.set_reduce_motion(true));
        visual.dispatch_action(UndoOffice);
        draw(&mut app)?;
        assert!(visual.debug_bounds(selector).is_none());
        app.update(|cx| cx.set_reduce_motion(false));
    }
    Ok(())
}
