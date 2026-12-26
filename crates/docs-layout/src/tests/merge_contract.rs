use super::*;
use skaf_docs_model::ListKind;
use skaf_docs_model::props::{HeightRule, NumRef, Rgb, VAlign, VMerge};

fn insert_table(doc: &mut Document, block: usize, table: Table) {
    doc.insert_block(StoryRef::Body, &Path::top(block), Block::Grid(table)).unwrap();
}

fn text_block(text: &str, keep_next: Option<bool>) -> Arc<Block> {
    let mut para = Paragraph::with_text(text, Default::default());
    para.props.keep_next = keep_next;
    skaf_docs_model::para_block(para)
}

fn set_merge(table: &mut Table, column: usize, rows: std::ops::Range<usize>) {
    for (position, row) in table.rows[rows].iter_mut().enumerate() {
        row.cells[column].props.vmerge = if position == 0 { VMerge::Restart } else { VMerge::Continue };
    }
}

fn exact_rows(count: usize, columns: usize, height: f32) -> Table {
    let mut table = Table::new(count, columns, 468.0);
    for row in &mut table.rows {
        row.props.height = Some(height);
        row.props.height_rule = HeightRule::Exact;
    }
    table
}

fn column_cells(page: &Page, column: usize) -> impl Iterator<Item = (usize, Rect, bool)> + '_ {
    page.items.iter().filter_map(move |item| match item {
        Placed::Cell { rect, row, cell, covered, .. } if *cell == column => Some((*row, *rect, *covered)),
        _ => None,
    })
}

fn column_bottom(page: &Page, column: usize) -> f32 {
    column_cells(page, column).map(|(_, rect, _)| rect.bottom()).fold(f32::MIN, f32::max)
}

fn label(page: &Page, coordinates: [u32; 4]) -> Option<&Placed> {
    page.items.iter().find(|item| matches!(item, Placed::Lines { path, .. } if path.0 == coordinates))
}

fn paragraph_metrics(item: &Placed) -> (f32, f32, f32) {
    let Placed::Lines { para, l0, l1, y, .. } = item else { panic!("expected text, got {item:?}") };
    let first = &para.lines[*l0];
    let last = &para.lines[*l1 - 1];
    (*y, last.top + last.height, first.height)
}

fn assert_inside(outer: Rect, top: f32, bottom: f32) {
    assert!(top >= outer.y - 0.01 && bottom <= outer.bottom() + 0.01, "{top}..{bottom} outside {outer:?}");
}

#[test]
fn spacing_on_the_table_changes_cell_and_following_paragraph_positions() {
    let measure = |spacing: Option<(f32, f32)>| {
        let mut doc = Document::from_text("Start\nFinish");
        let mut tab = Table::new(1, 2, 468.0);
        if let Some((before, after)) = spacing {
            tab.props.space_before = Some(before);
            tab.props.space_after = Some(after);
        }
        insert_table(&mut doc, 1, tab);
        let layout = lay(&doc);
        let rect = column_cells(&layout.pages[0], 0).next().unwrap().1;
        (rect.y, layout.caret(&Pos::body(2, 0)).unwrap().top)
    };
    let plain = measure(None);
    let spaced = measure(Some((10.0, 20.0)));
    assert!((spaced.0 - plain.0 - 10.0).abs() < 0.01);
    assert!((spaced.1 - plain.1 - 30.0).abs() < 0.01);
    assert_eq!(measure(Some((f32::NAN, -5.0))), plain);
}

#[test]
fn a_hit_in_a_covered_cell_resolves_to_the_start_of_its_merge() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start\nFinish");
    let mut table = Table::new(3, 2, 468.0);
    set_merge(&mut table, 0, 0..2);
    insert_table(&mut doc, 1, table);
    let view = lay(&doc);
    let cells: Vec<_> = column_cells(&view.pages[0], 0).collect();
    assert!(cells.iter().map(|cell| (cell.0, cell.2)).eq([(0, false), (1, true), (2, false)]));
    let (start, continuation) = (cells[0].1, cells[1].1);
    assert!((start.bottom() - continuation.bottom()).abs() < 0.01);
    assert!(start.h > continuation.h * 1.9);
    let (_, _, row, cell) = view.cell_at(0, continuation.x + 5.0, continuation.y + continuation.h * 0.5).unwrap();
    assert_eq!((row, cell), (0, 0));
}

