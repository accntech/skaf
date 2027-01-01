mod captures;
mod editing;
mod proofing;
mod review;
mod storage;
mod workspace;

use super::*;
use crate::{FileFormat, Form, word::Action};
use gpui::Entity;
use skaf_docs::doc::StoryRef;

mod focus;
mod insert_objects;
mod link;
mod lists;
mod notes;
mod picture;
mod table;

#[track_caller]
fn reveal_in_inspector(view: &mut VisualTestContext, target: &'static str) {
    let panel = view.debug_bounds("word-inspector-scroll").unwrap();
    let bounds = view.debug_bounds(target).unwrap();
    if bounds.top() < panel.top() || bounds.bottom() > panel.bottom() {
        view.simulate_event(gpui::ScrollEvent {
            position: panel.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), panel.center().y - bounds.center().y)),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    }
    let visible = view.debug_bounds(target).unwrap();
    assert!(
        panel.contains(&visible.center()),
        "{target} is outside the inspector"
    );
}

fn click_exam_control(view: &mut VisualTestContext, id: &'static str) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    let at = view.debug_bounds(id).unwrap().center();
    view.simulate_click(at, Modifiers::default());
}

fn exercise_word_input(cx: &mut TestAppContext, width: f32, height: f32, dark: bool) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut handle = None;
    let window = cx.open_window(size(px(width), px(height)), |w, cx| {
        let e = cx.new(|cx| {
            Editor::new(
                vec![],
                Preferences {
                    follow_system: false,
                    dark,
                    ..Default::default()
                },
                w,
                cx,
            )
        });
        e.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx)
        });
        handle = Some(e.clone());
        Root::new(e, w, cx)
    });
    let e = handle.unwrap();
    let mut v = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| v.update(|w, cx| w.draw(cx).clear(cx));
    let dispatch = |v: &mut VisualTestContext, cmd| {
        v.update(|w, cx| e.update(cx, |editor, cx| editor.dispatch(cmd, w, cx)))
    };
    draw(&mut v);
    assert!(v.debug_bounds("word-paper").is_some());
    for target in ["word-pages", "word-inspector", "word-save", "zoom"] {
        let bounds = v
            .debug_bounds(target)
            .unwrap_or_else(|| panic!("missing {target} at {width} × {height}"));
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(width) && bounds.bottom() <= px(height),
            "{target} outside {width} × {height}"
        );
    }
    v.simulate_input("Résumé Ω 42");
    draw(&mut v);
    let id = v.update(|_, cx| {
        let editor = e.read(cx);
        let t = editor.word().unwrap();
        assert_eq!(t.session().doc.plain_text(StoryRef::Body), "Résumé Ω 42");
        assert!(t.session().dirty);
        editor.active_word().unwrap()
    });
    dispatch(&mut v, Command::SelectAll);
    dispatch(&mut v, Command::Word(Action::Run("format.bold")));
    draw(&mut v);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx).word().unwrap().session().doc.body[0]
                .as_para()
                .unwrap()
                .runs[0]
                .props
                .bold,
            Some(true)
        )
    });
    dispatch(&mut v, Command::Undo);
    dispatch(&mut v, Command::Redo);
    dispatch(&mut v, Command::New(FileFormat::Pdf));
    dispatch(&mut v, Command::Accept);
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.doc().is_some() && editor.word().is_none());
    });
    dispatch(&mut v, Command::Word(Action::Switch(id)));
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert_eq!(editor.workspace.primary.session.docs().len(), 1);
        assert_eq!(
            editor.word().unwrap().session().selected_text(),
            "Résumé Ω 42"
        );
    });
    // A PDF-only command must leave the document behind the active Word tab alone.
    v.dispatch_action(crate::Organize);
    draw(&mut v);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(!editor.grid() && editor.dialog.is_none());
        assert_eq!(editor.active_word(), Some(id));
        assert_eq!(
            editor.word().unwrap().session().selected_text(),
            "Résumé Ω 42"
        );
    });
    // Use the actual painted paper and real pointer events at 75% and 150%.
    for scale in [1.0, 2.0] {
        dispatch(&mut v, Command::Actual);
        draw(&mut v);
        dispatch(&mut v, Command::Zoom(scale * 0.75));
        draw(&mut v);
        let origin = v.debug_bounds("word-paper").unwrap().origin;
        let (start, end) = v.update(|_, cx| {
            e.update(cx, |editor, _| {
                let session = editor
                    .workspace
                    .secondary
                    .test_tab_mut(id)
                    .unwrap()
                    .session_mut();
                let layout = session.layout();
                let at = |pos| {
                    let k = layout.caret_on(pos, 0).unwrap();
                    origin + point(px(k.x * scale), px((k.top + k.height * 0.5) * scale))
                };
                (at(&session.sel.drag.start), at(&session.sel.drag.end))
            })
        });
        assert_ne!(start, end);
        for position in [start, end] {
            assert!(
                position.x >= px(0.)
                    && position.x < px(width)
                    && position.y >= px(0.)
                    && position.y < px(height),
                "selection outside {width} × {height} at {scale} ({position:?})"
            );
        }
        v.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        v.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        draw(&mut v);
        v.update(|_, cx| {
            assert_eq!(
                e.read(cx).word().unwrap().session().selected_text(),
                "Résumé Ω 42"
            )
        });
    }
    for action in ["copy", "cut", "paste"] {
        dispatch(&mut v, Command::Word(Action::Clipboard(action)));
        draw(&mut v);
        let expected = if action == "cut" {
            ""
        } else {
            "Résumé Ω 42"
        };
        v.update(|_, cx| {
            assert_eq!(
                e.read(cx)
                    .word()
                    .unwrap()
                    .session()
                    .doc
                    .plain_text(StoryRef::Body)
                    .trim_end(),
                expected
            )
        });
    }
    dispatch(&mut v, Command::SelectAll);
    draw(&mut v);
    // Send the same UTF-16 callbacks used by the platform text service through
    // the tab-scoped input client, including updates to an active composition.
    let mut client = v.update(|w, cx| Editor::test_word_input(e.clone(), w, cx));
    client.replace_and_mark_text_in_range(None, "に", Some(1..1));
    assert_eq!(client.marked_text_range(), Some(0..1));
    client.replace_and_mark_text_in_range(Some(0..1), "日本", Some(2..2));
    draw(&mut v);
    assert_eq!(client.selected_text_range(false).unwrap().range, 2..2);
    assert_eq!(
        client.text_for_range(0..2, &mut None).as_deref(),
        Some("日本")
    );
    let caret = client.bounds_for_range(0..0).unwrap();
    let paper = v.debug_bounds("word-paper").unwrap();
    assert!(paper.contains(&caret.center()));
    assert!(
        caret.origin.x < paper.left() + px(155.),
        "IME candidate anchor must use the start of the selection: {caret:?}"
    );
    v.simulate_keystrokes("escape");
    draw(&mut v);
    assert_eq!(client.marked_text_range(), None);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx).word().unwrap().session().selected_text(),
            "Résumé Ω 42"
        )
    });
    client.replace_and_mark_text_in_range(None, "に", Some(1..1));
    client.replace_text_in_range(None, "日本語");
    assert_eq!(client.marked_text_range(), None);
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .plain_text(StoryRef::Body)
                .trim_end(),
            "日本語"
        )
    });
    v.dispatch_action(crate::PreviousTab);
    draw(&mut v);
    client.replace_text_in_range(None, "late input");
    v.dispatch_action(crate::NextTab);
    draw(&mut v);
    client.replace_text_in_range(None, "late input");
    v.update(|_, cx| {
        assert_eq!(
            e.read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .plain_text(StoryRef::Body)
                .trim_end(),
            "日本語"
        )
    });
    dispatch(&mut v, Command::Quit);
    draw(&mut v);
    v.update(|_, cx| {
        assert!(matches!(
            e.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::Close(crate::ClosePlan::Quit))
        ))
    });
    dispatch(&mut v, Command::Dismiss);
    dispatch(&mut v, Command::Word(Action::Close(id)));
    dispatch(&mut v, Command::Discard);
    v.update(|_, cx| {
        let editor = e.read(cx);
        assert!(editor.workspace.secondary.is_empty() && editor.doc().is_some());
    });
}

