use super::*;
use document::{Block, Path, Table};
use serde_json::Value;

fn act(edit: &mut Session, command: &str) -> Value {
    run(edit, command, json!({}))
}
fn type_at(edit: &mut Session, value: &str) {
    run(edit, "text.insert", json!({"text":value,"raw":true}));
}
fn grid(intro: bool, rows: usize, cols: usize, words: &[&str]) -> Session {
    let mut edit = s();
    if intro {
        type_at(&mut edit, "Plan");
    }
    run(&mut edit, "insert.table", json!({"rows":rows,"cols":cols}));
    for (i, word) in words.iter().enumerate() {
        if i != 0 {
            act(&mut edit, "text.tab");
        }
        type_at(&mut edit, word);
    }
    edit
}
const TWO: [&str; 4] = ["Kite", "Tent", "Lamp", "Rope"];
const NINE: [&str; 9] = ["Ash", "Elm", "Oak", "Pine", "Teak", "Birch", "Palm", "Cedar", "Yew"];
fn tables(edit: &Session) -> impl Iterator<Item = &Table> {
    edit.doc.body.iter().filter_map(|b| b.as_table())
}
fn contents(table: &Table, final_text: bool) -> Vec<String> {
    table
        .rows
        .iter()
        .flat_map(|r| &r.cells)
        .map(|c| c.blocks.iter().filter_map(|b| b.as_para()).map(|p| if final_text { p.final_text() } else { p.plain_text() }).collect())
        .collect()
}
fn cell_pos(path: &[u32], row: u32, col: u32, off: usize) -> Pos {
    Pos::new(StoryRef::Body, Path([path, &[row, col, 0]].concat()), off)
}
fn caret(edit: &mut Session, path: &[u32], row: u32, col: u32, offset: usize) {
    run(edit, "caret.set", json!({"pos":cell_pos(path,row,col,offset)}));
}
fn range(edit: &mut Session, row: (usize, usize), col: (usize, usize)) {
    crate::cmd::table::select_range(edit, StoryRef::Body, &Path(vec![1]), row, col).unwrap();
    assert_eq!(edit.cell_range().map(|r| (r.rows, r.cols)), Some((row, col)));
}
fn selected_table(edit: &Session) -> &Table {
    match edit.clipboard.as_ref().unwrap().blocks.as_slice() {
        [Block::Grid(table)] => table,
        _ => panic!("clipboard should contain exactly one table"),
    }
}

#[test]
fn table_commands_update_dimensions_and_disable_in_a_non_table_caret() {
    let mut edit = grid(false, 2, 3, &["seed", "leaf"]);
    assert!(edit.sel.drag.end.path.cell().is_some());
    act(&mut edit, "table.insertRowBelow");
    act(&mut edit, "table.insertColumnRight");
    let table = tables(&edit).next().unwrap();
    assert_eq!((table.rows.len(), table.cols()), (3, 4));
    act(&mut edit, "table.deleteTable");
    assert!(tables(&edit).next().is_none());
    assert!(edit.run("table.merge", &json!({})).is_err());
}

#[test]
fn inserted_rows_and_tab_carry_each_cell_font_to_typing() {
    let mut edit = grid(true, 2, 2, &TWO);
    for (i, value) in TWO.into_iter().enumerate() {
        run(&mut edit, "select.text", json!({"text":value}));
        run(&mut edit, "format.font", json!({"name":if i%2==0 {"Courier New"}else{"Georgia"}}));
        run(&mut edit, "format.size", json!({"size":18}));
        act(&mut edit, "format.bold");
    }
    let cell = |edit: &Session, r: usize, c: usize, word: &str| {
        let p = tables(edit).next().unwrap().rows[r].cells[c].blocks[0].as_para().unwrap();
        let properties = p.props_at(0);
        assert_eq!(p.plain_text(), word);
        assert_eq!(properties.font.as_deref(), Some(if c == 0 { "Courier New" } else { "Georgia" }));
        assert_eq!((properties.size, properties.bold), (Some(18.), Some(true)));
    };
    for (operation, source, added) in [("table.insertRowBelow", 0, 1), ("table.insertRowAbove", 2, 2)] {
        caret(&mut edit, &[1], source, 0, 1);
        act(&mut edit, operation);
        type_at(&mut edit, "red");
        act(&mut edit, "text.tab");
        type_at(&mut edit, "green");
        cell(&edit, added, 0, "red");
        cell(&edit, added, 1, "green");
    }
    caret(&mut edit, &[1], 3, 1, "Rope".len());
    act(&mut edit, "text.tab");
    type_at(&mut edit, "blue");
    cell(&edit, 4, 0, "blue");
}

