use super::*;
use skaf_docs_model::para::{Anchor, Float, Wrap};
use skaf_docs_model::props::{TableFloat, TableProps};
use skaf_docs_model::{Align, PartKind};

fn header_page(text: &str, alignment: Option<Align>, indent: Option<f32>, short_lines: bool) -> (DocLayout, StoryRef) {
    let mut doc = Document::new();
    let mut header = Paragraph::with_text(text, Default::default());
    header.props.align = alignment;
    header.props.indent_left = indent;
    let id = doc.add_part(PartKind::Header, vec![skaf_docs_model::para_block(header)]);
    doc.last_section.headers.default = Some(id);
    let story = StoryRef::part(id);
    let anchor = Pos::new(story, Path::top(0), 0);
    let placement = |wrap, x, y| Float { wrap, x, y, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
    if short_lines {
        doc.insert_object(&anchor, rect_shape(154.0, 85.0, placement(Wrap::Square, 303.0, 30.0)), &Default::default()).unwrap();
    }
    let (w, x) = if short_lines { (119.0, 337.0) } else { (455.0, 0.0) };
    doc.insert_object(&anchor, rect_shape(w, 20.0, placement(Wrap::BehindText, x, 0.0)), &Default::default()).unwrap();
    (lay(&doc), story)
}

#[test]
fn hit_testing_takes_the_width_of_the_selected_header_line() {
    let text = "Header notes describe the contents and the numbering for the following section. \
                Later lines carry more detail and share space with the sidebar at the right of the page.";
    let (layout, story) = header_page(text, None, None, true);
    let (x, y, lines) = layout.pages[0]
        .header
        .iter()
        .find_map(|entry| match entry {
            Placed::Lines { para, l0, l1, x, y, .. } => Some((*x, *y, &para.lines[*l0..*l1])),
            _ => None,
        })
        .unwrap();
    let first = &lines[0];
    let last = lines.last().unwrap();
    assert!(last.right + 60.0 < first.right);
    let (px, py) = (x + first.right - 15.0, y + first.top + first.height / 2.0);
    assert!(layout.object_at_in(0, px, py, 0.0, story).is_none());
}

#[test]
fn centered_and_right_aligned_header_bands_capture_clicks_outside_their_text_ink() {
    for align in [Align::Center, Align::Right] {
        let (layout, story) = header_page("Index", Some(align), Some(148.0), false);
        let (x, y, line) = layout.pages[0]
            .header
            .iter()
            .find_map(|entry| match entry {
                Placed::Lines { para, l0, x, y, .. } => Some((*x, *y, &para.lines[*l0])),
                _ => None,
            })
            .unwrap();
        assert!((line.left - 148.0).abs() < 0.5 && line.xs[0] > line.left + 100.0);
        let hit = |xx| layout.object_at_in(0, x + xx, y + line.height / 2.0, 0.0, story).is_some();
        for xx in [line.left - 30.0, line.left + 5.0, f32::midpoint(line.left, line.right), line.left + 160.0] {
            assert!(!hit(xx), "{align:?} {xx}");
        }
        assert!(hit(line.left - 60.0));
    }
}

fn table_doc(table: Table, mode: u32) -> DocLayout {
    let mut doc = Document::from_text("Next");
    doc.settings.compat_mode = Some(mode);
    doc.body.insert(0, Arc::new(Block::Grid(table)));
    lay(&doc)
}

fn grid(rows: usize, cols: usize, mirrored: bool, float_x: Option<f32>, border: Borders) -> Table {
    let mut table = Table::new(rows, cols, 284.0);
    table.props.fixed = true;
    table.props.style = None;
    table.props.bidi_visual = mirrored;
    table.props.borders = Some(border);
    table.props.cell_margins = Some([0.0, 5.4, 0.0, 5.4]);
    table.props.float = float_x.map(|x| TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, x, ..Default::default() });
    let text = skaf_docs_model::para_block(Paragraph::with_text("Content", Default::default()));
    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.blocks = vec![text.clone()];
    }
    table
}

fn leading_text(layout: &DocLayout, row: u32) -> f32 {
    layout.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { path, x, .. } if path.0.as_slice() == [0, row, 0, 0] => Some(*x),
            _ => None,
        })
        .unwrap()
}

fn left_edge(layout: &DocLayout) -> f32 {
    layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { rect, .. } => Some(rect.x),
            _ => None,
        })
        .reduce(f32::min)
        .unwrap()
}

fn near(actual: f32, target: f32) {
    assert!((actual - target).abs() < 0.01, "{actual} expected {target}");
}

