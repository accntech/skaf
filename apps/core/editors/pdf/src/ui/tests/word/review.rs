use super::*;

#[gpui::test]
fn exam_formatter_previews_then_applies_in_one_undo_step(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let original = "1. Which amount is right?\na) ₱1\tb) ₱2\tc) ₱3\td) ₱4";
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, cx| {
            editor.add_word(
                Default::default(),
                skaf_docs::doc::Document::from_text(original),
                w,
                cx,
            );
            editor.dispatch(Command::Word(Action::FormatExamChoices), w, cx);
        });
    });
    click_exam_control(&mut view, "exam-layout-stacked");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(
            editor
                .dialog
                .as_ref()
                .unwrap()
                .body
                .exam_choices()
                .unwrap()
                .changes(),
            1
        );
        assert_eq!(
            editor
                .word()
                .unwrap()
                .session()
                .doc
                .plain_text(StoryRef::Body),
            original
        );
    });
    click_exam_control(&mut view, "accept");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor.word().unwrap();
            let text = tab
                .session()
                .doc
                .plain_text(StoryRef::Body)
                .replace('\t', " ");
            assert_eq!(
                text,
                "1. Which amount is right?\na) ₱1\nb) ₱2\nc) ₱3\nd) ₱4"
            );
            assert_eq!(tab.session().undo_depth(), 1);
            assert!(editor.dialog.is_none());
            editor.dispatch(Command::Undo, w, cx);
            assert_eq!(
                editor
                    .word()
                    .unwrap()
                    .session()
                    .doc
                    .plain_text(StoryRef::Body),
                original
            );
        });
    });
}

#[gpui::test]
fn word_properties_author_edits_and_saves_document_metadata(cx: &mut TestAppContext) {
    use skaf_docs::Storage;

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Author.docx");
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session.author = "Reviewer".into();
            session.doc.core.creator = "Original author".into();
            editor.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Properties)),
                w,
                cx,
            );
        });
    });
    let click = |view: &mut VisualTestContext, id| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let at = view.debug_bounds(id).unwrap().center();
        view.simulate_click(at, Modifiers::default());
    };
    click(&mut view, "word-properties-author-edit");
    view.simulate_input("Discard this");
    click(&mut view, "word-properties-author-cancel");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.doc.core.creator, "Original author");
        assert!(!session.dirty);
    });

    click(&mut view, "word-properties-author-edit");
    view.simulate_input("  Zoë Reyes  ");
    click(&mut view, "word-properties-author-apply");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.word().unwrap().session();
            assert_eq!(session.doc.core.creator, "Zoë Reyes");
            assert_eq!(session.author, "Reviewer");
            assert!(session.dirty);
            editor.dispatch(Command::Save(false), w, cx);
        });
    });
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    let (_, reopened) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(reopened.core.creator, "Zoë Reyes");

    click(&mut view, "word-properties-author-edit");
    view.simulate_keystrokes("backspace enter");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .core
                .creator
                .is_empty()
        )
    });
}

#[gpui::test]
fn word_toolbar_review_toggles_the_sidebar(cx: &mut TestAppContext) {
    let (_, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        w.draw(cx).clear(cx);
    });
    let click = |view: &mut VisualTestContext, id: &'static str| {
        let position = view.debug_bounds(id).unwrap().center();
        view.simulate_click(position, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
    };

    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-review-changes").is_some());
    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-inspector-scroll").is_none());
    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-review-changes").is_some());
    click(&mut view, "word-inspector");
    assert!(view.debug_bounds("word-panel-format").is_some());
    click(&mut view, "word-review");
    assert!(view.debug_bounds("word-review-changes").is_some());
}

