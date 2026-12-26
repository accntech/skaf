use super::*;
use crate::para::Line;
use TextDirection::{Down, Horizontal, Up};
use skaf_docs_model::para::Anchor;
use skaf_docs_model::props::{HeightRule, TableFloat, VMerge};

fn set_text(cell: &mut skaf_docs_model::Cell, text: &str, direction: TextDirection) {
    cell.props.text_direction = direction;
    cell.blocks = vec![skaf_docs_model::para_block(Paragraph::with_text(text, Default::default()))];
}

fn add_table(doc: &mut Document, index: usize, table: Table) {
    doc.insert_block(StoryRef::Body, &Path::top(index), Block::Grid(table)).unwrap();
}

fn line_item(layout: &DocLayout, story: StoryRef, path: [u32; 4]) -> &Placed {
    layout.pages[0]
        .items
        .iter()
        .find(|item| matches!(item, Placed::Lines { story: owner, path: found, .. } if *owner == story && found.0 == path))
        .unwrap()
}

fn lines(item: &Placed) -> &[Line] {
    let Placed::Lines { para, l0, l1, .. } = item else { panic!("not lines") };
    &para.lines[*l0..*l1]
}

fn middle_text(text: &str, direction: TextDirection, height: Option<f32>) -> Document {
    let mut doc = Document::from_text("Start\nFinish");
    let mut table = Table::new(1, 3, 468.0);
    if let Some(height) = height {
        table.rows[0].props.height = Some(height);
        table.rows[0].props.height_rule = HeightRule::Exact;
    }
    let cells = &mut table.rows[0].cells;
    set_text(&mut cells[0], "Plain", Horizontal);
    set_text(&mut cells[1], text, direction);
    add_table(&mut doc, 1, table);
    doc
}

fn middle_pos(off: usize) -> Pos {
    Pos::new(StoryRef::Body, Path(vec![1, 0, 1, 0]), off)
}

#[test]
fn caret_hit_selection_and_glyphs_follow_a_turned_cell() {
    crate::test_fonts();
    for (direction, text) in [(Down, "Turned card text"), (Up, "Bottom to top")] {
        let doc = middle_text(text, direction, None);
        let view = lay(&doc);
        let placed = line_item(&view, StoryRef::Body, [1, 0, 1, 0]);
        let bounds = placed.turned_bounds().unwrap();
        let start = middle_pos(0);
        let end = middle_pos(text.len());
        let first = view.caret(&start).unwrap();
        let last = view.caret(&end).unwrap();
        let mid_x = bounds.x + bounds.w * 0.5;
        if direction == Up {
            assert!((bounds.x - 233.4).abs() < 1.0);
            assert!((first.top - bounds.bottom()).abs() < 1.0 && last.top < first.top - 50.0);
            assert_eq!(view.hit(0, mid_x, bounds.bottom() - 2.0, StoryRef::Body).unwrap(), start);
            continue;
        }
        assert!(matches!(placed, Placed::Lines { turn: Down, l0: 0, l1: 1, .. }));
        assert!(bounds.h > 60.0 && bounds.w < 20.0);
        assert!((bounds.right() - 378.6).abs() < 1.0 && bounds.x > 228.0);
        assert!(view.caret(&Pos::body(2, 0)).unwrap().top > bounds.bottom());
        assert!(view.pages[0].items.iter().any(|item| matches!(item, Placed::Cell { rect, cell: 1, .. } if rect.h >= bounds.h)));
        assert!(first.width > 5.0 && first.height == 0.0);
        assert!((first.top - bounds.y).abs() < 1.0 && last.top > first.top + 50.0);
        assert!(first.x >= bounds.x - 0.5 && first.x + first.width <= bounds.right() + 0.5);
        let hit = view.hit(0, mid_x, bounds.y + bounds.h * 0.6, StoryRef::Body).unwrap();
        assert_eq!(hit.path, start.path);
        assert!((4..text.len()).contains(&hit.off));
        let rects = view.selection_rects(&doc, &start, &end, 0);
        assert!(!rects.is_empty() && rects.iter().all(|(_, r)| r.h > r.w && r.x >= bounds.x - 1.0 && r.right() <= bounds.right() + 1.0));
        let draws = display::page_display(&doc, &view.pages[0], &Default::default());
        let frame = draws
            .iter()
            .find_map(|draw| match draw {
                display::Draw::Turned { turn, items, .. } => Some((*turn, items)),
                _ => None,
            })
            .unwrap();
        assert_eq!(frame.0, Down);
        assert!(frame.1.iter().any(|item| matches!(item, display::Draw::Glyphs { text, .. } if text.contains("Turned"))));
    }
}

