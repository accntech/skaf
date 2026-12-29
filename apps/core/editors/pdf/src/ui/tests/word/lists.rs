use super::*;
use skaf_docs::doc::section::NumFormat;

fn click(view: &mut VisualTestContext, id: &'static str) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let bounds = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn marker(
    editor: &gpui::Entity<Editor>,
    view: &mut VisualTestContext,
) -> Option<(NumFormat, String)> {
    view.update(|_, cx| {
        let s = editor.read(cx).word().unwrap().session();
        let n = s
            .doc
            .styles
            .resolve_para(&s.doc.para_at(&s.sel.drag.end)?.props)
            .numbering?;
        let l = s.doc.numbering.level(n.num(), n.level())?;
        Some((l.format, l.text.clone()))
    })
}

#[gpui::test]
fn word_lists_select_and_format_peers_on_the_page(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.simulate_resize(size(px(1300.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::from_text(
                "First\nNested\nThird\nSeparator\nDelta\nEcho\nSeparator\nFoxtrot",
            ));
            use skaf_docs::doc::Pos;
            session
                .run(
                    "select.range",
                    &serde_json::json!({
                        "anchor":Pos::body(0,0), "focus":Pos::body(2,5)
                    }),
                )
                .unwrap();
            session
                .run("para.numbering", &serde_json::json!({}))
                .unwrap();
            session
                .run(
                    "caret.set",
                    &serde_json::json!({"pos":skaf_docs::doc::Pos::body(1, 0)}),
                )
                .unwrap();
            session
                .run("para.listLevel", &serde_json::json!({"level":1}))
                .unwrap();
            session
                .run(
                    "select.range",
                    &serde_json::json!({
                        "anchor":Pos::body(4,0), "focus":Pos::body(5,4)
                    }),
                )
                .unwrap();
            session.run("para.bullets", &serde_json::json!({})).unwrap();
            session
                .run("caret.set", &serde_json::json!({"pos":Pos::body(7,0)}))
                .unwrap();
            session.run("para.bullets", &serde_json::json!({})).unwrap();
            editor.add_word(Default::default(), session.doc, w, cx);
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    let paper = view.debug_bounds("word-paper").unwrap();
    let target = |view: &mut VisualTestContext, index| {
        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let layout = editor.test_word_mut().unwrap().session_mut().layout();
                let (_, rect, _) = layout.list_markers(0, StoryRef::Body).nth(index).unwrap();
                let scale = paper.size.width / layout.pages[0].w;
                paper.origin
                    + point(
                        scale * (rect.x + rect.w / 2.),
                        scale * (rect.y + rect.h / 2.),
                    )
            })
        })
    };
    let number = target(&mut view, 0);
    view.simulate_click(number, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-selected-list-marker-0-0").is_some());
    assert!(view.debug_bounds("word-selected-list-marker-0-1").is_none());
    assert!(view.debug_bounds("word-selected-list-marker-0-2").is_some());
    assert!(view.debug_bounds("word-caret").is_none());
    view.update(|w, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("unchanged".into()));
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Copy, w, cx);
            editor.dispatch(Command::Word(Action::Run("format.bold")), w, cx);
        });
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("unchanged")
        );
        let session = editor.read(cx).word().unwrap().session();
        let number = session.doc.body[0]
            .as_para()
            .unwrap()
            .props
            .numbering
            .unwrap();
        assert_eq!(
            session
                .doc
                .numbering
                .level(number.num(), 0)
                .unwrap()
                .chr
                .bold,
            Some(true)
        );
        assert_ne!(
            session
                .doc
                .numbering
                .level(number.num(), 1)
                .unwrap()
                .chr
                .bold,
            Some(true)
        );
        assert_ne!(session.doc.body[0].as_para().unwrap().mark.bold, Some(true));
    });

    view.simulate_keystrokes("escape");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-selected-list-marker-0-0").is_none());
    assert!(view.debug_bounds("word-caret").is_some());
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert_eq!(doc.body[0].as_para().unwrap().text, "First");
    });
    let bullet = target(&mut view, 3);
    view.simulate_click(bullet, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-selected-list-marker-0-0").is_none());
    assert!(view.debug_bounds("word-selected-list-marker-0-3").is_some());
    assert!(view.debug_bounds("word-selected-list-marker-0-4").is_some());
    assert!(view.debug_bounds("word-selected-list-marker-0-5").is_none());

    let positions = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor.update(cx, |editor, _| {
                let layout = editor.test_word_mut().unwrap().session_mut().layout();
                (0..8)
                    .map(|i| {
                        let pos = skaf_docs::doc::Pos::body(i, 0);
                        let paragraph = layout.para_props_at(&pos, 0).unwrap();
                        (paragraph.indent_left, layout.caret_on(&pos, 0).unwrap().x)
                    })
                    .collect::<Vec<_>>()
            })
        })
    };
    for (index, peer_index, peers, peer_highlight) in [
        (0, 2, [0, 2], "word-selected-list-marker-0-2"),
        (3, 4, [4, 5], "word-selected-list-marker-0-4"),
    ] {
        let marker = target(&mut view, index);
        let peer = target(&mut view, peer_index);
        view.simulate_click(marker, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        let before = positions(&mut view);
        let grip = view.debug_bounds("word-indent-left").unwrap().center();
        let movement = paper.size.width / 34.;
        let end = grip + point(movement, px(0.));
        let mods = Modifiers::default();
        view.simulate_mouse_down(grip, MouseButton::Left, mods);
        view.simulate_mouse_move(end, MouseButton::Left, mods);
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        view.update(|w, cx| w.draw(cx).clear(cx));
        let after = positions(&mut view);
        for (i, (&(indent, x), &(moved_indent, moved_x))) in before.iter().zip(&after).enumerate() {
            let delta = if peers.contains(&i) { 18. } else { 0. };
            assert_eq!(moved_indent - indent, delta, "paragraph {i}");
            assert!((moved_x - x - delta).abs() < 0.1, "paragraph {i}");
        }
        assert!((target(&mut view, index).x - marker.x - movement).abs() < px(1.));
        assert!((target(&mut view, peer_index).x - peer.x - movement).abs() < px(1.));
        assert!(view.debug_bounds(peer_highlight).is_some());
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(positions(&mut view), before);
    }
    let number = target(&mut view, 0);
    view.simulate_mouse_down(number, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(number, MouseButton::Right, Modifiers::default());
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("menu-panel").is_some());
    assert!(view.debug_bounds("word-selected-list-marker-0-2").is_some());
}

