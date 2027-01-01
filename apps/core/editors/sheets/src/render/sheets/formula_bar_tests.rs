use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AnyWindowHandle, AppContext as _, Focusable as _, HeadlessAppContext, KeyUpEvent, Keystroke,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, TestAppContext,
    TouchDragEvent, TouchPhase, VisualTestContext, point, px, size,
};

use super::{FORMULA_BAR_MIN, FORMULA_BAR_STEP, NAME_BOX_MIN_WIDTH};
use crate::{OfficeView, PreparedOffice, Root, Target};
use skaf_sheets_engine::{CellValue, WorkbookSession};

fn render(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> anyhow::Result<()> {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    Ok(())
}

#[test]
fn formula_bar_handoff_preserves_the_draft_and_formats_plain_values() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEETS_CELL_EDIT_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("Cell editing.xlsx");
    let mut workbook = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    workbook.set_cell(0, 0, 0, CellValue::Number(12.))?;
    workbook.set_cell(0, 1, 0, CellValue::Number(4.))?;
    std::fs::write(&path, workbook.save_bytes()?)?;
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
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(1440.), px(470.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(true),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let book = cx.new(|cx| {
                let mut book = OfficeView::workbook_tab(Some(prepared), w, cx);
                book.show_navigation = false;
                book.show_inspector = false;
                book
            });
            editor = Some(book.clone());
            cx.new(|cx| Root::new(book, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    render(&mut cx, window)?;
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selector_app);
    let click = |cx: &mut HeadlessAppContext,
                 visual: &mut VisualTestContext,
                 selector: &'static str|
     -> anyhow::Result<()> {
        let position = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector}"))
            .center();
        cx.update_window(window, |_, w, cx| {
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        })?;
        render(cx, window)
    };
    let keys = |cx: &mut HeadlessAppContext, keys: &'static str| -> anyhow::Result<()> {
        for key in keys.split_whitespace() {
            cx.update_window(window, |_, w, cx| {
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            })?;
            render(cx, window)?;
        }
        Ok(())
    };
    let mut frame = 0;
    let mut capture = |cx: &mut HeadlessAppContext, count: usize| -> anyhow::Result<()> {
        if let Some(output) = &output {
            for _ in 0..count {
                cx.advance_clock(Duration::from_nanos(41_666_667));
                cx.update_window(window, |_, w, cx| w.simulate_next_frame(cx))?;
                render(cx, window)?;
                cx.capture_screenshot(window)?
                    .save(output.join(format!("{frame:03}.png")))?;
                frame += 1;
            }
        }
        Ok(())
    };

    click(&mut cx, &mut visual, "sheet-cell-C4")?;
    keys(&mut cx, "a b")?;
    capture(&mut cx, 14)?;
    click(&mut cx, &mut visual, "sheets-bold")?;
    click(&mut cx, &mut visual, "sheets-italic")?;
    click(&mut cx, &mut visual, "sheets-underline")?;
    click(&mut cx, &mut visual, "sheets-font")?;
    keys(&mut cx, "c o u r i e r space n e w enter")?;
    click(&mut cx, &mut visual, "sheets-font-size-options")?;
    click(&mut cx, &mut visual, "sheets-font-size-option-7")?;
    click(&mut cx, &mut visual, "sheets-grow-font")?;
    click(&mut cx, &mut visual, "sheets-shrink-font")?;
    click(&mut cx, &mut visual, "sheets-font-color")?;
    capture(&mut cx, 14)?;
    cx.update_window(window, |_, w, cx| {
        let view = editor.read(cx);
        assert!(view.sheets.grid.inline_active());
        assert!(view.input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(view.input.read(cx).value().as_str(), "ab");
        let style = view
            .workbook_session()
            .unwrap()
            .resolved_cell_style(0, 3, 2)
            .unwrap();
        assert!(style.font.bold && style.font.italic && style.font.underline);
        assert_eq!(style.font.family.as_deref(), Some("Courier New"));
        assert_eq!(style.font.size_pt, Some(18.));
        assert_eq!(style.font.color, Some(0xff0000));
        assert!(
            view.value(Target::Cell(0, 3, 2))
                .is_none_or(|cell| cell.text.is_empty())
        );
    })?;
    click(&mut cx, &mut visual, "sheets-focus-formula")?;
    assert!(visual.debug_bounds("sheet-inline-edit").is_none());
    keys(&mut cx, "c")?;
    capture(&mut cx, 14)?;
    keys(&mut cx, "enter")?;
    cx.update(|cx| {
        assert_eq!(
            editor.read(cx).value(Target::Cell(0, 3, 2)).unwrap().text,
            "abc"
        );
    });

    click(&mut cx, &mut visual, "sheet-cell-C5")?;
    keys(&mut cx, "= a 1 + a 2")?;
    click(&mut cx, &mut visual, "sheets-bold")?;
    cx.update_window(window, |_, w, cx| {
        let view = editor.read(cx);
        assert!(view.editing_formula(w, cx));
        let input = view.input.read(cx);
        let spans = input
            .decorations()
            .iter()
            .map(|d| d.range.clone())
            .collect::<Vec<_>>();
        assert_eq!(spans, [1..3, 4..6]);
        assert_ne!(
            input.decorations()[0].style.color,
            input.decorations()[1].style.color
        );
        assert!(
            !view
                .workbook_session()
                .unwrap()
                .resolved_cell_style(0, 4, 2)
                .is_some_and(|style| style.font.bold)
        );
    })?;
    capture(&mut cx, 24)?;
    cx.update_window(window, |_, _, cx| {
        cx.set_reduce_motion(true);
        editor.update(cx, |_, cx| cx.notify());
    })?;
    capture(&mut cx, 10)?;
    cx.update_window(window, |_, _, cx| {
        cx.set_reduce_motion(false);
        editor.update(cx, |_, cx| cx.notify());
    })?;
    render(&mut cx, window)?;
    click(&mut cx, &mut visual, "sheets-focus-formula")?;
    keys(&mut cx, "backspace backspace")?;
    click(&mut cx, &mut visual, "sheet-cell-A2")?;
    cx.update(|cx| {
        assert_eq!(
            editor.read(cx).input.read(cx).value().to_uppercase(),
            "=A1+A2"
        );
    });
    capture(&mut cx, 18)?;
    keys(&mut cx, "enter")?;
    cx.update_window(window, |_, w, cx| {
        let view = editor.read(cx);
        assert_eq!(view.value(Target::Cell(0, 4, 2)).unwrap().text, "16");
        assert!(view.input.read(cx).decorations().is_empty());
        assert!(view.reference_overlays(0, w, cx).is_empty());
    })?;
    capture(&mut cx, 14)?;
    click(&mut cx, &mut visual, "sheet-cell-C5")?;
    keys(&mut cx, "f2")?;
    click(&mut cx, &mut visual, "sheets-focus-formula")?;
    keys(&mut cx, "backspace escape")?;
    cx.update_window(window, |_, w, cx| {
        let view = editor.read(cx);
        assert!(view.sheets.grid.is_focused(w));
        assert_eq!(view.input.read(cx).value().to_uppercase(), "=A1+A2");
        assert!(view.input.read(cx).decorations().is_empty());
    })?;
    Ok(())
}

#[test]
fn formula_bar_resizes_without_changing_the_selection_or_draft() -> anyhow::Result<()> {
    const DRAFT: &str = "=ROUND(\n    C4*1.12, 2)";
    let output = std::env::var_os("SKAF_SHEETS_FORMULA_RESIZE_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let target = Target::Cell(0, 4, 2);
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(460.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(true),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let book = cx.new(|cx| {
                let mut book = OfficeView::workbook_tab(None, w, cx);
                book.show_navigation = false;
                book.show_inspector = false;
                book
            });
            editor = Some(book.clone());
            cx.new(|cx| Root::new(book, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    render(&mut cx, window)?;
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |book, cx| {
            book.select(target, w, cx);
            assert_eq!(book.selection, Some(target));
            book.input
                .update(cx, |input, cx| input.set_value(DRAFT, w, cx));
        });
    })?;
    render(&mut cx, window)?;
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selector_app);
    let bar_height =
        |view: &mut VisualTestContext| view.debug_bounds("sheets-formula-bar").unwrap().size.height;
    let mut frame = 0;
    let mut capture = |cx: &mut HeadlessAppContext| -> anyhow::Result<()> {
        if let Some(output) = &output {
            cx.capture_screenshot(window)?
                .save(output.join(format!("{frame:03}.png")))?;
            frame += 1;
        }
        Ok(())
    };
    let dispatch = |cx: &mut HeadlessAppContext, event: PlatformInput| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| w.dispatch_event(event, cx))?;
        render(cx, window)
    };
    let key = |cx: &mut HeadlessAppContext, key: &'static str| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| {
            let keystroke = Keystroke::parse(key).unwrap();
            w.dispatch_keystroke(keystroke.clone(), cx);
            w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        })?;
        render(cx, window)
    };
    assert_eq!(bar_height(&mut visual), FORMULA_BAR_MIN);
    let function = visual.debug_bounds("sheets-insert-function").unwrap();
    let field = visual.debug_bounds("sheets-formula-field").unwrap();
    assert_eq!(field.left() - function.right(), px(4.));
    let divider = visual.debug_bounds("sheets-formula-resize").unwrap();
    let start = point(divider.center().x, divider.bottom() - px(1.));
    capture(&mut cx)?;
    dispatch(
        &mut cx,
        PlatformInput::MouseDown(MouseDownEvent {
            position: start,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
    )?;
    capture(&mut cx)?;
    let drag_steps = 24;
    let drag_step = px(8.);
    for step in 1..=drag_steps {
        dispatch(
            &mut cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(start.x, start.y + drag_step * step as f32),
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            }),
        )?;
        capture(&mut cx)?;
    }
    let drag_distance = drag_step * drag_steps as f32;
    let restored_height = FORMULA_BAR_MIN + drag_distance;
    assert_eq!(bar_height(&mut visual), restored_height);
    let end = point(start.x + px(80.), start.y + drag_distance);
    dispatch(
        &mut cx,
        PlatformInput::MouseUp(MouseUpEvent {
            position: end,
            button: MouseButton::Left,
            click_count: 1,
            modifiers: Default::default(),
        }),
    )?;
    assert_eq!(
        visual
            .debug_bounds("sheets-formula-resize-line")
            .unwrap()
            .size
            .height,
        px(1.)
    );
    capture(&mut cx)?;

    let toggle = visual
        .debug_bounds("sheets-formula-expand")
        .unwrap()
        .center();
    dispatch(
        &mut cx,
        PlatformInput::MouseDown(MouseDownEvent {
            position: toggle,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
    )?;
    dispatch(
        &mut cx,
        PlatformInput::MouseUp(MouseUpEvent {
            position: toggle,
            button: MouseButton::Left,
            click_count: 1,
            modifiers: Default::default(),
        }),
    )?;
    assert_eq!(bar_height(&mut visual), FORMULA_BAR_MIN);
    key(&mut cx, "space")?;
    assert_eq!(bar_height(&mut visual), restored_height);
    capture(&mut cx)?;

    key(&mut cx, "tab")?;
    cx.update_window(window, |_, w, cx| {
        assert!(editor.read(cx).sheets.formula_resize_focus.is_focused(w));
    })?;
    assert_eq!(
        visual
            .debug_bounds("sheets-formula-resize-line")
            .unwrap()
            .size
            .height,
        px(3.)
    );
    capture(&mut cx)?;
    key(&mut cx, "down")?;
    assert_eq!(bar_height(&mut visual), restored_height + FORMULA_BAR_STEP);
    capture(&mut cx)?;
    key(&mut cx, "home")?;
    assert_eq!(bar_height(&mut visual), FORMULA_BAR_MIN);
    capture(&mut cx)?;
    for final_phase in [TouchPhase::Cancelled, TouchPhase::Ended] {
        for (phase, offset) in [
            (TouchPhase::Started, 0.),
            (TouchPhase::Moved, 32.),
            (final_phase, 32.),
        ] {
            dispatch(
                &mut cx,
                PlatformInput::TouchDrag(TouchDragEvent {
                    phase,
                    start_position: start,
                    position: point(start.x, start.y + px(offset)),
                }),
            )?;
        }
        let delta = if final_phase == TouchPhase::Ended {
            px(32.)
        } else {
            px(0.)
        };
        assert_eq!(bar_height(&mut visual), FORMULA_BAR_MIN + delta);
    }
    cx.update_window(window, |_, _, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.selection, Some(target));
        assert_eq!(editor.input.read(cx).value().as_ref(), DRAFT);
        assert!(editor.sheets.formula_resize_origin.is_none());
    })?;
    Ok(())
}

