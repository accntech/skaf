use super::*;
use skaf_docs_model::para::{Anchor, COLUMN_BREAK, Float, ShapeKind, Wrap};
use skaf_docs_model::props::{LineSpacing, NumRef};
use skaf_docs_model::section::Columns;

fn inline_picture(width: f32, height: f32) -> Arc<Block> {
    let mut para = Paragraph::new();
    para.push_object(picture(width, height, Default::default()), &Default::default());
    skaf_docs_model::para_block(para)
}

fn column_widths(grid_preferences: bool, image: bool) -> Vec<f32> {
    let grid = [150.0, 100.0, 25.0, 25.0];
    let mut table = Table::new(2, grid.len(), 300.0);
    table.grid = grid.to_vec();
    table.props.width = grid_preferences.then_some(300.0);
    table.props.cell_margins = Some([0.0; 4]);
    let spanning = &mut table.rows[0];
    spanning.cells.truncate(1);
    let banner = &mut spanning.cells[0];
    banner.props.span = 4;
    banner.props.width = table.props.width;
    if image {
        banner.blocks = vec![inline_picture(300.0, 22.0)];
    }
    for (cell, w) in table.rows[1].cells.iter_mut().zip(grid) {
        cell.props.width = grid_preferences.then_some(w);
        cell.blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("B", Default::default()))];
    }
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(table))];
    lay(&doc).pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { row: 1, rect, .. } => Some(rect.w),
            _ => None,
        })
        .collect()
}

#[test]
fn spanning_images_expand_columns_with_and_without_grid_preferences() {
    let min_text = column_widths(false, false)[0];
    let weighted = column_widths(true, true);
    let unweighted = column_widths(false, true);
    assert_eq!(weighted.len(), 4);
    assert_eq!(unweighted.len(), 4);
    assert!(unweighted.iter().all(|w| (w - 75.0).abs() < 0.01));
    let target = [150.0 - min_text, 100.0 - min_text / 3.0, 25.0 + 2.0 * min_text / 3.0, 25.0 + 2.0 * min_text / 3.0];
    assert!(weighted.iter().zip(target).all(|(got, want)| (*got - want).abs() < 0.01), "{weighted:?} {target:?}");
}

#[test]
fn overlapping_spans_in_a_nested_grid_can_expand_the_enclosing_table() {
    let widths = [0.0, 4.0].map(|first| {
        let mut nested = Table::new(2, 3, 40.0);
        nested.props.style = None;
        nested.props.cell_margins = Some([0.0; 4]);
        nested.props.width = Some(40.0);
        nested.grid = vec![first, 100.0, 100.0];
        for (row_number, row) in nested.rows.iter_mut().enumerate() {
            row.props.grid_before = row_number as u32;
            row.cells.truncate(1);
            let cell = &mut row.cells[0];
            cell.props.span = 2;
            cell.props.width = None;
            cell.blocks = vec![inline_picture(50.0, 12.0)];
        }
        let mut outer = Table::new(1, 1, 51.0);
        outer.props.style = None;
        outer.props.width = Some(51.0);
        outer.props.cell_margins = Some([0.0; 4]);
        outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(nested))];
        let mut doc = Document::new();
        doc.body = vec![Arc::new(Block::Grid(outer))];
        lay(&doc).pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell { table, rect, .. } if table.0 == [0] => Some(rect.w),
                _ => None,
            })
            .unwrap()
    });
    assert!(widths[0] > 51.5);
    assert!((widths[0] - widths[1]).abs() < 0.01, "{widths:?}");
}

fn square_block(rect: (f32, f32), y: f32, basis: Anchor, wrap: Wrap) -> InlineObject {
    rect_shape(rect.0, rect.1, Float { wrap, v_rel: basis, h_rel: Anchor::Column, y, dist: 9.0, ..Default::default() })
}

fn body_lines(page: &Page) -> impl Iterator<Item = (f32, f32, f32, usize)> {
    page.items
        .iter()
        .flat_map(|item| {
            let Placed::Lines { story: StoryRef::Body, para, l0, l1, x, y, .. } = item else {
                return None;
            };
            Some(para.lines[*l0..*l1].iter().map(move |line| (x + line.left, y + line.top, y + line.top + line.height, line.c1 - line.c0)))
        })
        .flatten()
}

