use super::*;
use skaf_docs::{
    Selection,
    doc::{
        Pos,
        para::{InlineObject, OBJ},
    },
};

fn draw(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

#[track_caller]
fn click(view: &mut VisualTestContext, selector: &'static str) {
    let bounds = view
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    draw(view);
}

#[gpui::test]
fn word_footnote_preserves_selection_and_returns_to_the_reference(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    let original = view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            tab.session_mut()
                .set_selection(Selection::new(Pos::body(0, 5), Pos::body(0, 0)));
            tab.session().doc.plain_text(StoryRef::Body)
        })
    });
    draw(&mut view);
    click(&mut view, "word-panel-notes");
    click(&mut view, "word-insert-footnote");
    let id = view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.doc.plain_text(StoryRef::Body), original);
        let Some(InlineObject::NoteRef { id, .. }) =
            session.doc.para_at(&Pos::body(0, 5)).unwrap().object_at(5)
        else {
            panic!("selected text should be followed by a reference");
        };
        assert_eq!(session.story(), StoryRef::part(*id));
        *id
    });
    view.simulate_input("Field log.");
    draw(&mut view);
    let note_caret = view.debug_bounds("word-caret").unwrap().center();
    click(&mut view, "word-note-back-to-reference");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.sel.drag.end, Pos::body(0, 5 + OBJ.len_utf8()));
        assert_eq!(
            session.doc.plain_text(StoryRef::part(id)).trim(),
            "Field log."
        );
    });

    // Body and note text can also be entered directly by clicking the painted page.
    let body_caret = view.debug_bounds("word-caret").unwrap().center();
    view.simulate_click(note_caret - point(px(5.), px(0.)), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().story(),
            StoryRef::part(id)
        )
    });
    view.simulate_click(body_caret + point(px(8.), px(0.)), Modifiers::default());
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().story(),
            StoryRef::Body
        )
    });

    click(&mut view, "word-note-marker-1");
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().story(),
            StoryRef::part(id)
        )
    });
}

#[gpui::test]
fn word_endnote_reveals_its_reference_on_another_page(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, _| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .set_selection(Selection::caret(Pos::body(0, 5)));
        });
    });
    draw(&mut view);
    click(&mut view, "word-panel-notes");
    click(&mut view, "word-insert-endnote");
    let id = view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let StoryRef(Some(id)) = session.story() else {
            panic!("expected an endnote")
        };
        assert!(session.page_hint >= 2);
        id
    });
    click(&mut view, "word-note-back-to-reference");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.sel.drag.end, Pos::body(0, 5 + OBJ.len_utf8()));
        assert_eq!(session.page_hint, 0);
    });
    click(&mut view, "word-note-entry-1");
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.story(), StoryRef::part(id));
        assert!(session.page_hint >= 2);
    });
}

#[gpui::test]
fn word_notes_keep_return_available_when_the_compact_drawer_closes(cx: &mut TestAppContext) {
    let (editor, mut view) = three_page_doc(cx, crate::reading::DefaultZoom::FitPage);
    view.simulate_resize(size(px(390.), px(740.)));
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |editor, cx| {
            editor.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Notes)),
                w,
                cx,
            );
        });
    });
    draw(&mut view);
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .set_selection(Selection::caret(Pos::body(0, 1)));
        });
    });
    click(&mut view, "word-insert-footnote");
    let reference_end = view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let StoryRef(Some(note)) = session.story() else {
            panic!("inserting should move the caret into the note");
        };
        session
            .doc
            .para_at(&Pos::body(0, 0))
            .unwrap()
            .objects_with_offsets()
            .find_map(|(offset, object)| {
                matches!(object, InlineObject::NoteRef { id, .. } if *id == note)
                    .then_some(offset + OBJ.len_utf8())
            })
            .expect("the inserted note has a reference in the first paragraph")
    });
    assert_eq!(reference_end, 1 + OBJ.len_utf8());
    assert!(view.debug_bounds("word-insert-footnote").is_none());
    click(&mut view, "word-canvas-note-back");
    assert!(view.debug_bounds("word-canvas-note-back").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert_eq!(session.sel.drag.end, Pos::body(0, reference_end));
    });
}
