#![cfg(test)]

use document::{Document, Pos, StoryRef};
use serde_json::{Value, json};
use skaf_docs_engine::{Selection, Session};

fn run(session: &mut Session, command: &str, args: Value) {
    session.run(command, &args).unwrap();
}

fn paged_document() -> Session {
    let mut session = Session::new(Document::from_text("First page"));
    session.set_selection(Selection::caret(session.doc.end_of(StoryRef::Body)));
    for text in ["Middle page", "Last page"] {
        run(&mut session, "insert.pageBreak", json!({}));
        run(&mut session, "text.insert", json!({"text":text}));
    }
    session
}

fn sizes(session: &mut Session) -> Vec<(f32, f32)> {
    session.layout().pages.iter().map(|page| (page.w, page.h)).collect()
}

#[test]
fn current_page_keeps_mixed_orientation_and_paper_sizes_in_docx() {
    let mut session = paged_document();
    let letter = (612., 792.);
    let legal = (1008., 612.);
    assert_eq!(sizes(&mut session), [letter; 3]);
    session.doc.last_section.page_num_start = Some(12);
    session.doc.last_section.title_page = true;
    let selection = session.sel.clone();
    let before = session.undo_depth();
    run(&mut session, "layout.orientation", json!({"apply":"page","page":1,"value":"landscape"}));
    assert_eq!(sizes(&mut session), [letter, (792., 612.), letter]);
    assert_eq!(session.undo_depth(), before + 1);
    assert_eq!(session.sel, selection);
    assert_eq!(session.layout().pages.iter().map(|p| p.number).collect::<Vec<_>>(), [12, 13, 14]);
    assert_eq!(session.doc.sections().iter().map(|(_, s)| s.title_page).collect::<Vec<_>>(), [true, false, false]);
    run(&mut session, "layout.size", json!({"apply":"page","page":1,"name":"Legal"}));
    assert_eq!(sizes(&mut session), [letter, legal, letter]);
    assert_eq!(session.doc.sections().len(), 3);
    run(&mut session, "edit.undo", json!({}));
    assert_eq!(sizes(&mut session), [letter, (792., 612.), letter]);
    run(&mut session, "edit.undo", json!({}));
    assert_eq!(sizes(&mut session), [letter; 3]);
    assert_eq!(session.doc.sections().len(), 1);
    run(&mut session, "edit.redo", json!({}));
    run(&mut session, "edit.redo", json!({}));
    let mut reopened = Session::new(docx::read(&docx::write(&session.doc).unwrap()).unwrap());
    assert_eq!(sizes(&mut reopened), [letter, legal, letter]);
}

#[test]
fn current_page_changes_first_and_last_pages_and_accepts_custom_sizes() {
    let mut session = paged_document();
    run(&mut session, "layout.orientation", json!({"apply":"page","page":0,"value":"portrait"}));
    assert_eq!(session.doc.sections().len(), 1);
    run(&mut session, "layout.size", json!({"apply":"page","page":0,"width":650,"height":850}));
    run(&mut session, "layout.size", json!({"apply":"page","name":"Long Bond"}));
    assert_eq!(sizes(&mut session), [(650., 850.), (612., 792.), (612., 936.)]);
    run(&mut session, "layout.orientation", json!({"apply":"document","value":"landscape"}));
    assert_eq!(sizes(&mut session), [(850., 650.), (792., 612.), (936., 612.)]);
}

#[test]
fn current_page_splits_a_flowing_paragraph_and_keeps_the_caret_text() {
    let text = "Mixed page geometry preserves all of the body text. ".repeat(380);
    let mut session = Session::new(Document::from_text(&text));
    let layout = session.layout();
    let middle = layout.page_body_start(1).unwrap();
    let following = layout.page_body_start(2).unwrap();
    assert!(middle.off > 0 && following.off > middle.off);
    assert_eq!(middle.path, following.path);
    let before = sizes(&mut session);
    let offset = middle.off + 1;
    session.set_selection(Selection::caret(Pos::body(0, offset)));
    run(&mut session, "layout.size", json!({"apply":"page","page":1,"width":612,"height":1008}));
    let mut expected = before;
    expected[1] = (612., 1008.);
    assert_eq!(sizes(&mut session), expected);
    assert_eq!(session.sel, Selection::caret(Pos::body(1, 1)));
    let body = session.doc.body.iter().filter_map(|block| block.as_para()).map(|p| p.text.as_str()).collect::<String>();
    assert_eq!(body, text);
}

