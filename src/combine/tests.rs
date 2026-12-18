use super::{
    CARD_WIDTH, FileLogo, GAP, LIST_HEIGHT, Overlay, Pages, PreviewKey, PreviewSize, SourceStatus,
    ViewMode,
};
use crate::{Command, Editor, Pick, Preferences, Root, document};
use baya_pdf_engine::{
    SourceKind,
    render::{PageRenderer, RenderRequest},
};
use gpui::{
    AppContext as _, ExternalPaths, FileDropEvent, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::sync::atomic::AtomicBool;

fn draw(view: &mut VisualTestContext) {
    view.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    draw(view);
    let position = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("Missing {id}"))
        .center();
    view.simulate_click(position, Modifiers::default());
    view.run_until_parked();
}

#[test]
fn file_logos_distinguish_office_families_and_use_the_detected_preview_type() {
    for (name, expected) in [
        ("Letter.RTF", FileLogo::Word("RTF".into())),
        ("Draft.v2.DoCx", FileLogo::Word("DOCX".into())),
        ("Budget.XLSX", FileLogo::Excel("XLSX".into())),
        ("Report.ods", FileLogo::Excel("ODS".into())),
        ("Slides.pptx", FileLogo::PowerPoint("PPTX".into())),
        ("Slides.PPSM", FileLogo::PowerPoint("PPSM".into())),
        ("Slides.odp", FileLogo::PowerPoint("ODP".into())),
    ] {
        assert_eq!(
            FileLogo::for_source(name, Some(SourceKind::Office)),
            expected
        );
    }
    assert_eq!(
        FileLogo::for_source("Renamed.docx", Some(SourceKind::Pdf)),
        FileLogo::Pdf
    );
    assert_eq!(
        FileLogo::for_source("Artwork.webp", Some(SourceKind::Image)),
        FileLogo::Image
    );
    assert_eq!(
        FileLogo::for_source("Notes.txt", Some(SourceKind::Text)),
        FileLogo::Text
    );
}

fn open_combine_workspace(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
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
    (editor, VisualTestContext::from_window(window.into(), cx))
}

#[gpui::test]
fn combine_options_rise_into_place(cx: &mut TestAppContext) {
    let (_, mut view) = open_combine_workspace(cx);
    view.update(|_, cx| cx.set_reduce_motion(false));
    click(&mut view, "combine-options-0");
    let mut top = |ms| {
        view.executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        draw(&mut view);
        view.debug_bounds("combine-options-done").unwrap().top()
    };
    let start = top(0);
    let middle = top(48);
    let end = top(147);
    assert!(start > middle && middle > end);
    assert_eq!(start - end, px(12.));
}

#[gpui::test]
fn add_files_uses_each_office_files_final_extension(cx: &mut TestAppContext) {
    let (editor, mut view) = open_combine_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let cases = [
        ("Report.v2.PpTx", FileLogo::PowerPoint("PPTX".into())),
        ("Report.pptx.docx", FileLogo::Word("DOCX".into())),
        ("Report.XLSX", FileLogo::Excel("XLSX".into())),
        ("Report.xlsm", FileLogo::Excel("XLSM".into())),
    ];
    let paths = cases
        .iter()
        .map(|(name, _)| {
            let path = folder.path().join(name);
            // All four formats have the same ZIP signature. Conversion is deferred.
            std::fs::write(&path, b"PK\x03\x04").unwrap();
            path
        })
        .collect();
    click(&mut view, "combine-empty-add");
    cx.simulate_path_prompt_response(|_| Some(paths));
    view.run_until_parked();
    draw(&mut view);
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.items.len(), cases.len());
        for (item, (name, expected)) in ws.items.iter().zip(cases) {
            let source = &ws.sources[&item.source];
            assert_eq!(source.name, name);
            let SourceStatus::QueuedOffice(logo) = &source.status else {
                panic!("Expected a queued Office file for {name}");
            };
            assert_eq!(logo, &expected);
        }
    });
}

