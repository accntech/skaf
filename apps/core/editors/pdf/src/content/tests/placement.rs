use super::*;

fn selected_picture(editor: &Editor) -> (ContentTarget, [f64; 4]) {
    let Some(Draft::Image(draft)) = editor.content.draft.as_ref() else {
        panic!("The picture inspector lost the selection");
    };
    assert!(draft.clean());
    let placement = draft.committed().unwrap();
    let target = match placement.target {
        super::super::PictureTarget::Image(index) => ContentTarget::Image(index),
        super::super::PictureTarget::Vector(index) => ContentTarget::Vector(index),
        super::super::PictureTarget::Added(_) => panic!("expected a page inventory target"),
    };
    let info = &editor.doc().unwrap().info.pages[0];
    (
        target,
        super::super::view_to_user(info, placement.area.bounds()),
    )
}

#[gpui::test]
fn releasing_image_and_artwork_gestures_applies_separate_undo_steps(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
    let start = screen_at(&mut view, &editor, [110., 380.]);
    let intermediate = screen_at(&mut view, &editor, [120., 380.]);
    let release = screen_at(&mut view, &editor, [150., 380.]);
    view.simulate_mouse_down(start, MouseButton::Left, Default::default());
    view.simulate_mouse_move(intermediate, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth);
        assert!(e.picture_drag_layers(0).is_some());
    });
    view.simulate_mouse_up(release, MouseButton::Left, Default::default());
    view.run_until_parked();
    let moved = [100., 340., 200., 420.];
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        check_rect(e.doc().unwrap().page_images(0)[0].rect, moved);
        let (target, rect) = selected_picture(e);
        assert_eq!(target, ContentTarget::Image(0));
        check_rect(rect, moved);
    });

    let start = screen_at(&mut view, &editor, [200., 340.]);
    let release = screen_at(&mut view, &editor, [230., 320.]);
    let freeform = gpui::Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(start, MouseButton::Left, freeform);
    view.simulate_mouse_up(release, MouseButton::Left, freeform);
    view.run_until_parked();
    let resized = [100., 320., 230., 420.];
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
        check_rect(selected_picture(e).1, resized);
    });
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            check_rect(e.doc().unwrap().page_images(0)[0].rect, moved);
            check_rect(selected_picture(e).1, moved);
            e.dispatch(Command::Redo, w, cx);
            check_rect(selected_picture(e).1, resized);
        });
    });
    view.run_until_parked();

    // Select the vector directly, even though the raster image is still selected.
    let start = screen_at(&mut view, &editor, [290., 240.]);
    let release = screen_at(&mut view, &editor, [320., 230.]);
    view.simulate_mouse_down(start, MouseButton::Left, Default::default());
    view.simulate_mouse_move(release, MouseButton::Left, Default::default());
    view.simulate_mouse_up(release, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 3);
            let (target, rect) = selected_picture(e);
            assert_eq!(target, ContentTarget::Vector(0));
            check_rect(rect, [270., 190., 370., 270.]);
            check_rect(e.doc().unwrap().page_images(0)[0].rect, resized);
            e.dispatch(Command::Undo, w, cx);
            check_rect(selected_picture(e).1, [240., 200., 340., 280.]);
        });
    });
}

#[gpui::test]
fn invalid_image_shows_a_toast_without_starting_placement(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    let dir = tempfile::tempdir().unwrap();
    let invalid = dir.path().join("invalid.png");
    std::fs::write(&invalid, b"not an image").unwrap();

    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.stage_image(&invalid, w, cx).unwrap());
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(!editor.content.loading);
        assert!(editor.content.draft.is_none());
        assert!(editor.dialog.is_none());
        assert!(
            editor
                .notices
                .toast
                .as_ref()
                .unwrap()
                .1
                .contains("selected image")
        );
    });

    let missing = dir.path().join("missing.png");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| e.stage_image(&missing, w, cx).unwrap());
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.notices.toast.is_none());
        assert!(editor.dialog.is_some());
    });
}