#[test]
fn name_box_drag_resizes_without_disrupting_formula_editing() -> anyhow::Result<()> {
    const DRAFT: &str = "=ROUND(C4*1.12, 2)";
    let output = std::env::var_os("SKAF_SHEETS_NAME_BOX_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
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
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(640.), px(420.)), |w, cx| {
            let book = cx.new(|cx| {
                let mut book = OfficeView::workbook_tab(None, w, cx);
                book.show_navigation = false;
                book.show_inspector = false;
                book
            });
            editor = Some(book.clone());
            cx.new(|cx| Root::new(book, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let target = Target::Cell(0, 23, 4);
    render(&mut cx, window)?;
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |book, cx| {
            book.select(target, w, cx);
            assert_eq!(book.selection, Some(target));
            book.input.update(cx, |input, cx| {
                input.set_value(DRAFT, w, cx);
                input.focus(w, cx);
            });
        });
    })?;
    render(&mut cx, window)?;
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &selector_app);
    let name_width =
        |view: &mut VisualTestContext| view.debug_bounds("sheets-formula-name").unwrap().size.width;
    let formula_width = |view: &mut VisualTestContext| {
        view.debug_bounds("sheets-formula-field")
            .unwrap()
            .size
            .width
    };
    let handle = |view: &mut VisualTestContext| {
        view.debug_bounds("sheets-name-box-resize")
            .unwrap()
            .center()
    };
    let dispatch = |cx: &mut HeadlessAppContext, event: PlatformInput| -> anyhow::Result<()> {
        cx.update_window(window, |_, w, cx| w.dispatch_event(event, cx))?;
        render(cx, window)
    };
    let press = |cx: &mut HeadlessAppContext, position| {
        dispatch(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        )
    };
    let move_pointer = |cx: &mut HeadlessAppContext, position, pressed_button| {
        dispatch(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button,
                modifiers: Default::default(),
            }),
        )
    };
    let release = |cx: &mut HeadlessAppContext, position| {
        dispatch(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                modifiers: Default::default(),
            }),
        )
    };
    let mut frame = 0;
    let mut capture = |cx: &mut HeadlessAppContext| -> anyhow::Result<()> {
        if let Some(output) = &output {
            cx.capture_screenshot(window)?
                .save(output.join(format!("{frame:03}.png")))?;
            frame += 1;
        }
        Ok(())
    };

    let initial_width = name_width(&mut visual);
    let initial_formula_width = formula_width(&mut visual);
    let start = handle(&mut visual);
    capture(&mut cx)?;
    press(&mut cx, start)?;
    capture(&mut cx)?;
    for delta in (12..=180).step_by(12) {
        move_pointer(
            &mut cx,
            point(start.x + px(delta as f32), start.y),
            Some(MouseButton::Left),
        )?;
        capture(&mut cx)?;
    }
    let wide = name_width(&mut visual);
    assert_eq!(wide, initial_width + px(180.));
    assert_eq!(formula_width(&mut visual), initial_formula_width - px(180.));
    let end = point(start.x + px(180.), start.y + px(40.));
    release(&mut cx, end)?;
    move_pointer(&mut cx, point(end.x + px(40.), end.y), None)?;
    assert_eq!(name_width(&mut visual), wide);
    capture(&mut cx)?;

    visual.simulate_resize(size(px(300.), px(420.)));
    render(&mut cx, window)?;
    assert!(name_width(&mut visual) < wide);
    assert!(formula_width(&mut visual) >= px(50.));
    visual.simulate_resize(size(px(640.), px(420.)));
    render(&mut cx, window)?;
    assert_eq!(name_width(&mut visual), wide);

    let start = handle(&mut visual);
    press(&mut cx, start)?;
    capture(&mut cx)?;
    for delta in (15..=225).step_by(15) {
        move_pointer(
            &mut cx,
            point(start.x - px(delta as f32), start.y),
            Some(MouseButton::Left),
        )?;
        capture(&mut cx)?;
    }
    assert_eq!(name_width(&mut visual), NAME_BOX_MIN_WIDTH);
    release(&mut cx, point(start.x - px(225.), start.y))?;
    capture(&mut cx)?;
    cx.update_window(window, |_, w, cx| {
        let editor = editor.read(cx);
        let input = editor.input.read(cx);
        assert_eq!(editor.selection, Some(target));
        assert_eq!(input.value().as_ref(), DRAFT);
        assert!(input.focus_handle(cx).is_focused(w));
    })?;
    Ok(())
}
