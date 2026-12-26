//! Test history by replaying editor actions. A visible document by itself
//! does not tell us whether a failed edit destroyed a future redo.
use super::*;
use serde_json::Value;

fn action(app: &mut Session, name: &str) -> Value {
    run(app, name, json!({}))
}
fn insert(app: &mut Session, content: &str) {
    run(app, "text.insert", json!({"text":content}));
}
fn document() -> Session {
    let mut app = s();
    insert(&mut app, "Map");
    insert(&mut app, " index");
    app
}
fn indent(app: &mut Session, n: usize) {
    run(app, "para.indents", json!({"left":n}));
}
fn offset(app: &Session) -> Option<f32> {
    app.doc.para_at(&Pos::body(0, 0)).unwrap().props.indent_left
}
fn inline_bold(app: &Session, at: usize) -> Option<bool> {
    app.doc.para_at(&Pos::body(0, 0)).unwrap().props_of_char(at).bold
}
fn line_two(app: &mut Session) {
    action(app, "text.newParagraph");
    insert(app, "Locator");
}
#[test]
fn consecutive_text_is_one_step_and_a_paragraph_splits_the_group() {
    let mut app = document();
    line_two(&mut app);
    assert_eq!(text(&app), "Map index\nLocator");
    for (command, expected) in [("edit.undo", "Map index\n"), ("edit.undo", "Map index"), ("edit.undo", ""), ("edit.redo", "Map index")] {
        action(&mut app, command);
        assert_eq!(text(&app), expected);
    }
}

#[test]
fn unchanged_input_does_not_invalidate_layout_or_evict_edits() {
    let mut app = s();
    let generation = app.rev();
    for (name, params) in [("text.backspace", json!({})), ("text.insert", json!({"text":""}))] {
        run(&mut app, name, params);
        assert_eq!((app.undo_depth(), app.rev(), app.dirty), (0, generation, false));
    }
    insert(&mut app, "Observe");
    assert_eq!((app.undo_depth(), app.dirty), (1, true));
    action(&mut app, "caret.docStart");
    for _ in 0..640 {
        action(&mut app, "text.backspace");
    }
    assert_eq!(app.undo_depth(), 1);
    action(&mut app, "edit.undo");
    assert_eq!(text(&app), "");
    assert!(app.can_redo());
    action(&mut app, "text.backspace");
    assert!(app.can_redo());
    action(&mut app, "edit.redo");
    assert_eq!(text(&app), "Observe");
}
#[test]
fn alignment_updates_a_saved_document_only_once() {
    for (mut app, align, expected) in [(s(), "left", 1), (document(), "center", 2)] {
        let args = json!({"value":align});
        run(&mut app, "para.align", args.clone());
        assert_eq!(app.undo_depth(), expected);
        app.dirty = false;
        let revision = app.rev();
        run(&mut app, "para.align", args);
        assert_eq!((app.rev(), app.dirty, app.undo_depth()), (revision, false, expected));
    }
}
#[test]
fn equal_snapshots_can_be_crossed_in_either_direction() {
    let mut app = document();
    app.checkpoint("recorded selection");
    for (cmd, depth) in [("edit.undo", 1), ("edit.redo", 2), ("edit.undo", 1), ("edit.undo", 0)] {
        action(&mut app, cmd);
        assert_eq!(app.undo_depth(), depth);
        assert_eq!(app.can_redo(), depth < 2);
        assert_eq!(text(&app), if depth == 0 { "" } else { "Map index" });
    }
}
#[test]
fn grouped_page_setup_starts_at_first_actual_change() {
    let mut app = document();
    let margins = |app: &Session| (app.doc.last_section.margin_left, app.doc.last_section.margin_top);
    let initial = margins(&app);
    let steps = [
        ("layout.orientation", json!({"value":"portrait"})),
        ("layout.margins", json!({"left":48})),
        ("layout.orientation", json!({"value":"portrait"})),
        ("layout.margins", json!({"top":52})),
    ];
    for (n, (command, args)) in steps.into_iter().enumerate() {
        if n > 0 {
            app.join_next_undo();
        }
        run(&mut app, command, args);
        assert_eq!(app.undo_depth(), 1 + usize::from(n > 0));
    }
    action(&mut app, "edit.undo");
    assert_eq!(margins(&app), initial);
    assert_eq!(text(&app), "Map index");
}
#[test]
fn inserting_after_undoing_caret_emphasis_uses_normal_weight() {
    let mut app = document();
    action(&mut app, "caret.docStart");
    action(&mut app, "format.bold");
    assert_eq!(app.undo_depth(), 2);
    action(&mut app, "edit.undo");
    insert(&mut app, "z");
    assert_eq!(inline_bold(&app, 0), None);
}
#[test]
fn history_labels_match_menu_order_and_each_step_can_be_redone() {
    let mut app = document();
    for name in ["select.all", "format.bold", "caret.docEnd"] {
        action(&mut app, name);
    }
    line_two(&mut app);
    let label = |id| app.registry.get(id).unwrap().label;
    let labels = ["Typing", label("text.newParagraph"), label("format.bold"), "Typing"];
    let history = action(&mut app, "edit.undoHistory");
    assert_eq!(history["depth"], labels.len());
    assert_eq!(history["undo"], json!(labels));
    assert_eq!(app.undo_history(), labels);
    let batch = run(&mut app, "edit.undoTo", json!({"count":3}));
    assert_eq!(batch["undone"], 3);
    assert_eq!(batch["depth"], 1);
    assert_eq!(app.undo_history(), ["Typing"]);
    assert_eq!(inline_bold(&app, 1), None);
    for state in ["Map index", "Map index\n", "Map index\nLocator"] {
        action(&mut app, "edit.redo");
        assert_eq!(text(&app), state);
    }
    let exhausted = run(&mut app, "edit.undoTo", json!({"count":1e300}));
    assert_eq!(exhausted["undone"], 4);
    assert!(!app.can_undo());
    assert_eq!(text(&app), "");
    assert!(app.run("edit.undoTo", &json!({"count":1})).is_err());
}
#[test]
fn invalid_batch_size_is_atomic_and_fractions_round_down() {
    let mut app = document();
    action(&mut app, "text.newParagraph");
    let saved = app.doc.clone();
    for input in
        [json!(null), json!({}), json!({"count":"2"}), json!({"count":[2]}), json!({"count":-7}), json!({"count":-1e308}), json!({"count":0})]
    {
        assert!(app.run("edit.undoTo", &input).is_err(), "{input:?}");
        assert_eq!(app.undo_depth(), 2);
        assert_eq!(app.doc, saved);
    }
    assert_eq!(run(&mut app, "edit.undoTo", json!({"count":1.95}))["undone"], 1);
    assert_eq!(text(&app), "Map index");
}

