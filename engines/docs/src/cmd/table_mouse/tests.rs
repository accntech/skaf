//! Mouse hit targets, table selections, and edit behavior at the command boundary.
use super::*;
use serde_json::json;
use skaf_docs_model::{
    Block, Paragraph,
    props::{Align, TableFloat},
};
use std::sync::Arc;

mod geometry;
mod selection;

fn issue(s: &mut Session, id: &str, args: Value) -> Value {
    s.run(id, &args).unwrap_or_else(|error| panic!("{id}: {error:?}"))
}

fn perform(s: &mut Session, id: &str) -> Value {
    issue(s, id, json!({}))
}

fn add_grid(s: &mut Session, rows: usize, columns: usize) {
    issue(s, "insert.table", json!({"rows":rows,"cols":columns}));
}

fn sample(rows: usize, columns: usize, rtl: bool) -> Session {
    let mut s = Session::new(Document::new());
    add_grid(&mut s, rows, columns);
    if rtl {
        issue(&mut s, "table.rtl", json!({"value":true}));
    }
    s
}

fn with_lead(rows: usize, columns: usize) -> Session {
    let mut s = Session::new(Document::from_text("Opening"));
    perform(&mut s, "caret.docEnd");
    perform(&mut s, "text.newParagraph");
    add_grid(&mut s, rows, columns);
    populate(&mut s, rows, columns);
    s
}

fn path(s: &Session) -> Path {
    Path::top(s.doc.body.iter().position(|block| block.as_table().is_some()).unwrap())
}

fn grid(s: &Session) -> &Table {
    s.doc.body.iter().find_map(|block| block.as_table()).unwrap()
}

fn place(s: &Session, row: usize, cell: usize, off: usize) -> Pos {
    let mut path = path(s);
    path.0.extend([row as u32, cell as u32, 0]);
    Pos::new(StoryRef::Body, path, off)
}

fn type_word(s: &mut Session, text: &str) {
    issue(s, "text.insert", json!({"text":text}));
}

fn populate(s: &mut Session, rows: usize, columns: usize) {
    for r in 0..rows {
        for c in 0..columns {
            s.sel = Selection::caret(place(s, r, c, 0));
            type_word(s, &label(r, c));
        }
    }
}

fn label(r: usize, c: usize) -> String {
    format!("R{r}C{c}")
}

fn contents(s: &Session, r: usize, c: usize) -> &Paragraph {
    s.doc.para_at(&place(s, r, c, 0)).unwrap()
}

fn bold(s: &Session, r: usize, c: usize) -> bool {
    let para = contents(s, r, c);
    match para.is_empty() {
        true => para.mark.bold.unwrap_or_default(),
        false => para.runs.iter().all(|run| run.props.bold.unwrap_or_default()),
    }
}

fn italic(s: &Session, r: usize, c: usize) -> bool {
    contents(s, r, c).runs.iter().all(|run| run.props.italic == Some(true))
}

fn bounds(s: &mut Session, table: &Path, r: usize, c: usize) -> Rect {
    s.layout().pages[0]
        .items
        .iter()
        .find_map(|entry| match entry {
            Placed::Cell { rect, table: owner, row, cell, .. } if owner == table && *row == r && *cell == c => Some(*rect),
            _ => None,
        })
        .expect("laid out cell")
}

fn box_at(s: &mut Session, r: usize, c: usize) -> Rect {
    bounds(s, &path(s), r, c)
}

fn middle(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

fn hit(s: &mut Session, (x, y): (f32, f32)) -> Option<Spot> {
    target_at(&s.layout(), &s.doc, StoryRef::Body, 0, x, y, REACH).map(|target| target.action)
}

fn press(s: &mut Session, id: &str, (x, y): (f32, f32)) {
    issue(s, id, json!({"page":0,"x":x,"y":y}));
}

fn gesture(s: &mut Session, id: &str, (x, y): (f32, f32), (to_x, to_y): (f32, f32)) {
    issue(s, id, json!({"page":0,"x":x,"y":y,"toX":to_x,"toY":to_y}));
}

fn span(s: &Session) -> Option<((usize, usize), (usize, usize), bool)> {
    s.cell_range().map(|range| (range.rows, range.cols, range.stream))
}

fn mouse_caret(s: &mut Session, at: Pos, extend: bool) {
    issue(s, "caret.set", json!({"pos":at,"extend":extend}));
}

fn close_number(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.5, "{actual} should be near {expected}");
}
