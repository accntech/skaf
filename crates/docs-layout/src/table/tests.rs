use super::*;
use skaf_docs_model::{Block, Document, props::CellProps};
use std::sync::Arc;

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.009, "{actual} != {expected}");
}

#[test]
fn explicit_zero_row_spacing_overrides_a_table_wide_gap() {
    let mut source = Table::new(2, 3, 180.);
    source.props.fixed = true;
    source.props.width = Some(180.);
    source.props.cell_spacing = Some(4.);
    source.rows[1].props.cell_spacing = Some(0.);
    let mut doc = Document::new();
    doc.body.push(Arc::new(Block::Grid(source)));
    let result = crate::layout(&doc, &mut crate::LayoutCache::new(), &crate::LayoutOptions::default());
    let mut cells = [Vec::new(), Vec::new()];
    for item in &result.pages[0].items {
        if let Placed::Cell { rect, row, .. } = item {
            cells[*row].push(*rect);
        }
    }
    for (row, expected) in cells.into_iter().zip([4., 0.]) {
        assert_eq!(row.len(), 3);
        for pair in row.windows(2) {
            close(pair[1].x - pair[0].right(), expected);
        }
        if expected == 0. {
            close(row[2].right() - row[0].x, 180.);
        }
    }
}

#[test]
fn turned_merge_requires_a_contiguous_run_of_minimum_heights() {
    let mut table = Table::new(5, 3, 150.);
    for (i, row) in table.rows.iter_mut().enumerate() {
        row.cells[2].props.vmerge = match i {
            0 => VMerge::Restart,
            1..=3 => VMerge::Continue,
            _ => VMerge::None,
        };
        row.props.height = Some(20. + i as f32 * 4.);
        row.props.height_rule = HeightRule::AtLeast;
    }
    assert_eq!(merge::minimum_height(&table, 0, 2), Some(104.));
    assert_eq!(merge::minimum_height(&table, 1, 2), None);
    assert_eq!(merge_rows_after(&table, 0), 3);
    for index in 0..4 {
        let original = table.rows[index].props.clone();
        for (rule, value) in [
            (HeightRule::Auto, Some(23.)),
            (HeightRule::Exact, Some(23.)),
            (HeightRule::AtLeast, None),
            (HeightRule::AtLeast, Some(0.)),
            (HeightRule::AtLeast, Some(-3.)),
            (HeightRule::AtLeast, Some(f32::INFINITY)),
            (HeightRule::AtLeast, Some(f32::NAN)),
        ] {
            table.rows[index].props.height = value;
            table.rows[index].props.height_rule = rule;
            assert_eq!(merge::minimum_height(&table, 0, 2), None);
        }
        table.rows[index].props = original;
    }
    table.rows[1].cells[2].props.vmerge = VMerge::None;
    assert_eq!(merge::minimum_height(&table, 0, 2), None);
    assert_eq!(merge_rows_after(&table, 0), 0);
}

fn fixed_merged_rows() -> Table {
    let mut table = Table::new(3, 4, 400.);
    for (index, edges) in [&[(4, 400.)][..], &[(1, 75.), (2, 200.), (1, 125.)], &[(1, 75.), (1, 125.), (1, 75.), (1, 125.)]].into_iter().enumerate() {
        let cells = &mut table.rows[index].cells;
        cells.truncate(edges.len());
        for (cell, &(span, width)) in cells.iter_mut().zip(edges) {
            cell.props.span = span;
            cell.props.width = Some(width);
        }
    }
    table
}

