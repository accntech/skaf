//! Search matches use byte ranges and belong to the story that was searched.
use super::run;
use crate::Session;
use document::{Document, PartKind, Path, Pos, StoryRef};
use serde_json::json;

type Span = (Pos, Pos);
fn line(row: usize, start: usize, end: usize) -> Span {
    (Pos::body(row, start), Pos::body(row, end))
}
fn hit(start: usize) -> Span {
    line(0, start, start + 3)
}
fn pick(editor: &mut Session, (anchor, focus): Span) {
    run(editor, "select.range", json!({ "anchor":anchor,"focus":focus }));
}
fn within(editor: &mut Session, span: Span, query: &str) {
    pick(editor, span);
    run(editor, "edit.advancedFind", json!({"in":"selection","text":query}));
}
fn scoped(text: &str, span: Span) -> Session {
    let mut editor = Session::new(Document::from_text(text));
    within(&mut editor, span, "fox");
    editor
}
fn action(editor: &mut Session, name: &str) {
    run(editor, name, json!({}));
}
fn goto(editor: &mut Session, pos: &Pos) {
    run(editor, "caret.set", json!({"pos":pos}));
}
fn type_in(editor: &mut Session, text: &str) {
    run(editor, "text.insert", json!({"text":text}));
}
fn check(editor: &mut Session, expected: &[Span]) {
    let selection = editor.sel.clone();
    let revision = editor.rev();
    let document = editor.doc.clone();
    let depth = editor.undo_depth();
    let dirty = editor.dirty;
    let pending = editor.pending_props().cloned();
    for _ in 0..2 {
        assert_eq!(editor.find_results(), expected);
    }
    assert_eq!(editor.doc, document);
    assert_eq!(editor.rev(), revision);
    assert_eq!(editor.sel, selection);
    assert_eq!(editor.undo_depth(), depth);
    assert_eq!(editor.dirty, dirty);
    assert_eq!(editor.pending_props().cloned(), pending);
}
fn cleared(editor: &mut Session) {
    assert_eq!(editor.find.results_selection, None);
    check(editor, &[]);
}

#[test]
fn exact_words_shift_by_bytes_and_survive_history() {
    for prefix in ["é ", "🦊 ", "a\u{301} "] {
        let mut e = Session::new(Document::from_text("Fox fox foxes fox"));
        run(&mut e, "edit.find", json!({"wholeWord":true,"matchCase":true,"text":"fox"}));
        let expect = |n| [hit(4 + n), hit(14 + n)];
        check(&mut e, &expect(0));
        action(&mut e, "caret.docStart");
        type_in(&mut e, prefix);
        check(&mut e, &expect(prefix.len()));
        for (cmd, shift) in [("edit.undo", 0), ("edit.redo", prefix.len())] {
            action(&mut e, cmd);
            check(&mut e, &expect(shift));
        }
        run(&mut e, "document.setText", json!({"text":"Fox"}));
        check(&mut e, &[]);
        action(&mut e, "edit.undo");
        check(&mut e, &expect(prefix.len()));
    }
}

#[test]
fn query_modes_and_errors_are_local_to_each_document() {
    let mut e = Session::new(Document::from_text("p4 P7 p90"));
    let numbers = e.document_id();
    let pattern = "p[0-9]+";
    run(&mut e, "edit.find", json!({"text":pattern,"matchCase":true,"regex":true}));
    action(&mut e, "caret.docStart");
    action(&mut e, "text.newParagraph");
    let expected = [line(1, 0, 2), line(1, 6, 9)];
    check(&mut e, &expected);
    let words = e.add_document(Document::from_text("fox fax fix"));
    run(&mut e, "edit.find", json!({"wildcards":true,"text":"f?x"}));
    action(&mut e, "caret.docEnd");
    type_in(&mut e, " fox");
    for doc in [words, numbers, words] {
        e.activate(doc).unwrap();
        if doc == numbers {
            assert_eq!(e.find.query, pattern);
            check(&mut e, &expected);
        } else {
            check(&mut e, &[hit(0), hit(4), hit(8), hit(12)]);
        }
    }
    assert!(e.run("edit.find", &json!({"wildcards":false,"regex":true,"text":"("})).is_err());
    check(&mut e, &[]);
}

