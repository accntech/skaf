use super::*;
use document::Blocks;
use document::para::LINE_BREAK;
use document::props::{HeightRule, LineSpacing};

const CALIBRATION: &str = "Please enter the port of arrival and the date. ";
const BOTTOM: f32 = 720.0;

fn paragraphs(content: &[(&str, f32)], widow: bool, spacing: Option<LineSpacing>) -> Blocks {
    content
        .iter()
        .map(|&(text, after)| {
            let mut paragraph = Paragraph::with_text(text, Default::default());
            paragraph.props.space_before = Some(0.0);
            paragraph.props.space_after = Some(after);
            paragraph.props.widow_control = Some(widow);
            paragraph.props.line_spacing = spacing;
            document::para_block(paragraph)
        })
        .collect()
}

fn at_boundary(depth: f32, columns: Vec<Blocks>, min: Option<(f32, HeightRule)>) -> DocLayout {
    let mut doc = Document::from_text("Filler");
    let props = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
    props.space_before = Some(depth);
    props.space_after = Some(0.0);
    let count = columns.len();
    let mut table = Table::new(1, count, count as f32 * 200.0);
    table.props.cell_margins = Some([0.0, 5.4, 4.0, 5.4]);
    for (cell, blocks) in table.rows[0].cells.iter_mut().zip(columns) {
        cell.blocks = blocks;
    }
    if let Some((height, rule)) = min {
        table.rows[0].props.height = Some(height);
        table.rows[0].props.height_rule = rule;
    }
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
    lay(&doc)
}

fn placed_paragraph<const N: usize>(page: &Page, address: [u32; N]) -> impl Iterator<Item = &Placed> {
    page.items.iter().filter(move |item| matches!(item, Placed::Lines { path, .. } if path.0 == address))
}

fn line_counts(view: &DocLayout, address: [u32; 4]) -> Vec<usize> {
    view.pages
        .iter()
        .map(|page| {
            placed_paragraph(page, address)
                .map(|item| match item {
                    Placed::Lines { l0, l1, .. } => l1 - l0,
                    _ => panic!("expected laid-out paragraph lines"),
                })
                .sum()
        })
        .collect()
}

fn bottoms(view: &DocLayout, paragraph: u32) -> Vec<f32> {
    let item = placed_paragraph(&view.pages[0], [1, 0, 0, paragraph]).next().unwrap();
    let Placed::Lines { para, y, l0, l1, .. } = item else { panic!("expected laid-out paragraph lines") };
    (*l0 + 1..=*l1).map(|end| item_bottom(*y, para, *l0, end).unwrap()).collect()
}

#[test]
fn multi_page_rows_preserve_every_line_and_may_split_when_taller_than_a_page() {
    crate::test_fonts();
    let mut table = Table::new(2, 2, 468.0);
    let long = "Row text that continues beyond the page and onto following pages. ".repeat(120);
    table.rows[0].cells[0].blocks = paragraphs(&[(&long, 0.0)], true, None);
    for cant_split in [false, true] {
        let mut doc = Document::from_text("Start\nFinish");
        table.rows[0].props.cant_split = cant_split;
        doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table.clone())).unwrap();
        let view = lay(&doc);
        assert!(view.pages.len() >= 2);
        if !cant_split {
            let address = [1, 0, 0, 0];
            let counts = line_counts(&view, address);
            assert!(counts[0] > 0 && counts[1] > 0);
            let mut ranges = view.pages.iter().flat_map(|page| placed_paragraph(page, address));
            let Placed::Lines { para, .. } = ranges.next().unwrap() else { panic!("expected laid-out paragraph lines") };
            assert_eq!(counts.into_iter().sum::<usize>(), para.lines.len());
            for page in &view.pages[..view.pages.len() - 1] {
                assert!(page.items.iter().filter(|item| matches!(item, Placed::Lines { .. })).all(|item| item.vertical_span().1 <= BOTTOM + 0.5));
            }
        }
    }
}

#[test]
fn a_row_split_accounts_for_cell_margin_and_trailing_paragraph_spacing() {
    crate::test_fonts();
    let text = CALIBRATION.repeat(14);
    let build = |offset, widow| at_boundary(offset, vec![paragraphs(&[(&text, 0.0)], widow, None)], None);
    let line_bottoms = bottoms(&build(0.0, true), 0);
    let total = line_bottoms.len();
    assert!(total >= 6);
    let address = [1, 0, 0, 0];
    let depth = BOTTOM - 2.0 - line_bottoms[total - 1];
    for (offset, widow, counts) in [(depth, true, vec![total - 2, 2]), (depth, false, vec![total - 1, 1]), (depth - 3.0, true, vec![total])] {
        assert_eq!(line_counts(&build(offset, widow), address), counts);
    }
    let view = build(BOTTOM - 5.0 - line_bottoms[0], true);
    assert_eq!(line_counts(&view, address), [0, total]);
    assert!(view.pages[0].items.iter().all(|item| !matches!(item, Placed::Cell { .. })));

    let build = |offset| at_boundary(offset, vec![paragraphs(&[("Remarks:", 0.0), ("", 8.0)], true, None)], None);
    let final_line = bottoms(&build(0.0), 1).pop().unwrap();
    let view = build(BOTTOM - 6.0 - final_line);
    assert_eq!(line_counts(&view, address), [1, 0]);
    assert_eq!(line_counts(&view, [1, 0, 0, 1]), [0, 1]);
}

