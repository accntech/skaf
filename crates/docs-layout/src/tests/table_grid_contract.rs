use super::*;
use skaf_docs_model::{Cell, props::VMerge};

fn grid_layout(grid: Table) -> DocLayout {
    crate::test_fonts();
    let mut source = Document::from_text("Loading plan\nManifest");
    source.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(grid)).unwrap();
    lay(&source)
}

pub(super) fn rules_on_page0(view: &DocLayout) -> Vec<f32> {
    view.pages[0]
        .items
        .iter()
        .filter_map(|piece| match piece {
            Placed::Rule { border, .. } => Some(border.metrics.width),
            _ => None,
        })
        .collect()
}

pub(super) fn cell_rect(view: &DocLayout, page: usize, row: usize, column: usize) -> Option<skaf_docs_geom::Rect> {
    view.pages.get(page)?.items.iter().find_map(|piece| match piece {
        Placed::Cell { rect, row: r, cell: c, .. } if (*r, *c) == (row, column) => Some(*rect),
        _ => None,
    })
}

fn near(position: f32, expected: f32) {
    assert!((position - expected).abs() < 0.01, "{position} vs {expected}");
}

#[test]
fn table_style_borders_allow_empty_overrides_and_respect_explicit_sides() {
    let mut inherited = Table::new(2, 2, 468.0);
    inherited.props.borders = Some(Borders::default());
    for cell in inherited.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.props.borders = Some(Borders::default());
    }
    assert!(rules_on_page0(&grid_layout(inherited)).len() >= 8);

    let mut own_top = Table::new(2, 2, 468.0);
    own_top.props.borders = Some(Borders { outer: [Some(Border::single(2.)), None, None, None], ..Default::default() });
    let widths = rules_on_page0(&grid_layout(own_top));
    assert!(widths.contains(&2.));
    assert!(widths.iter().filter(|&&width| (width - 0.5).abs() < 1e-6).count() >= 6, "{widths:?}");

    for explicit_nil in [false, true] {
        let mut none = Table::new(if explicit_nil { 1 } else { 2 }, if explicit_nil { 1 } else { 2 }, 468.);
        none.props.borders = if explicit_nil {
            Some(Borders::all(Border { style: BorderStyle::None, color: None, metrics: From::from((0., 0.)) }))
        } else {
            none.props.style = None;
            Some(Borders::default())
        };
        assert!(rules_on_page0(&grid_layout(none)).is_empty(), "{explicit_nil}");
    }
}

#[test]
fn thick_borders_join_at_the_outside_of_the_corner() {
    let mut table = Table::new(2, 2, 468.0);
    let line = Some(Border::single(3.0));
    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.props.borders = Some(Borders { outer: [line, line, line, line], ..Default::default() });
    }
    let view = grid_layout(table);
    let horizontal = |parallel| {
        view.pages[0]
            .items
            .iter()
            .filter_map(move |piece| match piece {
                Placed::Rule { x0, x1, y0, y1, .. } if parallel && y0 == y1 => Some(x0.min(*x1)),
                Placed::Rule { x0, x1, .. } if !parallel && x0 == x1 => Some(*x0),
                _ => None,
            })
            .reduce(f32::min)
            .unwrap()
    };
    near(horizontal(true), horizontal(false) - 1.5);
}

fn omit_row_head(table: &mut Table, from: usize) {
    for row in table.rows.iter_mut().skip(from) {
        row.cells.remove(0);
        row.props.grid_before = 1;
    }
}

