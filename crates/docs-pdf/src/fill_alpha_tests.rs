//! Sample transparency from the exported page's drawing operations.

use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint, PathDrawMode, SoftMask, font::Glyph,
    interpret_page,
};
use kurbo::{Affine, BezPath, Point, Shape};
use skaf_docs_model::{
    CharProps, Document, Paragraph, Rgb,
    effects::{Glow, Shadow, ShapeEffects},
    freeform::{FreePath, Freeform},
    para::{Anchor, Float, InlineObject, ShapeKind, Wrap},
    para_block,
};

use crate::{PdfOptions, export};

const BODY: Rgb = Rgb(220, 12, 24);
const EDGE: Rgb = Rgb(15, 215, 36);
const POINTS: [Point; 3] = [Point::new(116.0, 132.0), Point::new(101.125, 132.0), Point::new(99.0, 132.0)];

struct Samples {
    untouched: [f32; 3],
    outlines: Vec<([u8; 3], f32)>,
    adornments: Vec<(BezPath, [u8; 3], f32)>,
    groups: Vec<f32>,
}

impl Default for Samples {
    fn default() -> Self {
        Self { untouched: [1.0; 3], outlines: Vec::new(), adornments: Vec::new(), groups: Vec::new() }
    }
}

impl Device<'_> for Samples {
    fn push_transparency_group(&mut self, opacity: f32, _: Option<SoftMask<'_>>, _: BlendMode) {
        let parent = self.groups.last().copied().unwrap_or(1.0);
        self.groups.push(parent * opacity);
    }
    fn pop_transparency_group(&mut self) {
        assert!(self.groups.pop().is_some());
    }
    fn draw_path(&mut self, path: &BezPath, matrix: Affine, ink: &Paint<'_>, mode: &PathDrawMode) {
        let Paint::Color(value) = ink else { panic!("unexpected gradient in the transparency fixture") };
        let [red, green, blue, alpha] = value.to_rgba().to_rgba8();
        let opacity = f32::from(alpha) / 255.0 * self.groups.last().copied().unwrap_or(1.0);
        let color = [red, green, blue];
        match mode {
            PathDrawMode::Stroke(_) => self.outlines.push((color, opacity)),
            PathDrawMode::Fill(_) if color == [BODY.0, BODY.1, BODY.2] => {
                let inverse = matrix.inverse();
                for (p, remaining) in POINTS.into_iter().zip(&mut self.untouched) {
                    if path.contains(inverse * p) {
                        *remaining *= 1.0 - opacity;
                    }
                }
            }
            PathDrawMode::Fill(_) => self.adornments.push((matrix * path.clone(), color, opacity)),
        }
    }
    fn draw_image(&mut self, _: Image<'_, '_>, _: Affine) {}
    fn draw_glyph(&mut self, _: &Glyph<'_>, _: Affine, _: Affine, _: &Paint<'_>, _: &GlyphDrawMode) {}
    fn pop_clip_path(&mut self) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn set_soft_mask(&mut self, _: Option<SoftMask<'_>>) {}
}

fn inspect(kind: ShapeKind, transparency: f32, effects: ShapeEffects, freeform: Option<Freeform>) -> Samples {
    let outlined = freeform.is_some();
    let anchor = Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Page, v_rel: Anchor::Page, x: 100.0, y: 116.0, ..Default::default() };
    let fill = skaf_docs_model::fill::Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: BODY, transparency });
    let shape = InlineObject::Shape {
        kind,
        w: 32.0,
        h: 32.0,
        fill: Some(fill),
        stroke: outlined.then_some(EDGE),
        stroke_width: if outlined { 2.0 } else { 0.0 },
        float: anchor,
        effects,
        story: None,
        freeform: freeform.map(Into::into),
        extra: Default::default(),
    };
    let mut paragraph = Paragraph::new();
    paragraph.insert_object(0, shape, &CharProps::default()).unwrap();
    let mut doc = Document::new();
    doc.body = vec![para_block(paragraph)];
    let bytes = export(&doc, &PdfOptions { tagged: false, ..PdfOptions::default() }).unwrap();
    let syntax = hayro_syntax::Pdf::new(bytes).unwrap();
    let page = syntax.pages().iter().next().unwrap();
    let bounds = page.media_box();
    let height = bounds.height();
    let matrix = Affine::FLIP_Y.then_translate((0.0, height).into());
    let cache = InterpreterCache::new();
    let mut context = Context::new(matrix, kurbo::Rect::new(0.0, 0.0, bounds.width(), height), &cache, syntax.xref(), InterpreterSettings::default());
    let mut observed = Samples::default();
    interpret_page(page, &mut context, &mut observed);
    assert!(observed.groups.is_empty());
    observed
}

fn coverage(unpainted: f32, expected: f32) {
    let measured = 1.0 - unpainted;
    assert!((measured - expected).abs() < 0.015, "measured {measured} instead of {expected}");
}

#[test]
fn freeform_transparency_applies_to_the_fill_only() {
    let rectangle = FreePath { pts: vec![[0.0, 0.0], [32.0, 0.0], [32.0, 32.0], [0.0, 32.0]], closed: true };
    let source = Freeform { w: 32.0, h: 32.0, paths: vec![rectangle], alpha: 0.25, ..Freeform::default() };
    for percent in [0.0, 50.0, 100.0] {
        let output = inspect(ShapeKind::Freeform, percent, ShapeEffects::default(), Some(source.clone()));
        coverage(output.untouched[0], 1.0 - percent / 100.0);
        assert_eq!(output.outlines, [([EDGE.0, EDGE.1, EDGE.2], 1.0)]);
    }
}

#[test]
fn the_soft_edge_reaches_nominal_alpha_at_the_center() {
    for kind in [ShapeKind::Rectangle, ShapeKind::Ellipse] {
        for (radius, layers) in [(3.0, 3.0), (6.0, 4.0)] {
            let effects = ShapeEffects { soft_edge: Some(radius), ..ShapeEffects::default() };
            for percent in [f32::NAN, 100.0, 50.0, 0.0] {
                let output = inspect(kind, percent, effects, None);
                let target = if percent.is_nan() { 1.0 } else { 1.0 - percent / 100.0 };
                for (left, expected) in output.untouched.into_iter().zip([target, target / layers, 0.0]) {
                    coverage(left, expected);
                }
                assert!(output.outlines.is_empty());
            }
        }
    }
}

#[test]
fn shadows_and_glows_keep_their_opacity_when_the_fill_is_cleared() {
    let effects = ShapeEffects { shadow: Some(Shadow::default()), glow: Some(Glow::default()), soft_edge: Some(6.0) };
    let opaque = inspect(ShapeKind::Rectangle, 0.0, effects, None);
    let clear = inspect(ShapeKind::Rectangle, 100.0, effects, None);
    assert!(!opaque.adornments.is_empty());
    assert_eq!(opaque.adornments, clear.adornments);
    assert!(opaque.outlines.is_empty());
    assert!(clear.outlines.is_empty());
    for percent in [100.0, 50.0, 0.0] {
        let flat = inspect(ShapeKind::Rectangle, percent, ShapeEffects::default(), None);
        coverage(flat.untouched[0], 1.0 - percent / 100.0);
    }
}
