use super::*;

#[gpui::test]
fn clicking_the_active_tab_keeps_the_page_and_tool(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    let image = view.update(|w, cx| {
        editor.update(cx, |e, cx| e.dispatch(Command::Mode(Tool::Pan), w, cx));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !editor.read(cx).preview.main_ready(0) {
            assert!(Instant::now() < deadline, "first page did not render");
            w.draw(cx).clear(cx);
            std::thread::yield_now();
        }
        let e = editor.read(cx);
        e.preview.image(0, true).unwrap()
    });
    let tab = view.debug_bounds("active-tab").unwrap();
    view.simulate_click(tab.center(), Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.tool, Tool::Pan);
        assert!(Arc::ptr_eq(&image, &e.preview.image(0, true).unwrap()));
    });
}

#[gpui::test]
fn selecting_the_pdf_under_combine_reveals_its_existing_preview(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let id = e.pdf_active().unwrap();
            e.preview.page = Some((RenderRequest::default(), pixels()));
            let image = e.preview.image(0, true).unwrap();
            e.dispatch(Command::Pick(crate::Pick::Combine), w, cx);
            assert!(e.combine_open());
            e.dispatch(Command::Switch(id), w, cx);
            assert!(!e.combine_open());
            assert!(Arc::ptr_eq(&image, &e.preview.image(0, true).unwrap()));
        });
    });
}

#[gpui::test]
fn returning_to_a_tab_reuses_only_its_unchanged_page_and_thumbnails(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let first = e.pdf_active().unwrap();
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(612., 792., 6)
                .unwrap();
            let second = e
                .workspace
                .primary
                .session
                .open_new("Second.pdf", bytes)
                .unwrap();
            e.preview.page = Some((RenderRequest::default(), pixels()));
            e.preview.thumbs.insert(0, pixels());
            let image = e.preview.image(0, true).unwrap();
            let thumb = e.preview.image(0, false).unwrap();

            e.dispatch(Command::Switch(second), w, cx);
            assert!(e.preview.image(0, true).is_none());
            e.preview.page = Some((RenderRequest::default(), pixels()));
            let other = e.preview.image(0, true).unwrap();
            e.dispatch(Command::Switch(first), w, cx);
            assert!(Arc::ptr_eq(&image, &e.preview.image(0, true).unwrap()));
            assert!(Arc::ptr_eq(&thumb, &e.preview.image(0, false).unwrap()));

            e.dispatch(Command::Switch(second), w, cx);
            assert!(Arc::ptr_eq(&other, &e.preview.image(0, true).unwrap()));
            e.workspace
                .primary
                .session
                .apply(first, crate::Edit::DeletePages { pages: vec![0] })
                .unwrap();
            e.dispatch(Command::Switch(first), w, cx);
            assert!(e.preview.image(0, true).is_none());
            assert!(e.preview.image(0, false).is_none());
        });
    });
}

#[gpui::test]
fn continuous_scrolling_reuses_neighbor_rasters_on_page_turn(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::ToggleFocusMode, w, cx);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            w.draw(cx).clear(cx);
            let preview = &editor.read(cx).preview;
            if preview.main_ready(0) && preview.neighbors.contains_key(&1) {
                break;
            }
            assert!(Instant::now() < deadline, "nearby pages did not render");
            std::thread::yield_now();
        }

        let first = editor.read(cx).preview.image(0, true).unwrap();
        let second = editor.read(cx).preview.image(1, true).unwrap();
        editor.update(cx, |e, cx| e.dispatch(Command::Next(1), w, cx));
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.page(), 1);
        assert!(e.preview.main_ready(1));
        assert!(Arc::ptr_eq(&first, &e.preview.image(0, true).unwrap()));
        assert!(Arc::ptr_eq(&second, &e.preview.image(1, true).unwrap()));
    });
}

#[gpui::test]
fn rapid_page_turns_hold_the_last_painted_sheet_until_the_destination_is_ready(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open_editor(cx);
    let previous = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.left = false;
            e.dispatch(Command::Actual, w, cx);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !editor.read(cx).preview.main_ready(0) {
            assert!(Instant::now() < deadline, "first page did not render");
            w.draw(cx).clear(cx);
            std::thread::yield_now();
        }
        editor.update(cx, |e, _| {
            e.canvas_scroll.set_offset(point(px(0.), px(-100.)))
        });
        w.draw(cx).clear(cx);
        editor.read(cx).page_bounds.get()
    });
    for page in [1, 2] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Jump(page), w, cx));
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_eq!(e.page(), page);
            assert!(e.preview.image(page, true).is_none());
        });
        assert_eq!(view.debug_bounds("page-backdrop"), Some(previous));
    }
    view.update(|w, cx| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !editor.read(cx).preview.main_ready(2) {
            assert!(Instant::now() < deadline, "destination page did not render");
            w.draw(cx).clear(cx);
            std::thread::yield_now();
        }
    });
    assert!(view.debug_bounds("page-backdrop").is_none());
}

#[gpui::test]
fn annotation_commit_preserves_scroll_but_switch_discards_the_old_page(cx: &mut TestAppContext) {
    let (editor, mut view) = open_editor(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let offset = point(px(-10.), px(-120.));
            editor.canvas_scroll.set_offset(offset);
            editor.preview.page = Some((RenderRequest::default(), pixels()));
            let pixels = editor.preview.image(0, true).unwrap();
            add_stroke(editor, cx);
            assert!(editor.dirty());
            assert_eq!(editor.canvas_scroll.offset(), offset);
            assert_eq!(editor.preview.pending(0).len(), 1);
            assert!(Arc::ptr_eq(
                &pixels,
                &editor.preview.image(0, true).unwrap()
            ));
            editor.switch(None, cx);
            assert!(editor.preview.pending(0).is_empty());
            assert!(editor.preview.image(0, true).is_none());
        })
    });
}
