use super::*;
use skaf_docs_model::para::Anchor;
use skaf_docs_model::props::{LineSpacing, TableFloat};

fn insert(doc: &mut Document, index: usize, table: Table) {
    doc.insert_block(StoryRef::Body, &Path::top(index), Block::Grid(table)).unwrap();
}

fn float_table(width: f32, rows: usize, owner: TableFloat) -> Table {
    let mut table = Table::new(rows, 1, width);
    table.props.float = Some(owner);
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text(&format!("Row {index}"), Default::default()))];
    }
    table
}

fn flow_table(horizontal: Anchor, gap: f32) -> TableFloat {
    TableFloat { h_rel: horizontal, v_rel: Anchor::Paragraph, dist: [gap, 0.0, gap, 0.0], overlap: false, ..Default::default() }
}

fn text_pieces(page: &Page) -> impl Iterator<Item = (&Path, f32, f32, &ParaLayout)> {
    page.items.iter().filter_map(|item| match item {
        Placed::Lines { story: StoryRef::Body, path, x, y, para, .. } => Some((path, *x, *y, para.as_ref())),
        _ => None,
    })
}

#[test]
fn a_table_with_explicit_zero_indent_resolves_its_text_edge_by_compatibility_mode() {
    crate::test_fonts();
    let mut table = Table::new(1, 1, 200.0);
    table.props.indent = Some(0.0);
    let line = Some(Border::single(0.5));
    table.props.borders = Some(Borders { outer: [line, line, line, line], seams: [line, line] });
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Entry", Default::default()))];
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(table))];
    for (mode, expected) in [(12, 72.0), (15, 77.65)] {
        doc.settings.compat_mode = Some(mode);
        let view = lay(&doc);
        assert!((text_pieces(&view.pages[0]).next().unwrap().1 - expected).abs() < 0.01);
    }
}

#[test]
fn a_displaced_floating_table_keeps_its_edge_and_body_text_wraps_beside_it() {
    crate::test_fonts();
    let mut doc = Document::from_text("Plan of the inlet at high water.");
    insert(&mut doc, 0, float_table(468.0, 1, flow_table(Anchor::Margin, 0.0)));
    insert(&mut doc, 1, float_table(200.0, 1, flow_table(Anchor::Column, 9.0)));
    let view = lay(&doc);
    let placements: Vec<_> = text_pieces(&view.pages[0]).collect();
    let [(_, wide_x, wide_y, _), (_, narrow_x, narrow_y, _), (_, body_x, body_y, body)] = placements[..] else {
        panic!("expected wide table, narrow table and text")
    };
    assert!((72.0..80.0).contains(&wide_y));
    assert!(narrow_y > wide_y + 10.0);
    assert!((narrow_x - wide_x - 9.0).abs() < 0.01);
    assert!((body_y - narrow_y).abs() < 2.0 && body_x + body.lines[0].left > narrow_x + 200.0);

    for embedded in [false, true] {
        for (mode, offset) in [(12, 0.0), (15, 9.0)] {
            let mut doc = Document::from_text("Body.");
            doc.settings.compat_mode = Some(mode);
            let mut tables = [float_table(300.0, 1, flow_table(Anchor::Margin, 0.0)), float_table(100.0, 1, flow_table(Anchor::Margin, 9.0))];
            for table in &mut tables {
                table.props.cell_margins = Some([0.0; 4]);
            }
            if embedded {
                let mut parent = Table::new(1, 1, 468.0);
                let blocks = &mut parent.rows[0].cells[0].blocks;
                *blocks = tables.into_iter().map(|table| Arc::new(Block::Grid(table))).collect();
                blocks.push(skaf_docs_model::para_block(Paragraph::with_text("Cell.", Default::default())));
                insert(&mut doc, 0, parent);
            } else {
                for (index, table) in tables.into_iter().enumerate() {
                    insert(&mut doc, index, table);
                }
            }
            let view = lay(&doc);
            let mut placed = text_pieces(&view.pages[0]);
            let (_, first, top, _) = placed.next().unwrap();
            let (_, second, bottom, _) = placed.next().unwrap();
            assert!(bottom > top + 10.0);
            assert!((second - first - offset).abs() < 0.01, "{mode}/{embedded}: {first}/{second}");
        }
    }
}

