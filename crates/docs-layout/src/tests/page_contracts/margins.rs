use super::*;
use skaf_docs_model::{
    PartKind,
    para::{Anchor, Float, FloatAlign, Wrap},
    props::{HeightRule, LineSpacing, NumRef, TableFloat},
};

const FRAME_INSET: f32 = 32.;
const LINE_HEIGHT: f32 = 13.;
const LINE_COUNT: f32 = 5.;
const MEASURED: f32 = FRAME_INSET + LINE_COUNT * LINE_HEIGHT;
const DECLARED: f32 = 22.;
const RELATIVE_OFFSET: f32 = -17.;
const FLOAT_HEIGHT: f32 = 12.;
const FLOAT_X: f32 = 274.;

fn five_lines() -> Paragraph {
    let mut text = Paragraph::with_text("Survey\nSector\nMap\nCode\nDate", Default::default());
    text.props.line_spacing = Some(LineSpacing::fixed(LINE_HEIGHT));
    text.props.space_before = Some(0.);
    text.props.space_after = Some(0.);
    text
}

fn drawing(anchor: Anchor, align: Option<FloatAlign>, wrap: Wrap, vertical: f32) -> Float {
    Float { h_rel: Anchor::Page, v_rel: anchor, v_align: align, wrap, x: FLOAT_X, y: vertical, ..Default::default() }
}

fn set_part(doc: &mut Document, kind: PartKind, items: Vec<Arc<Block>>) -> u32 {
    let id = doc.add_part(kind, items);
    match kind {
        PartKind::Header => doc.last_section.headers.default = Some(id),
        PartKind::Footer => doc.last_section.footers.default = Some(id),
        _ => unreachable!(),
    }
    id
}

fn doc_with_margin(top: f32) -> Document {
    let mut doc = Document::from_text("Sheet contents");
    let s = &mut doc.last_section;
    s.header = FRAME_INSET;
    s.footer = FRAME_INSET;
    s.margin_top = top;
    s.margin_bottom = DECLARED;
    doc
}

fn relative(area: (f32, f32), alignment: Option<FloatAlign>, size: f32, offset: f32) -> f32 {
    let (start, extent) = area;
    start
        + match alignment {
            Some(FloatAlign::Center) => (extent - size) / 2.,
            Some(FloatAlign::End) => extent - size,
            Some(_) => 0.,
            None => offset,
        }
}

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.011, "expected {expected}, got {actual}");
}

fn only_shape(items: &[Placed]) -> Rect {
    let [found] = shapes(items).try_into().expect("single drawing");
    found
}

fn first_cell(items: &[Placed]) -> Rect {
    items.iter().find_map(|item| if let Placed::Cell { rect, .. } = item { Some(*rect) } else { None }).unwrap()
}

fn header_shape(doc: &mut Document, mut para: Paragraph, w: f32, h: f32, float: Float, default: bool) -> u32 {
    para.push_object(rect_shape(w, h, float), &Default::default());
    let items = vec![skaf_docs_model::para_block(para)];
    if default {
        set_part(doc, PartKind::Header, items)
    } else {
        let id = doc.add_part(PartKind::Header, items);
        doc.last_section.headers.even = Some(id);
        id
    }
}

#[test]
fn header_shape_anchors_use_their_own_vertical_reference_areas() {
    for top in [66., 129.] {
        for anchor in
            [Anchor::Margin, Anchor::TopMargin, Anchor::InsideMargin, Anchor::Page, Anchor::Paragraph, Anchor::BottomMargin, Anchor::OutsideMargin]
        {
            for align in [None, Some(FloatAlign::Start), Some(FloatAlign::Center), Some(FloatAlign::End)] {
                let mut doc = doc_with_margin(top);
                header_shape(&mut doc, five_lines(), 46., FLOAT_HEIGHT, drawing(anchor, align, Wrap::BehindText, RELATIVE_OFFSET), true);
                let plan = lay(&doc);
                let page = &plan.pages[0];
                near(page.body.y, top.max(MEASURED));
                let end = page.h - doc.last_section.margin_bottom;
                let region = match anchor {
                    Anchor::Margin => (page.body.y, end - page.body.y),
                    Anchor::TopMargin | Anchor::InsideMargin => (0., top),
                    Anchor::Page => (0., page.h),
                    Anchor::BottomMargin | Anchor::OutsideMargin => (end, DECLARED),
                    _ => (FRAME_INSET, 0.),
                };
                near(only_shape(&page.header).y, relative(region, align, FLOAT_HEIGHT, RELATIVE_OFFSET));
            }
        }
    }
}