#[gpui::test]
fn placed_image_stays_editable_without_an_artwork_inventory(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    // A valid page that exceeds the image inventory's clip budget.
    let clips = "0 0 500 580 re W n\n".repeat(257);
    let mut file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    image::RgbImage::new(40, 30)
        .write_to(file.as_file_mut(), image::ImageFormat::Png)
        .unwrap();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let pdf = page_fixture(&format!("q\n{clips}Q"));
            let id = e
                .workspace
                .primary
                .session
                .open_new("Clipped.pdf", pdf)
                .unwrap();
            e.switch(Some(id), cx);
            e.stage_image(file.path(), w, cx).unwrap();
        });
    });
    view.run_until_parked();
    let start = screen_at(&mut view, &editor, [60., 360.]);
    let end = screen_at(&mut view, &editor, [140., 300.]);
    view.simulate_mouse_down(start, MouseButton::Left, Default::default());
    view.simulate_mouse_up(end, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.doc().unwrap().page_images(0).is_empty());
        assert!(e.clean_picture_selection());
    });
    let resized = screen_at(&mut view, &editor, [180., 270.]);
    view.simulate_mouse_down(end, MouseButton::Left, Default::default());
    view.simulate_mouse_up(resized, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        let doc = e.doc().unwrap();
        assert_eq!(doc.added().len(), 1);
        check_rect(
            super::super::added_image(doc, 0, 0).unwrap().rect,
            [60., 270., 180., 360.],
        );
        assert!(e.clean_picture_selection());
    });
    view.simulate_keystrokes("delete");
    view.update(|_, cx| assert!(editor.read(cx).doc().unwrap().added().is_empty()));
}

