//! Resizing behavior through page coordinates and persisted grid values.
use super::*;
use serde_json::json;

mod dimensions;
mod floating;
mod rows;

#[test]
fn maximum_grid_keeps_its_last_visible_edge() {
    let width = 12.;
    let table = Table::new(1, MAX_COLS, MAX_COLS as f32 * width);
    let cells: Vec<_> = (0..MAX_COLS).map(|cell| DrawnCell { rect: Rect::new(cell as f32 * width, 0., width, 12.), row: 0, cell }).collect();
    let (columns, rows) = measure_geometry(&table, &cells).unwrap();
    assert_eq!(columns.len(), MAX_COLS + 1);
    assert_eq!(rows[0].visible_edges.count_ones() as usize, MAX_COLS + 1);
    assert_ne!(rows[0].visible_edges & (1u64 << MAX_COLS), 0);
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|error| panic!("{id} failed {error:?}"))
}

fn command(s: &mut Session, id: &str) -> Value {
    run(s, id, json!({}))
}

fn scene(rows: usize, columns: usize) -> Session {
    let mut s = Session::new(Document::new());
    run(&mut s, "insert.table", json!({"rows":rows,"cols":columns}));
    s
}

fn loc(s: &Session) -> Path {
    Path::top(s.doc.body.iter().position(|block| block.as_table().is_some()).unwrap())
}

fn table(s: &Session) -> &Table {
    s.doc.table(StoryRef::Body, &loc(s)).unwrap()
}

fn edit(s: &mut Session) -> &mut Table {
    let route = loc(s);
    s.doc.table_mut(StoryRef::Body, &route).unwrap()
}

fn drawn(s: &mut Session, r: usize, c: usize) -> (usize, Rect) {
    s.layout()
        .pages
        .iter()
        .enumerate()
        .find_map(|(page, view)| {
            view.items.iter().find_map(|item| match item {
                Placed::Cell { rect, row, cell, .. } if *row == r && *cell == c => Some((page, *rect)),
                _ => None,
            })
        })
        .unwrap()
}

fn cell(s: &mut Session, row: usize, col: usize) -> Rect {
    drawn(s, row, col).1
}

fn center(bounds: Rect) -> (f32, f32) {
    (bounds.x + bounds.w / 2., bounds.y + bounds.h / 2.)
}

fn near(actual: f32, expected: f32, error: f32) {
    assert!((actual - expected).abs() < error, "{actual} versus {expected}");
}

fn resize(s: &mut Session, (x, y): (f32, f32), (dx, dy): (f32, f32), keys: (bool, bool)) {
    run(s, "table.resizeDrag", json!({"page":0,"x":x,"y":y,"toX":x+dx,"toY":y+dy,"ctrl":keys.0,"shift":keys.1}));
}

fn x_drag(s: &mut Session, x: f32, row: Rect, offset: f32) {
    resize(s, (x, center(row).1), (offset, 0.), (false, false));
}

fn edge(s: &mut Session, (x, y): (f32, f32)) -> Option<Edge> {
    resize_target(&s.layout(), &s.doc, 0, x, y, REACH).map(|event| event.edge)
}

fn click(s: &mut Session, (x, y): (f32, f32), extend: bool) {
    run(s, "caret.set", json!({"page":0,"x":x,"y":y,"extend":extend}));
}

fn border_handle(left: f32, right: f32, bottom: f32, rtl: bool) -> (f32, f32) {
    let dist = 1. + HANDLE / 2.;
    (if rtl { left - dist } else { right + dist }, bottom + dist)
}

#[test]
fn a_dragged_row_adds_only_its_new_boundaries_and_invalid_edits_are_atomic() {
    let mut table = Table::new(128, 2, 100.);
    regrid(&mut table, &[0., 50., 100.], &[(0, vec![22., 78.])]).unwrap();
    assert_eq!(table.grid, [22., 28., 50.]);
    let widths = |row: usize| [table.rows[row].cells[0].span(), table.rows[row].cells[1].span()];
    assert_eq!(widths(0), [1, 2]);
    for row in 1..table.rows.len() {
        assert_eq!(widths(row), [2, 1]);
    }

    let unchanged = table.clone();
    assert!(regrid(&mut table, &[0., 22., 50., 100.], &[(0, vec![f32::NAN, 78.])]).is_err());
    assert_eq!(table, unchanged);
}
