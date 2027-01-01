use super::*;

#[gpui::test]
fn empty_drop_card_uses_custom_theme(cx: &mut TestAppContext) {
    let mut prefs = Preferences {
        follow_system: false,
        dark: true,
        ..Preferences::default()
    };
    let format = Some(crate::FileFormat::Pdf);
    let mut palettes = prefs.palettes(format);
    palettes.dark.background = 0x212238;
    palettes.dark.foreground = 0xe0e3ff;
    palettes.dark.accent = 0xc9a5f4;
    prefs.set_palettes(format, palettes);
    let colors = palettes.dark.colors(true);
    let (_, mut view) = combine_with_preferences(cx, prefs);
    draw(&mut view);
    let position = view.debug_bounds("combine-drop-card").unwrap().center();
    let assert_colors = |view: &mut VisualTestContext, fill, border| {
        draw(view);
        view.update(|w, _| {
            let center = position.scale(w.scale_factor());
            let card_quads = || {
                w.rendered_scene().quads.iter().filter(|quad| {
                    quad.bounds.contains(&center) && quad.border_style == gpui::BorderStyle::Dashed
                })
            };
            assert!(card_quads().any(|quad| quad.background.as_solid() == Some(fill)));
            assert!(card_quads().any(|quad| quad.border_color == border));
        });
    };
    assert_colors(&mut view, colors.bg.into(), colors.ring.into());
    view.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(
            [std::path::PathBuf::from("example.pdf")]
                .into_iter()
                .collect(),
        ),
    });
    assert_colors(&mut view, colors.tint.into(), colors.primary.into());
    view.simulate_event(FileDropEvent::Exited);
    assert_colors(&mut view, colors.bg.into(), colors.ring.into());
}

#[test]
fn file_logos_distinguish_office_families_and_use_the_detected_preview_type() {
    for (name, expected) in [
        ("Letter.RTF", FileLogo::Docs("RTF".into())),
        ("Draft.v2.DoCx", FileLogo::Docs("DOCX".into())),
        ("Budget.XLSX", FileLogo::Sheets("XLSX".into())),
        ("Report.ods", FileLogo::Sheets("ODS".into())),
        ("Slides.pptx", FileLogo::Slides("PPTX".into())),
        ("Slides.PPSM", FileLogo::Slides("PPSM".into())),
        ("Slides.odp", FileLogo::Slides("ODP".into())),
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

#[gpui::test]
fn add_files_uses_each_office_files_final_extension(cx: &mut TestAppContext) {
    let (editor, mut view) = open_combine_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let cases = [
        ("Report.v2.PpTx", FileLogo::Slides("PPTX".into())),
        ("Report.pptx.docx", FileLogo::Docs("DOCX".into())),
        ("Report.XLSX", FileLogo::Sheets("XLSX".into())),
        ("Report.xlsm", FileLogo::Sheets("XLSM".into())),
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
            let plan = ws.merge_plan().unwrap();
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
            SourceStatus::QueuedOffice(FileLogo::Docs(ref ext)) if ext == "RTF"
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
        ws.merge_plan().unwrap()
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
            SourceStatus::QueuedOffice(FileLogo::Docs(ref ext)) if ext == "RTF"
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
    for disabled in ["combine-preview-prev-0", "combine-preview-next-0"] {
        click(&mut view, disabled);
        view.update(|_,cx|assert!(matches!(editor.read(cx).combine.as_ref().unwrap().overlay(),Some(Overlay::Preview(key)) if key.page==0)));
    }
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
