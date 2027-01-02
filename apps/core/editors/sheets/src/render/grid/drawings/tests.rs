use std::{path::PathBuf, sync::Arc};

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px, size,
};
use skaf_sheets_engine::{
    CellMerge, CellValue, DrawingObject, PictureLink, ShapePreset, WorkbookSession, new_workbook,
};

use crate::{
    OfficeView, PreparedOffice, Root, document::Target,
    render::sheets::insert_picture::render_sheet_range_png,
};

fn drawing_sizes(book: &WorkbookSession) -> impl Iterator<Item = (f32, f32)> + '_ {
    book.worksheet_pictures(0)
        .iter()
        .map(|picture| picture.size)
        .chain(book.worksheet_shapes(0).iter().map(|shape| shape.size))
        .chain(
            book.worksheet_equations(0)
                .iter()
                .map(|equation| equation.size),
        )
}

#[test]
fn worksheet_drawings_select_resize_and_keep_their_content() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_OBJECT_CAPTURE").map(PathBuf::from);
    if let Some(output) = &output {
        std::fs::create_dir_all(output)?;
    }
    let temp = tempfile::tempdir()?;
    let original = temp.path().join("Worksheet objects.xlsx");
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    let range = CellMerge {
        first_row: 0,
        last_row: 2,
        first_col: 0,
        last_col: 1,
    };
    book.set_cell(0, 0, 0, CellValue::Text("Source"))?;
    book.set_cell(0, 1, 0, CellValue::Number(16.))?;
    let png = render_sheet_range_png(book.clone(), 0, range)?;
    book.insert_picture(0, 2, 2, "Snapshot", png.clone())?;
    let link = PictureLink {
        sheet: book.sheet_names()[0].clone(),
        range,
    };
    book.insert_linked_picture(0, 2, 7, "Linked cells", png.clone(), link.clone())?;
    book.insert_worksheet_shape(0, (9, 2), ShapePreset::Star, "", 0x5074cf)?;
    book.insert_worksheet_shape(0, (9, 7), ShapePreset::TextBox, "Text box", 0x334477)?;
    book.insert_worksheet_shape(0, (16, 2), ShapePreset::WordArt, "WordArt", 0x457766)?;
    let formula = r"\frac{x^2}{y}";
    book.insert_worksheet_equation(0, (17, 7), formula)?;
    let before_sizes = drawing_sizes(&book).collect::<Vec<_>>();
    let original_bytes = book.save_bytes()?;
    std::fs::write(&original, &original_bytes)?;
    let prepared = PreparedOffice::open(original.clone())?;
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
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = app
        .open_window(size(px(1260.), px(740.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(book.clone());
            cx.new(|cx| Root::new(book, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut test = TestAppContext::single();
    test.app = app.app.clone();
    let mut view = VisualTestContext::from_window(window, &test);
    let frame = |app: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        app.run_until_parked();
        app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        if let Some(output) = &output {
            app.capture_screenshot(window)?
                .save(output.join(format!("{name}.png")))?;
        }
        Ok(())
    };

    frame(&mut app, "initial")?;
    let cell = view.debug_bounds("sheet-cell-A1").unwrap().center();
    view.simulate_click(cell, Modifiers::default());
    frame(&mut app, "cell-selected")?;
    let cases = [
        ("sheet-picture-0", "sheet-picture-resize-1-1", "picture"),
        (
            "sheet-picture-1",
            "sheet-picture-resize-1-1",
            "linked-picture",
        ),
        ("sheet-shape-3", "sheet-shape-resize-1-1", "shape"),
        ("sheet-shape-4", "sheet-shape-resize-1-1", "text-box"),
        ("sheet-shape-5", "sheet-shape-resize-1-1", "wordart"),
        ("sheet-equation-6", "sheet-equation-resize-1-1", "equation"),
    ];
    let delta = point(px(32.), px(16.));
    for (selector, handle, label) in cases {
        let bounds = view.debug_bounds(selector).unwrap();
        view.simulate_click(bounds.center(), Modifiers::default());
        frame(&mut app, &format!("{label}-selected"))?;
        view.update(|_, cx| {
            let view = editor.read(cx);
            assert_eq!(view.selection, Some(Target::Cell(0, 0, 0)));
            assert!(view.has_selected_drawing());
        });
        let from = view.debug_bounds(handle).unwrap().center();
        view.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-grabbed"))?;
        view.simulate_mouse_move(from + delta, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-preview"))?;
        let preview = view.debug_bounds(selector).unwrap();
        assert_eq!(preview.origin, bounds.origin);
        assert_eq!(
            preview.size,
            size(bounds.size.width + delta.x, bounds.size.height + delta.y)
        );
        view.simulate_mouse_up(from + delta, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-resized"))?;
        assert_eq!(view.debug_bounds(selector), Some(preview));
    }
    view.simulate_keystrokes("escape");
    frame(&mut app, "escape")?;
    assert!(view.debug_bounds("sheet-equation-resize-1-1").is_none());
    let bytes = view.update(|_, cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
    let reopened = WorkbookSession::open(bytes.clone().into())?;
    if let Some(output) = &output {
        std::fs::write(output.join("original.xlsx"), &original_bytes)?;
        std::fs::write(output.join("resized.xlsx"), &bytes)?;
    }
    for ((actual, before), (_, _, label)) in drawing_sizes(&reopened).zip(before_sizes).zip(cases) {
        let expected = (before.0 + f32::from(delta.x), before.1 + f32::from(delta.y));
        assert!(
            (actual.0 - expected.0).abs() < 0.01 && (actual.1 - expected.1).abs() < 0.01,
            "{label} saved as {actual:?}, expected {expected:?}",
        );
    }
    assert_eq!(reopened.worksheet_pictures(0).len(), 2);
    assert_eq!(reopened.worksheet_pictures(0)[0].bytes.as_slice(), png);
    assert_eq!(reopened.worksheet_pictures(0)[1].bytes.as_slice(), png);
    assert_eq!(reopened.worksheet_pictures(0)[1].link(), Some(&link));
    assert_eq!(reopened.worksheet_shapes(0).len(), 3);
    assert_eq!(reopened.worksheet_shapes(0)[1].text, "Text box");
    assert_eq!(reopened.worksheet_shapes(0)[2].text, "WordArt");
    assert_eq!(reopened.worksheet_equations(0).len(), 1);
    assert_eq!(reopened.worksheet_equations(0)[0].source, formula);
    assert_eq!(std::fs::read(original)?, original_bytes);
    let rotations = [
        (
            DrawingObject::Picture(0),
            "sheet-picture-0",
            "sheet-picture-rotate",
            "picture",
        ),
        (
            DrawingObject::Picture(1),
            "sheet-picture-1",
            "sheet-picture-rotate",
            "linked-picture",
        ),
        (
            DrawingObject::Shape(0),
            "sheet-shape-3",
            "sheet-shape-rotate",
            "shape",
        ),
        (
            DrawingObject::Shape(1),
            "sheet-shape-4",
            "sheet-shape-rotate",
            "text-box",
        ),
        (
            DrawingObject::Shape(2),
            "sheet-shape-5",
            "sheet-shape-rotate",
            "wordart",
        ),
        (
            DrawingObject::Equation(0),
            "sheet-equation-6",
            "sheet-equation-rotate",
            "equation",
        ),
    ];
    for (object, selector, handle, label) in rotations {
        let center = view.debug_bounds(selector).unwrap().center();
        view.simulate_click(center, Modifiers::default());
        frame(&mut app, &format!("{label}-rotate-selected"))?;
        let knob = view.debug_bounds(handle).unwrap().center();
        let delta = knob - center;
        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        let (sin, cos) = 84_f32.to_radians().sin_cos();
        let target = center + point(px(cos * x - sin * y), px(sin * x + cos * y));
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        view.simulate_mouse_down(knob, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-rotate-grabbed"))?;
        view.simulate_mouse_move(target, MouseButton::Left, shift);
        frame(&mut app, &format!("{label}-rotate-preview"))?;
        view.update(|_, cx| {
            assert_eq!(
                editor
                    .read(cx)
                    .workbook_session()
                    .unwrap()
                    .drawing_rotation(0, object),
                Some(0.)
            );
        });
        view.simulate_mouse_up(target, MouseButton::Left, shift);
        frame(&mut app, &format!("{label}-rotated"))?;
        // The rotated picture and text layers are rasterized in the background.
        frame(&mut app, &format!("{label}-rotated"))?;
        view.update(|_, cx| {
            assert_eq!(
                editor
                    .read(cx)
                    .workbook_session()
                    .unwrap()
                    .drawing_rotation(0, object),
                Some(90.),
                "{label}"
            );
        });
    }
    let rotated_bytes =
        view.update(|_, cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
    let rotated = WorkbookSession::open(rotated_bytes.clone().into())?;
    for (object, _, _, _) in rotations {
        assert_eq!(rotated.drawing_rotation(0, object), Some(90.));
    }
    assert_eq!(
        drawing_sizes(&rotated).collect::<Vec<_>>(),
        drawing_sizes(&reopened).collect::<Vec<_>>()
    );
    assert_eq!(rotated.worksheet_pictures(0)[1].link(), Some(&link));
    assert_eq!(rotated.worksheet_equations(0)[0].source, formula);
    if let Some(output) = &output {
        std::fs::write(output.join("rotated.xlsx"), rotated_bytes)?;
    }

    let revision = view.update(|_, cx| editor.read(cx).history.revision());
    let picture = view.debug_bounds("sheet-picture-0").unwrap();
    let center = picture.center();
    view.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    frame(&mut app, "picture-pressed")?;
    let jitter = center + point(px(1.), px(1.));
    view.simulate_mouse_move(jitter, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(jitter, MouseButton::Left, Modifiers::default());
    frame(&mut app, "picture-selected-after-click")?;
    assert_eq!(view.debug_bounds("sheet-picture-0"), Some(picture));
    assert_eq!(
        view.update(|_, cx| editor.read(cx).history.revision()),
        revision
    );

    let delta = point(px(24.), px(12.));
    view.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    frame(&mut app, "picture-cancel-pressed")?;
    view.simulate_mouse_move(center + delta, MouseButton::Left, Modifiers::default());
    frame(&mut app, "picture-cancel-preview")?;
    assert_eq!(
        view.debug_bounds("sheet-picture-0").unwrap().origin,
        picture.origin + delta
    );
    view.simulate_keystrokes("escape");
    view.simulate_mouse_up(center + delta, MouseButton::Left, Modifiers::default());
    frame(&mut app, "picture-move-canceled")?;
    assert_eq!(view.debug_bounds("sheet-picture-0"), Some(picture));
    assert_eq!(
        view.update(|_, cx| editor.read(cx).history.revision()),
        revision
    );

    for (_, selector, _, label) in rotations {
        let bounds = view.debug_bounds(selector).unwrap();
        let from = bounds.center();
        view.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-move-grabbed"))?;
        view.simulate_mouse_move(from + delta, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-move-preview"))?;
        let preview = view.debug_bounds(selector).unwrap();
        assert_eq!(preview.origin, bounds.origin + delta, "{label}");
        assert_eq!(preview.size, bounds.size, "{label}");
        view.simulate_mouse_up(from + delta, MouseButton::Left, Modifiers::default());
        frame(&mut app, &format!("{label}-moved"))?;
        assert_eq!(view.debug_bounds(selector), Some(preview), "{label}");
    }
    let moved_bytes =
        view.update(|_, cx| editor.read(cx).workbook_session().unwrap().save_bytes())?;
    let moved = WorkbookSession::open(moved_bytes.clone().into())?;
    for (object, _, _, _) in rotations {
        assert_eq!(moved.drawing_rotation(0, object), Some(90.));
    }
    assert_eq!(
        drawing_sizes(&moved).collect::<Vec<_>>(),
        drawing_sizes(&rotated).collect::<Vec<_>>()
    );
    for picture in moved.worksheet_pictures(0) {
        assert_eq!(picture.offset, (24., 12.));
        assert_eq!(picture.bytes.as_slice(), png);
    }
    for shape in moved.worksheet_shapes(0) {
        assert_eq!(shape.offset, (24., 12.));
    }
    assert_eq!(moved.worksheet_equations(0)[0].offset, (24., 12.));
    assert_eq!(moved.worksheet_pictures(0)[1].link(), Some(&link));
    assert_eq!(moved.worksheet_equations(0)[0].source, formula);
    if let Some(output) = &output {
        std::fs::write(output.join("moved.xlsx"), moved_bytes)?;
    }
    Ok(())
}

#[test]
fn resizing_a_turned_object_keeps_the_opposite_grip_fixed() {
    use super::{BoxFrame, DrawingDrag};

    let edges = [100., 100., 200., 180.];
    let origin = point(px(150.), px(190.));
    let drag = DrawingDrag {
        sheet: 0,
        object: DrawingObject::Shape(0),
        revision: 0,
        edges,
        direction: [1, 0],
        origin,
        position: origin,
        scale: 1.,
        angle: 90.,
    };
    let before = BoxFrame {
        angle: 90.,
        ..BoxFrame::from_rect(edges)
    };
    let edges = drag.edges_at(origin + point(px(0.), px(20.)), [1000., 1000.]);
    let after = BoxFrame {
        angle: 90.,
        ..BoxFrame::from_rect(edges)
    };
    assert_eq!(after.size, [120., 80.]);
    let before = before.grip([-1, 0]);
    let after = after.grip([-1, 0]);
    assert!((before[0] - after[0]).abs() < 1e-6 && (before[1] - after[1]).abs() < 1e-6);
}

#[test]
fn moving_uses_the_anchor_pane_and_the_current_zoom() {
    use super::{AxisMetrics, PaneAxis, moved_axis};

    let metrics = AxisMetrics::uniform(64., 12);
    let pane = PaneAxis {
        metrics: &metrics,
        fixed: 1,
        scroll: 80.,
        scale: 2.,
        span: px(500.),
    };
    assert_eq!(moved_axis(pane, px(110.), px(160.), false, 50.), 55.);
    let pane = PaneAxis {
        metrics: &metrics,
        fixed: 1,
        scroll: 80.,
        scale: 2.,
        span: px(500.),
    };
    assert_eq!(moved_axis(pane, px(100.), px(160.), true, 50.), 130.);
    let pane = PaneAxis {
        metrics: &metrics,
        fixed: 1,
        scroll: 80.,
        scale: 2.,
        span: px(500.),
    };
    assert_eq!(moved_axis(pane, px(104.), px(120.), true, 50.), 52.);
}
