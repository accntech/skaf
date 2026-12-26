use super::*;
use skaf_docs_model::{
    connector::ShapeExtra,
    fill::Fill,
    freeform::{FreePath, Freeform, InkTool},
};

const INTERIOR: Rgb = Rgb(13, 67, 119);
const OUTLINE: Rgb = Rgb(232, 214, 180);

#[test]
fn compound_line_uses_separate_parallel_strokes() {
    use skaf_docs_model::connector::LineCompound;

    let bounds = Rect::new(1., 10., 40., 0.);
    let mut draws = Vec::new();
    line_draws(
        bounds,
        ShapeKind::Line,
        Some(OUTLINE),
        8.,
        Default::default(),
        &ShapeExtra { compound: LineCompound::ThickThin, ..Default::default() },
        &mut draws,
    );
    let [Draw::Path { segs: upper, stroke_width: thick, .. }, Draw::Path { segs: lower, stroke_width: thin, .. }] = draws.as_slice() else {
        panic!("expected two component strokes");
    };
    assert!(matches!(upper.as_slice(), [PathSeg::Move(1., 8.), PathSeg::Line(41., 8.)]));
    assert!(matches!(lower.as_slice(), [PathSeg::Move(1., 13.), PathSeg::Line(41., 13.)]));
    assert_eq!((*thick, *thin), (4., 2.));
}

fn commands(form: &Freeform, percent: f32) -> Vec<Draw> {
    let fill = Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: INTERIOR, transparency: percent });
    let look = ShapeLook {
        kind: ShapeKind::Freeform,
        freeform: Some(form),
        extra: &ShapeExtra::default(),
        fill: Some(&fill),
        effects: Default::default(),
        stroke: Some(OUTLINE),
        stroke_width: 3.,
    };
    let mut output = Vec::new();
    shape_draws(Rect::new(5., 9., 32., 16.), &look, &DisplayOptions::default(), &mut output);
    output
}

#[test]
fn path_closure_controls_fill_and_keeps_the_stroke() {
    for closed in [true, false] {
        let path = FreePath { closed, pts: vec![[0., 0.], [30., 0.], [20., 12.], [10., 15.]] };
        let shape = Freeform { w: 32., h: 16., paths: vec![path], alpha: 0.125, ..Default::default() };
        for (percent, opacity) in [(100., 0.), (75., 0.25), (50., 0.5), (0., 1.)] {
            let output = commands(&shape, percent);
            let [Draw::Path { stroke, stroke_width, fill, .. }] = output.as_slice() else { panic!("expected one vector path") };
            assert_eq!((*stroke, *stroke_width), (Some(OUTLINE), 3.));
            assert_eq!(
                fill.as_ref().map(|p| match p {
                    Paint::Solid(c, a) => (*c, *a),
                    _ => panic!("solid fill expected"),
                }),
                closed.then_some((INTERIOR, opacity))
            );
        }
    }
}

#[test]
fn ink_uses_tool_opacity_even_with_transparent_shape_fill() {
    for (tool, opacity) in [(InkTool::Pen, 1.), (InkTool::Pencil, 0.85), (InkTool::Highlighter, 0.5)] {
        let stroke = Freeform::ink(tool, 32., 16., vec![[3., 1.], [9., 5.], [24., 12.]]);
        for percent in [0., 100.] {
            assert!(matches!(commands(&stroke,percent).as_slice(),[Draw::Ink{alpha,..}] if *alpha==opacity));
        }
    }
}

#[test]
fn graphic_and_connector_paths_default_to_opaque_paint() {
    crate::test_fonts();
    let bounds = Rect::new(1., 2., 40., 20.);
    let segment =
        GraphicItem::Path { segs: vec![PathSeg::Move(2., 4.), PathSeg::Line(17., 9.)], fill: Some(INTERIOR), stroke: None, stroke_width: 0. };
    let generated = graphic_draws(&Document::new(), &Graphic { items: vec![segment], ..Default::default() }, bounds, 1.);
    let arrow = path_arrowhead(&[[1., 2.], [41., 22.]], OUTLINE, 3., ArrowStyle::default()).expect("arrowhead");
    let mut connector = Vec::new();
    line_draws(
        bounds,
        ShapeKind::ElbowConnector,
        Some(OUTLINE),
        3.,
        Default::default(),
        &ShapeExtra { arrow_end: true, arrow_start: true, ..Default::default() },
        &mut connector,
    );
    assert_eq!((generated.len(), connector.len()), (1, 3));
    for cmd in generated.iter().chain([&arrow]).chain(&connector) {
        let Draw::Path { fill, .. } = cmd else { panic!("expected vector command") };
        if let Some(ink) = fill {
            assert!(matches!(ink,Paint::Solid(_,alpha) if *alpha==1.));
        }
    }
    assert!(matches!(&generated[0],Draw::Path{fill:Some(Paint::Solid(c,_)),..} if *c==INTERIOR));
}
