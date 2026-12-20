use super::*;
use skaf_docs::{
    Storage,
    doc::{Pos, para::InlineObject},
};

fn draw(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    let bounds = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    draw(view);
}

fn open(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor,cx| {
            let session = &mut editor.word_mut().unwrap().session;
            session.run("insert.picture", &serde_json::json!({
                "width":160, "data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            })).unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    // The engine leaves a text caret immediately after a newly inserted picture.
    assert!(view.debug_bounds("word-picture-format").is_none());
    let sheet = view.debug_bounds("word-paper").unwrap();
    let center = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let layout = editor.word_mut().unwrap().session.layout();
            let r = layout.object(&Pos::body(0, 0), 0).unwrap().rect;
            let scale = f32::from(sheet.size.width) / layout.pages[0].w;
            sheet.origin + point(px((r.x + r.w / 2.) * scale), px((r.y + r.h / 2.) * scale))
        })
    });
    view.simulate_click(center, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-picture-format").is_some());
    assert!(view.debug_bounds("word-caret").is_none());
    for id in [
        "frame-grip--1--1",
        "frame-grip-1--1",
        "frame-grip--1-1",
        "frame-grip-1-1",
    ] {
        assert!(view.debug_bounds(id).is_some());
    }
    (editor, view)
}

#[gpui::test]
fn word_picture_select_resize_cancel_undo_and_return_to_text(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let history = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.read(cx).word().unwrap().session.undo_history().len())
    };
    let steps = history(&mut view);
    let original = view.debug_bounds("picture-frame").unwrap();
    let start = view.debug_bounds("frame-grip-1-1").unwrap().center();
    let end = start + point(px(36.), px(12.));
    let mods = Modifiers::default();
    for cancel in [true, false] {
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        draw(&mut view);
        let preview = view.debug_bounds("picture-frame").unwrap();
        assert!(preview.size.width > original.size.width + px(22.));
        assert_eq!(preview.size.width, preview.size.height);
        assert_eq!(history(&mut view), steps);
        if cancel {
            view.simulate_keystrokes("escape");
        }
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(
            view.debug_bounds("picture-frame").unwrap(),
            if cancel { original } else { preview }
        );
    }
    assert_eq!(history(&mut view), steps + 1);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(view.debug_bounds("picture-frame").unwrap(), original);
    let free = Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(start, MouseButton::Left, free);
    view.simulate_mouse_up(end, MouseButton::Left, free);
    draw(&mut view);
    let resized = view.debug_bounds("picture-frame").unwrap();
    assert!(resized.size.width > resized.size.height + px(22.));
    view.simulate_click(
        point(resized.right() + px(16.), resized.bottom() - px(3.)),
        mods,
    );
    draw(&mut view);
    assert!(view.debug_bounds("picture-frame").is_none());
    assert!(view.debug_bounds("word-picture-format").is_none());
    assert!(view.debug_bounds("word-panel-format").is_some());
    assert!(view.debug_bounds("word-caret").is_some());
}

#[gpui::test]
fn word_picture_format_size_and_alt_text_survive_save(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    for (id, value) in [
        ("word-picture-width", "144 pt"),
        ("word-picture-height", "96 pt"),
        ("word-picture-angle", "30"),
        ("word-picture-alt", "Paper boat"),
    ] {
        if id == "word-picture-height" {
            click(&mut view, "word-picture-lock");
        }
        click(&mut view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(value);
        view.simulate_keystrokes("enter");
        draw(&mut view);
        assert!(view.debug_bounds("word-picture-format").is_some());
    }
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let (pos, _) = skaf_docs::object_selection(session).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.docx");
        Storage::default().save(&path, &session.doc, true).unwrap();
        let (_, doc) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        let Some(InlineObject::Image {
            w, h, alt, float, ..
        }) = doc.para_at(&pos).unwrap().object_at(pos.off)
        else {
            panic!("lost image")
        };
        assert_eq!(float.spin().deg, 30.);
        assert_eq!((*w, *h, alt.as_str()), (144., 96., "Paper boat"));
    });
}

#[gpui::test]
fn word_picture_moves_inline_and_reopens_picture_format(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let original = view.debug_bounds("picture-frame").unwrap();
    let end = point(original.right() + px(60.), original.bottom() - px(4.));
    let mods = Modifiers::default();
    view.simulate_mouse_down(original.center(), MouseButton::Left, mods);
    view.simulate_mouse_move(end, MouseButton::Left, mods);
    draw(&mut view);
    view.simulate_mouse_up(end, MouseButton::Left, mods);
    draw(&mut view);
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let (pos, object) = skaf_docs::object_selection(session).unwrap();
        assert_eq!(pos, Pos::body(0, "First".len()));
        assert!(!object.is_floating());
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Word(Action::ClosePanel), w, cx)
        })
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-picture-format").is_none());
    click(&mut view, "picture-frame");
    assert!(view.debug_bounds("word-picture-format").is_some());
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(view.debug_bounds("picture-frame").unwrap(), original);
}

