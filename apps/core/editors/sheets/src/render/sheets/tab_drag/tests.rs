use std::{io::Write as _, path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AnyWindowHandle, AppContext as _, CursorStyle, HeadlessAppContext, Modifiers, MouseButton,
    TestAppContext, VisualTestContext, point, px, size,
};
use serde_json::json;
use skaf_sheets_engine::{CellValue, WorkbookSession};

use crate::{OfficeView, PreparedOffice, Root, Target};

#[test]
fn worksheet_tab_drag_reorders_and_preserves_selection() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_TAB_DRAG_CAPTURE").map(PathBuf::from);
    if let Some(path) = &output {
        std::fs::create_dir_all(path)?;
    }
    let fixture = tempfile::tempdir()?;
    let source = fixture.path().join("Workbook.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (sheet, title) in ["Income", "Expenses", "Summary", "Notes", "Archive"]
        .into_iter()
        .enumerate()
    {
        if sheet > 0 {
            book.add_sheet()?;
        }
        book.set_cell(sheet, 0, 0, CellValue::Text(title))?;
    }
    std::fs::write(&source, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(source)?;

    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    cx.update(|cx| {
        ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(720.), px(390.)), |w, cx| {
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
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &selector_app);
    let mut cursor_trace = output
        .as_ref()
        .map(|output| std::fs::File::create(output.join("cursor.jsonl")))
        .transpose()?;
    let mut index = 0;
    let mut frame = |cx: &mut HeadlessAppContext| -> anyhow::Result<()> {
        cx.advance_clock(Duration::from_nanos(16_666_667));
        cx.update_window(window, |_, w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        })?;
        cx.run_until_parked();
        if let Some(output) = &output {
            cx.capture_screenshot(window)?
                .save(output.join(format!("frame-{index:03}.png")))?;
        }
        if let Some(trace) = &mut cursor_trace {
            let position = cx.update_window(window, |_, w, _| w.mouse_position())?;
            let cursor = cx.update(|cx| {
                cx.active_drag_cursor_style().map_or_else(
                    || cx.debug_state()["windows"][0]["cursor_style"].clone(),
                    |cursor| json!(cursor),
                )
            });
            writeln!(
                trace,
                "{}",
                json!([f32::from(position.x), f32::from(position.y), cursor])
            )?;
        }
        index += 1;
        Ok(())
    };
    cx.run_until_parked();
    frame(&mut cx)?;
    let modifiers = Modifiers::default();
    let selected_tab = view.debug_bounds("worksheet-tab-1").unwrap().center();
    view.simulate_click(selected_tab, modifiers);
    frame(&mut cx)?;
    let first_cell = view.debug_bounds("sheet-cell-A1").unwrap();
    let headers = view.debug_bounds("sheet-column-headers").unwrap();
    let resize = point(first_cell.right(), headers.center().y);
    let wider = resize + point(px(32.), px(0.));
    view.simulate_mouse_down(resize, MouseButton::Left, modifiers);
    view.simulate_mouse_move(wider, MouseButton::Left, modifiers);
    view.simulate_mouse_up(wider, MouseButton::Left, modifiers);
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            assert_eq!(view.index, 1);
            view.select(Target::Cell(1, 2, 3), w, cx);
        });
    })?;
    for _ in 0..12 {
        frame(&mut cx)?;
    }
    let width = view.debug_bounds("sheet-cell-A1").unwrap().size.width;
    assert!(width > first_cell.size.width);
    let start = view.debug_bounds("worksheet-tab-0").unwrap().center();
    let target = view.debug_bounds("worksheet-tab-3").unwrap();
    let finish = point(target.right() - px(5.), start.y);
    view.simulate_mouse_move(start, None, modifiers);
    frame(&mut cx)?;
    cx.update(|cx| {
        assert_eq!(
            cx.debug_state()["windows"][0]["cursor_style"],
            json!(CursorStyle::Arrow)
        );
    });
    view.simulate_mouse_down(start, MouseButton::Left, modifiers);
    frame(&mut cx)?;
    cx.update(|cx| {
        assert_eq!(cx.active_drag_cursor_style(), None);
        assert_eq!(
            cx.debug_state()["windows"][0]["cursor_style"],
            json!(CursorStyle::Arrow)
        );
    });
    for step in 1..=18 {
        let pointer = start + (finish - start) * (step as f32 / 18.);
        view.simulate_mouse_move(pointer, MouseButton::Left, modifiers);
        if step == 1 {
            cx.update(|cx| {
                assert_eq!(cx.active_drag_cursor_style(), Some(CursorStyle::ClosedHand))
            });
        }
        frame(&mut cx)?;
    }
    assert!(view.debug_bounds("worksheet-tab-drag-preview").is_some());
    cx.update(|cx| {
        let editor = editor.read(cx);
        assert!(editor.sheets.tab_drag.is_dragging(0));
        assert_eq!(
            editor.workbook_session().unwrap().sheet_names()[0],
            "Sheet1"
        );
        assert!(!editor.history.dirty());
    });
    for _ in 0..8 {
        frame(&mut cx)?;
    }
    view.simulate_mouse_up(finish, MouseButton::Left, modifiers);
    cx.update(|cx| {
        assert_eq!(cx.active_drag_cursor_style(), None);
        let editor = editor.read(cx);
        assert!(editor.sheets.tab_drag.settle().is_some());
        assert!(editor.sheets.tab_drag.pickup().is_none());
        assert!(editor.history.dirty());
        assert_eq!(editor.selection, Some(Target::Cell(0, 2, 3)));
        assert_eq!(
            editor.workbook_session().unwrap().sheet_names(),
            ["Sheet2", "Sheet3", "Sheet4", "Sheet1", "Sheet5"]
        );
    });
    for _ in 0..26 {
        frame(&mut cx)?;
    }
    assert_eq!(
        view.debug_bounds("sheet-cell-A1").unwrap().size.width,
        width
    );
    cx.update(|cx| assert!(editor.read(cx).sheets.tab_drag.settle().is_none()));
    let dropped = view.debug_bounds("worksheet-tab-3").unwrap().center();
    let outside = point(dropped.x, dropped.y - px(45.));
    view.simulate_mouse_down(dropped, MouseButton::Left, modifiers);
    view.simulate_mouse_move(outside, MouseButton::Left, modifiers);
    frame(&mut cx)?;
    cx.update(|cx| {
        assert_eq!(
            cx.active_drag_cursor_style(),
            Some(CursorStyle::OperationNotAllowed)
        )
    });
    view.simulate_mouse_move(dropped, MouseButton::Left, modifiers);
    cx.update(|cx| assert_eq!(cx.active_drag_cursor_style(), Some(CursorStyle::ClosedHand)));
    view.simulate_mouse_move(outside, MouseButton::Left, modifiers);
    frame(&mut cx)?;
    view.simulate_mouse_up(outside, MouseButton::Left, modifiers);
    frame(&mut cx)?;
    cx.update(|cx| assert_eq!(cx.active_drag_cursor_style(), None));
    assert!(view.debug_bounds("worksheet-tab-drag-preview").is_none());

    view.simulate_mouse_down(dropped, MouseButton::Left, modifiers);
    view.simulate_mouse_move(
        dropped - point(px(60.), px(0.)),
        MouseButton::Left,
        modifiers,
    );
    frame(&mut cx)?;
    view.simulate_keystrokes("escape");
    cx.update(|cx| assert_eq!(cx.active_drag_cursor_style(), None));
    view.simulate_mouse_up(dropped, MouseButton::Left, modifiers);
    frame(&mut cx)?;
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            assert!(view.sheets.tab_drag.pickup().is_none());
            assert_eq!(view.workbook_session().unwrap().sheet_names()[3], "Sheet1");
            view.step_history(false, w, cx);
        });
    })?;
    frame(&mut cx)?;
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            assert_eq!(view.workbook_session().unwrap().sheet_names()[0], "Sheet1");
            assert_eq!(view.selection, Some(Target::Cell(1, 2, 3)));
            view.step_history(true, w, cx);
        });
    })?;
    frame(&mut cx)?;
    cx.update(|cx| {
        let editor = editor.read(cx);
        assert_eq!(
            editor.workbook_session().unwrap().sheet_names()[3],
            "Sheet1"
        );
        assert_eq!(editor.selection, Some(Target::Cell(0, 2, 3)));
    });

    cx.update_window(window, |_, w, cx| {
        cx.set_reduce_motion(true);
        editor.update(cx, |view, cx| {
            for _ in 0..12 {
                view.add_sheet(w, cx);
            }
            view.select_sheet(0, w, cx);
        });
    })?;
    frame(&mut cx)?;
    let start = view.debug_bounds("worksheet-tab-0").unwrap().center();
    let viewport = view.debug_bounds("sheets-tab-scroll").unwrap();
    let edge = point(viewport.right() - px(2.), start.y);
    view.simulate_mouse_down(start, MouseButton::Left, modifiers);
    view.simulate_mouse_move(edge, MouseButton::Left, modifiers);
    for _ in 0..12 {
        frame(&mut cx)?;
    }
    cx.update(|cx| assert!(editor.read(cx).sheets.tabs.offset().x < px(-40.)));
    view.simulate_mouse_up(edge, MouseButton::Left, modifiers);
    frame(&mut cx)?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert!(view.sheets.tab_drag.settle().is_none());
        assert!(view.index > 0);
        assert_eq!(
            view.workbook_session().unwrap().sheet_names()[view.index],
            "Sheet2"
        );
    });
    Ok(())
}
