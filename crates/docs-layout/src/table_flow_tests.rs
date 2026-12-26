use super::*;
use skaf_docs_model::{
    Block, LEGACY_COMPAT_MODE, Paragraph, para_block,
    props::{Border, Borders, VAlign, VMerge},
};

fn one_cell_rows(count: usize, header: usize, fixed: bool) -> Table {
    let mut table = Table::new(count, 1, 468.);
    table.props.fixed = fixed;
    let border = Some(Border::single(1.));
    table.props.borders = Some(Borders { outer: [border, border, border, border], seams: [border, border] });
    let text = "Reserve enough room for the start of this table. ".repeat(4);
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.props.header = index < header;
        row.cells[0].blocks = vec![para_block(Paragraph::with_text(
            &if index < header { format!("Metric {index}") } else { format!("{index} {text}") },
            Default::default(),
        ))];
    }
    table
}

fn with_table(table: Table, compat: u32, run: impl FnOnce(&Document, &Table)) {
    crate::test_fonts();
    let mut doc = Document::from_text("Summary");
    doc.settings.compat_mode = Some(compat);
    doc.body.push(Arc::new(Block::Grid(table)));
    run(&doc, doc.body[1].as_table().unwrap());
}

fn full(ctx: &mut Ctx, table: &Table) -> f32 {
    let plan = StartPlan::from(ctx, table);
    let geometry = table::layout_table(ctx, StoryRef::Body, table, &[1], 468., 1, false);
    plan.room(ctx.doc, table, &geometry)
}

fn both(doc: &Document, table: &Table) -> ((f32, usize, u64), (f32, u64)) {
    let mut prefix = (0., 0, 0);
    let mut complete = (0., 0);
    crate::pass::with_flow_page(doc, |ctx, _| {
        prefix.2 = crate::work::count(|| prefix.0 = table_start_need(ctx, table, 1, 468.));
        prefix.1 = ctx.cache.paras.len();
    });
    crate::pass::with_flow_page(doc, |ctx, _| {
        complete.1 = crate::work::count(|| complete.0 = full(ctx, table));
    });
    (prefix, complete)
}

#[test]
fn lookahead_counts_the_grid_once_and_prepares_two_rows() {
    for fixed in [false, true] {
        with_table(one_cell_rows(200, 1, fixed), COMPAT_MODE_CURRENT, |doc, table| {
            let ((needed, cached, work), (expected, full_cost)) = both(doc, table);
            assert!((needed - expected).abs() < 0.01);
            assert_eq!(cached, 2);
            let grid = table.rows.len() as u64;
            assert_eq!(work - grid, 2, "only the first two rows should be assembled");
            assert_eq!(full_cost - grid, 200);
        });
    }
}

#[test]
fn lookahead_matches_complete_layout_with_headers_borders_and_merges() {
    let equal = |table, compatibility| {
        with_table(table, compatibility, |doc, table| {
            let ((needed, ..), (expected, _)) = both(doc, table);
            assert!((needed - expected).abs() < 0.001, "{compatibility}: {needed} vs {expected}");
        })
    };
    for (count, headers, fixed, compatibility) in [
        (0, 0, true, COMPAT_MODE_CURRENT),
        (2, 2, true, COMPAT_MODE_CURRENT),
        (6, 0, false, COMPAT_MODE_CURRENT),
        (6, 2, false, COMPAT_MODE_CURRENT),
        (6, 2, true, LEGACY_COMPAT_MODE),
        (6, 0, true, LEGACY_COMPAT_MODE),
    ] {
        equal(one_cell_rows(count, headers, fixed), compatibility);
    }
    for (head, text) in [(0, "Line\n".repeat(12)), (1, "Long text ".repeat(33))] {
        let mut merged = one_cell_rows(5, 1, true);
        let above = &mut merged.rows[head].cells[0];
        above.props.vmerge = VMerge::Restart;
        if head == 1 {
            above.props.valign = Some(VAlign::Bottom)
        }
        above.blocks[0] = para_block(Paragraph::with_text(&text, Default::default()));
        for continuation in &mut merged.rows[head + 1..head + 3] {
            continuation.cells[0].props.vmerge = VMerge::Continue;
        }
        equal(merged, COMPAT_MODE_CURRENT);
    }
}

#[test]
fn estimated_space_is_the_boundary_where_a_row_can_start_splitting() {
    for count in (300..=900).step_by(60) {
        let mut table = one_cell_rows(2, 0, true);
        table.rows[0].cells[0].blocks[0] = para_block(Paragraph::with_text(&"Row ".repeat(count), Default::default()));
        with_table(table, COMPAT_MODE_CURRENT, |doc, table| {
            crate::pass::with_flow_page(doc, |ctx, _| {
                let estimate = table_start_need(ctx, table, 1, 468.);
                let full = table::layout_table(ctx, StoryRef::Body, table, &[1], 468., 1, false);
                let row = &full.rows[0];
                assert!(estimate < row.height);
                let bounds = rows::NestedBands::new(doc, row);
                let starts = |room| rows::fits_start(&table.rows[0], row, room, f32::MAX, false, || bounds.cut(row, room));
                assert!(starts(estimate - 0.01));
                assert!(!starts(estimate - 0.015));
            });
        });
    }
}