fn click_table(rows: usize, directions: [TextDirection; 2], floating: bool) -> Table {
    const WIDTH: f32 = 200.0;
    let mut tab = Table::new(rows, 2, WIDTH);
    for (cell, direction) in tab.rows.iter_mut().flat_map(|row| row.cells.iter_mut().zip(directions)) {
        set_text(cell, "Cell text", direction);
    }
    // Leave body text beside the float. Probe distances in the hit test
    // are smaller than the horizontal gap, so wrapping moves the text
    // beyond the area where we query the table.
    tab.props.float = floating.then(|| {
        let horizontal_gap = 9.0;
        TableFloat {
            h_rel: Anchor::Column,
            v_rel: Anchor::Paragraph,
            x: WIDTH * 0.75,
            dist: [horizontal_gap, 0.0, horizontal_gap, 0.0],
            overlap: true,
            ..Default::default()
        }
    });
    tab
}

fn table_extent(view: &DocLayout, index: u32) -> Rect {
    view.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { rect, table, .. } if table.0 == [index] => Some(*rect),
            _ => None,
        })
        .reduce(|a, b| a.union(&b))
        .unwrap()
}

#[test]
fn clicks_on_the_edge_hit_turned_cells_and_clicks_outside_obey_table_anchoring() {
    for (section, cell, floating) in [
        (Horizontal, Down, true),
        (Horizontal, Up, true),
        (Down, Horizontal, true),
        (Up, Horizontal, true),
        (Horizontal, Down, false),
        (Horizontal, Up, false),
    ] {
        let mut doc = Document::from_text("Start\nFinish");
        doc.last_section.text_direction = section;
        let mut table = click_table(2, [cell; 2], floating);
        for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
            let direction = cell.props.text_direction;
            set_text(cell, "Turned", direction);
        }
        add_table(&mut doc, 1, table);
        let view = lay(&doc);
        assert_eq!(view.pages[0].float_tables.len(), usize::from(floating));
        let area = table_extent(&view, 1);
        let bounds: Vec<_> = view.pages[0]
            .items
            .iter()
            .filter_map(|item| {
                if matches!(item, Placed::Lines { story: StoryRef::Body, path, .. } if path.0.len() > 1) { item.turned_bounds() } else { None }
            })
            .collect();
        assert!(!bounds.is_empty());
        let mut total = [0, 0];
        for distance in [0.0, 1.0, 2.0] {
            for rect in &bounds {
                let (cx, cy) = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
                let probes = [
                    Point::new(cx, area.y - distance),
                    Point::new(cx, area.bottom() + distance),
                    Point::new(area.x - distance, cy),
                    Point::new(area.right() + distance, cy),
                ];
                for probe in probes.into_iter().filter(|point| bounds.iter().any(|r| r.expand(2.0).contains(*point))) {
                    let hit = view.hit(0, probe.x, probe.y, StoryRef::Body).unwrap();
                    let outside = distance > 0.0;
                    total[usize::from(outside)] += 1;
                    assert_eq!(hit.path.0.len() == 1, outside && floating, "{section:?}/{cell:?}: {probe:?}");
                }
            }
        }
        assert!(total.into_iter().all(|count| count > 0), "{section:?}/{cell:?}: {total:?}");
    }
}

#[test]
fn without_body_paragraphs_hit_testing_chooses_appropriate_turned_text() {
    for (floating_directions, after) in [([Horizontal, Down], None), ([Horizontal; 2], Some(5)), ([Horizontal, Down], Some(8))] {
        let mut doc = match after {
            None => Document::from_text("Start\nFinish"),
            Some(index) => Document::from_text(&format!("Start\n{}Finish", "Beside\n".repeat(index - 2))),
        };
        add_table(&mut doc, 1, click_table(1, floating_directions, true));
        if let Some(index) = after {
            add_table(&mut doc, index, click_table(1, [Down; 2], false));
        }
        let mut view = lay(&doc);
        view.pages[0].items.retain(|item| !matches!(item, Placed::Lines { path, .. } if path.0.len() == 1));
        assert_eq!(view.pages[0].float_tables, [Path::top(1)]);
        let float = table_extent(&view, 1);
        if let Some(index) = after {
            assert!(table_extent(&view, index as u32).y > float.bottom() + 12.0);
        }
        let probe = if floating_directions[1].is_turned() {
            let turned = line_item(&view, StoryRef::Body, [1, 0, 1, 0]).turned_bounds().unwrap();
            let point = Point::new(turned.x + turned.w * 0.5, float.y - 1.0);
            assert!(turned.expand(2.0).contains(point) && !float.contains(point));
            point
        } else {
            Point::new(float.x + float.w * 0.5, float.bottom() + 6.0)
        };
        let hit = view.hit(0, probe.x, probe.y, StoryRef::Body).unwrap();
        match after {
            Some(index) => assert_eq!(hit.path.0.first(), Some(&(index as u32))),
            None => assert_eq!(hit.path, middle_pos(0).path),
        }
    }
}

fn constrained_table(width: f32, columns: usize, height: f32, text: &str, direction: TextDirection) -> Table {
    let mut table = Table::new(1, columns, width);
    table.props.style = None;
    let row = &mut table.rows[0];
    row.props.height = Some(height);
    row.props.height_rule = HeightRule::AtLeast;
    set_text(&mut row.cells[columns - 1], text, direction);
    table
}

