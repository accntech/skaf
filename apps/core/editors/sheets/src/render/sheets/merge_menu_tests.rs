use std::{path::PathBuf, sync::Arc};

use gpui::{
    AppContext as _, AssetSource as _, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, px, size,
};
use gpui_component::Root;
use skaf_sheets_engine::{CellValue, HorizontalAlign, WorkbookSession};

use super::{OfficeView, SheetTool, Target};
use crate::document::Edits;

#[test]
fn sheet_merge_menu_explains_unavailable_actions_and_centers_selection() -> anyhow::Result<()> {
    assert!(
        ui::SolarIcons
            .load("icons/sheet-center-across-selection.svg")?
            .is_some()
    );
    let output = std::env::var_os("SKAF_SHEETS_MERGE_WARNING_CAPTURE").map(PathBuf::from);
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
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx
        .open_window(size(px(1440.), px(620.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(true),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            cx.new(|cx| Root::new(book, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut selectors = TestAppContext::single();
    selectors.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &selectors);
    let frame = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        if let Some(output) = &output {
            cx.capture_screenshot(window)?.save(output.join(name))?;
        }
        Ok(())
    };

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |book, cx| book.select(Target::Cell(0, 0, 0), w, cx));
    })?;
    frame(&mut cx, "00-ribbon.png")?;
    let corner = view.debug_bounds("sheets-merge-center-corner").unwrap();
    view.simulate_click(corner.center(), Modifiers::default());
    frame(&mut cx, "01-menu.png")?;

    let tooltip = "menu-unavailable-tooltip";
    assert!(view.debug_bounds(tooltip).is_none());
    let rows = SheetTool::MERGE_OPTIONS.map(|tool| view.debug_bounds(tool.label()).unwrap());
    assert!(
        rows.windows(2)
            .all(|pair| pair[1].top() - pair[0].top() < px(36.))
    );

    view.simulate_mouse_move(rows[0].center(), None, Modifiers::default());
    frame(&mut cx, "02-label-hover.png")?;
    assert!(view.debug_bounds(tooltip).is_none());

    let warning_icon = view.debug_bounds("menu-warning-0").unwrap();
    view.simulate_mouse_move(warning_icon.center(), None, Modifiers::default());
    frame(&mut cx, "03-icon-hover.png")?;
    let hovered = view
        .debug_bounds(tooltip)
        .expect("Hovering the icon shows the warning");
    assert!(hovered.left() >= warning_icon.right() || hovered.right() <= rows[0].left());

    view.simulate_mouse_move(rows[0].center(), None, Modifiers::default());
    frame(&mut cx, "04-back-to-label.png")?;
    assert!(view.debug_bounds(tooltip).is_none());

    view.simulate_click(rows[0].center(), Modifiers::default());
    view.simulate_keystrokes("enter down");
    frame(&mut cx, "05-disabled.png")?;
    assert!(view.debug_bounds(tooltip).is_none());
    cx.update(|cx| {
        let book = editor.read(cx);
        assert!(
            book.workbook_session()
                .unwrap()
                .sheet_layout(0)
                .unwrap()
                .merges
                .is_empty()
        );
        assert!(book.status.is_none());
    });

    view.simulate_keystrokes("escape");
    frame(&mut cx, "06-closed.png")?;
    assert!(view.debug_bounds(tooltip).is_none());
    assert!(view.debug_bounds(SheetTool::MergeCenter.label()).is_none());

    view.simulate_resize(size(px(480.), px(780.)));
    frame(&mut cx, "07-compact-ribbon.png")?;
    let more = view.debug_bounds("sheets-more").unwrap();
    view.simulate_click(more.center(), Modifiers::default());
    frame(&mut cx, "08-overflow.png")?;
    let merge = view.debug_bounds("submenu-Merge").unwrap();
    view.simulate_mouse_move(merge.center(), None, Modifiers::default());
    frame(&mut cx, "09-overflow-merge.png")?;
    let unmerge = view.debug_bounds(SheetTool::UnmergeCells.label()).unwrap();
    view.simulate_mouse_move(unmerge.center(), None, Modifiers::default());
    frame(&mut cx, "10-overflow-label-hover.png")?;
    assert!(view.debug_bounds(tooltip).is_none());

    let warning_icon = view.debug_bounds("menu-warning-3").unwrap();
    view.simulate_mouse_move(warning_icon.center(), None, Modifiers::default());
    frame(&mut cx, "11-overflow-icon-hover.png")?;
    assert!(view.debug_bounds(tooltip).is_some());

    view.simulate_keystrokes("escape");
    frame(&mut cx, "12-overflow-warning-hidden.png")?;
    assert!(view.debug_bounds(tooltip).is_none());
    assert!(view.debug_bounds(SheetTool::UnmergeCells.label()).is_some());
    let label = SheetTool::CenterAcrossSelection.label();
    assert!(view.debug_bounds(label).is_some());

    view.simulate_keystrokes("escape escape");
    view.simulate_resize(size(px(1440.), px(620.)));
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            let Edits::Workbook(book) = &mut view.opened.as_mut().unwrap().edits else {
                panic!("Expected a workbook");
            };
            book.edit_cell(0, 0, 0, CellValue::Text("Variable Expenses"))
                .unwrap();
            book.edit_cell(0, 1, 0, CellValue::Text("January")).unwrap();
            book.edit_cell(0, 1, 3, CellValue::Text("February"))
                .unwrap();
            view.refresh_input(w, cx);
        });
    })?;
    frame(&mut cx, "13-before-selection.png")?;
    let first = view.debug_bounds("sheet-cell-A1").unwrap().center();
    let last = view.debug_bounds("sheet-cell-F2").unwrap().center();
    view.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(last, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
    frame(&mut cx, "14-selected.png")?;
    cx.update(|cx| {
        assert_eq!(
            editor.read(cx).selected_range().unwrap().dimensions(),
            (2, 6)
        )
    });

    let corner = view
        .debug_bounds("sheets-merge-center-corner")
        .unwrap()
        .center();
    view.simulate_click(corner, Modifiers::default());
    frame(&mut cx, "15-center-across-menu.png")?;
    let item = view.debug_bounds(label).unwrap().center();
    view.simulate_mouse_move(item, None, Modifiers::default());
    frame(&mut cx, "16-center-across-hover.png")?;
    view.simulate_click(item, Modifiers::default());
    frame(&mut cx, "17-centered.png")?;
    cx.update(|cx| -> anyhow::Result<()> {
        let book = editor.read(cx).workbook_session().unwrap();
        let bytes = book.save_bytes()?;
        let reopened = WorkbookSession::open(bytes.clone().into())?;
        for book in [book, &reopened] {
            assert!(book.sheet_layout(0).unwrap().merges.is_empty());
            for row in 0..2 {
                for col in 0..6 {
                    let style = book.resolved_cell_style(0, row, col).unwrap();
                    assert_eq!(
                        style.alignment.horizontal,
                        HorizontalAlign::CenterContinuous
                    );
                }
            }
            assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "Variable Expenses");
            assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "January");
            assert_eq!(book.cell(0, 1, 3)?.value.unwrap().text, "February");
            assert!(book.cell(0, 0, 2)?.value.is_none());
        }
        if let Some(output) = &output {
            std::fs::write(output.join("center-across.xlsx"), bytes)?;
        }
        Ok(())
    })?;

    let cell = view.debug_bounds("sheet-cell-C1").unwrap().center();
    view.simulate_click(cell, Modifiers::default());
    frame(&mut cx, "18-independent-cell.png")?;
    cx.update(|cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 0, 2))));
    let undo = view.debug_bounds("office-undo").unwrap().center();
    view.simulate_click(undo, Modifiers::default());
    frame(&mut cx, "19-undone.png")?;
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        for row in 0..2 {
            for col in 0..6 {
                let alignment = book
                    .resolved_cell_style(0, row, col)
                    .map_or(HorizontalAlign::General, |style| style.alignment.horizontal);
                assert_eq!(alignment, HorizontalAlign::General);
            }
        }
    });

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(Target::Cell(0, 0, 0), w, cx);
            view.sheets.grid.set_selection_end(Some((0, 39)));
        });
    })?;
    frame(&mut cx, "20-wide-selection.png")?;
    let first = view.debug_bounds("sheet-cell-A1").unwrap();
    let second = view.debug_bounds("sheet-cell-B1").unwrap();
    let corner = view
        .debug_bounds("sheets-merge-center-corner")
        .unwrap()
        .center();
    view.simulate_click(corner, Modifiers::default());
    frame(&mut cx, "21-wide-menu.png")?;
    let item = view.debug_bounds(label).unwrap().center();
    view.simulate_click(item, Modifiers::default());
    frame(&mut cx, "22-wide-alignment.png")?;
    let span = view.debug_bounds("sheet-centered-text-0-0").unwrap();
    assert_eq!(span.size.width, (second.left() - first.left()) * 40.);
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(Target::Cell(0, 0, 30), w, cx);
            view.sheets.grid.reveal(0, 30);
        });
    })?;
    frame(&mut cx, "23-wide-scrolled.png")?;
    assert!(view.debug_bounds("sheet-cell-I1").is_none());
    let scrolled = view.debug_bounds("sheet-centered-text-0-0").unwrap();
    assert_eq!(scrolled.size.width, span.size.width);
    Ok(())
}
