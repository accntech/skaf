use super::*;

#[test]
fn cancelling_an_export_creates_no_files() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let output = run_output(
        Plan {
            operation: Operation::Split(
                super::super::SplitPlan::page_count("Test.pdf", 1),
                "Part {part}".into(),
            ),
            files: vec![file("Part 1.pdf"), file("Part 2.pdf")],
        },
        Some(source(2, super::super::OutputKind::Split)?),
        Some(folder.path().to_path_buf()),
        vec![],
        &AtomicBool::new(true),
    );
    assert!(matches!(output, Err(error) if error.is::<super::super::OutputCancelled>()));
    assert!(folder.path().read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn cancelling_a_staged_split_discards_every_part() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let split = super::super::SplitPlan::page_count("Source.pdf", 1);
    let output = super::super::worker::run_output_with_cancellation(
        Plan::split(split, "Part {part}", 2)?,
        Some(source(2, super::super::OutputKind::Split)?),
        Some(folder.path().into()),
        vec![],
        || folder.path().read_dir().unwrap().count() == 2,
    );
    assert!(matches!(output, Err(error) if error.is::<super::super::OutputCancelled>()));
    assert!(folder.path().read_dir()?.next().is_none());
    Ok(())
}

#[gpui::test]
fn cancelling_after_export_staging_cleans_up_without_changing_dialog_feedback(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{Editor, Form, Preferences, Root};
    use gpui::{AppContext as _, VisualTestContext, px, size};

    cx.update(gpui_component::init);
    let mut editor = None;
    let window = cx.open_window(size(px(800.), px(540.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(144., 216., 2)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Source.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for replace_dialog in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let (form, source) = view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor
                    .open_output(super::super::OutputKind::Images, w, cx)
                    .unwrap();
                let Form::Output(form) = &editor.dialog.as_ref().unwrap().form else {
                    panic!("expected image export dialog");
                };
                let form = form.clone();
                let source = Snapshot::capture(
                    &editor.workspace.primary.session,
                    editor.doc().unwrap(),
                    form.kind(),
                )
                .unwrap();
                (form, source)
            })
        });
        let cancelled = form.state.borrow_mut().start_writing();
        let result = super::super::worker::run_output_with_cancellation(
            Plan {
                operation: Operation::Images(vec![0, 1], 72., super::super::ImageFormat::Png),
                files: vec![file("1.png"), file("2.png")],
            },
            Some(source),
            Some(folder.path().to_path_buf()),
            vec![],
            || {
                let staged = folder.path().read_dir().unwrap().count();
                if staged == 2 {
                    assert!(!folder.path().join("1.png").exists());
                    assert!(!folder.path().join("2.png").exists());
                    view.update(|w, cx| {
                        editor.update(cx, |editor, cx| {
                            if replace_dialog {
                                editor.close_dialog(w, cx);
                                editor.show(Form::Error("New dialog".into()), w, cx);
                            } else {
                                form.cancel();
                            }
                        })
                    });
                }
                cancelled.load(super::super::Ordering::Relaxed)
            },
        );
        assert!(matches!(&result, Err(error) if error.is::<super::super::OutputCancelled>()));
        assert!(folder.path().read_dir().unwrap().next().is_none());
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                let toast = editor.notices.toast().cloned();
                let last_output = editor.notices.last_output.clone();
                editor.complete_output(&form, result, None, w, cx);
                assert_eq!(editor.notices.toast(), toast.as_ref());
                assert_eq!(editor.notices.last_output, last_output);
                let dialog = editor.dialog.as_ref().unwrap();
                assert!(dialog.error.is_none());
                if replace_dialog {
                    assert!(
                        matches!(&dialog.form, Form::Error(message) if message == "New dialog")
                    );
                } else {
                    assert!(editor.is_current_output(&form));
                }
                editor.close_dialog(w, cx);
            });
        });
    }
}