#[test]
fn an_exact_height_and_a_merged_minimum_height_constrain_turned_wrapping() {
    crate::test_fonts();
    let doc = middle_text(&"word ".repeat(30), Down, Some(72.0));
    let view = lay(&doc);
    let text = line_item(&view, StoryRef::Body, [1, 0, 1, 0]);
    let bounds = text.turned_bounds().unwrap();
    assert!(lines(text).len() > 2 && bounds.h <= 72.0 && bounds.w > 30.0);
    assert!(view.caret(&Pos::body(2, 0)).unwrap().top < bounds.y + 102.0);
    let mut doc = Document::from_text("Start\nFinish");
    let mut table = Table::new(2, 3, 468.0);
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.props.height = Some(40.0);
        row.props.height_rule = HeightRule::AtLeast;
        set_text(&mut row.cells[0], "Plain", Horizontal);
        let words = if index == 0 { "word ".repeat(15) } else { String::new() };
        set_text(&mut row.cells[1], &words, Down);
        row.cells[1].props.vmerge = if index == 0 { VMerge::Restart } else { VMerge::Continue };
    }
    add_table(&mut doc, 1, table);
    let view = lay(&doc);
    let text = line_item(&view, StoryRef::Body, [1, 0, 1, 0]);
    let bounds = text.turned_bounds().unwrap();
    assert!(lines(text).len() > 1 && (40.0..85.0).contains(&bounds.h));
}

#[test]
fn minimum_height_is_used_if_the_turned_lines_fit_across_the_cell() {
    crate::test_fonts();
    for direction in [Up, Down] {
        for (width, content) in [(160.0, "Compensation pad type".into()), (60.0, "word ".repeat(12))] {
            let mut doc = Document::from_text("Finish");
            add_table(&mut doc, 0, constrained_table(width, 2, 80.0, &content, direction));
            let view = lay(&doc);
            let item = line_item(&view, StoryRef::Body, [0, 0, 1, 0]);
            if width > 80.0 {
                let cell = view.pages[0]
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Placed::Cell { rect, cell: 1, .. } => Some(*rect),
                        _ => None,
                    })
                    .unwrap();
                assert!((cell.h - 80.0).abs() < 0.01);
                assert!(lines(item).len() > 1);
            } else {
                let bounds = item.turned_bounds().unwrap();
                assert_eq!(lines(item).len(), 1);
                assert!(bounds.w < 20.0 && bounds.h > 80.0);
            }
        }
        let mut doc = Document::from_text("Finish");
        add_table(&mut doc, 0, constrained_table(160.0, 1, 8.5, "WWWW", direction));
        let view = lay(&doc);
        let (height, clip) = view.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell { rect, clip, .. } => Some((rect.h, *clip)),
                _ => None,
            })
            .unwrap();
        let lines = lines(line_item(&view, StoryRef::Body, [0, 0, 0, 0]));
        let extent = lines.iter().filter_map(|line| line.xs.last().copied()).fold(0.0, f32::max);
        assert!((height - 8.5).abs() < 0.01 && !clip);
        assert!(lines.len() > 1 && extent > 8.5);
    }
}

#[test]
fn turned_text_in_a_text_box_keeps_its_unwrapped_height() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start\nFinish");
    let table = constrained_table(468.0, 2, 80.0, &"word ".repeat(12), Down);
    let id = doc.add_part(skaf_docs_model::PartKind::TextBox, vec![Arc::new(Block::Grid(table))]);
    let shape = text_box_shape((468.0, 400.0), id);
    doc.insert_object(&Pos::body(0, "Start".len()), shape, &Default::default()).unwrap();
    let view = lay(&doc);
    let item = line_item(&view, StoryRef::part(id), [0, 0, 1, 0]);
    assert_eq!(lines(item).len(), 1);
    assert!(item.turned_bounds().unwrap().h > 80.0);
}

#[test]
fn turned_cells_handle_empty_huge_and_nested_content() {
    crate::test_fonts();
    for direction in [Up, Down] {
        for height in [None, Some(0.5), Some(1e9)] {
            let mut doc = middle_text("", direction, height);
            let view = lay(&doc);
            let _ = view.caret(&middle_pos(0));
            let mut inner = Table::new(1, 1, 20.0);
            inner.rows[0].cells[0].props.text_direction = direction;
            let Block::Grid(outer) = Arc::make_mut(&mut doc.body[1]) else { panic!("expected a table") };
            outer.rows[0].cells[1].blocks.insert(0, Arc::new(Block::Grid(inner)));
            for page in &lay(&doc).pages {
                let _ = display::page_display(&doc, page, &Default::default());
            }
        }
    }
    assert!(!lay(&middle_text(&"long ".repeat(5000), Down, None)).pages.is_empty());
}
