use super::*;

const TEXT_WIDTH: f32 = 468.;
const GRID: [f32; 4] = [121.25, 40.50, 34.75, 257.75];
const GRID_WIDTH: f32 = GRID[0] + GRID[1] + GRID[2] + GRID[3];

fn block(text: &str) -> Arc<Block> {
    skaf_docs_model::para_block(Paragraph::with_text(text, Default::default()))
}

fn with_table(table: Table) -> Document {
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(table)), block("End of the survey")];
    doc
}

fn offset_at<const N: usize>(placed: &DocLayout, parent: &[u32], row: u32) -> [f32; N] {
    let starts: [f32; N] = std::array::from_fn(|col| {
        let mut path = parent.to_vec();
        path.extend([row, col as u32, 0]);
        let [(x, _, _)] = para_at(placed, &path)[..] else { panic!("missing cell {path:?}") };
        x
    });
    starts.map(|x| x - starts[0])
}

fn same<const N: usize>(actual: [f32; N], want: [f32; N]) {
    assert!(actual.into_iter().zip(want).all(|(x, y)| (x - y).abs() < 0.011), "expected {want:?}, got {actual:?}");
}

fn absolute(grid: Vec<f32>, widths: &[f32], rows: usize) -> Table {
    let mut table = Table::new(rows, grid.len(), grid.iter().sum());
    table.grid = grid;
    for row in &mut table.rows {
        for (cell, &width) in row.cells.iter_mut().zip(widths) {
            cell.props.width = Some(width);
            cell.blocks = vec![block("P")];
        }
    }
    table
}

#[test]
fn stable_absolute_cells_override_a_stale_grid_and_ambiguity_defers_to_the_grid() {
    crate::test_fonts();
    let base = absolute(vec![43., 172., 235.], &[58., 65., 327.], 2);
    for fixed in [false, true] {
        let mut table = base.clone();
        table.props.fixed = fixed;
        same(offset_at(&lay(&with_table(table)), &[0], 0), [0., 58., 123.]);
    }

    for ambiguity in 0..5 {
        let mut table = base.clone();
        match ambiguity {
            0 => table.rows[1].cells[0].props.width = Some(68.),
            1 => table.rows[0].cells[0].props.width_pct = Some(12.),
            2 => table.rows[0].cells[0].props.width = Some(f32::NAN),
            3 => table.rows.iter_mut().for_each(|row| row.cells[0].props.width = Some(68.)),
            _ => {
                table.rows[0].cells.remove(1);
                table.rows[0].cells[0].props.span = 2;
            }
        }
        let [_, second, _] = offset_at(&lay(&with_table(table)), &[0], 1);
        same([second], [43.]);
    }

    let mut mixed = absolute(vec![73., 65.], &[44., 82.], 3);
    mixed.props.width = Some(126.);
    mixed.rows[0].cells.truncate(1);
    mixed.rows[0].cells[0].props.span = 2;
    mixed.rows[0].cells[0].props.width = Some(126.);
    same(offset_at(&lay(&with_table(mixed)), &[0], 1), [0., 44.]);
}

type Shares = [(Option<f32>, u32)];

fn percentages(rows: &[&Shares]) -> Table {
    let mut table = Table::new(rows.len(), GRID.len(), GRID_WIDTH);
    table.grid = GRID.to_vec();
    for (row, values) in table.rows.iter_mut().zip(rows) {
        row.cells.truncate(values.len());
        for (cell, &(width_pct, span)) in row.cells.iter_mut().zip(*values) {
            cell.blocks = vec![block("Z")];
            cell.props.width = None;
            cell.props.width_pct = width_pct;
            cell.props.span = span;
        }
    }
    table
}

fn shares(values: [f32; 4]) -> [(Option<f32>, u32); 4] {
    values.map(|share| (Some(share), 1))
}

const AUTO: (Option<f32>, u32) = (None, 1);
const UNSIZED: [(Option<f32>, u32); 4] = [AUTO; 4];

fn whole(rows: &[&Shares]) -> Table {
    let mut table = percentages(rows);
    table.props.width_pct = Some(100.);
    table
}

fn measure(table: Table, row: u32) -> [f32; 4] {
    offset_at(&lay(&with_table(table)), &[0], row)
}

#[test]
fn percentage_spans_apply_constraints_to_their_covered_columns() {
    let first = shares([29., 12., 12., 29.]);
    let second = shares([12., 30., 12., 29.]);
    for asked in [[&first, &second], [&second, &first]] {
        let placed = measure(whole(&[asked[0], asked[1], &UNSIZED]), 2);
        same(placed, [0., 0.29, 0.59, 0.71].map(|v| v * TEXT_WIDTH));
    }
    let [_, _, third, fourth] = measure(whole(&[&[(Some(52.), 2), (Some(12.), 1), (Some(36.), 1)], &UNSIZED]), 1);
    same([third, fourth], [0.52, 0.64].map(|v| v * TEXT_WIDTH));
    let proportions = shares([38., 14., 12., 36.]);
    let undersized = [(Some(19.), 2), AUTO, AUTO];
    let wanted = [0., 0.38, 0.52, 0.64];
    same(measure(whole(&[&proportions, &undersized, &UNSIZED]), 2), wanted.map(|v| v * TEXT_WIDTH));

    let inner = whole(&[&proportions, &UNSIZED]);
    let mut outer = Table::new(1, 1, TEXT_WIDTH);
    outer.props.width_pct = Some(100.);
    outer.rows[0].cells[0].props.width_pct = Some(100.);
    outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(inner)), block("")];
    let observed = offset_at(&lay(&with_table(outer)), &[0, 0, 0, 0], 1);
    let inner_width = observed[3] / wanted[3];
    assert!((400. ..=TEXT_WIDTH).contains(&inner_width));
    same(observed, wanted.map(|v| v * inner_width));
}

