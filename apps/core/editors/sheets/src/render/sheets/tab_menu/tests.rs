use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AnyWindowHandle, AppContext as _, Focusable as _, HeadlessAppContext, KeyUpEvent, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    TestAppContext, VisualTestContext, px, size,
};
use skaf_sheets_engine::{CellValue, SheetVisibility, WorkbookSession};

use crate::{OfficeView, PreparedOffice, Root};

#[test]
fn worksheet_tab_rename_opens_from_double_click_and_context_menu() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_TAB_RENAME_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Workbook.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    book.add_sheet()?;
    book.set_cell(1, 0, 0, CellValue::Text("Quarterly sales"))?;
    book.set_cell(1, 1, 0, CellValue::Number(72.))?;
    std::fs::write(&path, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(path)?;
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
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(460.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(true),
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
    cx.update_window(window, |_, w, _| w.activate_window())?;
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selector_app);

    let draw = |cx: &mut HeadlessAppContext| -> anyhow::Result<()> {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        Ok(())
    };
    let capture = |cx: &mut HeadlessAppContext, frame: &str| -> anyhow::Result<()> {
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join(frame))?;
        }
        Ok(())
    };
    let click_with_modifiers = |cx: &mut HeadlessAppContext,
                                position,
                                button,
                                click_count,
                                modifiers|
     -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| {
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    modifiers,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    click_count,
                    modifiers,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    click_count,
                    modifiers,
                }),
                cx,
            );
        })?;
        draw(cx)
    };
    let click = |cx: &mut HeadlessAppContext, position, button, click_count| {
        click_with_modifiers(cx, position, button, click_count, Modifiers::default())
    };
    let key = |cx: &mut HeadlessAppContext, key| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| {
            let keystroke = Keystroke::parse(key).unwrap();
            w.dispatch_keystroke(keystroke.clone(), cx);
            w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        })?;
        draw(cx)
    };
    let set_name = |cx: &mut HeadlessAppContext, name: &'static str| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| {
            let input = editor
                .read(cx)
                .sheets
                .rename
                .as_ref()
                .unwrap()
                .input
                .clone();
            assert!(input.read(cx).focus_handle(cx).is_focused(w));
            input.update(cx, |input, cx| input.set_value(name, w, cx));
        })?;
        draw(cx)
    };

    draw(&mut cx)?;
    let tab = visual.debug_bounds("worksheet-tab-1").unwrap().center();
    click(&mut cx, tab, MouseButton::Left, 1)?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(view.index, 1);
        assert!(view.sheets.rename.is_none());
    });
    let tab_bounds = visual.debug_bounds("worksheet-tab-1").unwrap();
    let tab = tab_bounds.center();
    capture(&mut cx, "01-selected.png")?;
    click(&mut cx, tab, MouseButton::Left, 2)?;
    let editing_tab = visual.debug_bounds("worksheet-tab-rename").unwrap();
    let input_bounds = visual.debug_bounds("worksheet-tab-rename-input").unwrap();
    assert_eq!(editing_tab, tab_bounds);
    assert!(input_bounds.left() > editing_tab.left() && input_bounds.right() < editing_tab.right());
    assert!(input_bounds.top() > editing_tab.top() && input_bounds.bottom() < editing_tab.bottom());
    cx.update_window(window, |_, w, cx| {
        let input = editor
            .read(cx)
            .sheets
            .rename
            .as_ref()
            .unwrap()
            .input
            .read(cx);
        assert!(w.is_window_active());
        assert!(input.focus_handle(cx).is_focused(w));
        assert_eq!(input.selected_range(), 0.."Sheet2".len());
    })?;
    capture(&mut cx, "02-editing.png")?;
    key(&mut cx, "q")?;
    cx.update(|cx| {
        let input = &editor.read(cx).sheets.rename.as_ref().unwrap().input;
        assert_eq!(input.read(cx).value().as_str(), "q");
    });
    capture(&mut cx, "02b-replaced.png")?;
    set_name(&mut cx, "Sheet1")?;
    key(&mut cx, "enter")?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert!(view.sheets.rename.as_ref().unwrap().invalid);
        assert!(!view.history.dirty());
    });
    capture(&mut cx, "03-invalid.png")?;
    set_name(&mut cx, "Q4 Sales")?;
    capture(&mut cx, "04-entered.png")?;
    key(&mut cx, "enter")?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert!(view.sheets.rename.is_none());
        assert!(view.history.dirty());
        assert_eq!(
            view.workbook_session().unwrap().sheet_names(),
            ["Sheet1", "Q4 Sales"]
        );
    });
    capture(&mut cx, "05-renamed.png")?;
    let tab = visual.debug_bounds("worksheet-tab-1").unwrap().center();
    click(&mut cx, tab, MouseButton::Right, 1)?;
    let tab_color = visual.debug_bounds("submenu-Tab Color").unwrap().center();
    capture(&mut cx, "06-menu.png")?;
    click(&mut cx, tab_color, MouseButton::Left, 1)?;
    assert!(visual.debug_bounds("tab-standard-2").is_some());
    capture(&mut cx, "07-palette.png")?;
    if output.is_some() {
        for (selector, frame) in [
            ("tab-theme-4", "07-hover-theme.png"),
            ("tab-standard-2", "07-hover-standard.png"),
        ] {
            let position = visual.debug_bounds(selector).unwrap().center();
            cx.update_window(window, |_, w, cx| {
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
            })?;
            draw(&mut cx)?;
            capture(&mut cx, frame)?;
        }
    }
    let contrast = visual
        .debug_bounds("worksheet-color-contrast")
        .unwrap()
        .center();
    click(&mut cx, contrast, MouseButton::Left, 1)?;
    assert!(cx.update(|cx| editor.read(cx).sheets.tab_color_high_contrast.get()));
    capture(&mut cx, "07b-high-contrast.png")?;
    key(&mut cx, "up")?;
    key(&mut cx, "enter")?;
    assert!(visual.debug_bounds("worksheet-tab-color").is_some());
    let pale = visual
        .debug_bounds("custom-color-swatch-0")
        .unwrap()
        .center();
    let apply = visual
        .debug_bounds("apply-custom-tab-color")
        .unwrap()
        .center();
    click(&mut cx, pale, MouseButton::Left, 1)?;
    click(&mut cx, apply, MouseButton::Left, 1)?;
    assert!(visual.debug_bounds("worksheet-tab-color").is_some());
    let red = visual
        .debug_bounds("custom-color-swatch-20")
        .unwrap()
        .center();
    click(&mut cx, red, MouseButton::Left, 1)?;
    capture(&mut cx, "07c-custom-tab-color.png")?;
    key(&mut cx, "escape")?;
    assert!(visual.debug_bounds("worksheet-tab-color").is_none());
    cx.update(|cx| {
        assert_eq!(
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .sheet_tab_color(1),
            None
        );
    });
    click(&mut cx, tab, MouseButton::Right, 1)?;
    let tab_color = visual.debug_bounds("submenu-Tab Color").unwrap().center();
    click(&mut cx, tab_color, MouseButton::Left, 1)?;
    let contrast = visual
        .debug_bounds("worksheet-color-contrast")
        .unwrap()
        .center();
    click(&mut cx, contrast, MouseButton::Left, 1)?;
    assert!(!cx.update(|cx| editor.read(cx).sheets.tab_color_high_contrast.get()));
    key(&mut cx, "escape")?;
    click(&mut cx, tab, MouseButton::Right, 1)?;
    key(&mut cx, "down")?;
    key(&mut cx, "down")?;
    key(&mut cx, "down")?;
    key(&mut cx, "enter")?;
    assert!(visual.debug_bounds("worksheet-tab-rename").is_some());
    set_name(&mut cx, "Canceled")?;
    key(&mut cx, "escape")?;
    assert!(visual.debug_bounds("worksheet-tab-rename").is_none());

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| view.step_history(false, w, cx))
    })?;
    cx.advance_clock(Duration::from_millis(100));
    draw(&mut cx)?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(
            view.workbook_session().unwrap().sheet_names(),
            ["Sheet1", "Sheet2"]
        );
        assert_eq!(view.index, 1);
    });
    let tab = visual.debug_bounds("worksheet-tab-1").unwrap().center();
    click(&mut cx, tab, MouseButton::Right, 1)?;
    let tab_color = visual.debug_bounds("submenu-Tab Color").unwrap().center();
    click(&mut cx, tab_color, MouseButton::Left, 1)?;
    let orange = visual.debug_bounds("tab-standard-2").unwrap().center();
    click(&mut cx, orange, MouseButton::Left, 1)?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(
            view.workbook_session().unwrap().sheet_tab_color(1),
            Some(0xffc000)
        );
    });

    click(&mut cx, tab, MouseButton::Right, 1)?;
    let tab_color = visual.debug_bounds("submenu-Tab Color").unwrap().center();
    click(&mut cx, tab_color, MouseButton::Left, 1)?;
    key(&mut cx, "up")?;
    key(&mut cx, "enter")?;
    let pale = visual
        .debug_bounds("custom-color-swatch-0")
        .unwrap()
        .center();
    click(&mut cx, pale, MouseButton::Left, 1)?;
    cx.update(|cx| {
        assert_eq!(
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .sheet_tab_color(1),
            Some(0xffc000),
        );
    });
    let apply = visual
        .debug_bounds("apply-custom-tab-color")
        .unwrap()
        .center();
    click(&mut cx, apply, MouseButton::Left, 1)?;
    assert!(visual.debug_bounds("worksheet-tab-color").is_none());
    cx.update(|cx| {
        assert_eq!(
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .sheet_tab_color(1),
            Some(0xf8b9b9),
        );
    });

    click(&mut cx, tab, MouseButton::Right, 1)?;
    for _ in 0..7 {
        key(&mut cx, "down")?;
    }
    key(&mut cx, "enter")?;
    assert!(visual.debug_bounds("worksheet-tab-1").is_none());
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(view.index, 0);
        assert_eq!(
            view.workbook_session().unwrap().sheet_visibility(1),
            Some(SheetVisibility::Hidden)
        );
    });
    let first = visual.debug_bounds("worksheet-tab-0").unwrap().center();
    click(&mut cx, first, MouseButton::Right, 1)?;
    let unhide = visual.debug_bounds("submenu-Unhide…").unwrap().center();
    click(&mut cx, unhide, MouseButton::Left, 1)?;
    capture(&mut cx, "09-unhide.png")?;
    key(&mut cx, "down")?;
    key(&mut cx, "enter")?;
    let tab = visual.debug_bounds("worksheet-tab-1").unwrap().center();

    click(&mut cx, tab, MouseButton::Right, 1)?;
    for _ in 0..5 {
        key(&mut cx, "down")?;
    }
    key(&mut cx, "enter")?;
    assert!(visual.debug_bounds("worksheet-protect").is_some());
    let protect = visual
        .debug_bounds("worksheet-protect-button")
        .unwrap()
        .center();
    capture(&mut cx, "10-protect.png")?;
    click(&mut cx, protect, MouseButton::Left, 1)?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert!(book.sheet_protected(1));
        assert!(!book.can_edit_cell(1, 0, 0));
    });

    let tab = visual.debug_bounds("worksheet-tab-1").unwrap().center();
    click(&mut cx, tab, MouseButton::Right, 1)?;
    for _ in 0..8 {
        key(&mut cx, "down")?;
    }
    key(&mut cx, "enter")?;
    cx.update(|cx| assert_eq!(editor.read(cx).grouped_worksheet_targets(), [1, 0]));
    capture(&mut cx, "11-grouped.png")?;
    click(&mut cx, tab, MouseButton::Left, 1)?;
    assert_eq!(
        cx.update(|cx| editor.read(cx).grouped_worksheet_targets()),
        [1]
    );

    click(&mut cx, tab, MouseButton::Right, 1)?;
    key(&mut cx, "down")?;
    key(&mut cx, "down")?;
    key(&mut cx, "enter")?;
    assert!(visual.debug_bounds("worksheet-delete").is_some());
    let delete = visual
        .debug_bounds("worksheet-delete-button")
        .unwrap()
        .center();
    capture(&mut cx, "12-delete.png")?;
    click(&mut cx, delete, MouseButton::Left, 1)?;
    cx.update(|cx| {
        assert_eq!(
            editor.read(cx).workbook_session().unwrap().sheet_names(),
            ["Sheet1"]
        )
    });

    let first = visual.debug_bounds("worksheet-tab-0").unwrap().center();
    click(&mut cx, first, MouseButton::Right, 1)?;
    for _ in 0..3 {
        key(&mut cx, "down")?;
    }
    key(&mut cx, "enter")?;
    assert!(visual.debug_bounds("worksheet-move-copy").is_some());
    let copy = visual
        .debug_bounds("worksheet-move-copy-checkbox")
        .unwrap()
        .center();
    click(&mut cx, copy, MouseButton::Left, 1)?;
    let end = visual
        .debug_bounds("worksheet-move-copy-row-1")
        .unwrap()
        .center();
    click(&mut cx, end, MouseButton::Left, 1)?;
    capture(&mut cx, "13-copy.png")?;
    let ok = visual
        .debug_bounds("worksheet-move-copy-ok")
        .unwrap()
        .center();
    click(&mut cx, ok, MouseButton::Left, 1)?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(
            view.workbook_session().unwrap().sheet_names(),
            ["Sheet1", "Sheet1 (2)"]
        );
        assert_eq!(view.index, 1);
    });
    capture(&mut cx, "14-copied.png")?;

    let first = visual.debug_bounds("worksheet-tab-0").unwrap().center();
    click(&mut cx, first, MouseButton::Right, 1)?;
    for _ in 0..4 {
        key(&mut cx, "down")?;
    }
    key(&mut cx, "enter")?;
    let end = visual
        .debug_bounds("worksheet-move-copy-row-2")
        .unwrap()
        .center();
    click(&mut cx, end, MouseButton::Left, 1)?;
    let cancel = visual
        .debug_bounds("worksheet-move-copy-cancel")
        .unwrap()
        .center();
    click(&mut cx, cancel, MouseButton::Left, 1)?;
    assert!(visual.debug_bounds("worksheet-move-copy").is_none());
    cx.update(|cx| {
        assert_eq!(
            editor.read(cx).workbook_session().unwrap().sheet_names(),
            ["Sheet1", "Sheet1 (2)"]
        )
    });

    click(&mut cx, first, MouseButton::Right, 1)?;
    for _ in 0..4 {
        key(&mut cx, "down")?;
    }
    key(&mut cx, "enter")?;
    let end = visual
        .debug_bounds("worksheet-move-copy-row-2")
        .unwrap()
        .center();
    click(&mut cx, end, MouseButton::Left, 1)?;
    capture(&mut cx, "15-move.png")?;
    let ok = visual
        .debug_bounds("worksheet-move-copy-ok")
        .unwrap()
        .center();
    click(&mut cx, ok, MouseButton::Left, 1)?;
    cx.update(|cx| {
        assert_eq!(
            editor.read(cx).workbook_session().unwrap().sheet_names(),
            ["Sheet1 (2)", "Sheet1"]
        )
    });
    capture(&mut cx, "16-moved.png")?;

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            let mut book = view.workbook_session().unwrap().clone();
            for _ in 0..3 {
                book.add_sheet()?;
            }
            book.set_sheet_visibility(2, SheetVisibility::Hidden)?;
            view.publish_sheet_tabs(book);
            view.sheets.grid.focus(w, cx);
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })
    })??;
    draw(&mut cx)?;
    assert!(visual.debug_bounds("worksheet-tab-2").is_none());
    let first = visual.debug_bounds("worksheet-tab-0").unwrap().center();
    click(&mut cx, first, MouseButton::Left, 1)?;
    cx.update_window(window, |_, w, cx| {
        let view = editor.read(cx);
        assert_eq!(view.index, 0);
        assert!(view.sheets.grid.is_focused(w));
    })?;
    capture(&mut cx, "17-range-start.png")?;

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let last = visual.debug_bounds("worksheet-tab-4").unwrap().center();
    click_with_modifiers(&mut cx, last, MouseButton::Left, 1, shift)?;
    cx.update(|cx| assert_eq!(editor.read(cx).grouped_worksheet_targets(), [0, 1, 3, 4]));
    capture(&mut cx, "18-range-extended.png")?;

    let previous = visual.debug_bounds("worksheet-tab-3").unwrap().center();
    click_with_modifiers(&mut cx, previous, MouseButton::Left, 1, shift)?;
    cx.update(|cx| assert_eq!(editor.read(cx).grouped_worksheet_targets(), [0, 1, 3]));
    capture(&mut cx, "19-range-shortened.png")?;

    click(&mut cx, first, MouseButton::Left, 1)?;
    cx.update_window(window, |_, w, cx| {
        let view = editor.read(cx);
        assert_eq!(view.grouped_worksheet_targets(), [0]);
        assert!(view.sheets.grid.is_focused(w));
    })?;
    capture(&mut cx, "20-range-cleared.png")?;

    let saved_source = std::fs::read(fixture.path().join("Workbook.xlsx"))?;
    cx.update(|cx| {
        editor.update(cx, |view, cx| -> anyhow::Result<()> {
            let mut book = view.workbook_session().unwrap().clone();
            book.set_cell(0, 0, 0, CellValue::Number(72.))?;
            book.set_cell(1, 0, 0, CellValue::Text("Sales linked to the source workbook"))?;
            book.set_cell(1, 1, 0, CellValue::Formula("'Sheet1 (2)'!A1"))?;
            book.set_cell(1, 2, 0, CellValue::Formula("A2*2"))?;
            view.publish_sheet_tabs(book);
            cx.notify();
            Ok(())
        })
    })?;
    draw(&mut cx)?;
    let opened_books = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let opened_books = opened_books.clone();
        editor.update(cx, |view, _| {
            view.on_open_workbook_tab(move |book, w, cx| {
                opened_books
                    .borrow_mut()
                    .push(cx.new(|cx| OfficeView::workbook_tab(Some(book), w, cx)));
                Ok(())
            });
        });
    });
    let select_new_book = |cx: &mut HeadlessAppContext,
                           visual: &mut VisualTestContext,
                           opened: &str|
     -> anyhow::Result<()> {
        let picker = visual
            .debug_bounds("worksheet-move-copy-book")
            .unwrap()
            .center();
        click(cx, picker, MouseButton::Left, 1)?;
        capture(cx, opened)?;
        key(cx, "down")?;
        key(cx, "enter")?;
        assert!(visual.debug_bounds("worksheet-move-copy-row-0").is_none());
        Ok(())
    };
    let open_transfer =
        |cx: &mut HeadlessAppContext, visual: &mut VisualTestContext| -> anyhow::Result<()> {
            let tab = visual.debug_bounds("worksheet-tab-1").unwrap().center();
            click(cx, tab, MouseButton::Right, 1)?;
            for _ in 0..4 {
                key(cx, "down")?;
            }
            key(cx, "enter")?;
            assert!(visual.debug_bounds("worksheet-move-copy").is_some());
            Ok(())
        };
    open_transfer(&mut cx, &mut visual)?;
    select_new_book(&mut cx, &mut visual, "21-new-book-menu.png")?;
    let cancel = visual
        .debug_bounds("worksheet-move-copy-cancel")
        .unwrap()
        .center();
    click(&mut cx, cancel, MouseButton::Left, 1)?;
    assert!(opened_books.borrow().is_empty());

    open_transfer(&mut cx, &mut visual)?;
    select_new_book(&mut cx, &mut visual, "21-new-book-menu.png")?;
    let copy = visual
        .debug_bounds("worksheet-move-copy-checkbox")
        .unwrap()
        .center();
    click(&mut cx, copy, MouseButton::Left, 1)?;
    capture(&mut cx, "22-copy-to-new-book.png")?;
    let ok = visual
        .debug_bounds("worksheet-move-copy-ok")
        .unwrap()
        .center();
    click(&mut cx, ok, MouseButton::Left, 1)?;
    cx.update(|cx| {
        let books = opened_books.borrow();
        let destination = books[0].read(cx);
        assert!(destination.tab_dirty(cx));
        assert!(destination.tab_path().is_none());
        assert_eq!(
            destination.workbook_session().unwrap().sheet_names(),
            ["Sheet1"]
        );
        assert_eq!(
            destination.workbook_session().unwrap().cell(0, 1, 0).unwrap()
                .value.unwrap().text,
            "72"
        );
        assert_eq!(
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .sheet_names()
                .len(),
            5
        );
    });

    open_transfer(&mut cx, &mut visual)?;
    capture(&mut cx, "23-move-dialog.png")?;
    select_new_book(&mut cx, &mut visual, "23-move-menu.png")?;
    capture(&mut cx, "24-move-to-new-book.png")?;
    let ok = visual
        .debug_bounds("worksheet-move-copy-ok")
        .unwrap()
        .center();
    click(&mut cx, ok, MouseButton::Left, 1)?;
    cx.update(|cx| -> anyhow::Result<()> {
        let books = opened_books.borrow();
        assert_eq!(books.len(), 2);
        let moved = books[1].read(cx).workbook_session().unwrap();
        assert_eq!(moved.sheet_names(), ["Sheet1"]);
        let linked = moved.cell(0, 1, 0).unwrap();
        assert_eq!(
            linked.formula.as_deref(),
            Some("'[1]Sheet1 (2)'!A1")
        );
        assert_eq!(linked.value.unwrap().text, "72");
        assert_eq!(moved.grid_cell(0, 2, 0).unwrap().unwrap().text, "144");
        let source = editor.read(cx).workbook_session().unwrap();
        assert_eq!(source.sheet_names().len(), 4);
        assert!(!source.sheet_names().iter().any(|name| name == "Sheet1"));
        let mut source = source.clone();
        source.set_cell(0, 0, 0, CellValue::Number(90.))?;
        let refresh = fixture.path().join("Updated workbook.xlsx");
        std::fs::write(&refresh, source.save_bytes()?)?;
        let mut refreshed = moved.clone();
        assert!(refreshed.refresh_external_workbook(1, &refresh)?);
        assert_eq!(refreshed.grid_cell(0, 1, 0)?.unwrap().text, "90");
        assert_eq!(refreshed.grid_cell(0, 2, 0)?.unwrap().text, "180");
        Ok(())
    })?;
    assert_eq!(std::fs::read(fixture.path().join("Workbook.xlsx"))?, saved_source);
    if let Some(output) = &output {
        let moved = opened_books.borrow()[1].clone();
        cx.update_window(window, |_, w, cx| -> anyhow::Result<()> {
            let workbook = moved.read(cx).workbook_session().unwrap();
            std::fs::write(output.join("moved-sheet.xlsx"), workbook.save_bytes()?)?;
            std::fs::write(output.join("source-workbook.xlsx"), &saved_source)?;
            w.replace_root(cx, |w, cx| Root::new(moved, w, cx));
            Ok(())
        })??;
        draw(&mut cx)?;
        capture(&mut cx, "25-moved-linked-sheet.png")?;
    }
    Ok(())
}