fn three_page_doc(
    cx: &mut TestAppContext,
    zoom: crate::reading::DefaultZoom,
) -> (gpui::Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.zoom = zoom;
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let e = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        e.update(cx, |e, cx| {
            let mut session = skaf_docs::Session::new(skaf_docs::doc::Document::new());
            for text in ["First", "Second", "Third"] {
                if text != "First" {
                    session
                        .run("insert.pageBreak", &serde_json::json!({}))
                        .unwrap();
                }
                session
                    .run("text.insert", &serde_json::json!({"text": text}))
                    .unwrap();
            }
            e.add_word(Default::default(), session.doc, w, cx);
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Tools)),
                w,
                cx,
            );
        });
        editor = Some(e.clone());
        Root::new(e, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

#[gpui::test]
fn word_properties_and_tools_share_the_inspector(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(1200.), px(900.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.reading.show_tools = true;
        let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx);
        });
        Root::new(editor, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| view.update(|w, cx| w.draw(cx).clear(cx));
    let switch = |view: &mut VisualTestContext| {
        let button = view.debug_bounds("word-panel-catalog-switch").unwrap();
        view.simulate_click(button.center(), Modifiers::default());
        draw(view);
    };
    draw(&mut view);
    assert!(view.debug_bounds("word-format-character").is_some());
    assert!(view.debug_bounds("word-format-paragraph").is_some());
    switch(&mut view);
    assert!(view.debug_bounds("word-tools-write").is_some());
    assert!(view.debug_bounds("word-format-character").is_none());
    switch(&mut view);
    assert!(view.debug_bounds("word-tools-write").is_none());
    assert!(view.debug_bounds("word-format-character").is_some());
}

