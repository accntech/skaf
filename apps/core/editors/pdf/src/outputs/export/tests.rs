use super::{Command, Editor, Form, ImageFormat, Operation, OutputForm, Preferences, Root};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};

fn open(cx: &mut TestAppContext, command: Command) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(144., 216., 4)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Combined.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor.workspace.primary.tabs.view_mut(id).page = 2;
            editor.dispatch(command, w, cx);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    (
        VisualTestContext::from_window(window.into(), cx),
        editor.unwrap(),
    )
}

fn form(editor: &Editor) -> &OutputForm {
    let Form::Output(form) = &editor.dialog.as_ref().unwrap().form else {
        panic!("expected export dialog")
    };
    form
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    view.update(|w, cx| w.draw(cx).clear(cx));
    let center = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    view.simulate_click(center, Default::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
}

#[gpui::test]
fn custom_page_tiles_and_range_share_the_export_order(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    click(&mut view, "export-range");
    view.simulate_input("4, 1–2");
    click(&mut view, "export-page-3");
    click(&mut view, "export-page-1");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let form = form(editor);
        let export = form.export.as_deref().unwrap();
        assert_eq!(export.range.read(cx).value(), "4, 2-3");
        assert!(matches!(form.plan(cx, false).unwrap().operation,
            Operation::Images(pages, _, _) if pages == [3, 1, 2]));
        assert_eq!(export.action(3, false), "Export 3 images");
        assert_eq!(editor.page(), 2);
    });

    for page in ["export-page-4", "export-page-2", "export-page-3"] {
        click(&mut view, page);
    }
    view.update(|_, cx| {
        assert!(form(editor.read(cx)).plan(cx, false).is_err());
    });
    click(&mut view, "accept");
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn image_export_uses_options_from_the_active_format(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    click(&mut view, "export-png-transparent");
    click(&mut view, "TIFF");
    click(&mut view, "export-tiff-uncompressed");
    view.update(|_, cx| {
        assert!(matches!(
            form(editor.read(cx)).plan(cx, false).unwrap().operation,
            Operation::Images(_, _, ImageFormat::TiffUncompressed)
        ));
    });
    click(&mut view, "JPEG");
    view.update(|w, cx| {
        let quality = form(editor.read(cx))
            .export
            .as_deref()
            .unwrap()
            .jpeg_quality
            .clone();
        quality.update(cx, |field, cx| field.set_value("78", w, cx));
        assert!(matches!(
            form(editor.read(cx)).plan(cx, false).unwrap().operation,
            Operation::Images(_, _, ImageFormat::Jpeg { quality: 78 })
        ));
    });
    click(&mut view, "PNG");
    view.update(|_, cx| {
        assert!(matches!(
            form(editor.read(cx)).plan(cx, false).unwrap().operation,
            Operation::Images(_, _, ImageFormat::PngTransparent)
        ));
    });
}

#[gpui::test]
fn compact_export_keeps_the_footer_visible_during_preview_scroll(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    view.simulate_resize(size(px(390.), px(460.)));
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.change_export(super::Choice::Pages(super::Pages::All), w, cx);
            editor.change_export(super::Choice::Rename, w, cx);
            editor.change_export(super::Choice::FileList, w, cx);
        });
        w.draw(cx).clear(cx);
    });

    let footer = view.debug_bounds("accept").unwrap();
    assert!(footer.bottom() < px(460.));
    view.update(|w, cx| {
        let scroll = form(editor.read(cx))
            .export
            .as_deref()
            .unwrap()
            .scroll
            .clone();
        assert!(scroll.max_offset().y > px(0.));
        scroll.set_offset(gpui::point(px(0.), px(0.)));
        w.draw(cx).clear(cx);
    });
    assert_eq!(view.debug_bounds("accept").unwrap(), footer);
}

#[gpui::test]
fn image_export_confirms_once_and_keeps_options_after_picker_cancel(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let plan = form(editor).plan(cx, false).unwrap();
        assert_eq!(plan.files[0].name, "Combined page 3.png");
        assert_eq!(
            plan.export_detail(0, editor.doc()),
            "288 × 432 px · 144 dpi"
        );
        assert!(matches!(
            plan.operation,
            Operation::Images(_, 144., ImageFormat::Png)
        ));
    });
    click(&mut view, "JPEG");
    click(&mut view, "72 dpi");
    click(&mut view, "export-range");
    view.simulate_input("4, 1-2, 4");
    click(&mut view, "export-rename");
    view.simulate_input("Sheet.png");
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        assert_eq!(options.prompt.as_deref(), Some("Choose folder"));
        None
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.notices.last_output.is_none());
        let plan = form(editor).plan(cx, false).unwrap();
        let names = plan
            .files
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Sheet 4.jpg", "Sheet 1.jpg", "Sheet 2.jpg"]);
    });
    let folder = tempfile::tempdir().unwrap();
    click(&mut view, "accept");
    cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_owned()]));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
    assert_eq!(folder.path().read_dir().unwrap().count(), 3);
    let file = folder.path().join("Sheet 4.jpg");
    assert_eq!(image::image_dimensions(&file).unwrap(), (144, 216));
    assert!(std::fs::read(file).unwrap().starts_with(&[0xff, 0xd8]));
}

