use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px, size,
};
use skaf_sheets_engine::{CellValue, WorkbookSession};

use crate::{OfficeView, PreparedOffice, Root, Target, document::DraftValue};

#[test]
fn worksheet_cell_menu_opens_submenus_and_keeps_a_selected_range() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_CELL_MENU_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Cell menu.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for (row, (item, count)) in [("Item", None), ("Good", Some(4.)), ("Fair", Some(2.))]
        .into_iter()
        .enumerate()
    {
        book.set_cell(0, row as u32, 0, CellValue::Text(item))?;
        if let Some(count) = count {
            book.set_cell(0, row as u32, 1, CellValue::Number(count))?;
        }
    }
    book.set_cell(0, 0, 1, CellValue::Text("Count"))?;
    book.format_cells(0, (1, 1), (1, 1), |style| {
        style.fill = Some(0xffe6a6);
        style.font.color = Some(0x804700);
    })?;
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
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = app
        .open_window(size(px(1020.), px(680.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(false),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_navigation = false;
                view.show_inspector = false;
                view
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    app.update_window(window, |_, w, _| w.activate_window())?;
    let mut selectors = TestAppContext::single();
    selectors.app = app.app.clone();
    let mut view = VisualTestContext::from_window(window, &selectors);
    let draw = |app: &mut HeadlessAppContext| -> anyhow::Result<()> {
        app.advance_clock(Duration::from_millis(34));
        app.run_until_parked();
        app.update_window(window, |_, w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        })?;
        Ok(())
    };
    let capture = |app: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        if let Some(output) = &output {
            app.capture_screenshot(window)?.save(output.join(name))?;
        }
        Ok(())
    };
    let right_click = |view: &mut VisualTestContext, selector| {
        let at = view.debug_bounds(selector).unwrap().center();
        view.simulate_mouse_move(at, None, Modifiers::default());
        view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_move(point(px(990.), px(620.)), None, Modifiers::default());
    };

    draw(&mut app)?;
    capture(&mut app, "01-worksheet.png")?;
    let from = view.debug_bounds("sheet-cell-A2").unwrap().center();
    let to = view.debug_bounds("sheet-cell-B3").unwrap().center();
    view.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    view.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    draw(&mut app)?;
    right_click(&mut view, "sheet-cell-B3");
    draw(&mut app)?;
    app.update(|cx| {
        let view = editor.read(cx);
        let range = view.selected_range().unwrap();
        assert_eq!((range.first, range.last), ((1, 0), (2, 1)));
    });
    assert!(view.debug_bounds("submenu-AutoFill").is_none());
    capture(&mut app, "02-cell-menu.png")?;
    view.simulate_keystrokes("down down enter"); // Copy the selected cells.
    draw(&mut app)?;

    right_click(&mut view, "sheet-cell-D2");
    draw(&mut app)?;
    app.update(|cx| {
        assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 1, 3)));
    });
    let special = view.debug_bounds("submenu-Paste Special").unwrap().center();
    view.simulate_mouse_move(special, None, Modifiers::default());
    draw(&mut app)?;
    capture(&mut app, "03-paste-special.png")?;
    view.simulate_keystrokes("right enter");
    draw(&mut app)?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.grid_cell(0, 1, 3).unwrap().unwrap().text, "Good");
        assert_eq!(book.grid_cell(0, 2, 4).unwrap().unwrap().text, "2");
    });

    right_click(&mut view, "sheet-cell-B2");
    draw(&mut app)?;
    let filter = view.debug_bounds("submenu-Filter").unwrap().center();
    view.simulate_mouse_move(filter, None, Modifiers::default());
    draw(&mut app)?;
    capture(&mut app, "04-filter.png")?;
    view.simulate_keystrokes("right down enter"); // Filter by Selected Cell’s Value.
    draw(&mut app)?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.auto_filter_rule_active(0, 0, 1), Some(true));
    });

    right_click(&mut view, "sheet-cell-B2");
    draw(&mut app)?;
    let filter = view.debug_bounds("submenu-Filter").unwrap().center();
    view.simulate_mouse_move(filter, None, Modifiers::default());
    draw(&mut app)?;
    view.simulate_keystrokes("right enter"); // Clear Filter.
    draw(&mut app)?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.auto_filter_rule_active(0, 0, 1), Some(false));
    });

    view.simulate_keystrokes("shift-f10");
    draw(&mut app)?;
    let sort = view.debug_bounds("submenu-Sort").unwrap().center();
    view.simulate_mouse_move(sort, None, Modifiers::default());
    draw(&mut app)?;
    capture(&mut app, "05-sort.png")?;
    view.simulate_keystrokes("right enter");
    draw(&mut app)?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.grid_cell(0, 1, 1).unwrap().unwrap().text, "2");
        assert_eq!(book.grid_cell(0, 2, 1).unwrap().unwrap().text, "4");
    });
    capture(&mut app, "06-sorted-worksheet.png")?;

    right_click(&mut view, "sheet-cell-A3");
    draw(&mut app)?;
    let special = view.debug_bounds("submenu-Paste Special").unwrap().center();
    view.simulate_mouse_move(special, None, Modifiers::default());
    draw(&mut app)?;
    view.simulate_keystrokes("down enter"); // Thesaurus follows Paste Special.
    draw(&mut app)?;
    assert!(view.debug_bounds("sheet-thesaurus").is_some());
    assert!(view.debug_bounds("sheet-thesaurus-apply").is_some());
    capture(&mut app, "07-thesaurus.png")?;
    let synonym = view.debug_bounds("sheet-synonym-term-0").unwrap().center();
    view.simulate_click(synonym, Modifiers::default());
    draw(&mut app)?;
    capture(&mut app, "07-thesaurus-preview.png")?;
    let replace = view.debug_bounds("sheet-thesaurus-apply").unwrap().center();
    view.simulate_click(replace, Modifiers::default());
    draw(&mut app)?;
    assert!(view.debug_bounds("sheet-thesaurus").is_none());
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.grid_cell(0, 2, 0).unwrap().unwrap().text, "Excellent");
    });

    let source = view.debug_bounds("sheet-cell-B2").unwrap().center();
    view.simulate_click(source, Modifiers::default());
    draw(&mut app)?;
    right_click(&mut view, "sheet-cell-B2");
    draw(&mut app)?;
    view.simulate_keystrokes("down down enter");
    draw(&mut app)?;
    right_click(&mut view, "sheet-cell-D8");
    draw(&mut app)?;
    let special = view.debug_bounds("submenu-Paste Special").unwrap().center();
    view.simulate_mouse_move(special, None, Modifiers::default());
    draw(&mut app)?;
    view.simulate_keystrokes("right up up enter"); // Paste Picture Link, above Paste Special…
    draw(&mut app)?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        let picture = &book.worksheet_pictures(0)[0];
        assert_eq!(picture.anchor, (7, 3));
        let link = picture.link().unwrap();
        assert_eq!((link.range.first_row, link.range.first_col), (1, 1));
    });
    draw(&mut app)?;
    let picture = view.debug_bounds("sheet-picture-0").unwrap();
    let elsewhere = view.debug_bounds("sheet-cell-E7").unwrap().center();
    view.simulate_click(elsewhere, Modifiers::default());
    draw(&mut app)?;
    let before = if output.is_some() {
        Some(app.capture_screenshot(window)?)
    } else {
        None
    };
    capture(&mut app, "08-linked-picture.png")?;
    app.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.stage(Target::Cell(0, 1, 1), DraftValue::Number(9.), w, cx);
        });
    })?;
    draw(&mut app)?;
    draw(&mut app)?;
    capture(&mut app, "09-updated-linked-picture.png")?;
    if let Some(before) = before {
        let after = app.capture_screenshot(window)?;
        let viewport = app.update_window(window, |_, w, _| w.viewport_size())?;
        let scale_x = before.width() as f32 / f32::from(viewport.width);
        let scale_y = before.height() as f32 / f32::from(viewport.height);
        let x = |coordinate| (f32::from(coordinate) * scale_x) as u32;
        let y = |coordinate| (f32::from(coordinate) * scale_y) as u32;
        assert!(
            (y(picture.top() + px(2.))..y(picture.bottom() - px(2.))).any(|row| {
                (x(picture.left() + px(2.))..x(picture.right() - px(2.)))
                    .any(|column| before.get_pixel(column, row) != after.get_pixel(column, row))
            })
        );
    }
    Ok(())
}
