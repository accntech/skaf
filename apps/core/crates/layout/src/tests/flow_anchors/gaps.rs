use super::*;

fn fixture(after: f32, before: f32) -> Document {
    crate::test_fonts();
    let mut doc = Document::from_text("Weather\nForecast for the next few days");
    for row in [0, 1] {
        let p = &mut doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().props;
        p.space_before = Some(if row == 0 { 0. } else { before });
        p.space_after = Some(after);
        p.contextual_spacing = Some(false);
        p.line_spacing = Some(LineSpacing::fixed(15.));
    }
    doc
}
fn origin(view: &DocLayout, row: usize) -> (usize, f32) {
    let key = Path::top(row);
    view.pages
        .iter()
        .enumerate()
        .find_map(|(n, page)| {
            page.items.iter().find_map(|item| match item {
                Placed::Lines { story: StoryRef::Body, path, y, .. } if path == &key => Some((n, *y)),
                _ => None,
            })
        })
        .unwrap()
}
fn rule(doc: &mut Document, row: usize, y: f32, w: f32, h: f32, wrap: Wrap) {
    let mut options = Float { y, wrap, ..Float::default() };
    options.h_rel = Anchor::Column;
    options.v_rel = Anchor::Paragraph;
    doc.insert_object(&Pos::body(row, 0), rect_shape(w, h, options), &Default::default()).unwrap();
}
fn approx(a: f32, b: f32) {
    assert!((a - b).abs() < 0.02, "{a} should be {b}");
}

#[test]
fn shape_alignment_obeys_the_named_reference_rectangle() {
    for variant in 0..4 {
        let mut doc = fixture(0., 0.);
        let mut f = Float { wrap: Wrap::InFrontOfText, ..Float::default() };
        match variant {
            0 => {
                f.h_rel = Anchor::Margin;
                f.h_align = Some(FloatAlign::Center);
                f.x = 900.;
            }
            1 => {
                f.h_rel = Anchor::Page;
                f.h_align = Some(FloatAlign::End);
            }
            2 => {
                f.h_rel = Anchor::LeftMargin;
                f.x = 16.;
            }
            _ => {
                f.v_rel = Anchor::BottomMargin;
                f.v_align = Some(FloatAlign::Start);
            }
        }
        doc.insert_object(&Pos::body(0, 0), rect_shape(80., 36., f), &Default::default()).unwrap();
        let v = lay(&doc);
        let sheet = &v.pages[0];
        let area = shapes(&sheet.items)[0];
        match variant {
            0 => approx(area.x + 40., sheet.w / 2.),
            1 => approx(area.right(), sheet.w),
            2 => approx(area.x, 16.),
            _ => approx(area.y, sheet.h - doc.last_section.margin_bottom),
        }
    }
}

#[test]
fn wrapping_uses_only_the_part_of_the_gap_that_was_laid_out() {
    for (after, before, context, new_page, above, shift) in [
        (0., 14., false, false, 5., 9.),
        (0., 14., false, false, -5., 19.),
        (14., 0., false, false, 5., 0.),
        (14., 14., false, false, 6., 0.),
        (9., 14., false, false, 3., 2.),
        (9., 14., false, false, 8., 0.),
        (14., 14., false, false, -4., 4.),
        (9., 14., false, false, -3., 8.),
        (14., 14., true, false, 6., 0.),
        (0., 14., false, true, 5., 0.),
    ] {
        let mut d = fixture(after, before);
        let second = &mut d.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props;
        second.contextual_spacing = Some(context);
        second.page_break_before = Some(new_page);
        let original = lay(&d);
        let anchor = usize::from(new_page);
        let (expected_page, base) = origin(&original, 1);
        let offset = base - origin(&original, anchor).1 - above - 1.;
        rule(&mut d, anchor, offset, 125., 1., Wrap::TopAndBottom);
        let placed = lay(&d);
        let (page, top) = origin(&placed, 1);
        assert_eq!(page, expected_page);
        let marks = shapes(&placed.pages[page].items);
        assert_eq!(marks.len(), 1);
        approx(marks[0].bottom(), base - above);
        approx(top - base, shift);
    }
}

#[test]
fn vertical_clearance_can_restart_spacing_but_skipped_columns_do_not() {
    for (width, offset, height, expected) in [(0., 16., 9., 37.), (520., 18., 3., 30.), (520., 32., 5., 37.), (445., 32., 5., 37.)] {
        let mut doc = fixture(0., 12.);
        let initial = lay(&doc);
        let at = origin(&initial, 1).1;
        let delta = at - origin(&initial, 0).1;
        if width == 0. {
            rule(&mut doc, 0, delta - 9., 120., 5., Wrap::TopAndBottom);
        } else {
            rule(&mut doc, 0, delta, width, 30., Wrap::Square);
        }
        rule(&mut doc, 0, delta + offset, 90., height, Wrap::TopAndBottom);
        let v = lay(&doc);
        assert_eq!(shapes(&v.pages[0].items).len(), 2);
        approx(origin(&v, 1).1, at + expected);
    }
}

#[test]
fn first_line_and_caret_clear_the_anchored_shape_together() {
    crate::test_fonts();
    let mut d = Document::from_text("See the map below");
    let opts = Float { wrap: Wrap::TopAndBottom, dist_bottom: 8., v_rel: Anchor::Paragraph, h_rel: Anchor::Column, ..Default::default() };
    d.insert_object(&Pos::body(0, 0), rect_shape(170., 82., opts), &Default::default()).unwrap();
    let view = lay(&d);
    let y = origin(&view, 0).1;
    approx(y, shapes(&view.pages[0].items)[0].bottom() + 8.);
    assert!((view.caret(&Pos::body(0, 5)).unwrap().top - y).abs() < 2.);
}

#[test]
fn kept_text_moving_to_page_two_does_not_repeat_the_first_gap() {
    crate::test_fonts();
    let tail = 49;
    let mut doc = Document::from_text(&format!("{}{}", "row\n".repeat(tail), "large area ".repeat(45)));
    for i in 0..=tail {
        let p = &mut doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props;
        p.widow_control = Some(false);
        p.keep_lines = Some(i == tail);
        p.line_spacing = Some(LineSpacing::fixed(13.));
        p.space_before = Some(if i == tail { 15. } else { 0. });
        p.space_after = Some(0.);
    }
    rule(&mut doc, tail, 0., 170., 3., Wrap::TopAndBottom);
    let view = lay(&doc);
    assert_eq!(view.pages.len(), 2);
    let (page, y) = origin(&view, tail);
    assert_eq!(page, 1);
    approx(y, shapes(&view.pages[page].items)[0].bottom());
}
