use super::{run, table_from, table_texts};
use crate::Session;
use serde_json::json;
use skaf_docs_model::{Path, StoryRef, Table, props::VMerge};

fn grid(session: &mut Session) -> &mut Table {
    session.doc.table_mut(StoryRef::Body, &Path::top(0)).expect("fixture table")
}

fn join_first_column(session: &mut Session) {
    let rows = &mut grid(session).rows;
    rows[0].cells[0].props.vmerge = VMerge::Restart;
    rows[1].cells[0].props.vmerge = VMerge::Continue;
}

#[test]
fn rejecting_a_vertical_merge_preserves_each_history_branch() {
    let mut session = table_from("Route\tStop\nA\tPort\nB\tHill\nC\tLake");
    let rows = &mut grid(&mut session).rows;
    rows[1].cells[0].props.vmerge = VMerge::Restart;
    rows[2].cells[0].props.vmerge = VMerge::Continue;
    run(&mut session, "select.text", json!({"text":"Lake"}));
    run(&mut session, "text.insert", json!({"text":"Quay"}));
    let edited = session.doc.clone();
    run(&mut session, "edit.undo", json!({}));
    let saved = session.doc.clone();
    let cursor = session.sel.clone();
    let history = (session.dirty, session.undo_depth(), session.can_redo());
    assert!(session.can_redo());

    // All combinations must fail before the command changes selection or history.
    let explicit = (0..2).flat_map(|column| {
        [true, false]
            .into_iter()
            .flat_map(move |header| [true, false].map(|descending| json!({ "column":column,"descending":descending,"header":header })))
    });
    for request in explicit.chain(std::iter::once(json!({}))) {
        let message = session.run("table.sort", &request).unwrap_err().to_string();
        assert!(message.contains("vertically merged"), "{request} returned {message}");
        assert_eq!(saved, session.doc);
        assert_eq!(cursor, session.sel);
        assert_eq!(history, (session.dirty, session.undo_depth(), session.can_redo()));
    }
    run(&mut session, "edit.redo", json!({}));
    assert_eq!(edited, session.doc);
}

#[test]
fn a_refused_sort_does_not_turn_on_tracking_in_a_protected_document() {
    let mut session = table_from("Workshop\tThursday\n\tMonday");
    join_first_column(&mut session);
    run(&mut session, "select.text", json!({"text": "Thursday"}));
    session.doc.settings.protection = Some("trackedChanges".into());
    assert!(!session.doc.settings.track_changes);
    let original = session.doc.clone();

    let err = session.run("table.sort", &json!({"column": 1})).unwrap_err();
    assert!(err.to_string().contains("vertically merged"), "{err}");
    assert_eq!(session.doc, original);

    run(&mut session, "text.insert", json!({"text": "Saturday"}));
    assert!(session.doc.settings.track_changes);
    assert!(session.doc.revisions.len() > original.revisions.len());
}

#[test]
fn table_sort_keeps_horizontal_and_nested_merges() {
    for spans in [1, 2] {
        let mut session = table_from("Copper\nAluminium\nBrass");
        if spans == 2 {
            let table = grid(&mut session);
            table.grid = vec![80.0, 115.0];
            for cell in table.rows.iter_mut().map(|row| &mut row.cells[0]) {
                cell.props.span = spans;
                cell.props.width = Some(195.0);
            }
        }
        run(&mut session, "table.sort", json!({"header": false}));
        assert_eq!(table_texts(&session), [["Aluminium"], ["Brass"], ["Copper"]]);
        assert!(grid(&mut session).rows.iter().all(|row| row.cells[0].span() == spans as usize));
    }

    let mut details = table_from("Shipping label\nPacking slip");
    join_first_column(&mut details);
    grid(&mut details).rows[1].cells[0].blocks = vec![skaf_docs_model::para_block(skaf_docs_model::Paragraph::new())];
    let detail_block = details.doc.body[0].clone();

    let mut manifest = table_from("Seville\nBilbao");
    grid(&mut manifest).rows[0].cells[0].blocks.push(detail_block.clone());
    run(&mut manifest, "table.sort", json!({"header": false}));
    assert_eq!(table_texts(&manifest), [["Bilbao"], ["Seville"]]);
    let table = grid(&mut manifest);
    assert!(table.rows[0].cells[0].blocks.iter().all(|block| block.as_table().is_none()));
    let moved = table.rows[1].cells[0].blocks.iter().find(|block| block.as_table().is_some()).unwrap();
    assert_eq!(moved, &detail_block);
}
