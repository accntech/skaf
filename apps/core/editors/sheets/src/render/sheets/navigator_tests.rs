use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, Keystroke, MouseButton, MouseDownEvent,
    MouseUpEvent, PlatformInput, TestAppContext, VisualTestContext, px, size,
};

use crate::{OfficeView, PreparedOffice, Root, Target};

const WORKBOOK: &[u8] = include_bytes!("../../../testdata/workbook-navigator.xlsx");
const INPUT: &str = "sheets-navigator-input";

#[test]
fn workbook_navigator_filters_and_opens_named_ranges() -> anyhow::Result<()> {
    exercise_navigator(None)
}

#[test]
#[ignore = "captures native GPUI screenshots; set SKAF_WORKBOOK_NAVIGATOR_CAPTURE to an output directory"]
fn capture_workbook_navigator() -> anyhow::Result<()> {
    let output = PathBuf::from(
        std::env::var_os("SKAF_WORKBOOK_NAVIGATOR_CAPTURE").ok_or_else(|| {
            anyhow::anyhow!("Set SKAF_WORKBOOK_NAVIGATOR_CAPTURE to an output directory")
        })?,
    );
    std::fs::create_dir_all(&output)?;
    exercise_navigator(Some(&output))
}

fn exercise_navigator(output: Option<&Path>) -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("Workbook navigation.xlsx");
    std::fs::write(&path, WORKBOOK)?;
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
        .open_window(size(px(1080.), px(680.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(true),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_navigation = true;
                view.show_inspector = false;
                view.select_tab(6, w, cx);
                view
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    redraw(&mut cx, window)?;

    let mut app = TestAppContext::single();
    app.app = cx.app.clone();
    let mut visual = VisualTestContext::from_window(window, &app);
    let capture = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        if let Some(output) = output {
            cx.capture_screenshot(window)?.save(output.join(name))?;
        }
        Ok(())
    };

    assert!(visual.debug_bounds("office-navigation-panel").is_some());
    assert!(visual.debug_bounds("sheets-navigator-swatch-0").is_some());
    assert!(visual.debug_bounds("sheets-navigator-swatch-6").is_some());
    assert!(visual.debug_bounds("sheets-navigator-tab-8").is_some());
    assert!(visual.debug_bounds("sheets-navigator-swatch-8").is_none());
    assert!(
        visual
            .debug_bounds("sheets-navigator-range-destination-0")
            .is_some()
    );
    cx.update(|cx| {
        let workbook = editor.read(cx).workbook_session().unwrap();
        assert_eq!(workbook.sheet_tab_color(6), Some(0xe8ba67));
        assert_eq!(workbook.sheet_tab_color(8), None);
    });
    capture(&mut cx, "01-workbook-sidebar.png")?;

    let position = visual.debug_bounds(INPUT).unwrap().center();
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
    redraw(&mut cx, window)?;
    keys(&mut cx, window, "z z z")?;
    assert!(visual.debug_bounds("sheets-navigator-empty").is_some());
    assert!(visual.debug_bounds("sheets-navigator-sheets").is_none());
    assert!(visual.debug_bounds("sheets-navigator-ranges").is_none());
    capture(&mut cx, "02-no-matches.png")?;

    keys(&mut cx, window, "escape")?;
    assert!(visual.debug_bounds("sheets-navigator-empty").is_none());
    assert!(visual.debug_bounds("sheets-navigator-tab-6").is_some());
    capture(&mut cx, "03-search-cleared.png")?;
    keys(&mut cx, window, "a 3")?;
    assert!(visual.debug_bounds("sheets-navigator-sheets").is_none());
    assert!(visual.debug_bounds("sheets-navigator-range-0").is_some());
    capture(&mut cx, "04-address-search.png")?;
    keys(&mut cx, window, "down")?;
    assert!(
        visual
            .debug_bounds("sheets-navigator-highlight-range-0")
            .is_some()
    );
    capture(&mut cx, "05-keyboard-highlight.png")?;

    keys(&mut cx, window, "enter")?;
    cx.update(|cx| {
        let view = editor.read(cx);
        assert_eq!(view.selection, Some(Target::Cell(9, 2, 0)));
        assert_eq!(view.sheets.grid.selection_end(), Some((11, 3)));
    });
    capture(&mut cx, "06-range-opened.png")?;
    Ok(())
}

fn keys(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    keys: &'static str,
) -> anyhow::Result<()> {
    for key in keys.split_whitespace() {
        cx.update_window(window, |_, w, cx| {
            w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
        })?;
        redraw(cx, window)?;
    }
    Ok(())
}

fn redraw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> anyhow::Result<()> {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
    Ok(())
}
