use super::*;
use crate::word::DocsPanel;

#[gpui::test]
fn layout_groups_page_background_tools_and_watermarks_are_undoable(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_input("Keep the document text");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Layout)), w, cx);
        });
    });
    draw(&mut view);
    click(&mut view, "word-layout-background");
    assert!(view.debug_bounds("word-layout-page-color").is_some());
    assert!(view.debug_bounds("word-layout-page-borders").is_some());

    click(&mut view, "word-layout-watermark");
    click(&mut view, "word-watermark-preset-1");
    let text = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            assert_eq!(
                session.doc.plain_text(StoryRef::Body),
                "Keep the document text"
            );
            session
                .doc
                .settings
                .watermark
                .as_ref()
                .map(|w| w.typography.text.clone())
        })
    };
    assert_eq!(text(&mut view).as_deref(), Some("DRAFT"));

    click(&mut view, "word-watermark-text");
    view.dispatch_action(SelectAll);
    view.simulate_input("Internal use only");
    draw(&mut view);
    click(&mut view, "word-watermark-horizontal");
    click(&mut view, "word-watermark-apply");
    assert_eq!(text(&mut view).as_deref(), Some("Internal use only"));

    click(&mut view, "word-watermark-remove");
    assert!(text(&mut view).is_none());
    click(&mut view, "word-undo");
    assert_eq!(text(&mut view).as_deref(), Some("Internal use only"));

    click(&mut view, "word-panel-back");
    assert!(view.debug_bounds("word-layout-watermark").is_some());
}

#[gpui::test]
fn custom_picture_watermark_transparency_is_editable_and_undoable(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/skaf.png");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run(
                    "watermark.picture",
                    &serde_json::json!({"path":path,"washout":false}),
                )
                .unwrap();
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Layout)), w, cx);
        })
    });
    draw(&mut view);
    click(&mut view, "word-layout-background");
    click(&mut view, "word-layout-watermark");
    click(&mut view, "word-watermark-picture-transparency");
    view.dispatch_action(SelectAll);
    view.simulate_input("43.25");
    draw(&mut view);
    click(&mut view, "word-watermark-apply");
    let transparency = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session().doc;
            skaf_docs::watermark::picture_options(doc)
                .unwrap()
                .transparency
        })
    };
    assert_eq!(transparency(&mut view), 43.25);
    click(&mut view, "word-undo");
    assert_eq!(transparency(&mut view), 0.);
}

#[gpui::test]
fn compact_watermark_tabs_preserve_drafts_and_validate_before_apply(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Watermark)), w, cx);
        })
    });
    draw(&mut view);
    let footer = view.debug_bounds("word-watermark-apply").unwrap();
    click(&mut view, "word-watermark-text");
    view.dispatch_action(SelectAll);
    view.simulate_input("Review copy");
    draw(&mut view);
    click(&mut view, "word-watermark-character");
    assert!(view.debug_bounds("word-watermark-text").is_none());
    assert_eq!(view.debug_bounds("word-watermark-apply"), Some(footer));
    click(&mut view, "word-watermark-tab-picture");
    assert!(view.debug_bounds("word-watermark-scale").is_some());
    assert!(view.debug_bounds("word-watermark-color").is_none());
    click(&mut view, "word-watermark-tab-text");
    click(&mut view, "word-watermark-character");
    click(&mut view, "word-watermark-color");
    view.dispatch_action(SelectAll);
    view.simulate_input("oops");
    draw(&mut view);
    assert!(view.debug_bounds("word-watermark-error").is_some());
    click(&mut view, "word-watermark-apply");
    click(&mut view, "word-watermark-swatch");
    click(&mut view, "word-watermark-color-Blue");
    assert!(view.debug_bounds("word-watermark-error").is_none());
    click(&mut view, "word-watermark-font-list");
    view.simulate_input("grgia");
    draw(&mut view);
    click(&mut view, "word-font-option-0");
    assert!(view.debug_bounds("word-font-list").is_none());
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .settings
                .watermark
                .is_none()
        )
    });
    click(&mut view, "word-watermark-apply");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let watermark = doc.settings.watermark.as_ref().unwrap();
        assert_eq!(watermark.typography.text, "Review copy");
        assert_eq!(watermark.typography.font, "Georgia");
        assert_eq!(watermark.ink.color, skaf_docs::doc::props::Rgb(37, 99, 206));
    });
}
