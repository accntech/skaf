use super::super::PreviewBatch;
use super::*;

#[test]
fn preview_neighbors_are_bounded_and_keep_source_and_size() {
    for size in [PreviewSize::Thumbnail, PreviewSize::Detail] {
        let key = |page| PreviewKey {
            source: 17,
            page,
            size,
        };
        for (page, count, prev, next) in [
            (0, 1, None, None),
            (0, 4, None, Some(1)),
            (2, 4, Some(1), Some(3)),
            (3, 4, Some(2), None),
            (0, 0, None, None),
            (4, 4, None, None),
            (usize::MAX, usize::MAX, None, None),
            (usize::MAX - 1, usize::MAX, Some(usize::MAX - 2), None),
        ] {
            let (previous, following) = key(page).neighbors(count);
            assert!(previous == prev.map(key), "previous for {page}/{count}");
            assert!(following == next.map(key), "next for {page}/{count}");
        }
    }
}

#[gpui::test]
fn combine_preview_holds_the_painted_page_during_rapid_turns(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Preview.pdf");
    let bytes = document::session().create_blank(612., 792., 4).unwrap();
    std::fs::write(&path, bytes.as_slice()).unwrap();
    let mut editor = None;
    let window = cx.open_window(size(px(900.), px(630.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            editor.dispatch(Command::Pick(Pick::Combine), w, cx);
            editor.add_combine_paths(vec![path], w, cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
    click(&mut view, "preview-0");

    let detail = |page| PreviewKey {
        source: 0,
        page,
        size: PreviewSize::Detail,
    };
    let assert_preview = |view: &mut VisualTestContext, requested, shown| {
        view.update(|_, cx| {
            let ws = editor.read(cx).combine.as_ref().unwrap();
            assert!(ws.overlay() == Some(Overlay::Preview(detail(requested))));
            // Prioritize the requested page, then forward, then backward, even
            // while an older image is still painted.
            let expected: &[usize] = match requested {
                0 => &[0, 1],
                1 => &[1, 2, 0],
                2 => &[2, 3, 1],
                3 => &[3, 2],
                _ => panic!("Expected a preview page"),
            };
            assert!(
                ws.detail_preview_keys()
                    .into_iter()
                    .eq(expected.iter().copied().map(detail))
            );
            assert!(ws.presented_preview == Some(detail(shown)));
            assert!(ws.images[&detail(shown)].is_some());
        });
    };
    // The label selector comes from the string used by the actual footer.
    let painted = |view: &mut VisualTestContext, label| {
        draw(view);
        assert!(view.debug_bounds(label).is_some(), "missing {label}");
        view.update(|w, _| {
            w.rendered_scene()
                .polychrome_sprites
                .iter()
                .find(|s| s.bounds.size.height.0 > 250. * w.scale_factor())
                .expect("rendered preview image")
                .tile
        })
    };
    click(&mut view, "combine-preview-prev-0");
    assert_preview(&mut view, 0, 0);
    let first = painted(&mut view, "Page 1 of 4");
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            ws.preview_batch = PreviewBatch::Rendering;
            ws.retain_images(|key| key.size != PreviewSize::Detail || key.page == 0, cx);
        });
    });
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 1, 0);
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 2, 0);
    assert_eq!(painted(&mut view, "Page 1 of 4"), first);

    // A delayed completion for page 2 must not replace the painted page while page 3 is pending.
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            let stale = crate::ui::raster(1, 1, vec![255; 4]).unwrap();
            ws.images.insert(detail(1), Some(stale));
            ws.refresh_presented_preview();
            cx.notify();
        });
    });
    assert_preview(&mut view, 2, 0);
    assert_eq!(painted(&mut view, "Page 1 of 4"), first);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            ws.retain_images(|key| *key != detail(1), cx);
            ws.preview_batch = PreviewBatch::Idle;
            cx.notify();
        });
    });
    draw(&mut view);
    view.run_until_parked();
    assert_preview(&mut view, 2, 2);
    let third = painted(&mut view, "Page 3 of 4");
    assert_ne!(third, first);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            ws.preview_batch = PreviewBatch::Rendering;
            ws.retain_images(|key| *key != detail(1), cx);
        });
    });
    click(&mut view, "combine-preview-prev-0");
    assert_preview(&mut view, 1, 2);
    assert_eq!(painted(&mut view, "Page 3 of 4"), third);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.combine.as_mut().unwrap().preview_batch = PreviewBatch::Idle;
            cx.notify();
        });
    });
    draw(&mut view);
    view.run_until_parked();
    assert_preview(&mut view, 1, 1);
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 2, 2);
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 3, 3);
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 3, 3);

    view.simulate_click(point(px(450.), px(315.)), Modifiers::default());
    assert_preview(&mut view, 3, 3);
    view.simulate_click(point(px(8.), px(315.)), Modifiers::default());
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .combine
                .as_ref()
                .unwrap()
                .overlay()
                .is_none()
        )
    });
}