#[gpui::test]
fn unsupported_formats_show_extensions_and_stay_out_of_the_merge(cx: &mut TestAppContext) {
    let (editor, mut view) = open_combine_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let files = [
        ("Archive.v2.ZiP", Some("ZIP")),
        ("Clip.mp4", Some("MP4")),
        ("Project.sketch", Some("SKETCH")),
        ("README", Some("FILE")),
        (".hidden", Some("FILE")),
        ("Broken.PDF", None),
        ("Missing.zip", None),
    ];
    let mut paths = Vec::new();
    for (name, _) in files {
        let path = folder.path().join(name);
        if name != "Missing.zip" {
            std::fs::write(&path, b"unknown file contents").unwrap();
        }
        paths.push(path);
    }
    let pdf = folder.path().join("Renamed.zip");
    let blank = document::session().create_blank(410., 720., 1).unwrap();
    std::fs::write(&pdf, blank.as_slice()).unwrap();
    paths.push(pdf);
    draw(&mut view);
    let position = view.debug_bounds("combine-drop-card").unwrap().center();
    view.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(paths.into_iter().collect()),
    });
    view.simulate_event(FileDropEvent::Submit { position });
    view.simulate_event(FileDropEvent::Ended);
    view.run_until_parked();
    click(&mut view, "combine-list-0");
    draw(&mut view);
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let ws = editor.combine.as_mut().unwrap();
            for (index, (name, expected)) in files.into_iter().enumerate() {
                let SourceStatus::Failed(error) = &ws.sources[&index].status else {
                    panic!("Expected {name} to be unavailable");
                };
                assert_eq!(error.unsupported_extension.as_deref(), expected, "{name}");
                assert!(!error.message.is_empty());
            }
            assert!(matches!(
                ws.sources[&files.len()].status,
                SourceStatus::Ready(_)
            ));
            assert!(!ws.can_combine());
            ws.options.skip_unavailable = true;
            assert!(ws.can_combine());
            let plan = ws.merge_plan();
            assert_eq!(plan.skipped, files.len());
            assert_eq!(plan.inputs.len(), 1);
        });
    });
}

#[gpui::test]
fn combine_workspace_queues_word_files_selected_in_add_files(cx: &mut TestAppContext) {
    let (editor, mut view) = open_combine_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let word = folder.path().join("Letter.rtf");
    std::fs::write(&word, br"{\rtf1\ansi A letter for Combine Files.\par}").unwrap();
    let pdf = folder.path().join("Document.pdf");
    let blank = document::session().create_blank(410., 720., 1).unwrap();
    std::fs::write(&pdf, blank.as_slice()).unwrap();

    let original_doc = view.update(|_, cx| editor.read(cx).doc().map(|doc| doc.id));
    click(&mut view, "combine-empty-add");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple);
        Some(vec![word.clone(), pdf])
    });
    view.run_until_parked();

    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert!(matches!(
            ws.sources[&0].status,
            SourceStatus::QueuedOffice(FileLogo::Word(ref ext)) if ext.as_ref() == "RTF"
        ));
        assert!(matches!(ws.sources[&1].status, SourceStatus::Ready(_)));
        assert!(ws.items[0].pages.included().is_empty());
        assert!(ws.can_combine());
    });

    click(&mut view, "combine-list-0");
    click(&mut view, "move-down-0");
    let plan = view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!([ws.items[0].source, ws.items[1].source], [1, 0]);
        ws.merge_plan()
    });

    let mut session = document::session();
    let converted = session.create_blank(420., 720., 1).unwrap();
    let mut converted_paths = Vec::new();
    let (bytes, skipped) = plan
        .run_with_office(&AtomicBool::new(false), |name, path| {
            assert_eq!(name, "Letter.rtf");
            converted_paths.push(path.to_path_buf());
            Ok(converted.clone())
        })
        .unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(converted_paths, [word]);
    let id = session.open_new("Combined.pdf", bytes).unwrap();
    let merged = session.get(id).unwrap().export_source();
    assert_eq!(merged.sizes, [(410., 720.), (420., 720.)]);

    click(&mut view, "remove-0");
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.items.len(), 1);
        assert!(matches!(
            ws.sources[&0].status,
            SourceStatus::QueuedOffice(FileLogo::Word(ref ext)) if ext.as_ref() == "RTF"
        ));
        assert!(ws.can_combine(), "an Office-only queue can be combined");
    });

    click(&mut view, "remove-0");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let ws = editor.combine.as_ref().unwrap();
        assert!(ws.items.is_empty() && ws.sources.is_empty());
        assert!(!ws.can_combine());
        assert_eq!(editor.doc().map(|doc| doc.id), original_doc);
    });
}