#[gpui::test]
fn word_ruler_and_scrollbar_follow_theme_changes(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitWidth);
    for dark in [true, false] {
        let colors = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.prefs.follow_system = false;
                e.prefs.dark = dark;
                e.prefs.themes.dark.background = 0x202540;
                e.prefs.themes.dark.accent = 0x97bcfe;
                e.prefs.themes.light.accent = 0x5934aa;
                e.apply_appearance(w, cx);
                cx.notify();
            });
            w.draw(cx).clear(cx);
            editor.read(cx).colors()
        });
        let ruler = view.debug_bounds("word-ruler-horizontal").unwrap();
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let thumb = point(canvas.right() - px(7.), canvas.top() + px(20.));
        view.simulate_event(gpui::ScrollEvent {
            position: canvas.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-8.))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        let surface = if dark { colors.footer } else { colors.soft };
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(w.rendered_scene().quads.iter().any(|q| {
                q.bounds == ruler.scale(w.scale_factor())
                    && q.background.as_solid() == Some(surface.into())
            }));
        });
        for (pointer, color) in [(canvas.center(), colors.muted), (thumb, colors.accent)] {
            view.simulate_mouse_move(pointer, None, Modifiers::default());
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                assert!(w.rendered_scene().quads.iter().any(|q| {
                    q.bounds.contains(&thumb.scale(w.scale_factor()))
                        && q.background.as_solid() == Some(color.into())
                }));
            });
        }
    }
}