#[gpui::test]
fn placing_an_imported_image_applies_once_and_redo_reselects_it(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    let mut file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    image::RgbImage::new(40, 30)
        .write_to(file.as_file_mut(), image::ImageFormat::Png)
        .unwrap();
    let depth = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Pick(crate::Pick::Image), w, cx);
            e.doc().unwrap().undo_depth()
        })
    });
    cx.simulate_path_prompt_response(|_| Some(vec![file.path().to_owned()]));
    view.run_until_parked();
    let position = screen_at(&mut view, &editor, [65., 160.]);
    let thumbnail = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.rendered_scene()
                .polychrome_sprites
                .iter()
                .find_map(|sprite| {
                    let bounds = sprite.bounds.map(|v| px(v.0 / w.scale_factor()));
                    (bounds.size == size(px(48.), px(36.))).then_some(bounds)
                })
        })
    };
    view.simulate_mouse_move(position, None, Default::default());
    let preview = thumbnail(&mut view).expect("thumbnail beside the pointer");
    assert!(preview.left() > position.x && preview.top() > position.y);
    let delta = point(px(20.), px(12.));
    view.simulate_mouse_move(position + delta, None, Default::default());
    assert_eq!(thumbnail(&mut view).unwrap().origin, preview.origin + delta);
    view.simulate_mouse_move(point(px(1.), px(1.)), None, Default::default());
    assert!(thumbnail(&mut view).is_none());
    view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth));
    view.simulate_click(position, Default::default());
    view.run_until_parked();
    assert!(thumbnail(&mut view).is_none());
    let grip = view.update(|w, _| {
        let outlines: Vec<_> = w
            .rendered_scene()
            .quads
            .iter()
            .filter(|q| q.border_color == gpui::Hsla::from(gpui::rgb(0x1d73bc)))
            .map(|q| q.bounds.map(|v| px(v.0 / w.scale_factor())))
            .collect();
        let frame = outlines.iter().find(|b| b.size.width > px(8.)).unwrap();
        assert!((frame.origin - position).magnitude() < 2.);
        // GPUI may split a single border into several masked quads.
        for corner in [
            frame.origin,
            frame.top_right(),
            frame.bottom_left(),
            frame.bottom_right(),
        ] {
            assert!(
                outlines
                    .iter()
                    .any(|b| b.size == size(px(8.), px(8.)) && b.contains(&corner))
            );
        }
        frame.bottom_right()
    });
    view.simulate_mouse_down(grip, MouseButton::Left, Default::default());
    view.simulate_mouse_up(grip + delta, MouseButton::Left, Default::default());
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(dimensions(selected_picture(e).1)[0] > 40.);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
            e.dispatch(Command::Undo, w, cx);
            let before = e.doc().unwrap().page_images(0);
            assert_eq!(before.len(), 2);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            let (target, rect) = selected_picture(e);
            assert_eq!(target, ContentTarget::Image(1));
            check_rect(rect, before[1].rect);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(e.doc().unwrap().page_images(0).len(), 1);
            assert!(e.content.draft.is_none());
            assert_eq!(e.tool, Tool::EditImage);
            e.dispatch(Command::Redo, w, cx);
            let (target, rect) = selected_picture(e);
            assert_eq!(target, ContentTarget::Image(1));
            check_rect(rect, before[1].rect);
        })
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn overlapping_picture_moves_wait_for_confirmation_and_escape_can_discard(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, true);
    let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
    let start = screen_at(&mut view, &editor, [110., 380.]);
    let release = screen_at(&mut view, &editor, [150., 380.]);
    for confirm in [false, true] {
        view.simulate_mouse_down(start, MouseButton::Left, Default::default());
        view.simulate_mouse_move(release, MouseButton::Left, Default::default());
        view.simulate_mouse_up(release, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
            check_rect(
                e.doc().unwrap().page_images(0)[0].rect,
                [60., 340., 160., 420.],
            );
        });
        let button = view
            .debug_bounds("apply-overlapping-picture")
            .expect("Apply with overlap");
        assert_eq!(button.size.height, px(32.));
        assert!(view.debug_bounds("apply-content-draft").is_none());
        assert!(view.debug_bounds("cancel-content-draft").is_none());
        if confirm {
            view.simulate_click(button.center(), Default::default());
            view.update(|_, cx| {
                let e = editor.read(cx);
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
                check_rect(selected_picture(e).1, [100., 340., 200., 420.]);
            });
        } else {
            view.simulate_keystrokes("escape");
            view.update(|_, cx| {
                check_rect(selected_picture(editor.read(cx)).1, [60., 340., 160., 420.])
            });
        }
    }
}

#[cfg(debug_assertions)]
#[gpui::test]
fn save_as_resumes_after_confirming_an_overlapping_picture(cx: &mut TestAppContext) {
    use crate::{Form, document};

    let (editor, mut view) = picture_view(cx, true);
    let at = screen_at(&mut view, &editor, [110., 380.]);
    view.simulate_click(at, Default::default());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(e.nudge_image([40., 0.], w, cx));
            e.dispatch(Command::Save(true), w, cx);
            assert!(e.dialog.is_none());
            assert!(e.content.pending_command.is_some());
        })
    });
    view.run_until_parked();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Overlapping picture.pdf");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::SaveOverlap { .. })
            ));
            check_rect(
                e.doc().unwrap().page_images(0)[0].rect,
                [60., 340., 160., 420.],
            );
            e.dispatch(Command::Accept, w, cx);
            if let Some(Form::Error(message)) = e.dialog.as_ref().map(|d| &d.form) {
                panic!("Save As failed: {message}");
            }
            assert!(e.dialog.is_none());
        })
    });
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();

    let mut saved = document::session();
    let id = saved
        .open(
            "Overlapping picture.pdf",
            None,
            Arc::new(std::fs::read(&path).unwrap()),
            None,
        )
        .unwrap();
    check_rect(
        saved.get(id).unwrap().page_images(0)[0].rect,
        [100., 340., 200., 420.],
    );
}

