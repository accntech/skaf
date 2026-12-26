use super::*;
use skaf_docs_model::para::{Anchor, Float, Wrap};

const PADDING: f32 = 9.;
const NEXT_COLUMN: Rect = Rect { x: 345., y: 299., w: 96., h: 107. };
const OUTSIDE_PAPER: Rect = Rect { x: 0., y: 291., w: 19., h: 95. };
const PREVIOUS_PAGE: Rect = Rect { x: 72., y: 629., w: 147., h: 154. };

fn shape_at(bounds: Rect, horizontal: Anchor, vertical: Anchor) -> InlineObject {
    let placement = Float { h_rel: horizontal, v_rel: vertical, x: bounds.x, y: bounds.y, wrap: Wrap::Square, dist: PADDING, ..Default::default() };
    rect_shape(bounds.w, bounds.h, placement)
}

fn survey_columns(columns: u32, amount: usize, obstacle: Option<Rect>) -> Document {
    let text = (1..=amount).map(|value| format!("plot{value}")).collect::<Vec<_>>().join(" ");
    let mut doc = Document::from_text(&format!("Survey map\n{text}"));
    doc.last_section.columns.count = columns;
    if let Some(bounds) = obstacle {
        doc.insert_object(&Pos::body(0, 0), shape_at(bounds, Anchor::Page, Anchor::Page), &Default::default()).unwrap();
    }
    doc
}

pub(in crate::tests) fn line_boxes(plan: &DocLayout, page: usize, block: u32, column: f32) -> Vec<(f32, f32, f32, f32)> {
    plan.pages[page]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { path, para, l0, l1, x, y, story: StoryRef::Body, .. } if path.0 == [block] && (column - x).abs() <= 1. => {
                Some((*x, *y, &para.lines[*l0..*l1]))
            }
            _ => None,
        })
        .flat_map(|(x, y, lines)| {
            let base = lines.first().map_or(0., |line| line.top);
            lines.iter().map(move |line| {
                let top = y + line.top - base;
                (x + line.left, top, x + line.right, top + line.height)
            })
        })
        .collect()
}

fn check_clear(lines: &[(f32, f32, f32, f32)], obstacle: Rect) {
    let mut beside = 0;
    for &(left, top, right, bottom) in lines {
        if top >= obstacle.bottom() - 0.01 || bottom <= obstacle.y + 0.01 {
            continue;
        }
        assert!(
            left >= obstacle.right() + PADDING - 0.5 || right <= obstacle.x - PADDING + 0.5,
            "ink at {left}..{right} crosses obstacle {obstacle:?}"
        );
        beside += 1;
    }
    assert!(beside > 0, "test must place lines alongside a shape");
}

fn all_bytes_once(doc: &Document, view: &DocLayout) {
    let (_, spans) = super::field_pages::shown_and_ranges(view, 1);
    super::field_pages::assert_contiguous(&spans, doc.body[1].as_para().unwrap().len());
}

#[test]
fn a_second_column_wraps_around_its_obstacle_without_replacing_prior_objects() {
    crate::test_fonts();
    for own in [false, true] {
        let mut doc = survey_columns(2, 456, Some(NEXT_COLUMN));
        const OWN_WIDTH: f32 = 86.;
        if own {
            let dims = Rect::new(0., 0., OWN_WIDTH, 66.);
            doc.insert_object(&Pos::body(1, 0), shape_at(dims, Anchor::Column, Anchor::Paragraph), &Default::default()).unwrap();
        }
        let plan = lay(&doc);
        all_bytes_once(&doc, &plan);
        let first = &plan.pages[0];
        let right_column = first.body.x + doc.last_section.column_boxes()[1].0;
        check_clear(&line_boxes(&plan, 0, 1, right_column), NEXT_COLUMN);
        if own {
            let objects: Vec<_> = plan
                .pages
                .iter()
                .enumerate()
                .flat_map(|(sheet, page)| {
                    shapes(&page.items).into_iter().filter(|object| (object.w - OWN_WIDTH).abs() < 0.5).map(move |object| (sheet, object))
                })
                .collect();
            let [(page, object)] = objects.as_slice() else { panic!("the anchored object must appear once") };
            let top = line_boxes(&plan, 0, 1, first.body.x)[0].1;
            assert_eq!(*page, 0);
            assert!((object.x - first.body.x).abs() < 0.5 && (object.y - top).abs() < 20.);
        }
    }
}

#[test]
fn columns_share_unchanged_layout_when_no_nearby_obstacle_requires_relay() {
    crate::test_fonts();
    for outside in [None, Some(OUTSIDE_PAPER)] {
        let doc = survey_columns(2, 452, outside);
        WRAP_RELAYS.with(|count| count.set(0));
        let plan = lay(&doc);
        assert_eq!(WRAP_RELAYS.with(|count| count.get()), 0);
        all_bytes_once(&doc, &plan);
        if outside.is_none() {
            let pieces: Vec<_> = plan.pages[0]
                .items
                .iter()
                .filter_map(|item| match item {
                    Placed::Lines { path, para, story: StoryRef::Body, .. } if path.0 == [1] => Some(para),
                    _ => None,
                })
                .collect();
            let [first, second] = pieces.as_slice() else { panic!("expected two column fragments") };
            assert!(Arc::ptr_eq(first, second));
        }
    }
}

#[test]
fn an_obstruction_does_not_carry_over_to_the_next_page() {
    crate::test_fonts();
    let doc = survey_columns(1, 924, Some(PREVIOUS_PAGE));
    let shown = lay(&doc);
    assert!(shown.pages.len() > 1);
    all_bytes_once(&doc, &shown);
    let margin = doc.last_section.margin_left;
    check_clear(&line_boxes(&shown, 0, 1, margin), PREVIOUS_PAGE);
    let next = line_boxes(&shown, 1, 1, margin);
    assert!(!next.is_empty());
    assert!(next.iter().all(|line| line.0 < margin + 0.5));
}
