use super::*;

#[gpui::test]
fn rapid_form_edits_keep_the_page_visible_and_scrolled(cx: &mut TestAppContext) {
    use skaf_pdf_engine::{Edit, NewField};

    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        let offset = point(px(-10.), px(-120.));
        editor.update(cx, |e, cx| {
            for (name, rect, kind) in [
                (
                    "Name",
                    [20., 600., 180., 622.],
                    NewField::Text { multiline: false },
                ),
                ("Confirm", [20., 550., 40., 570.], NewField::CheckBox),
            ] {
                e.edit(
                    Edit::AddField {
                        page: 0,
                        rect,
                        kind,
                        name: Some(name.into()),
                    },
                    cx,
                )
                .unwrap();
            }
            e.dispatch(Command::Zoom(2.), w, cx);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !editor.read(cx).preview.main_ready(0) {
            assert!(Instant::now() < deadline, "form did not render");
            w.draw(cx).clear(cx);
            std::thread::yield_now();
        }
        let before = editor.read(cx).preview.image(0, true).unwrap();
        editor.update(cx, |e, cx| {
            e.canvas_scroll.set_offset(offset);
            let name = e.form_hit(0, [30., 610.]).unwrap();
            let checkbox = e.form_hit(0, [30., 560.]).unwrap();
            // Edit before the renderer has caught up with the last ink stroke.
            add_stroke(e, cx);
            e.apply_field(name, None, "Sam".into(), cx).unwrap();
            e.dispatch(Command::ResetForm, w, cx);
            e.open_form_field(checkbox, w, cx).unwrap();
            assert!(Arc::ptr_eq(&before, &e.preview.image(0, true).unwrap()));
            assert_eq!(e.preview.pending(0).len(), 1);
            assert!(!e.preview.main_ready(0));
            assert_eq!(e.canvas_scroll.offset(), offset);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !editor.read(cx).preview.main_ready(0) {
            assert!(Instant::now() < deadline, "updated form did not render");
            w.draw(cx).clear(cx);
            assert!(editor.read(cx).preview.image(0, true).is_some());
            std::thread::yield_now();
        }
        let e = editor.read(cx);
        assert!(!Arc::ptr_eq(&before, &e.preview.image(0, true).unwrap()));
        assert!(e.preview.pending(0).is_empty());
        assert_eq!(e.preview.page.as_ref().unwrap().0.tag, e.preview.generation);
        assert_eq!(e.canvas_scroll.offset(), offset);
    });
}

#[gpui::test]
fn deleting_a_component_keeps_the_current_raster_until_it_rerenders(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let offset = point(px(-10.), px(-120.));
            e.canvas_scroll.set_offset(offset);
            e.preview.page = Some((RenderRequest::default(), pixels()));
            let before = e.preview.image(0, true).unwrap();
            add_stroke(e, cx);
            let index = e
                .doc()
                .unwrap()
                .info
                .annotations
                .iter()
                .filter(|annotation| annotation.page == 0)
                .map(|annotation| annotation.index)
                .max()
                .unwrap();
            e.dispatch(Command::DeleteComponent(0, index), w, cx);
            assert!(Arc::ptr_eq(&before, &e.preview.image(0, true).unwrap()));
            assert_eq!(e.canvas_scroll.offset(), offset);
            assert!(!e.preview.main_ready(0));
            assert!(e.preview.pending(0).is_empty());
        });
    });
}

#[gpui::test]
fn save_keeps_the_page_thumbnail_and_pending_ink_visible(cx: &mut TestAppContext) {
    use skaf_pdf_engine::render::Tile;

    let (editor, mut view) = open_editor(cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Preview.pdf");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let id = e.pdf_active().unwrap();
            crate::document::save(&mut e.workspace.primary.session, id, &path).unwrap();

            let request = RenderRequest {
                tag: e.preview.generation,
                ..Default::default()
            };
            let tile = RenderRequest {
                tile: Some(Tile {
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                }),
                scale: 6.,
                ..request
            };
            e.preview.page = Some((request, pixels()));
            e.preview.thumbs.insert(0, pixels());
            e.preview.detail.set_page(Some((tile, pixels().image)), cx);
            let main = e.preview.image(0, true).unwrap();
            let thumb = e.preview.image(0, false).unwrap();
            let detail = e.preview.detail.page.as_ref().unwrap().1.clone();
            add_stroke(e, cx);
            assert!(e.dirty());

            let generation = e.preview.generation;
            e.dispatch(Command::Save(false), w, cx);

            assert!(!e.dirty());
            let preview = &e.preview;
            assert_ne!(preview.generation, generation);
            assert!(Arc::ptr_eq(&main, &preview.image(0, true).unwrap()));
            assert!(Arc::ptr_eq(&thumb, &preview.image(0, false).unwrap()));
            assert!(Arc::ptr_eq(
                &detail,
                &preview.detail.page.as_ref().unwrap().1
            ));
            assert_eq!(preview.pending(0).len(), 1);
            assert_eq!(preview.thumbs[&0].marks().len(), 1);
            assert!(!preview.main_ready(0));
            assert!(!preview.thumbs[&0].is_current());
        });
    });
}

