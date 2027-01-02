use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, px, size,
};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{CellValue, WorkbookSession};

use crate::{
    OfficeView, PreparedOffice, Root,
    document::{GRID_COLUMNS, GRID_ROWS},
};

#[test]
fn worksheet_header_menus_apply_to_the_selected_rows_and_columns() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_HEADER_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Header menus.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Text("Quarter"))?;
    book.set_cell(0, 0, 1, CellValue::Text("Sales"))?;
    book.set_cell(0, 1, 0, CellValue::Text("Q1"))?;
    book.set_cell(0, 1, 1, CellValue::Number(72.))?;
    book.set_cell(0, 2, 0, CellValue::Text("Q2"))?;
    book.set_cell(0, 2, 1, CellValue::Formula("=B2*2"))?;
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
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("Test clipboard".into()));
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = app
        .open_window(size(px(900.), px(550.)), |w, cx| {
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
            app.capture_screenshot(window)?
                .save(output.join(format!("{name}.png")))?;
        }
        Ok(())
    };
    let selection = |app: &mut HeadlessAppContext| {
        app.update(|cx| {
            let range = editor.read(cx).selected_range().unwrap();
            (range.first, range.last)
        })
    };
    let right_click = |view: &mut VisualTestContext,
                       app: &mut HeadlessAppContext,
                       selector|
     -> anyhow::Result<()> {
        let at = view
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector}"))
            .center();
        view.simulate_mouse_move(at, None, Modifiers::default());
        view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        // Move off the anchor so the first menu item is not highlighted in the capture.
        view.simulate_mouse_move(gpui::point(px(850.), px(470.)), None, Modifiers::default());
        draw(app)
    };
    let choose = |view: &mut VisualTestContext,
                  app: &mut HeadlessAppContext,
                  position: usize|
     -> anyhow::Result<()> {
        let keys = "down ".repeat(position) + "enter";
        view.simulate_keystrokes(&keys);
        draw(app)
    };
    let read_cell = |app: &mut HeadlessAppContext, row, column| {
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

    draw(&mut app)?;
    capture(&mut app, "01-worksheet")?;
    right_click(&mut view, &mut app, "sheet-row-header-1")?;
    assert_eq!(selection(&mut app), ((1, 0), (1, GRID_COLUMNS - 1)));
    assert!(view.debug_bounds("submenu-Paste Special").is_some());
    capture(&mut app, "02-row-menu")?;
    choose(&mut view, &mut app, 2)?; // Copy

    right_click(&mut view, &mut app, "sheet-col-header-3")?;
    assert_eq!(selection(&mut app), ((0, 3), (GRID_ROWS - 1, 3)));
    assert!(view.debug_bounds("submenu-Paste Special").is_some());
    capture(&mut app, "03-column-menu")?;
    let special = view.debug_bounds("submenu-Paste Special").unwrap().center();
    view.simulate_mouse_move(special, None, Modifiers::default());
    draw(&mut app)?;
    capture(&mut app, "04-paste-special")?;
    view.simulate_keystrokes("right enter"); // Paste Values
    draw(&mut app)?;
    assert_eq!(read_cell(&mut app, 0, 3).as_deref(), Some("Q1"));
    assert_eq!(read_cell(&mut app, 0, 4).as_deref(), Some("72"));

    let start = view.debug_bounds("sheet-col-header-3").unwrap().center();
    let end = view.debug_bounds("sheet-col-header-4").unwrap().center();
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut app)?;
    right_click(&mut view, &mut app, "sheet-col-header-4")?;
    assert_eq!(selection(&mut app), ((0, 3), (GRID_ROWS - 1, 4)));
    choose(&mut view, &mut app, 9)?; // Column Width…
    assert!(view.debug_bounds("sheet-dimension").is_some());
    capture(&mut app, "05-column-width")?;
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    assert!(view.debug_bounds("number-Width").is_some());
    view.simulate_keystrokes(&format!("{primary}-a 2 0"));
    draw(&mut app)?;
    let apply = view.debug_bounds("sheet-dimension-apply").unwrap().center();
    view.simulate_click(apply, Modifiers::default());
    draw(&mut app)?;
    assert_eq!(
        view.debug_bounds("sheet-col-header-3").unwrap().size.width,
        px(140.)
    );
    assert_eq!(
        view.debug_bounds("sheet-col-header-4").unwrap().size.width,
        px(140.)
    );

    right_click(&mut view, &mut app, "sheet-col-header-3")?;
    choose(&mut view, &mut app, 10)?; // Hide
    assert!(view.debug_bounds("sheet-col-header-3").is_none());
    assert!(view.debug_bounds("sheet-col-header-4").is_none());
    capture(&mut app, "06-columns-hidden")?;
    right_click(&mut view, &mut app, "sheet-col-header-2")?;
    choose(&mut view, &mut app, 11)?; // Unhide
    assert_eq!(
        view.debug_bounds("sheet-col-header-3").unwrap().size.width,
        px(140.)
    );
    assert_eq!(
        view.debug_bounds("sheet-col-header-4").unwrap().size.width,
        px(140.)
    );
    capture(&mut app, "07-columns-restored")?;

    right_click(&mut view, &mut app, "sheet-row-header-1")?;
    choose(&mut view, &mut app, 9)?; // Row Height…
    assert!(view.debug_bounds("sheet-dimension").is_some());
    assert!(view.debug_bounds("number-Height").is_some());
    capture(&mut app, "08-row-height")?;
    let draft =
        |view: &mut VisualTestContext| view.update(|w, cx| w.focused_input(cx).unwrap().value(cx));
    view.simulate_keystrokes(&format!("{primary}-a"));
    view.simulate_input("28.5");
    assert_eq!(draft(&mut view).as_str(), "28.5");
    view.simulate_input("asdf");
    view.simulate_input(".");
    assert_eq!(draft(&mut view).as_str(), "28.5");
    app.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("21\t5".into())));
    view.simulate_keystrokes(&format!("{primary}-a {primary}-v"));
    assert_eq!(draft(&mut view).as_str(), "28.5");
    capture(&mut app, "08b-invalid-edits-rejected")?;
    app.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("29.5".into())));
    view.simulate_keystrokes(&format!("{primary}-v"));
    assert_eq!(draft(&mut view).as_str(), "29.5");
    draw(&mut app)?;
    let increase = view.debug_bounds("Increase height").unwrap().center();
    view.simulate_click(increase, Modifiers::default());
    draw(&mut app)?;
    assert_eq!(draft(&mut view).as_str(), "30.5");
    capture(&mut app, "08c-stepped-draft")?;
    view.simulate_keystrokes("down");
    assert_eq!(draft(&mut view).as_str(), "29.5");
    draw(&mut app)?;
    let apply = view.debug_bounds("sheet-dimension-apply").unwrap().center();
    view.simulate_click(apply, Modifiers::default());
    draw(&mut app)?;
    assert_eq!(
        view.debug_bounds("sheet-row-header-1").unwrap().size.height,
        px(39.)
    );
    right_click(&mut view, &mut app, "sheet-row-header-1")?;
    choose(&mut view, &mut app, 10)?; // Hide
    assert!(view.debug_bounds("sheet-row-header-1").is_none());
    right_click(&mut view, &mut app, "sheet-row-header-0")?;
    choose(&mut view, &mut app, 11)?; // Unhide
    assert_eq!(
        view.debug_bounds("sheet-row-header-1").unwrap().size.height,
        px(39.)
    );
    capture(&mut app, "09-row-restored")?;

    if let Some(output) = &output {
        let bytes = app.update(|cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
        std::fs::write(output.join("dimensions.xlsx"), bytes)?;
    }

    right_click(&mut view, &mut app, "sheet-row-header-1")?;
    choose(&mut view, &mut app, 5)?; // Insert
    assert!(read_cell(&mut app, 1, 0).is_none());
    assert_eq!(read_cell(&mut app, 2, 0).as_deref(), Some("Q1"));
    right_click(&mut view, &mut app, "sheet-row-header-1")?;
    choose(&mut view, &mut app, 6)?; // Delete
    assert_eq!(read_cell(&mut app, 1, 0).as_deref(), Some("Q1"));
    right_click(&mut view, &mut app, "sheet-col-header-1")?;
    choose(&mut view, &mut app, 8)?; // Format Cells…
    assert!(view.debug_bounds("sheets-format-cells").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut app)?;
    right_click(&mut view, &mut app, "sheet-col-header-1")?;
    choose(&mut view, &mut app, 7)?; // Clear Contents
    assert!(read_cell(&mut app, 0, 1).is_none());
    assert!(read_cell(&mut app, 1, 1).is_none());
    assert_eq!(read_cell(&mut app, 1, 0).as_deref(), Some("Q1"));
    Ok(())
}
