use super::*;
use crate::word::DocsPanel;
use serde_json::json;

#[gpui::test]
fn page_setup_preserves_orientation_and_edits_measured_margins(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .word_mut()
                .unwrap()
                .session
                .run("file.options", &json!({"units":"centimeters"}))
                .unwrap();
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Layout)), w, cx);
        });
    });
    let section = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session.doc;
            doc.sections()[0].1.clone()
        })
    };
    for width in [1300., 926., 390.] {
        view.simulate_resize(size(px(width), px(740.)));
        draw(&mut view);
        let panel = view.debug_bounds("word-inspector-scroll").unwrap();
        let top = view.debug_bounds("word-layout-margin-top").unwrap();
        let bottom = view.debug_bounds("word-layout-margin-bottom").unwrap();
        let left = view.debug_bounds("word-layout-margin-left").unwrap();
        let right = view.debug_bounds("word-layout-margin-right").unwrap();
        assert_eq!(top.left(), left.left());
        assert_eq!(bottom.left(), right.left());
        assert!(
            panel.left() <= top.left()
                && top.right() < bottom.left()
                && bottom.right() <= panel.right()
        );
        assert!(top.bottom() < left.top());
        assert!(
            view.debug_bounds("word-layout-background")
                .unwrap()
                .bottom()
                <= panel.bottom()
        );
    }
    assert!(view.debug_bounds("word-layout-page-borders").is_none());
    click(&mut view, "word-layout-landscape");
    let preview = view.debug_bounds("word-layout-paper-preview").unwrap();
    assert!(preview.size.width > preview.size.height);
    choose_page_option(
        &mut view,
        "word-layout-size",
        "down down down down down down enter",
    );
    let page = section(&mut view);
    assert!(page.landscape && page.page_w > page.page_h);
    assert_eq!(skaf_docs::paper_name(page.page_w, page.page_h), Some("A5"));
    choose_page_option(&mut view, "word-layout-margin-preset", "down down enter");
    assert_eq!(section(&mut view).margin_left, 36.);
    for (side, text) in [
        ("word-layout-margin-top", "2.54"),
        ("word-layout-margin-right", "0.75 in"),
    ] {
        click(&mut view, side);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(text);
        view.simulate_keystrokes("enter");
        draw(&mut view);
    }
    assert!((section(&mut view).margin_top - 72.).abs() < 0.01);
    assert_eq!(section(&mut view).margin_right, 54.);
    click(&mut view, "word-layout-margin-top-increase");
    assert!((section(&mut view).margin_top - 72. - 72. / 25.4).abs() < 0.01);
    click(&mut view, "word-layout-margin-bottom");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("50 in");
    draw(&mut view);
    assert!(view.debug_bounds("word-layout-margin-error").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(section(&mut view).margin_bottom, 36.);
    click(&mut view, "word-layout-margins");
    assert!(view.debug_bounds("word-layout-margin-top").is_none());
    click(&mut view, "word-layout-margins");
    assert!(view.debug_bounds("word-layout-margin-top").is_some());
    click(&mut view, "word-layout-portrait");
    assert!(!section(&mut view).landscape);
    view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Undo, w, cx)));
    assert!(section(&mut view).landscape);
}

fn choose_page_option(view: &mut VisualTestContext, id: &'static str, keys: &str) {
    click(view, id);
    assert!(view.debug_bounds("menu-panel").is_some());
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    draw(view);
    view.simulate_keystrokes(keys);
    draw(view);
}

#[gpui::test]
fn page_setup_long_bond_and_custom_dimensions_are_undoable(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Layout)), w, cx);
        })
    });
    draw(&mut view);
    let size = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let section = &editor.read(cx).word().unwrap().session.doc.last_section;
            (section.page_w, section.page_h, section.landscape)
        })
    };
    let reopened_size = |view: &mut VisualTestContext| {
        let doc = view.update(|_, cx| editor.read(cx).word().unwrap().session.doc.clone());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sizes.docx");
        Storage::default().save(&file, &doc, true).unwrap();
        let (_, saved) = Storage::open(&file, std::fs::read(&file).unwrap()).unwrap();
        let section = saved.last_section;
        (section.page_w, section.page_h, section.landscape)
    };
    choose_page_option(&mut view, "word-layout-size", "down down enter");
    assert_eq!(size(&mut view), (612., 936., false));
    assert_eq!(reopened_size(&mut view), (612., 936., false));
    choose_page_option(
        &mut view,
        "word-layout-size",
        "down down down down down down down enter",
    );
    let type_size = |view: &mut VisualTestContext, id, text: &str| {
        click(view, id);
        view.simulate_keystrokes("cmd-a");
        view.simulate_input(text);
        draw(view);
    };
    type_size(&mut view, "word-layout-width", "40 in");
    assert!(view.debug_bounds("word-layout-size-error").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(size(&mut view), (612., 936., false));
    type_size(&mut view, "word-layout-width", "12 in");
    type_size(&mut view, "word-layout-height", "7.5 in");
    assert!(view.debug_bounds("word-layout-size-error").is_none());
    assert_eq!(size(&mut view), (612., 936., false));
    click(&mut view, "word-layout-size-apply");
    assert_eq!(size(&mut view), (864., 540., true));
    assert_eq!(reopened_size(&mut view), (864., 540., true));
    assert!(view.debug_bounds("word-layout-width").is_none());
    view.update(|w, cx| editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, w, cx)));
    assert_eq!(size(&mut view), (612., 936., false));
}

#[gpui::test]
fn page_setup_scope_and_mirrored_preview(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let session = &mut editor.word_mut().unwrap().session;
            session
                .run("layout.break", &json!({"kind":"nextPage"}))
                .unwrap();
            session.run("layout.margins", &json!({"left":90})).unwrap();
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Layout)), w, cx);
        })
    });
    draw(&mut view);
    choose_page_option(&mut view, "word-layout-scope", "down down enter");
    click(&mut view, "word-layout-landscape");
    view.update(|_, cx| {
        let sections = editor.read(cx).word().unwrap().session.doc.sections();
        assert_eq!(sections.len(), 2);
        assert!(sections.iter().all(|(_, s)| s.landscape));
    });
    click(&mut view, "word-layout-mirror");
    assert!(view.debug_bounds("word-layout-paper-even").is_some());
    choose_page_option(&mut view, "word-layout-margin-preset", "down down enter");
    assert!(view.debug_bounds("word-layout-paper-even").is_some());
}
