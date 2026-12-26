use super::*;

fn whole_cell(s: &mut Session, row: usize, col: usize, method: &str) {
    let b = cell(s, row, col);
    if method == "arrow" {
        run(s, "table.selectAt", json!({"page":0,"x":b.x+4.5,"y":center(b).1}));
    } else {
        click(s, center(b), false);
        if method == "triple" {
            run(s, "select.paragraph", json!({"cell":true}));
        } else {
            command(s, "table.selectCell");
        }
    }
    assert!(s.cell_range().is_some());
}

fn segments(model: &Table) -> Vec<Vec<usize>> {
    model.rows.iter().map(|r| r.cells.iter().map(Cell::span).collect()).collect()
}

#[test]
fn jagged_resize_stays_local_for_all_three_cell_selection_methods() {
    for method in ["ribbon", "arrow", "triple"] {
        for left in [true, false] {
            let mut s = scene(3, 3);
            let before = table(&s).clone();
            let row = [0, 1, 2].map(|c| cell(&mut s, 1, c));
            let picked = row[1];
            whole_cell(&mut s, 1, 1, method);
            x_drag(&mut s, if left { picked.x } else { picked.right() }, picked, 30.);
            let changes = if left { [30., -30., 0.] } else { [0., 30., -30.] };
            for (col, (original, delta)) in row.iter().zip(changes).enumerate() {
                near(cell(&mut s, 1, col).w, original.w + delta, 1.);
                for r in [0, 2] {
                    let same = cell(&mut s, r, col);
                    near(same.x, original.x, 0.5);
                    near(same.w, original.w, 0.5);
                }
            }
            near(cell(&mut s, 1, 2).right(), row[2].right(), 0.5);
            if method == "arrow" && !left {
                let file = crate::io::save_bytes("step-width.docx", &s.doc).unwrap();
                let mut reopened = Session::new(crate::io::open_bytes("step-width.docx", &file).unwrap());
                assert_eq!(segments(table(&s)), segments(table(&reopened)));
                for col in 0..3 {
                    near(cell(&mut reopened, 1, col).w, cell(&mut s, 1, col).w, 1.);
                }
            }
            command(&mut s, "edit.undo");
            assert_eq!(table(&s), &before);
        }
    }
}

#[test]
fn caret_and_text_selection_do_not_turn_a_whole_column_resize_into_a_row_resize() {
    for style in ["caret", "other", "all text", "range"] {
        let mut s = scene(3, 3);
        let target = cell(&mut s, 1, 1);
        click(&mut s, center(target), false);
        if style == "other" {
            whole_cell(&mut s, 2, 2, "arrow");
        } else if matches!(style, "all text" | "range") {
            run(&mut s, "text.insert", json!({"text":"Note"}));
            run(&mut s, "select.text", json!({"text":"Note"}));
            if style == "range" {
                let selection = s.sel.clone();
                run(&mut s, "select.range", json!({"anchor":selection.drag.start,"focus":selection.drag.end}));
            }
            assert!(s.cell_range().is_none());
        }
        let target = cell(&mut s, 1, 1);
        x_drag(&mut s, target.right(), target, 28.);
        for r in 0..3 {
            near(cell(&mut s, r, 1).w, target.w + 28., 1.);
        }
    }
}

#[test]
fn selecting_multiple_cells_resizes_only_their_rows_until_dragging_another_row() {
    let mut s = scene(3, 3);
    let before = table(&s).clone();
    let a = cell(&mut s, 1, 1);
    let b = cell(&mut s, 2, 1);
    let right = cell(&mut s, 1, 2);
    click(&mut s, center(a), false);
    click(&mut s, center(b), true);
    assert!(s.cell_range().is_some());
    x_drag(&mut s, a.right(), a, 30.);
    for r in [1, 2] {
        near(cell(&mut s, r, 1).w, a.w + 30., 1.);
        near(cell(&mut s, r, 2).w, right.w - 30., 1.);
    }
    near(cell(&mut s, 0, 1).right(), a.right(), 0.5);
    assert_eq!(table(&s).grid.len(), 4);
    let spans = segments(table(&s));
    assert_eq!(spans[0], [1, 1, 2]);
    assert_eq!(spans[2], [1, 2, 1]);
    let first = cell(&mut s, 0, 0);
    x_drag(&mut s, first.right(), first, -10.);
    near(cell(&mut s, 1, 0).w, first.w - 10., 1.);
    command(&mut s, "edit.undo");
    command(&mut s, "edit.undo");
    assert_eq!(table(&s), &before);
}

