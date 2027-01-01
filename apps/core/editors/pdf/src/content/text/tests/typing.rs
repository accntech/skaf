use super::*;

#[cfg(debug_assertions)]
#[gpui::test]
fn deleting_only_a_space_waits_for_redraw_and_preserves_focus(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let (editor, mut view) = text_toolbar_view(cx);
    let at = view.update(|_, cx| {
        let e = editor.read(cx);
        e.page_bounds.get().origin + point(px(80. * e.scale), px(110. * e.scale))
    });
    view.simulate_click(at, Modifiers::default());
    view.simulate_input("a b");
    view.run_until_parked();
    let depth = view.update(|_, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!()
        };
        assert_eq!(d.preview.painted_text().unwrap().value, "a b");
        assert!(d.preview.image().is_some());
        let input = d.input.clone();
        let depth = e.doc().unwrap().undo_depth();
        super::super::select(&input, 1, 1, cx);
        depth
    });
    view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("delete").unwrap(), cx));
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!()
        };
        assert!(d.preview.checking() && !d.preview.reflowed());
        assert_eq!(d.preview.painted_text().unwrap().value, "a b");
        assert!(d.preview.image().is_some() && e.preview.main_ready(e.page()));
        assert!(e.preview.image(e.page(), true).is_some());
        assert_eq!(d.input.read(cx).value().as_str(), "ab");
        assert!(d.input.read(cx).focus_handle(cx).is_focused(w));
    });
    assert!(view.debug_bounds("pending-text-deletion").is_none());
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!()
        };
        assert!(!d.preview.checking() && d.preview.image().is_some());
        assert_eq!(d.preview.painted_text().unwrap().value, "ab");
        assert!(d.input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(e.doc().unwrap().undo_depth(), depth);
    });
    assert!(view.debug_bounds("pending-text-deletion").is_none());
}

#[gpui::test]
fn click_into_another_paragraph_keeps_the_next_keystrokes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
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
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(500., 620., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Page.pdf", bytes)
                .unwrap();
            e.workspace
                .primary
                .session
                .set_reading_colors(id, skaf_pdf_engine::render::ReadingColors::WHITE_ON_BLACK);
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::Text), w, cx);
            e.prepare_content_targets(cx);
        });
        w.draw(cx).clear(cx);
    });
    view.run_until_parked();
    let pos = |view: &mut VisualTestContext, y| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            e.page_bounds.get().origin + point(px(80. * e.scale), px(y * e.scale))
        })
    };
    let first = pos(&mut view, 110.);
    let second = pos(&mut view, 210.);
    view.simulate_click(first, Modifiers::default());
    let type_key = |view: &mut VisualTestContext, key| {
        view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx));
    };
    let rendering = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Missing first text draft")
            };
            d.render.ticket().expect("The preview is still pending")
        })
    };
    type_key(&mut view, "a");
    let first_render = rendering(&mut view);
    type_key(&mut view, "b");
    type_key(&mut view, "c");
    type_key(&mut view, "d");
    type_key(&mut view, "e");
    type_key(&mut view, "left");
    type_key(&mut view, "delete");
    type_key(&mut view, "backspace");
    assert_eq!(rendering(&mut view), first_render);
    // Click away while that earlier preview is pending. The latest text must be applied.
    view.simulate_click(second, Modifiers::default());
    view.simulate_keystrokes("x y z");
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.dialog.is_none());
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!("Second click lost text focus")
        };
        assert_eq!(d.input.read(cx).value().as_str(), "xyz");
        assert!(
            e.doc()
                .unwrap()
                .text_blocks(0)
                .iter()
                .any(|b| b.text == "abc")
        );
    });
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(!e.content.is_editing());
        assert!(
            !e.doc()
                .unwrap()
                .text_blocks(0)
                .iter()
                .any(|b| b.text == "xyz")
        );
    });

    // Delete from existing page text and draw before the background executor runs.
    let existing = view.update(|_, cx| {
        let e = editor.read(cx);
        let doc = e.doc().unwrap();
        let [l, b, r, t] = doc
            .text_blocks(0)
            .into_iter()
            .find(|block| block.text == "abc")
            .unwrap()
            .rect;
        let [x, y] = doc.info.pages[0].user_to_view_f64((l + r) * 0.5, (b + t) * 0.5);
        e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
    });
    view.simulate_click(existing, Modifiers::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Missing existing text draft")
        };
        assert!(d.index.is_some());
        let pixels = d.backdrop.as_ref().unwrap().as_bytes(0).unwrap();
        assert_eq!(&pixels[..4], &[0, 0, 0, 255]);
        let input = d.input.clone();
        assert_eq!(input.read(cx).value().as_str(), "abc");
        super::super::select(&input, 1, 1, cx);
    });
    type_key(&mut view, "delete");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
            panic!("Missing deletion draft")
        };
        assert_eq!(d.input.read(cx).value().as_str(), "ac");
        assert!(d.preview.checking() && d.preview.image().is_none());
        assert_eq!(d.preview.painted_text().unwrap().value, "abc");
        let before = e.preview.image(0, true).unwrap();
        let info = &e.doc().unwrap().info.pages[0];
        let preview = d
            .deletion_preview(info, &before, d.backdrop.as_ref().unwrap(), cx)
            .unwrap();
        let suffix = preview
            .suffix
            .expect("The trailing letter should move before the PDF redraw");
        let deleted_advance = (d.glyphs[1].rect[2] - d.glyphs[1].rect[0]) as f32 / info.width;
        assert!((suffix.offset - deleted_advance).abs() < 1.5 / before.size(0).width.0 as f32);

        // Artwork present in both original rasters must stay put when its backdrop differs.
        let raster_size = before.size(0);
        let [width, height] = [raster_size.width.0 as u32, raster_size.height.0 as u32];
        let x = (suffix.left * width as f32).round() as usize;
        let y = (preview.clear[1] * height as f32).round() as usize;
        let at = (y * width as usize + x) * 4;
        let add_mark = |image: &gpui::RenderImage| {
            let mut pixels = image.as_bytes(0).unwrap().to_vec();
            pixels[at..at + 4].copy_from_slice(&[255; 4]);
            super::super::raster(width, height, pixels).unwrap()
        };
        let marked_page = add_mark(&before);
        let marked_backdrop = add_mark(d.backdrop.as_ref().unwrap());
        let marked = d
            .deletion_preview(info, &marked_page, &marked_backdrop, cx)
            .unwrap();
        assert!(marked.suffix.is_none());
    });
    #[cfg(debug_assertions)]
    assert!(view.debug_bounds("pending-text-deletion").is_some());
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Missing completed deletion draft")
        };
        assert!(!d.preview.checking() && d.preview.image().is_some());
        assert_eq!(d.preview.painted_text().unwrap().value, "ac");
    });
    #[cfg(debug_assertions)]
    assert!(view.debug_bounds("pending-text-deletion").is_none());

    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    type_key(&mut view, undo);
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Missing text draft after undo")
        };
        assert_eq!(d.input.read(cx).value().as_str(), "abc");
    });
    #[cfg(debug_assertions)]
    assert!(view.debug_bounds("pending-text-deletion").is_none());
    view.run_until_parked();

    #[cfg(debug_assertions)]
    {
        assert!(view.debug_bounds("apply-content-draft").is_none());
        view.update(|w, cx| {
            let e = editor.read(cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Missing text draft after undo")
            };
            assert!(!d.show_validation);
            w.focus(&e.focus.clone(), cx);
            w.draw(cx).clear(cx);
        });
        view.update(|w, cx| {
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Blurring text must keep the draft open")
            };
            assert!(d.show_validation);
            let input = d.input.clone();
            input.update(cx, |state, cx| state.focus(w, cx));
            super::super::select(&input, 1, 1, cx);
            w.draw(cx).clear(cx);
        });
        type_key(&mut view, "delete");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Missing draft during background rendering")
            };
            assert!(d.preview.checking() && !d.show_validation);
        });
        view.simulate_click(second, Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(
                e.doc()
                    .unwrap()
                    .text_blocks(0)
                    .iter()
                    .any(|b| b.text == "ac")
            );
        });
    }
}