fn beside_shape(page: &Page, rect: Rect, min_x: f32) -> usize {
    let mut around = 0;
    for (left, top, bottom, length) in body_lines(page) {
        if length != 0 && left >= min_x && bottom > rect.y + 0.5 && top < rect.bottom() - 0.5 {
            assert!(left >= rect.right() - 0.5, "{left} {top} overlaps {rect:?}");
            around += 1;
        }
    }
    around
}

fn verify_single_shape(layout: &DocLayout) {
    let mut total = 0;
    for page in &layout.pages {
        for rect in shapes(&page.items) {
            beside_shape(page, rect, f32::NEG_INFINITY);
            total += 1;
        }
    }
    assert_eq!(total, 1);
}

fn picture_fixture(before: usize, copy: &str, anchor: Anchor, offset: f32) -> Document {
    let mut body = std::iter::repeat_n(copy, before).collect::<Vec<_>>();
    body.push("Placement");
    let mut doc = Document::from_text(&body.join("\n"));
    let picture = square_block((146.0, 252.0), offset, anchor, Wrap::Square);
    doc.insert_object(&Pos::body(before, 0), picture, &Default::default()).unwrap();
    doc
}

#[test]
fn floats_can_wrap_paragraphs_earlier_than_their_anchor() {
    let earlier = "The earlier lines in this paragraph run beside the block. ".repeat(4);
    for (anchor, offset) in [(Anchor::Page, 72.0), (Anchor::Paragraph, -230.0)] {
        let doc = picture_fixture(4, &earlier, anchor, offset);
        let layout = lay(&doc);
        let first = &layout.pages[0];
        let marks = shapes(&first.items);
        assert_eq!(marks.len(), 1);
        assert!(marks[0].y < 150.0);
        assert!(beside_shape(first, marks[0], f32::NEG_INFINITY) >= 6);
    }
}

#[test]
fn early_floats_stay_clear_across_page_transitions_even_on_the_last_pass() {
    let copy = "The chart affects line widths on the page that contains it. The text must fit. ".repeat(5);
    for before in 4..=18 {
        let doc = picture_fixture(before, &copy, Anchor::Page, 72.0);
        verify_single_shape(&lay(&doc));
        if matches!(before, 4 | 8) {
            let totals = Totals::first_guess(doc.sections().len());
            let pass = layout_pass(
                &doc,
                &mut LayoutCache::new(),
                &LayoutOptions::default(),
                (&HashMap::new(), None, &Default::default()),
                &totals,
                false,
                (&EarlyFloats::new(), false),
            );
            let Pass::Break(layout) = pass else {
                panic!("layout must return on the final pass");
            };
            verify_single_shape(&layout);
        }
    }
}

fn column_fixture(second: bool, wrap: Wrap) -> Document {
    let mut content = Vec::new();
    if second {
        content.push(format!("First column{COLUMN_BREAK}"));
    }
    content.extend(std::iter::repeat_n("Notes rendered before the chart explain its bars. ".repeat(3), 3));
    content.push(format!("Chart location{COLUMN_BREAK}{}", "The following pages continue this report. ".repeat(6)));
    let mut doc = Document::from_text(&content.join("\n"));
    doc.last_section.columns = Columns { count: 2, space: 34.0, separator: false, widths: vec![(256.0, 34.0), (178.0, 0.0)] };
    doc.insert_object(&Pos::body(content.len() - 1, 0), square_block((96.0, 198.0), 73.0, Anchor::Page, wrap), &Default::default()).unwrap();
    doc
}

#[test]
fn crossing_a_column_break_removes_the_obstacle_from_the_destination_column() {
    for (second, destination, start) in [(false, 0, 362.0), (true, 1, 72.0)] {
        let layout = lay(&column_fixture(second, Wrap::Square));
        let control = lay(&column_fixture(second, Wrap::InFrontOfText));
        let actual: Vec<_> = layout.pages.iter().flat_map(|p| shapes(&p.items)).collect();
        let [shape] = actual.as_slice() else {
            panic!("one chart");
        };
        assert_eq!(shapes(&layout.pages[0].items), [*shape]);
        assert!(beside_shape(&layout.pages[0], *shape, shape.x - 0.5) >= 6);
        let positions = |doc: &DocLayout| {
            body_lines(&doc.pages[destination])
                .filter(|&(x, _, _, _)| x >= start - 0.01)
                .map(|(x, y, _, count)| (x.round() as i32, y.round() as i32, count))
                .collect::<Vec<_>>()
        };
        let expected = positions(&control);
        assert!(!expected.is_empty());
        assert_eq!(positions(&layout), expected);
    }
}

