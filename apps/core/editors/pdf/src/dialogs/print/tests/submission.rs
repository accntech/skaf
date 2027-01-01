use super::super::PreviewWork;
use super::*;

#[gpui::test]
fn obsolete_print_save_picker_cannot_write_or_close_a_new_print_dialog(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let previous_scope =
        view.update(|_, cx| editor.read(cx).dialog.as_ref().unwrap().scope.clone());
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            assert!(setup(editor).submitting());
            // Ordinary dismissal is disabled while submitting. Exercise programmatic replacement.
            editor.show(Form::Print, w, cx);
        });
    });
    settle(&mut view);
    let scope = view.update(|_, cx| editor.read(cx).dialog.as_ref().unwrap().scope.clone());
    assert!(previous_scope != scope);
    click(&mut view, "accept");
    let (image, expected) = view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.submitting());
        assert!(!s.action(cx).1);
        (
            s.current_image().unwrap().clone(),
            s.prepared.as_ref().unwrap().pdf().unwrap(),
        )
    });

    let dir = tempfile::tempdir().unwrap();
    let obsolete_path = dir.path().join("obsolete.pdf");
    cx.simulate_new_path_selection(|_| Some(obsolete_path.clone()));
    view.run_until_parked();
    assert!(!obsolete_path.exists());
    view.update(|_, cx| {
        let current = editor.read(cx);
        assert!(current.dialog.as_ref().unwrap().scope == scope);
        let s = setup(current);
        assert!(s.submitting());
        assert!(!s.action(cx).1);
        assert!(s.submission_error().is_none());
        assert!(std::sync::Arc::ptr_eq(s.current_image().unwrap(), &image));
    });

    let path = dir.path().join("current.pdf");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert_eq!(std::fs::read(path).unwrap(), *expected);
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
}

#[gpui::test]
fn obsolete_spool_failure_preserves_new_submission_and_saved_preset(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let hold_submission = |view: &mut VisualTestContext| {
        let (ready_sender, ready) = async_channel::bounded(1);
        let (release, release_receiver) = async_channel::bounded(1);
        let (finished_sender, finished) = async_channel::bounded(1);
        view.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                let setup = editor.print_setup().unwrap();
                add_printer(setup);
                setup.submission_gate = Some(SubmissionGate {
                    ready: ready_sender,
                    release: release_receiver,
                    finished: finished_sender,
                });
                cx.notify();
            });
        });
        click(view, "accept");
        view.run_until_parked();
        ready
            .try_recv()
            .expect("the simulated spooler has returned");
        assert!(finished.is_empty());
        (release, finished)
    };
    click(&mut view, "Poster");
    settle(&mut view);
    let (release_old, finished_old) = hold_submission(&mut view);
    let old_scope = view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            assert!(setup(editor).submitting());
            assert!(Preferences::load().printing["Office"].mode == Mode::Poster);
            let old_scope = editor.dialog.as_ref().unwrap().scope.clone();
            editor.show(Form::Print, w, cx);
            old_scope
        })
    });
    click(&mut view, "Multiple");
    settle(&mut view);
    let (release_new, finished_new) = hold_submission(&mut view);
    let (new_scope, image) = view.update(|_, cx| {
        let editor = editor.read(cx);
        let new_scope = editor.dialog.as_ref().unwrap().scope.clone();
        assert!(old_scope != new_scope);
        (new_scope, setup(editor).current_image().unwrap().clone())
    });

    release_old.try_send(()).unwrap();
    view.run_until_parked();
    finished_old.try_recv().expect("the obsolete callback ran");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.as_ref().unwrap().scope == new_scope);
        let s = setup(editor);
        assert!(s.submitting());
        assert!(!s.action(cx).1);
        assert!(s.submission_error().is_none());
        assert!(std::sync::Arc::ptr_eq(s.current_image().unwrap(), &image));
        for prefs in [&editor.prefs, &Preferences::load()] {
            assert_eq!(prefs.last_printer.as_deref(), Some("Office"));
            assert!(prefs.printing["Office"].mode == Mode::Multiple);
        }
    });
    assert!(finished_new.is_empty());

    release_new.try_send(()).unwrap();
    view.run_until_parked();
    finished_new.try_recv().expect("the current callback ran");
    view.update(|_, cx| {
        let current = editor.read(cx);
        assert!(current.dialog.as_ref().unwrap().scope == new_scope);
        let s = setup(current);
        assert!(!s.submitting());
        assert!(s.action(cx).1);
        assert!(
            s.submission_error()
                .is_some_and(|message| message.contains("Native printing is disabled in tests."))
        );
    });
}