#[test]
fn a_merge_fragment_keeps_its_fill_and_border_when_it_crosses_a_page() {
    crate::test_fonts();
    let mut doc = Document::new();
    let mut table = exact_rows(40, 2, 40.0);
    set_merge(&mut table, 0, 14..19);
    table.rows[14].cells[0].props.shading = Some(Rgb(200, 0, 0));
    let border = Some(skaf_docs_model::props::Border::single(1.0));
    table.props.borders = Some(skaf_docs_model::props::Borders { outer: [border, border, border, border], seams: [border, border] });
    insert_table(&mut doc, 0, table);
    let view = lay(&doc);
    let (first, second) = (&view.pages[0], &view.pages[1]);
    let (_, merged, _) = column_cells(first, 0).find(|(row, _, _)| *row == 14).unwrap();
    assert!(merged.h > 60.0);
    assert!(first.items.iter().any(|item| match item {
        Placed::Rule { x0, x1, y0, y1, .. } => y0 == y1 && *x0 <= merged.x + 1.0 && *x1 >= merged.x + merged.w - 1.0 && *y0 >= merged.bottom() - 0.01,
        _ => false,
    }));
    for item in &first.items {
        if let Placed::Cell { rect, .. } | Placed::Fill { rect, .. } = item {
            assert!(rect.bottom() <= first.body.bottom() + 0.01, "{rect:?}");
        }
    }
    let carried_fill = second
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Fill { rect, .. } if rect.x < merged.x + 1.0 => Some(*rect),
            _ => None,
        })
        .unwrap();
    assert!(carried_fill.y <= second.body.y + 0.01 && carried_fill.h > 40.0);
}

#[test]
fn shading_on_a_merge_ends_at_each_fragment_of_its_split_last_row() {
    crate::test_fonts();
    let mut doc = Document::new();
    let mut table = Table::new(20, 2, 468.0);
    set_merge(&mut table, 0, 10..14);
    table.rows[10].cells[0].props.shading = Some(Rgb(200, 0, 0));
    table.rows[13].cells[1].blocks = (0..80).map(|index| text_block(&format!("Line {index}"), None)).collect();
    insert_table(&mut doc, 0, table);
    let view = lay(&doc);
    let mut pages_with_fill = 0;
    for page in &view.pages {
        let end = column_bottom(page, 1);
        let mut has_fill = false;
        for item in &page.items {
            if let Placed::Fill { rect, .. } = item {
                has_fill = true;
                assert!(rect.bottom() <= end + 0.01, "fill {rect:?}, column ends at {end}");
            }
        }
        pages_with_fill += usize::from(has_fill);
    }
    assert!(pages_with_fill >= 3);
}

fn layout_label(rows: usize, range: std::ops::Range<usize>, leading: bool, alignment: VAlign, direction: TextDirection) -> DocLayout {
    let mut table = exact_rows(rows, 2, 40.0);
    let start = range.start;
    set_merge(&mut table, 0, range.clone());
    for row in &mut table.rows {
        row.cells[1].blocks = vec![text_block("Row", None)];
    }
    for row in &mut table.rows[range] {
        row.cells[0].props.valign = Some(alignment);
        row.cells[0].props.text_direction = direction;
    }
    table.rows[start].cells[0].blocks = vec![text_block("MERGED LABEL", None)];
    let mut doc = if leading { Document::from_text("Start") } else { Document::new() };
    insert_table(&mut doc, usize::from(leading), table);
    lay(&doc)
}