#[gpui::test]
fn word_comment_previews_open_the_matching_threads(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(1000.)), |w, cx| {
        let e = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        e.update(cx, |editor, cx| {
            let mut session =
                skaf_docs::Session::new(skaf_docs::doc::Document::from_text("Alpha gamma"));
            for (text, comment) in [("Alpha", "Check the name"), ("gamma", "Check the figures")] {
                session.run("select.text", &json!({"text": text})).unwrap();
                session
                    .run("review.newComment", &json!({"text": comment}))
                    .unwrap();
            }
            session.doc.comments.get_mut(&1).unwrap().resolved = true;
            editor.add_word(Default::default(), session.doc, w, cx);
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let selection = view.update(|w, cx| {
        w.draw(cx).clear(cx);
        e.read(cx).word().unwrap().session().sel.clone()
    });
    let first = view.debug_bounds("word-page-comment-0").unwrap().center();
    let second = view.debug_bounds("word-page-comment-1").unwrap().center();
    assert_ne!(first, second);
    assert!(view.debug_bounds("word-comment-preview-1").is_none());
    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(e.read(cx).word().unwrap().session().sel, selection);
    });
    let note = view.debug_bounds("word-comment-preview-1").unwrap();
    assert!(note.bottom() < second.y || note.top() > second.y);
    assert!(view.debug_bounds("word-comment-anchor-1").is_none());
    assert!(view.debug_bounds("word-comment-preview-input-1").is_none());
    assert!(view.debug_bounds("word-comment-preview-resolve-1").is_none());

    view.simulate_mouse_move(note.center(), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_millis(350));
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-1").is_some());
    view.simulate_keystrokes("escape");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-1").is_none());

    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let note = view.debug_bounds("word-comment-preview-1").unwrap();
    view.simulate_click(note.center(), Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(e.read(cx).word().unwrap().session().sel, selection);
    });
    assert!(view.debug_bounds("word-comment-anchor-1").is_none());
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_millis(220));
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-1").is_some());

    let options = view
        .debug_bounds("word-comment-preview-options-1")
        .unwrap()
        .center();
    view.simulate_click(options, Modifiers::default());
    view.simulate_keystrokes("down down enter");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-anchor-1").is_some());

    view.update(|_, cx| cx.set_reduce_motion(false));
    let first = view.debug_bounds("word-page-comment-0").unwrap().center();
    view.simulate_mouse_move(first, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let start = view.debug_bounds("word-comment-preview-0").unwrap();
    view.executor().advance_clock(Duration::from_millis(35));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let mid_animation = view.debug_bounds("word-comment-preview-0").unwrap();
    view.executor().advance_clock(Duration::from_millis(80));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let note = view.debug_bounds("word-comment-preview-0").unwrap();
    assert_eq!(start, mid_animation);
    assert_eq!(start, note);
    // Switching threads starts a new entrance and fades the old note in place.
    let second = view.debug_bounds("word-page-comment-1").unwrap().center();
    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let incoming = view.debug_bounds("word-comment-preview-1").unwrap();
    assert_eq!(
        view.debug_bounds("word-comment-preview-0").unwrap().origin,
        note.origin
    );
    view.executor().advance_clock(Duration::from_millis(110));
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-0").is_none());
    assert_eq!(
        view.debug_bounds("word-comment-preview-1").unwrap(),
        incoming
    );

    // Leave away from the note, then reenter during the faster exit.
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    view.executor().advance_clock(Duration::from_millis(65));
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.executor().advance_clock(Duration::from_millis(20));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let closing = view.debug_bounds("word-comment-preview-1").unwrap();
    view.simulate_mouse_move(second, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let reopening = view.debug_bounds("word-comment-preview-1").unwrap();
    assert_eq!(closing, reopening);

    view.simulate_mouse_move(first, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.executor().advance_clock(Duration::from_millis(220));
    view.update(|w, cx| w.draw(cx).clear(cx));
    let edit = view
        .debug_bounds("word-comment-preview-edit-0")
        .unwrap()
        .center();
    view.simulate_click(edit, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-anchor-0").is_none());
    assert!(view.debug_bounds("word-comment-preview-resolve-0").is_none());
    let save = view
        .debug_bounds("word-comment-preview-submit-0")
        .unwrap()
        .center();
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    view.simulate_input("Check the updated name");
    view.simulate_click(save, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let doc = &e.read(cx).word().unwrap().session().doc;
        assert_eq!(
            doc.plain_text(StoryRef::part(doc.comments[&0].part))
                .trim_end(),
            "Check the updated name",
        );
        assert_eq!(
            doc.plain_text(StoryRef::part(doc.comments[&1].part))
                .trim_end(),
            "Check the figures",
        );
    });
    let reply = view
        .debug_bounds("word-comment-preview-input-0")
        .unwrap()
        .center();
    view.simulate_click(reply, Modifiers::default());
    view.simulate_input("Confirmed the updated name.");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-resolve-0").is_none());
    view.simulate_keystrokes("enter");
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let doc = &e.read(cx).word().unwrap().session().doc;
        let reply = doc
            .comments
            .values()
            .find(|comment| comment.parent == Some(0))
            .unwrap();
        assert_eq!(
            doc.plain_text(StoryRef::part(reply.part)).trim_end(),
            "Confirmed the updated name."
        );
    });
    let resolve = view
        .debug_bounds("word-comment-preview-resolve-0")
        .unwrap()
        .center();
    view.simulate_click(resolve, Modifiers::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let doc = &e.read(cx).word().unwrap().session().doc;
        assert!(doc.comments[&0].resolved);
        assert!(doc.comments.values().filter(|c| c.parent == Some(0)).all(|c| c.resolved));
    });
    assert!(view.debug_bounds("word-comment-preview-0").is_some());
    assert!(view.debug_bounds("word-comment-preview-input-0").is_none());
    assert!(view.debug_bounds("word-comment-preview-resolve-0").is_none());

    view.update(|_, cx| cx.set_reduce_motion(true));
    view.simulate_keystrokes("escape");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-comment-preview-0").is_none());

    // The popup uses window coordinates even when the document is zoomed
    // enough to scroll horizontally.
    view.update(|w, cx| {
        cx.set_reduce_motion(true);
        e.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .viewport_mut()
                .set_zoom(crate::Zoom::Scale(3.0));
            cx.notify();
        });
        w.draw(cx).clear(cx);
    });
    view.update(|w, cx| {
        e.read(cx)
            .word()
            .unwrap()
            .viewport()
            .scroll
            .set_offset(point(px(-180.), px(0.)));
        w.refresh();
        w.draw(cx).clear(cx);
    });
    let anchor = view.debug_bounds("word-page-comment-1").unwrap().center();
    view.simulate_mouse_move(anchor, None, Modifiers::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let note = view.debug_bounds("word-comment-preview-1").unwrap();
    assert!(
        (note.center().x - anchor.x).abs() < px(2.),
        "{note:?}, {anchor:?}"
    );
}