#[gpui::test]
fn invalid_resolution_blocks_enter_and_old_picker_cannot_save(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    click(&mut view, "TIFF");
    let resolution = view.update(|_, cx| {
        form(editor.read(cx))
            .export
            .as_ref()
            .unwrap()
            .resolution
            .clone()
    });
    view.update(|w, cx| {
        resolution.update(cx, |field, cx| {
            field.set_value("1201", w, cx);
            field.focus(w, cx);
        })
    });
    view.simulate_keystrokes("enter");
    assert!(!cx.did_prompt_for_new_path());
    view.update(|w, cx| resolution.update(cx, |field, cx| field.set_value("96", w, cx)));
    view.update(|_, cx| {
        let plan = form(editor.read(cx)).plan(cx, false).unwrap();
        assert_eq!(plan.files[0].name, "Combined page 3.tif");
        assert!(matches!(
            plan.operation,
            Operation::Images(_, 96., ImageFormat::Tiff)
        ));
    });
    view.simulate_keystrokes("enter");
    assert!(cx.did_prompt_for_new_path());
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Dismiss, w, cx);
            editor.dispatch(Command::Images, w, cx);
        })
    });
    let folder = tempfile::tempdir().unwrap();
    cx.simulate_new_path_selection(|_| Some(folder.path().join("stale.tif")));
    view.run_until_parked();
    assert!(folder.path().read_dir().unwrap().next().is_none());
}

#[gpui::test]
fn plain_text_defaults_to_all_and_retains_custom_page_order(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Text);
    let check = |view: &mut VisualTestContext, expected: &[usize]| {
        view.update(|_, cx| {
            let plan = form(editor.read(cx)).plan(cx, false).unwrap();
            assert_eq!(plan.files[0].name, "Combined.txt");
            assert!(matches!(plan.operation, Operation::Text(pages) if pages == expected));
        });
    };
    check(&mut view, &[0, 1, 2, 3]);
    click(&mut view, "export-range");
    view.simulate_input("4, 2, 4");
    check(&mut view, &[3, 1, 3]);
    click(&mut view, "export-current");
    check(&mut view, &[2]);
    click(&mut view, "export-range");
    check(&mut view, &[3, 1, 3]);
}

#[gpui::test]
fn pdf_save_and_save_as_follow_the_native_picker_workflow(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Save(false));
    assert!(cx.did_prompt_for_new_path());
    let folder = tempfile::tempdir().unwrap();
    cx.simulate_new_path_selection(|_| Some(folder.path().join("Version")));
    view.run_until_parked();
    let path = folder.path().join("Version.pdf");
    let original = std::fs::read(&path).unwrap();
    assert!(original.starts_with(b"%PDF-"));

    let remove_page = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            editor.update(cx, |editor, _| {
                let id = editor.id().unwrap();
                editor
                    .workspace
                    .primary
                    .session
                    .apply(id, crate::Edit::DeletePages { pages: vec![0] })
                    .unwrap();
            });
            w.draw(cx).clear(cx);
        });
    };
    remove_page(&mut view);
    let copy = folder.path().join("Version copy.pdf");
    view.dispatch_action(crate::SaveAs);
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|directory| {
        assert_eq!(directory, folder.path());
        None
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        let doc = editor.doc().unwrap();
        assert!(doc.dirty);
        assert_eq!(doc.path.as_deref(), path.to_str());
    });

    view.dispatch_action(crate::SaveAs);
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        let doc = editor.doc().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.path.as_deref(), copy.to_str());
        assert_eq!(doc.info.pages.len(), 3);
    });

    remove_page(&mut view);
    let before = std::fs::read(&copy).unwrap();
    view.dispatch_action(crate::SaveFile);
    assert!(!cx.did_prompt_for_new_path());
    let bytes = std::fs::read(&copy).unwrap();
    assert_ne!(bytes, before);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.info.pages.len(), 2);
        assert_eq!(doc.saved_bytes().as_slice(), bytes.as_slice());
    });
}

