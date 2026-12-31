use std::{path::PathBuf, sync::Arc};

use gpui::{
    AppContext as _, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, px, size,
};
use gpui_component::Root;

use super::{OfficeView, SheetTool, Target};

#[test]
fn sheet_merge_menu_shows_warning_only_on_icon_hover() -> anyhow::Result<()> {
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
    Ok(())
}
