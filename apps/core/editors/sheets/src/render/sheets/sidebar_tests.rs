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

#[test]
fn catalog_search_opens_document_properties_and_returns_to_the_query() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_CATALOG_CAPTURE").map(PathBuf::from);
    if let Some(directory) = &output {
        std::fs::create_dir_all(directory)?;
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
        .open_window(size(px(1040.), px(800.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(true),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let book = cx.new(|cx| {
                let mut book = OfficeView::workbook_tab(None, w, cx);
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

    let query = |cx: &mut HeadlessAppContext, value: &'static str| {
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| {
                view.sheets
                    .tools_query
                    .update(cx, |input, cx| input.set_value(value, w, cx));
            });
        })
    };
    let capture = |cx: &mut HeadlessAppContext, filename| -> anyhow::Result<()> {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        if let Some(directory) = &output {
            cx.capture_screenshot(window)?
                .save(directory.join(filename))?;
        }
        Ok(())
    };
    capture(&mut cx, "00-all-tools.png")?;
    assert!(view.debug_bounds("sheets-tools-security").is_some());
    assert!(view.debug_bounds("sheets-tools-view").is_none());
    assert!(view.debug_bounds("sheets-tools-file").is_none());
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.go_to_range((0, 1, 0), (0, 2, crate::document::GRID_COLUMNS - 1), w, cx);
        });
    })?;
    query(&mut cx, "outline")?;
    capture(&mut cx, "01-outline.png")?;
    for selector in [
        "sheets-tools-outline-outline-group",
        "sheets-tools-outline-outline-ungroup",
        "sheets-tools-outline-outline-subtotal",
        "sheets-tools-outline-outline-show-detail",
        "sheets-tools-outline-outline-hide-detail",
    ] {
        assert!(view.debug_bounds(selector).is_some());
    }
    let group = view
        .debug_bounds("sheets-tools-outline-outline-group")
        .unwrap();
    view.simulate_click(group.center(), Modifiers::default());
    capture(&mut cx, "01a-outlined.png")?;
    let hide = view
        .debug_bounds("sheets-tools-outline-outline-hide-detail")
        .unwrap();
    view.simulate_click(hide.center(), Modifiers::default());
    capture(&mut cx, "01b-collapsed.png")?;
    view.update(|_, cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        let layout = book.sheet_layout(0).unwrap();
        assert!(layout.hidden_rows.contains(&1) && layout.hidden_rows.contains(&2));
    });

    query(&mut cx, "document properties")?;
    capture(&mut cx, "02-search.png")?;
    let properties = view.debug_bounds("sheets-tools-document-info").unwrap();
    view.simulate_click(properties.center(), Modifiers::default());
    capture(&mut cx, "03-document-properties.png")?;
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).sheet_document_properties_title(),
            "Document Properties"
        )
    });

    let calculation = view.debug_bounds("sheets-document-property-0").unwrap();
    view.simulate_click(calculation.center(), Modifiers::default());
    capture(&mut cx, "03a-calculation.png")?;
    let manual = view.debug_bounds("sheets-preferences-mode-1").unwrap();
    view.simulate_click(manual.center(), Modifiers::default());
    capture(&mut cx, "03b-manual-calculation.png")?;
    view.update(|_, cx| {
        assert_eq!(
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .calculation_options()
                .mode,
            skaf_sheets_engine::CalculationMode::Manual,
        );
    });
    let iterative = view.debug_bounds("sheets-preferences-iterative").unwrap();
    view.simulate_click(iterative.center(), Modifiers::default());
    capture(&mut cx, "03c-iterative-calculation.png")?;
    let limits = view
        .debug_bounds("sheets-preferences-iteration-limits")
        .unwrap();
    view.simulate_click(limits.center(), Modifiers::default());
    capture(&mut cx, "03d-iteration-limits.png")?;
    assert!(view.debug_bounds("sheets-iteration-limits").is_some());
    view.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    let back = view.debug_bounds("sheets-back-to-tools").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    let back = view.debug_bounds("sheets-back-to-tools").unwrap();
    view.simulate_click(back.center(), Modifiers::default());
    capture(&mut cx, "04-return.png")?;
    assert!(view.debug_bounds("sheets-tools-document-info").is_some());
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).sheets.tools_query.read(cx).value().as_str(),
            "document properties"
        );
    });

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| view.go_to_range((0, 0, 0), (0, 4, 1), w, cx));
    })?;
    for (search, selector, dialog, filename) in [
        (
            "page setup",
            "sheets-tools-page-layout-settings-2",
            "sheets-page-setup",
            "05-page-setup.png",
        ),
        (
            "print titles",
            "sheets-tools-page-layout-printer",
            "sheets-print-titles",
            "06-print-titles.png",
        ),
        (
            "advanced filter",
            "sheets-tools-sort-filter-funnel-advanced",
            "sheets-criteria-filter",
            "07-advanced-filter.png",
        ),
        (
            "data validation",
            "sheets-tools-data-operations-list-checks",
            "sheets-validation",
            "08-validation.png",
        ),
        (
            "insert table",
            "sheets-tools-insert-table",
            "sheets-insert-table",
            "09-table.png",
        ),
        (
            "insert link",
            "sheets-tools-insert-link-2",
            "sheets-insert-link",
            "10-link.png",
        ),
        (
            "subtotal",
            "sheets-tools-outline-outline-subtotal",
            "sheets-subtotal",
            "11-subtotal.png",
        ),
        (
            "scenario manager",
            "sheets-tools-data-list",
            "sheets-scenarios",
            "12-scenarios.png",
        ),
    ] {
        query(&mut cx, search)?;
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        let command = view
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Missing {selector}"));
        view.simulate_click(command.center(), Modifiers::default());
        capture(&mut cx, filename)?;
        assert!(view.debug_bounds(dialog).is_some(), "Missing {dialog}");
        view.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        assert!(view.debug_bounds(dialog).is_none(), "Still open {dialog}");
    }
    Ok(())
}
