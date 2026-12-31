use super::*;
use crate::word::DocsPanel;
use skaf_docs::doc::Align;

#[gpui::test]
fn tools_disclosure_and_page_number_placement(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_resize(size(px(926.), px(864.)));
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
    reveal_in_inspector(&mut view, "word-number-template-x-of-y");
    click(&mut view, "word-number-template-x-of-y");
    reveal_in_inspector(&mut view, "word-number-bottom-right");
    click(&mut view, "word-number-bottom-right");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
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
fn page_numbers_panel_templates_numbering_and_remove(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_resize(size(px(960.), px(900.)));
    draw(&mut view);
    click(&mut view, "word-panel-numbers");

    assert!(view.debug_bounds("word-number-custom-input").is_none());

    // 1. Built-in dashed template inserts `- 1 -` into footer.
    click(&mut view, "word-number-template-dashed");
    click(&mut view, "word-number-bottom-center");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let id = doc.sections()[0].1.footers.default.unwrap();
        let para = doc.story(StoryRef::part(id)).unwrap()[0].as_para().unwrap();
        assert_eq!(para.text, "- \u{fffc} -");
        assert_eq!(para.props.align, Some(Align::Center));
    });

    // 2. Custom template reveals input, inserts into header, and works at cursor.
    click(&mut view, "word-number-template-custom");
    assert!(view.debug_bounds("word-number-custom-input").is_some());
    assert!(view.debug_bounds("word-number-template-dashed").is_none());
    click(&mut view, "word-number-top-right");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(doc.sections()[0].1.footers.default.is_none());
        let id = doc.sections()[0].1.headers.default.unwrap();
        let para = doc.story(StoryRef::part(id)).unwrap()[0].as_para().unwrap();
        assert_eq!(para.text, "Page \u{fffc} / \u{fffc}");
        assert_eq!(para.props.align, Some(Align::Right));
        assert_eq!(para.objects.len(), 2);
    });
    reveal_in_inspector(&mut view, "word-number-insert-cursor");
    click(&mut view, "word-number-insert-cursor");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let para = doc.story(StoryRef::Body).unwrap()[0].as_para().unwrap();
        assert_eq!(para.text, "Page \u{fffc} / \u{fffc}");
        assert_eq!(para.objects.len(), 2);
    });

    // 3. Numbering controls update start number and first-page visibility.
    reveal_in_inspector(&mut view, "word-number-start-custom");
    click(&mut view, "word-number-start-custom");
    reveal_in_inspector(&mut view, "word-number-start-input");
    click(&mut view, "word-number-start-input");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("5");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert_eq!(doc.sections()[0].1.page_num_start, Some(5));
    });
    reveal_in_inspector(&mut view, "word-number-start-continue");
    click(&mut view, "word-number-start-continue");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert_eq!(doc.sections()[0].1.page_num_start, None);
    });
    reveal_in_inspector(&mut view, "word-number-show-first");
    click(&mut view, "word-number-show-first");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(doc.sections()[0].1.title_page);
    });

    // 4. Remove page numbers clears both header and footer page numbers.
    reveal_in_inspector(&mut view, "word-number-remove");
    click(&mut view, "word-number-remove");
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let sec = doc.sections()[0].1;
        assert!(sec.headers.default.is_none());
        assert!(sec.footers.default.is_none());
    });
}

#[gpui::test]
fn header_options_and_return_to_body(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-panel-header");
    assert!(view.debug_bounds("word-tool-Remove header").is_none());
    assert!(view.debug_bounds("word-tool-Remove footer").is_none());
    assert!(
        view.debug_bounds("word-tool-Close header and footer")
            .is_none()
    );
    click(&mut view, "word-header-first");
    click(&mut view, "word-header-even");
    click(&mut view, "word-tool-Edit header");
    assert!(view.debug_bounds("word-tool-Remove header").is_some());
    assert!(view.debug_bounds("word-tool-Remove footer").is_none());
    assert!(
        view.debug_bounds("word-tool-Close header and footer")
            .is_some()
    );
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(session.doc.settings.even_odd_headers);
        assert!(session.doc.sections()[0].1.title_page);
        assert!(session.in_header_footer());
    });
    click(&mut view, "word-tool-Close header and footer");
    assert!(
        view.debug_bounds("word-tool-Close header and footer")
            .is_none()
    );
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().sel.drag.end.story,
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
    view.simulate_input("missing");
    view.simulate_keystrokes("cmd-a");
    view.simulate_input("camp");
    view.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    draw(&mut view);
    let count = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            assert_eq!(session.doc.plain_text(StoryRef::Body), "Camp camp camper");
            session.find.results.len()
        })
    };
    assert_eq!(count(&mut view), 3);
    click(&mut view, "word-find-case");
    assert_eq!(count(&mut view), 2);
    click(&mut view, "word-find-whole");
    assert_eq!(count(&mut view), 1);
    view.simulate_keystrokes("cmd-a backspace");
    draw(&mut view);
    assert_eq!(count(&mut view), 0);
}

