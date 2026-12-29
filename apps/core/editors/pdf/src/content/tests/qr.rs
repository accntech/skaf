use super::*;

#[gpui::test]
fn move_tool_selects_imported_image_and_qr(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    let mut file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    image::RgbImage::new(160, 160)
        .write_to(file.as_file_mut(), image::ImageFormat::Png)
        .unwrap();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(612., 792., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Cover.pdf", bytes)
                .unwrap();
            e.switch(Some(id), cx);
            e.stage_image(file.path(), w, cx).unwrap();
        });
    });
    view.run_until_parked();
    let position = screen_at(&mut view, &editor, [100., 452.]);
    view.simulate_click(position, Default::default());
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Mode(Tool::QrCode), w, cx);
        });
    });
    let position = screen_at(&mut view, &editor, [288., 456.]);
    view.simulate_click(position, Default::default());
    view.simulate_input("https://example.com");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.simulate_keystrokes("g");
    view.run_until_parked();
    let images = view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.tool, Tool::Move);
        let images = &e.inventory().unwrap().images;
        assert_eq!(images.len(), 2);
        [images[0].rect, images[1].rect]
    });
    for (index, [l, b, r, t]) in images.into_iter().enumerate() {
        let hit = screen_at(&mut view, &editor, [(l + r) / 2., (b + t) / 2.]);
        view.simulate_click(hit, Default::default());
        view.run_until_parked();
        view.update(|_, cx| assert_eq!(editor.read(cx).component_overlays().len(), 2));
        view.simulate_keystrokes("right");
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            check_rect(
                e.inventory().unwrap().images[index].rect,
                [l + 1., b, r + 1., t],
            );
        });
    }

    // Reopen the saved cover, then Shift-select and drag both objects together.
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .save_bytes(e.id().unwrap())
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open("cover.pdf", None, bytes, None)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::Move), w, cx);
        });
    });
    view.run_until_parked();
    let logo = screen_at(&mut view, &editor, [180., 372.]);
    let qr = screen_at(&mut view, &editor, [342., 402.]);
    let end = screen_at(&mut view, &editor, [200., 362.]);
    view.simulate_click(logo, Default::default());
    view.simulate_click(
        qr,
        gpui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    view.simulate_mouse_down(logo, MouseButton::Left, Default::default());
    view.simulate_mouse_move(end, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.picture_drag_layers(0).is_some());
        for (image, [l, b, r, t]) in e.doc().unwrap().page_images(0).iter().zip(images) {
            check_rect(image.rect, [l + 1., b, r + 1., t]);
        }
    });
    view.simulate_mouse_up(end, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let moved = editor.read(cx).doc().unwrap().page_images(0);
        assert_eq!(moved.len(), 2);
        for (image, [l, b, r, t]) in moved.iter().zip(images) {
            check_rect(image.rect, [l + 21., b - 10., r + 21., t - 10.]);
        }
    });
}

#[gpui::test]
fn move_tool_picks_qr_over_smaller_page_items(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.edit(
                Edit::AddText {
                    page: 0,
                    text: skaf_pdf_engine::AddedText {
                        rect: [165., 290., 230., 320.],
                        text: "Label".into(),
                        size: 14.,
                        ..Default::default()
                    },
                },
                cx,
            )
            .unwrap();
            e.dispatch(Command::Mode(Tool::QrCode), w, cx);
        });
    });
    let position = screen_at(&mut view, &editor, [144., 360.]);
    view.simulate_click(position, Default::default());
    view.simulate_input("https://example.com");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    let (qr, label) = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Mode(Tool::Move), w, cx);
            let doc = e.doc().unwrap();
            let [l, b, r, t] = doc.text_blocks(0)[0].rect;
            (doc.page_images(0)[1].rect, [(l + r) / 2., (b + t) / 2.])
        })
    });
    view.run_until_parked();
    // The QR covers part of the image and vector, plus the entire label.
    for at in [[150., 350.], [246., 270.], label] {
        let hit = screen_at(&mut view, &editor, at);
        view.simulate_click(hit, Default::default());
        view.simulate_keystrokes("right");
        view.run_until_parked();
        view.update(|_, cx| {
            let doc = editor.read(cx).doc().unwrap();
            check_rect(
                doc.page_images(0)[1].rect,
                [qr[0] + 1., qr[1], qr[2] + 1., qr[3]],
            );
        });
        view.dispatch_action(gpui_component::input::Undo);
        view.run_until_parked();
    }

    // Move still treats a reopened QR as a single page component.
    let underlying = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .save_bytes(e.id().unwrap())
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open("saved.pdf", None, bytes, None)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::Move), w, cx);
            e.doc().unwrap().page_images(0)[0].rect
        })
    });
    view.run_until_parked();
    let start = screen_at(&mut view, &editor, [150., 350.]);
    let end = screen_at(&mut view, &editor, [170., 340.]);
    view.simulate_mouse_down(start, MouseButton::Left, Default::default());
    view.simulate_mouse_move(end, MouseButton::Left, Default::default());
    view.simulate_mouse_up(end, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let images = editor.read(cx).doc().unwrap().page_images(0);
        check_rect(images[0].rect, underlying);
        check_rect(
            images[1].rect,
            [qr[0] + 20., qr[1] - 10., qr[2] + 20., qr[3] - 10.],
        );
    });
}