#[gpui::test]
fn compact_tools_open_print_and_cancel_pending_work(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_keystrokes("escape");
    view.simulate_resize(size(px(375.), px(600.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Ask(Form::CompactTools), w, cx)
        })
    });
    view.simulate_keystrokes("down down enter");
    let (gate, probe) = PreviewGate::new();
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            assert!(matches!(editor.dialog.as_ref().unwrap().form, Form::Print));
            editor.print_setup().unwrap().preview_gate = Some(gate);
            editor.refresh_print(w, cx);
        });
    });
    settle(&mut view);
    probe
        .prepared
        .try_recv()
        .expect("held an in-flight preview");
    assert!(!probe.release.is_closed());
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(
            matches!(s.preview_work, PreviewWork::Preparing { .. })
                && s.current_image().is_none()
                && s.prepared.is_none()
        );
        assert!(!s.action(cx).1);
    });
    click(&mut view, "cancel");
    settle(&mut view);
    assert!(probe.release.is_closed(), "the held worker must be dropped");
    assert!(probe.finished.is_closed() && probe.finished.is_empty());
    view.update(|w, cx| {
        assert!(editor.read(cx).dialog.is_none());
        assert!(editor.read(cx).focus.is_focused(w));
    });
}

#[gpui::test]
fn cancelled_and_failed_print_exports_keep_the_dialog(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.submitting());
        assert!(!s.action(cx).1);
    });
    cx.simulate_new_path_selection(|_| None);
    view.run_until_parked();
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.submitting());
        assert!(s.submission_error().is_none());
        assert!(s.action(cx).1);
    });

    let dir = tempfile::tempdir().unwrap();
    let missing_parent = dir.path().join("missing").join("print.pdf");
    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(missing_parent));
    view.run_until_parked();
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.submitting());
        assert!(s.submission_error().is_some());
        assert!(s.action(cx).1);
    });

    let output = dir.path().join("print.pdf");
    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(output.clone()));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
    assert!(output.is_file());
}

#[gpui::test]
fn print_click_remembers_the_queue_and_settings_even_if_spooling_fails(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let office = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let s = e.print_setup().unwrap();
            add_printer(s);
            s.printers_mut()[0].default = false;
            cx.notify();
            s.printers_mut()[0].clone()
        })
    });
    click(&mut view, "Range");
    view.simulate_input("1-3");
    click(&mut view, "copies-more");
    click(&mut view, "Landscape");
    click(&mut view, "Multiple");
    settle(&mut view);
    click(&mut view, "accept");
    settle(&mut view);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(setup(e).submission_error().is_some());
        assert!(Preferences::load().printing.contains_key("Office"));
    });
    click(&mut view, "Size");
    click(&mut view, "cancel");

    let default = super::super::Printer {
        name: "System".into(),
        default: true,
        ..office.clone()
    };
    let reopen = |view: &mut VisualTestContext, printers| {
        super::super::backend::TEST_PRINTERS.set(printers);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Ask(Form::Print), w, cx))
        });
        settle(view);
    };
    reopen(&mut view, vec![default.clone(), office.clone()]);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.printer().unwrap().name, "Office");
        assert!(s.options.mode == Mode::Multiple);
        assert_eq!(s.options.orientation, super::super::Orientation::Landscape);
        assert_eq!(s.copies(cx).unwrap(), 2);
        assert!(s.pages == Pages::Range);
        assert_eq!(s.fields.range.read(cx).value().as_ref(), "1-3");
        assert_eq!(s.prepared.as_ref().unwrap().sheets().len(), 2);
    });
    click(&mut view, "Poster");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let s = e.print_setup().unwrap();
            s.fields.tile.update(cx, |i, cx| i.set_value("125", w, cx));
            s.fields
                .overlap
                .update(cx, |i, cx| i.set_value("6.5", w, cx));
            s.options.cuts = true;
            e.refresh_print(w, cx);
        })
    });
    settle(&mut view);
    click(&mut view, "accept");
    settle(&mut view);
    click(&mut view, "cancel");
    view.update(|_, cx| editor.update(cx, |e, _| e.prefs = Preferences::load()));
    reopen(&mut view, vec![default.clone(), office]);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.printer().unwrap().name, "Office");
        assert!(s.options.mode == Mode::Poster && s.options.cuts);
        assert_eq!(s.fields.tile.read(cx).value().as_ref(), "125");
        assert_eq!(s.fields.overlap.read(cx).value().as_ref(), "6.5");
        assert!(s.pages == Pages::All);
        assert_eq!(s.copies(cx).unwrap(), 1);
    });
    click(&mut view, "cancel");
    reopen(&mut view, vec![default]);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.printer().unwrap().name, "System");
        assert!(s.options.mode == Mode::Size);
    });
}