#[gpui::test]
fn zoomed_history_swaps_the_page_and_detail_together(cx: &mut TestAppContext) {
    use skaf_pdf_engine::render::Tile;

    cx.update(|cx| {
        let main = RenderRequest::default();
        let detail = RenderRequest {
            tile: Some(Tile {
                x: 0,
                y: 0,
                w: 2,
                h: 2,
            }),
            scale: 6.,
            ..main
        };
        for main_finishes_first in [true, false] {
            let old_page = pixels();
            let old_image = old_page.image.clone();
            let old_detail = pixels().image;
            let mut preview = Preview {
                page: Some((main, old_page)),
                ..Default::default()
            };
            preview
                .detail
                .set_page(Some((detail, old_detail.clone())), cx);
            preview.invalidate();
            let main = RenderRequest {
                tag: preview.generation,
                ..main
            };
            let detail = RenderRequest {
                tag: preview.generation,
                ..detail
            };
            let new_page = (main, pixels());
            let new_detail = (detail, pixels().image);
            let (remaining_main, remaining_detail) = if main_finishes_first {
                preview.staged.stage_main(new_page);
                (None, Some(new_detail))
            } else {
                preview.staged.stage_detail(new_detail);
                (Some(new_page), None)
            };
            preview.present_rasters(Some(detail), &[], cx);
            assert!(Arc::ptr_eq(&old_image, &preview.image(0, true).unwrap()));
            assert!(Arc::ptr_eq(
                &old_detail,
                &preview.detail.page.as_ref().unwrap().1
            ));
            assert_eq!(preview.detail_layers(0, 6.).count(), 1);

            if let Some(next) = remaining_main {
                preview.staged.stage_main(next);
            }
            if let Some(next) = remaining_detail {
                preview.staged.stage_detail(next);
            }
            preview.present_rasters(Some(detail), &[], cx);
            assert!(preview.main_ready(0));
            assert_eq!(preview.page.as_ref().unwrap().0, main);
            assert_eq!(preview.detail.page.as_ref().unwrap().0, detail);
            assert_eq!(preview.detail_layers(0, 6.).count(), 1);
        }

        let mut preview = Preview {
            page: Some((main, pixels())),
            ..Default::default()
        };
        preview.detail.set_page(Some((detail, pixels().image)), cx);
        preview.invalidate();
        let main = RenderRequest {
            tag: preview.generation,
            ..main
        };
        let detail = RenderRequest {
            tag: preview.generation,
            ..detail
        };
        preview.staged.stage_main((main, pixels()));
        preview.work.fail(detail, None);
        preview.present_rasters(Some(detail), &[], cx);
        assert!(preview.main_ready(0));
        assert!(preview.detail.page.is_none());
    });
}