#[test]
fn a_merge_centering_on_a_later_page_uses_that_pages_cell() {
    crate::test_fonts();
    for direction in [TextDirection::Horizontal, TextDirection::Up] {
        let view = layout_label(40, 20..25, true, VAlign::Center, direction);
        let (number, page, cell) = view
            .pages
            .iter()
            .enumerate()
            .find_map(|(i, page)| {
                let (_, rect, _) = column_cells(page, 0).find(|(row, _, _)| *row == 20)?;
                Some((i, page, rect))
            })
            .unwrap();
        assert!(number > 0);
        let item = label(page, [1, 20, 0, 0]).unwrap();
        if direction.is_turned() {
            let bounds = item.turned_bounds().unwrap();
            assert_inside(cell, bounds.y, bounds.bottom());
            assert!(bounds.h > 20.0);
        } else {
            let (top, bottom, height) = paragraph_metrics(item);
            assert_inside(cell, top, bottom);
            assert!((top - (cell.y + (cell.h - height) / 2.0)).abs() < 1.0);
        }
    }
}

#[test]
fn a_merge_starting_on_the_first_page_aligns_with_its_own_rows() {
    crate::test_fonts();
    let centered = layout_label(60, 0..60, false, VAlign::Center, TextDirection::Horizontal);
    let first_page = &centered.pages[0];
    let (top, _, _) = paragraph_metrics(label(first_page, [0, 0, 0, 0]).unwrap());
    assert!((first_page.body.y..=first_page.body.bottom()).contains(&top));
    for alignment in [VAlign::Center, VAlign::Bottom] {
        for direction in [TextDirection::Horizontal, TextDirection::Up] {
            let view = layout_label(60, 0..60, true, alignment, direction);
            let page = &view.pages[0];
            let (_, merge, _) = column_cells(page, 0).find(|(row, _, _)| *row == 0).unwrap();
            let end = column_bottom(page, 1);
            assert!(end < page.body.bottom() - 1.0);
            let item = label(page, [1, 0, 0, 0]).unwrap_or_else(|| panic!("{alignment:?}/{direction:?} missing label"));
            if direction.is_turned() {
                let bounds = item.turned_bounds().unwrap();
                assert!(bounds.y >= merge.y && bounds.bottom() <= end + 0.01);
            } else {
                let (top, bottom, height) = paragraph_metrics(item);
                assert!(top >= page.body.y && bottom <= end + 0.01);
                let margin = end - merge.y - height;
                let expected = merge.y + if alignment == VAlign::Center { margin * 0.5 } else { margin };
                assert!((top - expected).abs() < 1.0, "{alignment:?}: {top} vs {expected}");
            }
        }
    }
}

#[test]
fn a_merge_crossing_a_row_deferred_by_a_drawing_closes_before_that_row() {
    crate::test_fonts();
    for alignment in [VAlign::Center, VAlign::Bottom] {
        let mut doc = Document::from_text("Start");
        let anchor = skaf_docs_model::para::Float { wrap: skaf_docs_model::para::Wrap::TopAndBottom, ..page_float(72.0, 170.0) };
        doc.insert_object(&Pos::body(0, 0), rect_shape(468.0, 50.0, anchor), &Default::default()).unwrap();
        let mut table = exact_rows(4, 3, 30.0);
        for (index, row) in table.rows.iter_mut().enumerate() {
            row.cells[2].blocks = vec![text_block(&format!("Row {index}"), None)];
        }
        set_merge(&mut table, 0, 0..2);
        set_merge(&mut table, 1, 1..4);
        let early = &mut table.rows[0].cells[0];
        early.props.valign = Some(alignment);
        early.blocks = vec![text_block("FIRST", None)];
        let late = &mut table.rows[1].cells[1];
        late.props.valign = Some(VAlign::Top);
        late.blocks = (0..5).map(|line| text_block(&format!("Line {line}"), None)).collect();
        insert_table(&mut doc, 1, table);
        let view = lay(&doc);
        let page = &view.pages[0];
        let (_, merge, _) = column_cells(page, 0).find(|(row, _, covered)| *row == 0 && !covered).unwrap();
        assert!((merge.h - 30.0).abs() < 1.0);
        let (top, bottom) = label(page, [1, 0, 0, 0]).unwrap().vertical_span();
        assert_inside(merge, top, bottom);
    }
}