#[test]
fn a_drag_merges_its_frames_but_keeps_the_previous_drag_independent() {
    let mut app = document();
    for (join, value) in [(false, 6), (false, 12), (true, 20), (true, 34)] {
        if join {
            app.join_next_undo();
        }
        indent(&mut app, value);
    }
    assert_eq!(offset(&app), Some(34.));
    for (cmd, x) in [("edit.undo", Some(6.)), ("edit.undo", None), ("edit.redo", Some(6.)), ("edit.redo", Some(34.))] {
        action(&mut app, cmd);
        assert_eq!(offset(&app), x);
        assert_eq!(text(&app), "Map index");
    }
}

#[test]
fn restoring_a_snapshot_discards_the_branch_and_restores_selection_and_redo() {
    let mut app = document();
    line_two(&mut app);
    action(&mut app, "edit.undo");
    assert!(app.can_redo());
    app.dirty = false;
    let reference = app.doc.clone();
    let caret = app.sel.clone();
    let labels = app.undo_labels();
    let revision = app.rev();
    let point = app.edit_snapshot();
    assert_eq!(point.doc(), &reference);
    assert_eq!(point.undo_depth(), 2);
    assert!(!point.dirty());
    action(&mut app, "select.all");
    action(&mut app, "format.bold");
    assert_ne!(app.doc, reference);
    assert_eq!(app.undo_depth(), 3);
    assert!(!app.can_redo());
    app.restore(point);
    assert_eq!(app.doc, reference);
    assert_eq!(app.sel, caret);
    assert_eq!(app.undo_labels(), labels);
    assert!(app.can_redo() && app.rev() > revision && !app.dirty);
    action(&mut app, "edit.redo");
    assert_eq!(text(&app), "Map index\nLocator");
}

#[test]
fn restoring_an_unfinished_action_keeps_its_join_policy() {
    let mut app = document();
    let saved = app.edit_snapshot();
    action(&mut app, "para.alignCenter");
    app.restore(saved);
    insert(&mut app, " updated");
    assert_eq!(app.undo_depth(), 1);
    indent(&mut app, 15);
    app.join_next_undo();
    let saved = app.edit_snapshot();
    indent(&mut app, 35);
    app.restore(saved);
    indent(&mut app, 45);
    assert_eq!(app.undo_depth(), 2);
    action(&mut app, "edit.undo");
    assert_eq!(offset(&app), None);
}