#[test]
fn floating_drawings_in_margin_tables_keep_their_reference_and_hit_area() {
    for anchor in [Anchor::Margin, Anchor::Page, Anchor::TopMargin] {
        for align in [None, Some(FloatAlign::Center)] {
            let mut doc = doc_with_margin(63.);
            doc.last_section.margin_bottom = 74.;
            let mut table_cell = Paragraph::with_text("Marker", Default::default());
            let float = Float { outside_cell: true, ..drawing(anchor, align, Wrap::BehindText, RELATIVE_OFFSET) };
            table_cell.push_object(rect_shape(41., FLOAT_HEIGHT, float), &Default::default());
            let mut table = Table::new(1, 1, 46.);
            table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(table_cell)];
            let shared = Arc::new(Block::Grid(table));
            set_part(&mut doc, PartKind::Header, vec![skaf_docs_model::para_block(five_lines()), shared.clone()]);
            set_part(&mut doc, PartKind::Footer, vec![shared]);
            let plan = lay(&doc);
            let page = &plan.pages[0];
            let margin = doc.last_section.margin_top;
            assert!(page.body.y > margin);
            for (items, effective_top) in [(&page.header, page.body.y), (&page.footer, margin)] {
                let area = match anchor {
                    Anchor::Margin => (effective_top, page.h - effective_top - doc.last_section.margin_bottom),
                    Anchor::TopMargin => (0., margin),
                    _ => (0., page.h),
                };
                let goal = relative(area, align, FLOAT_HEIGHT, RELATIVE_OFFSET);
                near(only_shape(items).y, goal);
                let hit = items.iter().find_map(|item| if let Placed::Object { rect, .. } = item { Some(rect) } else { None }).unwrap();
                near(hit.y, goal);
            }
        }
    }
}

#[test]
fn header_uses_rendered_body_bottom_for_unobstructed_behind_text_shapes() {
    for has_footer in [false, true] {
        for alignment in [FloatAlign::Center, FloatAlign::End] {
            let mut doc = doc_with_margin(DECLARED);
            header_shape(&mut doc, five_lines(), 47., FLOAT_HEIGHT, drawing(Anchor::Margin, Some(alignment), Wrap::BehindText, 0.), true);
            if has_footer {
                set_part(&mut doc, PartKind::Footer, vec![skaf_docs_model::para_block(five_lines())]);
            }
            let layout = lay(&doc);
            let page = &layout.pages[0];
            assert!(page.body.y > DECLARED);
            assert_eq!(page.body.bottom() < page.h - DECLARED - 1., has_footer);
            near(only_shape(&page.header).y, relative((page.body.y, page.body.h), Some(alignment), FLOAT_HEIGHT, 0.));
        }
    }
}

fn margin_sized_obstruction(doc: &Document, wrapping: Wrap) -> (f32, f32, Float) {
    let page = &doc.last_section;
    let height = page.page_h - (MEASURED + DECLARED + 29.);
    (page.page_w, height, Float { x: 0., ..drawing(Anchor::Margin, Some(FloatAlign::End), wrapping, 0.) })
}

fn obstructed_doc(wrap: Wrap, exact_top: bool, separate_even: bool, list: bool) -> (Document, u32, f32) {
    let mut doc = doc_with_margin(if exact_top { -DECLARED } else { DECLARED });
    doc.body = (0..3)
        .map(|n| {
            let mut p = Paragraph::with_text(&format!("Survey page {n}"), Default::default());
            p.props.page_break_before = Some(n != 0);
            skaf_docs_model::para_block(p)
        })
        .collect();
    doc.settings.even_odd_headers = true;
    let (width, height, object) = margin_sized_obstruction(&doc, wrap);
    let mut para = five_lines();
    if list {
        let num = Arc::make_mut(&mut doc.numbering).add_list(skaf_docs_model::ListKind::Numbered);
        para.props.numbering = Some(NumRef::new(num, 0));
    }
    let header = header_shape(&mut doc, para, width, height, object, !separate_even);
    if separate_even {
        let short = Paragraph::with_text("Small masthead", Default::default());
        set_part(&mut doc, PartKind::Header, vec![skaf_docs_model::para_block(short)]);
    } else {
        doc.last_section.headers.even = Some(header);
    }
    let footer = set_part(&mut doc, PartKind::Footer, vec![skaf_docs_model::para_block(five_lines())]);
    doc.last_section.footers.even = Some(footer);
    (doc, header, height)
}

#[test]
fn a_wrapping_header_uses_declared_margins_only_when_its_measured_height_would_change() {
    for wrap in [Wrap::Square, Wrap::BehindText] {
        let (doc, header, height) = obstructed_doc(wrap, false, false, false);
        let layout = lay(&doc);
        assert_eq!(layout.pages.len(), 3);
        assert_eq!(layout.pages[1].hf_slot, crate::placed::HfSlot::Even);
        for page in &layout.pages {
            assert_eq!(page.header_story, Some(header));
            near(page.body.y, MEASURED);
            near(page.body.bottom(), page.h - MEASURED);
            let mut lines = page.header.iter().filter_map(|item| if let Placed::Lines { y, .. } = item { Some(*y) } else { None });
            near(lines.next().unwrap(), FRAME_INSET);
            assert!(lines.next().is_none());
            let bottom = if wrap == Wrap::Square { page.h - DECLARED } else { page.body.bottom() };
            near(only_shape(&page.header).y, bottom - height);
        }
    }
}