#[gpui::test]
fn word_properties_pickers_wrap_to_fit_the_inspector(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_resize(size(px(1200.), px(1100.)));
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Format)),
                w,
                cx,
            );
        });
    });

    for (width, stacked) in [(288., false), (224., true), (288., false)] {
        view.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                editor.prefs.panel_widths.inspector = Some(width);
                cx.notify();
            });
        });
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));

        for (first, second) in [
            ("word-format-color-picker", "word-format-highlight-picker"),
            ("word-format-shading-corner", "word-format-borders-corner"),
        ] {
            let first = view.debug_bounds(first).unwrap();
            let second = view.debug_bounds(second).unwrap();
            if stacked {
                assert!(first.bottom() < second.top());
                assert_eq!(first.left(), second.left());
                assert_eq!(first.right(), second.right());
            } else {
                assert_eq!(first.top(), second.top());
                assert!(first.right() < second.left());
            }
        }
    }
}

#[gpui::test]
fn word_properties_tabs_and_unified_controls_work(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let click = |view: &mut VisualTestContext, id: &'static str| {
        draw(view);
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        view.simulate_click(bounds.center(), Modifiers::default());
        draw(view);
    };
    view.simulate_resize(size(px(1200.), px(900.)));
    draw(&mut view);
    click(&mut view, "word-panel-format");

    let style = view.debug_bounds("word-format-open-styles").unwrap();
    let clear = view.debug_bounds("word-format-clear").unwrap();
    let character = view.debug_bounds("word-format-character").unwrap();
    assert_eq!(style.top(), clear.top());
    assert!(style.right() < clear.left());
    assert!(style.bottom() < character.top());

    // Text color and highlight live inside Character.
    assert!(view.debug_bounds("word-format-color-picker").is_some());
    assert!(view.debug_bounds("word-format-highlight-picker").is_some());
    click(&mut view, "word-format-character");
    assert!(view.debug_bounds("word-format-color-picker").is_none());
    assert!(view.debug_bounds("word-format-highlight-picker").is_none());
    click(&mut view, "word-format-character");

    // Paragraph hosts Lists, Indent, and LTR/RTL toggles.
    click(&mut view, "word-format-rtl");
    click(&mut view, "word-format-bullets");
    click(&mut view, "word-format-indent");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let resolved = doc
            .styles
            .resolve_para(&doc.body[0].as_para().unwrap().props);
        assert!(resolved.bidi);
        assert!(resolved.numbering.is_some());
        assert_eq!(resolved.numbering.unwrap().level(), 1);
    });
    click(&mut view, "word-format-outdent");
    click(&mut view, "word-format-ltr");

    // Properties only shows the Format section (no Format | Page tabs).
    assert!(view.debug_bounds("word-properties-tabs").is_none());
    assert!(view.debug_bounds("word-properties-tab-page").is_none());

    // Page Setup remains its own dedicated panel with a back button.
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Layout)),
                w,
                cx,
            );
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-layout-landscape").is_some());
    assert!(view.debug_bounds("word-panel-back").is_some());
    assert!(view.debug_bounds("word-format-character").is_none());
}

fn proofing_test_lock() -> std::sync::MutexGuard<'static, ()> {
    // The cross-window dictionary test changes the same generation used by
    // each test's in-flight proofing requests.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn open_proofing_test(
    cx: &mut TestAppContext,
    paragraphs: &[&str],
) -> (Entity<Editor>, VisualTestContext) {
    open_proofing_test_with_spelling(cx, paragraphs, false)
}

fn open_proofing_test_with_spelling(
    cx: &mut TestAppContext,
    paragraphs: &[&str],
    check_spelling: bool,
) -> (Entity<Editor>, VisualTestContext) {
    use skaf_docs::doc::{Document, Paragraph, para_block};

    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1300.), px(900.)), |w, cx| {
        let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity.update(cx, |editor, cx| {
            let mut doc = Document::new();
            doc.body = paragraphs
                .iter()
                .map(|text| para_block(Paragraph::with_text(text, Default::default())))
                .collect();
            editor.add_word(Default::default(), doc, w, cx);
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run(
                    "file.options",
                    &serde_json::json!({"checkSpelling": check_spelling}),
                )
                .unwrap();
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    (
        editor.unwrap(),
        VisualTestContext::from_window(window.into(), cx),
    )
}

fn draw_proofing_test(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn click_proofing_test(view: &mut VisualTestContext, id: &'static str) {
    let position = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    view.simulate_click(position, Modifiers::default());
    draw_proofing_test(view);
}

fn proofing_panel(view: &mut VisualTestContext, editor: &Entity<Editor>, action: Action) {
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Word(action), w, cx)));
    draw_proofing_test(view);
}

fn select_menu_item_by_label(
    view: &mut VisualTestContext,
    label: &str,
) -> gpui::Bounds<gpui::Pixels> {
    view.simulate_accessibility_activation();
    for _ in 0..40 {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let tree = view.update(|w, _| w.debug_a11y_tree_json()).unwrap();
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        if tree["nodes"].as_object().unwrap().values().any(|node| {
            let aria = &node["aria"];
            aria["role"] == "MenuItem" && aria["label"] == label && aria["selected"] == true
        }) {
            return view.debug_bounds("menu-highlight").unwrap();
        }
        view.simulate_keystrokes("down");
    }
    panic!("Could not select the {label} menu item");
}