#[gpui::test]
fn delete_key_removes_only_the_selected_image_and_undo_restores_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(960.), px(740.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let selected = [60., 340., 160., 420.];
    let neighbor = [240., 200., 340., 280.];
    view.update(|w, cx| {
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
                .open_new("Images.pdf", blank)
                .unwrap();
            e.switch(Some(id), cx);
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(40, 30)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            let bytes = Arc::new(png.into_inner());
            for rect in [selected, neighbor] {
                e.edit(
                    Edit::AddImage {
                        page: 0,
                        rect: Some(rect),
                        name: "Image.png".into(),
                        bytes: bytes.clone(),
                    },
                    cx,
                )
                .unwrap();
            }
            e.dispatch(Command::Mode(Tool::EditImage), w, cx);
            e.prepare_content_targets(cx);
        });
    });
    view.run_until_parked();
    let hit = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let [x, y] = e.doc().unwrap().info.pages[0].user_to_view_f64(110., 380.);
        e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
    });
    view.simulate_click(hit, Default::default());
    view.update(|_, cx| {
        let Some(Draft::Image(draft)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Expected a selected image");
        };
        assert!(matches!(
            draft.source,
            ImageSource::Existing(super::super::PicturePlacement {
                target: super::super::PictureTarget::Image(0),
                ..
            })
        ));
    });
    view.simulate_keystrokes("delete");
    view.update(|_, cx| {
        let e = editor.read(cx);
        let images = e.doc().unwrap().page_images(0);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].rect, neighbor);
        assert!(e.dialog.is_none() && e.content.draft.is_none());
        assert!(matches!(e.notices.notice_action, Some(Command::Undo)));
    });

    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    view.simulate_keystrokes(undo);
    view.update(|_, cx| {
        let images = editor.read(cx).doc().unwrap().page_images(0);
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].rect, selected);
        assert_eq!(images[1].rect, neighbor);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn image_rotation_follows_the_handle_and_keeps_the_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = picture_view(cx, false);
    let center = screen_at(&mut view, &editor, [110., 380.]);
    view.simulate_click(center, Default::default());
    view.run_until_parked();
    let knob = view.debug_bounds("frame-rotate").unwrap().center();
    let end = center + point(px(56.), px(-54.));
    let shift = gpui::Modifiers {
        shift: true,
        ..Default::default()
    };
    view.simulate_mouse_down(knob, MouseButton::Left, shift);
    view.simulate_mouse_move(end, MouseButton::Left, shift);
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.picture_drag_layers(0).is_some());
        check_rect(
            e.doc().unwrap().page_images(0)[0].rect,
            [60., 340., 160., 420.],
        );
    });
    view.simulate_mouse_up(end, MouseButton::Left, shift);
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let extent = 90. / 2_f64.sqrt();
            let rotated = [110. - extent, 380. - extent, 110. + extent, 380. + extent];
            check_rect(selected_picture(e).1, rotated);
            let image = &e.doc().unwrap().page_images(0)[0];
            check_rect(image.rect, rotated);
            assert!((image.matrix[1] + 100. / 2_f64.sqrt()).abs() < 0.01);
            e.dispatch(Command::Undo, w, cx);
            check_rect(selected_picture(e).1, [60., 340., 160., 420.]);
            e.dispatch(Command::Redo, w, cx);
            check_rect(selected_picture(e).1, rotated);
        })
    });
    view.run_until_parked();
    let outside = screen_at(&mut view, &editor, [205., 460.]);
    view.simulate_click(outside, Default::default());
    view.simulate_click(center, Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let Some(Draft::Image(draft)) = &editor.read(cx).content.draft else {
            panic!("missing picture")
        };
        let area = draft.area.unwrap();
        assert!((area.angle - 45.).abs() < 0.01);
        assert!((area.size[0] - 100.).abs() < 0.01);
        assert!((area.size[1] - 80.).abs() < 0.01);
    });
}