fn headline(e: &mut Session) -> Span {
    let story = StoryRef::part(e.doc.add_part(PartKind::Header, Document::from_text("fox").body));
    let at = |off| Pos::new(story, Path::top(0), off);
    (at(0), at(3))
}
#[test]
fn switching_stories_does_not_redirect_an_existing_query() {
    let mut e = scoped("fox fox fox", hit(4));
    let header = headline(&mut e);
    action(&mut e, "caret.docEnd");
    type_in(&mut e, " fox");
    goto(&mut e, &header.0);
    check(&mut e, &[hit(4)]);
    assert_eq!(e.sel.drag.end.story, header.0.story);
    run(&mut e, "edit.find", json!({"text":"fox"}));
    check(&mut e, &[header]);
    type_in(&mut e, "owl");
    goto(&mut e, &hit(0).0);
    check(&mut e, &[]);
}

#[test]
fn restriction_errors_leave_the_search_and_editor_unchanged() {
    let mut e = Session::new(Document::from_text("fixed fox\nfree fox"));
    run(&mut e, "select.text", json!({"text":"free fox"}));
    run(&mut e, "review.restrict", json!({"exception":"add"}));
    run(&mut e, "review.restrict", json!({"mode":"readOnly"}));
    action(&mut e, "caret.docStart");
    run(&mut e, "edit.find", json!({"text":"fox"}));
    let spans = e.find_results().to_vec();
    assert_eq!(spans.len(), 2);
    for (a, b) in &spans {
        assert_eq!(e.doc.para_at(a).unwrap().text.get(a.off..b.off), Some("fox"));
    }
    let saved = (e.doc.clone(), e.sel.clone(), e.dirty, e.rev(), e.undo_depth());
    let rejected = e.run("edit.replace", &json!({"with":"owl"})).unwrap_err();
    assert!(rejected.to_string().contains("only the editable regions"));
    assert_eq!(saved, (e.doc.clone(), e.sel.clone(), e.dirty, e.rev(), e.undo_depth()));
    check(&mut e, &spans);
}

#[test]
fn next_match_is_document_wide_while_navigation_retains_its_scope() {
    for limited in [false, true] {
        for replace in [false, true] {
            let mut e = Session::new(Document::from_text("fox fox fox"));
            if limited {
                within(&mut e, hit(4), "fox");
            } else {
                run(&mut e, "edit.find", json!({"text":"fox"}));
                e.find.results_revision = None;
                e.find.results.clear();
            }
            if !replace {
                action(&mut e, "caret.docStart");
            }
            let response = run(&mut e, "edit.replace", json!({"with":"owl"}));
            let next = if !replace {
                0
            } else if limited {
                8
            } else {
                4
            };
            assert_eq!(e.sel.ordered(), hit(next));
            assert_eq!(response["remaining"], 3 - i32::from(replace));
            let matches = if limited && !replace { vec![hit(4)] } else { vec![] };
            check(&mut e, &matches);
        }
    }
}

#[test]
fn edits_before_a_scope_follow_the_recorded_edit_even_after_moving_away() {
    for (op, args, expected) in
        [("text.delete", json!({}), hit(0)), ("text.insert", json!({"text":"! "}), hit(6)), ("text.newParagraph", json!({}), line(1, 4, 7))]
    {
        let mut e = scoped("fox fox fox", hit(4));
        if op == "text.delete" {
            pick(&mut e, line(0, 0, 4));
        } else {
            action(&mut e, "caret.docStart");
        }
        run(&mut e, op, args);
        check(&mut e, std::slice::from_ref(&expected));
        for (cmd, span) in [("edit.undo", hit(4)), ("edit.redo", expected)] {
            action(&mut e, "caret.docEnd");
            action(&mut e, cmd);
            check(&mut e, &[span]);
        }
    }
}

#[test]
fn scope_tracks_replaced_bytes_even_when_navigation_wraps() {
    let mut e = scoped("fox fox fox", line(0, 0, 7));
    check(&mut e, &[hit(0), hit(4)]);
    pick(&mut e, hit(0));
    run(&mut e, "edit.replace", json!({"with":"eagle"}));
    check(&mut e, &[hit(6)]);
    pick(&mut e, line(0, 0, 10));
    action(&mut e, "text.delete");
    cleared(&mut e);
    let mut e = scoped("fox fox", line(0, 3, 7));
    check(&mut e, &[hit(4)]);
    pick(&mut e, hit(4));
    run(&mut e, "edit.replace", json!({"with":"x"}));
    assert_eq!(e.sel.ordered(), hit(0));
    assert_eq!(e.find.results_selection, Some(line(0, 3, 5)));
    check(&mut e, &[]);
}

