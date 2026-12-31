use std::{path::PathBuf, sync::Arc};

use gpui::{
    AnyWindowHandle, AppContext as _, ClipboardItem, HeadlessAppContext, Keystroke, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, TestAppContext, VisualTestContext,
    point, px, size,
};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{CellKind, CellValue, WorkbookSession};

use super::{GridAxis, SheetResize};
use crate::{OfficeView, PreparedOffice, Root, Target};

fn render(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> anyhow::Result<()> {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    Ok(())
}

fn click(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    x: f32,
    y: f32,
) -> anyhow::Result<()> {
    cx.update_window(window, |_, w, cx| {
        let position = point(px(x), px(y));
        let modifiers = Modifiers::default();
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                modifiers,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                modifiers,
                button: MouseButton::Left,
                click_count: 1,
            }),
            cx,
        );
    })?;
    render(cx, window)
}

fn click_selector(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    selectors: &mut VisualTestContext,
    selector: &'static str,
) -> anyhow::Result<()> {
    let center = selectors
        .debug_bounds(selector)
        .ok_or_else(|| anyhow::anyhow!("Missing {selector}"))?
        .center();
    click(cx, window, center.x.into(), center.y.into())
}

fn key(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    keys: &'static str,
) -> anyhow::Result<()> {
    cx.update_window(window, |_, w, cx| {
        let mut key = Keystroke::parse(keys).unwrap();
        if keys.len() == 1 {
            key.key_char = Some(keys.to_owned());
        }
        w.dispatch_keystroke(key, cx);
    })?;
    render(cx, window)
}

fn capture_dialog_motion(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    output: &std::path::Path,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(output)?;
    cx.update(|cx| cx.set_reduce_motion(false));
    let mut index = 0;
    let mut frame = |cx: &mut HeadlessAppContext| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| w.simulate_next_frame(cx))?;
        render(cx, window)?;
        cx.capture_screenshot(window)?
            .save(output.join(format!("motion-{index:03}.png")))?;
        cx.advance_clock(std::time::Duration::from_nanos(16_666_667));
        index += 1;
        Ok(())
    };
    for _ in 0..8 {
        frame(cx)?;
    }
    key(cx, window, "ctrl-1")?;
    assert!(cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))?);
    for _ in 0..36 {
        frame(cx)?;
    }
    key(cx, window, "escape")?;
    for _ in 0..24 {
        frame(cx)?;
    }
    assert!(!cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))?);
    Ok(())
}