#[test]
fn an_exact_top_margin_leaves_the_wrapping_header_in_the_rendered_area() {
    let (doc, header, height) = obstructed_doc(Wrap::Square, true, false, false);
    let layout = lay(&doc);
    let page = &layout.pages[0];
    assert_eq!(page.header_story, Some(header));
    near(page.body.y, DECLARED);
    near(page.body.bottom(), page.h - MEASURED);
    near(only_shape(&page.header).y, page.body.bottom() - height);
    let bottom = page
        .header
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { y, para, l0, l1, .. } => crate::item_bottom(*y, para, *l0, *l1),
            _ => None,
        })
        .reduce(f32::max)
        .unwrap();
    assert!(bottom > page.body.y);
}

#[test]
fn distinct_even_headers_keep_rendered_margins_and_retries_count_labels_once() {
    let collect_labels = |wrap| {
        let (doc, _, _) = obstructed_doc(wrap, false, false, true);
        let layout = lay(&doc);
        assert!(layout.pages.len() >= 2);
        layout
            .pages
            .iter()
            .map(|page| {
                page.header.iter().find_map(|item| match item {
                    Placed::Lines { para, .. } => para.label.as_ref().map(|label| label.text.clone()),
                    _ => None,
                })
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(collect_labels(Wrap::Square), collect_labels(Wrap::BehindText));
    let even_shape_y = |wrap| {
        let (doc, header, height) = obstructed_doc(wrap, false, true, false);
        let layout = lay(&doc);
        let page = &layout.pages[1];
        assert_eq!(page.header_story, Some(header));
        assert_eq!(page.hf_slot, crate::placed::HfSlot::Even);
        let actual = only_shape(&page.header).y;
        near(actual, page.body.bottom() - height);
        actual
    };
    near(even_shape_y(Wrap::Square), even_shape_y(Wrap::BehindText));
}

fn floating_table(placement: TableFloat, height: f32) -> Arc<Block> {
    let mut table = Table::new(1, 1, 58.);
    table.rows[0].props.height = Some(height);
    table.rows[0].props.height_rule = HeightRule::Exact;
    table.props.float = Some(placement);
    Arc::new(Block::Grid(table))
}

fn margin_table(align: Option<FloatAlign>, height: f32) -> Arc<Block> {
    floating_table(
        TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Margin, x: FLOAT_X, y: RELATIVE_OFFSET, v_align: align, ..Default::default() },
        height,
    )
}

#[test]
fn a_floating_table_in_a_header_uses_the_same_margin_as_a_drawing() {
    for top in [63., 136.] {
        for align in [None, Some(FloatAlign::Center), Some(FloatAlign::End)] {
            let mut doc = doc_with_margin(top);
            set_part(&mut doc, PartKind::Header, vec![skaf_docs_model::para_block(five_lines()), margin_table(align, FLOAT_HEIGHT)]);
            let layout = lay(&doc);
            let page = &layout.pages[0];
            near(page.body.y, top.max(MEASURED));
            let extent = (page.h - page.body.y - DECLARED).max(18.);
            near(first_cell(&page.header).y, relative((page.body.y, extent), align, FLOAT_HEIGHT, RELATIVE_OFFSET));
            assert_eq!(page.header.iter().filter(|it| matches!(it, Placed::Cell { .. })).count(), 1);
        }
    }
}

#[test]
fn body_floats_avoid_only_the_header_table_that_is_drawn() {
    const HEIGHT: f32 = 18.;
    for permitted in [false, true] {
        let mut doc = doc_with_margin(61.);
        let y = MEASURED + RELATIVE_OFFSET;
        set_part(&mut doc, PartKind::Header, vec![skaf_docs_model::para_block(five_lines()), margin_table(None, HEIGHT)]);
        doc.body.insert(
            0,
            floating_table(TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Page, x: FLOAT_X, y, overlap: permitted, ..Default::default() }, HEIGHT),
        );
        let plan = lay(&doc);
        let page = &plan.pages[0];
        assert!(page.body.y > doc.last_section.margin_top);
        let header = first_cell(&page.header);
        let body = first_cell(&page.items);
        near(header.y, y);
        if permitted {
            near(body.y, y);
        } else {
            assert!(body.y >= header.bottom() - 0.01);
        }
    }

    let (mut doc, h, _) = obstructed_doc(Wrap::Square, false, false, false);
    doc.body.truncate(1);
    doc.parts.get_mut(&h).unwrap().blocks.push(margin_table(Some(FloatAlign::End), HEIGHT));
    let page_height = doc.last_section.page_h;
    let intended = page_height - MEASURED - HEIGHT;
    doc.body
        .insert(0, floating_table(TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Page, x: FLOAT_X, y: intended, ..Default::default() }, HEIGHT));
    let plan = lay(&doc);
    let page = &plan.pages[0];
    near(first_cell(&page.header).y, page_height - DECLARED - HEIGHT);
    near(first_cell(&page.items).y, intended);
}
