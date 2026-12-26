//! Pagination with multiple nested row boundaries inside one outer row.
use crate::{Arc, Block, DocLayout, Document, LayoutCache, LayoutOptions, Placed, StoryRef, layout};
use skaf_docs_model::{
    Paragraph, Path, Style, StyleKind, Table, para_block,
    props::{VAlign, VMerge},
    styles::{StyleRow, TableStyleParts},
};

#[derive(Clone, Copy)]
enum Keep {
    Direct,
    Inherited,
    Splittable,
    Override,
}

fn paragraphs(count: usize) -> Vec<Arc<Block>> {
    (1..=count)
        .map(|line| {
            let mut para = Paragraph::with_text(&format!("Line {line}"), Default::default());
            (para.props.space_before, para.props.space_after) = (Some(0.0), Some(0.0));
            para_block(para)
        })
        .collect()
}

fn container(cells: &[Vec<Arc<Block>>]) -> Table {
    let mut table = Table::new(1, cells.len(), 440.0);
    for (cell, content) in table.rows[0].cells.iter_mut().zip(cells) {
        cell.blocks.clone_from(content);
    }
    table
}

fn nest(lines: usize, keep: Keep) -> Arc<Block> {
    let mut child = Table::new(1, 1, 200.0);
    let row = &mut child.rows[0];
    match keep {
        Keep::Direct => row.props.cant_split = true,
        Keep::Inherited | Keep::Override => {
            child.props.style = Some("KeptRows".into());
            row.props.allow_split_override = matches!(keep, Keep::Override);
        }
        Keep::Splittable => {}
    }
    row.cells[0].blocks = paragraphs(lines);
    Arc::new(Block::Grid(child))
}

fn lay_at(offset: f32, outer: Table) -> DocLayout {
    let mut doc = Document::from_text("Page lead");
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.space_before = Some(offset);
    doc.body.push(Arc::new(Block::Grid(outer)));
    Arc::make_mut(&mut doc.styles).upsert(Style {
        id: "KeptRows".into(),
        kind: StyleKind::Table,
        table: Some(TableStyleParts { row: Some(StyleRow { cant_split: Some(true), ..Default::default() }), ..Default::default() }),
        ..Default::default()
    });
    layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default())
}

fn followed(offset: f32, (before, length): (usize, usize), keep: Keep) -> DocLayout {
    let mut blocks = paragraphs(before);
    blocks.extend([nest(length, keep), para_block(Paragraph::new())]);
    lay_at(offset, container(&[blocks]))
}

fn measure(layout: &DocLayout, trace: impl Fn(&[u32]) -> bool) -> Vec<usize> {
    layout
        .pages
        .iter()
        .map(|page| {
            page.items
                .iter()
                .map(|item| match item {
                    Placed::Lines { story: StoryRef::Body, path, l0, l1, .. } if trace(path.0.as_slice()) => l1 - l0,
                    _ => 0,
                })
                .sum()
        })
        .collect()
}

fn inner_at(layout: &DocLayout, prefix: &[u32]) -> Vec<usize> {
    measure(layout, |path| path.len() == 7 && path.starts_with(prefix))
}

fn wrapper_at(layout: &DocLayout, (row, cell): (u32, u32)) -> Vec<usize> {
    measure(layout, |path| matches!(path, [1, r, c, _] if *r == row && *c == cell))
}

#[test]
fn nested_cant_split_row_moves_on_with_its_outer_row() {
    for keep in [Keep::Splittable, Keep::Override] {
        let laid = followed(520.0, (0, 20), keep);
        let count = inner_at(&laid, &[1, 0, 0]);
        assert!(count[0] != 0 && count[1] != 0, "expected a row continuation: {count:?}");
        assert_eq!(count.iter().sum::<usize>(), 20);
    }
    for keep in [Keep::Direct, Keep::Inherited] {
        let laid = followed(520.0, (0, 20), keep);
        assert_eq!(inner_at(&laid, &[1, 0, 0]), [0, 20]);
    }
}

#[test]
fn the_outer_row_splits_above_a_nested_cant_split_row() {
    let laid = followed(340.0, (10, 30), Keep::Direct);
    assert!(wrapper_at(&laid, (0, 0))[0] > 0);
    assert_eq!(inner_at(&laid, &[1, 0, 0]), [0, 30]);
}