#[test]
fn pointer_answers_and_published_hit_regions_agree_across_the_page() {
    use crate::cmd::{table_mouse, table_resize};
    use units::Rect;
    let mut edit = grid(false, 3, 3, &[]);
    let sheet = edit.layout();
    let page = &sheet.pages[0];
    let reach = 3.;
    let spots = table_mouse::spots(&sheet, &edit.doc, StoryRef::Body, 0, reach);
    let edges = table_resize::borders(&sheet, &edit.doc, 0, reach);
    let contains = |area: &Rect, x, y| area.x <= x && area.right() >= x && area.y <= y && area.bottom() >= y;
    let in_range = |target: &table_resize::ResizeTarget, x: f32, y: f32| match target.edge {
        table_resize::Edge::Line(table_resize::Axis::Across, i) => target.cols.get(i).is_some_and(|column| (column - x).abs() <= reach),
        table_resize::Edge::Line(table_resize::Axis::Down, i) => {
            target.rows.iter().find(|row| row.row == i).is_some_and(|row| (row.bottom - y).abs() <= reach)
        }
        table_resize::Edge::Corner => true,
    };
    let mut hits = [0; 2];
    let step = 3.7;
    for cy in 0..(page.body.bottom() / step).ceil() as usize {
        let y = 0.3 + cy as f32 * step;
        for cx in 0..(page.w / step).ceil() as usize {
            let x = 0.3 + cx as f32 * step;
            let spot = table_mouse::target_at(&sheet, &edit.doc, StoryRef::Body, 0, x, y, reach);
            let edge = table_resize::resize_target(&sheet, &edit.doc, 0, x, y, reach);
            let candidates = spots.iter().filter(|region| contains(&region.hitbox, x, y)).collect::<Vec<_>>();
            match spot {
                Some(actual) => {
                    hits[0] += 1;
                    assert!(candidates.iter().any(|found| found.target == actual), "{x} {y}");
                }
                None if edge.is_none() => assert!(candidates.is_empty(), "{x} {y}"),
                None => (),
            }
            match edge {
                Some(actual) => {
                    hits[1] += 1;
                    assert!(edges.iter().any(|(region, target)| *target == actual && contains(region, x, y)), "{x} {y}");
                }
                None => assert!(!edges.iter().any(|(region, target)| contains(region, x, y) && in_range(target, x, y)), "{x} {y}"),
            }
        }
    }
    assert!(hits.iter().all(|&n| n > 0));
}

#[test]
fn whole_table_copy_paste_and_cut_preserve_structure() {
    let mut edit = grid(true, 2, 2, &TWO);
    act(&mut edit, "table.selectTable");
    let result = act(&mut edit, "edit.copy");
    assert!(result["text"].as_str().unwrap().contains("Kite\tTent"));
    assert_eq!(contents(selected_table(&edit), false), TWO);
    act(&mut edit, "caret.docStart");
    act(&mut edit, "edit.paste");
    assert_eq!(tables(&edit).map(|t| contents(t, false)).collect::<Vec<_>>(), [TWO, TWO]);
    let mut edit = grid(true, 2, 2, &TWO);
    for restore in ["edit.undo", "edit.paste"] {
        act(&mut edit, "table.selectTable");
        act(&mut edit, "edit.cut");
        assert!(tables(&edit).next().is_none() && edit.sel.drag.end.path.cell().is_none());
        act(&mut edit, restore);
        assert_eq!(contents(tables(&edit).next().unwrap(), false), TWO);
    }

    let mut edit = grid(false, 2, 2, &["start"]);
    run(&mut edit, "select.all", json!({"whole":true}));
    act(&mut edit, "edit.copy");
    let table = edit.clipboard.as_ref().unwrap().blocks.iter().find_map(Block::as_table).unwrap();
    assert_eq!((table.rows.len(), table.cols()), (2, 2));
    assert_eq!(contents(table, false)[0], "start");
}

