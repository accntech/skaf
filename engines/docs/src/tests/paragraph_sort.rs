//! Sorting must keep structural boundaries in place and preserve both
//! directions of the editing history, including after a refused operation.
use super::{run, text};
use crate::Session;
use serde_json::json;
use skaf_docs_model::{
    Document, Path, Pos, StoryRef,
    section::{SectionProps, SectionStart},
};

fn select(editor: &mut Session, lo: Pos, hi: Pos, backwards: bool) {
    let (a, b) = if backwards { (hi, lo) } else { (lo, hi) };
    run(editor, "select.range", json!({"anchor":a,"focus":b}));
}

fn snapshot(editor: &Session) -> serde_json::Value {
    serde_json::to_value(&editor.doc).unwrap()
}

fn sorted(editor: &mut Session, desc: bool, expected: &str) {
    let before = snapshot(editor);
    let history = editor.undo_depth();
    run(editor, "para.sort", json!({"descending":desc}));
    let after = snapshot(editor);
    assert_eq!(text(editor), expected);
    assert_eq!(editor.undo_depth(), history + 1);
    assert!(editor.undo());
    assert_eq!(snapshot(editor), before);
    assert!(editor.redo());
    assert_eq!(snapshot(editor), after);
}

fn refused(editor: &mut Session, reason: &str, range: Option<(usize, usize)>, desc: bool) {
    let original = snapshot(editor);
    run(editor, "caret.docEnd", json!({}));
    run(editor, "text.insert", json!({"text":" revised"}));
    let changed = snapshot(editor);
    run(editor, "para.align", json!({"value":"center"}));
    let aligned = snapshot(editor);
    assert_ne!(aligned, changed);
    assert!(editor.undo());
    if let Some((a, b)) = range {
        select(editor, Pos::body(a, 0), Pos::body(b, 0), desc);
    } else {
        run(editor, "select.all", json!({}));
    }
    let state = |s: &Session| (s.sel.clone(), s.undo_depth(), s.dirty, s.can_redo());
    let saved = state(editor);
    assert!(saved.3);
    let failure = editor.run("para.sort", &json!({"descending":desc})).unwrap_err();
    assert!(failure.to_string().contains(reason), "{failure}");
    assert_eq!(state(editor), saved);
    assert_eq!(snapshot(editor), changed);
    assert!(editor.redo());
    assert_eq!(snapshot(editor), aligned);
    assert!(editor.undo());
    assert_eq!(snapshot(editor), changed);
    assert!(editor.undo());
    assert_eq!(snapshot(editor), original);
}

fn page(start: SectionStart) -> SectionProps {
    SectionProps { start, page_w: 405., page_h: 609., ..Default::default() }
}

fn with_break(row: usize, style: SectionStart) -> Session {
    let mut doc = Document::from_text("Pear\nApricot\nLime\nLast");
    doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().section = Some(Box::new(page(style)));
    Session::new(doc)
}

#[test]
fn crossing_a_section_is_atomic() {
    for desc in [true, false] {
        for style in [SectionStart::Continuous, SectionStart::OddPage, SectionStart::NextPage] {
            refused(&mut with_break(0, style), "section break", None, desc);
        }
    }
}

#[test]
fn last_section_mark_belongs_to_the_boundary() {
    for (desc, expected) in [(false, "Apricot\nLime\nPear\nLast"), (true, "Pear\nLime\nApricot\nLast")] {
        let mut editor = with_break(2, SectionStart::Continuous);
        select(&mut editor, Pos::body(0, 0), Pos::body(2, 4), desc);
        sorted(&mut editor, desc, expected);
        let setup = page(SectionStart::Continuous);
        for (row, block) in editor.doc.body.iter().enumerate() {
            assert_eq!(block.as_para().unwrap().section.as_deref(), (row == 2).then_some(&setup));
        }
    }
}

#[test]
fn zero_offset_endpoint_excludes_the_next_paragraph() {
    for backwards in [true, false] {
        for mark in [true, false] {
            let mut editor = with_break(2, SectionStart::NextPage);
            if !mark {
                editor.doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().section = None;
            }
            let tail = editor.doc.body[2..].to_vec();
            select(&mut editor, Pos::body(0, 0), Pos::body(2, 0), backwards);
            sorted(&mut editor, false, "Apricot\nPear\nLime\nLast");
            assert_eq!(editor.doc.body[2..], tail);
        }
    }
}

#[test]
fn emphasis_follows_its_word_through_descending_sort() {
    let mut editor = Session::new(Document::from_text("Kiwi\nDate\nPeach"));
    select(&mut editor, Pos::body(0, 0), Pos::body(0, 4), false);
    run(&mut editor, "format.bold", json!({"value":true}));
    run(&mut editor, "select.all", json!({}));
    sorted(&mut editor, true, "Peach\nKiwi\nDate");
    for row in 0..3 {
        let paragraph = editor.doc.para_at(&Pos::body(row, 0)).unwrap();
        assert_eq!(paragraph.props_of_char(0).bold == Some(true), row == 1);
    }
}

#[test]
fn cannot_move_only_one_edge_of_a_control() {
    for kind in ["developer.repeatingSection", "developer.richText"] {
        for desc in [true, false] {
            for bounds in [Some((1, 2)), Some((0, 1)), None] {
                let mut editor = Session::new(Document::from_text("Pear\nApple\nKeep"));
                select(&mut editor, Pos::body(0, 0), Pos::body(1, 5), false);
                run(&mut editor, kind, json!({"tag":"fruit","title":"Names"}));
                refused(&mut editor, "content control", bounds, desc);
            }
        }
    }
}

#[test]
fn inline_control_moves_with_one_paragraph() {
    let mut editor = Session::new(Document::from_text("Plum\nFig\nApple"));
    select(&mut editor, Pos::body(0, 0), Pos::body(0, 4), false);
    run(&mut editor, "developer.richText", json!({"tag":"stone"}));
    run(&mut editor, "select.all", json!({}));
    sorted(&mut editor, false, "Apple\nFig\nPlum");
    let marks = editor.doc.control_ranges(StoryRef::Body);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].control.tag, "stone");
    for edge in [&marks[0].start, &marks[0].end] {
        assert_eq!(edge.path, Path::top(2));
    }
}

#[test]
fn enclosing_control_retains_both_ends() {
    for reverse in [true, false] {
        let mut editor = Session::new(Document::from_text("Basket\nPear\nFig\nEnd"));
        run(&mut editor, "select.all", json!({}));
        run(&mut editor, "developer.richText", json!({"tag":"basket"}));
        let bounds = editor.doc.control_ranges(StoryRef::Body);
        select(&mut editor, Pos::body(1, 0), Pos::body(3, 0), reverse);
        sorted(&mut editor, false, "Basket\nFig\nPear\nEnd");
        assert_eq!(editor.doc.control_ranges(StoryRef::Body), bounds);
    }
}