#[test]
fn the_cut_moves_up_until_no_nested_cant_split_row_runs_through_it() {
    let content = [(10, 30), (5, 8)].map(|(prefix, length)| {
        let mut blocks = paragraphs(prefix);
        blocks.extend([nest(length, Keep::Direct), para_block(Paragraph::new())]);
        blocks
    });
    let laid = lay_at(340.0, container(&content));
    for (cell, length) in [(0, 30), (1, 8)] {
        assert_eq!(inner_at(&laid, &[1, 0, cell]), [0, length]);
        assert!(wrapper_at(&laid, (0, cell))[0] > 0);
    }
}

#[test]
fn nested_cant_split_row_taller_than_a_page_still_splits() {
    let laid = followed(520.0, (0, 60), Keep::Direct);
    let placed = inner_at(&laid, &[1, 0, 0]);
    assert_eq!(placed.first(), Some(&0));
    assert_eq!(placed.iter().sum::<usize>(), 60);
    assert!(placed.iter().filter(|n| **n > 0).count() >= 2);
}

#[test]
fn the_outer_row_breaks_between_nested_cant_split_rows_above_its_bottom_band() {
    let mut nested = Table::new(40, 1, 200.0);
    nested.props.cell_margins = Some([0.0; 4]);
    for row in &mut nested.rows {
        row.props.cant_split = true;
        row.cells[0].blocks = paragraphs(2);
    }
    let mut outer = container(&[vec![Arc::new(Block::Grid(nested)), para_block(Paragraph::new())]]);
    outer.props.cell_margins = Some([0.0, 5.4, 4.0, 5.4]);
    let laid = lay_at(520.0, outer);
    let all = inner_at(&laid, &[1, 0, 0, 0]);
    assert!(all[0] > 0);
    assert_eq!(all.iter().sum::<usize>(), 80);
    for r in 0..40 {
        let row = inner_at(&laid, &[1, 0, 0, 0, r]);
        assert_eq!(row.into_iter().filter(|n| *n > 0).collect::<Vec<_>>(), [2]);
    }
}

#[test]
fn a_bottom_aligned_cell_keeps_its_nested_cant_split_row_whole() {
    let mut short = paragraphs(2);
    short.extend([nest(30, Keep::Direct), para_block(Paragraph::new())]);
    let mut outer = container(&[paragraphs(50), short]);
    outer.rows[0].cells[1].props.valign = Some(VAlign::Bottom);
    let laid = lay_at(340.0, outer);
    assert_eq!(inner_at(&laid, &[1, 0, 1, 2])[..2], [0, 30]);
}

fn preceding_cell(header: bool) -> Table {
    let mut table = Table::new(2, 1, 400.0);
    table.rows[0].props.header = header;
    let mut front = Paragraph::with_text("Front row", Default::default());
    front.props.keep_next = (!header).then_some(true);
    table.rows[0].cells[0].blocks = vec![para_block(front)];
    table.rows[1].cells[0].blocks = vec![nest(20, Keep::Direct), para_block(Paragraph::new())];
    table
}

#[test]
fn header_rows_go_on_with_a_first_row_whose_nested_cant_split_row_comes_first() {
    let laid = lay_at(520.0, preceding_cell(true));
    assert_eq!(wrapper_at(&laid, (0, 0))[0], 0);
    assert_eq!(inner_at(&laid, &[1, 1, 0, 0])[..2], [0, 20]);
}

#[test]
fn a_kept_row_goes_on_with_a_row_whose_nested_cant_split_row_cant_start_below_it() {
    let laid = lay_at(520.0, preceding_cell(false));
    assert_eq!(wrapper_at(&laid, (0, 0))[..2], [0, 1]);
}

#[test]
fn a_merged_cell_doesnt_stretch_its_cant_split_row() {
    let mut child = Table::new(2, 2, 300.0);
    child.rows[0].props.cant_split = true;
    child.rows[0].cells[0].props.vmerge = VMerge::Restart;
    child.rows[1].cells[0].props.vmerge = VMerge::Continue;
    child.rows[0].cells[0].blocks = paragraphs(1);
    child.rows[0].cells[1].blocks = paragraphs(1);
    child.rows[1].cells[1].blocks = paragraphs(20);
    let laid = lay_at(520.0, container(&[vec![Arc::new(Block::Grid(child)), para_block(Paragraph::new())]]));
    let contents = inner_at(&laid, &[1, 0, 0, 0, 1, 1]);
    assert!(contents[0] > 0 && contents[1] > 0);
    assert_eq!(contents.iter().sum::<usize>(), 20);
}
