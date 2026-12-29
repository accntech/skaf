use super::*;
use skaf_docs::{Storage, doc::Document};

fn draw(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    let bounds = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    draw(view);
}

fn linked_text(doc: &Document) -> Vec<(&str, &str)> {
    doc.body
        .iter()
        .filter_map(|b| b.as_para())
        .flat_map(|p| {
            p.run_ranges()
                .filter_map(|(range, props)| Some((&p.text[range], props.link.as_deref()?)))
        })
        .collect()
}

#[gpui::test]
fn word_link_disclosure_keeps_the_draft_and_reopens_for_keyboard_entry(cx: &mut TestAppContext) {
    let (_, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    draw(&mut view);
    click(&mut view, "word-panel-link");
    view.simulate_input("Field guide");
    view.simulate_keystrokes("enter");
    view.simulate_input("https://");
    draw(&mut view);
    assert!(view.debug_bounds("word-link-error").is_some());
    click(&mut view, "word-link-details");
    assert!(view.debug_bounds("word-link-url").is_none());
    click(&mut view, "word-link-details");
    assert!(view.debug_bounds("word-link-error").is_some());
    click(&mut view, "word-link-details");
    click(&mut view, "word-panel-back");
    click(&mut view, "word-panel-link");
    assert!(view.debug_bounds("word-link-label").is_some());
}

#[gpui::test]
fn word_link_inserts_a_label_and_saves_its_destination(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, _| w.activate_window());
    draw(&mut view);
    click(&mut view, "word-panel-link");
    for width in [390., 1100.] {
        view.simulate_resize(size(px(width), px(760.)));
        draw(&mut view);
        let label = view.debug_bounds("word-link-label").unwrap();
        let url = view.debug_bounds("word-link-url").unwrap();
        let button = view.debug_bounds("word-link-insert").unwrap();
        assert!(label.bottom() < url.top() && url.bottom() < button.top());
        assert_eq!(label.size.width, url.size.width);
        assert!(button.right() < px(width) && button.left() > url.left());
    }
    view.simulate_input("Café guide");
    view.simulate_keystrokes("enter");
    view.simulate_input("https://");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-link-error").is_some());
    view.update(|_, cx| assert!(!editor.read(cx).word().unwrap().session().dirty));
    view.simulate_keystrokes("cmd-a");
    let url = "https://example.org/guide?a=1&b=2#menu";
    view.simulate_input(url);
    draw(&mut view);
    assert!(view.debug_bounds("word-link-error").is_none());
    click(&mut view, "word-link-insert");
    view.simulate_input("!");
    draw(&mut view);
    click(&mut view, "word-web-link-0");
    assert_eq!(view.opened_url().as_deref(), Some(url));
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert_eq!(linked_text(doc), [("Café guide", url)]);
        assert!(!doc.plain_text(StoryRef::Body).contains(url));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("linked.docx");
        Storage::default().save(&path, doc, true).unwrap();
        let (_, reopened) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(linked_text(&reopened), [("Café guide", url)]);
    });
}

#[gpui::test]
fn word_link_uses_selected_text_and_can_relabel_in_one_edit(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, _| {
            let session = e
                .workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap()
                .session_mut();
            session
                .run("select.text", &serde_json::json!({"text":"First"}))
                .unwrap();
        });
    });
    draw(&mut view);
    let url = "https://example.org/";
    for label in ["First", "Updated"] {
        click(&mut view, "word-panel-link");
        view.simulate_input(url);
        if label != "First" {
            click(&mut view, "word-link-label");
            view.simulate_keystrokes("cmd-a");
            view.simulate_input(label);
            view.simulate_keystrokes("tab");
        }
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert_eq!(
                    linked_text(&e.word().unwrap().session().doc),
                    [(label, url)]
                );
                e.dispatch(Command::Undo, w, cx);
                let session = e.word().unwrap().session();
                assert_eq!(session.selected_text(), "First");
                assert!(linked_text(&session.doc).is_empty());
            });
        });
        draw(&mut view);
    }
}

