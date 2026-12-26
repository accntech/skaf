use super::*;
use serde_json::json;
use skaf_docs_model::Document;

struct Sheet(Session);
impl Sheet {
    fn grid(rows: usize, cols: usize) -> Self {
        let mut editor = Session::new(Document::new());
        editor.run("insert.table", &json!({"rows":rows,"cols":cols})).unwrap();
        Self(editor)
    }
    fn at(&mut self, row: usize, col: usize) -> Rect {
        let doc = self.0.layout();
        tiles(&doc, 0).find(|t| t.at == (row, col)).unwrap().bounds
    }
    fn table(&self) -> &Table {
        self.0.doc.body.iter().find_map(|block| block.as_table()).unwrap()
    }
    fn shape(&self) -> Vec<Vec<usize>> {
        self.table().rows.iter().map(|row| row.cells.iter().map(Cell::span).collect()).collect()
    }
    fn mode(&self, r: usize, c: usize) -> VMerge {
        self.table().rows[r].cells[c].props.vmerge
    }
    fn draw(&mut self, a: (f32, f32), b: (f32, f32)) -> CmdResult {
        self.0.run("table.draw", &json!({"page":0,"x0":a.0,"y0":a.1,"x1":b.0,"y1":b.1}))
    }
    fn across(&mut self, r: Rect, y: f32) {
        self.draw((r.right() - 1., y), (r.x + 1., y)).unwrap();
    }
    fn erase(&mut self, x: f32, y: f32) {
        self.0.run("table.eraser", &json!({"page":0,"x":x,"y":y})).unwrap();
    }
    fn join_down(&mut self, col: usize) {
        let r = self.at(0, col);
        self.erase(r.x + 0.5 * r.w, r.bottom() + 0.5);
    }
    fn undo(&mut self, n: usize) {
        for _ in 0..n {
            self.0.run("edit.undo", &json!({})).unwrap();
        }
    }
}

#[test]
fn drag_size_indent_and_invalid_gestures() {
    let mut page = Sheet(Session::new(Document::from_text("Illustrations")));
    let before = page.0.doc.body.clone();
    let layout = page.0.layout();
    let bounds = layout.pages[0].body;
    let start = (bounds.x + 37., bounds.y + 2.);
    page.draw(start, (start.0 + 202., start.1 + 53.)).unwrap();
    let table = page.table();
    assert_eq!(page.shape(), [vec![1]]);
    assert_eq!(table.props.width, Some(202.));
    assert_eq!(table.rows[0].props.height, Some(53.));
    assert!((table.props.indent.unwrap() - 37.).abs() < 0.5);
    assert!(page.0.sel.drag.end.path.cell().is_some());
    let first = page.at(0, 0);
    assert!((first.w - 202.).abs() < 1. && first.h >= 52.5);
    page.undo(1);
    assert_eq!(page.0.doc.body, before);
    assert!(page.draw(start, (start.0 + 2., start.1 + 7.)).is_err());
    for params in [json!({}), json!({"page":12,"x0":2,"x1":19,"y0":4,"y1":20})] {
        assert!(page.0.run("table.draw", &params).is_err());
    }
    for x in [f32::NAN, f32::INFINITY, -f32::MAX] {
        assert!(stroke(&layout, 0, x, 10., f32::MAX, 60.).is_none());
    }
}

#[test]
fn exact_height_includes_bottom_padding_only_once() {
    let mut page = Sheet::grid(2, 2);
    let t = page.0.doc.table_mut(StoryRef::Body, &Path::top(0)).unwrap();
    t.props.cell_margins = Some([4., 5., 4., 5.]);
    t.rows[0].props.height_rule = HeightRule::Exact;
    t.rows[0].props.height = Some(60.);
    page.0.touch();
    let before = page.at(0, 1);
    assert!((before.h - 64.).abs() < 0.5);
    page.across(before, before.y + 25.);
    let upper = page.at(0, 1);
    let lower = page.at(1, 1);
    assert!((upper.y - before.y).abs() < 0.01 && (upper.h - 25.).abs() < 0.5);
    assert!((lower.bottom() - before.bottom()).abs() < 0.5);
    assert!(page.table().rows[..2].iter().all(|row| row.props.height_rule == HeightRule::Exact));
}

#[test]
fn split_a_grid_cell_and_rejoin_in_both_directions() {
    let mut page = Sheet::grid(2, 2);
    page.0.run("text.insert", &json!({"text":"Ink"})).unwrap();
    let original = page.table().clone();
    let cell = page.at(0, 0);
    let x = cell.x + cell.w / 4.;
    page.draw((x, cell.y + 1.), (x + 1., cell.bottom() - 1.)).unwrap();
    assert_eq!(page.shape(), [vec![1, 1, 1], vec![2, 1]]);
    assert_eq!(page.table().grid.len(), 3);
    assert!((page.table().grid[0] - original.grid[0] * 0.25).abs() < 1.);
    assert_eq!(page.table().rows[0].cells[0].blocks[0].as_para().unwrap().plain_text(), "Ink");
    let left = page.at(0, 0);
    page.erase(left.right() + 1., left.y + left.h / 2.);
    assert_eq!(page.shape(), [vec![2, 1], vec![2, 1]]);
    let right = page.at(0, 1);
    page.across(right, right.y + right.h / 2.);
    assert_eq!(page.table().rows.len(), 3);
    assert_eq!((page.mode(0, 0), page.mode(1, 0), page.mode(1, 1)), (VMerge::Restart, VMerge::Continue, VMerge::None));
    page.join_down(1);
    assert_eq!((page.mode(0, 1), page.mode(1, 1)), (VMerge::Restart, VMerge::Continue));
    page.undo(4);
    assert_eq!(page.table(), &original);
    for (x, y) in [(cell.x + cell.w / 2., cell.y + cell.h / 2.), (1e30, -1e30)] {
        assert!(page.0.run("table.eraser", &json!({"page":0,"x":x,"y":y})).is_err());
    }
    assert_eq!(page.table(), &original);
}

