use super::super::CombinePhase;
use super::*;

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
            assert!(ws.drag_source().is_none());
            assert!(ws.reorder().is_none());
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
        assert_eq!(ws.drag_source(), Some(1));
        assert!(
            ws.drop_target()
                .is_some_and(|drop| drop.item == 2 && drop.after)
        );
    });
    view.simulate_mouse_up(drop_at, MouseButton::Left, modifiers);
    view.run_until_parked();
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert!(ws.drag_source().is_none() && ws.drop_target().is_none());
        if reduced_motion {
            assert!(ws.reorder().is_none());
        } else {
            let reorder = ws
                .reorder()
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
        assert!(ws.reorder().is_none());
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
fn tile_keyboard_and_locked_actions_preserve_the_workspace(cx: &mut TestAppContext) {
    let (editor, mut view) = open_combine_workspace(cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Pages.pdf");
    std::fs::write(
        &path,
        document::session()
            .create_blank(300., 400., 2)
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    click(&mut view, "combine-empty-add");
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    view.run_until_parked();
    click(&mut view, "combine-file-0-0");
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.update(|_, cx| assert_eq!(editor.read(cx).combine.as_ref().unwrap().items.len(), 2));
    click(&mut view, "combine-list-0");
    view.simulate_resize(size(px(580.), px(530.)));
    draw(&mut view);
    assert!(view.debug_bounds("move-up-0").is_some());
    click(&mut view, "move-up-0");
    click(&mut view, "move-down-1");
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let ws = e.combine.as_mut().unwrap();
            assert_eq!(ws.items[0].pages, Pages::Page(0));
            assert_eq!(ws.items[1].pages, Pages::Page(1));
            ws.phase = CombinePhase::Combining;
            cx.notify();
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("expand-0").is_none());
    assert!(view.debug_bounds("remove-0").is_none());
    click(&mut view, "combine-page-0-1");
    view.simulate_keystrokes("enter");
    view.update(|_, cx| {
        let ws = editor.read(cx).combine.as_ref().unwrap();
        assert_eq!(ws.selected, Some(0));
        assert_eq!(ws.items.len(), 2);
    });
}
