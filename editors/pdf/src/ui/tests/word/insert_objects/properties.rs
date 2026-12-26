use super::*;
use crate::word::DocsPanel;
use skaf_docs::doc::Align;

#[gpui::test]
fn tools_disclosure_and_page_number_placement(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_resize(size(px(926.), px(800.)));
    draw(&mut view);
    let gap_before_layout = |view: &mut VisualTestContext, last_row| {
        view.debug_bounds("word-tools-layout").unwrap().top()
            - view.debug_bounds(last_row).unwrap().bottom()
    };
    assert_eq!(
        gap_before_layout(&mut view, "word-tools-check-box"),
        px(16.)
    );
    click(&mut view, "word-tools-insert");
    assert!(view.debug_bounds("word-panel-chart").is_none());
    assert_eq!(gap_before_layout(&mut view, "word-tools-insert"), px(16.));
    click(&mut view, "word-panel-numbers");
    click(&mut view, "word-number-format-1");
    click(&mut view, "word-number-bottom-right");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session.doc;
        let id = doc.sections()[0].1.footers.default.unwrap();
        let footer = doc.story(StoryRef::part(id)).unwrap();
        let number = footer.last().unwrap().as_para().unwrap();
        assert_eq!(number.props.align, Some(Align::Right));
        assert_eq!(number.objects.len(), 2);
    });
    click(&mut view, "word-panel-back");
    assert!(view.debug_bounds("word-panel-chart").is_none());
    click(&mut view, "word-tools-insert");
    assert!(view.debug_bounds("word-panel-chart").is_some());
}

#[gpui::test]
fn header_options_and_return_to_body(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-panel-header");
    click(&mut view, "word-header-first");
    click(&mut view, "word-header-even");
    click(&mut view, "word-tool-Edit header");
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert!(session.doc.settings.even_odd_headers);
        assert!(session.doc.sections()[0].1.title_page);
        assert!(session.in_header_footer());
    });
    click(&mut view, "word-tool-Close header and footer");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session.sel.drag.end.story,
            StoryRef::Body
        )
    });
}

#[gpui::test]
fn find_options_update_matches_without_editing_text(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_input("Camp camp camper");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Find)), w, cx);
        })
    });
    draw(&mut view);
    view.simulate_input("camp");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    let count = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = &editor.read(cx).word().unwrap().session;
            assert_eq!(session.doc.plain_text(StoryRef::Body), "Camp camp camper");
            session.find.results.len()
        })
    };
    assert_eq!(count(&mut view), 3);
    click(&mut view, "word-find-case");
    assert_eq!(count(&mut view), 2);
    click(&mut view, "word-find-whole");
    assert_eq!(count(&mut view), 1);
}

#[gpui::test]
fn double_click_edits_page_regions_and_remove_keeps_the_other_region(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.word_mut().unwrap().set_zoom(crate::Zoom::Fit);
            cx.notify();
        });
    });
    draw(&mut view);
    let story = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.read(cx).word().unwrap().session.story())
    };
    let margin = |view: &mut VisualTestContext, header: bool| {
        let paper = view.debug_bounds("word-paper").unwrap();
        let inset = paper.size.height * 0.045;
        point(
            paper.center().x,
            if header {
                paper.top() + inset
            } else {
                paper.bottom() - inset
            },
        )
    };
    let top = margin(&mut view, true);
    view.simulate_click(top, Modifiers::default());
    draw(&mut view);
    assert_eq!(story(&mut view), StoryRef::Body);
    double_click(&mut view, top);
    let header = story(&mut view);
    assert_ne!(header, StoryRef::Body);
    assert!(view.debug_bounds("word-tool-Edit header").is_some());
    view.simulate_input("Title");
    draw(&mut view);
    let bottom = margin(&mut view, false);
    view.simulate_click(bottom, Modifiers::default());
    draw(&mut view);
    double_click(&mut view, bottom);
    let footer = story(&mut view);
    assert_ne!(footer, header);
    assert_ne!(footer, StoryRef::Body);
    view.simulate_input("Page end");
    draw(&mut view);
    let body = view.debug_bounds("word-paper").unwrap().center();
    double_click(&mut view, body);
    assert_eq!(story(&mut view), StoryRef::Body);
    let top = margin(&mut view, true);
    double_click(&mut view, top);
    assert_eq!(story(&mut view), header);
    click(&mut view, "word-tool-Remove header");
    assert_eq!(story(&mut view), StoryRef::Body);
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session.doc;
        assert_eq!(doc.last_section.headers.default, None);
        assert_eq!(
            doc.last_section.footers.default.map(StoryRef::part),
            Some(footer)
        );
        assert_eq!(doc.plain_text(footer), "Page end");
    });
    click(&mut view, "word-tool-Remove footer");
    view.update(|_, cx| {
        assert!(
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .last_section
                .footers
                .default
                .is_none()
        )
    });
    click(&mut view, "word-undo");
    let bottom = margin(&mut view, false);
    double_click(&mut view, bottom);
    assert_eq!(story(&mut view), footer);
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(story(&mut view), StoryRef::Body);
}

#[gpui::test]
fn double_click_uses_the_clicked_page_variant_and_preserves_word_selection(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    draw(&mut view);
    click(&mut view, "word-panel-header");
    click(&mut view, "word-header-even");
    click(&mut view, "word-page-1");
    let paper = view.debug_bounds("word-paper").unwrap();
    let margin = point(paper.center().x, paper.top() + paper.size.height * 0.045);
    double_click(&mut view, margin);
    view.simulate_input("Even");
    draw(&mut view);
    let caret = view.debug_bounds("word-caret").unwrap().center();
    double_click(&mut view, caret - point(px(5.), px(0.)));
    view.update(|_, cx| {
        let session = &editor.read(cx).word().unwrap().session;
        assert_eq!(session.page_hint, 1);
        assert_eq!(session.doc.last_section.headers.default, None);
        assert_eq!(
            session.doc.last_section.headers.even.map(StoryRef::part),
            Some(session.story())
        );
        assert_eq!(session.selected_text(), "Even");
    });
    click(&mut view, "word-header-edit");
    click(&mut view, "word-tool-Close header and footer");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session.story(),
            StoryRef::Body
        );
    });
}