const LIMIT: usize = 500;
fn full() -> Session {
    let mut app = document();
    for n in 1..=600 {
        indent(&mut app, n);
    }
    assert_eq!(app.undo_depth(), LIMIT);
    app
}
fn unwind(mut app: Session) -> Vec<(String, Option<f32>)> {
    let mut frames = Vec::new();
    while app.can_undo() {
        let description = app.undo_label().unwrap().to_owned();
        app.undo();
        frames.push((description, offset(&app)));
    }
    frames
}
#[test]
fn truncation_and_restore_preserve_the_oldest_reachable_state() {
    let mut reference = full();
    assert_eq!(reference.undo_history().len(), crate::UNDO_LIST_MAX);
    assert_eq!(action(&mut reference, "edit.undoHistory")["undo"].as_array().unwrap().len(), crate::UNDO_LIST_MAX);
    let states = unwind(reference);
    assert_eq!(states.len(), LIMIT);
    assert_eq!(states.last().unwrap().1, Some(100.));
    for count in [0, 1, 2, 4, 5, 9] {
        let mut app = full();
        let saved = app.edit_snapshot();
        if count == 0 {
            app.push_undo("AutoCorrect", app.doc.clone(), app.sel.clone());
        }
        if count == 5 {
            assert!(app.run("para.align", &json!({"value":"invalid"})).is_err());
        }
        for _ in 0..count {
            run(&mut app, "insert.table", json!({"rows":1,"cols":1}));
            assert_eq!(app.undo_label(), Some("Table"));
            assert_eq!(app.undo_depth(), LIMIT);
        }
        app.restore(saved);
        assert_eq!(unwind(app), states);
    }
    let mut rejected = full();
    assert!(rejected.run("para.align", &json!({"value":"invalid"})).is_err());
    assert_eq!(unwind(rejected), states);
}
#[test]
fn invalid_commands_leave_redo_intact() {
    for (name, args) in [("para.align", json!({"value":"invalid"})), ("text.insert", json!({}))] {
        let mut app = document();
        action(&mut app, "edit.undo");
        assert!(app.can_redo());
        assert!(app.run(name, &args).is_err());
        assert!(app.can_redo() && !app.can_undo());
        action(&mut app, "edit.redo");
        assert_eq!(text(&app), "Map index");
    }
}

fn restricted(undo: bool) -> Session {
    let mut app = document();
    for n in 1..=LIMIT - 4 {
        indent(&mut app, n);
    }
    run(&mut app, "review.restrict", json!({"mode":"comments"}));
    for label in ["first note", "second note"] {
        run(&mut app, "review.newComment", json!({"text":label}));
    }
    if undo {
        app.undo();
    }
    app
}
#[test]
fn denied_nested_inspector_restores_every_history_record() {
    for undo in [true, false] {
        let mut app = restricted(undo);
        let mut expected = restricted(undo);
        let check = |session: &Session| {
            assert_eq!(session.undo_labels().len(), LIMIT - usize::from(undo));
            assert_eq!(session.redo_label(), undo.then(|| session.registry.get("review.newComment").unwrap().label));
        };
        check(&app);
        let rejected = app.run("file.inspect", &json!({"remove":["comments","revisions"]}));
        assert!(matches!(rejected, Err(crate::CmdError::Disabled(_))));
        check(&app);
        while expected.can_redo() {
            assert!(app.can_redo());
            app.redo();
            expected.redo();
        }
        loop {
            assert_eq!(app.undo_labels(), expected.undo_labels());
            let normalize = |session: &Session| {
                let mut copy = session.doc.clone();
                for comment in copy.comments.values_mut() {
                    comment.date.clear();
                    comment.date_utc = None;
                }
                copy
            };
            assert_eq!(normalize(&app), normalize(&expected));
            if !expected.can_undo() {
                break;
            }
            app.undo();
            expected.undo();
        }
    }
}

#[test]
fn a_preview_can_displace_the_entire_original_stack() {
    let mut trial = full();
    let restore = trial.edit_snapshot();
    for i in 1..=LIMIT + 3 {
        indent(&mut trial, i);
    }
    trial.restore(restore);
    assert_eq!(offset(&trial), Some(600.));
    assert_eq!(unwind(trial), unwind(full()));
}