#[test]
fn merge_alignment_omits_rows_that_move_to_the_next_page_intact() {
    crate::test_fonts();

    let row_configurations: [&[(f32, HeightRule, bool)]; 2] = [
        &[(40.0, HeightRule::Exact, false), (40.0, HeightRule::Exact, true), (100.0, HeightRule::Exact, false)],
        &[(40.0, HeightRule::Exact, false), (100.0, HeightRule::AtLeast, false)],
    ];
    for rows in row_configurations {
        let mut doc = Document::new();
        doc.last_section.margin_top = 36.0;
        doc.last_section.margin_bottom = 36.0;
        doc.last_section.page_h = 172.0;
        let mut table = Table::new(rows.len(), 2, 300.0);
        set_merge(&mut table, 1, 0..rows.len());
        for (index, (row, &(height, rule, keep))) in table.rows.iter_mut().zip(rows).enumerate() {
            row.props.height = Some(height);
            row.props.height_rule = rule;
            row.cells[0].blocks = vec![text_block("Row", Some(keep))];
            row.cells[1].blocks = vec![text_block(if index == 0 { "LABEL" } else { "" }, Some(keep))];
        }
        table.rows[0].cells[1].props.valign = Some(VAlign::Bottom);
        doc.body = vec![Arc::new(Block::Grid(table)), text_block("Finish", None)];
        let view = lay(&doc);
        let first = &view.pages[0];
        let rows_end = column_bottom(first, 0);
        let (_, label_end) = label(first, [0, 0, 1, 0]).unwrap().vertical_span();
        assert!(rows_end < 96.0, "rows end at {rows_end}");
        assert!(label_end <= rows_end + 0.01, "label ends at {label_end}, beyond {rows_end}");
    }
}

fn grouped_rows(direction: TextDirection, alignment: VAlign, mut blocks: impl FnMut(usize) -> skaf_docs_model::Blocks) -> Table {
    let mut table = exact_rows(60, 2, 40.0);
    for start in (0..table.rows.len()).step_by(5) {
        set_merge(&mut table, 0, start..start + 5);
        let cell = &mut table.rows[start].cells[0];
        cell.props.text_direction = direction;
        cell.props.valign = Some(alignment);
        cell.blocks = blocks(start / 5);
    }
    for row in &mut table.rows {
        row.cells[1].props.valign = Some(VAlign::Center);
        row.cells[1].blocks = vec![text_block("Neighbour", None)];
    }
    table
}

#[test]
fn grouped_merges_align_in_each_fragment_and_preserve_the_adjacent_cells() {
    crate::test_fonts();
    for alignment in [VAlign::Center, VAlign::Bottom] {
        for direction in [TextDirection::Horizontal, TextDirection::Up, TextDirection::Down] {
            let mut doc = Document::from_text("Start");
            let table = grouped_rows(direction, alignment, |group| vec![text_block(&format!("GROUP {group} LABEL"), None)]);
            insert_table(&mut doc, 1, table);
            let view = lay(&doc);
            assert!(view.pages.len() >= 3);
            let mut crossing = 0;
            for page in &view.pages {
                for (row, cell, _) in column_cells(page, 0).filter(|(row, _, covered)| row % 5 == 0 && !covered) {
                    crossing += usize::from(cell.y + 200.0 > page.body.bottom() + 0.01);
                    let fragment_height = cell.h.min(200.0);
                    let item = label(page, [1, row as u32, 0, 0]).unwrap();
                    if direction.is_turned() {
                        let bounds = item.turned_bounds().unwrap();
                        assert!(bounds.y >= cell.y - 0.5 && bounds.bottom() <= page.body.bottom() + 0.5);
                        if direction == TextDirection::Up {
                            assert!((bounds.bottom() - cell.y - fragment_height).abs() < 2.0);
                        }
                        let midpoint = cell.x + cell.w * 0.5;
                        match (alignment, direction) {
                            (VAlign::Center, _) => assert!((bounds.x + bounds.w * 0.5 - midpoint).abs() < 2.0),
                            (VAlign::Bottom, TextDirection::Up) => assert!(bounds.x > midpoint),
                            (VAlign::Bottom, TextDirection::Down) => assert!(bounds.right() < midpoint),
                            _ => unreachable!(),
                        }
                    } else {
                        let (top, bottom) = item.vertical_span();
                        let height = bottom - top;
                        let expected = cell.y + (fragment_height - height) / if alignment == VAlign::Center { 2.0 } else { 1.0 };
                        assert!(top >= cell.y - 0.5 && bottom <= page.body.bottom() + 0.5);
                        assert!((top - expected).abs() < 1.0, "{alignment:?} row {row}: {top} vs {expected}");
                    }
                    let (top, _, height) = paragraph_metrics(label(page, [1, row as u32, 1, 0]).unwrap());
                    assert!((top - (cell.y + (40.0 - height) * 0.5)).abs() < 1.0, "row {row}");
                }
            }
            assert!(crossing >= 2, "{direction:?} / {alignment:?}");
        }
    }
}

