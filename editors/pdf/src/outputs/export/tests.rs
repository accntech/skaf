use super::{Command, Editor, Form, ImageFormat, Operation, OutputForm, Preferences, Root};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};

fn open(cx: &mut TestAppContext, command: Command) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let bytes = editor.session.create_blank(144., 216., 4).unwrap();
            let id = editor.session.open_new("Combined.pdf", bytes).unwrap();
            editor.switch(Some(id), cx);
            editor.tabs.view_mut(id).page = 2;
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
        assert_eq!(options.prompt.as_deref(), Some("Export here"));
        None
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.last_output.is_none());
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
    click(&mut view, "Custom");
    view.simulate_input("1201");
    view.simulate_keystrokes("enter");
    assert!(!cx.did_prompt_for_paths());
    click(&mut view, "Custom");
    view.simulate_input("96");
    view.update(|_, cx| {
        let plan = form(editor.read(cx)).plan(cx, false).unwrap();
        assert_eq!(plan.files[0].name, "Combined page 3.tif");
        assert!(matches!(
            plan.operation,
            Operation::Images(_, 96., ImageFormat::Tiff)
        ));
    });
    view.simulate_keystrokes("enter");
    assert!(cx.did_prompt_for_paths());
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Dismiss, w, cx);
            editor.dispatch(Command::Images, w, cx);
        })
    });
    let folder = tempfile::tempdir().unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_owned()]));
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
fn save_as_pdf_uses_the_document_save_and_keeps_image_settings_separate(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Save(true));
    click(&mut view, "JPEG");
    click(&mut view, "Custom");
    view.simulate_input("1201");
    click(&mut view, "PDF");
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    let folder = tempfile::tempdir().unwrap();
    cx.simulate_new_path_selection(|_| Some(folder.path().join("Version")));
    view.run_until_parked();
    let path = folder.path().join("Version.pdf");
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        let doc = editor.doc().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.path.as_deref(), path.to_str());
        assert_eq!(doc.info.pages.len(), 4);
        assert_eq!(doc.saved_bytes().as_slice(), bytes.as_slice());
    });
}

#[gpui::test]
fn save_as_images_writes_the_selected_format_without_saving_the_pdf(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Save(true));
    let folder = tempfile::tempdir().unwrap();
    for (label, extension, format) in [
        ("PNG", "png", image::ImageFormat::Png),
        ("JPEG", "jpg", image::ImageFormat::Jpeg),
        ("TIFF", "tif", image::ImageFormat::Tiff),
    ] {
        if label != "PNG" {
            view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Save(true), w, cx)));
        }
        click(&mut view, label);
        click(&mut view, "accept");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_owned()]));
        view.run_until_parked();
        let file = folder.path().join(format!("Combined page 3.{extension}"));
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), format);
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            assert_eq!(
                editor.last_output.as_ref(),
                Some(&file.canonicalize().unwrap())
            );
            let doc = editor.doc().unwrap();
            assert!(doc.dirty && doc.path.is_none());
            assert_eq!(doc.name, "Combined.pdf");
        });
    }
}

#[gpui::test]
fn save_as_defaults_to_pdf_and_refuses_misleading_extensions(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx, Command::Save(true));
    click(&mut view, "accept");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("photo.png");
    std::fs::write(&path, b"keep").unwrap();
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.doc().unwrap().dirty);
        assert!(editor.last_output.is_none());
    });
}

#[gpui::test]
fn restricted_save_as_keeps_pdf_available_without_offering_images(cx: &mut TestAppContext) {
    use skaf_pdf_engine::{Edit, Protection};
    let (mut view, editor) = open(cx, Command::Save(true));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Dismiss, w, cx);
            let id = e.doc().unwrap().id;
            e.session
                .apply(
                    id,
                    Edit::Protect(Protection {
                        permissions_password: Some("owner".into()),
                        copy: false,
                        ..Default::default()
                    }),
                )
                .unwrap();
            let bytes = e.session.save_bytes(id).unwrap();
            let restricted = e.session.open("Restricted.pdf", None, bytes, None).unwrap();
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
    assert!(!cx.did_prompt_for_paths());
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
    let (mut view, editor) = open(cx, Command::Save(true));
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
                .session
                .mark_saved(
                    id,
                    original.clone(),
                    Some(current.to_string_lossy().into_owned()),
                )
                .unwrap();
            editor
                .session
                .open(
                    "Other.pdf",
                    Some(other.to_string_lossy().into_owned()),
                    original.clone(),
                    None,
                )
                .unwrap();
            editor
                .session
                .apply(id, crate::Edit::DeletePages { pages: vec![0] })
                .unwrap();
            editor.close_dialog(w, cx);
            editor.dispatch(Command::Save(true), w, cx);
            original
        })
    });
    let request =
        |view: &mut VisualTestContext, cx: &mut TestAppContext, destination: &std::path::Path| {
            click(view, "accept");
            assert!(cx.did_prompt_for_new_path());
            cx.simulate_new_path_selection(|_| Some(destination.to_path_buf()));
            view.run_until_parked();
        };
    request(&mut view, cx, &other);
    assert_eq!(std::fs::read(&other).unwrap(), *original);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let dialog = editor.dialog.as_ref().unwrap();
            assert!(matches!(&dialog.form, Form::Error(message) if message.contains("open in another document")));
            let doc = editor.doc().unwrap();
            assert!(doc.dirty);
            assert_eq!(doc.path.as_deref(), current.to_str());
            assert_eq!(doc.saved_bytes().as_slice(), original.as_slice());
            editor.close_dialog(w, cx);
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