#[test]
fn margin_relative_table_offsets_use_indent_only_in_legacy_mode() {
    for mode in [14, 15] {
        for indent in [None, Some(-6.0), Some(4.0)] {
            let mut table = grid(1, 2, false, Some(0.0), Borders::all(Border::single(0.5)));
            table.props.indent = indent;
            let target = if mode == 14 { 72.0 + indent.unwrap_or(0.0) } else { 72.0 + 0.25 + 5.4 };
            near(leading_text(&table_doc(table, mode), 0), target);
        }
    }
}

#[test]
fn mirrored_floating_tables_anchor_their_outside_edge_without_indent_or_padding() {
    for mode in [14, 15] {
        for indent in [None, Some(32.0)] {
            for border_width in [None, Some(7.0)] {
                let edges = Borders { outer: [None, None, None, border_width.map(Border::single)], ..Default::default() };
                let mut table = grid(1, 2, true, Some(70.0), edges);
                table.props.cell_margins = Some([0.0, 11.0, 0.0, 3.0]);
                table.props.indent = indent;
                let extra = if mode == 15 && border_width.is_none() { 0.72 } else { 0.0 };
                near(left_edge(&table_doc(table, mode)), 142.0 + extra);
            }
        }
    }
    let mut plain = grid(1, 2, false, Some(70.0), Borders::default());
    plain.props.cell_margins = Some([0.0, 11.0, 0.0, 3.0]);
    near(left_edge(&table_doc(plain, 14)), 131.0);
}

#[test]
fn modern_mirrored_floating_tables_resolve_the_first_rows_left_edges() {
    let e = Some(Border::single(2.0));
    let outside = Borders { outer: [None, None, None, e], ..Default::default() };
    let inside = Borders { seams: [None, e], ..Default::default() };
    let both = Borders { outer: [None, None, None, e], seams: [None, e] };
    let right = Borders { outer: [None, e, None, None], ..Default::default() };
    let empty = Borders::default();
    let cases = [
        (2, empty, false, false, 0.72),
        (2, outside, false, false, 0.0),
        (2, inside, false, false, -0.28),
        (2, both, false, false, -1.0),
        (1, outside, false, false, -1.0),
        (3, inside, false, false, -0.28),
        (2, right, false, false, 0.72),
        (2, empty, true, false, 0.72),
        (2, empty, false, true, 0.72),
    ];
    for (columns, borders, outer_end, lower_row, delta) in cases {
        let mut table = grid(1 + usize::from(lower_row), columns, true, Some(70.0), borders);
        if outer_end {
            table.rows[0].cells[0].props.borders = Some(right);
        }
        if lower_row {
            table.rows[1].cells[columns - 1].props.borders =
                Some(Borders { outer: [None, None, None, Some(Border::single(5.0))], ..Default::default() });
        }
        for (mode, shift) in [(14, 0.0), (15, delta)] {
            near(left_edge(&table_doc(table.clone(), mode)), 142.0 + shift);
        }
    }
}

#[test]
fn the_first_rows_resolved_border_controls_mirrored_inline_and_normal_table_starts() {
    let b2 = Some(Border::single(2.0));
    let b6 = Some(Border::single(6.0));
    let cases = [
        (Borders { outer: [None, None, None, b2], ..Default::default() }, 1.0),
        (Borders { seams: [None, b2], ..Default::default() }, 1.0),
        (Borders { outer: [None, None, None, b2], seams: [None, b2] }, 2.0),
        (Borders { seams: [None, b6], ..Default::default() }, 3.0),
        (Borders { outer: [None, b2, None, None], ..Default::default() }, 0.0),
    ];
    for (rtl, mode) in [(true, 15), (true, 14), (false, 15)] {
        let control = left_edge(&table_doc(grid(1, 2, rtl, None, Borders::default()), mode));
        for (borders, displacement) in cases {
            if !rtl && borders.outer[3].is_some() {
                continue;
            }
            let expected = if rtl && mode == 15 { displacement } else { 0.0 };
            near(left_edge(&table_doc(grid(1, 2, rtl, None, borders), mode)), control - expected);
        }
    }
    for x in [None, Some(0.0)] {
        for exception in [false, true] {
            let outside = Borders { outer: [None, None, None, Some(Border::single(8.0))], ..Default::default() };
            let mut table = grid(2, 2, false, x, outside);
            if exception {
                table.rows[0].props.exceptions = Some(Box::new(TableProps {
                    borders: Some(Borders { outer: [None, None, None, b2], ..Default::default() }),
                    ..Default::default()
                }));
            }
            let layout = table_doc(table, 15);
            for row in 0..2 {
                near(leading_text(&layout, row), 77.4 + if exception { 1.0 } else { 4.0 });
            }
        }
    }
}
