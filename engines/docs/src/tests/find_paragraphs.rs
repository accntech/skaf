//! Search presents paragraph boundaries as newlines within each continuous
//! range of editable text. Positions still address the original paragraphs.
use super::{run, text};
use crate::Session;
use serde_json::{Value, json};
use skaf_docs_model::{Document, Pos, StoryRef};

fn editor(value: &str) -> Session {
    let mut session = super::s();
    run(&mut session, "document.setText", json!({"text":value}));
    run(&mut session, "caret.docStart", json!({}));
    session
}

fn hits(session: &mut Session, expression: &str) -> Value {
    let reply = run(session, "edit.find", json!({"regex":true,"text":expression}));
    assert_eq!(reply["count"], reply["matches"].as_array().unwrap().len());
    reply["matches"].clone()
}
fn span(row: usize, byte: usize, end_row: usize, end_byte: usize) -> Value {
    json!({"start":Pos::body(row,byte),"end":Pos::body(end_row,end_byte)})
}
fn substitute(session: &mut Session, command: &str, pattern: &str, replacement: &str, count: usize) {
    let result = run(session, command, json!({"regex":true,"text":pattern,"with":replacement}));
    assert_eq!(result["replaced"], count, "{pattern:?}");
}

#[test]
fn literal_break_and_regex_find_the_same_unicode_range() {
    let source = "🌅 oak\nash grove\noak ash";
    let mut book = editor(source);
    run(&mut book, "para.style", json!({"style":"Heading1"}));
    let join = span(0, 5, 1, 3);
    let literal = run(&mut book, "edit.find", json!({"text":"oak^pash","regex":false}));
    assert_eq!(literal["matches"], json!([join]));
    for query in [r"oak\s+ash", r"(?s)oak.ash"] {
        assert_eq!(hits(&mut book, query), json!([join, span(2, 0, 2, 7)]));
    }
    assert_eq!(hits(&mut book, r"oak\nash"), json!([join]));
    substitute(&mut book, "edit.replace", r"oak\nash", "birch", 1);
    for expected in ["🌅 birch grove\noak ash", source] {
        assert_eq!(text(&book), expected);
        assert_eq!(book.doc.body[0].as_para().unwrap().props.style.as_deref(), Some("Heading1"));
        if expected != source {
            run(&mut book, "edit.undo", json!({}));
        }
    }
}

fn list_with_line_break() -> Session {
    let mut book = editor("πBblue\ngreen\nred tail");
    run(&mut book, "caret.set", json!({"pos":Pos::body(0,3)}));
    run(&mut book, "text.lineBreak", json!({}));
    run(&mut book, "caret.docStart", json!({}));
    run(&mut book, "para.bullets", json!({}));
    book
}