#[test]
fn row_local_resizing_preserves_a_neighbor_with_missing_leading_cells() {
    let mut s = scene(2, 3);
    let grid = edit(&mut s);
    grid.grid = vec![100.; 3];
    grid.rows[1].props.grid_before = 1;
    grid.rows[1].cells.pop();
    crate::cmd::table::sync_cell_widths(grid);
    s.touch();
    let target = cell(&mut s, 0, 1);
    let adjacent = [cell(&mut s, 1, 0), cell(&mut s, 1, 1)];
    whole_cell(&mut s, 0, 1, "ribbon");
    x_drag(&mut s, target.right(), target, 15.);
    near(cell(&mut s, 0, 1).w, target.w + 15., 1.);
    for (c, original) in adjacent.iter().enumerate() {
        let now = cell(&mut s, 1, c);
        near(now.x, original.x, 0.5);
        near(now.w, original.w, 0.5);
    }
    assert_eq!(table(&s).rows[1].first_grid(), 1);
}

#[test]
fn merged_cells_hide_internal_edges_or_keep_unmerged_row_edges() {
    let mut s = scene(2, 2);
    let a = cell(&mut s, 0, 0);
    run(&mut s, "table.eraser", json!({"page":0,"x":a.right(),"y":center(a).1}));
    let merged = cell(&mut s, 0, 0);
    assert_ne!(edge(&mut s, (a.right(), center(merged).1)), Some(Edge::Line(crate::cmd::table_resize::Axis::Across, 1)));
    let b = cell(&mut s, 1, 0);
    assert_eq!(edge(&mut s, (b.right(), center(b).1)), Some(Edge::Line(crate::cmd::table_resize::Axis::Across, 1)));

    let mut s = scene(3, 2);
    let left = cell(&mut s, 0, 0);
    let top = cell(&mut s, 0, 1);
    let second = cell(&mut s, 1, 1);
    run(&mut s, "table.eraser", json!({"page":0,"x":center(left).0,"y":left.bottom()+0.5}));
    assert_eq!(table(&s).rows[1].cells[0].props.vmerge, VMerge::Continue);
    for (index, bounds) in [(0, top), (1, second)] {
        assert_eq!(edge(&mut s, (center(bounds).0, bounds.bottom() + 1.)), Some(Edge::Line(crate::cmd::table_resize::Axis::Down, index)));
    }
    resize(&mut s, (center(top).0, top.bottom() + 1.), (0., 22.), (false, false));
    near(cell(&mut s, 0, 1).h, top.h + 22., 0.1);
    near(cell(&mut s, 1, 1).h, second.h, 0.1);
    assert!(table(&s).rows[1].props.height.is_none());
}

#[test]
fn moving_a_shared_border_through_a_vertical_merge_changes_all_rows() {
    let mut s = scene(3, 3);
    let upper = cell(&mut s, 0, 1);
    let lower = cell(&mut s, 1, 1);
    click(&mut s, center(upper), false);
    click(&mut s, center(lower), true);
    command(&mut s, "table.merge");
    let one = cell(&mut s, 1, 2);
    let two = cell(&mut s, 2, 2);
    click(&mut s, center(one), false);
    click(&mut s, center(two), true);
    x_drag(&mut s, one.x, one, 19.);
    assert_eq!(table(&s).grid.len(), 3);
    near(cell(&mut s, 0, 2).x, one.x + 19., 1.);
}

#[test]
fn triple_click_only_selects_the_whole_cell_in_the_final_paragraph() {
    for last in [true, false] {
        let mut s = scene(3, 3);
        let bounds = cell(&mut s, 1, 1);
        click(&mut s, center(bounds), false);
        run(&mut s, "text.insert", json!({"text":"Top"}));
        command(&mut s, "text.newParagraph");
        run(&mut s, "text.insert", json!({"text":"Bottom"}));
        let label = if last { "Bottom" } else { "Top" };
        run(&mut s, "select.text", json!({"text":label}));
        command(&mut s, "select.paragraph");
        assert!(s.cell_range().is_none());
        run(&mut s, "select.text", json!({"text":label}));
        run(&mut s, "select.paragraph", json!({"cell":true}));
        assert_eq!(s.cell_range().is_some(), last);
        let current = cell(&mut s, 1, 1);
        x_drag(&mut s, current.right(), current, 25.);
        near(cell(&mut s, 0, 1).w, current.w + if last { 0. } else { 25. }, 1.);
    }
}