#[test]
fn a_vertical_merge_can_grow_and_be_split_at_an_existing_boundary() {
    let mut page = Sheet::grid(3, 2);
    let a = page.at(0, 0);
    let b = page.at(1, 0);
    page.join_down(0);
    let joined = page.at(0, 0);
    assert!(joined.h > 1.9 * a.h && (joined.bottom() - b.bottom()).abs() < 0.5);
    let layout = page.0.layout();
    assert!(layout.pages[0].items.iter().any(|p| matches!(p, Placed::Cell { row: 1, cell: 0, covered: true, .. })));
    let (_, _, row, col, ..) = layout.cell_at(0, joined.x + 4., b.y + 0.5 * b.h).unwrap();
    assert_eq!((row, col), (0, 0));
    page.join_down(0);
    assert_eq!(page.mode(2, 0), VMerge::Continue);
    let combined = page.table().clone();
    page.across(joined, b.y);
    assert_eq!(page.table().rows.len(), 3);
    assert_eq!([page.mode(0, 0), page.mode(1, 0), page.mode(2, 0)], [VMerge::None, VMerge::Restart, VMerge::Continue]);
    page.undo(1);
    assert_eq!(page.table(), &combined);
}

#[test]
fn split_inside_either_half_of_a_merged_cell_preserves_its_content() {
    for r in 0..=1 {
        let mut page = Sheet::grid(2, 2);
        page.0.run("text.insert", &json!({"text":"Note"})).unwrap();
        let rect = page.at(r, 0);
        page.join_down(0);
        let before = page.table().clone();
        page.across(rect, rect.y + 0.5 * rect.h);
        assert_eq!(page.table().rows.len(), 3);
        assert_eq!(page.mode(r, 1), VMerge::Restart);
        assert_eq!(page.mode(r + 1, 1), VMerge::Continue);
        let expected = if r == 0 { [VMerge::None, VMerge::Restart, VMerge::Continue] } else { [VMerge::Restart, VMerge::Continue, VMerge::None] };
        assert_eq!([page.mode(0, 0), page.mode(1, 0), page.mode(2, 0)], expected);
        assert_eq!(page.table().rows[0].cells[0].blocks[0].as_para().unwrap().plain_text(), "Note");
        let bytes = skaf_docs_docx::write(&page.0.doc).unwrap();
        let back = skaf_docs_docx::read(&bytes).unwrap();
        let reopened = back.body[0].as_table().unwrap();
        for (row, want) in reopened.rows.iter().zip(expected) {
            assert_eq!(row.cells[0].props.vmerge, want);
        }
        page.undo(1);
        assert_eq!(&before, page.table());
    }
}

#[test]
fn adjoining_vertical_merges_and_irregular_edges() {
    let mut page = Sheet::grid(3, 3);
    page.join_down(1);
    page.join_down(2);
    let initial = page.table().clone();
    let solo = page.at(0, 0);
    page.erase(solo.right() + 0.5, solo.y + 0.5 * solo.h);
    assert_eq!(page.shape(), vec![vec![1; 3]; 3]);
    for row in &page.table().rows[..2] {
        let a = row.cells[0].props.borders.unwrap().outer[1].unwrap();
        let b = row.cells[1].props.borders.unwrap().outer[3].unwrap();
        assert!(!a.is_visible() && !b.is_visible());
    }
    assert!(page.table().rows[2].cells[0].props.borders.is_none());
    page.undo(1);
    assert_eq!(&initial, page.table());
    let left = page.at(0, 1);
    page.erase(left.right(), left.y + 4.);
    let big = page.at(0, 1);
    assert_eq!(page.shape(), [vec![1, 2], vec![1, 2], vec![1, 1, 1]]);
    assert_eq!((page.mode(0, 1), page.mode(1, 1)), (VMerge::Restart, VMerge::Continue));
    assert!(big.w > 1.9 * left.w && (big.h - left.h).abs() < 0.5);
    let shape = page.shape();
    page.erase(big.x + 5., big.bottom() + 0.5);
    assert_eq!(page.shape(), shape);
    let rows = &page.table().rows;
    assert!(!rows[1].cells[1].props.borders.unwrap().outer[2].unwrap().is_visible());
    for c in [1, 2] {
        assert!(!rows[2].cells[c].props.borders.unwrap().outer[0].unwrap().is_visible());
    }
    assert!(rows[2].cells[0].props.borders.and_then(|b| b.outer[0]).is_none());
    page.undo(2);
    assert_eq!(&initial, page.table());
}