fn fixed_lines(lines: usize) -> String {
    (1..=lines).map(|number| format!("Line {number}")).collect::<Vec<_>>().join(&LINE_BREAK.to_string())
}

fn counts_by_cell(view: &DocLayout, table: usize) -> Vec<(usize, usize)> {
    let table = table as u32;
    line_counts(view, [table, 0, 0, 0]).into_iter().zip(line_counts(view, [table, 0, 1, 0])).collect()
}

#[test]
fn a_row_moves_whole_when_widow_control_would_empty_one_cell() {
    crate::test_fonts();
    for (filler, line_count, widow, expected) in
        [(44, 4, true, [(1, 2), (0, 2)]), (44, 3, true, [(0, 0), (1, 3)]), (44, 3, false, [(1, 2), (0, 1)]), (45, 4, true, [(0, 0), (1, 4)])]
    {
        let exact = Some(LineSpacing::fixed(14.0));
        let mut doc = Document::new();
        doc.body = paragraphs(&vec![("Filler", 0.0); filler + 1], false, exact);
        let mut table = Table::new(1, 2, 400.0);
        table.props.cell_margins = Some([0.0, 5.4, 0.0, 5.4]);
        table.rows[0].cells[0].blocks = paragraphs(&[("A", 0.0)], widow, exact);
        table.rows[0].cells[1].blocks = paragraphs(&[(&fixed_lines(line_count), 0.0)], widow, exact);
        doc.insert_block(StoryRef::Body, &Path::top(filler), Block::Grid(table)).unwrap();
        assert_eq!(counts_by_cell(&lay(&doc), filler)[..2], expected, "{filler}/{line_count}/{widow}");
    }
}

#[test]
fn row_split_counts_widows_and_spacing_independently_when_its_neighbor_continues() {
    crate::test_fonts();
    for (lines, after, widow, room, expected) in [
        (1, 8.0, true, 18.0, [(0, 1), (1, 3)]),
        (2, 8.0, true, 32.0, [(0, 2), (2, 2)]),
        (2, 0.0, true, 18.0, [(0, 0), (2, 4)]),
        (2, 0.0, false, 18.0, [(1, 1), (1, 3)]),
        (3, 0.0, true, 32.0, [(0, 0), (3, 4)]),
        (3, 0.0, false, 32.0, [(2, 2), (1, 2)]),
    ] {
        let mut doc = Document::new();
        let filler = Some(LineSpacing::fixed(doc.last_section.text_height() - room));
        doc.body = paragraphs(&[("Filler", 0.0)], false, filler);
        let mut table = Table::new(1, 2, 400.0);
        table.props.style = None;
        table.props.cell_margins = Some([0.0; 4]);
        let exact = Some(LineSpacing::fixed(14.0));
        table.rows[0].cells[0].blocks = paragraphs(&[(&fixed_lines(lines), after)], widow, exact);
        table.rows[0].cells[1].blocks = paragraphs(&[(&fixed_lines(4), 0.0)], false, exact);
        doc.body.push(Arc::new(Block::Grid(table)));
        assert_eq!(counts_by_cell(&lay(&doc), 1), expected, "{lines}/{after}/{widow}/{room}");
    }
}

#[test]
fn every_continuing_cell_starts_at_the_top_of_its_next_fragment() {
    crate::test_fonts();
    let text = CALIBRATION.repeat(14);
    let build = |depth, singles| {
        let left = paragraphs(&[(&text, 0.0)], true, None);
        let right = paragraphs(&vec![("Item", 0.0); singles], true, None);
        at_boundary(depth, vec![left, right], None)
    };
    let line_bottoms = bottoms(&build(0.0, 1), 0);
    let count = line_bottoms.len();
    assert!(count >= 6);
    let height = line_bottoms[1] - line_bottoms[0];
    let view = build(BOTTOM - 2.0 - line_bottoms[count - 1], count);
    assert_eq!(view.pages.len(), 2);
    let page = &view.pages[1];
    let fragments: Vec<_> = page
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { path, l0, l1, y, .. } if path.0.len() == 4 => Some((l1 - l0, path.0[2], *y)),
            _ => None,
        })
        .collect();
    assert!(fragments.iter().map(|&(len, column, _)| (len, column)).eq([(2, 0), (1, 1)]));
    let top = fragments[0].2;
    assert!((top - fragments[1].2).abs() < 0.01);
    let mut cells = 0;
    for item in &page.items {
        if let Placed::Cell { rect, .. } = item {
            cells += 1;
            assert!((rect.y - top + 0.5).abs() < 0.01);
            assert!((rect.h - 2.0 * height - 5.0).abs() <= 0.05);
        }
    }
    assert_eq!(cells, 2);
}