#[gpui::test]
fn partial_output_failure_preserves_another_dialog(cx: &mut gpui::TestAppContext) {
    use crate::{Editor, Form, Preferences, Root};
    use gpui::{AppContext as _, VisualTestContext, px, size};

    cx.update(gpui_component::init);
    let mut editor = None;
    let window = cx.open_window(size(px(800.), px(540.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 1)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Source.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap();
    let files = [file("first.pdf"), file("second.pdf"), file("third.pdf")];
    let mut writer = StagedOutput::new(&path, &files, &[]).unwrap();
    for bytes in [b"first", b"other", b"third"] {
        writer.stage(bytes).unwrap();
    }
    fs::write(path.join("second.pdf"), b"existing").unwrap();
    let Err(error) = writer.finish() else {
        panic!("publication should encounter the second destination");
    };
    assert_eq!(fs::read(path.join("first.pdf")).unwrap(), b"first");
    assert_eq!(fs::read(path.join("second.pdf")).unwrap(), b"existing");
    assert!(!path.join("third.pdf").exists());

    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .open_output(super::super::OutputKind::Images, w, cx)
                .unwrap();
            let Form::Output(form) = &editor.dialog.as_ref().unwrap().form else {
                panic!("image export should open the output dialog");
            };
            let form = form.clone();
            assert!(editor.is_current_output(&form));
            editor.complete_output(&form, Err(anyhow::anyhow!(error.to_string())), None, w, cx);
            let current_error = editor.dialog.as_ref().unwrap().error.as_deref().unwrap();
            assert!(current_error.contains("Saved 1 of 3 files"));
            assert!(current_error.contains(path.to_str().unwrap()));
            assert!(current_error.contains("second.pdf"));
            editor.close_dialog(w, cx);
            editor.show(Form::Error("New dialog".into()), w, cx);
            assert!(!editor.is_current_output(&form));
            editor.complete_output(&form, Err(error), None, w, cx);
            let message = &editor.notices.toast().unwrap().1;
            assert!(message.contains("Saved 1 of 3 files"));
            assert!(message.contains(path.to_str().unwrap()));
            assert!(message.contains("second.pdf"));
            let dialog = editor.dialog.as_ref().unwrap();
            assert!(matches!(&dialog.form, Form::Error(message) if message == "New dialog"));
            assert!(dialog.error.is_none());

            // The superseded form cannot take over a tab, but an external write still matters.
            let previous = editor.pdf_active();
            let count = editor.workspace.primary.session.docs().len();
            let bytes = editor.workspace.primary.session.create_blank(200., 300., 1).unwrap();
            editor.complete_output(&form, Ok(CompletedOutput::Tab("Late.pdf".into(), bytes)), None, w, cx);
            assert_eq!(editor.pdf_active(), previous);
            assert_eq!(editor.workspace.primary.session.docs().len(), count);
            let saved = path.join("first.pdf");
            editor.complete_output(&form, Ok(CompletedOutput::Disk {path:saved.clone(), count:1}), None, w, cx);
            assert_eq!(editor.notices.last_output.as_deref(), Some(saved.as_path()));
            assert!(editor.notices.toast().unwrap().1.contains("Saved first.pdf"));
            assert!(matches!(&editor.dialog.as_ref().unwrap().form, Form::Error(message) if message == "New dialog"));
            editor.close_dialog(w, cx);
            assert!(editor.dialog.is_none());
        });
    });
}

#[gpui::test]
fn split_dialog_cancels_folder_picker_then_saves_without_opening_tabs(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{Command, Editor, Form, Preferences, Root};
    use gpui::{AppContext as _, VisualTestContext, px, size};
    use std::sync::Arc;

    cx.update(gpui_component::init);
    let mut editor = None;
    let window = cx.open_window(size(px(800.), px(540.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 3)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Original.pdf", Arc::clone(&bytes))
                .unwrap();
            editor.switch(Some(id), cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let (form, doc) = view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Split, w, cx);
            assert!(editor.grid() && editor.dialog.is_none());
            editor.show_split_options(false, false, w, cx);
            let Form::Output(form) = &editor.dialog.as_ref().unwrap().form else {
                panic!("split opens an output dialog")
            };
            let form = form.clone();
            let doc = editor.id().unwrap();
            editor.choose_output_folder(form.clone(), false, w, cx);
            (form, doc)
        })
    });
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories);
        assert!(!options.files);
        None
    });
    view.run_until_parked();
    assert!(form.state.borrow().folder.is_none());
    assert!(!form.state.borrow().choosing_destination());

    let folder = tempfile::tempdir().unwrap();
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.choose_output_folder(form.clone(), false, w, cx)
        })
    });
    cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_path_buf()]));
    view.run_until_parked();
    assert_eq!(form.state.borrow().folder.as_deref(), Some(folder.path()));
    view.update(|w, cx| editor.update(cx, |editor, cx| editor.dispatch(Command::Accept, w, cx)));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        assert_eq!(editor.id().unwrap(), doc);
        assert_eq!(
            editor.notices.last_output.as_deref(),
            Some(folder.path().canonicalize().unwrap().as_path())
        );
    });
    assert_eq!(folder.path().read_dir().unwrap().count(), 3);
}