#[test]
fn word_comment_card_capture() -> anyhow::Result<()> {
    use serde_json::json;
    let Some(output) = std::env::var_os("SKAF_DOCS_COMMENT_CAPTURE").map(std::path::PathBuf::from)
    else {
        return Ok(());
    };
    std::fs::create_dir_all(&output)?;
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        std::sync::Arc::new(::ui::SolarIcons),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let format = Some(crate::FileFormat::Docs);
    let window: gpui::AnyWindowHandle = cx.open_window(size(px(1100.), px(730.)), |w, cx| {
        let mut prefs = Preferences {
            dark: true, follow_system: false, ..Default::default()
        };
        let mut palettes = prefs.palettes(format);
        palettes.dark = ::ui::theme::ThemeValues {
            accent: 0xe4aa65, background: 0x1e1e2e, foreground: 0xe9e9f0, contrast: 50,
            ..palettes.dark
        };
        prefs.set_palettes(format, palettes);
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        view.update(cx, |editor, cx| {
            let text = "Sales review

Desk sales rose in the west region this quarter. The team will review the order figures before publication.";
            let mut document = skaf_docs::Session::new(skaf_docs::doc::Document::from_text(text));
            document.author = "Alex Rivera".into();
            document.run("select.text", &json!({"text": "Sales review"})).unwrap();
            document.run("para.style", &json!({"style": "Heading 1"})).unwrap();
            document.run("select.text", &json!({"text": "rose in the west region"})).unwrap();
            document.run("review.newComment", &json!({"text": "Can we confirm which orders drove the increase?"})).unwrap();
            editor.add_word(Default::default(), document.doc, w, cx);
        });
        editor = Some(view.clone());
        cx.new(|cx| Root::new(view, w, cx))
    })?.into();
    let editor = editor.unwrap();
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &selector_app);
    let frame = |cx: &mut gpui::HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        cx.advance_clock(Duration::from_millis(32));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        cx.capture_screenshot(window)?
            .save(output.join(format!("{name}.png")))?;
        Ok(())
    };
    frame(&mut cx, "01-document")?;
    let anchor = view.debug_bounds("word-page-comment-0").unwrap().center();
    let capture_fade = |cx: &mut gpui::HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        for index in 0..8 {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            cx.capture_screenshot(window)?
                .save(output.join(format!("{name}-{index:02}.png")))?;
            cx.advance_clock(Duration::from_millis(16));
        }
        Ok(())
    };
    cx.update(|cx| cx.set_reduce_motion(false));
    view.simulate_mouse_move(anchor, None, Modifiers::default());
    capture_fade(&mut cx, "fade-in")?;
    cx.update(|cx| cx.set_reduce_motion(true));
    frame(&mut cx, "02-comment")?;
    let (revision, purple_page) = cx.update(|cx| {
        let tab = editor.read(cx).word().unwrap();
        (tab.session().rev(), tab.rendered_word_page(0))
    });
    let apply_comment_accent = |cx: &mut gpui::HeadlessAppContext, accent| {
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |editor, cx| {
                let mut palettes = editor.prefs.palettes(format);
                palettes.dark.comment_accent = accent;
                editor.prefs.set_palettes(format, palettes);
                editor.apply_appearance(w, cx);
                cx.notify();
            });
        })
    };
    apply_comment_accent(&mut cx, 0x62cdc9)?;
    frame(&mut cx, "02-comment-teal")?;
    cx.update(|cx| {
        let editor = editor.read(cx);
        let tab = editor.word().unwrap();
        assert_eq!(tab.session().rev(), revision);
        assert_eq!(editor.colors().button_primary, gpui::rgb(0xe4aa65));
        assert!(purple_page.as_bytes(0) != tab.rendered_word_page(0).as_bytes(0));
    });
    apply_comment_accent(&mut cx, ::ui::theme::ThemeValues::base(true).comment_accent)?;
    frame(&mut cx, "02-comment")?;
    let actions = view
        .debug_bounds("word-comment-preview-options-0")
        .unwrap()
        .center();
    view.simulate_click(actions, Modifiers::default());
    frame(&mut cx, "03-actions")?;
    view.simulate_keystrokes("down enter");
    frame(&mut cx, "04-menu-closed")?;
    let reply = view
        .debug_bounds("word-comment-preview-input-0")
        .unwrap()
        .center();
    view.simulate_click(reply, Modifiers::default());
    view.simulate_input("Two bulk orders came in during the final week.");
    frame(&mut cx, "05-draft")?;
    view.simulate_keystrokes("enter");
    frame(&mut cx, "06-reply")?;
    cx.update(|cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let reply = doc
            .comments
            .values()
            .find(|comment| comment.parent == Some(0))
            .unwrap();
        assert_eq!(
            doc.plain_text(StoryRef::part(reply.part)).trim_end(),
            "Two bulk orders came in during the final week."
        );
    });
    let resolve = view
        .debug_bounds("word-comment-preview-resolve-0")
        .unwrap()
        .center();
    view.simulate_mouse_move(resolve, None, Modifiers::default());
    frame(&mut cx, "07-resolve-button")?;
    view.simulate_click(resolve, Modifiers::default());
    frame(&mut cx, "08-resolved")?;
    cx.update(|cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(doc.comments.values().all(|comment| comment.resolved));
        cx.set_reduce_motion(false);
    });
    view.simulate_keystrokes("escape");
    capture_fade(&mut cx, "fade-out")?;
    Ok(())
}