fn ask_at_row(row: usize, request: [f32; 4]) -> Table {
    let mut asks: [&Shares; 4] = [&UNSIZED; 4];
    let request = shares(request);
    asks[row] = &request;
    percentages(&asks)
}

#[test]
fn percentage_requests_are_independent_of_row_and_fit_the_requested_table_width() {
    let full = [38., 14., 12., 36.];
    let half = full.map(|v| 0.5 * v);
    let wanted = [0., 0.38, 0.52, 0.64];
    for (fixed, full_width, override_width, row, request, expected_width) in [
        (false, false, None, 0, full, TEXT_WIDTH),
        (false, false, None, 1, full, TEXT_WIDTH),
        (false, false, None, 0, half, TEXT_WIDTH),
        (false, true, None, 0, full, TEXT_WIDTH),
        (true, false, None, 0, full, GRID_WIDTH),
        (true, true, None, 0, full, TEXT_WIDTH),
        (false, false, Some(371.), 0, half, 371.),
    ] {
        let mut t = ask_at_row(row, request);
        t.props.fixed = fixed;
        t.props.width_pct = full_width.then_some(100.);
        t.props.width = override_width;
        same(measure(t, 2), wanted.map(|f| f * expected_width));
    }
    let mut shifted = ask_at_row(0, full);
    shifted.rows[1].props.grid_before = 1;
    shifted.rows[1].cells.remove(0);
    for (cell, percentage) in shifted.rows[1].cells.iter_mut().zip(full[1..].iter().copied()) {
        cell.props.width_pct = Some(percentage);
    }
    same(measure(shifted, 2), wanted.map(|f| f * TEXT_WIDTH));

    let mut smaller = ask_at_row(0, full);
    smaller.rows[1].cells[0].props.width_pct = Some(9.);
    same(measure(smaller, 2), wanted.map(|f| f * TEXT_WIDTH));
    let mut spanned = ask_at_row(0, full);
    spanned.rows[0].cells.remove(2);
    spanned.rows[0].cells[1].props.span = 2;
    spanned.rows[0].cells[1].props.width_pct = Some(full[1] + full[2]);
    let [_, second, _, fourth] = measure(spanned, 2);
    same([second, fourth], [wanted[1], wanted[3]].map(|f| f * TEXT_WIDTH));

    for conflicting in [true, false] {
        let mut uncertain = ask_at_row(0, full);
        if conflicting {
            uncertain.rows[1].cells[0].props.width = Some(97.);
        } else {
            uncertain.rows[0].cells[3].props.width_pct = None;
        }
        let got = measure(uncertain, 2);
        let grid = [0., GRID[0], GRID[0] + GRID[1], GRID[0] + GRID[1] + GRID[2]];
        same(got, grid.map(|value| value * got[3] / grid[3]));
    }
}

fn measure_cells(table: Table) -> Vec<(f32, bool)> {
    let placed = lay(&with_table(table));
    let mut by_column: Vec<_> = placed.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { cell, rect, clip, row: 0, .. } => Some((*cell, rect.w, *clip)),
            _ => None,
        })
        .collect();
    by_column.sort_by_key(|entry| entry.0);
    by_column.into_iter().map(|(_, width, clip)| (width, clip)).collect()
}

#[test]
fn width_requests_above_one_hundred_percent_fit_by_left_to_right_priority() {
    same(measure(ask_at_row(0, [41., 13., 12., 44.]), 2), [0., 0.41, 0.54, 0.66].map(|p| p * TEXT_WIDTH));
    let filled = [57., 19., 24., 50.];
    let mut cramped = ask_at_row(0, filled);
    let starts = measure(cramped.clone(), 2);
    let withdrawn = [0.57 * TEXT_WIDTH - starts[1], 0.19 * TEXT_WIDTH - (starts[2] - starts[1]), 0.24 * TEXT_WIDTH - (starts[3] - starts[2])];
    assert!(withdrawn[0] > 1.);
    same(withdrawn, [withdrawn[0]; 3]);

    cramped.props.fixed = true;
    for row in &mut cramped.rows {
        row.cells[3].blocks = vec![block("Column text")];
    }
    same(measure(cramped.clone(), 2), [0., 0.57, 0.76, 1.].map(|p| p * (GRID_WIDTH - 2.)));
    let placed = measure_cells(cramped);
    assert!(placed[..3].iter().all(|entry| !entry.1));
    same([placed[3].0], [2.]);
    assert!(placed[3].1);

    let over = [79., 38., 36., 25.];
    let mut fixed = ask_at_row(0, over);
    fixed.props.fixed = true;
    let to_widths = |t| measure_cells(t).into_iter().map(|p| p.0).collect::<Vec<_>>();
    let fixed_widths: [f32; 4] = to_widths(fixed.clone()).try_into().unwrap();
    let usable = GRID_WIDTH - 4.;
    same(fixed_widths, [0.79 * usable, 0.21 * usable, 2., 2.]);
    same([fixed_widths.iter().sum()], [GRID_WIDTH]);
    fixed.grid = vec![1.25; 4];
    same::<4>(to_widths(fixed).try_into().unwrap(), [1.25; 4]);

    let auto = to_widths(ask_at_row(0, over));
    same([auto.iter().sum()], [TEXT_WIDTH]);
    let loss_first = 0.79 * TEXT_WIDTH - auto[0];
    let loss_second = 0.21 * TEXT_WIDTH - auto[1];
    assert!(loss_first > 1. && auto[2] > 1. && auto[3] > 1.);
    same([loss_first], [loss_second]);
}