#[test]
fn reversed_glyphs_keep_caret_and_word_on_utf8_boundaries() {
    use super::super::{BoxFrame, caret, cell_map, fit_rows};
    use skaf_pdf_engine::render::{PageText, TextGlyph};
    let rect = [0., 0., 30., 10.];
    let frame = BoxFrame::from_rect(rect);
    let layer = PageText {
        glyphs: vec![TextGlyph {
            text: "é".into(),
            rect: [10., 0., 20., 12.],
            quad: [[20., 12.], [10., 12.], [10., 0.], [20., 0.]],
            direction: [-1., 0.],
        }],
        ..Default::default()
    };
    let text = "éclair";
    let cells = cell_map(text, &layer, rect, frame);
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].bytes, 0..2);
    assert_eq!(hit(&cells, [19., 3.]), 0);
    assert_eq!(hit(&cells, [11., 3.]), 2);
    assert_eq!(word(text, 1), 0..text.len());
    assert_eq!(word(text, usize::MAX), 0..text.len());
    assert_eq!(caret(&cells, text, 1, rect, 10.), [20., 0., 20., 12.]);
    assert_eq!(caret(&cells, text, 2, rect, 10.), [10., 0., 10., 12.]);
    assert_eq!(fit_rows(frame, &cells).size, [30., 12.]);
    assert!(cell_map(text, &layer, [40., 0., 50., 12.], frame).is_empty());
    assert!(cell_map("missing", &layer, rect, frame).is_empty());
    assert_eq!(hit(&[], [0., 0.]), 0);
    assert_eq!(word("", 4), 0..0);
}

#[test]
fn unicode_word_and_hit_use_byte_offsets() {
    let s = "Café before";
    assert_eq!(word(s, 3), 0..5);
    assert_eq!(word(s, 6), 6..12);
    let c = CellBox {
        bytes: 3..5,
        rect: [10., 0., 20., 12.],
        rtl: false,
    };
    assert_eq!(hit(std::slice::from_ref(&c), [12., 4.]), 3);
    assert_eq!(hit(&[c], [19., 4.]), 5);
}
