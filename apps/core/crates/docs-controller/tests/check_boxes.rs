use serde_json::json;
use skaf_docs::{
    Selection,
    doc::{Document, Pos, StoryRef, control::ControlKind},
    editor_session,
    layout::display::page_display,
    render,
};

#[test]
fn default_check_boxes_follow_text_size_and_keep_the_label_still() {
    for size in [12., 24.] {
        let mut doc = Document::from_text("Review");
        let para = doc.para_mut(StoryRef::Body, &Pos::body(0, 0).path).unwrap();
        para.format(0, para.len(), &|props| props.size = Some(size))
            .unwrap();
        let mut session = editor_session(doc);
        session.sel.drag.end = Pos::body(0, "Review".len());
        session
            .run("developer.checkBox", &json!({"checklist": true}))
            .unwrap();
        let control = session.doc.control_ranges(StoryRef::Body).remove(0);
        let label = session.sel.drag.end.clone();
        let before = session.layout().caret_on(&label, 0).unwrap();

        for checked in [false, true] {
            if checked {
                session
                    .run(
                        "developer.toggleCheckBox",
                        &json!({"at": control.content_start()}),
                    )
                    .unwrap();
            }
            let layout = session.layout();
            let caret = layout.caret_on(&label, 0).unwrap();
            assert!((caret.x - before.x).abs() < 0.1);
            let page = &layout.pages[0];
            let mut area = page.body;
            area.x = layout.caret_on(&control.content_start(), 0).unwrap().x;
            area.w = layout.caret_on(&control.end, 0).unwrap().x - area.x;
            area.h = size * 2.;
            let opts = render::RenderOptions::default();
            let items = page_display(&session.doc, page, &opts.display);
            let bitmap = render::render_items(&session.doc, &items, area, 4., &opts);
            let rows = bitmap
                .pixels
                .chunks_exact(bitmap.width() as usize * 4)
                .filter(|row| {
                    row.as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[3] > 127 && p[0] < 128)
                })
                .count();
            let height = rows as f32 / 4.;
            assert!(
                height >= size * 0.7,
                "{size} pt, checked={checked}, height={height}"
            );
        }
    }
}

#[test]
fn checklist_replaces_only_the_current_bullet_and_preserves_selected_label() {
    let mut session = editor_session(Document::from_text("Café menu\nOther item"));
    session.sel = Selection::new(Pos::body(0, 0), Pos::body(1, "Other item".len()));
    session.run("para.bullets", &json!({})).unwrap();
    let label = "Café menu";
    let selected = Selection::new(Pos::body(0, label.len()), Pos::body(0, 0));
    session.sel = selected.clone();
    let before = session.doc.clone();
    let adjacent = before.para_at(&Pos::body(1, 0)).unwrap();

    session
        .run("developer.checkBox", &json!({"checklist": true}))
        .unwrap();
    let first = session.doc.para_at(&Pos::body(0, 0)).unwrap();
    let second = session.doc.para_at(&Pos::body(1, 0)).unwrap();
    assert_eq!(second, adjacent);
    assert_eq!(first.props.numbering.unwrap().num(), 0);
    assert_eq!(
        session.doc.shown_text(StoryRef::Body),
        "☐ Café menu\nOther item"
    );
    let (lo, hi) = session.sel.ordered();
    assert_eq!(&first.text[lo.off..hi.off], label);
    assert_eq!(session.sel.drag.end, lo);

    assert!(session.undo());
    assert_eq!(session.doc, before);
    assert_eq!(session.sel, selected);
    assert!(session.redo());
    assert_eq!(
        session.doc.shown_text(StoryRef::Body),
        "☐ Café menu\nOther item"
    );
}

#[test]
fn checklist_preserves_numbering_and_cross_paragraph_selection() {
    let mut session = editor_session(Document::from_text("First label\nOther item"));
    session.sel = Selection::new(Pos::body(0, 0), Pos::body(1, "Other item".len()));
    session.run("para.numbering", &json!({})).unwrap();
    let selection = Selection::new(Pos::body(1, "Other".len()), Pos::body(0, "First ".len()));
    session.sel = selection.clone();
    let before = session.doc.clone();
    session
        .run("developer.checkBox", &json!({"checklist": true}))
        .unwrap();
    let first = session.doc.para_at(&selection.drag.end).unwrap();
    assert_eq!(
        first.props,
        before.para_at(&selection.drag.end).unwrap().props
    );
    assert_eq!(
        session.doc.shown_text(StoryRef::Body),
        "First ☐ label\nOther item"
    );
    assert_eq!(&first.text[session.sel.drag.end.off..], "label");
    assert_eq!(session.sel.drag.start, selection.drag.start);
}

#[test]
fn explicit_toggle_preserves_selection_after_symbols_with_different_byte_lengths() {
    let mut session = editor_session(Document::from_text("Confirm receipt"));
    session
        .run("developer.checkBox", &json!({"checklist": true}))
        .unwrap();
    let check_box = session.doc.control_ranges(StoryRef::Body).remove(0);
    session
        .run(
            "developer.properties",
            &json!({"at": check_box.content_start(), "checkedSymbol": "x"}),
        )
        .unwrap();
    let start = session.doc.end_of(StoryRef::Body).off - "receipt".len();
    let end = session.doc.end_of(StoryRef::Body).off;
    session.sel = Selection::new(Pos::body(0, start), Pos::body(0, end));
    let selected = session.sel.clone();
    let depth = session.undo_depth();

    session
        .run(
            "developer.toggleCheckBox",
            &json!({"at": check_box.content_start()}),
        )
        .unwrap();
    let range = session.doc.control_ranges(StoryRef::Body).remove(0);
    assert!(matches!(
        range.control.kind,
        ControlKind::CheckBox { checked: true, .. }
    ));
    let paragraph = session.doc.para_at(&session.sel.drag.end).unwrap();
    assert_eq!(
        &paragraph.text[session.sel.drag.start.off..session.sel.drag.end.off],
        "receipt"
    );
    assert_eq!(session.undo_depth(), depth + 1);
    assert!(session.undo());
    assert_eq!(session.sel, selected);
}
