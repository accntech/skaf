//! Horizontal placement of tables in cells and separate document stories.

use super::{Arc, Block, DocLayout, Document, LayoutCache, LayoutOptions, Placed, StoryRef, layout};
use skaf_docs_model::{
    Blocks, Paragraph, PartKind, Path, Pos, Table,
    para::{Anchor, InlineObject, ShapeKind},
    para_block,
    props::{Border, Borders, TableFloat},
};

const PAD: f32 = 10.8;

fn label(text: &str) -> Arc<Block> {
    para_block(Paragraph::with_text(text, Default::default()))
}

fn row(width: f32, padding: f32, indent: Option<f32>, content: Blocks) -> Arc<Block> {
    let mut table = Table::new(1, 1, width);
    table.props.style = None;
    table.props.fixed = true;
    table.props.width = Some(width);
    table.props.indent = indent;
    table.props.cell_margins = Some([0., padding, 0., padding]);
    table.rows[0].cells[0].blocks = content;
    Block::Grid(table).into()
}

fn document(mode: u32, nesting: usize, outer_width: f32) -> Document {
    let content = (0..nesting).fold(vec![label("Target")], |cell, _| vec![row(300., PAD, None, cell), label("")]);
    let mut doc = Document::new();
    doc.settings.compat_mode = Some(mode);
    doc.body = vec![row(outer_width, 0., None, content), label("Reference")];
    doc
}

fn shape_in_cell(doc: &mut Document) -> &mut Table {
    doc.table_mut(StoryRef::Body, &Path(vec![0, 0, 0, 0])).unwrap()
}

fn attract_to_cell() -> TableFloat {
    TableFloat { h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() }
}

fn run(doc: &Document, options: LayoutOptions) -> DocLayout {
    layout(doc, &mut LayoutCache::new(), &options)
}

fn expect_points(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.01, "expected {expected} pt, observed {actual} pt");
}

struct HorizontalProbe {
    reference: f32,
    last_level: f32,
    cell_rule: Option<f32>,
}

fn locate(doc: &Document, story: StoryRef) -> HorizontalProbe {
    let layout = run(doc, LayoutOptions::default());
    let all = layout.pages.iter().flat_map(|page| page.header.iter().chain(&page.items));
    let mut root = None;
    let mut deepest = (0, 0.);
    let mut rule = None::<f32>;
    for item in all {
        match item {
            Placed::Lines { story: owner, path, x, .. } if *owner == story => {
                let depth = path.0.len();
                if depth == 1 {
                    root.get_or_insert(*x);
                }
                if depth >= deepest.0 {
                    deepest = (depth, *x);
                }
            }
            Placed::Rule { x0, x1, .. } if (x1 - x0).abs() < 0.01 => {
                rule = Some(rule.map_or(*x0, |left| left.min(*x0)));
            }
            _ => {}
        }
    }
    HorizontalProbe { reference: root.expect("reference text should be placed"), last_level: deepest.1, cell_rule: rule }
}

fn delta(doc: &Document, story: StoryRef) -> f32 {
    let positions = locate(doc, story);
    positions.last_level - positions.reference
}

fn paragraph_aligned_table(width: f32) -> Arc<Block> {
    row(width, PAD, Some(0.), vec![label("Target")])
}

#[test]
fn each_inline_nested_level_adds_its_cell_padding_in_legacy_and_current_modes() {
    for mode in [12, 15] {
        for depth in 1..=3 {
            let doc = document(mode, depth, 400.);
            expect_points(delta(&doc, StoryRef::Body), PAD * depth as f32);
        }
    }
}

#[test]
fn explicit_nested_indent_is_added_to_the_margin() {
    let mut doc = document(12, 1, 400.);
    shape_in_cell(&mut doc).props.indent = Some(15.);
    expect_points(delta(&doc, StoryRef::Body), 15. + PAD);
}

#[test]
fn legacy_tables_at_the_start_of_a_story_align_the_first_cells_text() {
    let mut body = document(12, 0, 400.);
    body.body[0] = paragraph_aligned_table(400.);
    expect_points(delta(&body, StoryRef::Body), 0.);

    let mut header = document(12, 0, 400.);
    let contents = vec![paragraph_aligned_table(200.), label("Reference")];
    let part = header.add_part(PartKind::Header, contents.clone());
    header.last_section.headers.default = Some(part);
    expect_points(delta(&header, StoryRef::part(part)), 0.);

    let mut textbox = Document::new();
    textbox.settings.compat_mode = Some(12);
    let part = textbox.add_part(PartKind::TextBox, contents);
    let object = InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: 300.,
        h: 200.,
        fill: None,
        stroke: None,
        stroke_width: 1.,
        float: Default::default(),
        story: Some(part),
        effects: Default::default(),
        freeform: None,
        extra: Default::default(),
    };
    textbox.insert_object(&Pos::body(0, 0), object, &Default::default()).unwrap();
    expect_points(delta(&textbox, StoryRef::part(part)), 0.);
}

#[test]
fn a_floating_nested_row_uses_compatibility_outdent_in_page_and_read_views() {
    let mut print = document(12, 1, 400.);
    shape_in_cell(&mut print).props.float = Some(attract_to_cell());
    expect_points(delta(&print, StoryRef::Body), 0.);

    let mut reading = document(14, 1, 300.);
    let inner = shape_in_cell(&mut reading);
    inner.props.indent = Some(20.);
    inner.props.float = Some(attract_to_cell());
    let view = LayoutOptions { view: crate::ViewMode::Read, web_width: 360., read_height: 600., ..Default::default() };
    let placed = run(&reading, view);
    let mut widths = placed.pages.iter().flat_map(|page| &page.items).filter_map(|item| {
        let Placed::Cell { rect, .. } = item else { return None };
        Some(rect.w)
    });
    let first = widths.next().unwrap();
    let second = widths.next().unwrap();
    expect_points(widths.fold(first.min(second), f32::min), 300. - 20. + PAD);
}

#[test]
fn right_to_left_nested_tables_keep_the_same_end_alignment() {
    let mut doc = document(12, 1, 400.);
    shape_in_cell(&mut doc).props.bidi_visual = true;
    expect_points(delta(&doc, StoryRef::Body), 100. + PAD);
}

#[test]
fn nested_left_border_uses_its_own_thickness_and_table_indent() {
    for mode in [12, 14, 15] {
        let mut doc = document(mode, 1, 400.);
        shape_in_cell(&mut doc).props.borders = Some(Borders { outer: [None, None, None, Some(Border::single(1.5))], ..Default::default() });
        let probe = locate(&doc, StoryRef::Body);
        expect_points(probe.cell_rule.unwrap() - probe.reference, 0.75);
        if mode == 14 {
            let child = shape_in_cell(&mut doc);
            child.props.cell_margins = Some([0., 10., 0., 10.]);
            child.rows[0].cells[0].props.margins = Some([0., 15., 0., 15.]);
            let probe = locate(&doc, StoryRef::Body);
            expect_points(probe.cell_rule.unwrap() - probe.reference, 0.75);
            shape_in_cell(&mut doc).props.indent = Some(12.);
            let probe = locate(&doc, StoryRef::Body);
            expect_points(probe.cell_rule.unwrap() - probe.reference, 12.75);
        }
    }
}
