//! Paragraph border commands honor cell ranges and grid topology.

use std::sync::Arc;

use serde_json::json;
use skaf_docs_model::props::{Border, BorderStyle, Borders, VMerge};
use skaf_docs_model::{Block, Cell, Document, Paragraph, Path, Pos, StoryRef, Table, para_block};

use crate::{Selection, Session};

const TOP: u8 = 1;
const LEFT: u8 = 2;
const BOTTOM: u8 = 4;
const RIGHT: u8 = 8;
const ALL: u8 = TOP | LEFT | BOTTOM | RIGHT;

fn fixture() -> Session {
    let mut grid = Table::new(3, 3, 300.0);
    for (index, cell) in grid.rows.iter_mut().flat_map(|row| &mut row.cells).enumerate() {
        *cell = Cell::with_text(&format!("Cell {}", index + 1));
    }
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(grid)), para_block(Paragraph::new())];
    let mut session = Session::new(doc);
    session.sel = Selection::caret(Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0]), 0));
    session
}

fn edit_grid(session: &mut Session) -> &mut Table {
    session.doc.table_mut(StoryRef::Body, &Path::top(0)).unwrap()
}

fn table(session: &Session) -> &Table {
    session.doc.body[0].as_table().unwrap()
}

fn cell(session: &Session, row: usize, col: usize) -> &Cell {
    &table(session).rows[row].cells[col]
}

fn sides(borders: Borders) -> [Option<Border>; 4] {
    [borders.outer[0], borders.outer[3], borders.outer[2], borders.outer[1]]
}

fn mask(borders: Borders) -> u8 {
    sides(borders)
        .into_iter()
        .zip([TOP, LEFT, BOTTOM, RIGHT])
        .filter_map(|(border, flag)| border.filter(|value| value.is_visible()).map(|_| flag))
        .fold(0, |a, b| a | b)
}

fn explicit(session: &Session, row: usize, col: usize) -> u8 {
    mask(cell(session, row, col).props.borders.unwrap_or_default())
}

fn presented(session: &Session, row: usize, col: usize) -> u8 {
    mask(skaf_docs_layout::cell_borders(&session.doc, table(session), row, col))
}

fn press(session: &mut Session, kind: &str) {
    session.run("para.borders", &json!({"kind": kind})).unwrap();
}

fn entire_table(session: &mut Session) {
    session.run("table.selectTable", &json!({})).unwrap();
}

fn choose(session: &mut Session, rows: (usize, usize), cols: (usize, usize)) {
    crate::cmd::table::select_range(session, StoryRef::Body, &Path::top(0), rows, cols).unwrap();
}

fn check_cells(session: &Session, expected: &[((usize, usize), u8)]) {
    for &((row, col), flags) in expected {
        assert_eq!(explicit(session, row, col), flags, "cell {row},{col}");
    }
}

fn plain_cells(session: &Session) {
    for cell in table(session).rows.iter().flat_map(|row| &row.cells) {
        for para in cell.blocks.iter().filter_map(|block| block.as_para()) {
            assert!(para.props.borders.is_none());
        }
    }
}

fn skip_first_in_middle_row(session: &mut Session) {
    let middle = &mut edit_grid(session).rows[1];
    middle.cells.remove(0);
    middle.props.grid_before = 1;
}

#[test]
fn selected_table_assigns_four_sides_without_paragraph_spacing() {
    let mut doc = fixture();
    entire_table(&mut doc);
    let before = doc.doc.clone();
    press(&mut doc, "all");
    for row in &table(&doc).rows {
        for cell in &row.cells {
            let borders = cell.props.borders.unwrap();
            assert_eq!(mask(borders), ALL);
            for side in sides(borders).into_iter().flatten() {
                assert_eq!((side.metrics.width, side.metrics.space), (0.5, 0.0));
            }
        }
    }
    plain_cells(&doc);
    doc.run("edit.undo", &json!({})).unwrap();
    assert_eq!(doc.doc, before);
}

#[test]
fn perimeter_and_intersections_apply_to_different_cell_edges() {
    let mut doc = fixture();
    choose(&mut doc, (0, 1), (0, 1));
    press(&mut doc, "outside");
    check_cells(
        &doc,
        &[((0, 0), TOP | LEFT), ((0, 1), TOP | RIGHT), ((1, 0), BOTTOM | LEFT), ((1, 1), BOTTOM | RIGHT), ((0, 2), LEFT), ((2, 0), TOP)],
    );
    assert!(cell(&doc, 2, 2).props.borders.is_none());
    press(&mut doc, "inside");
    check_cells(&doc, &[((0, 0), ALL), ((0, 1), ALL), ((1, 0), ALL), ((1, 1), ALL), ((0, 2), LEFT), ((2, 0), TOP), ((2, 2), 0)]);
    plain_cells(&doc);
}

#[test]
fn clearing_a_row_removes_shared_lines_on_both_neighbors() {
    let mut doc = fixture();
    entire_table(&mut doc);
    press(&mut doc, "all");
    choose(&mut doc, (1, 1), (0, 2));
    press(&mut doc, "none");
    for (row, edges) in [ALL & !BOTTOM, 0, ALL & !TOP].into_iter().enumerate() {
        for col in 0..3 {
            assert_eq!(explicit(&doc, row, col), edges);
        }
    }
}