#[gpui::test]
fn word_link_click_opens_only_the_web_destination(cx: &mut TestAppContext) {
    use skaf_docs::doc::Pos;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let url = "https://example.org/report?id=123&year=2026#results";
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let mut doc = Document::from_text("View report   Blocked");
            for (start, end, target) in [(0, 11, url), (14, 21, "file:///tmp/example")] {
                doc.format_range(&Pos::body(0, start), &Pos::body(0, end), &|props| {
                    props.link = Some(target.into());
                    props.style = Some("Hyperlink".into());
                })
                .unwrap();
            }
            e.add_word(Default::default(), doc, w, cx);
            e.dispatch(Command::Actual, w, cx);
        });
    });
    draw(&mut view);
    // Derive pointer coordinates independently from the document's caret geometry.
    let paper = view.debug_bounds("word-paper").unwrap();
    let [start, end, blocked] = view.update(|_, cx| {
        editor.update(cx, |e, _| {
            let tab = e
                .workspace
                .secondary
                .test_tab_mut(e.active_word().unwrap())
                .unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
            let layout = tab.session_mut().layout();
            [1, 9, 16].map(|off| {
                let caret = layout.caret_on(&Pos::body(0, off), 0).unwrap();
                paper.origin
                    + point(
                        px(caret.x * scale),
                        px((caret.top + caret.height / 2.) * scale),
                    )
            })
        })
    });
    view.simulate_click(blocked, Modifiers::default());
    view.simulate_click(start - point(px(20.), px(0.)), Modifiers::default());
    view.simulate_click(start, Modifiers::shift());
    draw(&mut view);
    assert_eq!(view.opened_url(), None);
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(&mut view);
    assert_eq!(view.opened_url(), None);
    view.update(|_, cx| assert!(!editor.read(cx).word().unwrap().session().sel.is_collapsed()));
    view.simulate_click(end, Modifiers::default());
    draw(&mut view);
    assert_eq!(view.opened_url().as_deref(), Some(url));
    view.update(|_, cx| assert!(!editor.read(cx).word().unwrap().session().dirty));
}

#[track_caller]
fn choose_link_action(view: &mut VisualTestContext, selector: &'static str, keys: &str) {
    let at = view.debug_bounds(selector).unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    draw(view);
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_keystrokes(keys);
    draw(view);
    assert!(view.debug_bounds("menu-panel").is_none());
    assert_eq!(view.opened_url(), None);
}

#[gpui::test]
fn word_link_menu_targets_the_whole_clicked_link_and_keeps_unlinked_text(cx: &mut TestAppContext) {
    use skaf_docs::doc::Pos;
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let url = "https://example.org/guide?lang=fr#start";
    let text = "Café and Café!";
    let original_selection = view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let mut doc = Document::from_text(text);
            for (start, end) in [(0, 5), (10, 15)] {
                doc.format_range(&Pos::body(0, start), &Pos::body(0, end), &|p| {
                    p.link = Some(url.into());
                    p.style = Some("Hyperlink".into());
                })
                .unwrap();
            }
            doc.format_range(&Pos::body(0, 12), &Pos::body(0, 15), &|p| {
                p.bold = Some(true);
            })
            .unwrap();
            e.add_word(Default::default(), doc, w, cx);
            e.word().unwrap().session().sel.clone()
        })
    });
    draw(&mut view);
    // Target the bold end of the second occurrence, even though both URLs match.
    let hit = "word-web-link-2";
    choose_link_action(&mut view, hit, "down down down enter");
    view.update(|_, cx| {
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), url);
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.sel, original_selection);
        assert!(!session.dirty);
    });

    choose_link_action(&mut view, hit, "up enter");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let doc = &e.word().unwrap().session().doc;
            assert_eq!(doc.plain_text(StoryRef::Body), text);
            assert_eq!(linked_text(doc), [("Café", url)]);
            let para = doc.body[0].as_para().unwrap();
            assert_eq!(para.props_at(13).bold, Some(true));
            assert_eq!(para.props_at(13).style, None);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(
                linked_text(&e.word().unwrap().session().doc),
                [("Café", url), ("Ca", url), ("fé", url)]
            );
        })
    });
    draw(&mut view);

    choose_link_action(&mut view, hit, "down down enter");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().selected_text(),
            "Café"
        )
    });
    let updated = "https://example.org/updated";
    view.simulate_input(updated);
    draw(&mut view);
    click(&mut view, "word-link-update");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert_eq!(
            linked_text(doc),
            [("Café", url), ("Ca", updated), ("fé", updated)]
        );
    });
    choose_link_action(&mut view, hit, "down down enter");
    click(&mut view, "word-link-label");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("Guide");
    click(&mut view, "word-link-update");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let doc = &e.word().unwrap().session().doc;
            assert_eq!(doc.plain_text(StoryRef::Body), "Café and Guide!");
            assert_eq!(linked_text(doc), [("Café", url), ("Guide", updated)]);
            e.dispatch(Command::Undo, w, cx);
            assert_eq!(
                e.word().unwrap().session().doc.plain_text(StoryRef::Body),
                text
            );
        });
    });
    draw(&mut view);
    let at = view.debug_bounds("word-web-link-0").unwrap().center();
    view.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    view.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    draw(&mut view);
    view.simulate_keystrokes("down enter");
    assert_eq!(view.opened_url().as_deref(), Some(url));
}
