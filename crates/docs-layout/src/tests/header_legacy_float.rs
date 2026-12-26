//! Header wrapping varies with Office compatibility mode.

use skaf_docs_model::{
    Document, Paragraph, PartKind, Path, StoryRef,
    para::{Anchor, Float, Wrap},
    para_block,
    props::LineSpacing,
};

use super::{DocLayout, Placed, lay, rect_shape};

const HEADER: f32 = 17.3;
const HEIGHT: f32 = 29.55;
const WIDTH: f32 = 451.65;

fn add_shape(paragraph: &mut Paragraph, width: f32, height: f32, placement: Float) {
    paragraph.push_object(rect_shape(width, height, placement), &Default::default());
}

fn floating(wrap: Wrap, y: f32) -> Float {
    Float { wrap, v_rel: Anchor::Paragraph, h_rel: Anchor::Column, x: 31.6, y, ..Default::default() }
}

fn header(
    mode: u32,
    header_top: f32,
    margin: f32,
    lines: &[&str],
    spacing: Option<f32>,
    after: f32,
    anchored: Option<(usize, f32, f32, Float)>,
) -> DocLayout {
    crate::test_fonts();
    let mut document = Document::from_text("Body text.");
    document.settings.compat_mode = Some(mode);
    document.last_section.header = header_top;
    document.last_section.margin_top = margin;
    let blocks = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let mut paragraph = Paragraph::new();
            paragraph.props.space_before = Some(0.);
            paragraph.props.space_after = Some(after);
            paragraph.props.line_spacing = spacing.map(LineSpacing::fixed);
            if let Some((owner, w, h, placement)) = anchored.as_ref()
                && *owner == index
            {
                add_shape(&mut paragraph, *w, *h, placement.clone());
            }
            paragraph.push_text(line, &Default::default());
            para_block(paragraph)
        })
        .collect();
    let id = document.add_part(PartKind::Header, blocks);
    document.last_section.headers.default = Some(id);
    lay(&document)
}

fn single(mode: u32, anchor: Option<Float>, after: f32) -> DocLayout {
    header(mode, HEADER, 20., &["Header line"], None, after, anchor.map(|float| (0, WIDTH, HEIGHT, float)))
}

fn first_body(layout: &DocLayout) -> f32 {
    layout.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, y, .. } => Some(*y),
            _ => None,
        })
        .unwrap()
}

fn lines(layout: &DocLayout) -> Vec<(f32, f32)> {
    layout.pages[0]
        .header
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { x, y, para, l0, .. } => Some((*x + para.lines[*l0].left, *y)),
            _ => None,
        })
        .collect()
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.5, "{a} vs {b}");
}

#[test]
fn old_headers_keep_their_line_beside_a_top_bottom_shape() {
    let shape = floating(Wrap::TopAndBottom, 7.2);
    let control = single(14, None, 0.);
    let current = single(15, Some(shape.clone()), 0.);
    let previous = single(14, Some(shape.clone()), 0.);
    let bound = HEADER + 7.2 + HEIGHT;
    near(lines(&previous)[0].1, lines(&control)[0].1);
    near(first_body(&previous), bound);
    assert!(lines(&current)[0].1 > bound - 0.5);
    assert!(first_body(&current) > first_body(&previous) + 5.);
    for mode in [11, 12] {
        let older = single(mode, Some(shape.clone()), 0.);
        near(first_body(&older), first_body(&previous));
        near(lines(&older)[0].1, lines(&previous)[0].1);
        assert!(lines(&current)[0].1 > lines(&older)[0].1 + 5.);
    }
}

#[test]
fn a_far_below_shape_does_not_add_height_and_square_wrap_does_not_move_the_old_header() {
    let baseline = single(14, None, 0.);
    for mode in [14, 15] {
        near(first_body(&single(mode, Some(floating(Wrap::TopAndBottom, 78.)), 0.)), first_body(&baseline));
    }
    let square = single(14, Some(floating(Wrap::Square, 7.2)), 0.);
    near(lines(&square)[0].1, lines(&baseline)[0].1);
    near(first_body(&square), first_body(&baseline));
}

#[test]
fn narrow_logo_wrapping_keeps_line_height_and_obeys_the_compatibility_mode() {
    let labels = ["First line", "Second line", "Third line"];
    for mode in 11..=15 {
        let plain = header(mode, 30., 72., &labels, Some(12.), 0., None);
        let original = lines(&plain);
        assert_eq!(original.len(), labels.len());
        for style in [Wrap::Square, Wrap::Tight, Wrap::Through] {
            let logo = Float { wrap: style, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: 8., ..Default::default() };
            let shown = header(mode, 30., 72., &labels, Some(12.), 0., Some((0, 60., 60., logo)));
            let framed = lines(&shown);
            assert_eq!(framed.len(), original.len());
            for ((x, y), &(before, top)) in framed.into_iter().zip(&original) {
                near(y, top);
                if mode == 14 || mode < 14 && style == Wrap::Square {
                    near(x, before);
                } else {
                    assert!(x > before + 59.5, "{mode} {style:?}: x {x}");
                }
            }
            near(first_body(&shown), first_body(&plain));
        }
    }
}

#[test]
fn body_paragraphs_still_clear_their_own_floats() {
    let body_start = |mode| {
        let mut document = Document::from_text("Body text.");
        document.settings.compat_mode = Some(mode);
        document.last_section.margin_top = 20.;
        let text = document.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        let shape = rect_shape(WIDTH, HEIGHT, floating(Wrap::TopAndBottom, 7.2));
        text.insert_object(0, shape, &Default::default()).unwrap();
        first_body(&lay(&document))
    };
    near(body_start(14), body_start(15));
    assert!(body_start(14) >= 20. + 7.2 + HEIGHT - 0.5);
}

#[test]
fn spacing_below_the_object_and_its_start_in_after_spacing_affect_the_header_extent() {
    let initial = floating(Wrap::TopAndBottom, 7.2);
    let before = first_body(&single(14, Some(initial.clone()), 0.));
    let after = first_body(&single(14, Some(Float { dist_bottom: 14.4, ..initial }), 0.));
    near(after - before, 14.4);
    let overlap = single(14, Some(floating(Wrap::TopAndBottom, 15.)), 10.);
    near(first_body(&overlap), HEADER + 15. + HEIGHT);
}

#[test]
fn an_object_anchored_to_the_second_header_line_does_not_move_its_own_lines() {
    let labels = ["First line", "Second line", "Third line"];
    let fixture = |object| header(14, HEADER, 20., &labels, None, 0., object);
    let base = lines(&fixture(None));
    let box_placement = Float { wrap: Wrap::TopAndBottom, h_rel: Anchor::Page, v_rel: Anchor::Page, x: 72., y: 60., ..Default::default() };
    let with = fixture(Some((1, WIDTH, HEIGHT, box_placement)));
    let measured = lines(&with);
    assert_eq!(base.len(), measured.len());
    for ((_, a), (_, b)) in measured.into_iter().zip(base) {
        near(a, b);
    }
    near(first_body(&with), 60. + HEIGHT);
}