#[test]
fn column_header_formatting_applies_to_the_whole_column_and_undoes() -> anyhow::Result<()> {
    use skaf_sheets_engine::{BorderStyle, CellMerge};

    let output = std::env::var_os("SKAF_SHEETS_COLUMN_FORMAT_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let fixture = tempfile::tempdir()?;
    let source = fixture.path().join("Column formatting.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    book.edit_cell(0, 0, 2, CellValue::Text("Rates"))?;
    book.merge_and_center(0, CellMerge { first_row: 0, first_col: 2, last_row: 0, last_col: 3 })?;
    for (row, column, value) in [(1, 3, 0.25), (2, 3, 0.5), (1, 4, 0.75)] {
        book.edit_cell(0, row, column, CellValue::Number(value))?;
    }
    std::fs::write(&source, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(source)?;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() { gpui_platform::current_headless_renderer } else { || Ok(None) },
    );
    cx.update(|cx| {
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1440.), px(620.)), |w, cx| {
        let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
        editor = Some(view.clone());
        cx.new(|cx| Root::new(view, w, cx))
    })?.into();
    let editor = editor.unwrap();
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut selectors = VisualTestContext::from_window(window, &selector_app);
    let capture = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join(name))?;
        }
        Ok(())
    };
    render(&mut cx, window)?;
    let col_x = selectors.debug_bounds("sheet-cell-D2").unwrap().center().x;
    let header_y = selectors.debug_bounds("sheet-column-headers").unwrap().center().y;
    click(&mut cx, window, col_x.into(), header_y.into())?;
    capture(&mut cx, "00-selected.png")?;

    let last_row = crate::document::GRID_ROWS - 1;
    click_selector(&mut cx, window, &mut selectors, "sheets-percent")?;
    capture(&mut cx, "01-percent.png")?;
    cx.update(|cx| -> anyhow::Result<()> {
        let view = editor.read(cx);
        assert_eq!(view.selected_range().unwrap().last, (last_row, 3));
        assert!(view.status.is_none());
        let book = view.workbook_session().unwrap();
        assert_eq!(book.formatted_cell(0, 1, 3)?.unwrap().text, "25%");
        assert_eq!(book.formatted_cell(0, 1, 4)?.unwrap().text, "0.75");
        assert_eq!(book.resolved_cell_style(0, last_row, 3).unwrap().number_format_code(), "0%");
        Ok(())
    })?;
    click_selector(&mut cx, window, &mut selectors, "sheets-borders-corner")?;
    capture(&mut cx, "02-borders-menu.png")?;
    click_selector(&mut cx, window, &mut selectors, "Thick box border")?;
    capture(&mut cx, "03-border.png")?;
    cx.update(|cx| -> anyhow::Result<()> {
        let view = editor.read(cx);
        assert!(view.status.is_none());
        let saved = WorkbookSession::open(view.workbook_session().unwrap().save_bytes()?.into())?;
        let borders = |row, column| saved.resolved_cell_style(0, row, column).map(|style| style.borders).unwrap_or_default();
        assert!(borders(0, 2).is_empty());
        assert_eq!(borders(100_000, 3).left.unwrap().style, BorderStyle::Thick);
        assert!(borders(100_000, 3).bottom.is_none());
        assert_eq!(borders(last_row, 3).bottom.unwrap().style, BorderStyle::Thick);
        assert_eq!(saved.formatted_cell(0, 2, 3)?.unwrap().text, "50%");
        Ok(())
    })?;
    click_selector(&mut cx, window, &mut selectors, "office-undo")?;
    click_selector(&mut cx, window, &mut selectors, "office-undo")?;
    capture(&mut cx, "04-undone.png")?;
    cx.update(|cx| -> anyhow::Result<()> {
        let view = editor.read(cx);
        let book = view.workbook_session().unwrap();
        assert_eq!(book.formatted_cell(0, 1, 3)?.unwrap().text, "0.25");
        assert!(book.resolved_cell_style(0, last_row, 3).is_none_or(|style| style.borders.is_empty()));
        Ok(())
    })
}