#[gpui::test]
fn word_comment_reply_resolve_and_reopen(cx: &mut TestAppContext) {
    use serde_json::json;
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1300.), px(2400.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.show_tools = true;
        let e = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        e.update(cx, |editor, cx| {
            let mut s = skaf_docs::Session::new(skaf_docs::doc::Document::from_text("Alpha gamma"));
            s.author = "Robin".to_owned();
            s.run("select.text", &json!({"text":"Alpha"})).unwrap();
            s.run("review.newComment", &json!({"text":"Check"}))
                .unwrap();
            editor.add_word(Default::default(), s.doc, w, cx);
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let click = |v: &mut VisualTestContext, name: &'static str| {
        draw(v);
        let at = v
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        v.simulate_click(at, Modifiers::default());
        draw(v);
    };
    click(&mut view, "word-panel-catalog-switch");
    click(&mut view, "word-panel-review");
    click(&mut view, "word-reply-0");
    view.simulate_input("Discard this");
    click(&mut view, "word-cancel-reply-0");
    view.update(|_, cx| assert!(!e.read(cx).word().unwrap().session().dirty));
    click(&mut view, "word-reply-0");
    view.simulate_input("Checked the figures");
    click(&mut view, "word-post-0");
    view.update(|_, cx| {
        let session = e.read(cx).word().unwrap().session();
        assert!(session.dirty);
        assert_eq!(session.doc.comments.len(), 2);
        let reply = &session.doc.comments[&1];
        assert_eq!(reply.parent, Some(0));
        assert_eq!(
            session
                .doc
                .plain_text(StoryRef::part(reply.part))
                .trim_end(),
            "Checked the figures"
        );
    });
    for (filter, action, resolved) in [
        ("word-comment-filter-0", "word-resolve-0", true),
        ("word-comment-filter-1", "word-reopen-0", false),
    ] {
        click(&mut view, filter);
        click(&mut view, action);
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session().doc;
            assert_eq!(doc.comments[&0].resolved, resolved);
            assert!(doc.plain_text(StoryRef::Body).contains("Alpha gamma"));
        });
    }

    click(&mut view, "word-track-changes");
    for (action, expected) in [
        ("word-reject-all", "Alpha gamma"),
        ("word-accept-all", "Alpha delta"),
    ] {
        view.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Run("caret.docEnd")), w, cx);
            });
        });
        draw(&mut view);
        view.simulate_keystrokes("shift-left shift-left shift-left shift-left shift-left");
        view.simulate_input("delta");
        click(&mut view, action);
        click(&mut view, "word-bulk-confirm");
        view.update(|_, cx| {
            let doc = &e.read(cx).word().unwrap().session().doc;
            assert_eq!(doc.plain_text(StoryRef::Body), expected);
            assert_eq!(doc.comments.len(), 2);
        });
    }
}