#[test]
fn anchors_see_paragraphs_and_manual_breaks_by_default() {
    let mut session = list_with_line_break();
    for (word, location) in [("blue", span(0, 4, 0, 8)), ("green", span(1, 0, 1, 5))] {
        for prefix in ["", "(?m)", "(?-m)"] {
            let actual = hits(&mut session, &format!("{prefix}^{word}$"));
            let expected = if prefix == "(?-m)" { json!([]) } else { json!([location]) };
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn captured_breaks_keep_their_kind_and_the_list_survives_undo() {
    let mut session = list_with_line_break();
    let initial = session.doc.body.clone();
    let number = initial[0].as_para().unwrap().props.numbering.unwrap();
    let regex = r"(?<entry>B\nblue\ngreen)\n(red)";
    assert_eq!(hits(&mut session, regex), json!([span(0, 2, 2, 3)]));
    let history = session.undo_depth();
    substitute(&mut session, "edit.replaceAll", regex, r"(${entry})\n$2", 1);
    assert_eq!(session.undo_depth(), history + 1);
    let rows = session.doc.body.iter().map(|row| row.as_para().unwrap().text.as_str()).collect::<Vec<_>>();
    assert_eq!(rows, ["π(B\nblue", "green)", "red tail"]);
    assert_eq!(session.doc.body[0].as_para().unwrap().props.numbering, Some(number));
    run(&mut session, "edit.undo", json!({}));
    assert_eq!(session.doc.body, initial);
}

#[test]
fn cells_sections_and_story_transitions_split_the_search_space() {
    use skaf_docs_model::{Block, PartKind, Path, Table};
    let mut model = Document::from_text("west\neast\nsouth");
    model.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Default::default());
    let band = model.add_part(PartKind::Header, Document::from_text("north\nstar").body);
    model.last_section.headers.default = Some(band);
    let mut grid = Table::new(1, 2, 180.);
    for (cell, source) in grid.rows[0].cells.iter_mut().zip(["A\nB", "C\nD"]) {
        cell.blocks = Document::from_text(source).body;
    }
    model.body.insert(0, std::sync::Arc::new(Block::Grid(grid)));
    let mut session = Session::new(model);
    let at = |i, off| json!({"story":"body","path":[0,0,0,i],"off":off});
    assert_eq!(hits(&mut session, r"A\nB"), json!([{"start":at(0,0),"end":at(1,1)}]));
    for outside in [r"B\nC", r"D\nwest", r"(?s)west.east", r"south\nnorth"] {
        substitute(&mut session, "edit.replaceAll", outside, "!", 0);
    }
    substitute(&mut session, "edit.replaceAll", r"north\nstar", "Polaris", 1);
    assert_eq!(session.doc.para_paths(StoryRef::part(band)).len(), 1);
    assert_eq!(session.doc.plain_text(StoryRef::part(band)), "Polaris");
}

fn erase_tracked(doc: &mut Session, from: Pos, to: Pos) {
    run(doc, "review.trackChanges", json!({"value":true}));
    run(doc, "select.range", json!({"anchor":from,"focus":to}));
    run(doc, "text.delete", json!({}));
}

#[test]
fn deleted_run_blocks_both_visible_and_raw_crossings() {
    let mut session = editor("first ray\nXbeam");
    erase_tracked(&mut session, Pos::body(1, 0), Pos::body(1, 1));
    assert_eq!(session.doc.body[1].as_para().unwrap().text, "Xbeam");
    assert_eq!(hits(&mut session, "beam"), json!([span(1, 1, 1, 5)]));
    for query in [r"ray\nbeam", r"ray\nXbeam"] {
        assert_eq!(hits(&mut session, query), json!([]));
    }
}

#[test]
fn a_deleted_paragraph_mark_blocks_regex_but_remains_a_literal_mark() {
    let original = "sun\nrise sun\nrise";
    let mut doc = editor(original);
    erase_tracked(&mut doc, Pos::body(0, 3), Pos::body(0, 3));
    let rows = doc.doc.body.clone();
    assert_eq!(rows.len(), 3);
    for (index, word) in ["sun", "rise sun", "rise"].iter().enumerate() {
        let para = rows[index].as_para().unwrap();
        assert_eq!(para.text, *word);
        assert_eq!(para.mark.del.is_some(), index == 0);
    }
    let all = json!([span(0, 0, 1, 4), span(1, 5, 2, 4)]);
    assert_eq!(hits(&mut doc, r"sun\nrise"), json!([all[1]]));
    let plain = run(&mut doc, "edit.find", json!({"regex":false,"text":"sun^prise"}));
    assert_eq!(plain["matches"], all);
    let history = doc.undo_depth();
    run(&mut doc, "select.range", json!({"anchor":Pos::body(0,0),"focus":Pos::body(1,4)}));
    for op in ["edit.replace", "edit.replaceAll"] {
        substitute(&mut doc, op, r"^sun\nrise", "dawn", 0);
        assert_eq!(doc.undo_depth(), history);
        assert_eq!(doc.doc.body, rows);
    }
    run(&mut doc, "edit.undo", json!({}));
    assert_eq!(text(&doc), original);
    assert!(doc.doc.body[0].as_para().unwrap().mark.del.is_none());
    assert_eq!(hits(&mut doc, r"sun\nrise"), all);
}