#[test]
fn format_cells_applies_a_custom_code_to_the_selection_and_undoes() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEETS_NUMBER_CAPTURE").map(PathBuf::from);
    let motion_output = std::env::var_os("SKAF_SHEETS_NUMBER_MOTION_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let fixture = tempfile::tempdir()?;
    let source = fixture.path().join("Number formats.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, column, value) in [
        (0, 0, CellValue::Text("Item")),
        (0, 1, CellValue::Text("Amount")),
        (1, 0, CellValue::Text("Service fee")),
        (1, 1, CellValue::Number(1234.5678)),
        (2, 0, CellValue::Text("Adjustment")),
        (2, 1, CellValue::Formula("=-B2")),
    ] {
        book.set_cell(0, row, column, value)?;
    }
    std::fs::write(&source, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(source)?;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() || motion_output.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    cx.update(|cx| {
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx
        .open_window(size(px(1728.), px(740.)), |w, cx| {
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_inspector = false;
                view
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    cx.run_until_parked();
    cx.advance_clock(std::time::Duration::from_millis(250));
    let editor = editor.unwrap();
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(Target::Cell(0, 1, 1), w, cx);
            view.sheets.grid.set_selection_end(Some((2, 1)));
            for index in [0, 1] {
                view.sheets.grid.swap_resize(SheetResize {
                    sheet: 0,
                    axis: GridAxis::Column,
                    index,
                    size: Some(132.),
                });
            }
            view.sheets.grid.focus(w, cx);
        })
    })?;
    render(&mut cx, window)?;
    if let Some(output) = motion_output {
        return capture_dialog_motion(&mut cx, window, &output);
    }
    let capture = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join(name))?;
        }
        Ok(())
    };
    // Look up selectors on the same rendered window used for screenshots.
    // Keep all event dispatch and drawing in the headless context.
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut selectors = VisualTestContext::from_window(window, &selector_app);

    let general_width = selectors
        .debug_bounds("sheets-number-format")
        .ok_or_else(|| anyhow::anyhow!("Missing number format button"))?
        .size
        .width;
    capture(&mut cx, "01-grid.png")?;
    click_selector(&mut cx, window, &mut selectors, "sheets-number-format")?;
    capture(&mut cx, "02-ribbon.png")?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-more-number-formats",
    )?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-number-category-Custom",
    )?;
    capture(&mut cx, "03-custom.png")?;
    click_selector(&mut cx, window, &mut selectors, "sheets-number-format-code")?;
    let (select_all, paste, format_cells) = if cfg!(target_os = "macos") {
        ("cmd-a", "cmd-v", "cmd-1")
    } else {
        ("ctrl-a", "ctrl-v", "ctrl-1")
    };
    let code = r##""₱"#,##0.000;[Red]("₱"#,##0.000)"##;
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(code.into())));
    key(&mut cx, window, select_all)?;
    key(&mut cx, window, paste)?;
    capture(&mut cx, "04-preview.png")?;
    click_selector(&mut cx, window, &mut selectors, "sheets-format-cells-ok")?;
    capture(&mut cx, "05-applied.png")?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        for row in [1, 2] {
            assert_eq!(
                book.cell_style(0, row, 1).unwrap().number_format_code(),
                code
            );
        }
        assert_eq!(
            book.formatted_cell(0, 1, 1).unwrap().unwrap().text,
            "₱1,234.568"
        );
        assert_eq!(book.grid_cell(0, 1, 1).unwrap().unwrap().text, "1234.5678");
        assert_eq!(book.cell(0, 2, 1).unwrap().formula.as_deref(), Some("-B2"));
    });
    key(&mut cx, window, format_cells)?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-number-category-Number",
    )?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-format-cells-cancel",
    )?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell_style(0, 1, 1).unwrap().number_format_code(), code);
    });
    click_selector(&mut cx, window, &mut selectors, "sheets-increase-decimal")?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(
            book.formatted_cell(0, 1, 1).unwrap().unwrap().text,
            "₱1,234.5678"
        );
        assert_eq!(
            book.formatted_cell(0, 2, 1).unwrap().unwrap().text,
            "(₱1,234.5678)"
        );
    });
    click(&mut cx, window, 84., 24.)?;
    click(&mut cx, window, 84., 24.)?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(
            book.resolved_cell_style(0, 1, 1)
                .map_or("General", skaf_sheets_engine::CellStyle::number_format_code),
            "General"
        );
    });

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(Target::Cell(0, 3, 1), w, cx);
            view.sheets.grid.focus(w, cx);
        })
    })?;
    render(&mut cx, window)?;
    key(&mut cx, window, format_cells)?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-number-category-Text",
    )?;
    click_selector(&mut cx, window, &mut selectors, "sheets-format-cells-ok")?;
    let content = "007";
    for digit in ["0", "0", "7"] {
        key(&mut cx, window, digit)?;
    }
    key(&mut cx, window, "enter")?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        let cell = book.grid_cell(0, 3, 1).unwrap().unwrap();
        assert_eq!(cell.kind, CellKind::Text);
        assert_eq!(cell.text, content);
    });
    click_selector(&mut cx, window, &mut selectors, "sheet-cell-B2")?;
    click_selector(&mut cx, window, &mut selectors, "sheets-number-format")?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-number-option-Long Date",
    )?;
    assert!(selectors.debug_bounds("sheets-number-title-Long Date").is_some());
    let long_date_width = selectors.debug_bounds("sheets-number-format").unwrap().size.width;
    assert!(long_date_width > general_width);
    capture(&mut cx, "06-long-date-title.png")?;
    click_selector(&mut cx, window, &mut selectors, "sheets-number-format")?;
    click_selector(
        &mut cx,
        window,
        &mut selectors,
        "sheets-number-option-Comma Style",
    )?;
    assert!(selectors.debug_bounds("sheets-number-title-Comma Style").is_some());
    let comma_style_width = selectors.debug_bounds("sheets-number-format").unwrap().size.width;
    assert!(comma_style_width > long_date_width);
    capture(&mut cx, "07-comma-style-title.png")?;
    Ok(())
}
