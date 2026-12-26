use super::*;
use skaf_docs_model::props::HeightRule;

fn rows_on(page: &Page) -> impl Iterator<Item = (usize, Rect)> + '_ {
    page.items.iter().filter_map(|item| match item {
        Placed::Cell { row, cell: 0, rect, .. } => Some((*row, *rect)),
        _ => None,
    })
}

fn row_order(view: &DocLayout) -> Vec<Vec<usize>> {
    view.pages.iter().map(|page| rows_on(page).map(|(row, _)| row).collect()).collect()
}

fn with_filler(fillers: usize, table: Table) -> DocLayout {
    let mut doc = Document::new();
    for index in 0..fillers {
        let mut paragraph = Paragraph::with_text(&format!("Filler {index}"), Default::default());
        paragraph.props.space_after = Some(0.0);
        doc.body.push(skaf_docs_model::para_block(paragraph));
    }
    doc.insert_block(StoryRef::Body, &Path::top(fillers), Block::Grid(table)).unwrap();
    lay(&doc)
}

fn header_table(heights: impl IntoIterator<Item = f32>, headers: usize, columns: usize) -> Table {
    let heights: Vec<_> = heights.into_iter().collect();
    let mut table = Table::new(heights.len(), columns, 468.0);
    for (index, (row, height)) in table.rows.iter_mut().zip(heights).enumerate() {
        row.props.header = index < headers;
        row.props.height = Some(height);
        row.props.height_rule = HeightRule::AtLeast;
    }
    table
}

#[test]
fn repeated_headers_keep_rows_in_order_when_the_next_row_fits_or_overflows() {
    crate::test_fonts();
    let fixtures: [(f32, f32, usize, &[&[usize]]); 3] = [
        (100.0, 400.0, 3, &[&[0, 1], &[0, 2], &[0, 3]]),
        (300.0, 400.0, 4, &[&[0], &[0, 1], &[0, 2], &[0, 3], &[0, 4], &[]]),
        (640.0, 100.0, 3, &[&[0], &[0, 1], &[0, 2], &[0, 3], &[]]),
    ];
    for (header, body, rows, expected) in fixtures {
        let heights = std::iter::once(header).chain(std::iter::repeat_n(body, rows));
        let view = with_filler(0, header_table(heights, 1, 1));
        assert!(row_order(&view).iter().map(Vec::as_slice).eq(expected.iter().copied()));
    }
    let many = header_table(std::iter::once(640.0).chain(std::iter::repeat_n(12.0, 19)), 1, 1);
    assert_eq!(with_filler(0, many).pages.len(), 21);

    let mut table = header_table([100.0, 12.0], 1, 1);
    table.rows[1].cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text(
        &"Each entry includes the date of the crossing and a list of all passengers. ".repeat(120),
        Default::default(),
    ))];
    let view = with_filler(0, table);
    assert!(view.pages.len() >= 3);
    assert!(row_order(&view).iter().all(|page| page.first() == Some(&0) && page.contains(&1)));

    let mut ordinary = Table::new(80, 2, 468.0);
    ordinary.rows[0].props.header = true;
    let view = with_filler(0, ordinary);
    assert!(view.pages.len() >= 2);
    assert!(row_order(&view).iter().all(|page| page.first() == Some(&0)));
}

#[test]
fn a_header_at_the_bottom_waits_for_the_first_body_row() {
    crate::test_fonts();
    for room in [40.0, 80.0] {
        let mut doc = Document::from_text("Text above the table");
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.space_after = Some(634.0 - room);
        doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(header_table([20.0, 40.0, 40.0], 1, 1))).unwrap();
        let rows = row_order(&lay(&doc));
        if room == 40.0 {
            assert_eq!(rows, [vec![], vec![0, 1, 2]]);
        } else {
            assert_eq!(rows[0], [0, 1]);
        }
    }
}

fn kept_table(rows: usize, columns: usize) -> Table {
    let mut table = Table::new(rows, columns, 468.0);
    table.rows[0].props.header = true;
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.props.cant_split = true;
        for cell in &mut row.cells {
            let mut paragraph = Paragraph::with_text(&format!("Row {index}"), Default::default());
            paragraph.props.keep_next = Some(true);
            cell.blocks = vec![skaf_docs_model::para_block(paragraph)];
        }
    }
    table
}

#[test]
fn repeating_headers_travel_with_short_kept_tables_and_long_tables_still_paginate() {
    let mut seen = std::collections::BTreeSet::new();
    for count in 1..60 {
        let view = with_filler(count, kept_table(9, 2));
        let pages = row_order(&view);
        let occupied: Vec<_> = pages.iter().enumerate().filter(|(_, rows)| !rows.is_empty()).collect();
        assert_eq!(occupied.len(), 1, "{count}: {pages:?}");
        let (page, rows) = occupied[0];
        assert!(rows.iter().copied().eq(0..9), "{count}: {rows:?}");
        seen.insert(page);
    }
    assert!(seen.into_iter().eq([0, 1]));
    for count in [1, 10, 25, 40] {
        let pages = row_order(&with_filler(count, kept_table(61, 1)));
        let mut occupied = 0;
        for rows in pages.iter().filter(|rows| !rows.is_empty()) {
            occupied += 1;
            assert!(rows.iter().any(|&row| row != 0), "{count}: {pages:?}");
        }
        assert!(occupied >= 2);
        assert!(pages.into_iter().flatten().filter(|&row| row != 0).eq(1..61));
    }
}

#[test]
fn pagination_sweep_preserves_rows_and_keeps_noninitial_headers_with_body() {
    let variants = [
        (100.0, 400.0, 1, false, false, 1),
        (300.0, 100.0, 1, false, false, 4),
        (50.0, 250.0, 1, false, false, 4),
        (100.0, 400.0, 1, true, false, 4),
        (100.0, 400.0, 1, false, true, 4),
        (100.0, 400.0, 2, false, false, 4),
    ];
    let mut paired = 0;
    for (header, body, headers, cant_split, exact, step) in variants {
        for filler in (0..60).step_by(step) {
            let heights = std::iter::repeat_n(header, headers).chain(std::iter::repeat_n(body, 2));
            let mut table = header_table(heights, headers, 1);
            for row in table.rows.iter_mut().skip(headers) {
                row.props.cant_split = cant_split;
                if exact {
                    row.props.height_rule = HeightRule::Exact;
                }
            }
            let view = with_filler(filler, table);
            let pages = row_order(&view);
            let rows: std::collections::HashSet<_> = pages.iter().flatten().collect();
            assert_eq!(rows.len(), headers + 2, "{filler}/{header}/{body}/{headers}: {pages:?}");
            if filler > 0 {
                for pair in pages.windows(2) {
                    assert!(
                        pair[1].is_empty() || pair[0].is_empty() || pair[0].iter().any(|&row| row >= headers),
                        "{filler}/{header}/{body}/{headers}: {pages:?}"
                    );
                }
            }
            if filler == 0 || step != 1 {
                continue;
            }
            let first = &view.pages[0];
            if let Some((_, header_rect)) = rows_on(first).find(|(row, _)| *row == 0) {
                let body_height = view.pages.iter().flat_map(rows_on).find(|(row, _)| *row == headers).map_or(body, |(_, rect)| rect.h);
                let room = first.body.bottom() - header_rect.bottom();
                if room >= body_height {
                    paired += 1;
                    assert!(pages[0].contains(&headers), "{filler}: row missing for room {room}");
                }
            }
        }
    }
    assert!(paired > 0);
}
