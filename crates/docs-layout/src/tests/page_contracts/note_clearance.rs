use super::*;
use skaf_docs_model::{
    fill::{Gradient, GradientFlip, GradientKind, PathShape},
    props::Rgb,
    wordart::GradStop,
};

type Fragment = (usize, usize, usize, f32);

pub(in crate::tests) fn para_pieces(plan: &DocLayout, row: usize) -> (Vec<Fragment>, usize) {
    let mut count = 0;
    let mut spans = Vec::new();
    for (page, placement) in plan.pages.iter().enumerate() {
        for item in &placement.items {
            let Placed::Lines { story: StoryRef::Body, path, para, l0, l1, y, .. } = item else { continue };
            if path.0.as_slice() == [row as u32]
                && let Some(bottom) = crate::item_bottom(*y, para, *l0, *l1)
            {
                count = para.lines.len();
                spans.push((page, *l0, *l1, bottom));
            }
        }
    }
    (spans, count)
}

pub(in crate::tests) fn para_props(doc: &mut Document, row: usize) -> &mut ParaProps {
    &mut doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().props
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clearance {
    NoNote,
    Explicit,
    ContextualNext,
    UnresolvedListNext,
}

const BLOCK: usize = 16;
const GAP: f32 = 7.;

fn shifting_page(inset: f32, mode: Clearance) -> (Document, Option<u32>) {
    let mut lines = vec!["Start of register".to_owned()];
    lines.extend((0..BLOCK - 1).map(|n| format!("Survey entry {n}")));
    lines.push("Along the shaded riverbank, each marked level records elevation and time. ".repeat(8));
    lines.push("End of register".into());
    let mut doc = Document::from_text(&lines.join("\n"));
    para_props(&mut doc, 0).space_before = Some(inset);
    let rule = para_props(&mut doc, BLOCK);
    rule.space_after = Some(GAP);
    rule.widow_control = Some(true);
    if mode == Clearance::ContextualNext {
        para_props(&mut doc, BLOCK + 1).contextual_spacing = Some(true);
    }
    if mode == Clearance::UnresolvedListNext {
        let num = Arc::make_mut(&mut doc.numbering).add_list(skaf_docs_model::ListKind::Numbered);
        let item = para_props(&mut doc, BLOCK);
        item.numbering = Some(skaf_docs_model::props::NumRef::new(num, 0));
        item.space_after_auto = Some(true);
        para_props(&mut doc, BLOCK + 1).numbering = Some(skaf_docs_model::props::NumRef::new(30_000, 0));
    }
    let final_byte = doc.body[BLOCK].as_para().unwrap().len();
    let note = (mode != Clearance::NoNote).then(|| footnote(&mut doc, &Pos::body(BLOCK, final_byte), "Height recorded at the eastern edge."));
    (doc, note)
}

#[test]
fn note_separators_preserve_required_clearance_even_if_the_next_paragraph_has_different_spacing() {
    crate::test_fonts();
    for mode in [Clearance::Explicit, Clearance::ContextualNext, Clearance::UnresolvedListNext] {
        let required = if mode == Clearance::UnresolvedListNext { skaf_docs_model::resolve::AUTO_SPACING } else { GAP };
        let mut split = false;
        for up in 0..=300 {
            let (doc, id) = shifting_page(up as f32, mode);
            let view = lay(&doc);
            let (pieces, lines) = para_pieces(&view, BLOCK);
            let last = pieces.last().unwrap();
            assert!(lines >= 4);
            assert_eq!(last.2, lines);
            let note = note_pieces(&view, id.unwrap());
            assert_eq!(note[0].0, last.0);
            assert!(note[0].3 - NOTE_SEP - last.3 >= required - 0.01, "after moving top by {up}");
            if pieces.len() > 1 {
                assert_eq!(pieces.len(), 2);
                assert!(pieces.iter().all(|part| part.2 - part.1 >= 2));
                split = true;
            }
        }
        assert!(split, "test must cross a pagination boundary");
    }
}

#[test]
fn without_a_note_only_the_text_and_not_leading_or_trailing_space_has_to_fit() {
    crate::test_fonts();
    let mut tighter = false;
    for up in 0..=300 {
        let (doc, _) = shifting_page(up as f32, Clearance::NoNote);
        let placed = lay(&doc);
        let parts = para_pieces(&placed, BLOCK).0;
        let &(page, _, end, bottom) = parts.last().unwrap();
        let maximum = doc.last_section.page_h - doc.last_section.margin_bottom;
        let leading = placed.pages[page]
            .items
            .iter()
            .find_map(|item| {
                if let Placed::Lines { path, para, .. } = item
                    && path.0 == [BLOCK as u32]
                {
                    let line = &para.lines[end - 1];
                    Some((line.height - (line.baseline - line.top + line.text_desc)).max(0.))
                } else {
                    None
                }
            })
            .unwrap();
        assert!(bottom - leading <= maximum + 0.01, "text ends below the margin with {up} points of leading");
        tighter |= maximum - (bottom - leading) < GAP;
    }
    assert!(tighter);
}

#[test]
fn gradient_geometry_stretches_to_the_frame_and_interpolates_opacity() {
    use crate::display::{Paint, paint_for};
    let shape = Rect::new(14., 29., 124., 56.);
    let stops = vec![GradStop::new(0., Rgb::BLACK, 0.), GradStop::new(100., Rgb::WHITE, 40.)];
    let paint = |kind| {
        paint_for(
            &Fill::Gradient(Arc::new(Gradient { kind, stops: stops.clone(), tile: None, rot_with_shape: true, flip: GradientFlip::None })),
            shape,
        )
        .unwrap()
    };
    let center = (shape.x + shape.w / 2., shape.y + shape.h / 2.);
    for (direction, expected) in [(0., [(shape.x, center.1), (shape.right(), center.1)]), (90., [(center.0, shape.y), (center.0, shape.bottom())])] {
        let Paint::Linear { p0, p1, stops } = paint(GradientKind::Linear { angle: direction, scaled: false }) else { panic!("linear gradient") };
        for (actual, want) in [p0, p1].into_iter().zip(expected) {
            assert!((actual.0 - want.0).abs() < 0.011 && (actual.1 - want.1).abs() < 0.011);
        }
        assert_eq!(stops, [(0., Rgb::BLACK, 1.), (1., Rgb::WHITE, 0.6)]);
    }
    let Paint::Linear { p0, p1, .. } = paint(GradientKind::Linear { angle: 45., scaled: true }) else { panic!("scaled gradient") };
    assert!(p0.0 < center.0 && p0.1 < center.1 && p1.0 > center.0 && p1.1 > center.1);
    assert!(p1.0 - p0.0 < (p1.1 - p0.1) * shape.w / shape.h + 1.);
    let Paint::Radial { c, r, .. } = paint(GradientKind::Path { shape: PathShape::Circle, focus: [50.; 4] }) else { panic!("radial gradient") };
    assert_eq!(c, center);
    assert!((r - (shape.w / 2.).hypot(shape.h / 2.)).abs() < 0.01);
    let Paint::Radial { c, .. } = paint(GradientKind::Path { shape: PathShape::Rect, focus: [0., 0., 100., 100.] }) else {
        panic!("corner-centered gradient")
    };
    assert_eq!(c, (shape.x, shape.y));
    assert_eq!(
        paint_for(&Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb::WHITE, transparency: 70. }), shape),
        Some(Paint::Solid(Rgb::WHITE, 1. - 0.7))
    );
    let vertical = paint(GradientKind::Linear { angle: 90., scaled: false });
    assert_eq!(vertical.at(center.0, 0.), (Rgb::BLACK, 1.));
    assert_eq!(vertical.at(center.0, 999.), (Rgb::WHITE, 0.6));
    let (sample, alpha) = vertical.at(center.0, center.1);
    assert!((i32::from(sample.0) - 128).abs() <= 1 && (alpha - 0.8).abs() < 0.001);
}