#[gpui::test]
fn undo_and_redo_keep_the_page_visible_until_the_latest_render(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    let offset = point(px(-10.), px(-120.));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Zoom(6.), w, cx);
            e.canvas_scroll.set_offset(offset);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            w.draw(cx).clear(cx);
            let preview = &editor.read(cx).preview;
            if preview.work.queued().is_empty() && preview.detail_layers(0, 6.).count() == 1 {
                break;
            }
            assert!(Instant::now() < deadline, "zoomed page did not render");
            std::thread::yield_now();
        }
        let main = editor.read(cx).preview.image(0, true).unwrap();
        let thumb = editor.read(cx).preview.image(1, false).unwrap();
        editor.update(cx, add_stroke);
        // Redo while the undo render is still in flight.
        for cmd in [Command::Undo, Command::Redo] {
            editor.update(cx, |e, cx| e.dispatch(cmd, w, cx));
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let preview = &e.preview;
            assert!(Arc::ptr_eq(&main, &preview.image(0, true).unwrap()));
            assert!(Arc::ptr_eq(&thumb, &preview.image(1, false).unwrap()));
            assert_eq!(preview.detail_layers(0, 6.).count(), 1);
            assert_eq!(e.canvas_scroll.offset(), offset);
            assert!(!preview.main_ready(0));
            assert!(preview.pending(0).is_empty());
            assert!(preview.text(0).is_none());
            assert!(
                preview
                    .work
                    .queued()
                    .iter()
                    .any(|r| r.preview && r.page == 1)
            );
            assert!(
                preview
                    .work
                    .queued()
                    .iter()
                    .all(|r| r.tag == preview.generation)
            );
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !editor.read(cx).preview.work.queued().is_empty() {
            assert!(Instant::now() < deadline, "page render did not finish");
            std::thread::yield_now();
            w.draw(cx).clear(cx);
            let preview = &editor.read(cx).preview;
            assert!(preview.image(0, true).is_some());
            assert_eq!(preview.detail_layers(0, 6.).count(), 1);
        }
        let preview = &editor.read(cx).preview;
        assert!(preview.main_ready(0));
        assert_eq!(preview.page.as_ref().unwrap().0.tag, preview.generation);
        assert!(!Arc::ptr_eq(&main, &preview.image(0, true).unwrap()));
        assert!(!Arc::ptr_eq(&thumb, &preview.image(1, false).unwrap()));
        assert!(preview.text(0).is_some());
    });
}

#[gpui::test]
fn grid_drop_keeps_thumbnails_with_their_pages(cx: &mut TestAppContext) {
    grid_drop_and_settle(cx, true);
}

#[gpui::test]
fn grid_drop_retires_the_settling_state_when_motion_finishes(cx: &mut TestAppContext) {
    grid_drop_and_settle(cx, false);
}

fn grid_drop_and_settle(cx: &mut TestAppContext, reduce_motion: bool) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        cx.set_reduce_motion(reduce_motion);
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Grid, w, cx);
            editor.selection = BTreeSet::from([0, 2]);
        });
        w.draw(cx).clear(cx);
    });
    let start = view.debug_bounds("grid-page-0").unwrap().center();
    let end = view.debug_bounds("grid-page-1").unwrap().center();
    let modifiers = Modifiers::default();
    view.simulate_mouse_down(start, MouseButton::Left, modifiers);
    view.simulate_mouse_move(start + point(px(12.), px(0.)), MouseButton::Left, modifiers);
    view.simulate_mouse_move(end, MouseButton::Left, modifiers);
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert!(matches!(
            editor.read(cx).page_reorder,
            canvas::PageReorder::Dragging(_)
        ));
        let images = editor.update(cx, |editor, _| {
            (0..3)
                .map(|page| {
                    let thumb = pixels();
                    let image = thumb.image.clone();
                    editor.preview.thumbs.insert(page, thumb);
                    image
                })
                .collect::<Vec<_>>()
        });
        // Check the remapped thumbnails in the drop event's frame. A later
        // frame may already have replaced stale images with fresh renders.
        w.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position: end,
                button: MouseButton::Left,
                click_count: 1,
                modifiers,
            }),
            cx,
        );
        let editor = editor.read(cx);
        assert_eq!(editor.selection, BTreeSet::from([1, 2]));
        assert!(!cx.has_active_drag());
        if reduce_motion {
            assert!(matches!(editor.page_reorder, canvas::PageReorder::Idle));
        } else {
            assert!(matches!(
                editor.page_reorder,
                canvas::PageReorder::Settling(_)
            ));
        }
        for (new, old) in [1, 0, 2].into_iter().enumerate() {
            assert!(Arc::ptr_eq(
                &images[old],
                &editor.preview.image(new, false).unwrap()
            ));
        }
    });
    if !reduce_motion {
        view.executor().advance_clock(Duration::from_millis(200));
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(matches!(
                editor.read(cx).page_reorder,
                canvas::PageReorder::Idle
            ));
        });
    }
}

#[gpui::test]
fn history_does_not_reuse_pixels_from_a_reordered_page(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Move(1), w, cx);
            for cmd in [Command::Undo, Command::Redo] {
                let page = editor.page();
                editor.preview.page = Some((
                    RenderRequest {
                        page,
                        ..Default::default()
                    },
                    pixels(),
                ));
                editor.preview.thumbs.insert(page, pixels());
                editor.dispatch(cmd, w, cx);
                assert!(editor.preview.image(page, true).is_none());
                assert!(editor.preview.image(page, false).is_none());
            }
        })
    });
}
