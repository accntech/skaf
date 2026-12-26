use super::*;
use skaf_docs_geom::{Point, Rect};
use skaf_docs_model::{Paragraph, PartKind, para_block, props::VAlign};

fn text_blocks(text: &str) -> Vec<Arc<Block>> {
    vec![para_block(Paragraph::with_text(text, Default::default()))]
}

fn fill_grid(grid: &mut Table, values: &[&[&str]]) {
    for (row, texts) in grid.rows.iter_mut().zip(values) {
        for (cell, value) in row.cells.iter_mut().zip(*texts) {
            cell.blocks = text_blocks(value);
        }
    }
}

fn inspector(mut table: Table, values: &[&[&str]]) -> Document {
    fill_grid(&mut table, values);
    let mut doc = Document::from_text("Manifest\nEnd of manifest");
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
    doc
}

fn rect_of(items: &[Placed], story: StoryRef, location: &[u32], r: usize, c: usize) -> Rect {
    items
        .iter()
        .find_map(|item| match item {
            Placed::Cell { rect, story: owner, table, row, cell, .. } if *owner == story && table.0 == location && (*row, *cell) == (r, c) => {
                Some(*rect)
            }
            _ => None,
        })
        .expect("a laid-out cell")
}

fn hit_path(view: &DocLayout, story: StoryRef, point: Point, path: &[u32]) {
    let selected = view.hit(0, point.x, point.y, story).unwrap();
    assert_eq!(selected.path.0, path, "{point:?}");
    assert_eq!(selected.story, story);
}

#[test]
fn multi_column_table_reserves_room_and_draws_the_cell_grid() {
    crate::test_fonts();
    let doc = inspector(Table::new(2, 3, 468.), &[&["", "East wing"]]);
    let result = lay(&doc);
    let cell = Pos::new(StoryRef::Body, Path(vec![1, 0, 1, 0]), 0);
    let cursor = result.caret(&cell).unwrap();
    assert!((222.0..242.0).contains(&cursor.x), "{cursor:?}");
    assert!(result.caret(&Pos::body(2, 0)).unwrap().top > cursor.top + 20.0);
    let rules = result.pages[0].items.iter().filter(|item| matches!(item, Placed::Rule { .. })).count();
    assert!(rules >= 12, "{rules}");
    assert!(result.cell_at(0, cursor.x, cursor.top + 2.).is_some());
}

#[test]
fn clicks_far_from_cell_text_stay_in_the_cell() {
    crate::test_fonts();
    let mut grid = Table::new(2, 3, 468.);
    grid.rows[1].cells[0].props.valign = Some(VAlign::Center);
    grid.rows[1].cells[2].props.text_direction = TextDirection::Down;
    let doc = inspector(grid, &[&["Report", "Jan\nFeb\nMar\nApr\nMay\nJun", ""], &["Halfyear", "Jul\nAug\nSep\nOct\nNov", "Column"]]);
    let view = lay(&doc);
    for (r, c, inset, from_top, from_bottom) in
        [(0, 0, 10., None, 4.), (0, 2, 20., None, 0.), (1, 0, 15., Some(4.), 0.), (1, 0, 15., None, 4.), (1, 2, 10., None, 6.)]
    {
        let cell = rect_of(&view.pages[0].items, StoryRef::Body, &[1], r, c);
        let point = if let Some(distance) = from_top {
            Point::new(cell.x + inset, cell.y + distance)
        } else if (r, c) == (0, 2) {
            Point::new(cell.x + inset, cell.y + cell.h * 0.75)
        } else {
            Point::new(cell.x + inset, cell.bottom() - from_bottom)
        };
        hit_path(&view, StoryRef::Body, point, &[1, r as u32, c as u32, 0]);
    }
}