#[gpui::test]
fn find_and_replace_advances_and_undoes_replace_all(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| crate::menus::install(cx, Default::default()));
    view.simulate_input("Café café café");
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-alt-f"
    } else {
        "ctrl-h"
    });
    draw(&mut view);
    assert!(view.debug_bounds("word-replacement-field").is_some());
    click(&mut view, "word-hide-replace");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Run("edit.findReplace")), w, cx);
        });
    });
    view.simulate_resize(size(px(700.), px(800.)));
    draw(&mut view);
    assert!(view.debug_bounds("bottom-panels").is_none());
    click(&mut view, "find-field");
    view.simulate_input("café");
    view.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    draw(&mut view);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.doc.plain_text(StoryRef::Body), "Café café café");
        assert_eq!(session.find.query, "café");
        assert_eq!(session.find.results.len(), 3);
    });
    click(&mut view, "word-replacement-field");
    view.simulate_input("^&");
    click(&mut view, "word-find-result-1");
    click(&mut view, "word-replace-match");

    let text = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session()
                .doc
                .plain_text(StoryRef::Body)
        })
    };
    assert_eq!(text(&mut view), "Café ^& café");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.find.results.len(), 2);
        assert_eq!(session.find.current, 1);
        assert_eq!(session.sel.ordered(), session.find.results[1]);
    });

    click(&mut view, "word-replace-all");
    assert_eq!(text(&mut view), "^& ^& ^&");
    view.dispatch_action(Undo);
    draw(&mut view);
    assert_eq!(text(&mut view), "Café ^& café");

    click(&mut view, "word-replacement-field");
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a backspace"
    } else {
        "ctrl-a backspace"
    });
    draw(&mut view);
    click(&mut view, "word-replace-all");
    assert_eq!(text(&mut view), " ^& ");
}

#[gpui::test]
fn find_result_jumps_to_its_match_on_another_page(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_input("First café");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Run("insert.pageBreak")), w, cx);
        });
    });
    view.simulate_input("Second café");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Find)), w, cx);
        });
    });
    draw(&mut view);
    view.simulate_input("cfaé");
    view.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    draw(&mut view);

    assert!(view.debug_bounds("word-find-result-0").is_none());
    click(&mut view, "word-find-fuzzy");
    assert!(view.debug_bounds("word-find-result-0").is_some());

    click(&mut view, "word-show-replace");
    assert!(view.debug_bounds("word-replacement-field").is_some());
    assert!(view.debug_bounds("word-find-fuzzy").is_none());
    assert!(view.debug_bounds("word-find-result-0").is_none());
    click(&mut view, "word-hide-replace");
    assert!(view.debug_bounds("word-replacement-field").is_none());

    for (row, index) in [("word-find-result-0", 0), ("word-find-result-1", 1)] {
        click(&mut view, row);
        view.update(|_, cx| {
            let tab = editor.read(cx).word().unwrap();
            assert_eq!(tab.viewport().view.page, index);
            assert_eq!(tab.session().find.current, index);
            assert_eq!(
                tab.session().sel.ordered(),
                tab.session().find.results[index]
            );
        });
    }
}

#[gpui::test]
fn double_click_edits_page_regions_and_remove_keeps_the_other_region(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .viewport_mut()
                .set_zoom(crate::Zoom::Fit);
            cx.notify();
        });
    });
    draw(&mut view);
    let story = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.read(cx).word().unwrap().session().story())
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
    assert!(view.debug_bounds("word-tool-Remove header").is_none());
    assert!(view.debug_bounds("word-tool-Remove footer").is_some());
    assert_eq!(story(&mut view), StoryRef::Body);
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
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
                .session()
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
        let session = editor.read(cx).word().unwrap().session();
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
            editor.read(cx).word().unwrap().session().story(),
            StoryRef::Body
        );
    });
}