#[test]
fn margin_anchoring_keeps_a_floating_table_with_all_its_rows_despite_preceding_empty_lines() {
    crate::test_fonts();
    let mut doc = pagination_fixture_document(&[""; 9].join("\n"));
    doc.body.push(skaf_docs_model::para_block(Paragraph::with_text("Visible\n\n\n", Default::default())));
    doc.body.extend((0..14).map(|_| skaf_docs_model::para_block(Paragraph::new())));
    for index in 0..24 {
        let props = para_props(&mut doc, index);
        props.line_spacing = Some(LineSpacing::fixed(14.0));
        props.space_before = Some(0.0);
        props.space_after = Some(8.0);
    }
    assert_eq!(doc.body.len(), 24);
    let before = lay(&doc);
    assert_pagination_fixture_font(&before);
    assert_eq!(before.pages.len(), 1);
    let page = &before.pages[0];
    let body: Vec<_> = text_pieces(page).collect();
    assert!(body.iter().map(|(path, ..)| path.0[0]).eq(0..24));
    let (_, _, y, paragraph) = body[23];
    assert!(y + paragraph.height < page.body.bottom());
    assert_eq!(body[9].3.lines.len(), 4);

    let anchor = TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Margin, x: 100.0, y: 50.0, ..Default::default() };
    insert(&mut doc, 24, float_table(300.0, 12, anchor));
    let view = lay(&doc);
    assert_pagination_fixture_font(&view);
    let cells: Vec<_> = view
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Cell { row, rect, .. } => Some((*row, *rect)),
            _ => None,
        })
        .collect();
    assert!(cells.iter().map(|(row, _)| *row).eq(0..12));
    assert!((cells[0].1.y - (page.body.y + 50.0)).abs() < 0.01);
    let entries: Vec<_> =
        view.pages.iter().enumerate().flat_map(|(i, page)| text_pieces(page).filter(|(path, ..)| path.0.len() > 1).map(move |_| i)).collect();
    assert!(
        !entries.is_empty() && entries.iter().all(|index| *index == 0),
        "pages {entries:?}{}",
        pagination_fixture_diagnostics("margin anchored table", Some(&doc), &view)
    );
}

#[test]
fn floating_table_continuations_stay_inside_the_page_and_page_anchors_follow_full_text() {
    crate::test_fonts();
    let mut doc = Document::from_text("After the table.");
    let anchor = TableFloat { x: -30.0, ..flow_table(Anchor::Margin, 0.0) };
    insert(&mut doc, 0, float_table(300.0, 80, anchor));
    let view = lay(&doc);
    assert!(view.pages.len() >= 2);
    let mut rows = 0;
    for page in &view.pages {
        for (_, x, y, _) in text_pieces(page).filter(|(path, ..)| path.0.len() > 1) {
            rows += 1;
            assert!(y < 720.0 && x < 72.0);
        }
    }
    assert_eq!(rows, 80);

    let opening = (0..24).map(|i| format!("Paragraph {i} before the table.")).collect::<Vec<_>>().join("\n");
    let mut doc = Document::from_text(&format!("{opening}\nAfter the table."));
    let anchor = TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Page, x: 70.0, y: 71.0, ..Default::default() };
    insert(&mut doc, 24, float_table(300.0, 15, anchor));
    let view = lay(&doc);
    let pages_of = |condition: &dyn Fn(&Path) -> bool| {
        view.pages
            .iter()
            .enumerate()
            .flat_map(|(i, page)| text_pieces(page).filter(move |(path, ..)| condition(path)).map(move |_| i))
            .collect::<Vec<_>>()
    };
    assert_eq!(pages_of(&|path| path.0 == [23]), [0]);
    assert_eq!(pages_of(&|path| path.0.first() == Some(&24) && path.0.len() > 1), [1; 15]);
    assert_eq!(pages_of(&|path| path.0 == [25]), [1]);
}