#[gpui::test]
fn two_live_windows_exchange_unsaved_edits_and_detach(cx: &mut TestAppContext) {
    use std::time::Duration;
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let open = |cx: &mut TestAppContext| {
        let mut handle = None;
        let window = cx.open_window(size(px(1300.), px(2600.)), |w, cx| {
            let mut prefs = Preferences::default();
            prefs.reading.show_tools = true;
            let e = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::New(FileFormat::Docs), w, cx)
            });
            handle = Some(e.clone());
            Root::new(e, w, cx)
        });
        let mut v = VisualTestContext::from_window(window.into(), cx);
        v.update(|w, cx| w.draw(cx).clear(cx));
        (v, handle.unwrap())
    };
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
    };
    let check = |v: &mut VisualTestContext, e: &gpui::Entity<Editor>, text: &str, dirty: bool| {
        v.update(|w, cx| {
            w.draw(cx).clear(cx);
            let editor = e.read(cx);
            let tab = editor.word().unwrap();
            assert_eq!(tab.session().doc.plain_text(StoryRef::Body), text);
            assert_eq!(tab.session().dirty, dirty);
            assert!(editor.dialog.is_none());
        });
    };
    let tick = |v: &mut VisualTestContext| {
        for _ in 0..3 {
            v.executor().advance_clock(Duration::from_millis(700));
            v.run_until_parked();
        }
    };
    let end = |v: &mut VisualTestContext, e: &gpui::Entity<Editor>| {
        v.update(|w, cx| {
            e.update(cx, |editor, cx| {
                editor.dispatch(Command::Word(Action::Run("caret.docEnd")), w, cx)
            })
        });
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("Shared.skaflive");
    let (mut a, alice) = open(cx);
    a.simulate_input("First");
    click(&mut a, "word-panel-catalog-switch");
    click(&mut a, "word-panel-live");
    click(&mut a, "word-live-create");
    cx.simulate_new_path_selection(|_| Some(target.with_extension("")));
    a.run_until_parked();
    check(&mut a, &alice, "First", false);
    let (mut b, bob) = open(cx);
    click(&mut b, "word-panel-catalog-switch");
    click(&mut b, "word-panel-live");
    click(&mut b, "word-live-join");
    cx.simulate_path_prompt_response(|opts| {
        assert!(opts.directories && !opts.files);
        Some(vec![target.clone()])
    });
    b.run_until_parked();
    check(&mut b, &bob, "First", false);
    end(&mut a, &alice);
    a.simulate_input(" — Café");
    check(&mut a, &alice, "First — Café", true);
    tick(&mut a);
    check(&mut b, &bob, "First — Café", false);
    end(&mut b, &bob);
    b.simulate_input(" 東京");
    tick(&mut b);
    check(&mut a, &alice, "First — Café 東京", false);
    click(&mut b, "word-live-leave");
    end(&mut b, &bob);
    b.simulate_input(" private");
    tick(&mut b);
    check(&mut b, &bob, "First — Café 東京 private", true);
    check(&mut a, &alice, "First — Café 東京", false);
    let (_, saved) = skaf_docs::live::Peer::join(&target).unwrap();
    assert_eq!(saved.plain_text(StoryRef::Body), "First — Café 東京");
    a.dispatch_action(crate::PreviousTab);
    check(&mut a, &alice, "First", true);
}