#[gpui::test]
fn word_lists_numbering_can_be_selected_with_the_keyboard(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.simulate_resize(size(px(1300.), px(740.)));
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.simulate_keystrokes("right tab");
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.session().doc.body[0].as_para().unwrap().text, "F\tirst");
    });
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    click(&mut view, "word-number-picker");

    // Move past None and the lettered preset to Decimal, then back from
    // the next tile. The gallery should keep the document selection intact.
    for key in ["tab", "tab", "tab", "tab", "shift-tab"] {
        view.simulate_keystrokes(key);
        view.update(|w, cx| w.draw(cx).clear(cx));
    }
    view.simulate_keystrokes("enter");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.".into()))
    );
    assert!(view.debug_bounds("word-list-gallery").is_none());

    // The same keys edit the document after applying a preset returns focus.
    view.simulate_keystrokes("home tab");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%2.".into()))
    );
    view.simulate_keystrokes("shift-tab");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.".into()))
    );
}

#[gpui::test]
fn word_lists_galleries_apply_clear_and_nest(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    for width in [1100., 1280., 1300.] {
        view.simulate_resize(size(px(width), px(740.)));
        click(&mut view, "word-bullet-picker");
        let menu = view.debug_bounds("word-list-gallery").unwrap();
        assert!(menu.left() >= px(0.) && menu.right() <= px(width));
        assert!(menu.top() >= px(0.) && menu.bottom() <= px(740.));
        assert!(view.debug_bounds("word-list-square").is_some());
        view.simulate_keystrokes("escape");
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("word-list-gallery").is_none());
        assert_eq!(marker(&editor, &mut view), None);
    }
    click(&mut view, "word-bullet-picker");
    click(&mut view, "word-list-circle");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Bullet, "○".into()))
    );
    click(&mut view, "word-bullet-picker");
    assert!(view.debug_bounds("word-recent-bullet-0").is_some());
    let preset = view.debug_bounds("word-list-disc").unwrap();
    let saved = view.debug_bounds("word-document-list-1").unwrap();
    assert_eq!(saved.size, preset.size);
    assert!(saved.top() >= preset.bottom());
    assert!(
        view.debug_bounds("word-list-gallery")
            .unwrap()
            .contains(&saved.center())
    );
    click(&mut view, "word-list-none");
    assert_eq!(marker(&editor, &mut view), None);
    click(&mut view, "word-bullet-picker");
    click(&mut view, "word-document-list-1");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Bullet, "○".into()))
    );
    click(&mut view, "word-number-picker");
    click(&mut view, "word-list-parentheses");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::LowerLetter, "(%1)".into()))
    );
    click(&mut view, "word-multilevel-picker");
    assert!(view.debug_bounds("word-current-list").is_some());
    click(&mut view, "word-list-legal");
    click(&mut view, "word-more");
    view.simulate_keystrokes("up up up up up up up enter");
    view.run_until_parked();
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.%2.".into()))
    );
    click(&mut view, "word-more");
    view.simulate_keystrokes("up up up up up up up up enter");
    view.run_until_parked();
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.".into()))
    );
}