#[gpui::test]
fn image_export_writes_the_selected_format_without_saving_the_pdf(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    let folder = tempfile::tempdir().unwrap();
    for (label, extension, format) in [
        ("PNG", "png", image::ImageFormat::Png),
        ("JPEG", "jpg", image::ImageFormat::Jpeg),
        ("TIFF", "tif", image::ImageFormat::Tiff),
    ] {
        if label != "PNG" {
            view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Images, w, cx)));
        }
        click(&mut view, label);
        click(&mut view, "accept");
        assert!(cx.did_prompt_for_new_path());
        assert!(!cx.did_prompt_for_paths());
        let file = folder.path().join(format!("Renamed image.{extension}"));
        cx.simulate_new_path_selection(|_| Some(file.clone()));
        view.run_until_parked();
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), format);
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            assert_eq!(
                editor.notices.last_output.as_ref(),
                Some(&file.canonicalize().unwrap())
            );
            let doc = editor.doc().unwrap();
            assert!(doc.dirty && doc.path.is_none());
            assert_eq!(doc.name, "Combined.pdf");
        });
    }
}

#[gpui::test]
fn single_image_save_as_checks_replacement_again_after_confirmation(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Images);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Existing.png");
    std::fs::write(&path, b"original").unwrap();

    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    cx.simulate_prompt_answer("Cancel");
    view.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"original");

    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    std::fs::write(&path, b"external change").unwrap();
    cx.simulate_prompt_answer("Replace");
    view.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"external change");

    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    cx.simulate_prompt_answer("Replace");
    view.run_until_parked();
    assert_eq!(image::image_dimensions(&path).unwrap(), (288, 432));
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
}

#[gpui::test]
fn save_as_defaults_to_pdf_and_refuses_misleading_extensions(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Save(true));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("photo.png");
    std::fs::write(&path, b"keep").unwrap();
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.doc().unwrap().dirty);
        assert!(editor.notices.last_output.is_none());
    });
}

#[gpui::test]
fn restricted_pdf_can_be_saved_as_a_copy(cx: &mut TestAppContext) {
    use skaf_pdf_engine::{Edit, Protection};
    let (mut view, editor) = open(cx, Command::Fit);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let id = e.doc().unwrap().id;
            e.workspace
                .primary
                .session
                .apply(
                    id,
                    Edit::Protect(Protection {
                        permissions_password: Some("owner".into()),
                        copy: false,
                        ..Default::default()
                    }),
                )
                .unwrap();
            let bytes = e.workspace.primary.session.save_bytes(id).unwrap();
            let restricted = e
                .workspace
                .primary
                .session
                .open("Restricted.pdf", None, bytes, None)
                .unwrap();
            e.switch(Some(restricted), cx);
            assert!(!e.doc().unwrap().allows_copying());
            e.dispatch(Command::Save(true), w, cx);
            assert!(e.dialog.is_none());
        });
    });
    assert!(cx.did_prompt_for_new_path());
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Copy.PDF");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let bytes = std::fs::read(path).unwrap();
    let mut session = super::document::session();
    let reopened = session.open("Copy.PDF", None, bytes.into(), None).unwrap();
    assert!(!session.get(reopened).unwrap().allows_copying());
}

#[gpui::test]
fn configured_image_exports_use_quality_resolution_and_last_folder(cx: &mut TestAppContext) {
    use crate::saving::{Destination, ImageKind};

    let (mut view, editor) = open(cx, Command::Images);
    let folder = tempfile::tempdir().unwrap();
    let folder_path = folder.path().canonicalize().unwrap();
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Dismiss, w, cx);
            let defaults = &mut editor.prefs.saving;
            defaults.image_format = ImageKind::Jpeg;
            defaults.jpeg_quality = 75;
            defaults.dpi = 180;
            defaults.destination = Destination::LastUsed;
            defaults.last_folder = Some(folder_path.clone());
            defaults.remember_export_options = true;
            editor.dispatch(Command::Images, w, cx);
        });
        let plan = form(editor.read(cx)).plan(cx, false).unwrap();
        let Operation::Images(_, dpi, format) = plan.operation else {
            panic!("expected an image export");
        };
        assert_eq!(dpi, 180.);
        assert_eq!(format, ImageFormat::Jpeg { quality: 75 });
    });

    click(&mut view, "TIFF");
    click(&mut view, "300 dpi");
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|directory| {
        assert_eq!(directory, folder_path);
        Some(directory.join("Combined page 3.tif"))
    });
    view.run_until_parked();
    assert!(folder_path.join("Combined page 3.tif").is_file());
    let settings = Preferences::load().saving;
    assert_eq!(settings.image_format, ImageKind::Tiff);
    assert_eq!(settings.dpi, 300);
    assert_eq!(settings.jpeg_quality, 75);
    assert_eq!(settings.last_folder, Some(folder_path));
}

