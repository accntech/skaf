use super::*;
use document::{
    para::{Anchor, Float, PAGE_BREAK, Wrap},
    props::{LineSpacing, Rgb},
    section::{PageVAlign, SectionProps},
};

fn compact(sections: &[&str], alignment: PageVAlign) -> Document {
    let mut doc = Document::from_text(&sections.join("\n"));
    for block in &mut doc.body {
        let Block::Text(p) = Arc::make_mut(block) else { panic!("expected a body paragraph") };
        p.props = ParaProps { space_before: Some(0.), space_after: Some(0.), line_spacing: Some(LineSpacing::fixed(15.)), ..Default::default() };
    }
    doc.last_section.valign = alignment;
    doc
}

fn bands(layout: &DocLayout) -> Vec<(usize, f32, f32)> {
    layout
        .pages
        .iter()
        .enumerate()
        .flat_map(|(page, content)| {
            content.items.iter().filter_map(move |item| match item {
                Placed::Lines { path, para, y, l0, l1, story: StoryRef::Body, .. } if path.0.len() == 1 => {
                    Some((page, *y, crate::item_bottom(*y, para, *l0, *l1)?))
                }
                _ => None,
            })
        })
        .collect()
}

fn approx(actual: f32, expected: f32, tolerance: f32) {
    assert!((actual - expected).abs() < tolerance, "{actual} should approximate {expected}");
}

fn start_and_end(rows: &[(usize, f32, f32)], top: f32, bottom: f32) {
    approx(rows[0].1, top, 0.5);
    approx(rows.last().unwrap().2, bottom, 0.5);
}

fn uniform_gap(rows: &[(usize, f32, f32)], minimum: f32) {
    let first = rows[1].1 - rows[0].2;
    assert!(first >= minimum);
    for pair in rows.windows(2) {
        approx(pair[1].1 - pair[0].2, first, 0.05);
    }
}

#[test]
fn alignment_distributes_the_available_vertical_room_between_body_blocks() {
    crate::test_fonts();
    let sample = ["Chapter title", "Subheading", "First entry"];
    let origin = lay(&compact(&sample, PageVAlign::Top));
    let body = origin.pages[0].body;
    let top = bands(&origin);
    approx(top[0].1, body.y, 0.5);
    let slack = body.h - (top[2].2 - top[0].1);
    let centered = bands(&lay(&compact(&sample, PageVAlign::Center)));
    approx(centered[0].1, body.y + slack / 2., 0.5);
    for pair in centered.windows(2) {
        approx(pair[1].1, pair[0].2, 0.05);
    }
    let bottom = bands(&lay(&compact(&sample, PageVAlign::Bottom)));
    approx(bottom[2].2, body.bottom(), 0.5);
    let justified = bands(&lay(&compact(&sample, PageVAlign::Justify)));
    start_and_end(&justified, body.y, body.bottom());
    uniform_gap(&justified, 100.);

    let single = bands(&lay(&compact(&["Amendment"], PageVAlign::Justify)));
    approx(single[0].1, body.y, 0.5);
    let marker = PAGE_BREAK.to_string();
    let manual = bands(&lay(&compact(&["Chapter", "Topic", "Entry", &marker, "Appendix"], PageVAlign::Justify)));
    assert_eq!(manual.iter().map(|line| line.0).collect::<Vec<_>>(), [0, 0, 0, 0, 1]);
    start_and_end(&manual[..4], body.y, body.bottom());
    uniform_gap(&manual[..4], 50.);
    approx(manual[4].1, body.y, 0.5);
}

