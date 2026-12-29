use super::*;
use crate::word::DocsPanel;
use skaf_docs::drop_cap_state;

#[gpui::test]
fn drop_cap_appears_in_write_and_edits_position_and_options(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Tools)), w, cx);
        });
    });
    draw(&mut view);

    reveal_in_inspector(&mut view, "word-panel-drop-cap");
    click(&mut view, "word-panel-drop-cap");

    // An empty paragraph shows a hint and cannot take a drop cap.
    assert!(view.debug_bounds("word-drop-cap-hint").is_some());
    click(&mut view, "word-drop-cap-dropped");
    let state = |view: &mut VisualTestContext| {
        view.update(|_, cx| drop_cap_state(editor.read(cx).word().unwrap().session()))
    };
    assert_eq!(state(&mut view).position, "none");

    // Typing text enables Dropped and In margin.
    view.simulate_input("Once upon a time");
    draw(&mut view);
    assert!(view.debug_bounds("word-drop-cap-hint").is_none());

    click(&mut view, "word-drop-cap-dropped");
    let current = state(&mut view);
    assert_eq!(current.position, "dropped");
    assert_eq!(current.lines, 3);
    assert_eq!(current.distance, 0.);
    assert_eq!(current.font, None);
    assert!(view.debug_bounds("word-drop-cap-font-reset").is_none());

    // Adjusting lines, distance, and font updates the drop cap immediately.
    click(&mut view, "word-drop-cap-lines-up");
    assert_eq!(state(&mut view).lines, 4);

    click(&mut view, "word-drop-cap-distance-up");
    assert_eq!(state(&mut view).distance, 1.);

    // Pick a custom font through the font picker popover, then reset back to text font.
    click(&mut view, "word-drop-cap-font");
    view.simulate_input("Georgia");
    draw(&mut view);
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let chosen_font = state(&mut view).fonts.font;
    assert!(chosen_font.is_some());
    assert!(view.debug_bounds("word-drop-cap-font-reset").is_some());

    // Switching to In margin preserves the customized options.
    click(&mut view, "word-drop-cap-margin");
    let current = state(&mut view);
    assert_eq!(current.position, "margin");
    assert_eq!(current.lines, 4);
    assert_eq!(current.distance, 1.);
    assert_eq!(current.font, chosen_font);

    // Clicking "Match text" clears the custom font override.
    click(&mut view, "word-drop-cap-font-reset");
    assert_eq!(state(&mut view).font, None);
    assert!(view.debug_bounds("word-drop-cap-font-reset").is_none());

    // Selecting None removes the drop cap and is undoable.
    click(&mut view, "word-drop-cap-none");
    assert_eq!(state(&mut view).position, "none");

    click(&mut view, "word-undo");
    assert_eq!(state(&mut view).position, "margin");
}

#[gpui::test]
fn drop_cap_frame_handles_resize_and_move(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_input("First paragraph with enough text to wrap cleanly");
    view.simulate_keystrokes("enter");
    view.simulate_input("Second paragraph below");
    draw(&mut view);

    // Move caret back to first paragraph and apply a 3-line dropped cap.
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor.test_word_mut().unwrap();
            tab.session_mut()
                .set_selection(Selection::caret(Pos::body(0, 0)));
            tab.session_mut()
                .run(
                    "insert.dropCap",
                    &serde_json::json!({"position": "dropped"}),
                )
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);

    // Frame, move grip, and all 8 handles render around the drop cap.
    assert!(view.debug_bounds("word-drop-cap-frame").is_some());
    assert!(view.debug_bounds("word-drop-cap-move").is_some());
    for handle in [
        "word-drop-cap-handle-tl",
        "word-drop-cap-handle-t",
        "word-drop-cap-handle-tr",
        "word-drop-cap-handle-r",
        "word-drop-cap-handle-br",
        "word-drop-cap-handle-b",
        "word-drop-cap-handle-bl",
        "word-drop-cap-handle-l",
    ] {
        assert!(view.debug_bounds(handle).is_some(), "missing {handle}");
    }

    let drag = |view: &mut VisualTestContext, start: Point<Pixels>, end: Point<Pixels>| {
        view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        draw(view);
        view.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        draw(view);
        view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        draw(view);
    };

    // Drag bottom handle down to increase lines to drop.
    let bottom = view
        .debug_bounds("word-drop-cap-handle-b")
        .unwrap()
        .center();
    drag(&mut view, bottom, bottom + point(px(0.), px(40.)));
    let lines_after_resize =
        view.update(|_, cx| drop_cap_state(editor.read(cx).word().unwrap().session()).lines);
    assert!(
        lines_after_resize > 3,
        "expected > 3 lines, got {lines_after_resize}"
    );

    // Drag right handle right to increase distance from text.
    let right = view
        .debug_bounds("word-drop-cap-handle-r")
        .unwrap()
        .center();
    drag(&mut view, right, right + point(px(24.), px(0.)));
    let distance_after_resize =
        view.update(|_, cx| drop_cap_state(editor.read(cx).word().unwrap().session()).distance);
    assert!(
        distance_after_resize > 0.,
        "expected distance > 0, got {distance_after_resize}"
    );

    // Drag frame left into the margin to switch to In margin.
    let frame = view.debug_bounds("word-drop-cap-frame").unwrap().center();
    drag(&mut view, frame, frame - point(px(48.), px(0.)));
    let pos_after_move =
        view.update(|_, cx| drop_cap_state(editor.read(cx).word().unwrap().session()).position);
    assert_eq!(pos_after_move, "margin");

    // Drag frame onto the second paragraph to move the drop cap there.
    let frame_bounds = view.debug_bounds("word-drop-cap-frame").unwrap();
    let second_target = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            editor
                .test_word_mut()
                .unwrap()
                .caret_window_point(&Pos::body(1, 0))
                .unwrap()
                + point(px(20.), px(0.))
        })
    });
    drag(&mut view, frame_bounds.center(), second_target);
    let (p0, p1) = view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        (
            doc.para(StoryRef::Body, &skaf_docs::doc::Path::top(0))
                .unwrap()
                .props
                .drop_cap,
            doc.para(StoryRef::Body, &skaf_docs::doc::Path::top(1))
                .unwrap()
                .props
                .drop_cap,
        )
    });
    assert_eq!(p0, None);
    assert_eq!(p1, Some(lines_after_resize));

    // Moving between paragraphs is a single undo step.
    click(&mut view, "word-undo");
    let (p0_undo, p1_undo) = view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        (
            doc.para(StoryRef::Body, &skaf_docs::doc::Path::top(0))
                .unwrap()
                .props
                .drop_cap,
            doc.para(StoryRef::Body, &skaf_docs::doc::Path::top(1))
                .unwrap()
                .props
                .drop_cap,
        )
    });
    assert_eq!(p0_undo, Some(lines_after_resize));
    assert_eq!(p1_undo, None);
}
