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
        let s = &editor.read(cx).word().unwrap().session;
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
    view.simulate_keystrokes("up up up up enter");
    view.run_until_parked();
    assert_eq!(
        marker(&editor, &mut view),
        Some((NumFormat::Decimal, "%1.%2.".into()))
    );
    click(&mut view, "word-more");
    view.simulate_keystrokes("up up up up up enter");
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
        let doc = &editor.read(cx).word().unwrap().session.doc;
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
        let doc = &editor.read(cx).word().unwrap().session.doc;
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
