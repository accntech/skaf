use std::{path::PathBuf, sync::Arc};

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px, size,
};

use super::{MIN_SHEET_CANVAS_WIDTH, OfficeView};
use crate::{PreparedOffice, Root};

const WORKBOOK_DIVIDER: &str = "sheets-navigation-divider";
const TOOLS_DIVIDER: &str = "sheets-inspector-divider";
const FORMULA_BAR: &str = "sheets-formula-bar";

#[test]
fn sheet_sidebars_resize_from_their_dividers() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_SIDEBAR_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("Workbook navigation.xlsx");
    std::fs::write(
        &path,
        include_bytes!("../../../testdata/workbook-navigator.xlsx"),
    )?;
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
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(1100.), px(680.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(false),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let book = cx.new(|cx| {
                let mut book = OfficeView::workbook_tab(Some(prepared), w, cx);
                book.show_navigation = true;
                book.show_inspector = true;
                book
            });
            editor = Some(book.clone());
            cx.new(|cx| Root::new(book, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut app = TestAppContext::single();
    app.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &app);
    let draw = |cx: &mut HeadlessAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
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

    draw(&mut cx)?;
    capture(&mut cx)?;
    let initial_right = view.debug_bounds(FORMULA_BAR).unwrap().right();
    for (divider, x, left, right) in [
        (WORKBOOK_DIVIDER, 330., px(330.), initial_right),
        (TOOLS_DIVIDER, 700., px(330.), px(700.)),
    ] {
        let from = view.debug_bounds(divider).unwrap().center();
        let modifiers = Modifiers::default();
        view.simulate_mouse_move(from, None, modifiers);
        view.simulate_mouse_down(from, MouseButton::Left, modifiers);
        for step in 1..=8 {
            let offset = (px(x) - from.x) * (step as f32 / 8.);
            view.simulate_mouse_move(point(from.x + offset, from.y), MouseButton::Left, modifiers);
            draw(&mut cx)?;
            capture(&mut cx)?;
        }
        view.simulate_mouse_up(point(px(x), from.y), MouseButton::Left, modifiers);
        draw(&mut cx)?;
        capture(&mut cx)?;
        let canvas = view.debug_bounds(FORMULA_BAR).unwrap();
        assert_eq!((canvas.left(), canvas.right()), (left, right));
        view.update(|w, cx| {
            assert_eq!(
                editor
                    .read(cx)
                    .document_strip_width(w.viewport_size().width),
                canvas.size.width
            );
        });
    }

    for (button, divider) in [
        ("office-toggle-navigation", WORKBOOK_DIVIDER),
        ("office-toggle-inspector", TOOLS_DIVIDER),
    ] {
        let original = view.debug_bounds(divider).unwrap();
        for opening in [false, true] {
            let position = view.debug_bounds(button).unwrap().center();
            view.simulate_click(position, Modifiers::default());
            draw(&mut cx)?;
            assert_eq!(view.debug_bounds(divider), opening.then_some(original));
        }
    }

    view.simulate_resize(size(px(650.), px(680.)));
    draw(&mut cx)?;
    assert_eq!(
        view.debug_bounds(FORMULA_BAR).unwrap().size.width,
        px(MIN_SHEET_CANVAS_WIDTH)
    );
    view.simulate_resize(size(px(500.), px(680.)));
    draw(&mut cx)?;
    assert!(view.debug_bounds(WORKBOOK_DIVIDER).is_none());
    assert!(view.debug_bounds(TOOLS_DIVIDER).is_none());
    assert_eq!(view.debug_bounds(FORMULA_BAR).unwrap().size.width, px(500.));
    let compact_toggle = view
        .debug_bounds("office-toggle-navigation")
        .unwrap()
        .center();
    view.simulate_click(compact_toggle, Modifiers::default());
    draw(&mut cx)?;
    let compact_panel = view.debug_bounds("office-navigation-panel").unwrap();
    assert_eq!(compact_panel.size.width, px(500.));
    assert!(compact_panel.top() > view.debug_bounds(FORMULA_BAR).unwrap().bottom());

    view.simulate_resize(size(px(1100.), px(680.)));
    draw(&mut cx)?;
    let canvas = view.debug_bounds(FORMULA_BAR).unwrap();
    assert_eq!((canvas.left(), canvas.right()), (px(330.), px(700.)));
    Ok(())
}