#[test]
fn section_end_preserves_its_own_alignment_and_trailing_gap() {
    crate::test_fonts();
    for first in [PageVAlign::Top, PageVAlign::Justify] {
        let second = if first == PageVAlign::Top { PageVAlign::Justify } else { PageVAlign::Top };
        let mut doc = compact(&["A", "B", "C", "New section"], second);
        doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().section = Some(Box::new(SectionProps { valign: first, ..Default::default() }));
        let plan = lay(&doc);
        let body = plan.pages[0].body;
        let rows = bands(&plan);
        assert_eq!(rows.iter().map(|row| row.0).collect::<Vec<_>>(), [0, 0, 0, 1]);
        approx(rows[0].1, body.y, 0.5);
        approx(rows[3].1, plan.pages[1].body.y, 0.5);
        if first == PageVAlign::Justify {
            approx(rows[2].2, body.bottom(), 0.5);
        } else {
            for pair in rows[..3].windows(2) {
                approx(pair[1].1, pair[0].2, 0.05);
            }
        }
    }

    let mut doc = compact(&["Segment one", "Segment two", "Segment three"], PageVAlign::Justify);
    const TRAILING: f32 = 61.;
    doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().props.space_after = Some(TRAILING);
    let plan = lay(&doc);
    let body = plan.pages[0].body;
    let rows = bands(&plan);
    start_and_end(&rows, body.y, body.bottom() - TRAILING);
    uniform_gap(&rows, 100.);
}

#[test]
fn multiple_columns_are_not_vertically_justified_in_either_section_position() {
    for last_section in [false, true] {
        let measure = |align| {
            let mut cols = SectionProps::default();
            cols.columns.count = 2;
            cols.valign = align;
            let input: &[&str] =
                if last_section { &["Network", "Tracks", "Gauge", "Depot"] } else { &["Network", "Tracks", "Gauge", "Depot", "Next"] };
            let mut doc = compact(input, PageVAlign::Top);
            if last_section {
                doc.last_section = cols;
            } else {
                doc.para_mut(StoryRef::Body, &Path::top(3)).unwrap().section = Some(Box::new(cols));
            }
            bands(&lay(&doc))
        };
        assert_eq!(measure(PageVAlign::Justify), measure(PageVAlign::Top));
    }
}

#[test]
fn a_wholly_deleted_paragraph_keeps_layout_only_when_deletions_are_drawn() {
    crate::test_fonts();
    let mut doc = Document::from_text("Beginning\nOmitted item\nRemaining item");
    let omitted = Pos::body(1, 0);
    let next = Pos::body(2, 0);
    let props = &mut doc.para_mut(omitted.story, &omitted.path).unwrap().props;
    let border = Some(Border::single(0.8));
    props.borders = Some(Borders { outer: [border, border, border, border], ..Default::default() });
    props.shading = Some(Rgb(194, 199, 204));
    doc.format_range(&omitted, &next, &|c| c.del = Some(0)).unwrap();
    let reference = lay(&Document::from_text("Beginning\nRemaining item")).caret(&Pos::body(1, 0)).unwrap().top;
    for (hide_all, plain, moved_from, visible) in
        [(true, false, false, false), (false, false, true, true), (false, false, false, true), (false, true, false, false)]
    {
        let options = LayoutOptions { hide_deleted: hide_all, hide_marked: HideDeleted::marking(plain, moved_from), ..Default::default() };
        let plan = layout(&doc, &mut LayoutCache::new(), &options);
        let top = plan.caret(&next).unwrap().top;
        if visible {
            assert!(top > reference + 1.);
        } else {
            approx(top, reference, 0.01);
        }
        let drawn = plan.pages[0].items.iter().filter(|it| matches!(it, Placed::Fill { .. } | Placed::Rule { .. })).count();
        assert_eq!(drawn, if visible { 5 } else { 0 });
    }
}