#[gpui::test]
fn qr_placement_survives_pdf_reopen_and_image_export(cx: &mut TestAppContext) {
    const LINK: &str = "https://example.com/path?q=42";
    let (editor, mut view) = picture_view(cx, false);
    for image_input in [false, true] {
        let depth = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                if image_input {
                    let mut input = std::io::Cursor::new(Vec::new());
                    image::RgbImage::from_pixel(600, 600, image::Rgb([120, 140, 160]))
                        .write_to(&mut input, image::ImageFormat::Png)
                        .unwrap();
                    let (_, pdf) = e
                        .workspace
                        .primary
                        .session
                        .convert_to_pdf("photo.png", &Arc::new(input.into_inner()))
                        .unwrap();
                    let id = e
                        .workspace
                        .primary
                        .session
                        .open_new("photo.png.pdf", pdf)
                        .unwrap();
                    e.switch(Some(id), cx);
                }
                e.dispatch(Command::Mode(Tool::QrCode), w, cx);
                e.doc().unwrap().undo_depth()
            })
        });
        let position = screen_at(&mut view, &editor, [60., 160.]);
        view.simulate_click(position, Default::default());
        view.simulate_input(LINK);
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let doc = e.doc().unwrap();
                assert_eq!(doc.undo_depth(), depth + 1);
                let bytes = e.workspace.primary.session.save_bytes(doc.id).unwrap();
                let mut verify = crate::document::session();
                let id = verify.open("saved.pdf", None, bytes, None).unwrap();
                let saved = verify.get(id).unwrap();
                assert_eq!(saved.page_images(0).len(), 2);
                let rect =
                    super::super::user_to_view(&saved.info.pages[0], saved.page_images(0)[1].rect);
                let [width, height] = dimensions(rect);
                assert!((width - height).abs() < 0.01);
                let png = skaf_pdf_engine::export::Exporter::new(saved)
                    .png(0, 144.)
                    .unwrap();
                let page = image::load_from_memory(&png).unwrap().into_luma8();
                let code =
                    qrcodegen::QrCode::encode_text(LINK, qrcodegen::QrCodeEcc::Medium).unwrap();
                let modules = code.size() + 8;
                for y in 0..modules {
                    for x in 0..modules {
                        let center = |origin, n| {
                            (2. * (origin + (f64::from(n) + 0.5) * width / f64::from(modules)))
                                as u32
                        };
                        let pixel = page.get_pixel(center(rect[0], x), center(rect[1], y));
                        assert_eq!(
                            pixel[0] < 128,
                            code.get_module(x - 4, y - 4),
                            "module {x}, {y}"
                        );
                    }
                }
                e.dispatch(Command::Undo, w, cx);
                assert_eq!(e.doc().unwrap().page_images(0).len(), 1);
            });
        });
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn qr_rotation_survives_inline_edit_undo_and_reopen(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Mode(Tool::QrCode), w, cx)));
    let origin = screen_at(&mut view, &editor, [220., 420.]);
    view.simulate_click(origin, Default::default());
    view.simulate_input("original");
    view.run_until_parked();
    let center = screen_at(&mut view, &editor, [274., 366.]);
    let turn = |view: &mut VisualTestContext, delta: Point<Pixels>| {
        let knob = view.debug_bounds("frame-rotate").unwrap().center();
        let shift = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        view.simulate_mouse_down(knob, MouseButton::Left, shift);
        view.simulate_mouse_move(center + delta, MouseButton::Left, shift);
        view.simulate_mouse_up(center + delta, MouseButton::Left, shift);
        view.run_until_parked();
    };
    turn(&mut view, point(px(52.), px(-50.)));
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    let check = |e: &Editor, angle: f64, expected: &str| {
        let (index, area, text) = e.qr_at([274., 214.]).unwrap();
        assert_eq!(text, expected);
        assert_eq!(index, 1);
        assert!((area.angle - angle).abs() < 0.01, "{area:?}");
        check_rect(area.unrotated_bounds(), [220., 160., 328., 268.]);
        let doc = e.doc().unwrap();
        let image = &doc.page_images(0)[1];
        check_rect(
            super::super::user_to_view(&doc.info.pages[0], image.rect),
            area.bounds(),
        );
        assert!((image.matrix[1] + 108. * angle.to_radians().sin()).abs() < 0.01);
    };
    view.update(|_, cx| check(editor.read(cx), 45., "original"));
    turn(&mut view, point(px(75.), px(0.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            check(e, 90., "original");
            e.dispatch(Command::Undo, w, cx);
            check(e, 45., "original");
            e.dispatch(Command::Redo, w, cx);
            check(e, 90., "original");
            let bytes = e
                .workspace
                .primary
                .session
                .save_bytes(e.id().unwrap())
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open("rotated.pdf", None, bytes, None)
                .unwrap();
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::QrCode), w, cx);
            check(e, 90., "original");
        })
    });
    view.run_until_parked();
    let hit = screen_at(&mut view, &editor, [274., 366.]);
    view.simulate_click(hit, Default::default());
    view.run_until_parked();
    view.simulate_input("edited");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.update(|_, cx| check(editor.read(cx), 90., "edited"));
}