#[gpui::test]
fn save_as_pdf_preserves_open_tab_and_externally_changed_destinations(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Fit);
    let folder = tempfile::tempdir().unwrap();
    let other = folder.path().join("Other.pdf");
    let current = folder.path().join("Current.pdf");
    let original = view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let id = editor.id().unwrap();
            let original = editor.doc().unwrap().saved_bytes();
            std::fs::write(&current, original.as_slice()).unwrap();
            std::fs::write(&other, original.as_slice()).unwrap();
            editor
                .workspace
                .primary
                .session
                .mark_saved(
                    id,
                    original.clone(),
                    Some(current.to_string_lossy().into_owned()),
                )
                .unwrap();
            editor
                .workspace
                .primary
                .session
                .open(
                    "Other.pdf",
                    Some(other.to_string_lossy().into_owned()),
                    original.clone(),
                    None,
                )
                .unwrap();
            editor
                .workspace
                .primary
                .session
                .apply(id, crate::Edit::DeletePages { pages: vec![0] })
                .unwrap();
            editor.dispatch(Command::Save(true), w, cx);
            original
        })
    });
    let request =
        |view: &mut VisualTestContext, cx: &mut TestAppContext, destination: &std::path::Path| {
            assert!(cx.did_prompt_for_new_path());
            cx.simulate_new_path_selection(|_| Some(destination.to_path_buf()));
            view.run_until_parked();
        };
    request(&mut view, cx, &other);
    assert_eq!(std::fs::read(&other).unwrap(), *original);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.dialog.is_none());
            let (_, message) = editor.notices.toast.as_ref().unwrap();
            assert!(message.contains("open in another document"));
            let doc = editor.doc().unwrap();
            assert!(doc.dirty);
            assert_eq!(doc.path.as_deref(), current.to_str());
            assert_eq!(doc.saved_bytes().as_slice(), original.as_slice());
            editor.dispatch(Command::Save(true), w, cx);
        })
    });
    std::fs::write(&current, b"changed outside the app").unwrap();
    request(&mut view, cx, &current);
    assert_eq!(std::fs::read(&current).unwrap(), b"changed outside the app");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let dialog = editor.dialog.as_ref().unwrap();
        assert!(
            matches!(&dialog.form, Form::Error(message) if message.contains("changed on disk"))
        );
        let doc = editor.doc().unwrap();
        assert!(doc.dirty);
        assert_eq!(doc.path.as_deref(), current.to_str());
        assert_eq!(doc.saved_bytes().as_slice(), original.as_slice());
    });
}

#[gpui::test]
fn pdf_save_as_rechecks_the_document_and_confirmed_destination(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Fit);
    let current = tempfile::tempdir().unwrap();
    let target = current.path().join("Existing.pdf");
    let bytes = view.update(|_, cx| {
        editor
            .read(cx)
            .workspace
            .primary
            .session
            .create_blank(144., 216., 1)
            .unwrap()
    });
    std::fs::write(&target, bytes.as_slice()).unwrap();
    let pick = |view: &mut VisualTestContext| {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Save(true), w, cx)));
        assert!(cx.did_prompt_for_new_path());
    };
    let select = |view: &mut VisualTestContext| {
        cx.simulate_new_path_selection(|_| Some(target.with_extension("")));
        view.run_until_parked();
    };

    pick(&mut view);
    view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let id = e.id().unwrap();
            e.workspace
                .primary
                .session
                .apply(id, crate::Edit::DeletePages { pages: vec![0] })
                .unwrap();
        });
    });
    select(&mut view);
    assert!(!cx.has_pending_prompt());
    assert_eq!(std::fs::read(&target).unwrap(), bytes.as_slice());
    view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        assert!(doc.dirty && doc.path.is_none());
    });

    pick(&mut view);
    select(&mut view);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    view.run_until_parked();
    assert_eq!(std::fs::read(&target).unwrap(), bytes.as_slice());

    pick(&mut view);
    select(&mut view);
    assert!(cx.has_pending_prompt());
    let changed = b"changed outside the app";
    std::fs::write(&target, changed).unwrap();
    cx.simulate_prompt_answer("Replace");
    view.run_until_parked();
    assert_eq!(std::fs::read(&target).unwrap(), changed);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::Error(message)) if message.contains("destination changed on disk")
            ));
            e.dispatch(Command::Dismiss, w, cx);
        });
    });

    std::fs::write(&target, bytes.as_slice()).unwrap();
    pick(&mut view);
    select(&mut view);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Replace");
    view.run_until_parked();
    assert_ne!(std::fs::read(&target).unwrap(), bytes.as_slice());
    view.update(|_, cx| {
        let doc = editor.read(cx).doc().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.path.as_deref(), target.to_str());
        assert_eq!(doc.info.pages.len(), 3);
    });
}
