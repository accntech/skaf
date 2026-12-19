use super::*;

#[gpui::test]
fn removing_a_recent_document_only_forgets_its_path(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let keep = dir.path().join("other/check.pdf");
    let remove = dir.path().join("check.pdf");
    let pdf = crate::document::session()
        .create_blank(612., 792., 1)
        .unwrap();
    std::fs::write(&remove, pdf.as_slice()).unwrap();
    let prefs = Preferences {
        recent: vec![keep.clone(), remove.clone()],
        ..Default::default()
    };
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for (id, expected) in [("remove-recent-1", vec![keep]), ("remove-recent-0", vec![])] {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = view.debug_bounds(id).unwrap();
        view.simulate_click(bounds.center(), Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.active.is_none() && !editor.opening && editor.dialog.is_none());
            assert_eq!(editor.prefs.recent, expected);
            assert_eq!(Preferences::load().recent, expected);
        });
    }
    assert_eq!(std::fs::read(remove).unwrap(), pdf.as_slice());
    assert!(view.debug_bounds("clear").is_none());
    assert!(view.debug_bounds("empty-recents").is_some());
}

#[gpui::test]
fn missing_recent_document_can_be_kept_retried_or_removed(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("check.pdf");
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let keep = other.canonicalize().unwrap().join("check.pdf");
    let pdf = crate::document::session()
        .create_blank(612., 792., 1)
        .unwrap();
    std::fs::write(&keep, pdf.as_slice()).unwrap();
    let prefs = Preferences {
        recent: vec![missing.clone(), keep.clone()],
        ..Default::default()
    };
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(bounds.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    assert!(view.debug_bounds("missing-recent-0").is_some());
    assert!(view.debug_bounds("missing-recent-1").is_none());
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("remove-from-list").is_some());
    click(&mut view, "accept");
    assert!(view.debug_bounds("missing-recent-0").is_some());

    std::fs::write(&missing, b"broken PDF").unwrap();
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Home, w, cx)));
    draw(&mut view);
    assert!(view.debug_bounds("missing-recent-0").is_none());
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("remove-from-list").is_none());
    click(&mut view, "accept");

    std::fs::remove_file(&missing).unwrap();
    click(&mut view, "recent-0");
    assert!(view.debug_bounds("missing-recent-0").is_some());
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.enqueue(vec![dir.path().join("unlisted.pdf"), keep.clone()], w, cx);
        })
    });
    click(&mut view, "remove-from-list");
    assert!(view.debug_bounds("remove-from-list").is_none());
    click(&mut view, "accept");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none());
        assert!(editor.active.is_some());
        assert_eq!(editor.prefs.recent, std::slice::from_ref(&keep));
        assert_eq!(Preferences::load().recent, [keep]);
    });
}

#[gpui::test]
fn expiring_a_notice_does_not_clear_its_replacement(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let mut editor = None;
    let window = cx.open_window(size(px(970.), px(760.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for message in ["First", "Second"] {
        view.update(|_, cx| editor.update(cx, |e, cx| e.message(message, cx)));
        view.run_until_parked();
        view.executor().advance_clock(Duration::from_millis(2100));
        view.run_until_parked();
        view.update(|_, cx| {
            let toast = editor.read(cx).toast.as_ref().unwrap();
            assert_eq!(toast.1, message);
        });
    }
    view.executor().advance_clock(Duration::from_secs(2));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).toast.is_none()));
}

#[gpui::test]
fn empty_recents_opens_the_picker_and_accepts_dropped_files(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(320.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));
    let bounds = view.debug_bounds("empty-recents").unwrap();
    assert!(bounds.left() >= px(16.) && bounds.right() <= px(304.));
    let position = bounds.center();
    view.simulate_click(position, Modifiers::default());
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    view.run_until_parked();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("report.pdf");
    let pdf = crate::document::session()
        .create_blank(612., 792., 1)
        .unwrap();
    std::fs::write(&path, pdf.as_slice()).unwrap();
    view.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths([path.clone()].into_iter().collect()),
    });
    view.simulate_event(gpui::FileDropEvent::Submit { position });
    view.simulate_event(gpui::FileDropEvent::Ended);
    view.run_until_parked();
    assert_eq!(Preferences::load().recent, [path]);
    assert!(!cx.did_prompt_for_paths());
}