#[test]
fn point_and_percentage_rows_describe_the_same_grid() {
    let expect = [75., 125., 75., 125.];
    for flavor in 0..4 {
        let mut table = fixed_merged_rows();
        let mut grid = table.grid.clone();
        if flavor == 1 || flavor == 2 {
            for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                cell.props.width_pct = cell.props.width.take().map(|v| v / 4.);
            }
        }
        if flavor == 2 {
            let override_ = &mut table.rows[1].cells[0].props;
            override_.width_pct = None;
            override_.width = Some(75.);
        }
        if flavor == 3 {
            table.grid.fill(130.);
            grid.copy_from_slice(&table.grid);
            table.props.width = Some(400.);
        }
        width::apply_cell_widths(&table, &mut grid);
        assert_eq!(grid, expect);
        if flavor == 3 {
            table.props.fixed = true;
            grid.copy_from_slice(&table.grid);
            width::apply_cell_widths(&table, &mut grid);
            assert_eq!(grid, table.grid);
        }
    }
}

#[test]
fn inconsistent_or_incomplete_rows_leave_preferred_boundaries_alone() {
    for variant in 0..10 {
        let mut table = fixed_merged_rows();
        table.props.width = Some(400.);
        let source = &mut table.rows[2];
        match variant {
            0 => source.cells[1].props.width = Some(150.),
            1 => source.cells[1].props.width = None,
            2 => source.cells[1].props.width_pct = Some(23.),
            3 => {
                source.cells.pop();
            }
            4 => source.cells[1].props.span = 2,
            5 => source.cells[0].props.width = Some(0.),
            6 => source.cells[0].props.width = Some(f32::NAN),
            7 => {
                source.props.grid_before = 1;
                source.cells.remove(0);
            }
            8 => {
                source.props.grid_after = 1;
                source.cells.pop();
            }
            _ => {
                table.rows.pop();
            }
        }
        table.grid.fill(115.);
        let mut preferred = table.grid.clone();
        width::apply_cell_widths(&table, &mut preferred);
        assert_eq!(preferred, table.grid, "variant {variant}");
    }
}

#[test]
fn fit_reassigns_equal_shares_until_a_donor_is_exhausted() {
    let table = Table::new(1, 4, 200.);
    let cases = [
        (vec![40., 15., 35., 110.], vec![(35., 60.), (50., 65.), (40., 40.), (35., 120.)], vec![35., 50., 40., 75.]),
        (vec![20., 10.], vec![(19., 30.), (30., 35.)], vec![19., 30.]),
        (vec![30., 20., 10.], vec![(20., 45.), (15., 30.), (10., 12.)], vec![30., 20., 10.]),
    ];
    for (mut grid, desired, expected) in cases {
        width::autofit(&mut grid, &desired, &table, 200.);
        assert_eq!(grid, expected);
    }
    assert_eq!(autofit_widths(&[(20., 60.), (10., 30.)], 60.), [40., 20.]);
}

fn proportional_rows() -> Table {
    let mut table = Table::new(3, 4, 400.);
    table.grid = vec![70., 160., 55., 115.];
    for row in &mut table.rows {
        for (cell, share) in row.cells.iter_mut().zip([15.12, 23.54, 17.32, 44.]) {
            cell.props.width = None;
            cell.props.width_pct = Some(share);
        }
    }
    table
}

#[test]
fn a_single_missing_percentage_unit_is_shared_and_merged_edges_agree() {
    for total in [400., 318.2, 1120.] {
        let mut table = proportional_rows();
        table.rows[1].cells.remove(1);
        table.rows[1].cells[0].props.span = 2;
        table.rows[1].cells[0].props.width_pct = Some(38.66);
        let mut grid: Vec<_> = table.grid.iter().map(|w| w * total / 400.).collect();
        width::apply_cell_widths(&table, &mut grid);
        for (actual, fraction) in grid.iter().zip([15.12, 23.54, 17.32, 44.]) {
            close(*actual, total * fraction / 99.98);
        }
        close(grid.iter().sum(), total);
    }
}