#[gpui::test]
fn word_picture_rotates_from_handle_and_sidebar(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let angle = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            let Some((_, InlineObject::Image { float, .. })) = skaf_docs::object_selection(session)
            else {
                panic!("no picture selected")
            };
            float.spin().deg
        })
    };
    let knob = view.debug_bounds("frame-rotate").unwrap().center();
    let center = view.debug_bounds("picture-frame").unwrap().center();
    let target = center + point(center.y - knob.y, px(3.));
    let mods = Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(knob, MouseButton::Left, mods);
    view.simulate_mouse_move(target, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(angle(&mut view), 0.);
    let moved = view.debug_bounds("frame-rotate").unwrap().center();
    assert!(moved.x > center.x && (moved.y - center.y).abs() < px(1.));
    view.simulate_mouse_up(target, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(angle(&mut view), 90.);
    click(&mut view, "word-picture-right");
    assert_eq!(angle(&mut view), 180.);
    click(&mut view, "word-picture-left");
    assert_eq!(angle(&mut view), 90.);
    for _ in 0..3 {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    }
    draw(&mut view);
    assert_eq!(angle(&mut view), 0.);
    assert_eq!(view.debug_bounds("frame-rotate").unwrap().center(), knob);
}

#[gpui::test]
fn word_picture_crop_flip_adjust_and_layers(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-flip-h");
    click(&mut view, "word-picture-crop");
    click(&mut view, "word-picture-crop-16:9");
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let Some((
            _,
            InlineObject::Image {
                w, h, float, crop, ..
            },
        )) = skaf_docs::object_selection(session)
        else {
            panic!("no picture")
        };
        assert!(float.flip_h);
        assert_eq!((*w, *h), (120., 67.5));
        assert!(crop[1] > 0. && crop[1] == crop[3]);
    });
    click(&mut view, "word-picture-crop-Reset");
    click(&mut view, "word-picture-adjust");
    assert!(view.debug_bounds("word-picture-width").is_none());
    click(&mut view, "word-picture-style-shadow");
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let Some((_, InlineObject::Image { media, crop, .. })) =
            skaf_docs::object_selection(session)
        else {
            panic!("no picture")
        };
        assert_eq!(*crop, [0.; 4]);
        assert_eq!(
            session.picture_looks[media].style.as_deref(),
            Some("shadow")
        );
    });
    click(&mut view, "word-picture-layers");
    click(&mut view, "word-picture-layer-0");
    assert!(view.debug_bounds("word-picture-selection-pane").is_some());
    click(&mut view, "word-picture-properties");
    assert!(view.debug_bounds("word-picture-width").is_some());
}

#[gpui::test]
fn word_picture_sliders_preserve_each_other_and_the_source(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-picture-adjust");
    let values = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let s = &editor.read(cx).word().unwrap().session;
            let Some((_, InlineObject::Image { fx, media, .. })) = skaf_docs::object_selection(s)
            else {
                panic!("no image")
            };
            (*fx, media.clone(), s.undo_history().len())
        })
    };
    let before = values(&mut view);
    for (i, id) in [
        "word-picture-slider-0",
        "word-picture-slider-1",
        "word-picture-slider-2",
    ]
    .into_iter()
    .enumerate()
    {
        let r = view.debug_bounds(id).unwrap();
        let end = r.center() + point(r.size.width * 0.25, px(0.));
        let mods = Modifiers::default();
        let start = if i == 2 {
            point(r.left(), r.center().y)
        } else {
            r.center()
        };
        view.simulate_mouse_down(start, MouseButton::Left, mods);
        // The first move starts GPUI's drag. The next moves the captured thumb.
        view.simulate_mouse_move(start + point(px(12.), px(0.)), MouseButton::Left, mods);
        draw(&mut view);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(values(&mut view).2, before.2 + i);
        view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let preview = e
                    .word_mut()
                    .unwrap()
                    .preview_adjustments()
                    .unwrap_or_else(|| panic!("no live preview for {id}"));
                assert!(preview[i] > 0);
            })
        });
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        draw(&mut view);
        assert_eq!(values(&mut view).2, before.2 + i + 1);
    }
    let (adjusted, media, _) = values(&mut view);
    assert!(adjusted.bright > 0 && adjusted.contrast > 0 && adjusted.transparency > 0);
    assert_eq!(before.1, media);
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("adjusted.docx");
        Storage::default().save(&path, &session.doc, true).unwrap();
        let (_, doc) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        let Some(InlineObject::Image { fx, .. }) =
            doc.para_at(&Pos::body(0, 0)).unwrap().object_at(0)
        else {
            panic!("lost image")
        };
        assert_eq!(*fx, adjusted);
    });
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(values(&mut view).0.transparency, 0);
}