#[test]
fn nested_cells_and_page_band_tables_keep_their_own_hit_ranges() {
    crate::test_fonts();
    let mut leaves = Table::new(1, 2, 300.);
    fill_grid(&mut leaves, &[&["Depth", "I\nII\nIII\nIV\nV"]]);
    let mut root = Table::new(1, 1, 468.);
    root.rows[0].cells[0].blocks = text_blocks("Anchorage\n\n\n\n\n\n");
    root.rows[0].cells[0].blocks.push(Arc::new(Block::Grid(leaves)));
    let mut nested = Document::new();
    nested.body = vec![Arc::new(Block::Grid(root))];
    let view = lay(&nested);
    let rect = rect_of(&view.pages[0].items, StoryRef::Body, &[0, 0, 0, 1], 0, 0);
    hit_path(&view, StoryRef::Body, Point::new(rect.x + 10., rect.bottom() - 4.), &[0, 0, 0, 1, 0, 0, 0]);

    let mut document = Document::from_text("Shipment report");
    let mut parts = Vec::new();
    for kind in [PartKind::Header, PartKind::Footer] {
        let mut grid = Table::new(1, 2, 468.);
        fill_grid(&mut grid, &[&["Date", "Monday\nTuesday\nWednesday\nThursday\nFriday"]]);
        let key = document.add_part(kind, vec![Arc::new(Block::Grid(grid))]);
        let is_header = kind == PartKind::Header;
        if is_header {
            document.last_section.headers.default = Some(key);
        } else {
            document.last_section.footers.default = Some(key);
        }
        parts.push((key, is_header));
    }
    let view = lay(&document);
    for (part, head) in parts {
        let items = if head { &view.pages[0].header } else { &view.pages[0].footer };
        let story = StoryRef::part(part);
        let cell = rect_of(items, story, &[0], 0, 0);
        hit_path(&view, story, Point::new(cell.x + 10., cell.bottom() - 4.), &[0, 0, 0, 0]);
    }
}

#[test]
fn a_nearby_turned_line_cannot_steal_hits_from_a_neighboring_cell() {
    crate::test_fonts();
    let mut all_rotated = Table::new(1, 2, 468.);
    fill_grid(&mut all_rotated, &[&["West", "East"]]);
    for cell in &mut all_rotated.rows[0].cells {
        cell.props.text_direction = TextDirection::Up;
    }
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(all_rotated))];
    let view = lay(&doc);
    let story = StoryRef::Body;
    assert!(crate::hit::page_lines(&view.pages[0], story).is_empty());
    let west = rect_of(&view.pages[0].items, story, &[0], 0, 0);
    hit_path(&view, story, Point::new(west.right() - 4., west.y + 10.), &[0, 0, 0, 0]);

    for inside in [true, false] {
        let right_column = usize::from(inside);
        let mut grid = Table::new(1, right_column + 1, 468.);
        let turned = &mut grid.rows[0].cells[right_column];
        turned.props.text_direction = TextDirection::Up;
        turned.props.margins = Some([0.; 4]);
        turned.blocks = text_blocks("Limit");
        doc.body = vec![Arc::new(Block::Grid(grid))];
        if !inside {
            doc.body.extend(text_blocks("Standard direction"));
        }
        let rotated = lay(&doc);
        let upright_cell = rect_of(&rotated.pages[0].items, story, &[0], 0, 0);
        let target = Path(vec![0, 0, right_column as u32, 0]);
        let bounds = rotated.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, .. } if *path == target => item.turned_bounds(),
                _ => None,
            })
            .unwrap();
        let x = if inside { upright_cell.right() - 0.5 } else { bounds.x - 1.0 };
        let y = bounds.y + bounds.h * 0.5;
        let point = Point::new(x, y);
        assert_eq!(upright_cell.contains(point), inside);
        assert!(bounds.expand(2.0).contains(point));
        hit_path(&rotated, story, point, &[0, 0, 0, 0]);
        if !inside {
            hit_path(&rotated, story, Point::new(bounds.x - 3.0, y), &[1]);
        }
    }
}
