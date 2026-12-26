use super::*;
use skaf_docs_model::props::{HeightRule, LineSpacing, VAlign};

fn paragraphs(count: usize) -> Vec<Arc<Block>> {
    (0..count)
        .map(|i| {
            let mut p = Paragraph::with_text(&format!("Detail {i}"), Default::default());
            p.props.line_spacing = Some(LineSpacing::fixed(14.0));
            p.props.space_before = Some(0.0);
            p.props.space_after = Some(0.0);
            skaf_docs_model::para_block(p)
        })
        .collect()
}

fn pages_for(grid: Table, free: f32) -> (DocLayout, usize) {
    let starts_page = free >= 648.0;
    let mut doc = pagination_fixture_document("Adjacent content");
    let leading = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    leading.props.space_after = Some(if starts_page { 0.0 } else { 634.0 - free });
    let idx = usize::from(!starts_page);
    doc.body.insert(idx, Arc::new(Block::Grid(grid)));
    let layout = lay(&doc);
    let neighbors = layout
        .pages
        .iter()
        .enumerate()
        .flat_map(|(i, page)| {
            page.items.iter().filter_map(move |item| match item {
                Placed::Lines { path, .. } if path.0.as_slice() == [u32::from(starts_page)] => Some(i),
                _ => None,
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(neighbors.len(), 1);
    if starts_page {
        let leading_cell = cell_rect(&layout, 0, 0, 0).unwrap();
        assert!((leading_cell.y - layout.pages[0].body.y).abs() < 0.01);
        assert!(neighbors[0] >= layout.pages.iter().rposition(|page| page.items.iter().any(|item| matches!(item, Placed::Cell { .. }))).unwrap());
    }
    (layout, idx)
}

fn grid(rows: usize, columns: usize) -> Table {
    let mut table = Table::new(rows, columns, 468.0);
    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.blocks = paragraphs(1);
    }
    table
}

fn row_pages(layout: &DocLayout) -> Vec<Vec<usize>> {
    layout
        .pages
        .iter()
        .map(|page| {
            page.items
                .iter()
                .filter_map(|entry| match entry {
                    Placed::Cell { row, cell: 0, .. } => Some(*row),
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .collect()
}

fn minimum(table: &mut Table, row: usize, height: f32) {
    table.rows[row].props.height = Some(height);
    table.rows[row].props.height_rule = HeightRule::AtLeast;
}

#[test]
fn a_minimum_height_row_moves_whole_with_optional_split_centering_and_repeated_header() {
    for (min, preceding, repeat, split, center) in
        [(226.8, 74.0, false, true, false), (226.8, 74.0, false, false, false), (226.8, 74.0, false, true, true), (200.0, 100.0, true, true, false)]
    {
        let mut table = grid(2, 1);
        minimum(&mut table, 1, min);
        table.rows[1].props.cant_split = !split;
        if repeat {
            table.rows[0].props.header = true;
            minimum(&mut table, 0, 20.0);
            table.rows[1].cells[0].blocks = paragraphs(8);
        }
        if center {
            table.rows[1].cells[0].blocks = paragraphs(10);
            table.rows[1].cells[0].props.valign = Some(VAlign::Center);
        }
        let (layout, _) = pages_for(table, preceding);
        assert_eq!(row_pages(&layout), if repeat { vec![vec![], vec![0, 1]] } else { vec![vec![0], vec![1]] });
        if center {
            let cell = cell_rect(&layout, 1, 1, 0).unwrap();
            assert!((min - 0.01..min + 1.5).contains(&cell.h));
            let tops = layout.pages[1]
                .items
                .iter()
                .filter_map(|item| match item {
                    Placed::Lines { y, path, .. } if matches!(path.0.as_slice(), [_, 1, _, _]) => Some(*y),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(tops.len(), 10);
            assert!(tops[0] - cell.y > 30.0 && cell.bottom() - tops[9] > 30.0);
        }
    }
    for set_minimum in [false, true] {
        let mut table = grid(1, 1);
        table.rows[0].cells[0].blocks = paragraphs(8);
        if set_minimum {
            minimum(&mut table, 0, 64.0);
        }
        let (layout, _) = pages_for(table, 50.0);
        assert_eq!(row_pages(&layout)[0].is_empty(), set_minimum);
        assert!(row_pages(&layout)[1].contains(&0));
    }
}

#[test]
fn oversized_minimum_rows_start_on_a_fresh_page_and_render_every_line_once() {
    for (space, header) in [(200.0, false), (648.0, false), (648.0, true)] {
        let row = usize::from(header);
        let mut table = grid(row + 1, 1);
        table.rows[row].cells[0].blocks = paragraphs(80);
        minimum(&mut table, row, if header { 600.0 } else { 700.0 });
        if header {
            table.rows[0].props.header = true;
            minimum(&mut table, 0, 100.0);
        }
        let (layout, index) = pages_for(table, space);
        let rows = row_pages(&layout);
        let first = usize::from(space < 648.0);
        assert!(rows[..first].iter().all(Vec::is_empty));
        assert!(rows.len() >= first + if header { 3 } else { 2 });
        for (page, actual) in layout.pages[first..].iter().zip(&rows[first..]) {
            assert_eq!(*actual, if header { vec![0, 1] } else { vec![0] });
            if header {
                let bottom = page
                    .items
                    .iter()
                    .filter_map(|entry| match entry {
                        Placed::Cell { rect, .. } => Some(rect.bottom()),
                        _ => None,
                    })
                    .reduce(f32::max)
                    .unwrap();
                assert!(bottom <= page.body.bottom() + 0.5);
            }
        }
        let mut hits = [0; 80];
        for page in &layout.pages {
            for item in &page.items {
                if let Placed::Lines { path, l0, l1, .. } = item
                    && let [table, row_id, 0, block] = path.0.as_slice()
                    && *table == index as u32
                    && *row_id == row as u32
                {
                    hits[*block as usize] += l1 - l0;
                }
            }
        }
        assert_eq!(hits, [1; 80]);
    }
}

#[test]
fn a_minimum_row_moves_whole_if_its_image_cannot_fit_and_splits_if_its_text_can() {
    let fixtures = [
        (214.0, 193.45, 203.0, 1, vec![vec![0], vec![1]]),
        (214.0, 0.0, 203.0, 1, vec![vec![0], vec![1]]),
        (260.0, 193.45, 203.0, 1, vec![vec![0, 1]]),
        (225.0, 100.0, 40.0, 30, vec![vec![0, 1], vec![1]]),
        (648.0, 0.0, 700.0, 60, vec![vec![0], vec![1], vec![1]]),
    ];
    for (space, min, height, count, expected) in fixtures {
        let mut table = grid(2, 3);
        if min > 0.0 {
            minimum(&mut table, 1, min);
        }
        let mut picture_line = Paragraph::new();
        picture_line.props.line_spacing = Some(LineSpacing::Multiple(1.0));
        picture_line.props.space_before = Some(0.0);
        picture_line.props.space_after = Some(0.0);
        picture_line.push_object(picture(112.0, height, Default::default()), &Default::default());
        table.rows[1].cells[0].blocks = vec![skaf_docs_model::para_block(picture_line)];
        for cell in &mut table.rows[1].cells[1..] {
            cell.blocks = paragraphs(count);
        }
        let (layout, _) = pages_for(table, space);
        let rows = row_pages(&layout);
        if height > 648.0 {
            assert!(rows.len() >= 3 && rows[0] == [0]);
            assert!(rows[1..].iter().all(|r| r.is_empty() || r == &[1]));
        } else {
            assert_eq!(rows, expected, "{space} {min} {height} {count}");
        }
        if count == 1 {
            let row = rows.iter().position(|p| p.contains(&1)).unwrap();
            assert!(cell_rect(&layout, row, 1, 0).unwrap().h >= height);
        }
    }
}

#[test]
fn an_exact_height_row_clips_its_own_overflow_and_leaves_the_next_row_untouched() {
    let mut doc = Document::new();
    let mut table = grid(2, 1);
    table.rows[0].props.height_rule = HeightRule::Exact;
    table.rows[0].props.height = Some(13.0);
    table.rows[0].cells[0].blocks =
        ["first", "second", "overflow"].map(|s| skaf_docs_model::para_block(Paragraph::with_text(s, Default::default()))).to_vec();
    doc.body = vec![Arc::new(Block::Grid(table))];
    let layout = lay(&doc);
    let draw = display::page_display(&doc, &layout.pages[0], &Default::default());
    let clipped = |word| {
        draw.iter().any(|item| match item {
            display::Draw::Clip { items, .. } => items.iter().any(|child| matches!(child, display::Draw::Glyphs { text, .. } if text.contains(word))),
            _ => false,
        })
    };
    assert!(clipped("overflow"));
    assert!(!clipped("Detail"));
}

#[test]
fn splitting_a_row_splits_its_shading_and_moves_the_nested_shading_with_content() {
    use crate::table::{CellPart, RowLayout, split_row};
    let doc = Document::from_text("Row entry");
    let layout = lay(&doc);
    let mut first = layout.pages[0].items.iter().find(|item| matches!(item, Placed::Lines { .. })).unwrap().clone();
    first.translate(0.0, -first_line_top(&layout.pages[0].items));
    let mut second = first.clone();
    second.translate(0.0, 142.0);
    let fill = |y, h, color| Placed::Fill { rect: Rect::new(0.0, y, 92.0, h), color };
    let back = Rgb(130, 187, 214);
    let nested = Rgb(205, 160, 110);
    let row = RowLayout {
        cant_split: false,
        header: false,
        height: 195.0,
        bottom: 0.0,
        edge: 0.0,
        items: vec![first, second, fill(0.0, 195.0, back), fill(142.0, 53.0, nested)],
        cells: vec![CellPart { top: 3.0, items: 0..4, content: 0..3, end: None, align: None }],
        merge: Default::default(),
    };
    let (a, b) = split_row(&row, 96.0).unwrap();
    let extents = |row: &RowLayout| {
        row.items
            .iter()
            .filter_map(|item| match item {
                Placed::Fill { rect, color } => Some((rect.y, rect.h, *color)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(extents(&a), [(0.0, 96.0, back)]);
    let parts = extents(&b);
    assert_eq!(parts[0].0, 0.0);
    assert_eq!(parts[0].2, back);
    assert!(parts[1].0 > 0.0);
    assert_eq!((parts[1].1, parts[1].2), (53.0, nested));
}