#[gpui::test]
fn combine_workspace_previews_and_merges_images_with_a_pdf(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let folder = tempfile::tempdir().unwrap();
    let png = folder.path().join("Photo.PNG");
    let pdf = folder.path().join("Document.pdf");
    let jpeg = folder.path().join("Scan.jpg");
    image::RgbImage::from_pixel(48, 64, image::Rgb([255, 0, 0]))
        .save_with_format(&png, image::ImageFormat::Png)
        .unwrap();
    image::RgbImage::from_pixel(72, 48, image::Rgb([0, 0, 255]))
        .save_with_format(&jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let blank = document::session().create_blank(410., 720., 1).unwrap();
    std::fs::write(&pdf, blank.as_slice()).unwrap();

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
    click(&mut view, "combine-empty-add");
    cx.simulate_path_prompt_response(|_| Some(vec![png, pdf]));
    view.run_until_parked();

    draw(&mut view);
    let position = point(px(690.), px(305.));
    view.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([jpeg].into_iter().collect()),
    });
    view.simulate_event(FileDropEvent::Submit { position });
    view.simulate_event(FileDropEvent::Ended);
    view.run_until_parked();

    click(&mut view, "preview-0");
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        let detail = PreviewKey {
            source: 0,
            page: 0,
            size: PreviewSize::Detail,
        };
        assert!(ws.presented_preview == Some(detail));
        assert!(ws.images[&detail].is_some());
    });
    click(&mut view, "combine-overlay-close-0");
    click(&mut view, "combine-submit");

    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(!editor.combine_open());
        let doc = editor.doc().unwrap();
        let export = doc.export_source();
        assert_eq!(export.sizes, [(48., 64.), (410., 720.), (72., 48.)]);
        let mut renderer = PageRenderer::new(export.bytes, export.config);
        for (page, expected) in [(0, [255, 0, 0]), (2, [0, 0, 255])] {
            let rendered = renderer.render(RenderRequest {
                page,
                scale: 1.,
                ..Default::default()
            });
            assert!(rendered.error.is_none(), "{:?}", rendered.error);
            let center = ((rendered.height / 2 * rendered.width + rendered.width / 2) * 4) as usize;
            let rgb = &rendered.rgba[center..center + 3];
            assert!(
                rgb.iter()
                    .zip(expected)
                    .all(|(value, expected)| value.abs_diff(expected) <= 15),
                "page {page} rendered {rgb:?}, expected {expected:?}"
            );
        }
    });
}

#[gpui::test]
fn combine_workspace_reorders_expanded_pages_across_files(cx: &mut TestAppContext) {
    reorder_expanded_pages(cx, true);
}

#[gpui::test]
fn combine_drag_lifts_and_settles_tiles_with_motion_enabled(cx: &mut TestAppContext) {
    reorder_expanded_pages(cx, false);
}

