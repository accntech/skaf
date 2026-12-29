use crate::{Edit, Editor, Preferences, Root, Tool};
use gpui::{
    AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size,
};
use skaf_pdf_engine::{AddedText, Shape};
use std::sync::Arc;

#[gpui::test]
fn move_tool_drags_and_deletes_a_mixed_selection(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let blank = e
                .workspace
                .primary
                .session
                .create_blank(500., 580., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Components.pdf", blank)
                .unwrap();
            e.switch(Some(id), cx);
            for (contents, rect) in [
                ("Selected", [60., 410., 230., 495.]),
                ("Neighbor", [290., 405., 400., 480.]),
            ] {
                e.annotate(Shape::Rectangle { rect }, contents.into(), None, cx)
                    .unwrap();
            }
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(40, 30)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            e.edit(
                Edit::AddImage {
                    page: 0,
                    rect: Some([60., 260., 150., 330.]),
                    name: "Image.png".into(),
                    bytes: Arc::new(png.into_inner()),
                },
                cx,
            )
            .unwrap();
            e.edit(
                Edit::AddText {
                    page: 0,
                    text: AddedText {
                        rect: [70., 150., 200., 185.],
                        text: "Selected text".into(),
                        size: 20.,
                        ..Default::default()
                    },
                },
                cx,
            )
            .unwrap();
        })
    });
    let pos = |view: &mut VisualTestContext, x, y| {
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let [x, y] = e.doc().unwrap().info.pages[0].user_to_view_f64(x, y);
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        })
    };
    let hit = pos(&mut view, 60., 450.);
    view.simulate_click(hit, Modifiers::default());
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.markup.selected_component(e.doc(), 0), Some(0));
    });
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let image_at = pos(&mut view, 105., 295.);
    view.simulate_click(image_at, shift);
    let text_at = view.update(|_, cx| {
        let e = editor.read(cx);
        let rect = e.doc().unwrap().text_blocks(0)[0].rect;
        [(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5]
    });
    let hit = pos(&mut view, text_at[0], text_at[1]);
    view.simulate_click(hit, shift);
    let image_at = pos(&mut view, 105., 295.);
    view.simulate_click(image_at, shift);
    view.update(|_, cx| assert_eq!(editor.read(cx).component_items().len(), 2));
    view.simulate_click(image_at, shift);
    let undo_depth = view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.component_items().len(), 3);
        assert_eq!(e.component_overlays().len(), 2);
        e.doc().unwrap().undo_depth()
    });

    let handle = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let [l, t, r, b] = e.component_handle().unwrap();
        e.page_bounds.get().origin
            + point(
                px((l + r) as f32 * e.scale / 2.),
                px((t + b) as f32 * e.scale / 2.),
            )
    });
    let offset = view.update(|_, cx| {
        let z = editor.read(cx).scale;
        point(px(24. * z), px(18. * z))
    });
    let target = handle + offset;
    let bounds = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let doc = editor.read(cx).doc().unwrap();
            let annotation = doc
                .info
                .annotations
                .iter()
                .find(|a| a.contents.as_deref() == Some("Selected"))
                .unwrap();
            [
                annotation.rect.map(f64::from),
                doc.page_images(0)[0].rect,
                doc.text_blocks(0)[0].rect,
            ]
        })
    };
    let original = bounds(&mut view);
    view.simulate_mouse_down(handle, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
    view.simulate_keystrokes("escape");
    view.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    assert_eq!(bounds(&mut view), original);

    view.simulate_mouse_down(handle, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
    assert_eq!(bounds(&mut view), original);
    view.update(|_, cx| assert_eq!(editor.read(cx).component_overlays().len(), 2));
    view.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    for (before, after) in original.into_iter().zip(bounds(&mut view)) {
        for ((before, after), expected) in before.into_iter().zip(after).zip([24., -18., 24., -18.])
        {
            assert!(
                (after - before - expected).abs() < 0.01,
                "expected {expected}, got {}",
                after - before
            );
        }
    }
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.component_items().len(), 3);
        assert_eq!(e.component_overlays().len(), 2);
        assert_eq!(e.doc().unwrap().undo_depth(), undo_depth + 1);
    });

    let moved = bounds(&mut view);
    view.simulate_keystrokes("shift-right");
    view.run_until_parked();
    for (before, after) in moved.into_iter().zip(bounds(&mut view)) {
        for ((before, after), expected) in before.into_iter().zip(after).zip([10., 0., 10., 0.]) {
            assert!((after - before - expected).abs() < 0.01);
        }
    }
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("delete-selected-components").is_some());
    view.simulate_keystrokes("delete");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let doc = e.doc().unwrap();
        assert_eq!(doc.undo_depth(), undo_depth + 3);
        assert_eq!(doc.info.annotations.len(), 1);
        assert_eq!(
            doc.info.annotations[0].contents.as_deref(),
            Some("Neighbor")
        );
        assert!(doc.text_blocks(0).is_empty() && doc.page_images(0).is_empty());
        assert!(e.component_items().is_empty() && e.dialog.is_none());
    });
    view.dispatch_action(gpui_component::input::Undo);
    view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        assert_eq!(doc.undo_depth(), undo_depth + 2);
        assert_eq!(doc.info.annotations.len(), 2);
        assert_eq!(doc.text_blocks(0).len(), 1);
        assert_eq!(doc.page_images(0).len(), 1);
    });
    view.dispatch_action(gpui_component::input::Undo);
    assert_eq!(bounds(&mut view), moved);
    view.dispatch_action(gpui_component::input::Undo);
    assert_eq!(bounds(&mut view), original);

    view.simulate_keystrokes("v");
    view.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Select));
    view.simulate_keystrokes("g");
    view.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Move));
}