#[test]
fn combine_releases_an_independent_conversion_before_loading_the_next() {
    use super::super::{MergeFile, MergePlan, Options};
    use std::sync::Arc;
    let plan = MergePlan {
        inputs: ["First.rtf", "Second.rtf"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                (
                    index as u64,
                    MergeFile::Office {
                        name: name.into(),
                        path: name.into(),
                    },
                )
            })
            .collect(),
        skipped: 0,
        options: Options::default(),
    };
    let mut first = None;
    let (merged, skipped) = plan
        .run_with_office(&AtomicBool::new(false), |name, _| {
            let bytes = document::session().create_blank(410., 720., 1)?;
            if name == "First.rtf" {
                first = Some(Arc::downgrade(&bytes));
            } else {
                assert!(
                    first.as_ref().unwrap().upgrade().is_none(),
                    "the prior source PDF was still retained during conversion"
                );
            }
            Ok(bytes)
        })
        .unwrap();
    assert_eq!(skipped, 0);
    let mut session = document::session();
    let id = session.open_new("Combined.pdf", merged).unwrap();
    assert_eq!(session.get(id).unwrap().info.pages.len(), 2);
}

#[test]
fn combine_uses_the_previewed_disk_revision_after_the_source_is_replaced() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Draft.pdf");
    let mut session = document::session();
    let original = session.create_blank(400., 720., 1).unwrap();
    std::fs::write(&path, original.as_slice()).unwrap();
    let super::super::SourceStatus::Ready(ready) =
        super::super::prepare("Draft.pdf", super::super::InputFile::Disk(path.clone())).unwrap()
    else {
        panic!("the first revision should be ready to combine");
    };
    let replacement = session.create_blank(420., 720., 1).unwrap();
    std::fs::write(&path, replacement.as_slice()).unwrap();
    let (bytes, skipped) = super::super::MergePlan {
        inputs: vec![(
            0,
            super::super::MergeFile::Ready {
                name: "Draft.pdf".into(),
                snapshot: ready.snapshot,
                range: None,
                password: ready.password,
            },
        )],
        skipped: 0,
        options: super::super::Options::default(),
    }
    .run(&AtomicBool::new(false))
    .unwrap();
    assert_eq!(skipped, 0);
    let id = session.open_new("Combined.pdf", bytes).unwrap();
    assert_eq!(
        session.get(id).unwrap().export_source().sizes,
        [(400., 720.)]
    );
}

#[gpui::test]
fn combine_evicts_excess_thumbnails_even_when_all_are_visible(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let mut editor = None;
    let window = cx.open_window(size(px(900.), px(630.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            editor.dispatch(Command::Pick(Pick::Combine), w, cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let keys: Vec<_> = (0..256)
                .map(|page| PreviewKey {
                    source: 0,
                    page,
                    size: PreviewSize::Thumbnail,
                })
                .collect();
            let ws = editor.combine.as_mut().unwrap();
            ws.images.extend(keys.iter().map(|&key| (key, None)));
            editor.queue_combine_previews(keys, w, cx);
            assert!(editor.combine.as_ref().unwrap().images.len() <= 160);
        });
    });
}