#[test]
fn omitted_grid_columns_position_cells_in_auto_width_tables_and_repeated_headers() {
    let mut one_page = Table::new(2, 3, 468.);
    omit_row_head(&mut one_page, 1);
    let measured = grid_layout(one_page);
    near(cell_rect(&measured, 0, 1, 0).unwrap().x, cell_rect(&measured, 0, 0, 1).unwrap().x);

    let mut autofit = Table::new(2, 2, 468.);
    autofit.props.style = None;
    for cell in autofit.rows.iter_mut().flat_map(|row| &mut row.cells) {
        *cell = Cell::with_text("B");
    }
    omit_row_head(&mut autofit, 1);
    autofit.rows[1].props.w_before = Some(150.);
    let measured = grid_layout(autofit);
    near(cell_rect(&measured, 0, 1, 0).unwrap().x - cell_rect(&measured, 0, 0, 0).unwrap().x, 150.);

    let mut paged = Table::new(80, 3, 468.);
    paged.rows[0].props.header = true;
    omit_row_head(&mut paged, 1);
    let result = grid_layout(paged);
    let column = cell_rect(&result, 0, 0, 1).unwrap().x;
    assert!(result.pages.len() >= 2);
    for (index, page) in result.pages.iter().enumerate() {
        near(cell_rect(&result, index, 0, 1).expect("repeated header").x, column);
        for item in page.items.iter() {
            if let Placed::Cell { rect, row, cell: 0, .. } = item
                && *row > 0
            {
                near(rect.x, column);
            }
        }
    }
}

#[test]
fn shifted_fixed_table_rows_retain_spans_column_widths_and_vertical_merges() {
    let widths = [239., 679., 101., 3790., 2312., 1189.].map(|twips| twips / 20.);
    let mut table = Table::new(3, 4, 468.);
    table.props.fixed = true;
    table.grid = widths.to_vec();
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.cells.truncate(3);
        row.props.grid_before = 1;
        row.props.w_before = Some(widths[0]);
        for (cell, span) in row.cells.iter_mut().zip([2, 1, 2]) {
            cell.props.span = span;
            cell.props.width = None;
        }
        row.cells[1] = Cell::with_text("Center compartment with enough room for several words.");
        row.cells[2].props.vmerge = if index == 0 { VMerge::Restart } else { VMerge::Continue };
    }
    table.rows[1].props = Default::default();
    table.rows[1].cells.insert(0, Cell::empty());
    table.rows[2].props.grid_before = 0;
    table.rows[2].props.grid_after = 1;
    table.rows[2].cells[0].props.span = 3;
    table.rows[2].cells[2].props.span = 1;
    let view = grid_layout(table);
    let at = |r, c| cell_rect(&view, 0, r, c).unwrap();
    let origin = at(1, 0).x;
    for (row, column, grid_col) in [(0, 0, 1), (0, 1, 3), (2, 2, 4)] {
        let x = widths.iter().take(grid_col).sum::<f32>();
        near(at(row, column).x - origin, x);
    }
    near(at(0, 1).w, widths[3]);
    near(at(2, 2).w, widths[4]);
    near(at(0, 2).h, (0..3).map(|row| at(row, 0).h).sum());
}

#[test]
fn skipped_columns_move_the_outer_border_to_the_first_or_last_painted_cell() {
    let mut table = Table::new(3, 3, 468.);
    table.props.style = None;
    table.props.borders = Some({
        let mut edges = Borders::default();
        edges.outer[3] = Some(Border::single(3.));
        edges.outer[1] = Some(Border::single(3.));
        edges
    });
    table.rows[1].cells.remove(0);
    table.rows[1].props.grid_before = 1;
    table.rows[2].cells.pop();
    table.rows[2].props.grid_after = 1;
    let view = grid_layout(table);
    for (row, col, left) in [(1, 0, true), (2, 1, false)] {
        let measured = cell_rect(&view, 0, row, col).unwrap();
        let edge = if left { measured.x } else { measured.right() };
        let center = measured.y + measured.h * 0.5;
        assert!(
            view.pages[0].items.iter().any(|item| match item {
                Placed::Rule { x0, x1, y0, y1, .. } => x0 == x1 && (x0 - edge).abs() < 0.01 && (*y0..=*y1).contains(&center),
                _ => false,
            }),
            "missing grid edge at {edge} in row {row}"
        );
    }
}
