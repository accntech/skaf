//! Formatting search has one active selection. The other ranges are
//! coordinates callers may apply individually until the document changes.
use super::{run, text};
use crate::{Selection, Session};
use document::{Block, Cell, CharProps, Document, PartKind, Path, Pos, StoryRef, Table};
use serde_json::{Value, json};

fn span(row: usize, lo: usize, hi: usize) -> Selection {
    Selection::new(Pos::body(row, lo), Pos::body(row, hi))
}

fn marked(input: &str, marks: &[Selection]) -> Session {
    let mut editor = Session::new(Document::from_text(input));
    for selection in marks {
        run(&mut editor, "select.range", json!(selection));
        run(&mut editor, "format.bold", json!({"value":true}));
    }
    run(&mut editor, "caret.set", json!({"pos":marks[0].drag.start}));
    editor
}

fn search(editor: &mut Session, expected: &[Selection]) -> Vec<Value> {
    let original = editor.doc.clone();
    let reply = run(editor, "select.similar", json!({}));
    assert_eq!(reply, json!({"ranges":expected, "truncated":false, "runs":expected.len()}));
    assert_eq!(&editor.sel, &expected[0]);
    assert!(original.same_content(&editor.doc));
    if expected.len() > 1 {
        assert!(editor.status.contains(&format!("first of {}", expected.len())));
    }
    reply["ranges"].as_array().unwrap().clone()
}

fn columns() -> [Selection; 2] {
    [span(0, 2, 6), span(0, 11, 15)]
}

fn row() -> Session {
    let mut editor = marked("A blue and gold flag", &columns());
    run(&mut editor, "caret.set", json!({"pos":Pos::body(0,3)}));
    editor
}

fn check_italics(editor: &Session, count: usize) {
    let para = editor.doc.para_at(&Pos::body(0, 0)).unwrap();
    for offset in 0..20 {
        let expected = columns()[..count].iter().any(|s| (s.drag.start.off..s.drag.end.off).contains(&offset));
        assert_eq!(para.props_of_char(offset).italic == Some(true), expected, "byte {offset}");
    }
}

#[test]
fn editing_is_local_until_each_result_is_selected() {
    let mut editor = row();
    let saved = editor.doc.clone();
    let hits = search(&mut editor, &columns());
    run(&mut editor, "format.italic", json!({"value":true}));
    check_italics(&editor, 1);
    run(&mut editor, "edit.undo", json!({}));
    assert!(saved.same_content(&editor.doc));
    run(&mut editor, "edit.redo", json!({}));
    check_italics(&editor, 1);
    for hit in hits {
        run(&mut editor, "select.range", hit);
        run(&mut editor, "format.italic", json!({"value":true}));
    }
    check_italics(&editor, 2);
}

#[test]
fn clipboard_and_deletion_use_only_the_active_hit() {
    let mut editor = row();
    search(&mut editor, &columns());
    assert_eq!("blue", run(&mut editor, "edit.copy", json!({}))["text"]);
    for (action, result) in [("text.delete", "A  and gold flag"), ("edit.undo", "A blue and gold flag")] {
        run(&mut editor, action, json!({}));
        assert_eq!(result, text(&editor));
    }
}

#[test]
fn reverse_edits_do_not_shift_unvisited_results() {
    let mut editor = row();
    for hit in search(&mut editor, &columns()).into_iter().rev() {
        run(&mut editor, "select.range", hit);
        run(&mut editor, "text.delete", json!({}));
    }
    assert_eq!(text(&editor), "A  and  flag");
    run(&mut editor, "edit.undo", json!({}));
    assert_eq!(text(&editor), "A blue and  flag");
    run(&mut editor, "edit.redo", json!({}));
    assert_eq!(text(&editor), "A  and  flag");
}

#[test]
fn mixed_range_samples_its_earliest_byte_and_stays_in_one_story() {
    let marked_runs = [span(0, 0, 4), span(1, 0, 6)];
    let mut editor = marked("éé south\n東京 east", &marked_runs);
    let part = editor.doc.add_part(PartKind::Header, Document::from_text("North").body);
    for (a, b) in [(Pos::body(1, 8), Pos::body(0, 2)), (Pos::body(0, 2), Pos::body(1, 8))] {
        run(&mut editor, "select.range", json!({"focus":b,"anchor":a}));
        search(&mut editor, &marked_runs);
    }
    let header = |off| Pos::new(StoryRef::part(part), Path::top(0), off);
    run(&mut editor, "caret.set", json!({"pos":header(1)}));
    search(&mut editor, &[Selection::new(header(0), header(5))]);
}

#[test]
fn returned_coordinates_are_bounded_but_the_count_is_exact() {
    for rows in [499, 500, 501, 600] {
        let mut editor = Session::new(Document::from_text(&vec!["✓"; rows].join("\n")));
        let reply = run(&mut editor, "select.similar", json!({}));
        let keep = rows.min(500);
        assert_eq!(reply["runs"], rows);
        assert_eq!(reply["truncated"], rows > keep);
        assert_eq!(reply["ranges"].as_array().unwrap().len(), keep);
        for i in [0, keep - 1] {
            assert_eq!(reply["ranges"][i], json!(span(i, 0, 3)));
        }
    }
}

#[test]
fn same_corners_clear_rectangle_and_pending_style() {
    let mut editor = row();
    let targets = columns();
    editor.sel = targets[0].clone();
    run(&mut editor, "select.column", json!(targets[0]));
    let mut block = editor.column_selection.block().unwrap().clone();
    block.segments = targets.iter().map(|s| (s.drag.start.clone(), s.drag.end.clone())).collect();
    editor.column_selection = crate::session::ColumnSelectionState::Extending { block: Some(block) };
    editor.set_pending_props(CharProps { italic: Some(true), ..Default::default() });
    search(&mut editor, &targets);
    assert!(!editor.column_mode() && editor.column_selection.block().is_none() && editor.pending_props().is_none());
    run(&mut editor, "format.italic", json!({"value":true}));
    check_italics(&editor, 1);
}

#[test]
fn cursor_in_last_cell_finds_body_and_previous_cells() {
    let mut doc = Document::from_text("Lead");
    let mut table = Table::new(1, 2, 300.);
    for (cell, label) in table.rows[0].cells.iter_mut().zip(["one", "two"]) {
        *cell = Cell::with_text(label);
    }
    doc.body.push(Block::Grid(table).into());
    let mut editor = Session::new(doc);
    let pos = |col, off| Pos::new(StoryRef::Body, Path(vec![1, 0, col, 0]), off);
    let cell = |col| Selection::new(pos(col, 0), pos(col, 3));
    editor.sel = Selection::caret(pos(1, 1));
    search(&mut editor, &[span(0, 0, 4), cell(0), cell(1)]);
}