#[test]
fn shading_and_floating_objects_use_their_required_paint_order() {
    crate::test_fonts();
    for (wrap, drawn_above_shading) in [(Wrap::Square, true), (Wrap::InFrontOfText, true), (Wrap::BehindText, false)] {
        let mut doc = Document::from_text("Introduction\n\n\n\n\n\n\nLast");
        for block in &mut doc.body {
            let Block::Text(p) = Arc::make_mut(block) else { panic!("expected a body paragraph") };
            p.props.shading = Some(Rgb(232, 228, 218));
        }
        let anchored = Float { wrap, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 94., y: 6., ..Default::default() };
        doc.insert_object(&Pos::body(0, 0), rect_shape(152., 110., anchored), &Default::default()).unwrap();
        let placed = lay(&doc);
        let painting = &placed.pages[0].items;
        let (object, rect) =
            painting.iter().enumerate().find_map(|(i, part)| if let Placed::Shape { rect, .. } = part { Some((i, rect)) } else { None }).unwrap();
        let mut overlaps = 0;
        for (index, part) in painting.iter().enumerate() {
            if let Placed::Fill { rect: fill, .. } = part
                && (rect.y..rect.bottom()).contains(&fill.y)
                && fill.y > rect.y
            {
                assert_eq!(object > index, drawn_above_shading, "{wrap:?} at {index}");
                overlaps += 1;
            }
        }
        assert!(overlaps >= 3, "{wrap:?} overlaps only {overlaps} fills");
    }
}

fn table_document(table: Table) -> Document {
    let mut doc = Document::from_text("Before the inventory\nAfter the inventory");
    doc.body.insert(1, Arc::new(Block::Grid(table)));
    doc
}

fn border_widths(table: Table) -> Vec<f32> {
    lay(&table_document(table)).pages[0]
        .items
        .iter()
        .filter_map(|item| if let Placed::Rule { border, .. } = item { Some(border.metrics.width) } else { None })
        .collect()
}

#[test]
fn row_border_exceptions_are_scoped_and_cell_edges_can_override_them() {
    use document::props::TableProps;
    crate::test_fonts();
    let mut table = Table::new(2, 2, 236.);
    table.props.style = None;
    table.rows[0].props.exceptions = Some(Box::new(TableProps { borders: Some(Borders::all(Border::single(0.75))), ..Default::default() }));
    table.rows[0].cells[0].props.borders = Some(Borders { outer: [Some(Border::single(2.25)), None, None, None], ..Default::default() });
    let mut strokes = border_widths(table);
    strokes.sort_by(f32::total_cmp);
    assert_eq!(strokes, [0.75, 0.75, 0.75, 0.75, 0.75, 0.75, 0.75, 2.25]);

    let mut table = Table::new(1, 1, 236.);
    let mut nil = Border::single(0.);
    nil.style = BorderStyle::None;
    table.rows[0].props.exceptions = Some(Box::new(TableProps { borders: Some(Borders::all(nil)), ..Default::default() }));
    table.rows[0].cells[0].props.borders = Some(Borders { outer: [None, Some(Border::single(2.25)), None, None], ..Default::default() });
    assert_eq!(border_widths(table), [2.25]);
}

#[test]
fn drawing_preserves_the_distinct_single_double_and_triple_strokes() {
    let mut table = Table::new(1, 1, 212.);
    table.props.style = None;
    let border = |style| Some(Border { style, color: None, metrics: From::from((0.75, 0.)) });
    table.props.borders = Some({
        let mut edges = Borders::default();
        edges.outer[0] = border(BorderStyle::Triple);
        edges.outer[1] = border(BorderStyle::Double);
        edges.outer[3] = border(BorderStyle::Single);
        edges.outer[2] = border(BorderStyle::Triple);
        edges
    });
    let doc = table_document(table);
    let plan = lay(&doc);
    let painted = display::page_display(&doc, &plan.pages[0], &Default::default());
    let lines: Vec<_> = painted.iter().filter_map(|item| if let display::Draw::Line { stroke, .. } = item { Some(*stroke) } else { None }).collect();
    assert_eq!(lines.len(), 4);
    for (kind, count) in [(display::Stroke::Solid, 1), (display::Stroke::Double, 1), (display::Stroke::Triple, 2)] {
        assert_eq!(lines.iter().filter(|&&line| line == kind).count(), count);
    }
}