fn counter_label(list: u32) -> Arc<Block> {
    let mut paragraph = Paragraph::with_text("Item", Default::default());
    paragraph.props.numbering = Some(NumRef::new(list, 0));
    skaf_docs_model::para_block(paragraph)
}

fn counter_equation() -> Arc<Block> {
    let mut paragraph = Paragraph::new();
    let formula = "a=b#";
    paragraph
        .insert_object(
            0,
            InlineObject::Equation {
                linear: formula.into(),
                display: true,
                math: skaf_docs_model::math::Math { nodes: skaf_docs_model::math::parse_linear(formula), ..Default::default() },
            },
            &Default::default(),
        )
        .unwrap();
    skaf_docs_model::para_block(paragraph)
}

fn counters_at<'a>(view: &'a DocLayout, addresses: [&[u32]; 3], expected: [usize; 3]) -> &'a Placed {
    let triplet = addresses.map(|address| {
        view.pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|item| match item {
                Placed::Lines { path, para, .. } if path.0 == address => Some((item, para)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing paragraph {address:?}"))
    });
    for ((_, paragraph), counter) in triplet[..2].iter().zip(&expected[..2]) {
        assert_eq!(paragraph.label.as_ref().map(|label| label.text.as_str()), Some(format!("{counter}.").as_str()));
    }
    let equation: String = triplet[2]
        .1
        .maths
        .iter()
        .flat_map(|(_, formula)| &formula.items)
        .filter_map(|item| match item {
            crate::math::MItem::Glyphs { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(equation.contains(&format!("({})", expected[2])), "{equation:?} vs {}", expected[2]);
    triplet[0].0
}

#[test]
fn repaginating_turned_merges_preserves_list_and_equation_counters() {
    crate::test_fonts();
    let mut doc = Document::new();
    let lists = Arc::make_mut(&mut doc.numbering);
    let shared = lists.add_list(ListKind::Numbered);
    let local = lists.add_list(ListKind::Numbered);
    for _ in 0..20 {
        doc.body.push(counter_label(lists.add_list(ListKind::Numbered)));
    }
    doc.body.extend([counter_label(shared), counter_label(shared), counter_equation()]);
    let table = grouped_rows(TextDirection::Up, VAlign::Center, |_| vec![counter_label(shared), counter_label(local), counter_equation()]);
    let at = doc.body.len() as u32;
    doc.body.push(Arc::new(Block::Grid(table)));
    doc.body.extend([counter_label(shared), counter_label(local), counter_equation()]);
    let view = lay(&doc);
    let mut crossing = 0;
    for group in 0..12 {
        let row = group * 5;
        let (page, cell) = view
            .pages
            .iter()
            .find_map(|page| {
                let (_, cell, _) = column_cells(page, 0).find(|(index, _, covered)| *index == row && !covered)?;
                Some((page, cell))
            })
            .unwrap();
        let r = row as u32;
        let label = counters_at(&view, [&[at, r, 0, 0], &[at, r, 0, 1], &[at, r, 0, 2]], [3 + group, 1 + group, 2 + group]);
        if cell.y + 200.0 > page.body.bottom() + 0.01 {
            crossing += 1;
            assert!((label.turned_bounds().unwrap().bottom() - cell.bottom()).abs() < 2.0, "group {group}");
        }
    }
    assert!(crossing >= 2);
    counters_at(&view, [&[at + 1], &[at + 2], &[at + 3]], [15, 13, 14]);
}
