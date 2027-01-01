use std::{io::Write as _, path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AppContext as _, HeadlessAppContext, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, VisualTestContext, point, px, rgb,
    size,
};
use gpui_component::input::Position;
use skaf_sheets_engine::{CellMerge, CellValue, MergeMode, WorkbookSession};

use super::BorderDrawMode;
use crate::{OfficeView, PreparedOffice, Root, Target, render::SheetTool};

#[test]
fn worksheet_mouse_gestures_apply_through_the_grid() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_MOUSE_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let fixture = tempfile::tempdir()?;
    let source = fixture.path().join("Mouse.xlsx");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    for row in 0..5 {
        book.set_cell(0, row, 0, CellValue::Number(f64::from(row) + 3.))?;
    }
    book.set_cell(0, 0, 1, CellValue::Formula("=A1*2"))?;
    book.set_cell(0, 0, 2, CellValue::Formula("=$D$2"))?;
    book.set_cell(0, 0, 4, CellValue::Number(10.))?;
    book.set_cell(0, 0, 5, CellValue::Number(15.))?;
    book.set_cell(0, 0, 8, CellValue::Number(12.))?;
    book.set_cell(0, 3, 9, CellValue::Text("Insert here"))?;
    book.set_cell(0, 4, 9, CellValue::Text("Close gap"))?;
    book.set_cell(0, 5, 9, CellValue::Formula("=LEN(J5)"))?;
    book.set_cell(0, 7, 9, CellValue::Text("Keep below"))?;
    book.set_cell(0, 0, 7, CellValue::Formula("=$J$5"))?;
    book.set_cell(0, 1, 7, CellValue::Formula("=LEN(J8)"))?;
    book.set_cell(0, 2, 7, CellValue::Formula("=LEN(J7)"))?;
    book.set_cell(0, 3, 6, CellValue::Number(42.))?;
    book.merge_cells(
        0,
        CellMerge {
            first_row: 3,
            first_col: 7,
            last_row: 4,
            last_col: 7,
        },
        MergeMode::Cells,
    )?;
    book.format_columns_with_row_edges(0, 3, 3, |_, style| style.set_builtin_number_format(7))?;
    book.format_cells(0, (0, 0), (0, 0), |style| style.fill = Some(0xffe8a3))?;
    std::fs::write(&source, book.save_bytes()?)?;
    let prepared = PreparedOffice::open(source)?;

    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    app.update(ui::init);
    let mut editor = None;
    let window = app
        .open_window(size(px(1040.), px(500.)), |w, cx| {
            let mut colors = ui::Colors::new(false);
            colors.button_primary = rgb(0x176b46);
            ui::theme::set_theme(colors, ui::theme::DEFAULT_FONT_FAMILY.into(), w, cx);
            let workbook = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_inspector = false;
                view.show_navigation = false;
                view
            });
            editor = Some(workbook.clone());
            cx.new(|cx| Root::new(workbook, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut selectors = TestAppContext::single();
    selectors.app = app.app.clone();
    let mut view = VisualTestContext::from_window(window, &selectors);
    let mut counter = 0;
    let mut trace = output
        .as_ref()
        .map(|path| std::fs::File::create(path.join("pointer.jsonl")))
        .transpose()?;
    let mut frame = |app: &mut HeadlessAppContext, label: &str| -> anyhow::Result<()> {
        app.advance_clock(Duration::from_millis(17));
        app.run_until_parked();
        app.update_window(window, |_, w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        })?;
        if let (Some(output), Some(trace)) = (&output, &mut trace) {
            let mouse = app.update_window(window, |_, w, _| w.mouse_position())?;
            let style = app.update(|cx| cx.debug_state()["windows"][0]["cursor_style"].clone());
            writeln!(
                trace,
                "{}",
                serde_json::json!([label, f32::from(mouse.x), f32::from(mouse.y), style])
            )?;
            app.capture_screenshot(window)?
                .save(output.join(format!("frame-{counter:03}.png")))?;
        }
        counter += 1;
        Ok(())
    };
    frame(&mut app, "Worksheet")?;
    let modifiers = Modifiers::default();
    let a1 = view.debug_bounds("sheet-cell-A1").unwrap();
    let b1 = view.debug_bounds("sheet-cell-B1").unwrap();
    let b5 = view.debug_bounds("sheet-cell-B5").unwrap();
    let d2 = view.debug_bounds("sheet-cell-D2").unwrap();
    let e1 = view.debug_bounds("sheet-cell-E1").unwrap();
    let f1 = view.debug_bounds("sheet-cell-F1").unwrap();
    let g1 = view.debug_bounds("sheet-cell-G1").unwrap();
    let copy = Modifiers {
        alt: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        ..modifiers
    };
    let drag_to = |view: &mut VisualTestContext,
                   app: &mut HeadlessAppContext,
                   frame: &mut dyn FnMut(&mut HeadlessAppContext, &str) -> anyhow::Result<()>,
                   start: Point<Pixels>,
                   end: Point<Pixels>,
                   modifiers: Modifiers,
                   label: &str|
     -> anyhow::Result<()> {
        view.simulate_mouse_move(start, None, modifiers);
        frame(app, label)?;
        view.simulate_mouse_down(start, MouseButton::Left, modifiers);
        for step in 1..=8 {
            view.simulate_mouse_move(
                start + (end - start) * (step as f32 / 8.),
                MouseButton::Left,
                modifiers,
            );
            frame(app, label)?;
        }
        Ok(())
    };
    let drag = |view: &mut VisualTestContext,
                app: &mut HeadlessAppContext,
                frame: &mut dyn FnMut(&mut HeadlessAppContext, &str) -> anyhow::Result<()>,
                start: Point<Pixels>,
                end: Point<Pixels>,
                modifiers: Modifiers,
                label: &str|
     -> anyhow::Result<()> {
        drag_to(view, app, frame, start, end, modifiers, label)?;
        view.simulate_mouse_up(end, MouseButton::Left, modifiers);
        frame(app, label)
    };
    view.simulate_click(b1.center(), modifiers);
    frame(&mut app, "Select B1")?;
    let fill_handle = view.debug_bounds("sheet-fill-handle").unwrap().center();
    for click_count in 1..=2 {
        view.simulate_event(MouseDownEvent {
            position: fill_handle,
            button: MouseButton::Left,
            modifiers,
            click_count,
            first_mouse: false,
        });
        view.simulate_event(MouseUpEvent {
            position: fill_handle,
            button: MouseButton::Left,
            modifiers,
            click_count,
        });
    }
    frame(&mut app, "Double-click the fill handle to fill down")?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell(0, 4, 1).unwrap().formula.as_deref(), Some("A5*2"));
    });

    view.simulate_click(b1.center(), modifiers);
    frame(&mut app, "Select the formula to copy")?;
    drag_to(
        &mut view,
        &mut app,
        &mut frame,
        point(b1.center().x, b1.top() + px(1.)),
        d2.center(),
        copy,
        "Copy the cell by dragging its outline",
    )?;
    let label = view.debug_bounds("sheet-copy-drag-address-D2").unwrap();
    assert!(label.top() >= d2.bottom());
    assert!(label.right() <= d2.right());
    assert!(view.debug_bounds("sheet-fill-handle").is_some());
    app.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(view.selection, Some(Target::Cell(0, 0, 1)));
        assert!(
            view.workbook_session()
                .unwrap()
                .cell(0, 1, 3)
                .unwrap()
                .formula
                .is_none()
        );
    });
    if let Some(output) = &output {
        app.capture_screenshot(window)?
            .save(output.join("copy-drag.png"))?;
    }
    view.simulate_event(ModifiersChangedEvent {
        modifiers,
        ..Default::default()
    });
    frame(&mut app, "Release the copy modifier while dragging")?;
    assert!(view.debug_bounds("sheet-copy-drag-address-D2").is_none());
    view.simulate_event(ModifiersChangedEvent {
        modifiers: copy,
        ..Default::default()
    });
    frame(&mut app, "Hold the copy modifier again")?;
    assert!(view.debug_bounds("sheet-copy-drag-address-D2").is_some());
    let formula_bar = view.debug_bounds("sheets-formula-bar").unwrap().center();
    view.simulate_mouse_move(formula_bar, MouseButton::Left, copy);
    frame(&mut app, "Hide the copy marker outside the grid")?;
    assert!(view.debug_bounds("sheet-copy-drag-address-D2").is_none());
    view.simulate_mouse_move(d2.center(), MouseButton::Left, copy);
    frame(&mut app, "Restore the copy marker on return to the grid")?;
    assert!(view.debug_bounds("sheet-copy-drag-address-D2").is_some());
    view.simulate_mouse_up(d2.center(), MouseButton::Left, copy);
    frame(&mut app, "Drop the copied cell")?;
    assert!(view.debug_bounds("sheet-copy-drag-address-D2").is_none());
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell(0, 1, 3).unwrap().formula.as_deref(), Some("C2*2"));
        assert_eq!(book.cell(0, 0, 1).unwrap().formula.as_deref(), Some("A1*2"));
    });
    drag(
        &mut view,
        &mut app,
        &mut frame,
        point(d2.center().x, d2.top() + px(1.)),
        b5.center() + point(px(0.), b5.size.height),
        modifiers,
        "Move the copied cell",
    )?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell(0, 5, 1).unwrap().formula.as_deref(), Some("C2*2"));
        assert_eq!(book.cell(0, 0, 2).unwrap().formula.as_deref(), Some("$B$6"));
        assert!(book.cell(0, 1, 3).unwrap().formula.is_none());
        assert_eq!(book.resolved_cell_style(0, 1, 3).unwrap().num_fmt_id, 7);
    });

    let j4 = view.debug_bounds("sheet-cell-J4").unwrap();
    let j8 = view.debug_bounds("sheet-cell-J8").unwrap();
    let shift = Modifiers {
        shift: true,
        ..modifiers
    };
    view.simulate_click(j4.center(), modifiers);
    frame(&mut app, "Select the cell to insert")?;
    drag_to(
        &mut view,
        &mut app,
        &mut frame,
        point(j4.center().x, j4.top() + px(1.)),
        j8.center(),
        shift,
        "Shift-drag to the insertion line",
    )?;
    if let Some(output) = &output {
        app.capture_screenshot(window)?
            .save(output.join("shift-drag.png"))?;
    }
    view.simulate_mouse_up(j8.center(), MouseButton::Left, shift);
    frame(&mut app, "Insert before J8 and close the gap at J4")?;
    app.update(|cx| {
        let view = editor.read(cx);
        let book = view.workbook_session().unwrap();
        assert_eq!(book.cell(0, 3, 9).unwrap().value.unwrap().text, "Close gap");
        assert_eq!(
            book.cell(0, 6, 9).unwrap().value.unwrap().text,
            "Insert here"
        );
        assert_eq!(
            book.cell(0, 7, 9).unwrap().value.unwrap().text,
            "Keep below"
        );
        assert_eq!(view.selection, Some(Target::Cell(0, 6, 9)));
        assert_eq!(book.cell(0, 0, 7).unwrap().formula.as_deref(), Some("$J$4"));
        assert_eq!(
            book.cell(0, 4, 9).unwrap().formula.as_deref(),
            Some("LEN(J4)")
        );
        assert_eq!(
            book.cell(0, 2, 7).unwrap().formula.as_deref(),
            Some("LEN(J6)")
        );
    });
    if let Some(output) = &output {
        app.capture_screenshot(window)?
            .save(output.join("shift-drag-inserted.png"))?;
    }
    view.update(|w, cx| editor.update(cx, |view, cx| view.step_history(false, w, cx)));
    frame(&mut app, "Undo the whole Shift-drag move")?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(
            book.cell(0, 3, 9).unwrap().value.unwrap().text,
            "Insert here"
        );
        assert_eq!(book.cell(0, 4, 9).unwrap().value.unwrap().text, "Close gap");
        assert_eq!(book.cell(0, 0, 7).unwrap().formula.as_deref(), Some("$J$5"));
    });

    let j6 = view.debug_bounds("sheet-cell-J6").unwrap();
    let shift_copy = Modifiers {
        shift: true,
        ..copy
    };
    view.simulate_click(j4.center(), modifiers);
    frame(&mut app, "Select J4 for Shift-copy")?;
    drag(
        &mut view,
        &mut app,
        &mut frame,
        point(j4.center().x, j4.top() + px(1.)),
        j6.center(),
        shift_copy,
        "Insert a copy and shift the cells below",
    )?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(
            book.cell(0, 3, 9).unwrap().value.unwrap().text,
            "Insert here"
        );
        assert_eq!(
            book.cell(0, 5, 9).unwrap().value.unwrap().text,
            "Insert here"
        );
        assert_eq!(
            book.cell(0, 6, 9).unwrap().formula.as_deref(),
            Some("LEN(J5)")
        );
        assert_eq!(
            book.cell(0, 1, 7).unwrap().formula.as_deref(),
            Some("LEN(J9)")
        );
        assert_eq!(
            book.cell(0, 2, 7).unwrap().formula.as_deref(),
            Some("LEN(J8)")
        );
    });

    let i1 = view.debug_bounds("sheet-cell-I1").unwrap();
    let i4 = view.debug_bounds("sheet-cell-I4").unwrap();
    let i8 = view.debug_bounds("sheet-cell-I8").unwrap();
    let header_y = view
        .debug_bounds("sheet-column-headers")
        .unwrap()
        .center()
        .y;
    view.simulate_click(i1.center(), modifiers);
    frame(&mut app, "Select the fill source")?;
    let handle = view.debug_bounds("sheet-fill-handle").unwrap().center();
    drag_to(
        &mut view,
        &mut app,
        &mut frame,
        handle,
        i4.center(),
        modifiers,
        "Preview filling through I4",
    )?;
    view.simulate_mouse_up(point(i1.center().x, header_y), MouseButton::Left, modifiers);
    frame(&mut app, "Release over the header to cancel the fill")?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert!(book.cell(0, 3, 8).unwrap().value.is_none());
    });
    let handle = view.debug_bounds("sheet-fill-handle").unwrap().center();
    drag_to(
        &mut view,
        &mut app,
        &mut frame,
        handle,
        i4.center(),
        modifiers,
        "Extend the outline with the fill handle",
    )?;
    if let Some(output) = &output {
        app.capture_screenshot(window)?
            .save(output.join("fill-drag.png"))?;
    }
    view.simulate_mouse_up(i8.center(), MouseButton::Left, modifiers);
    frame(&mut app, "Release at I8 to fill through the release point")?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell(0, 7, 8).unwrap().value.unwrap().text, "12");
    });

    view.simulate_mouse_down(e1.center(), MouseButton::Left, modifiers);
    view.simulate_mouse_up(f1.center(), MouseButton::Left, modifiers);
    frame(&mut app, "Release at F1 to select both numbers")?;
    app.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(view.sheets.grid.selection_end(), Some((0, 5)));
    });
    let fill_handle = view.debug_bounds("sheet-fill-handle").unwrap().center();
    drag(
        &mut view,
        &mut app,
        &mut frame,
        fill_handle,
        g1.center(),
        modifiers,
        "Extend the numeric series",
    )?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert_eq!(book.cell(0, 0, 6).unwrap().value.unwrap().text, "20");
    });
    let fill_options = view
        .debug_bounds("sheet-autofill-options")
        .unwrap()
        .center();
    view.simulate_click(fill_options, modifiers);
    frame(&mut app, "Choose an AutoFill mode")?;
    if let Some(output) = &output {
        app.capture_screenshot(window)?
            .save(output.join("autofill-options.png"))?;
    }
    view.simulate_keystrokes("escape");
    frame(&mut app, "Keep the numeric series")?;

    view.simulate_click(a1.center(), modifiers);
    view.update(|w, cx| editor.update(cx, |view, cx| SheetTool::FormatPainter.invoke(view, w, cx)));
    frame(&mut app, "Choose Format Painter")?;
    let f2 = view.debug_bounds("sheet-cell-F2").unwrap();
    view.simulate_mouse_down(e1.center(), MouseButton::Left, modifiers);
    view.simulate_mouse_up(f2.center(), MouseButton::Left, modifiers);
    frame(
        &mut app,
        "Paint the whole E1:F2 range through the release point",
    )?;
    app.update(|cx| {
        let view = editor.read(cx);
        let book = view.workbook_session().unwrap();
        assert_eq!(
            book.resolved_cell_style(0, 0, 4).unwrap().fill,
            Some(0xffe8a3)
        );
        assert_eq!(
            book.resolved_cell_style(0, 1, 5).unwrap().fill,
            Some(0xffe8a3)
        );
        assert_eq!(book.cell(0, 0, 4).unwrap().value.unwrap().text, "10");
        assert!(!view.sheets.grid.format_painter_active());
    });

    let g3 = view.debug_bounds("sheet-cell-G3").unwrap();
    let g4 = view.debug_bounds("sheet-cell-G4").unwrap();
    view.simulate_click(g4.center(), modifiers);
    frame(&mut app, "Select the cell beside the merged range")?;
    let handle = view.debug_bounds("sheet-fill-handle").unwrap().center();
    drag(
        &mut view,
        &mut app,
        &mut frame,
        handle,
        i4.center(),
        modifiers,
        "A fill that crosses a merge leaves the cells intact",
    )?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert!(book.cell(0, 3, 7).unwrap().value.is_none());
        assert_eq!(book.cell(0, 3, 8).unwrap().value.unwrap().text, "12");
    });
    let h4 = view.debug_bounds("sheet-cell-H4").unwrap();
    view.simulate_click(h4.center(), modifiers);
    frame(&mut app, "A merged source has no fill handle")?;
    assert!(view.debug_bounds("sheet-fill-handle").is_none());

    view.update(|_, cx| {
        editor.update(cx, |view, cx| {
            view.sheets
                .grid
                .set_border_draw_mode(BorderDrawMode::Outline);
            cx.notify();
        })
    });
    frame(&mut app, "Choose the border drawing tool")?;
    drag(
        &mut view,
        &mut app,
        &mut frame,
        g3.center(),
        i4.center(),
        modifiers,
        "Draw a border around the entire merged cell",
    )?;
    app.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        assert!(
            book.resolved_cell_style(0, 3, 7)
                .unwrap()
                .borders
                .bottom
                .is_some()
        );
        assert!(
            book.resolved_cell_style(0, 4, 8)
                .unwrap()
                .borders
                .right
                .is_some()
        );
    });
    view.simulate_keystrokes("escape");
    frame(&mut app, "Exit border drawing")?;

    view.simulate_click(g1.center(), modifiers);
    view.simulate_keystrokes("f2");
    view.update(|w, cx| {
        editor.update(cx, |view, cx| {
            view.input.update(cx, |input, cx| {
                input.set_value("=SUM()", w, cx);
                input.set_cursor_position(Position::new(0, 5), w, cx);
            });
        })
    });
    frame(&mut app, "Edit a formula in G1")?;
    view.simulate_mouse_down(a1.center(), MouseButton::Left, modifiers);
    if output.is_some() {
        for _ in 0..24 {
            frame(&mut app, "Hold the mouse button to pick A1")?;
        }
    }
    view.simulate_mouse_up(a1.center(), MouseButton::Left, modifiers);
    frame(&mut app, "Pick reference A1")?;
    if output.is_some() {
        app.advance_clock(Duration::from_millis(400));
        frame(&mut app, "A1 continues to animate after release")?;
    }
    let a2 = view.debug_bounds("sheet-cell-A2").unwrap();
    let a3 = view.debug_bounds("sheet-cell-A3").unwrap();
    drag_to(
        &mut view,
        &mut app,
        &mut frame,
        a1.bottom_right() - point(px(2.), px(2.)),
        a2.center(),
        modifiers,
        "Resize the formula reference to A1:A2",
    )?;
    view.simulate_mouse_up(a3.center(), MouseButton::Left, modifiers);
    frame(&mut app, "Release at A3 to extend the formula reference")?;
    app.update(|cx| {
        assert_eq!(
            editor.read(cx).input.read(cx).value().as_str(),
            "=SUM(A1:A3)"
        )
    });
    drag(
        &mut view,
        &mut app,
        &mut frame,
        point(a1.right() - px(1.), a1.center().y),
        b1.center(),
        modifiers,
        "Move the formula reference to B1:B3",
    )?;
    app.update(|cx| {
        assert_eq!(
            editor.read(cx).input.read(cx).value().as_str(),
            "=SUM(B1:B3)"
        );
        assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 0, 6)));
    });
    drag_to(
        &mut view,
        &mut app,
        &mut frame,
        point(b1.right() - px(1.), b1.center().y),
        a1.center(),
        modifiers,
        "Preview moving the reference back to column A",
    )?;
    view.simulate_mouse_up(point(a1.center().x, header_y), MouseButton::Left, modifiers);
    frame(
        &mut app,
        "Release over the header to leave the formula reference in column B",
    )?;
    app.update(|cx| {
        assert_eq!(
            editor.read(cx).input.read(cx).value().as_str(),
            "=SUM(B1:B3)"
        );
    });

    view.update(|w, cx| {
        editor.update(cx, |view, cx| {
            view.input.update(cx, |input, cx| {
                input.set_value("=SUM(B1:B2)+$D$2", w, cx);
            });
        })
    });
    frame(&mut app, "Highlight references already in a formula")?;
    let corners = [
        "sheet-reference-0-corner-0",
        "sheet-reference-0-corner-1",
        "sheet-reference-0-corner-2",
        "sheet-reference-0-corner-3",
    ]
    .map(|selector| view.debug_bounds(selector).unwrap());
    for corner in corners {
        assert_eq!(corner.size, size(px(8.), px(8.)));
    }
    assert_eq!(corners[0].center(), b1.origin);
    assert_eq!(corners[1].center(), b1.top_right());
    assert!(view.debug_bounds("sheet-reference-1-corner-0").is_some());
    if let Some(output) = &output {
        app.capture_screenshot(window)?
            .save(output.join("uniform-reference-selectors.png"))?;
    }
    let c1 = view.debug_bounds("sheet-cell-C1").unwrap();
    drag(
        &mut view,
        &mut app,
        &mut frame,
        corners[1].center(),
        c1.center(),
        modifiers,
        "Resize a typed reference from the top corner",
    )?;
    let e3 = view.debug_bounds("sheet-cell-E3").unwrap();
    drag(
        &mut view,
        &mut app,
        &mut frame,
        point(d2.right() - px(1.), d2.center().y),
        e3.center(),
        modifiers,
        "Move a typed absolute reference",
    )?;
    app.update(|cx| {
        assert_eq!(
            editor.read(cx).input.read(cx).value().as_str(),
            "=SUM(B1:C2)+$E$3"
        );
    });
    view.update(|w, cx| {
        editor.update(cx, |view, cx| {
            view.input.update(cx, |input, cx| {
                input.set_value("=SUM()", w, cx);
                input.set_cursor_position(Position::new(0, 5), w, cx);
            });
        })
    });
    frame(&mut app, "Use headers to pick a whole-column reference")?;
    let header_y = view
        .debug_bounds("sheet-column-headers")
        .unwrap()
        .center()
        .y;
    drag(
        &mut view,
        &mut app,
        &mut frame,
        point(b1.center().x, header_y),
        point(d2.center().x, header_y),
        modifiers,
        "Pick columns B through D",
    )?;
    app.update(|cx| {
        assert_eq!(editor.read(cx).input.read(cx).value().as_str(), "=SUM(B:D)");
    });

    view.update(|w, cx| {
        editor.update(cx, |view, cx| {
            view.input.update(cx, |input, cx| {
                input.set_value("=", w, cx);
                input.set_cursor_position(Position::new(0, 1), w, cx);
            });
        })
    });
    let mut show_pick = |app: &mut HeadlessAppContext, label: &str, frames| {
        for _ in 0..if output.is_some() { frames } else { 1 } {
            frame(app, label)?;
        }
        Ok::<_, anyhow::Error>(())
    };
    show_pick(&mut app, "Start a new formula", 24)?;
    view.simulate_click(a1.center(), modifiers);
    show_pick(&mut app, "A1 animates after the click", 36)?;
    view.update(|w, cx| {
        let book = editor.read(cx);
        assert_eq!(book.input.read(cx).value().as_str(), "=A1");
        let overlays = book.reference_overlays(0, w, cx);
        assert_eq!(overlays.len(), 1);
        assert!(overlays[0].animation_started.is_some());
    });
    view.simulate_input("+");
    show_pick(&mut app, "Typing + makes A1 solid", 36)?;
    view.update(|w, cx| {
        let book = editor.read(cx);
        assert_eq!(book.input.read(cx).value().as_str(), "=A1+");
        let overlays = book.reference_overlays(0, w, cx);
        assert_eq!(overlays.len(), 1);
        assert!(overlays[0].animation_started.is_none());
    });
    view.simulate_click(d2.center(), modifiers);
    show_pick(&mut app, "D2 animates and A1 stays solid", 49)?;
    view.update(|w, cx| {
        let book = editor.read(cx);
        assert_eq!(book.input.read(cx).value().as_str(), "=A1+D2");
        let overlays = book.reference_overlays(0, w, cx);
        assert_eq!(overlays.len(), 2);
        assert_eq!(overlays[0].color_index, 0);
        assert!(overlays[0].animation_started.is_none());
        assert_eq!(overlays[1].color_index, 1);
        assert!(overlays[1].animation_started.is_some());
    });
    view.simulate_keystrokes("enter");
    show_pick(&mut app, "Enter removes the reference outlines", 26)?;
    view.update(|w, cx| {
        assert!(editor.read(cx).reference_overlays(0, w, cx).is_empty());
    });
    Ok(())
}