#[test]
fn a_linear_range_cuts_the_exact_fragments_from_different_cells() {
    for (cut, paste) in [("edit.cut", "edit.paste"), ("edit.spike", "edit.insertSpike")] {
        let mut edit = grid(false, 3, 3, &NINE);
        let anchor = cell_pos(&[0], 0, 1, 1);
        let focus = cell_pos(&[0], 1, 1, 3);
        edit.sel = crate::Selection::new(anchor, focus);
        edit.clear_column_block();
        act(&mut edit, cut);
        assert_eq!(contents(tables(&edit).next().unwrap(), false), ["Ash", "E", "", "", "k", "Birch", "Palm", "Cedar", "Yew"]);
        act(&mut edit, "caret.docEnd");
        act(&mut edit, paste);
        let inserted = body_texts(&edit);
        for word in ["lm", "Oak", "Pine", "Tea"] {
            assert!(inserted.contains(&word), "{inserted:?}");
        }
    }
}

#[test]
fn copying_or_cutting_rectangles_creates_a_table_of_the_selected_cells() {
    const REGIONS: [((usize, usize), (usize, usize)); 3] = [((1, 1), (0, 2)), ((0, 0), (0, 1)), ((1, 2), (1, 2))];
    for (row, col) in REGIONS {
        for cut in [false, true] {
            let mut edit = grid(true, 3, 3, &NINE);
            let mut kept = NINE;
            let mut selected = Vec::new();
            for r in row.0..=row.1 {
                for c in col.0..=col.1 {
                    selected.push(NINE[3 * r + c]);
                    if cut {
                        kept[3 * r + c] = "";
                    }
                }
            }
            range(&mut edit, row, col);
            act(&mut edit, if cut { "edit.cut" } else { "edit.copy" });
            let copy = selected_table(&edit);
            assert_eq!((copy.rows.len(), copy.grid.len()), (row.1 - row.0 + 1, col.1 - col.0 + 1));
            assert_eq!(contents(copy, false), selected);
            if cut {
                assert!(edit.sel.is_collapsed());
                assert_eq!(contents(tables(&edit).next().unwrap(), false), kept);
                act(&mut edit, "edit.undo");
                assert_eq!(contents(tables(&edit).next().unwrap(), false), NINE);
                range(&mut edit, row, col);
                act(&mut edit, "edit.cut");
            }
            act(&mut edit, "caret.docStart");
            act(&mut edit, "edit.paste");
            let tables = tables(&edit).map(|t| contents(t, false)).collect::<Vec<_>>();
            assert_eq!(tables.len(), 2);
            assert_eq!(tables[0], selected);
            assert_eq!(tables[1], kept);
        }
    }
}

#[test]
fn merged_cells_expand_the_rectangle_and_empty_cells_do_not_enter_the_spike() {
    let mut edit = grid(true, 3, 3, &NINE);
    range(&mut edit, (0, 0), (0, 1));
    act(&mut edit, "table.merge");
    range(&mut edit, (0, 1), (0, 0));
    act(&mut edit, "edit.copy");
    act(&mut edit, "edit.cut");
    let left = contents(tables(&edit).next().unwrap(), false);
    assert_eq!(left.len(), 8);
    assert_eq!(left[1], "Oak");
    assert_eq!(&left[2..4], ["", ""]);
    assert_eq!(&left[4..], ["Birch", "Palm", "Cedar", "Yew"]);

    for whole in [true, false] {
        let size = if whole { 1 } else { 2 };
        let mut edit = grid(true, size, size, &[]);
        if whole {
            act(&mut edit, "table.selectTable");
        } else {
            range(&mut edit, (0, 0), (0, 0));
            assert!(matches!(edit.run("edit.spike", &json!({})), Err(crate::CmdError::Disabled(_))));
        }
        act(&mut edit, "edit.copy");
        assert_eq!(contents(selected_table(&edit), false), [""]);
        act(&mut edit, "edit.cut");
        assert_eq!(tables(&edit).count(), usize::from(!whole));
        act(&mut edit, "edit.undo");
        assert_eq!(contents(tables(&edit).next().unwrap(), false), vec![""; size * size]);
    }
}

fn text_range(edit: &mut Session, path: &[u32], row: u32, col: u32, bytes: usize) {
    run(edit, "select.range", json!({"anchor":cell_pos(path,0,0,0),"focus":cell_pos(path,row,col,bytes)}));
    assert!(edit.cell_range().is_none());
}

