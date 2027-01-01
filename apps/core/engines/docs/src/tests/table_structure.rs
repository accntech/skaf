use super::*;
use document::{Block, ContentControl, Path, Table, props::VMerge};
fn click(session: &mut Session, id: &str) {
    run(session, id, json!({}));
}
fn type_text(session: &mut Session, value: &str) {
    run(session, "text.insert", json!({"text":value}));
}
fn grid(session: &mut Session) {
    run(session, "insert.table", json!({"rows":2,"cols":2}));
}
fn at(row: u32, col: u32) -> Pos {
    Pos::new(StoryRef::Body, Path(vec![0, row, col, 0]), 0)
}
fn table_parts(edit: &Session) -> impl Iterator<Item = &Table> {
    edit.doc.body.iter().filter_map(|b| b.as_table())
}

fn vertical_states(edit: &Session) -> Vec<Vec<VMerge>> {
    table_parts(edit).map(|table| table.rows.iter().map(|r| r.cells[0].props.vmerge).collect()).collect()
}

#[test]
fn deleting_selected_cells_shifts_each_row_and_undo_restores_the_grid() {
    let mut edit = table_from("A\tB\tC\nD\tE\tF");
    let initial = table_texts(&edit);
    run(&mut edit, "select.range", json!({"anchor":at(0,0),"focus":at(1,1)}));
    run(&mut edit, "table.deleteCells", json!({"selection":true}));
    assert_eq!(table_texts(&edit), [["C"], ["F"]]);
    click(&mut edit, "edit.undo");
    assert_eq!(table_texts(&edit), initial);

    click(&mut edit, "table.selectRow");
    assert!(edit.run("table.deleteCells", &json!({"selection":true})).is_err());
    assert_eq!(table_texts(&edit), initial);
}

#[test]
fn deleting_or_splitting_at_a_vertical_merge_keeps_valid_row_states() {
    for affected in [2, 3] {
        let mut edit = table_from("E1\tW1\nE2\tW2\nE3\tW3\nE4\tW4");
        run(&mut edit, "select.range", json!({"anchor":at(0,0),"focus":at(affected-1,0)}));
        click(&mut edit, "table.merge");
        let saved = vertical_states(&edit);
        for (method, pos, expect) in [
            (
                "table.deleteRow",
                at(0, 1),
                vec![if affected == 3 { vec![VMerge::Restart, VMerge::Continue, VMerge::None] } else { vec![VMerge::None; 3] }],
            ),
            (
                "table.splitTable",
                at(1, 1),
                vec![vec![VMerge::None], if affected == 3 { vec![VMerge::Restart, VMerge::Continue, VMerge::None] } else { vec![VMerge::None; 3] }],
            ),
        ] {
            run(&mut edit, "caret.set", json!({"pos":pos}));
            click(&mut edit, method);
            assert_eq!(vertical_states(&edit), expect);
            assert!(table_parts(&edit).flat_map(|t| &t.rows).all(|r| r.cells[1].props.vmerge == VMerge::None));
            click(&mut edit, "edit.undo");
            assert_eq!(vertical_states(&edit), saved);
        }
    }
}

#[test]
fn splitting_a_repeating_row_control_closes_and_reopens_it_without_duplicating_the_id() {
    let mut edit = table_from("A\tB\nC\tD\nE\tF\nG\tH");
    let Block::Grid(table) = Arc::make_mut(&mut edit.doc.body[0]) else { panic!("expected a table at the start of the document") };
    for (start, end, name, id) in [(0, 3, "container", 9), (1, 1, "nested", 10)] {
        table.rows[start].boundary.edit().open.push(ContentControl { id: Some(id), tag: name.into(), ..Default::default() });
        table.rows[end].boundary.edit().end_markers.add();
    }
    run(&mut edit, "caret.set", json!({"pos":at(2,0)}));
    click(&mut edit, "table.splitTable");
    let wraps = table_parts(&edit)
        .map(|t| {
            t.rows
                .iter()
                .map(|row| (row.boundary.markers().open.iter().map(|c| c.tag.as_str()).collect::<Vec<_>>(), row.boundary.markers().end_markers.raw()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(wraps, [vec![(vec!["container"], 0), (vec!["nested"], 2)], vec![(vec!["container"], 0), (vec![], 1)]]);
    assert_eq!(table_parts(&edit).nth(1).unwrap().rows[0].boundary.markers().open[0].id, None);
}

#[test]
fn a_tracked_table_border_change_can_be_rejected_and_recorded_again() {
    let mut edit = s();
    grid(&mut edit);
    run(&mut edit, "review.trackChanges", json!({"value":true}));
    run(&mut edit, "review.trackingOptions", json!({"trackFormatting":true}));
    let state = |edit: &Session| {
        let p = &table_parts(edit).next().unwrap().props;
        (p.borders.unwrap_or_default().outer[0].is_some(), p.fmt_change.is_some())
    };
    for (decision, expected) in [("review.rejectAll", (false, false)), ("review.acceptAll", (true, false))] {
        run(&mut edit, "table.borders", json!({"kind":"all"}));
        assert_eq!(state(&edit), (true, true));
        click(&mut edit, decision);
        assert_eq!(state(&edit), expected);
    }
}

fn staging(edit: &mut Session) {
    run(edit, "select.all", json!({"whole":false}));
}
fn entire_story(edit: &Session) {
    assert_eq!(edit.sel.ordered(), (edit.doc.start_of(StoryRef::Body), edit.doc.end_of(StoryRef::Body)));
    assert!(edit.column_selection.block().is_none());
}

#[test]
fn select_all_grows_through_the_grid_and_can_select_the_whole_story_directly() {
    let make = || {
        let mut edit = s();
        type_text(&mut edit, "Prologue");
        click(&mut edit, "text.newParagraph");
        grid(&mut edit);
        type_text(&mut edit, "Label");
        assert_eq!(edit.sel.drag.end.path.cell().map(|(_, r, c)| (r, c)), Some((0, 0)));
        edit
    };
    let mut edit = make();
    click(&mut edit, "select.all");
    entire_story(&edit);
    assert!(edit.selected_text().contains("Prologue") && edit.selected_text().contains("Label"));

    let mut edit = make();
    for (i, expected) in [((0, 0), (0, 0)), ((0, 0), (0, 1)), ((0, 1), (0, 1))].into_iter().enumerate() {
        staging(&mut edit);
        assert_eq!(edit.cell_range().map(|r| (r.rows, r.cols)), Some(expected));
        if i == 0 {
            assert_eq!(edit.selected_text(), "Label");
        }
    }
    for _ in 0..2 {
        staging(&mut edit);
        entire_story(&edit);
    }
    assert!(edit.selected_text().starts_with("Prologue"));

    let mut edit = make();
    click(&mut edit, "table.selectColumn");
    assert_eq!(edit.cell_range().map(|r| (r.rows, r.cols)), Some(((0, 1), (0, 0))));
    staging(&mut edit);
    assert_eq!(edit.cell_range().map(|r| (r.rows, r.cols)), Some(((0, 1), (0, 1))));

    let mut edit = s();
    grid(&mut edit);
    type_text(&mut edit, "Grid only");
    click(&mut edit, "select.paragraph");
    click(&mut edit, "select.extend");
    entire_story(&edit);
    let mut edit = s();
    grid(&mut edit);
    type_text(&mut edit, "Grid end");
    edit.doc.body.pop();
    for _ in 0..4 {
        staging(&mut edit);
    }
    assert!(edit.doc.end_of(StoryRef::Body).path.cell().is_some());
    entire_story(&edit);
    staging(&mut edit);
    entire_story(&edit);
}