#[test]
fn irregular_rows_split_outer_and_inner_edges_at_the_occupied_columns() {
    let mut doc = fixture();
    skip_first_in_middle_row(&mut doc);
    entire_table(&mut doc);
    for (kind, expected) in [("outside", [LEFT, RIGHT]), ("inside", [TOP | BOTTOM | RIGHT, TOP | LEFT | BOTTOM])] {
        press(&mut doc, "none");
        press(&mut doc, kind);
        check_cells(&doc, &[((1, 0), expected[0]), ((1, 1), expected[1])]);
    }
}

#[test]
fn single_edge_toggle_and_clear_override_invisible_and_visible_styles() {
    let mut doc = fixture();
    choose(&mut doc, (1, 1), (0, 2));
    for (kind, expected) in [("none", 0), ("bottom", BOTTOM), ("bottom", 0), ("all", ALL), ("none", 0)] {
        press(&mut doc, kind);
        for index in 0..3 {
            assert_eq!(explicit(&doc, 1, index), expected);
        }
    }
    for index in 0..3 {
        let nil_override = cell(&doc, 1, index).props.borders.unwrap();
        assert!(sides(nil_override).into_iter().all(|side| side.is_some_and(|stroke| !stroke.is_visible())));
    }
}

#[test]
fn caret_within_a_cell_uses_paragraph_borders() {
    let mut doc = fixture();
    press(&mut doc, "all");
    let first = cell(&doc, 0, 0);
    assert!(first.props.borders.is_none());
    assert!(first.blocks[0].as_para().unwrap().props.borders.is_some());
    for peer in table(&doc).rows.iter().flat_map(|row| &row.cells).skip(1) {
        assert!(peer.blocks[0].as_para().unwrap().props.borders.is_none());
    }
}

#[test]
fn a_style_line_counts_as_visible_for_the_first_toggle() {
    let mut doc = fixture();
    choose(&mut doc, (1, 1), (0, 2));
    let edge = |doc: &Session, col| (presented(doc, 1, col) & BOTTOM, presented(doc, 2, col) & TOP);
    for col in 0..3 {
        assert!(cell(&doc, 1, col).props.borders.is_none());
        assert_ne!(edge(&doc, col).0, 0);
    }
    for enabled in [false, true] {
        press(&mut doc, "bottom");
        for col in 0..3 {
            let expected = if enabled { (BOTTOM, TOP) } else { (0, 0) };
            assert_eq!(edge(&doc, col), expected);
            assert_ne!(presented(&doc, 1, col) & TOP, 0);
        }
    }
}

#[test]
fn disconnected_column_cells_each_have_a_perimeter_at_the_gap() {
    let mut doc = fixture();
    skip_first_in_middle_row(&mut doc);
    entire_table(&mut doc);
    press(&mut doc, "none");
    choose(&mut doc, (0, 2), (0, 0));
    for (kind, expected) in [("outside", ALL), ("inside", 0)] {
        press(&mut doc, "none");
        press(&mut doc, kind);
        check_cells(&doc, &[((0, 0), expected), ((2, 0), expected)]);
    }
}

#[test]
fn next_press_completes_partial_spanning_edges() {
    for clipped in [false, true] {
        let mut doc = fixture();
        let grid = edit_grid(&mut doc);
        let border = |visible| Border {
            style: if visible { BorderStyle::Single } else { BorderStyle::None },
            color: None,
            metrics: From::from((if visible { 0.5 } else { 0.0 }, 0.0)),
        };
        let upper = &mut grid.rows[0];
        upper.cells.truncate(1);
        upper.cells[0].props.span = 3;
        upper.cells[0].props.borders = Some(Borders { outer: [None, None, Some(border(false)), None], ..Default::default() });
        let lower = &mut grid.rows[1];
        if clipped {
            lower.cells.truncate(1);
            lower.props.grid_after = 2;
        }
        for (index, cell) in lower.cells.iter_mut().enumerate() {
            cell.props.borders = Some(Borders { outer: [Some(border(index == 0)), None, None, None], ..Default::default() });
        }
        choose(&mut doc, (0, 0), (0, 2));
        press(&mut doc, "bottom");
        assert_ne!(presented(&doc, 0, 0) & BOTTOM, 0);
        for col in 0..table(&doc).rows[1].cells.len() {
            assert_ne!(presented(&doc, 1, col) & TOP, 0);
        }
    }
}

#[test]
fn clearing_a_vertical_merge_updates_its_entire_footprint() {
    let mut doc = fixture();
    let grid = edit_grid(&mut doc);
    for (row, mode) in [VMerge::Restart, VMerge::Continue].into_iter().enumerate() {
        grid.rows[row].cells[1].props.vmerge = mode;
    }
    entire_table(&mut doc);
    press(&mut doc, "all");
    choose(&mut doc, (0, 0), (1, 1));
    press(&mut doc, "none");
    check_cells(&doc, &[((0, 1), 0), ((1, 1), 0)]);
    for (row, col, preserved) in [(1, 0, LEFT), (2, 1, BOTTOM)] {
        assert_ne!(explicit(&doc, row, col) & preserved, 0);
    }
}