#[test]
fn rows_move_whole_when_their_exact_or_minimum_height_does_not_fit() {
    crate::test_fonts();
    let text = CALIBRATION.repeat(14);
    for rule in [HeightRule::Exact, HeightRule::AtLeast] {
        let contents = paragraphs(&[(&text, 0.0)], false, None);
        let view = at_boundary(560.0, vec![contents], Some((120.0, rule)));
        let counts = line_counts(&view, [1, 0, 0, 0]);
        assert_eq!(counts[0], 0);
        if rule == HeightRule::Exact {
            assert_eq!(view.pages.len(), 2);
        } else {
            assert!(counts[1] > 0);
        }
    }
}

#[test]
fn a_nested_cell_continues_at_a_page_break_without_losing_its_remaining_height() {
    crate::test_fonts();
    let mut inner = Table::new(1, 1, 150.0);
    inner.rows[0].props.height = Some(300.0);
    inner.rows[0].props.height_rule = HeightRule::Exact;
    let text = CALIBRATION.repeat(40);
    let continuation = document::para_block(Paragraph::with_text("After the nested row", Default::default()));
    let mut outer = Table::new(1, 2, 400.0);
    outer.rows[0].cells[0].blocks = vec![document::para_block(Paragraph::with_text(&text, Default::default()))];
    outer.rows[0].cells[1].blocks = vec![Arc::new(Block::Grid(inner)), continuation];
    let mut doc = Document::from_text("Filler");
    let props = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
    props.space_before = Some(400.0);
    props.space_after = Some(0.0);
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(outer)).unwrap();
    let view = lay(&doc);
    assert!(view.pages.len() >= 2);
    let nested = |page: &Page| {
        page.items
            .iter()
            .find_map(|item| match item {
                Placed::Cell { rect, table, .. } if table.0.len() > 1 => Some(*rect),
                _ => None,
            })
            .unwrap()
    };
    let first = nested(&view.pages[0]);
    let second = nested(&view.pages[1]);
    assert!((first.bottom() - BOTTOM).abs() < 0.5);
    assert!((299.5..=302.5).contains(&(first.h + second.h)));
    let third = placed_paragraph(&view.pages[1], [1, 0, 1, 1]).next().unwrap();
    assert!(third.vertical_span().0 >= second.bottom() - 0.01);
    let address = [1, 0, 0, 0];
    let line_count = line_counts(&view, address).into_iter().sum::<usize>();
    let first_piece = placed_paragraph(&view.pages[0], address).next().unwrap();
    assert!(matches!(first_piece, Placed::Lines { para, .. } if para.lines.len() == line_count));
}

#[test]
fn a_split_minimum_height_sums_to_the_original_height_plus_borders() {
    crate::test_fonts();
    let mut doc = Document::from_text("Filler");
    let mut table = Table::new(1, 1, 400.0);
    table.rows[0].props.height = Some(1200.0);
    table.rows[0].props.height_rule = HeightRule::AtLeast;
    table.rows[0].cells[0].blocks = vec![document::para_block(Paragraph::with_text(&CALIBRATION.repeat(80), Default::default()))];
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
    let view = lay(&doc);
    let parts: Vec<_> = view
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Cell { rect, table, .. } if table.0 == [1] => Some(rect.h),
            _ => None,
        })
        .collect();
    assert_eq!(parts.len(), 2);
    assert!((parts.iter().sum::<f32>() - 1201.0).abs() < 0.05, "{parts:?}");
}

#[test]
fn row_splitting_handles_invalid_boundaries_margins_and_cell_ranges() {
    use crate::table::{CellPart, RowLayout, split_row};
    crate::test_fonts();
    let view = lay(&Document::from_text("Line"));
    let Placed::Lines { story, path, para, .. } = placed_paragraph(&view.pages[0], [0]).next().unwrap() else {
        panic!("expected laid-out paragraph lines")
    };
    let row = |height, bottom| RowLayout {
        cant_split: false,
        header: false,
        edge: 0.0,
        height,
        bottom,
        items: [0.0, 150.0]
            .into_iter()
            .map(|y| Placed::Lines {
                story: *story,
                path: path.clone(),
                para: para.clone(),
                l0: 0,
                l1: 1,
                x: 0.0,
                y,
                turn: TextDirection::Horizontal,
            })
            .collect(),
        cells: vec![CellPart { top: 2.0, items: 0..2, content: 0..1, end: Some(170.0), align: None }],
        merge: Default::default(),
    };
    for boundary in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -1.0, 200.0] {
        assert!(split_row(&row(200.0, 4.0), boundary).is_none(), "{boundary}");
    }
    for (height, cut) in [(f32::NAN, 100.0), (f32::INFINITY, f32::INFINITY)] {
        assert!(split_row(&row(height, 4.0), cut).is_none());
    }
    for bottom in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for height in [200.0, f32::INFINITY] {
            let _ = split_row(&row(height, bottom), 100.0);
        }
    }
    let mut invalid = row(200.0, 4.0);
    for (items, content) in [(5..9, 5..5), (std::ops::Range { start: 2, end: 1 }, 0..0)] {
        invalid.cells.push(CellPart { top: 2.0, items, content, end: None, align: None });
    }
    assert!(split_row(&invalid, 100.0).is_some());
}