#[test]
fn columns_follow_page_and_section_widths() {
    let mut session = paged_document();
    run(&mut session, "layout.size", json!({"apply":"page","page":1,"name":"A5"}));
    run(&mut session, "layout.columns", json!({"apply":"page","page":1,"count":2,"separator":true}));
    let sections = session.doc.sections();
    assert_eq!(sections.iter().map(|(_, section)| section.columns.count).collect::<Vec<_>>(), [1, 2, 1]);
    assert!(sections[1].1.columns.separator);

    run(&mut session, "layout.columns", json!({"apply":"document","preset":"right"}));
    for (_, section) in session.doc.sections() {
        let [(left, gap), (right, _)] = section.columns.widths.as_slice() else { panic!("expected two custom widths") };
        assert!(left > right);
        assert!((left + gap + right - section.text_width()).abs() < 0.01);
    }
    let before: Vec<_> = session.doc.sections().iter().map(|(_, section)| section.columns.clone()).collect();
    assert!(session.run("layout.columns", &json!({"apply":"document","widths":[[220,20],[180,0]]})).is_err());
    let after: Vec<_> = session.doc.sections().iter().map(|(_, section)| section.columns.clone()).collect();
    assert_eq!(before, after);
}

#[test]
fn selected_numbered_paragraphs_flow_in_two_columns_and_round_trip() {
    const TEXT: &str = "Question\n₱216,000\n₱228,000\n₱252,000\n₱240,000\nNext question";
    let mut file = Session::new(Document::from_text(TEXT));
    file.set_selection(Selection::new(Pos::body(1, 0), Pos::body(4, "₱240,000".len())));
    run(&mut file, "para.numbering", json!({"kind":"lowerLetter"}));
    let selection = file.sel.clone();
    let before = file.undo_depth();
    run(&mut file, "layout.columns", json!({"apply":"selection","count":2}));
    assert_eq!(file.sel, selection);
    assert_eq!(file.undo_depth(), before + 1);

    let counts = |file: &Session| file.doc.sections().iter().map(|(_, section)| section.columns.count).collect::<Vec<_>>();
    let check = |file: &mut Session| {
        assert_eq!(counts(file), [1, 2, 1]);
        assert_eq!(file.doc.plain_text(StoryRef::Body), TEXT);
        let layout = file.layout();
        assert_eq!(layout.pages.len(), 1);
        let points: Vec<_> = (0..6).map(|i| layout.caret_on(&Pos::body(i, 0), 0).unwrap()).collect();
        assert_eq!(points[0].x, points[5].x);
        assert_eq!(points[1].x, points[2].x);
        assert_eq!(points[3].x, points[4].x);
        assert!(points[1].x < points[3].x);
        assert!(points[2].top < points[5].top && points[4].top < points[5].top);
        let labels: Vec<_> = layout.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                layout::Placed::Lines { para, .. } => para.label.as_ref().map(|label| label.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["a)", "b)", "c)", "d)"]);
    };
    check(&mut file);
    let mut reopened = Session::new(docx::read(&docx::write(&file.doc).unwrap()).unwrap());
    check(&mut reopened);
    run(&mut file, "edit.undo", json!({}));
    assert_eq!(counts(&file), [1]);
    assert_eq!(file.sel, selection);
    run(&mut file, "edit.redo", json!({}));
    check(&mut file);

    let selection = Selection::new(Pos::body(1, 0), Pos::body(5, 0));
    file.set_selection(selection.clone());
    let result = file.run("layout.columns", &json!({"apply":"selection","count":3})).unwrap();
    assert_eq!(result["columns"]["count"], 3);
    assert_eq!(file.sel, selection);
    assert_eq!(counts(&file), [1, 3, 1]);
    assert_eq!(file.doc.plain_text(StoryRef::Body), TEXT);
}