fn reorder_expanded_pages(cx: &mut TestAppContext, reduced_motion: bool) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(reduced_motion);
    });
    let folder = tempfile::tempdir().unwrap();
    let session = document::session();
    let a = session
        .combine(&[
            ("First".into(), session.create_blank(410., 720., 1).unwrap()),
            (
                "Second".into(),
                session.create_blank(420., 720., 1).unwrap(),
            ),
        ])
        .unwrap();
    let b = session.create_blank(430., 720., 1).unwrap();
    let paths = [("A.pdf", &a), ("B.pdf", &b)].map(|(name, pdf)| {
        let path = folder.path().join(name);
        std::fs::write(&path, pdf.as_slice()).unwrap();
        path
    });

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
    assert!(!cx.did_prompt_for_paths());
    click(&mut view, "combine-empty-add");
    assert!(cx.did_prompt_for_paths());
    let [file_a, file_b] = paths;
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple);
        Some(vec![file_a])
    });
    view.run_until_parked();
    draw(&mut view);
    let position = point(px(690.), px(305.));
    view.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([file_b].into_iter().collect()),
    });
    view.simulate_event(FileDropEvent::Submit { position });
    view.simulate_event(FileDropEvent::Ended);

    click(&mut view, "expand-0");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let ws = editor.combine.as_ref().unwrap();
        assert_eq!(ws.items.len(), 3);
        assert!(matches!(ws.items[1].pages, Pages::Page(1)));
    });

    draw(&mut view);
    let source = view.debug_bounds("combine-page-0-1").unwrap();
    let target = view.debug_bounds("combine-file-1-0").unwrap();
    let origin = point(source.left() + px(23.), source.center().y);
    let drop_at = point(target.right() - px(22.), target.center().y);
    let modifiers = Modifiers::default();
    if !reduced_motion {
        view.simulate_mouse_down(origin, MouseButton::Left, modifiers);
        view.simulate_mouse_move(
            origin + point(px(14.), px(0.)),
            MouseButton::Left,
            modifiers,
        );
        view.simulate_mouse_up(origin, MouseButton::Left, modifiers);
        draw(&mut view);
        view.update(|_, cx| {
            let ws = editor.read(cx).combine.as_ref().unwrap();
            assert!(ws.dragging.is_none());
            assert!(ws.reorder.is_none());
            assert!(matches!(ws.items[1].pages, Pages::Page(1)));
        });
    }
    view.simulate_mouse_down(origin, MouseButton::Left, modifiers);
    view.simulate_mouse_move(
        origin + point(px(14.), px(0.)),
        MouseButton::Left,
        modifiers,
    );
    view.simulate_mouse_move(drop_at, MouseButton::Left, modifiers);
    draw(&mut view);
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.dragging, Some(1));
        assert!(ws.drop.is_some_and(|drop| drop.item == 2 && drop.after));
    });
    view.simulate_mouse_up(drop_at, MouseButton::Left, modifiers);
    view.run_until_parked();
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert!(ws.dragging.is_none() && ws.drop.is_none());
        if reduced_motion {
            assert!(ws.reorder.is_none());
        } else {
            let reorder = ws
                .reorder
                .as_ref()
                .expect("pointer drop settles the reordered tiles");
            assert_eq!(
                reorder.tile(1, false, 0.5),
                Some((point(px((CARD_WIDTH + GAP) / 2.), px(0.)), 1.))
            );
            assert_eq!(
                reorder.tile(1, true, 0.5),
                Some((point(px(0.), px(LIST_HEIGHT / 2.)), 1.))
            );
            assert_eq!(
                reorder.tile(2, false, 0.5),
                Some((point(px(0.), px(4.)), 0.875))
            );
        }
    });
    click(&mut view, "combine-list-0");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let ws = editor.combine.as_ref().unwrap();
        assert!(ws.mode == ViewMode::List);
        assert!(ws.reorder.is_none());
        assert_eq!(
            ws.items.iter().map(|item| item.source).collect::<Vec<_>>(),
            [0, 1, 0]
        );
    });

    click(&mut view, "combine-submit");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(!editor.combine_open());
        let result = editor.doc().unwrap();
        assert_eq!(result.name, "Combined.pdf");
        assert_eq!(
            result
                .info
                .pages
                .iter()
                .map(|page| page.width)
                .collect::<Vec<_>>(),
            [410., 430., 420.]
        );
        assert!(result.path.is_none());
    });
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
            assert!(ws.overlay == Some(Overlay::Preview(detail(requested))));
            assert!(ws.presented_preview == Some(detail(shown)));
            assert!(ws.images[&detail(shown)].is_some());
        });
    };
    assert_preview(&mut view, 0, 0);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            ws.preview_busy = true;
            ws.retain_images(|key| key.size != PreviewSize::Detail || key.page == 0, cx);
        });
    });
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 1, 0);
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 2, 0);

    // A delayed completion for page 2 must not replace the painted page while page 3 is pending.
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            let stale = crate::content::raster(1, 1, vec![255; 4]).unwrap();
            ws.images.insert(detail(1), Some(stale));
            ws.refresh_presented_preview();
            cx.notify();
        });
    });
    assert_preview(&mut view, 2, 0);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            ws.retain_images(|key| *key != detail(1), cx);
            ws.preview_busy = false;
            cx.notify();
        });
    });
    draw(&mut view);
    view.run_until_parked();
    assert_preview(&mut view, 2, 2);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let ws = editor.combine.as_mut().unwrap();
            ws.preview_busy = true;
            ws.retain_images(|key| *key != detail(1), cx);
        });
    });
    click(&mut view, "combine-preview-prev-0");
    assert_preview(&mut view, 1, 2);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.combine.as_mut().unwrap().preview_busy = false;
            cx.notify();
        });
    });
    draw(&mut view);
    view.run_until_parked();
    assert_preview(&mut view, 1, 1);
    click(&mut view, "combine-preview-next-0");
    assert_preview(&mut view, 2, 2);
}

#[test]
fn combine_releases_an_independent_conversion_before_loading_the_next() {
    use super::{MergeFile, MergePlan, Options};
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
    let super::SourceStatus::Ready(ready) =
        super::prepare("Draft.pdf", super::InputFile::Disk(path.clone())).unwrap()
    else {
        panic!("the first revision should be ready to combine");
    };
    let replacement = session.create_blank(420., 720., 1).unwrap();
    std::fs::write(&path, replacement.as_slice()).unwrap();
    let (bytes, skipped) = super::MergePlan {
        inputs: vec![(
            0,
            super::MergeFile::Ready {
                name: "Draft.pdf".into(),
                snapshot: ready.snapshot,
                range: None,
                password: ready.password,
            },
        )],
        skipped: 0,
        options: super::Options::default(),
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