#[test]
fn a_preferred_wide_table_overflows_the_margins_while_an_automatic_one_fits() {
    let origins = [Some(900.0), None].map(|width| {
        let mut doc = Document::new();
        let mut grid = Table::new(1, 3, 900.0);
        grid.props.width = width;
        grid.rows[0].cells[1].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Region", Default::default()))];
        doc.body = vec![Arc::new(Block::Grid(grid))];
        para_at(&lay(&doc), &[0, 0, 1, 0])[0].0
    });
    assert!(origins[0] >= 370.0);
    assert!(origins[1] < 270.0);
}

#[test]
fn thin_rectangles_and_flat_lines_keep_their_dimensions_in_the_display_list() {
    let mut doc = Document::from_text("Cut marks");
    let at = |y| Float { h_rel: Anchor::Page, v_rel: Anchor::Page, x: 68.0, y, wrap: Wrap::InFrontOfText, ..Default::default() };
    let dimensions = [(180.0, 0.2), (180.0, 0.6), (180.0, 1.0), (180.0, 2.0), (180.0, 0.0), (0.0, 96.0)];
    for (i, (w, h)) in dimensions.into_iter().enumerate() {
        let anchor = at(108.0 + 26.0 * i as f32);
        let object = if i < 4 {
            rect_shape(w, h, anchor)
        } else {
            InlineObject::Shape {
                kind: ShapeKind::Line,
                w,
                h,
                fill: None,
                stroke: Some(Rgb::BLACK),
                stroke_width: 0.3,
                float: anchor,
                story: None,
                freeform: None,
                effects: Default::default(),
                extra: Default::default(),
            }
        };
        doc.insert_object(&Pos::body(0, 0), object, &Default::default()).unwrap();
    }
    let display = flat(display::page_display(&doc, &lay(&doc).pages[0], &Default::default()));
    let mut rectangles = display
        .iter()
        .filter_map(|draw| match draw {
            display::Draw::Shape { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect::<Vec<_>>();
    rectangles.sort_by(|a, b| a.y.total_cmp(&b.y));
    assert_eq!(rectangles.len(), dimensions.len());
    for (i, (got, (w, h))) in rectangles.iter().zip(dimensions).enumerate() {
        let wanted = Rect::new(68.0, 108.0 + 26.0 * i as f32, w, h);
        assert!((got.x - wanted.x).abs() < 0.001 && (got.y - wanted.y).abs() < 0.001 && (got.w - w).abs() < 0.001 && (got.h - h).abs() < 0.001);
    }
}

#[test]
fn kept_heading_lookahead_accounts_for_numbering_indent_and_preserves_the_count() {
    let mut doc = Document::from_text("Preceding\nItems\nAlpha beta gamma delta");
    let section = &mut doc.last_section;
    section.page_w = 240.0;
    section.page_h = 200.0;
    section.margin_top = 20.0;
    section.margin_bottom = 20.0;
    section.margin_left = 20.0;
    section.margin_right = 20.0;
    let numbering = Arc::make_mut(&mut doc.numbering);
    let id = numbering.add_list(skaf_docs_model::ListKind::Numbered);
    numbering.abstracts[0].levels[0].indent = 104.0;
    numbering.abstracts[0].levels[0].hanging = 0.0;
    for i in 0..3 {
        let p = doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap();
        *p = Paragraph::with_text(&p.text, skaf_docs_model::CharProps { font: Some("Source Sans 3".into()), size: Some(12.0), ..Default::default() });
        p.props.space_before = Some(0.0);
        p.props.space_after = Some(0.0);
        p.props.line_spacing = Some(LineSpacing::fixed(if i == 0 { 136.0 } else { 12.0 }));
        p.props.keep_next = Some(i == 1);
        p.props.keep_lines = Some(i == 1);
        p.props.widow_control = Some(true);
    }
    doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().props.numbering = Some(NumRef::new(id, 0));
    let layout = lay(&doc);
    let pages = [1, 2].map(|block| layout.caret(&Pos::body(block, 0)).unwrap().page);
    assert_eq!(pages, [1, 1]);
    let labels = layout
        .pages
        .iter()
        .flat_map(|page| page.items.iter())
        .filter_map(|item| match item {
            Placed::Lines { para, .. } => para.label.as_ref().map(|label| label.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(labels, ["1."]);
}