#[gpui::test]
fn word_lists_custom_formats_commit_only_on_apply(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.simulate_resize(size(px(1300.), px(800.)));
    click(&mut view, "word-bullet-picker");
    click(&mut view, "word-list-define");
    view.simulate_keystrokes("x y");
    click(&mut view, "word-list-apply");
    assert_eq!(marker(&editor, &mut view), None);
    click(&mut view, "word-list-back");
    click(&mut view, "word-list-define");
    click(&mut view, "word-list-apply");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Bullet, "★".into()))
    );
    click(&mut view, "word-number-picker");
    click(&mut view, "word-list-define");
    click(&mut view, "word-list-apply");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.".into()))
    );
}

#[gpui::test]
fn word_lists_named_style_and_heading_presets(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.simulate_resize(size(px(1300.), px(800.)));
    click(&mut view, "word-multilevel-picker");
    click(&mut view, "word-list-style");
    view.simulate_keystrokes("c l a u s e s");
    click(&mut view, "word-list-apply");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(doc.styles.find("clauses").is_some());
    });
    click(&mut view, "word-multilevel-picker");
    click(&mut view, "word-list-article");
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::UpperRoman, "Article %1.".into()))
    );
}

#[gpui::test]
fn word_lists_keep_the_library_and_actions_compact(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.simulate_resize(size(px(1300.), px(650.)));
    click(&mut view, "word-number-picker");
    let numbers = view.debug_bounds("word-list-gallery").unwrap();
    assert!(numbers.size.width <= px(250.) && numbers.size.height <= px(250.));
    click(&mut view, "word-list-decimal");
    click(&mut view, "word-multilevel-picker");
    let multi = view.debug_bounds("word-list-gallery").unwrap();
    assert!(multi.size.width <= px(250.) && multi.size.height <= px(316.));
    assert!(multi.contains(&view.debug_bounds("word-list-style").unwrap().center()));
    let article = view.debug_bounds("word-list-article").unwrap();
    assert!(article.size.width >= px(110.));
    assert!(article.size.height <= px(56.));
    click(&mut view, "word-list-document");
    assert!(view.debug_bounds("word-list-legal").is_none());
    assert!(view.debug_bounds("word-list-define").is_some());
    click(&mut view, "word-list-library");
    assert!(view.debug_bounds("word-list-legal").is_some());
    click(&mut view, "word-list-define");
    assert!(view.debug_bounds("word-list-gallery").unwrap().size.height <= px(215.));
    click(&mut view, "word-list-back");
    click(&mut view, "word-list-style");
    assert!(view.debug_bounds("word-list-gallery").unwrap().size.height <= px(258.));
    click(&mut view, "word-list-apply");
    assert!(view.debug_bounds("word-list-back").is_some());
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.".into()))
    );
}

#[gpui::test]
fn word_lists_change_level_and_style_before_applying(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    view.simulate_resize(size(px(1300.), px(650.)));
    click(&mut view, "word-multilevel-picker");
    click(&mut view, "word-list-define");
    click(&mut view, "word-list-level");
    view.simulate_keystrokes("down down enter");
    click(&mut view, "word-list-format");
    view.simulate_keystrokes("down down down enter");
    view.run_until_parked();
    assert_eq!(marker(&editor, &mut view), None);
    click(&mut view, "word-list-apply");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let num = doc.numbering.nums.last().unwrap().id;
        assert_eq!(
            doc.numbering.level(num, 0).unwrap().format,
            NumFormat::Decimal
        );
        assert_eq!(
            doc.numbering.level(num, 1).unwrap().format,
            NumFormat::UpperLetter
        );
    });
}