#[gpui::test]
fn word_wheel_eases_and_trackpad_stretches_only_the_scrolled_surface(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1100.), px(650.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.zoom = crate::reading::DefaultZoom::FitWidth;
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        Root::new(editor, w, cx)
    });
    let mut v = VisualTestContext::from_window(window.into(), cx);
    let advance = |v: &mut VisualTestContext, ms| {
        v.background_executor
            .advance_clock(Duration::from_millis(ms));
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    let scroll = |v: &mut VisualTestContext, position, delta, touch_phase| {
        v.simulate_event(ScrollEvent {
            position,
            delta,
            touch_phase,
            modifiers: Modifiers::default(),
            source: ScrollSource::Pointer,
        });
        advance(v, 0);
    };
    advance(&mut v, 0);
    let canvas = v.debug_bounds("word-canvas").unwrap();
    let paper = |v: &mut VisualTestContext| v.debug_bounds("word-paper").unwrap();
    let inspector = v.debug_bounds("word-inspector-scroll").unwrap();
    let first = paper(&mut v);
    assert!(first.bottom() > canvas.bottom());
    let step = ScrollDelta::Lines(point(0., -3.));
    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    assert_eq!(paper(&mut v), first);
    advance(&mut v, 35);
    let middle = paper(&mut v).top();
    advance(&mut v, 500);
    assert!(first.top() > middle && middle > paper(&mut v).top());

    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    advance(&mut v, 35);
    let caught = paper(&mut v);
    v.simulate_click(canvas.center(), Modifiers::default());
    advance(&mut v, 500);
    assert_eq!(paper(&mut v), caught);

    let pixels = |dy| ScrollDelta::Pixels(point(px(0.), px(dy)));
    // Precise packets follow the finger with no synthetic motion after release.
    let start = paper(&mut v).top();
    scroll(&mut v, canvas.center(), pixels(-80.), TouchPhase::Started);
    assert_eq!(paper(&mut v).top(), start - px(80.));
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    advance(&mut v, 400);
    assert_eq!(paper(&mut v).top(), start - px(80.));
    scroll(&mut v, canvas.center(), pixels(-2000.), TouchPhase::Started);
    scroll(&mut v, canvas.center(), pixels(-75.), TouchPhase::Moved);
    let stretched = paper(&mut v).bottom();
    assert_eq!(v.debug_bounds("word-inspector-scroll").unwrap(), inspector);
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    // A held edge returns from rest, with no outward kick on release.
    let mut previous = stretched;
    for ms in [16, 16, 16, 32, 40, 80, 200, 400] {
        advance(&mut v, ms);
        let current = paper(&mut v).bottom();
        assert!(
            current >= previous,
            "edge moved back out: {previous:?} → {current:?}"
        );
        previous = current;
    }
    let bottom = paper(&mut v).bottom();
    assert!((bottom - (canvas.bottom() - px(18.))).abs() < px(1.));
    assert!(stretched < bottom - px(24.) && stretched >= bottom - px(32.5));

    // Release inside the document. Only momentum reaches the end.
    scroll(&mut v, canvas.center(), pixels(80.), TouchPhase::Started);
    assert!(paper(&mut v).bottom() > bottom);
    scroll(&mut v, canvas.center(), pixels(0.), TouchPhase::Ended);
    for dy in [-50., -40., -10.] {
        let expected = (paper(&mut v).bottom() + px(dy)).max(bottom);
        scroll(&mut v, canvas.center(), pixels(dy), TouchPhase::Moved);
        advance(&mut v, 16);
        assert!((paper(&mut v).bottom() - expected).abs() < px(0.01));
    }
    advance(&mut v, 400);
    assert_eq!(paper(&mut v).bottom(), bottom);
    for _ in 0..3 {
        scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
        advance(&mut v, 50);
        assert_eq!(paper(&mut v).bottom(), bottom);
    }

    // The inspector has the same resistance, independent of the paper.
    scroll(&mut v, inspector.center(), pixels(90.), TouchPhase::Started);
    let pulled = v.debug_bounds("word-inspector-scroll").unwrap().top();
    assert!(pulled > inspector.top() + px(10.) && pulled <= inspector.top() + px(32.));
    assert_eq!(paper(&mut v).bottom(), bottom);
    scroll(&mut v, inspector.center(), pixels(0.), TouchPhase::Ended);
    advance(&mut v, 750);
    assert_eq!(v.debug_bounds("word-inspector-scroll").unwrap(), inspector);
    v.update(|_, cx| cx.set_reduce_motion(true));
    scroll(&mut v, canvas.center(), step, TouchPhase::Moved);
    advance(&mut v, 50);
    assert_eq!(paper(&mut v).bottom(), bottom);
}