#[test]
fn a_text_range_covering_every_cell_can_be_copied_or_saved_as_a_quick_part() {
    let mut edit = grid(true, 2, 2, &TWO);
    text_range(&mut edit, &[1], 1, 1, "Rope".len());
    assert_eq!(edit.selected_text(), "Kite\tTent\nLamp\tRope");
    act(&mut edit, "edit.copy");
    assert_eq!(contents(selected_table(&edit), false), TWO);
    run(&mut edit, "insert.quickParts", json!({"save":"List"}));
    act(&mut edit, "caret.docStart");
    run(&mut edit, "insert.quickParts", json!({"insert":"List"}));
    assert_eq!(tables(&edit).count(), 2);

    let mut edit = grid(true, 2, 2, &TWO);
    caret(&mut edit, &[1], 0, 0, "Kite".len());
    run(&mut edit, "insert.table", json!({"rows":2,"cols":1}));
    type_at(&mut edit, "east");
    act(&mut edit, "text.tab");
    type_at(&mut edit, "west");
    let (nested, _, _) = edit.sel.drag.end.path.cell().unwrap();
    assert_eq!(nested.0.len(), 4);
    text_range(&mut edit, &nested.0, 1, 0, "west".len());
    act(&mut edit, "edit.copy");
    assert_eq!(contents(selected_table(&edit), false), ["east", "west"]);
}

#[test]
fn table_cuts_respect_tracking_and_content_control_locks() {
    for whole in [true, false] {
        let choose = |edit: &mut Session| {
            if whole {
                act(edit, "table.selectTable");
            } else {
                range(edit, (1, 1), (0, 2));
            }
        };
        let mut edit = grid(true, 3, 3, &NINE);
        edit.doc.settings.track_changes = true;
        choose(&mut edit);
        act(&mut edit, "edit.cut");
        selected_table(&edit);
        let table = tables(&edit).next().unwrap();
        assert_eq!(contents(table, false), NINE);
        assert_eq!(contents(table, true), if whole { [""; 9] } else { ["Ash", "Elm", "Oak", "", "", "", "Palm", "Cedar", "Yew"] });
        act(&mut edit, "edit.undo");
        assert_eq!(contents(tables(&edit).next().unwrap(), true), NINE);

        let mut edit = grid(true, 3, 3, &NINE);
        run(&mut edit, "edit.find", json!({"text":"Teak"}));
        run(&mut edit, "developer.richText", json!({"tag":"Guard"}));
        run(&mut edit, "developer.properties", json!({"control":"Guard","lockDelete":true}));
        choose(&mut edit);
        let before = edit.doc.clone();
        assert!(edit.run("edit.cut", &json!({})).is_err());
        assert_eq!(edit.doc, before);
        assert!(edit.status.contains("can't be deleted"));
        selected_table(&edit);
    }
    let mut edit = s();
    type_at(&mut edit, "Map");
    for command in ["edit.cut", "edit.copy"] {
        assert!(edit.why_disabled(command).is_some());
    }
    run(&mut edit, "select.text", json!({"text":"Map"}));
    for command in ["edit.cut", "edit.copy"] {
        assert!(edit.why_disabled(command).is_none());
    }
}

#[test]
fn column_insertion_and_skipped_grid_columns_keep_cell_widths_synchronized() {
    let mut edit = grid(false, 2, 2, &[]);
    let previous = &tables(&edit).next().unwrap().grid;
    assert!(previous.iter().all(|&width| width > 0.));
    let total = previous.iter().sum::<f32>();
    act(&mut edit, "table.insertColumnRight");
    let after = tables(&edit).next().unwrap();
    assert!((total - after.grid.iter().sum::<f32>()).abs() < 0.5);
    assert_eq!(after.rows[0].cells.len(), after.grid.len());
    assert!(after.rows[0].cells.iter().zip(&after.grid).all(|(cell, &width)| (cell.props.width.unwrap_or(0.) - width).abs() < 0.01));

    let mut edit = grid(false, 2, 3, &[]);
    let index = edit.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
    let Block::Grid(table) = Arc::make_mut(&mut edit.doc.body[index]) else { panic!("expected a table at block {index}") };
    table.grid = vec![72., 95., 122.];
    table.rows[1].props.grid_before = 1;
    table.rows[1].cells.pop();
    crate::cmd::table::sync_cell_widths(table);
    assert_eq!(table.rows[1].cells.iter().map(|c| c.props.width.unwrap()).collect::<Vec<_>>(), [95., 122.]);
}