#[test]
fn explicit_percentages_are_checked_at_float_precision() {
    let mut table = proportional_rows();
    for (value, valid) in [(15.12, true), (15.1201, true), (15.14, true), (15.11999, false), (15.1199, false), (15.10, false), (15.16, false)] {
        let cell = &mut table.rows[0].cells[0].props;
        cell.width_pct = Some(value);
        assert_eq!(width::percent_divisor(&table.rows[0], 4).is_some(), valid, "{value}");
    }
    for total in [1., 100., 420., 1000.] {
        let mut edge = Table::new(2, 2, total);
        for cell in edge.rows.iter_mut().flat_map(|row| &mut row.cells) {
            cell.props.width_pct = Some(50.001);
            cell.props.width = None;
        }
        let mut grid = edge.grid.clone();
        width::apply_cell_widths(&edge, &mut grid);
        assert_eq!(grid, edge.grid);
    }
}

#[test]
fn absolute_and_share_widths_must_agree_in_every_row() {
    for test in 0..10 {
        let mut table = proportional_rows();
        let cells = &mut table.rows[1].cells;
        let expected = 400. * 15.12 / 99.98;
        match test {
            0 => cells[0].props.width = Some(expected),
            1 => cells[0].props.width = Some(expected + 0.5),
            2 => cells[0].props.width = Some(f32::NAN),
            3 => cells[0].props.width_pct = Some(15.10),
            4 => cells[0].props.width_pct = Some(15.14),
            5 => cells[0].props.width_pct = Some(f32::NAN),
            6 => cells[0].props.width_pct = None,
            7 => cells[0].props.width_pct = Some(0.),
            8 => cells[0].props.span = 2,
            _ => {
                cells[0].props.width_pct = Some(16.12);
                cells[1].props.width_pct = Some(22.52);
            }
        }
        let mut grid = table.grid.clone();
        width::apply_cell_widths(&table, &mut grid);
        if test == 0 {
            close(grid[0], expected);
        } else {
            assert_eq!(grid, table.grid, "test {test}");
        }
    }
}

#[test]
fn percent_preferences_keep_grid_when_the_difference_is_rounding() {
    let mut table = Table::new(2, 3, 300.);
    table.props.width = Some(300.);
    for row in &mut table.rows {
        for (cell, pct) in row.cells.iter_mut().zip([33.34, 33.34, 33.32]) {
            cell.props.width = None;
            cell.props.width_pct = Some(pct);
        }
    }
    let nearly_equal = [100.05, 100., 99.95];
    let mut grid = nearly_equal;
    width::apply_pct_widths(&table, &mut grid, 468.);
    assert_eq!(nearly_equal, grid);
    for mut grid in [[95., 105., 100.], [100., 99., 101.]] {
        if grid[0] == 95. {
            width::apply_pct_widths(&table, &mut grid, 468.);
        } else {
            width::apply_cell_widths(&table, &mut grid);
        }
        for (actual, expected) in grid.into_iter().zip([100.02, 100.02, 99.96]) {
            close(actual, expected);
        }
    }
}

#[test]
fn direct_wrapping_can_override_a_style() {
    let mut cell = CellProps::default();
    let measure = |cell: &CellProps, style| width::wrap_preference(cell, style, (15., 90.), 10.);
    assert_eq!(measure(&cell, true), (100., 100.));
    cell.width = Some(45.);
    assert_eq!(measure(&cell, true), (45., 100.));
    cell.width_pct = Some(30.);
    assert_eq!(measure(&cell, true), (100., 100.));
    cell.no_wrap_set = true;
    assert_eq!(measure(&cell, true), (25., 100.));
    cell.no_wrap = true;
    assert_eq!(measure(&cell, false), (100., 100.));
}

#[test]
fn oversized_native_grid_does_not_allocate_a_matching_column_array() {
    let mut table = Table::new(1, 1, 100.);
    table.grid.resize(20_000, f32::MAX);
    table.props.width = Some(f32::INFINITY);
    table.props.fixed = true;
    let limits = grid_cols(&table);
    let widths = grid_with_columns(&table, 100., limits);
    assert!(widths.len() <= skaf_docs_model::table::MAX_COLS * 3);
    assert!(widths.iter().all(|width| width.is_finite()));
}