#[gpui::test]
fn docs_uses_shared_opening_settings_and_keeps_layout_changes_local(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = single_page_preferences();
        prefs.reading.show_sidebar = false;
        prefs.reading.show_tools = false;
        prefs.editing.paper = crate::editing::Paper::Legal;
        prefs.editing.landscape = true;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = handle.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    draw(&mut view);
    let canvas = view.debug_bounds("word-canvas").unwrap();
    assert_eq!(canvas.size.width, px(1100.));
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.viewport().view.zoom, crate::Zoom::Fit);
        assert!(!tab.viewport().view.continuous && !tab.session().dirty);
        let section = &tab.session().doc.last_section;
        assert!(section.landscape);
        assert_eq!((section.page_w, section.page_h), (1008., 612.));
    });
    view.simulate_input("First");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Word(Action::Run("insert.pageBreak")), w, cx);
        })
    });
    draw(&mut view);
    view.simulate_input("Second");
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 1));
    assert!(view.debug_bounds("word-paper-0").is_none());
    view.dispatch_action(crate::PreviousPage);
    draw(&mut view);
    view.simulate_event(gpui::ScrollEvent {
        position: canvas.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-4000.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 0));
    assert!(view.debug_bounds("word-paper-1").is_none());
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    assert!(view.debug_bounds("word-paper-1").is_some());
    view.dispatch_action(crate::NextPage);
    draw(&mut view);
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert!(!tab.viewport().view.continuous);
        assert_eq!(tab.viewport().view.page, 1);
    });
    assert!(view.debug_bounds("word-paper-0").is_none());
    view.dispatch_action(crate::ToggleContinuous);
    draw(&mut view);
    view.dispatch_action(crate::NewDocument);
    draw(&mut view);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.workspace.secondary.len(), 2);
        assert!(!e.word().unwrap().viewport().view.continuous);
    });
}

#[gpui::test]
fn word_navigation_tracks_pages_and_folds_nested_headings(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let click = |v: &mut VisualTestContext, id: &'static str| {
        v.update(|w, cx| w.draw(cx).clear(cx));
        let bounds = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        v.simulate_click(bounds.center(), Modifiers::default());
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let session = e.test_word_mut().unwrap().session_mut();
            for (title, style) in [
                ("First", "Heading 1"),
                ("Second", "Heading 2"),
                ("Third", "Heading 1"),
            ] {
                session
                    .run("select.text", &serde_json::json!({"text":title}))
                    .unwrap();
                session
                    .run("para.style", &serde_json::json!({"style":style}))
                    .unwrap();
            }
            e.dispatch(Command::Word(Action::Page(0)), w, cx);
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("word-nav-prev").is_none());
    assert!(view.debug_bounds("word-nav-next").is_none());
    assert!(view.debug_bounds("Increase page number, 1 to 3").is_none());
    assert!(view.debug_bounds("Decrease page number, 1 to 3").is_none());
    click(&mut view, "word-next");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 1));
    click(&mut view, "word-previous");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 0));
    click(&mut view, "word-nav-outline");
    assert!(view.debug_bounds("word-heading-1").is_some());
    click(&mut view, "word-fold-0");
    assert!(view.debug_bounds("word-heading-1").is_none());
    assert!(view.debug_bounds("word-heading-2").is_some());
    click(&mut view, "word-fold-0");
    click(&mut view, "word-heading-1");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 1));
    click(&mut view, "word-jump");
    view.simulate_input("3");
    view.simulate_keystrokes("enter");
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().viewport().view.page, 2));
}