#[test]
fn repeated_content_requires_evidence_of_which_copy_survived() {
    for row in 0..2 {
        let mut e = scoped("fox\nfox", line(row, 0, 3));
        pick(&mut e, (Pos::body(0, 0), Pos::body(1, 0)));
        action(&mut e, "text.delete");
        if row == 1 {
            check(&mut e, &[hit(0)]);
        } else {
            cleared(&mut e);
        }
    }
    let mut e = scoped("fox fox", hit(4));
    let old = std::mem::replace(&mut e.doc, Document::from_text("fox"));
    e.touch();
    e.adjust_results_selection(&old, None, None, e.find.results_selection.clone());
    cleared(&mut e);
}

#[test]
fn reset_invalidates_only_the_body_and_only_on_success() {
    for locked in [true, false] {
        let mut e = scoped("fox fox", hit(0));
        action(&mut e, "caret.docStart");
        if locked {
            run(&mut e, "review.restrict", json!({"mode":"readOnly"}));
        }
        let depth = e.undo_depth();
        let result = e.run("document.setText", &json!({"text":if locked{"owl"}else{"fox fox"}}));
        assert_eq!(result.is_err(), locked);
        assert_eq!(depth, e.undo_depth());
        if locked {
            check(&mut e, &[hit(0)]);
        } else {
            cleared(&mut e);
        }
    }
    let mut e = Session::new(Document::from_text("fox"));
    let header = headline(&mut e);
    let depth = e.undo_depth();
    run(&mut e, "document.setText", json!({"text":"fox fox"}));
    assert_eq!(e.undo_depth(), depth + 1);
    for step in ["edit.undo", "edit.redo"] {
        within(&mut e, hit(0), "fox");
        check(&mut e, &[hit(0)]);
        action(&mut e, step);
        cleared(&mut e);
    }
    within(&mut e, header.clone(), "fox");
    for step in ["edit.undo", "edit.redo"] {
        check(&mut e, std::slice::from_ref(&header));
        action(&mut e, step);
    }
    check(&mut e, &[header]);
}

#[test]
fn scope_follows_a_cell_across_column_changes() {
    let mut e = super::s();
    run(&mut e, "insert.table", json!({"cols":2,"rows":1}));
    let cell = |col| {
        let at = |off| Pos::new(StoryRef::Body, Path(vec![0, 0, col, 0]), off);
        (at(0), at(3))
    };
    for (col, text) in [(0, "owl"), (1, "fox")] {
        goto(&mut e, &cell(col).0);
        type_in(&mut e, text);
    }
    within(&mut e, cell(1), "fox");
    check(&mut e, &[cell(1)]);
    for (after, expected) in [(1, 1), (0, 2)] {
        goto(&mut e, &cell(after).0);
        action(&mut e, "table.insertColumnRight");
        check(&mut e, &[cell(expected)]);
    }
    goto(&mut e, &cell(2).0);
    action(&mut e, "table.deleteColumn");
    cleared(&mut e);
}

#[test]
fn automatic_capitalization_has_a_separate_history_record() {
    let mut e = scoped("fox fox", hit(4));
    let depth = e.undo_depth();
    goto(&mut e, &hit(0).1);
    type_in(&mut e, " ");
    for (extra, offset) in [(2, 5), (1, 5), (0, 4)] {
        if extra < 2 {
            action(&mut e, "edit.undo");
        }
        assert_eq!(e.undo_depth(), depth + extra);
        check(&mut e, &[hit(offset)]);
    }
    assert_eq!(e.find.results_selection, Some(hit(4)));
}

#[test]
fn rollback_restores_scope_revision_and_any_joined_history_record() {
    for join in [false, true] {
        let mut e = scoped("fox fox", hit(0));
        if join {
            goto(&mut e, &hit(4).0);
            type_in(&mut e, "fox ");
        }
        check(&mut e, &[hit(0)]);
        let checkpoint = e.edit_snapshot();
        pick(&mut e, line(0, 0, 4));
        if join {
            e.join_next_undo();
        }
        action(&mut e, "text.delete");
        assert!(e.find.results_revision.is_none());
        cleared(&mut e);
        e.restore(checkpoint);
        assert!(e.find.results_revision.is_some());
        assert_eq!(e.find.results_selection, Some(hit(0)));
        check(&mut e, &[hit(0)]);
        if join {
            action(&mut e, "edit.undo");
            assert_eq!(e.find.results_selection, Some(hit(0)));
            check(&mut e, &[hit(0)]);
        }
    }
}
